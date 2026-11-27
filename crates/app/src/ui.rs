//! Ventana Slint y puente entre el servidor y la interfaz.
//!
//! La UI no se redibuja por un timer de 60 Hz: el servidor deja el último frame
//! y los eventos en un estado compartido y programa **una** actualización en el
//! event loop (latest-wins). El único timer periódico es de 1 s y solo reacciona
//! a mensajes de Windows (`WM_SIZE`, `WM_ACTIVATE`, …) para reajustar la barra
//! de título y el estado de visibilidad.

use std::{
    sync::{
        Arc, Mutex, MutexGuard, OnceLock,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    time::{Duration, Instant},
};

use anyhow::{Context, Result};
use camzu_core::{
    Frame,
    protocol::control_op,
    server::{
        CONTROL_PENDING, DisconnectOrigin, Server, ServerEvent, ServerHandle, StreamSettings,
    },
};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use slint::{Image, Rgba8Pixel, SharedPixelBuffer};
use tracing::{debug, warn};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CallWindowProcW, GWL_STYLE, GWLP_WNDPROC, GetWindowLongPtrW, HWND_TOP, IsIconic,
    IsWindowVisible, IsZoomed, SW_MAXIMIZE, SW_MINIMIZE, SW_RESTORE, SWP_FRAMECHANGED, SWP_NOMOVE,
    SWP_NOSIZE, SetWindowLongPtrW, SetWindowPos, ShowWindow, WM_CLOSE, WM_NCACTIVATE,
    WM_NCCALCSIZE, WM_SHOWWINDOW, WM_SIZE, WM_WINDOWPOSCHANGED, WS_CAPTION,
};

slint::include_modules!();

pub struct UiContext {
    pub host: String,
    pub port: u16,
    pub rotate_token: bool,
    pub usb: bool,
    /// Sondea cuántas apps tienen abierta la cámara virtual. Lo implementa el
    /// backend de Windows; en otros SO devuelve 0.
    pub viewers: Arc<dyn Fn() -> u32 + Send + Sync>,
}

fn hwnd_of(window: &slint::Window) -> Option<windows_sys::Win32::Foundation::HWND> {
    let binding = window.window_handle();
    let handle = binding.window_handle().ok()?;
    match handle.as_raw() {
        RawWindowHandle::Win32(win32) => {
            Some(win32.hwnd.get() as windows_sys::Win32::Foundation::HWND)
        }
        _ => None,
    }
}

static ORIGINAL_PROC: std::sync::atomic::AtomicIsize = std::sync::atomic::AtomicIsize::new(0);
/// El subclass marca este flag cuando cambia algo que afecta al marco o a la
/// visibilidad; el timer de 1 s lo consume y hace el trabajo pesado.
static WINDOW_DIRTY: AtomicBool = AtomicBool::new(true);
/// Necesario para interceptar WM_CLOSE: Slint cierra el event loop antes de
/// disparar `close-window`, así que Alt+F4 o el botón de Windows no avisaban al
/// teléfono. Se rellena al crear la ventana.
static SHUTDOWN_HANDLE: OnceLock<ServerHandle> = OnceLock::new();

/// Cierre ordenado: el servidor escribe el `Bye` en su hilo y confirma por un
/// canal interno. Nunca se espera en el hilo de la UI.
fn begin_graceful_close(handle: ServerHandle) {
    let (ack_tx, ack_rx) = mpsc::channel();
    handle.request_shutdown(ack_tx);
    let _ = std::thread::Builder::new()
        .name("camzu-close".into())
        .spawn(move || {
            let _ = ack_rx.recv_timeout(Duration::from_millis(500));
            let _ = slint::quit_event_loop();
        });
}

