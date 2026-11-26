mod qr;
mod settings;
mod ui;

use std::{
    net::{Ipv4Addr, SocketAddr},
    sync::Arc,
};

use anyhow::{Context, Result, bail};
use camzu_core::{
    generate_token,
    protocol::DEFAULT_PORT,
    server::{Server, ServerConfig},
};
use tracing::info;

#[cfg(windows)]
use camzu_vcam_windows::WindowsVirtualCamera;

struct Args {
    port: u16,
    token: Option<[u8; 32]>,
    host: Option<Ipv4Addr>,
    usb: bool,
    no_vcam: bool,
    install_vcam: bool,
    uninstall_vcam: bool,
}

fn parse_args() -> Result<Args> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let mut result = Args {
        port: DEFAULT_PORT,
        token: None,
        host: None,
        usb: false,
        no_vcam: false,
        install_vcam: false,
        uninstall_vcam: false,
    };
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--port" => {
                i += 1;
                let value = args.get(i).context("--port necesita un valor")?;
                result.port = value
                    .parse()
                    .with_context(|| format!("puerto inválido: {value}"))?;
            }
            "--token" => {
                i += 1;
                let hex = args.get(i).context("--token necesita un valor")?;
                if hex.len() != 64 {
                    bail!("el token debe tener 64 caracteres hexadecimales");
                }
                let mut bytes = [0u8; 32];
                for (index, chunk) in hex.as_bytes().chunks_exact(2).enumerate() {
                    let text = std::str::from_utf8(chunk)?;
                    bytes[index] = u8::from_str_radix(text, 16)
                        .with_context(|| format!("token hex inválido en la posición {index}"))?;
                }
                result.token = Some(bytes);
            }
            "--host" => {
                i += 1;
                let value = args.get(i).context("--host necesita un valor")?;
                result.host = Some(
                    value
                        .parse()
                        .with_context(|| format!("IP inválida: {value}"))?,
                );
            }
            "--usb" => result.usb = true,
            "--no-vcam" => result.no_vcam = true,
            "--install-vcam" => result.install_vcam = true,
            "--uninstall-vcam" => result.uninstall_vcam = true,
            // Compatibilidad con comandos antiguos; ahora el QR se genera al iniciar.
            "--pair" => {}
            "--help" | "-h" => {
                println!(
                    "Uso: Camzu [--port 52183] [--token <64 hex>] [--host <IP LAN>] [--usb] [--no-vcam] [--install-vcam] [--uninstall-vcam]"
                );
                std::process::exit(0);
            }
            other => bail!("argumento desconocido: {other}"),
        }
        i += 1;
    }
    Ok(result)
}

/// Elige la IP LAN real, evitando adaptadores virtuales de VPN/VM.
fn pick_lan_ip() -> Option<Ipv4Addr> {
    let interfaces = if_addrs::get_if_addrs().ok()?;
    let mut candidates: Vec<(u8, String, Ipv4Addr)> = interfaces
        .into_iter()
        .filter_map(|interface| {
            let if_addrs::IfAddr::V4(v4) = interface.addr else {
                return None;
            };
            let ip = v4.ip;
            if ip.is_loopback() || ip.is_link_local() || !ip.is_private() {
                return None;
            }
            // En Windows if-addrs devuelve GUIDs en vez de nombres amigables,
            // así que priorizamos por red doméstica habitual. Se puede forzar
            // con --host si el PC tiene varias LAN.
            let octets = ip.octets();
            let score = if octets[0] == 192 && octets[1] == 168 && octets[2] == 1 {
                0
            } else if octets[0] == 10 {
                1
            } else if octets[0] == 172 && (16..=31).contains(&octets[1]) {
                2
            } else {
                3
            };
            info!("candidato IP {ip} (prioridad {score})");
            Some((score, interface.name, ip))
        })
        .collect();
    candidates.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
    candidates.into_iter().map(|(_, _, ip)| ip).next()
}

fn register_ui_fonts() {
    let mut collection = slint::fontique_012::shared_collection();
    let fonts: [&[u8]; 3] = [
        include_bytes!("../assets/fonts/pixelify_sans.ttf"),
        include_bytes!("../assets/fonts/silkscreen_regular.ttf"),
        include_bytes!("../assets/fonts/silkscreen_bold.ttf"),
    ];
    for font in fonts {
        let blob = slint::fontique_012::fontique::Blob::new(std::sync::Arc::new(font.to_vec()));
        collection.register_fonts(blob, None);
    }
}

fn main() -> Result<()> {
    tracing_subscriber::fmt::init();
    register_ui_fonts();
    let args = parse_args()?;
    let token_explicit = args.token.is_some();
    let token = args.token.unwrap_or_else(generate_token);

    let host = if args.usb {
        Ipv4Addr::LOCALHOST
    } else {
        args.host
            .or_else(pick_lan_ip)
            .unwrap_or(Ipv4Addr::LOCALHOST)
    };
    let bind_ip = if args.usb {
        Ipv4Addr::LOCALHOST
    } else {
        Ipv4Addr::UNSPECIFIED
    };
    let address = SocketAddr::from((bind_ip, args.port));

    info!(
        "El QR de emparejamiento se genera al iniciar con IP {host}:{}",
        args.port
    );
    info!("token inicial (se rota al generar el QR): {}", hex(&token));
    if args.usb {
        info!(
            "modo USB: ejecuta adb reverse tcp:{} tcp:{}",
            args.port, args.port
        );
    }

    #[cfg(windows)]
    let mut vcam = WindowsVirtualCamera::default();

    #[cfg(windows)]
    if args.install_vcam {
        WindowsVirtualCamera::install().context("no se pudo instalar la cámara virtual")?;
        info!("cámara virtual instalada: ejecuta Camzu sin --install-vcam");
        return Ok(());
    }
    #[cfg(not(windows))]
    if args.install_vcam {
        bail!("--install-vcam solo tiene efecto en Windows");
    }

    #[cfg(windows)]
    if args.uninstall_vcam {
        return vcam.unregister();
    }
    #[cfg(not(windows))]
    if args.uninstall_vcam {
        bail!("--uninstall-vcam solo tiene efecto en Windows");
    }

    // La cámara virtual se registra al arrancar para que exista antes de que
    // llegue el primer VideoConfig (si no, nunca habría un viewer). Fallos de
    // permiso o de versión de Windows degradan a preview sin cámara virtual.
    #[cfg(windows)]
    if !args.no_vcam {
        vcam.register();
    }

    let viewers: Arc<dyn Fn() -> u32 + Send + Sync> = {
        #[cfg(windows)]
        {
            Arc::new(WindowsVirtualCamera::viewers)
        }
        #[cfg(not(windows))]
        {
            Arc::new(|| 0u32)
        }
    };

    let server = Server::new(ServerConfig {
        bind_addr: address,
        token,
        device_name: "Camzu Desktop".into(),
    });
    #[cfg(windows)]
    let server = if args.no_vcam {
        server
    } else {
        server.with_vcam(Box::new(vcam))
    };

    ui::run(
        server,
        ui::UiContext {
            host: host.to_string(),
            port: args.port,
            rotate_token: !token_explicit,
            usb: args.usb,
            viewers,
        },
    )
}

fn hex(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        out.push_str(&format!("{byte:02x}"));
    }
    out
}
