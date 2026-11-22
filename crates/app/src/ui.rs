//! Ventana Slint: recibe frames RGBA del servidor y los presenta.

use std::{
    sync::{Arc, Mutex, mpsc},
    time::{Duration, Instant},
};

use anyhow::Result;
use camzu_core::{
    Frame,
    server::{ServerEvent, ServerHandle},
};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use slint::{Image, Rgba8Pixel, SharedPixelBuffer};
use tracing::debug;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CallWindowProcW, GWL_STYLE, GWLP_WNDPROC, GetWindowLongPtrW, HWND_TOP, IsZoomed, SW_MAXIMIZE,
    SW_MINIMIZE, SW_RESTORE, SWP_FRAMECHANGED, SWP_NOMOVE, SWP_NOSIZE, SetWindowLongPtrW,
    SetWindowPos, ShowWindow, WM_NCACTIVATE, WM_NCCALCSIZE, WS_CAPTION,
};

slint::include_modules!();

pub struct UiContext {
    pub host: String,
    pub port: u16,
    pub handle: ServerHandle,
    pub rotate_token: bool,
    pub usb: bool,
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
        unsafe { std::mem::transmute(ORIGINAL_PROC.load(std::sync::atomic::Ordering::Relaxed)) };
    // SAFETY: hwnd es válido mientras la ventana exista y el WNDPROC original es válido;
    // se reenvían los mismos argumentos (lParam = -1 en WM_NCACTIVATE es valor válido).
    unsafe {
        match msg {
            // Sin área no cliente: todo el rectángulo de la ventana es cliente.
            WM_NCCALCSIZE if wparam != 0 && IsZoomed(hwnd) == 0 => return 0,
            // lParam = -1: no repintar la barra al activar/desactivar.
            WM_NCACTIVATE => return CallWindowProcW(original, hwnd, msg, wparam, -1),
            _ => {}
        }
        CallWindowProcW(original, hwnd, msg, wparam, lparam)
    }
}

fn install_frameless_proc(hwnd: windows_sys::Win32::Foundation::HWND) {
    use std::sync::atomic::Ordering;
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
                tracing::warn!("no se pudo generar el QR: {err}");
            }
        }
    });
    if let Err(err) = result {
        debug!("no se pudo generar el QR: {err}");
    }
}

/// Corre el event loop en el hilo llamador (debe ser el hilo principal).
pub fn run(
    frames: mpsc::Receiver<Frame>,
    events: mpsc::Receiver<ServerEvent>,
    ctx: UiContext,
) -> Result<()> {
    let app = App::new()?;
    app.set_host(ctx.host.clone().into());
    app.set_port(ctx.port as i32);
    app.set_connection_mode(if ctx.usb { "USB" } else { "WiFi" }.into());
    let frames = Arc::new(Mutex::new(frames));
    let events = Arc::new(Mutex::new(events));

    let fps_counter = Arc::new(Mutex::new((0u32, Instant::now())));
    let counter_for_timer = Arc::clone(&fps_counter);
    let ui = app.as_weak();
    let frames_for_timer = Arc::clone(&frames);
    let events_for_timer = Arc::clone(&events);
    let pairing_handle = ctx.handle.clone();
    let pairing_host = ctx.host.clone();
    let pairing_port = ctx.port;
    let mut paired_once = false;
    let mut star_progress = 0.0f32;

    let timer = slint::Timer::default();
    timer.start(
        slint::TimerMode::Repeated,
        Duration::from_millis(16),
        move || {
            let Some(ui) = ui.upgrade() else {
                return;
            };
            // Windows (winit) puede devolver el estilo con barra nativa al activar la ventana
            // (Alt+Tab, restaurar...). Se comprueba cada tick y se vuelve a quitar.
            if let Some(hwnd) = hwnd_of(ui.window()) {
                install_frameless_proc(hwnd);
            }
            if let Some(hwnd) = hwnd_of(ui.window())
                && has_native_caption(hwnd)
            {
                hide_native_titlebar(ui.window());
            }
            star_progress = (star_progress + 0.0025) % 1.0;
            ui.set_star_progress(star_progress);

            if let Ok(guard) = events_for_timer.lock() {
                while let Ok(event) = guard.try_recv() {
                    match event {
                        ServerEvent::Listening(addr) => {
                            ui.set_status_text(format!("Escuchando en {addr}").into());
                        }
                        ServerEvent::ClientConnected(_) => {
                            paired_once = true;
                            ui.set_connected(true);
                            ui.set_status_text("Teléfono conectado".into());
                        }
                        ServerEvent::ClientDisconnected { reason } => {
                            ui.set_connected(false);
                            ui.set_status_text(format!("Desconectado: {reason}").into());
                            ui.set_has_frame(false);
                            if paired_once {
                                paired_once = false;
                                generate_pairing(
                                    ui.as_weak(),
                                    pairing_handle.clone(),
                                    pairing_host.clone(),
                                    pairing_port,
                                    true,
                                );
                            }
                        }
                        ServerEvent::DecodeError(err) => {
                            ui.set_status_text(format!("Error de vídeo: {err}").into());
                        }
                        ServerEvent::VideoConfig { width, height, fps } => {
                            ui.set_resolution(format!("{width}x{height}").into());
                            ui.set_source_fps(fps.to_string().into());
                            ui.set_fps_value(fps as i32);
                        }
                        ServerEvent::Device { name } => {
                            ui.set_device_name(name.into());
                        }
                        ServerEvent::Bitrate(kbps) => {
                            let mbps = kbps as f32 / 1000.0;
                            ui.set_bitrate_value(format!("{mbps:.1}").into());
                            ui.set_bitrate_number(mbps);
                        }
                        ServerEvent::LatencyMs(ms) => {
                            ui.set_latency(format!("{ms} ms").into());
                            ui.set_latency_value(ms.to_string().into());
                            ui.set_latency_number(ms as f32);
                        }
                    }
                }
            }

            if let Ok(guard) = frames_for_timer.lock() {
                while let Ok(frame) = guard.try_recv() {
                    let width = frame.width;
                    let height = frame.height;
                    let buffer = SharedPixelBuffer::<Rgba8Pixel>::clone_from_slice(
                        &frame.data,
                        width,
                        height,
                    );
                    ui.set_frame(Image::from_rgba8(buffer));
                    ui.set_has_frame(true);
                    ui.set_resolution(format!("{width}x{height}").into());

                    if let Ok(mut counter) = counter_for_timer.lock() {
                        counter.0 += 1;
                        let elapsed = counter.1.elapsed();
                        if elapsed >= Duration::from_secs(1) {
                            let fps = (counter.0 as f64 / elapsed.as_secs_f64()).round() as u32;
                            ui.set_fps(fps.to_string().into());
                            ui.set_fps_value(fps as i32);
                            counter.0 = 0;
                            counter.1 = Instant::now();
                        }
                    }
                }
            }
        },
    );

    generate_pairing(
        app.as_weak(),
        ctx.handle.clone(),
        ctx.host.clone(),
        ctx.port,
        ctx.rotate_token,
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
    let win_ui = app.as_weak();
    app.on_close_window(move || {
        if let Some(ui) = win_ui.upgrade() {
            let _ = ui;
            let _ = slint::quit_event_loop();
        }
    });

    app.run()?;
    Ok(())
}