/// Evita que Windows dibuje el área no cliente (la barra nativa que aparecía con Alt+Tab).
unsafe extern "system" fn frameless_proc(
    hwnd: windows_sys::Win32::Foundation::HWND,
    msg: u32,
    wparam: windows_sys::Win32::Foundation::WPARAM,
    lparam: windows_sys::Win32::Foundation::LPARAM,
) -> windows_sys::Win32::Foundation::LRESULT {
    // SAFETY: ORIGINAL_PROC solo contiene el WNDPROC devuelto por SetWindowLongPtrW
    // tras instalar el subclass; mientras esta función pueda llamarse, es distinto de 0.
    let original: windows_sys::Win32::UI::WindowsAndMessaging::WNDPROC =
        unsafe { std::mem::transmute(ORIGINAL_PROC.load(Ordering::Relaxed)) };
    match msg {
        WM_NCCALCSIZE | WM_NCACTIVATE | WM_SIZE | WM_WINDOWPOSCHANGED | WM_SHOWWINDOW => {
            WINDOW_DIRTY.store(true, Ordering::Relaxed);
        }
        _ => {}
    }
    // SAFETY: hwnd es válido mientras la ventana exista y el WNDPROC original es válido;
    // se reenvían los mismos argumentos (lParam = -1 en WM_NCACTIVATE es valor válido).
    unsafe {
        match msg {
            // Sin área no cliente: todo el rectángulo de la ventana es cliente.
            WM_NCCALCSIZE if wparam != 0 && IsZoomed(hwnd) == 0 => return 0,
            // lParam = -1: no repintar la barra al activar/desactivar.
            WM_NCACTIVATE => return CallWindowProcW(original, hwnd, msg, wparam, -1),
            // No reenviar a Slint: su cierre por defecto no pasa por `close-window`.
            WM_CLOSE => {
                if let Some(handle) = SHUTDOWN_HANDLE.get() {
                    begin_graceful_close(handle.clone());
                    return 0;
                }
            }
            _ => {}
        }
        CallWindowProcW(original, hwnd, msg, wparam, lparam)
    }
}

fn install_frameless_proc(hwnd: windows_sys::Win32::Foundation::HWND) {
    if ORIGINAL_PROC.load(Ordering::Relaxed) != 0 {
        return;
    }
    // SAFETY: hwnd es un HWND válido de la ventana Slint; el cast del WNDPROC a
    // puntero y luego a isize es la forma definida por la API Win32 de pasar un
    // puntero a función a SetWindowLongPtrW (GWLP_WNDPROC).
    unsafe {
        let old = SetWindowLongPtrW(
            hwnd,
            GWLP_WNDPROC,
            frameless_proc as *const () as usize as isize,
        );
        ORIGINAL_PROC.store(old, Ordering::Relaxed);
        SetWindowPos(
            hwnd,
            HWND_TOP,
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_FRAMECHANGED,
        );
    }
}

fn has_native_caption(hwnd: windows_sys::Win32::Foundation::HWND) -> bool {
    // SAFETY: hwnd es válido mientras la ventana exista y GetWindowLongPtrW con
    // GWL_STYLE solo consulta el estilo, sin modificar la ventana.
    unsafe { (GetWindowLongPtrW(hwnd, GWL_STYLE) & WS_CAPTION as isize) == WS_CAPTION as isize }
}

/// Quita la barra de título nativa: la app dibuja la suya propia.
fn hide_native_titlebar(window: &slint::Window) {
    let Some(hwnd) = hwnd_of(window) else {
        return;
    };
    unsafe {
        let style = GetWindowLongPtrW(hwnd, GWL_STYLE);
        SetWindowLongPtrW(hwnd, GWL_STYLE, style & !(WS_CAPTION as isize));
        SetWindowPos(
            hwnd,
            HWND_TOP,
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_FRAMECHANGED,
        );
    }
}

/// `true` si la ventana puede pintar: existe, no está oculta ni minimizada.
fn window_is_visible(window: &slint::Window) -> bool {
    let Some(hwnd) = hwnd_of(window) else {
        return true;
    };
    // SAFETY: ambas funciones solo consultan el estado de un HWND válido.
    unsafe { IsWindowVisible(hwnd) != 0 && IsIconic(hwnd) == 0 }
}

/// Código corto «ABC-DEF» para mostrar bajo el QR (el token completo viaja solo dentro del QR).
fn short_code(uri: &str) -> String {
    let token = uri.rsplit("token=").next().unwrap_or_default();
    let letters: Vec<char> = token
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .take(6)
        .map(|c| c.to_ascii_uppercase())
        .collect();
    if letters.len() < 6 {
        return letters.into_iter().collect();
    }
    let (left, right) = letters.split_at(3);
    format!(
        "{}-{}",
        left.iter().collect::<String>(),
        right.iter().collect::<String>()
    )
}

