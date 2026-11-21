//! Ventana Slint: recibe frames RGBA del servidor y los presenta.

use std::{
    sync::{Arc, Mutex, mpsc},
    time::{Duration, Instant},
};

use anyhow::Result;
use camzu_core::{Frame, server::ServerEvent};
use slint::{Image, Rgba8Pixel, SharedPixelBuffer};
use tracing::debug;

slint::include_modules!();

/// Corre el event loop en el hilo llamador (debe ser el hilo principal).
pub fn run(frames: mpsc::Receiver<Frame>, events: mpsc::Receiver<ServerEvent>) -> Result<()> {
    let app = App::new()?;
    let frames = Arc::new(Mutex::new(frames));
    let events = Arc::new(Mutex::new(events));

    let fps_counter = Arc::new(Mutex::new((0u32, Instant::now())));
    let counter_for_timer = Arc::clone(&fps_counter);
    let ui = app.as_weak();
    let frames_for_timer = Arc::clone(&frames);
    let events_for_timer = Arc::clone(&events);

    let timer = slint::Timer::default();
    timer.start(
        slint::TimerMode::Repeated,
        Duration::from_millis(16),
        move || {
            let Some(ui) = ui.upgrade() else {
                return;
            };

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
                        ServerEvent::LatencyMs(ms) => {
                            ui.set_latency(format!("{ms} ms").into());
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

    app.run()?;
    Ok(())
}
