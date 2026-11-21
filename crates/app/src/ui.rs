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
    GWL_STYLE, GetWindowLongPtrW, HWND_TOP, SW_MAXIMIZE, SW_MINIMIZE, SWP_FRAMECHANGED, SWP_NOMOVE,
    SWP_NOSIZE, SetWindowLongPtrW, SetWindowPos, ShowWindow, WS_CAPTION,
};

slint::include_modules!();

pub struct UiContext {
    pub host: String,
    pub port: u16,
    pub handle: ServerHandle,
    pub auto_pair: bool,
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
                    let token_text = uri.rsplit("token=").next().unwrap_or_default().to_string();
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
    let mut star_progress = 0.0f32;
    let mut titlebar_hidden = false;

    let timer = slint::Timer::default();
    timer.start(
        slint::TimerMode::Repeated,
        Duration::from_millis(16),
        move || {
            let Some(ui) = ui.upgrade() else {
                return;
            };
            if !titlebar_hidden {
                let window = ui.window();
                if hwnd_of(window).is_some() {
                    hide_native_titlebar(window);
                    titlebar_hidden = true;
                }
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
                            ui.set_connected(true);
                            ui.set_status_text("Teléfono conectado".into());
                        }
                        ServerEvent::ClientDisconnected { reason } => {
                            ui.set_connected(false);
                            ui.set_status_text(format!("Desconectado: {reason}").into());
                            ui.set_has_frame(false);
                        }
                        ServerEvent::DecodeError(err) => {
                            ui.set_status_text(format!("Error de vídeo: {err}").into());
                        }
                        ServerEvent::VideoConfig { width, height, fps } => {
                            ui.set_resolution(format!("{width}×{height}").into());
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
                    ui.set_resolution(format!("{width}×{height}").into());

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

    let app_weak = app.as_weak();
    app.on_request_keyframe(move || {
        debug!("keyframe solicitado desde la UI (se aplicará en el próximo stream)");
        let _ = app_weak;
    });

    let pair_ui = app.as_weak();
    let handle = ctx.handle.clone();
    let host = ctx.host.clone();
    let port = ctx.port;
    let rotate = ctx.rotate_token;
    app.on_pair(move || {
        generate_pairing(pair_ui.clone(), handle.clone(), host.clone(), port, rotate);
    });
    let close_ui = app.as_weak();
    app.on_close_qr(move || {
        if let Some(ui) = close_ui.upgrade() {
            ui.set_has_qr(false);
        }
    });
    if ctx.auto_pair {
        generate_pairing(
            app.as_weak(),
            ctx.handle.clone(),
            ctx.host.clone(),
            ctx.port,
            ctx.rotate_token,
        );
    }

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
                ShowWindow(hwnd, SW_MAXIMIZE);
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