fn generate_pairing(
    ui: slint::Weak<App>,
    handle: ServerHandle,
    host: String,
    port: u16,
    rotate: bool,
) {
    let result = slint::spawn_local(async move {
        let token = if rotate {
            handle.rotate_token().await
        } else {
            handle.current_token().await
        };
        let uri = crate::qr::pairing_uri(&host, port, &token);
        match crate::qr::render_qr(&uri) {
            Ok(image) => {
                tracing::info!("QR de emparejamiento: {uri}");
                if let Some(ui) = ui.upgrade() {
                    let token_text = short_code(&uri);
                    ui.set_qr_image(image);
                    ui.set_pair_uri(uri.into());
                    ui.set_pair_token(token_text.into());
                    ui.set_has_qr(true);
                    ui.set_status_text("Escanea el QR con el teléfono".into());
                }
            }
            Err(err) => {
                warn!("no se pudo generar el QR: {err}");
            }
        }
    });
    if let Err(err) = result {
        debug!("no se pudo generar el QR: {err}");
    }
}

/// Estado compartido entre el hilo del servidor (productor) y el event loop.
struct BridgeInner {
    update_scheduled: bool,
    frame: Option<Frame>,
    events: Vec<ServerEvent>,
    paired_once: bool,
    fps_count: u32,
    fps_start: Instant,
    page: i32,
    window_visible: bool,
    manual_pause: bool,
    /// Consumidores de la cámara virtual; lo publica el backend y lo sondea el
    /// timer de 1 s.
    vcam_viewers: u32,
    /// Última configuración confirmada por el móvil, para revertir los selectores
    /// si el teléfono rechaza un cambio.
    applied_res: i32,
    applied_fps: i32,
    applied_lens: i32,
    applied_bitrate: i32,
}

pub struct UiBridge {
    ui: slint::Weak<App>,
    handle: ServerHandle,
    host: String,
    port: u16,
    inner: Arc<Mutex<BridgeInner>>,
}

impl UiBridge {
    fn new(ui: slint::Weak<App>, handle: ServerHandle, host: String, port: u16) -> Self {
        let bridge = Self {
            ui,
            handle,
            host,
            port,
            inner: Arc::new(Mutex::new(BridgeInner {
                update_scheduled: false,
                frame: None,
                events: Vec::new(),
                paired_once: false,
                fps_count: 0,
                fps_start: Instant::now(),
                page: 0,
                window_visible: true,
                manual_pause: false,
                vcam_viewers: 0,
                applied_res: 2,
                applied_fps: 1,
                applied_lens: 0,
                applied_bitrate: 0,
            })),
        };
        bridge.apply_interest();
        bridge
    }

