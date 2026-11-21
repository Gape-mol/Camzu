mod ui;

use std::{net::SocketAddr, sync::mpsc, thread};

use anyhow::{Context, Result, bail};
use camzu_core::{
    Frame, generate_token,
    protocol::DEFAULT_PORT,
    server::ServerEvent,
    server::{Server, ServerConfig},
};
use tracing::{info, warn};

fn parse_args() -> Result<(u16, Option<[u8; 32]>)> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let mut port = DEFAULT_PORT;
    let mut token_hex = None;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--port" => {
                i += 1;
                let value = args.get(i).context("--port necesita un valor")?;
                port = value
                    .parse()
                    .with_context(|| format!("puerto inválido: {value}"))?;
            }
            "--token" => {
                i += 1;
                token_hex = Some(args.get(i).context("--token necesita un valor")?.clone());
            }
            "--help" | "-h" => {
                println!("Uso: Camzu [--port 52183] [--token <64 caracteres hex>]");
                std::process::exit(0);
            }
            other => bail!("argumento desconocido: {other}"),
        }
        i += 1;
    }

    let token = match token_hex {
        Some(hex) => {
            if hex.len() != 64 {
                bail!("el token debe tener 64 caracteres hexadecimales");
            }
            let mut bytes = [0u8; 32];
            for (index, chunk) in hex.as_bytes().chunks_exact(2).enumerate() {
                let text = std::str::from_utf8(chunk)?;
                bytes[index] = u8::from_str_radix(text, 16)
                    .with_context(|| format!("token hex inválido en la posición {index}"))?;
            }
            Some(bytes)
        }
        None => None,
    };
    Ok((port, token))
}

fn main() -> Result<()> {
    tracing_subscriber::fmt::init();
    let (port, token) = parse_args()?;
    let token = token.unwrap_or_else(generate_token);
    let address = SocketAddr::from(([0, 0, 0, 0], port));

    info!("token de emparejamiento: {}", hex(&token));
    info!("inicia la app Android con IP:puerto y este token");

    // El servidor publica en canales de tokio; dos hilos puente los entregan a
    // la UI, que corre en el hilo principal con el event loop de Slint.
    let (core_frames_tx, mut core_frames_rx) = tokio::sync::mpsc::channel::<Frame>(1);
    let (core_events_tx, mut core_events_rx) = tokio::sync::mpsc::channel::<ServerEvent>(16);
    let (ui_frames_tx, ui_frames_rx) = mpsc::channel::<Frame>();
    let (ui_events_tx, ui_events_rx) = mpsc::channel::<ServerEvent>();

    thread::spawn(move || {
        while let Some(frame) = core_frames_rx.blocking_recv() {
            if ui_frames_tx.send(frame).is_err() {
                break;
            }
        }
    });
    thread::spawn(move || {
        while let Some(event) = core_events_rx.blocking_recv() {
            if ui_events_tx.send(event).is_err() {
                break;
            }
        }
    });

    thread::spawn(move || {
        let runtime = match tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()
        {
            Ok(rt) => rt,
            Err(err) => {
                warn!("no se pudo iniciar el runtime de tokio: {err}");
                return;
            }
        };
        if let Err(err) = runtime.block_on(
            Server::new(ServerConfig {
                bind_addr: address,
                token,
                device_name: "Camzu Desktop".into(),
            })
            .run(core_frames_tx, core_events_tx),
        ) {
            warn!("el servidor terminó: {err:#}");
        }
    });

    ui::run(ui_frames_rx, ui_events_rx)
}

fn hex(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        out.push_str(&format!("{byte:02x}"));
    }
    out
}