    fn lock(&self) -> MutexGuard<'_, BridgeInner> {
        match self.inner.lock() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        }
    }

    pub fn push_frame(&self, frame: Frame) {
        {
            let mut inner = self.lock();
            inner.frame = Some(frame);
            inner.fps_count += 1;
        }
        self.schedule();
    }

    pub fn push_event(&self, event: ServerEvent) {
        self.lock().events.push(event);
        self.schedule();
    }

    /// Cambia de página (Inicio/Transmisión/Ajustes) y recalcula el interés.
    pub fn set_page(&self, page: i32) {
        self.lock().page = page;
        self.apply_interest();
    }

    /// Alterna la pausa manual del usuario.
    pub fn toggle_pause(&self) -> bool {
        let paused = {
            let mut inner = self.lock();
            inner.manual_pause = !inner.manual_pause;
            inner.manual_pause
        };
        self.apply_interest();
        paused
    }

    /// Publica cuántas apps tienen abierta la cámara virtual. Con 0 se puede
    /// pausar el teléfono; con 1 o más hay que seguir transmitiendo aunque la
    /// preview esté oculta.
    pub fn set_vcam_viewers(&self, viewers: u32) {
        {
            let mut inner = self.lock();
            if inner.vcam_viewers == viewers {
                return;
            }
            inner.vcam_viewers = viewers;
        }
        self.handle.set_vcam_viewers(viewers);
        self.apply_interest();
    }

    /// Actualiza si la ventana puede pintar y ajusta el interés de la preview.
    pub fn refresh_window_state(&self, window: &slint::Window) {
        let visible = window_is_visible(window);
        {
            let mut inner = self.lock();
            if inner.window_visible == visible {
                return;
            }
            inner.window_visible = visible;
        }
        if let Some(app) = self.ui.upgrade() {
            app.set_window_visible(visible);
        }
        self.apply_interest();
    }

    /// Publica en el servidor si hace falta la preview y si hay que transmitir.
    ///
    /// `should_stream = !manual_pause && (preview_visible || vcam_viewers > 0)`
    /// (§10.2 del protocolo y §1 del plan de rendimiento).
    fn apply_interest(&self) {
        let (page, visible, paused, viewers) = {
            let inner = self.lock();
            (
                inner.page,
                inner.window_visible,
                inner.manual_pause,
                inner.vcam_viewers,
            )
        };
        let preview = page == 1 && visible;
        let streaming = !paused && (preview || viewers > 0);
        self.handle.set_preview(preview);
        self.handle.set_streaming(streaming);
    }

    /// Programa una única actualización en el event loop (latest-wins).
    fn schedule(&self) {
        {
            let mut inner = self.lock();
            if inner.update_scheduled {
                return;
            }
            inner.update_scheduled = true;
        }

        let ui = self.ui.clone();
        let state = Arc::clone(&self.inner);
        let handle = self.handle.clone();
        let host = self.host.clone();
        let port = self.port;
        let result = slint::invoke_from_event_loop(move || {
            let app = ui.upgrade();
            let (frame, events, fps) = {
                let mut inner = match state.lock() {
                    Ok(guard) => guard,
                    Err(poisoned) => poisoned.into_inner(),
                };
                inner.update_scheduled = false;
                let frame = inner.frame.take();
                let events = std::mem::take(&mut inner.events);
                let fps = if inner.fps_start.elapsed() >= Duration::from_secs(1) {
                    let fps = (inner.fps_count as f64 / inner.fps_start.elapsed().as_secs_f64())
                        .round() as u32;
                    inner.fps_count = 0;
                    inner.fps_start = Instant::now();
                    Some(fps)
                } else {
                    None
                };
                (frame, events, fps)
            };
            let Some(app) = app else {
                return;
            };
            apply_events(&app, &state, &handle, &host, port, events);
            if let Some(frame) = frame {
                present_frame(&app, frame);
            }
            if let Some(fps) = fps {
                app.set_fps(fps.to_string().into());
                app.set_fps_value(fps as i32);
            }
        });

        if result.is_err() {
            // El event loop aún no está listo; el siguiente push reintenta.
            self.lock().update_scheduled = false;
        }
    }
}

// Los selectores de `main.slint` y el payload de `SetVideoConfig` comparten
// índices. Estas funciones son la única traducción entre ambos.
fn resolution_for(index: i32) -> (u16, u16) {
    match index.clamp(0, 3) {
        0 => (3840, 2160),
        1 => (1920, 1080),
        2 => (1280, 720),
        _ => (640, 480),
    }
}

fn resolution_index(width: u32, height: u32) -> i32 {
    match (width, height) {
        (3840, 2160) => 0,
        (1280, 720) => 2,
        (640, 480) => 3,
        _ => 1,
    }
}

fn fps_for(index: i32) -> u16 {
    match index.clamp(0, 2) {
        0 => 24,
        2 => 60,
        _ => 30,
    }
}

fn fps_index(fps: u32) -> i32 {
    match fps {
        24 => 0,
        60 => 2,
        _ => 1,
    }
}

fn bitrate_for(index: i32) -> u32 {
    match index.clamp(0, 4) {
        1 => 2_000_000,
        2 => 4_000_000,
        3 => 8_000_000,
        4 => 12_000_000,
        _ => 0,
    }
}

fn bitrate_index(bps: u32) -> i32 {
    match bps {
        0..=1_499_999 => 0,
        1_500_000..=2_999_999 => 1,
        3_000_000..=5_999_999 => 2,
        6_000_000..=9_999_999 => 3,
        _ => 4,
    }
}

fn apply_events(
    app: &App,
    state: &Arc<Mutex<BridgeInner>>,
    handle: &ServerHandle,
    host: &str,
    port: u16,
    events: Vec<ServerEvent>,
) {
    for event in events {
        match event {
            ServerEvent::Listening(addr) => {
                app.set_status_text(format!("Escuchando en {addr}").into());
            }
            ServerEvent::ClientConnected(_) => {
                let mut inner = match state.lock() {
                    Ok(guard) => guard,
                    Err(poisoned) => poisoned.into_inner(),
                };
                inner.paired_once = true;
                drop(inner);
                app.set_connected(true);
                app.set_status_text("Teléfono conectado".into());
            }
            ServerEvent::ClientDisconnected { origin, reason } => {
                // Mantener `set_connected(false)`: el binding de `main.slint`
                // es el que devuelve la ventana a la página Inicio.
                app.set_connected(false);
                let label = match origin {
                    DisconnectOrigin::Phone => "El teléfono se ha desconectado",
                    DisconnectOrigin::Pc => "Desconectado desde el PC",
                    DisconnectOrigin::Error => "Conexión perdida",
                };
                app.set_status_text(format!("{label}: {reason}").into());
                app.set_has_frame(false);
                let rotate = {
                    let mut inner = match state.lock() {
                        Ok(guard) => guard,
                        Err(poisoned) => poisoned.into_inner(),
                    };
                    inner.frame = None;
                    std::mem::take(&mut inner.paired_once)
                };
                if rotate {
                    generate_pairing(app.as_weak(), handle.clone(), host.to_string(), port, true);
                }
            }
            ServerEvent::DecodeError(err) => {
                app.set_status_text(format!("Error de vídeo: {err}").into());
            }
            ServerEvent::VideoConfig {
                width,
                height,
                fps,
                bitrate_bps,
            } => {
                app.set_resolution(format!("{width}x{height}").into());
                app.set_source_fps(fps.to_string().into());
                app.set_fps_value(fps as i32);
                let mbps = bitrate_bps as f32 / 1_000_000.0;
                app.set_bitrate_label(if bitrate_bps == 0 {
                    "AUTO".into()
                } else {
                    format!("{mbps:.0} Mbps").into()
                });
                let applied = (
                    resolution_index(width, height),
                    fps_index(fps),
                    bitrate_index(bitrate_bps),
                );
                if let Ok(mut inner) = state.lock() {
                    inner.applied_res = applied.0;
                    inner.applied_fps = applied.1;
                    inner.applied_bitrate = applied.2;
                }
                // Mientras un cambio está en vuelo no sobrescribimos lo que el
                // usuario acaba de elegir con el VideoConfig anterior.
                if !app.get_config_pending() {
                    app.set_res_index(applied.0);
                    app.set_fps_index(applied.1);
                    app.set_bitrate_index(applied.2);
                }
            }
            ServerEvent::RemoteConfigSupported(supported) => {
                app.set_remote_config_supported(supported);
                if !supported {
                    app.set_settings_feedback("El teléfono no admite cambios de vídeo".into());
                }
            }
            ServerEvent::StreamConfigResult { op, status } => {
                if status == CONTROL_PENDING {
                    app.set_config_pending(true);
                    app.set_settings_feedback("".into());
                } else {
                    app.set_config_pending(false);
                    if status == 0 {
                        app.set_settings_feedback("".into());
                        if op == control_op::SET_LENS {
                            app.set_lens_label(if app.get_lens_index() == 1 {
                                "Frontal".into()
                            } else {
                                "Trasera".into()
                            });
                            if let Ok(mut inner) = state.lock() {
                                inner.applied_lens = app.get_lens_index();
                            }
                        }
                    } else {
                        let applied = match state.lock() {
                            Ok(inner) => (
                                inner.applied_res,
                                inner.applied_fps,
                                inner.applied_lens,
                                inner.applied_bitrate,
                            ),
                            Err(poisoned) => {
                                let inner = poisoned.into_inner();
                                (
                                    inner.applied_res,
                                    inner.applied_fps,
                                    inner.applied_lens,
                                    inner.applied_bitrate,
                                )
                            }
                        };
                        app.set_res_index(applied.0);
                        app.set_fps_index(applied.1);
                        app.set_lens_index(applied.2);
                        app.set_bitrate_index(applied.3);
                        app.set_settings_feedback("El teléfono no admitió el cambio".into());
                    }
                }
            }
            ServerEvent::Device { name } => {
                app.set_device_name(name.into());
            }
            ServerEvent::Bitrate(kbps) => {
                let mbps = kbps as f32 / 1000.0;
                app.set_bitrate_value(format!("{mbps:.1}").into());
                app.set_bitrate_number(mbps);
            }
            ServerEvent::LatencyMs(ms) => {
                app.set_latency(format!("{ms} ms").into());
                app.set_latency_value(ms.to_string().into());
                app.set_latency_number(ms as f32);
            }
            ServerEvent::StreamState {
                streaming,
                supported,
            } => {
                app.set_pause_supported(supported);
                if !supported {
                    app.set_paused(false);
                    app.set_status_text("El teléfono no admite pausar la cámara".into());
                } else if !streaming {
                    app.set_status_text("Cámara en pausa".into());
                } else {
                    app.set_status_text("Teléfono conectado".into());
                }
            }
        }
    }
}

/// El handle vive en el `UiBridge`, no en el estado; se reconstruye desde el
/// propio componente para no duplicar la fuente de verdad.
fn present_frame(app: &App, frame: Frame) {
    let width = frame.width;
    let height = frame.height;
    if width == 0 || height == 0 || frame.planes[0].is_empty() {
        return;
    }
    let buffer = SharedPixelBuffer::<Rgba8Pixel>::clone_from_slice(&frame.planes[0], width, height);
    app.set_frame(Image::from_rgba8(buffer));
    app.set_has_frame(true);
}

/// Alto de la ventana según la página: Ajustes es más alta (Figma: 1000x836; resto 1000x640).
/// No toca el tamaño si la ventana está maximizada.
fn resize_for_page(app: &App, page: i32) {
    if let Some(hwnd) = hwnd_of(app.window()) {
        // SAFETY: solo consulta el estado de un HWND válido.
        if unsafe { IsZoomed(hwnd) } != 0 {
            return;
        }
    }
    let height = if page == 2 { 836.0 } else { 640.0 };
    let size = app.window().size();
    let scale = app.window().scale_factor();
    let width = size.width as f32 / scale;
    if (size.height as f32 / scale - height).abs() < 0.5 {
        return;
    }
    app.window()
        .set_size(slint::LogicalSize::new(width, height));
}

/// Corre el event loop en el hilo llamador (debe ser el hilo principal).
pub fn run(server: Server, ctx: UiContext) -> Result<()> {
    let app = App::new()?;
    app.set_host(ctx.host.clone().into());
    app.set_port(ctx.port as i32);
    app.set_connection_mode(if ctx.usb { "USB" } else { "WiFi" }.into());

    let handle = server.handle();
    let _ = SHUTDOWN_HANDLE.set(handle.clone());
    let bridge = Arc::new(UiBridge::new(
        app.as_weak(),
        handle.clone(),
        ctx.host.clone(),
        ctx.port,
    ));

    // Hilo del servidor: runtime de un solo hilo + una tarea que alimenta el
    // puente. No hay hilos intermedios ni bloqueo de FFmpeg en el reactor.
    let server_bridge = Arc::clone(&bridge);
    std::thread::Builder::new()
        .name("camzu-server".into())
        .spawn(move || {
            let runtime = match tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
            {
                Ok(runtime) => runtime,
                Err(err) => {
                    warn!("no se pudo iniciar el runtime de tokio: {err}");
                    return;
                }
            };
            runtime.block_on(async move {
                let (frames_tx, mut frames_rx) = tokio::sync::mpsc::channel::<Frame>(1);
                let (events_tx, mut events_rx) = tokio::sync::mpsc::channel::<ServerEvent>(16);
                let runner = tokio::spawn(server.run(frames_tx, events_tx));
                loop {
                    tokio::select! {
                        Some(frame) = frames_rx.recv() => server_bridge.push_frame(frame),
                        Some(event) = events_rx.recv() => server_bridge.push_event(event),
                        else => break,
                    }
                }
                if let Err(err) = runner.await {
                    warn!("el servidor terminó: {err:#}");
                }
            });
        })
        .context("no se pudo crear el hilo camzu-server")?;

    generate_pairing(
        app.as_weak(),
        handle.clone(),
        ctx.host.clone(),
        ctx.port,
        ctx.rotate_token,
    );
    let page_bridge = Arc::clone(&bridge);
    let page_ui = app.as_weak();
    app.on_page_changed(move |page| {
        page_bridge.set_page(page);
        if let Some(ui) = page_ui.upgrade() {
            resize_for_page(&ui, page);
        }
    });

    // «Desconectar»: el servidor cierra la sesión con el teléfono (Bye) y la olvida;
    // la app avisa por `ClientDisconnected` y la UI vuelve a Inicio con un QR nuevo.
    let disconnect_handle = handle.clone();
    app.on_disconnect(move || disconnect_handle.disconnect());

    // Tema y mascota: se aplican al instante (Palette) y se guardan para la próxima vez.
    let saved = crate::settings::load();
    app.global::<Palette>().set_theme(saved.theme);
    app.global::<Palette>().set_mascot(saved.mascot);
    app.set_res_index(saved.res_index);
    app.set_fps_index(saved.fps_index);
    app.set_lens_index(saved.lens_index);
    app.set_bitrate_index(saved.bitrate_index);
    app.set_lens_label(if saved.lens_index == 1 {
        "Frontal".into()
    } else {
        "Trasera".into()
    });
    let theme_ui = app.as_weak();
    app.on_theme_changed(move |theme| {
        if theme_ui.upgrade().is_some() {
            let mut current = crate::settings::load();
            current.theme = theme;
            crate::settings::save(current);
        }
    });
    let mascot_ui = app.as_weak();
    app.on_mascot_changed(move |mascot| {
        if mascot_ui.upgrade().is_some() {
            let mut current = crate::settings::load();
            current.mascot = mascot;
            crate::settings::save(current);
        }
    });

    let pause_bridge = Arc::clone(&bridge);
    let pause_ui = app.as_weak();
    app.on_pause_toggled(move || {
        let paused = pause_bridge.toggle_pause();
        if let Some(ui) = pause_ui.upgrade() {
            ui.set_paused(paused);
        }
    });

    let settings_handle = handle.clone();
    let settings_ui = app.as_weak();
    app.on_stream_settings_changed(move || {
        let Some(ui) = settings_ui.upgrade() else {
            return;
        };
        let res = ui.get_res_index();
        let fps = ui.get_fps_index();
        let lens = ui.get_lens_index();
        let bitrate = ui.get_bitrate_index();
        let (width, height) = resolution_for(res);
        let settings = StreamSettings {
            width,
            height,
            fps: fps_for(fps),
            bitrate_bps: bitrate_for(bitrate),
            lens: lens as u8,
        };
        settings_handle.set_stream_settings(settings);
        ui.set_config_pending(true);
        ui.set_settings_feedback("".into());
        let mut saved = crate::settings::load();
        saved.res_index = res;
        saved.fps_index = fps;
        saved.lens_index = lens;
        saved.bitrate_index = bitrate;
        crate::settings::save(saved);
    });

    // Timer de 1 s: solo actúa si el subclass marcó la ventana como sucia.
    // También publica el contador de consumidores que escribe FrameServer.
    let tick_ui = app.as_weak();
    let tick_bridge = Arc::clone(&bridge);
    let tick_viewers = Arc::clone(&ctx.viewers);
    let tick_timer = slint::Timer::default();
    tick_timer.start(
        slint::TimerMode::Repeated,
        Duration::from_secs(1),
        move || {
            tick_bridge.set_vcam_viewers(tick_viewers());
            if !WINDOW_DIRTY.swap(false, Ordering::Relaxed) {
                return;
            }
            let Some(ui) = tick_ui.upgrade() else {
                return;
            };
            if let Some(hwnd) = hwnd_of(ui.window()) {
                install_frameless_proc(hwnd);
                if has_native_caption(hwnd) {
                    hide_native_titlebar(ui.window());
                }
            }
            tick_bridge.refresh_window_state(ui.window());
        },
    );

    let win_ui = app.as_weak();
    app.on_minimize(move || {
        if let Some(ui) = win_ui.upgrade()
            && let Some(hwnd) = hwnd_of(ui.window())
        {
            unsafe {
                ShowWindow(hwnd, SW_MINIMIZE);
            }
        }
    });
    let win_ui = app.as_weak();
    app.on_maximize(move || {
        if let Some(ui) = win_ui.upgrade()
            && let Some(hwnd) = hwnd_of(ui.window())
        {
            unsafe {
                // Alterna maximizar/restaurar como el botón de cualquier ventana de Windows.
                let command = if IsZoomed(hwnd) != 0 {
                    SW_RESTORE
                } else {
                    SW_MAXIMIZE
                };
                ShowWindow(hwnd, command);
            }
        }
    });
    let close_handle = handle.clone();
    app.on_close_window(move || begin_graceful_close(close_handle.clone()));

    // Primera actualización cuando el event loop ya está vivo.
    let kick = Arc::clone(&bridge);
    slint::Timer::single_shot(Duration::ZERO, move || {
        kick.schedule();
    });

    app.run()?;
    Ok(())
}
