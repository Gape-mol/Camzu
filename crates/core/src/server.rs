//! Servidor TCP del lado desktop (rol servidor del protocolo v0).

use std::{
    net::SocketAddr,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

use anyhow::{Context, Result};
use subtle::ConstantTimeEq;
use tokio::{
    io::{AsyncWriteExt, split},
    net::{TcpListener, TcpStream},
    sync::{Mutex, mpsc},
    time,
};
use tracing::{debug, info, warn};

use crate::{
    Frame,
    decode::{DecodeError, H264Decoder},
    protocol::{
        Bye, CAP_CONTROL, CAP_RESUME, Control, HelloAck, Message, Payload, Ping, Pong,
        ProtocolError, TOKEN_LEN, ack, bye, generate_token, read_message, write_message,
    },
};

const HELLO_TIMEOUT: Duration = Duration::from_secs(5);
const IDLE_TIMEOUT: Duration = Duration::from_secs(10);
const PING_INTERVAL: Duration = Duration::from_secs(3);
const RESUME_WINDOW: Duration = Duration::from_secs(60);
const KEYFRAME_COOLDOWN: Duration = Duration::from_millis(250);

#[derive(Debug, Clone)]
pub struct ServerConfig {
    pub bind_addr: SocketAddr,
    pub token: [u8; TOKEN_LEN],
    pub device_name: String,
}

#[derive(Debug, Clone)]
pub enum ServerEvent {
    Listening(SocketAddr),
    ClientConnected(SocketAddr),
    ClientDisconnected {
        reason: String,
    },
    DecodeError(String),
    /// Configuración de vídeo anunciada por el teléfono (puede cambiar en vivo).
    VideoConfig {
        width: u32,
        height: u32,
        fps: u32,
    },
    /// Nombre que anuncia el teléfono en el Hello.
    Device {
        name: String,
    },
    /// Bitrate estimado en kbit/s a partir de los bytes recibidos.
    Bitrate(u32),
    /// Latencia estimada extremo a extremo, calculada con el desfase de relojes
    /// de `Ping`/`Pong` y el PTS del frame.
    LatencyMs(u32),
}

#[derive(Debug, Clone)]
struct Session {
    id: u32,
    resume_token: [u8; TOKEN_LEN],
    disconnected_at: Instant,
}

/// Permite a la UI rotar el token de emparejamiento sin reiniciar el servidor.
#[derive(Debug, Clone)]
pub struct ServerHandle {
    token: Arc<Mutex<[u8; TOKEN_LEN]>>,
}

impl ServerHandle {
    /// Genera un token nuevo, invalida el anterior y devuelve el nuevo.
    pub async fn rotate_token(&self) -> [u8; TOKEN_LEN] {
        let token = generate_token();
        *self.token.lock().await = token;
        token
    }

    pub async fn current_token(&self) -> [u8; TOKEN_LEN] {
        *self.token.lock().await
    }
}

pub struct Server {
    config: ServerConfig,
    token: Arc<Mutex<[u8; TOKEN_LEN]>>,
}

impl Server {
    pub fn new(config: ServerConfig) -> Self {
        let token = Arc::new(Mutex::new(config.token));
        Self { config, token }
    }

    pub fn handle(&self) -> ServerHandle {
        ServerHandle {
            token: Arc::clone(&self.token),
        }
    }

    /// Acepta conexiones hasta que el listener falle o se cancele la tarea.
    pub async fn run(
        self,
        frames: mpsc::Sender<Frame>,
        events: mpsc::Sender<ServerEvent>,
    ) -> Result<()> {
        let listener = TcpListener::bind(self.config.bind_addr)
            .await
            .with_context(|| format!("no se pudo escuchar en {}", self.config.bind_addr))?;
        let local_addr = listener.local_addr()?;
        info!("escuchando en {local_addr}");
        let _ = events.send(ServerEvent::Listening(local_addr)).await;

        let busy = Arc::new(AtomicBool::new(false));
        let session = Arc::new(Mutex::new(None::<Session>));
        let next_session_id = Arc::new(std::sync::atomic::AtomicU32::new(1));

        loop {
            let (socket, peer) = listener.accept().await?;
            debug!("conexión entrante desde {peer}");
            let frames = frames.clone();
            let events = events.clone();
            let token = Arc::clone(&self.token);
            let device_name = self.config.device_name.clone();
            let busy = Arc::clone(&busy);
            let session = Arc::clone(&session);
            let next_session_id = Arc::clone(&next_session_id);
            tokio::spawn(async move {
                if let Err(err) = handle_connection(
                    socket,
                    peer,
                    token,
                    device_name,
                    busy,
                    session,
                    next_session_id,
                    frames,
                    events.clone(),
                )
                .await
                {
                    warn!("conexión de {peer} cerrada: {err:#}");
                    let _ = events
                        .send(ServerEvent::ClientDisconnected {
                            reason: format!("{err:#}"),
                        })
                        .await;
                }
            });
        }
    }
}

async fn send_bye<W>(writer: &mut W, reason: u8, msg: &str, seq: u32)
where
    W: tokio::io::AsyncWrite + Unpin,
{
    let bye = Message::new(Payload::Bye(Bye {
        reason,
        msg: msg.to_string(),
    }))
    .with_seq(seq);
    let _ = write_message(writer, &bye).await;
    let _ = writer.shutdown().await;
}

// Cada conexión necesita su propio estado; agruparlo en una struct para
// satisfacer clippy añadiría una indirección sin beneficio aquí.
#[allow(clippy::too_many_arguments)]
async fn handle_connection(
    socket: TcpStream,
    peer: SocketAddr,
    token: Arc<Mutex<[u8; TOKEN_LEN]>>,
    device_name: String,
    busy: Arc<AtomicBool>,
    session: Arc<Mutex<Option<Session>>>,
    next_session_id: Arc<std::sync::atomic::AtomicU32>,
    frames: mpsc::Sender<Frame>,
    events: mpsc::Sender<ServerEvent>,
) -> Result<()> {
    socket.set_nodelay(true)?;
    let (mut reader, mut writer) = split(socket);
    let mut buf = Vec::with_capacity(64 * 1024);
    // Contador de seq de esta dirección: el primer mensaje (HelloAck) usa 0.
    let mut outgoing_seq = 0u32;

    // 1. Handshake: un único Hello en 5 s.
    let hello = match time::timeout(HELLO_TIMEOUT, read_message(&mut reader, &mut buf)).await {
        Ok(Ok(msg)) => msg,
        Ok(Err(err)) => {
            debug!("hello inválido desde {peer}: {err}");
            return Ok(());
        }
        Err(_) => {
            warn!("timeout esperando Hello desde {peer}");
            return Ok(());
        }
    };
    let hello = match hello.payload {
        Payload::Hello(h) => h,
        _ => {
            send_bye(
                &mut writer,
                bye::PROTOCOL_ERROR,
                "se esperaba Hello",
                outgoing_seq,
            )
            .await;
            anyhow::bail!("se esperaba Hello");
        }
    };

    let mut ack = HelloAck {
        status: ack::OK,
        version: 0,
        capabilities: CAP_CONTROL | CAP_RESUME,
        session_id: 0,
        resume_token: [0; TOKEN_LEN],
        msg: String::new(),
    };

    let resuming = hello.auth_method == 1;
    let valid_resume = {
        let guard = session.lock().await;
        matches!(guard.as_ref(), Some(s)
            if s.id == hello.session_id
                && bool::from(s.resume_token.ct_eq(&hello.token))
                && s.disconnected_at.elapsed() < RESUME_WINDOW)
    };

    let expected_token = *token.lock().await;
    if !resuming && !bool::from(hello.token.ct_eq(&expected_token)) {
        ack.status = ack::INVALID_TOKEN;
        ack.msg = "token incorrecto o caducado".into();
    } else if resuming && !valid_resume {
        ack.status = ack::NEED_PAIRING;
        ack.msg = "la sesión expiró, escanea el QR otra vez".into();
    } else {
        let occupied = busy.load(Ordering::Acquire);
        if occupied && !valid_resume {
            ack.status = ack::BUSY;
            ack.msg = "ya hay un teléfono conectado".into();
        }
    }

    if resuming && valid_resume {
        // Un socket zombi que aún intentaba enviar frames debe irse.
        if let Some(old) = session.lock().await.as_mut() {
            old.resume_token = generate_token();
        }
    }

    if ack.status != ack::OK {
        info!("rechazando {peer}: status={} ({})", ack.status, ack.msg);
        write_message(
            &mut writer,
            &Message::new(Payload::HelloAck(ack)).with_seq(outgoing_seq),
        )
        .await?;
        writer.shutdown().await?;
        return Ok(());
    }

    let session_id = next_session_id.fetch_add(1, Ordering::Relaxed);
    let resume_token = generate_token();
    ack.session_id = session_id;
    ack.resume_token = resume_token;
    ack.msg = format!("Conectado a {device_name}");
    write_message(
        &mut writer,
        &Message::new(Payload::HelloAck(ack)).with_seq(outgoing_seq),
    )
    .await?;
    outgoing_seq = outgoing_seq.wrapping_add(1);
    if !resuming {
        // El token del QR es de un solo uso (§7.6 de PROTOCOL.md).
        *token.lock().await = [0u8; TOKEN_LEN];
    }
    busy.store(true, Ordering::Release);
    info!("teléfono conectado desde {peer}");
    let _ = events
        .send(ServerEvent::Device {
            name: hello.name.clone(),
        })
        .await;
    let _ = events.send(ServerEvent::ClientConnected(peer)).await;

    // 2. Bucle de streaming.
    let mut decoder: Option<H264Decoder> = None;
    let mut config_signature: Option<(u16, u16, Vec<u8>, Vec<u8>)> = None;
    // seq es por dirección y cuenta TODOS los mensajes (Pong/Control incluidos).
    let mut last_client_seq: Option<u32> = None;
    let mut waiting_idr = false;
    let mut last_keyframe_request = Instant::now() - KEYFRAME_COOLDOWN;
    let mut ping_id = 0u32;
    let mut bitrate_start = Instant::now();
    let mut bitrate_bytes = 0usize;
    let mut clock_offset_us: Option<i64> = None;
    let mut min_rtt_us = u64::MAX;
    let mut last_latency_report = Instant::now() - Duration::from_millis(500);
    let mut last_activity = Instant::now();
    let mut ping_interval = time::interval(PING_INTERVAL);
    ping_interval.tick().await; // el primer tick es inmediato

    let result = loop {
        if last_activity.elapsed() > IDLE_TIMEOUT {
            send_bye(&mut writer, bye::TIMEOUT, "sin actividad", outgoing_seq).await;
            break Ok(());
        }

        tokio::select! {
            msg = read_message(&mut reader, &mut buf) => {
                let msg = match msg {
                    Ok(m) => m,
                    Err(ProtocolError::TruncatedHeader(_)) | Err(ProtocolError::Io(_)) => {
                        break Ok(());
                    }
                    Err(err) => {
                        warn!("error de protocolo desde {peer}: {err}");
                        send_bye(&mut writer, err.bye_reason(), "error de protocolo", outgoing_seq).await;
                        break Ok(());
                    }
                };
                last_activity = Instant::now();
                if let Some(len) = msg.video_frame_len() {
                    bitrate_bytes += len;
                }
                if bitrate_start.elapsed() >= Duration::from_secs(1) {
                    let kbps = (bitrate_bytes as u32 * 8) / 1000;
                    let _ = events.send(ServerEvent::Bitrate(kbps)).await;
                    bitrate_start = Instant::now();
                    bitrate_bytes = 0;
                }
                debug!(
                    "recv {:?} seq={} flags={:#04x} len={}",
                    msg.message_type(),
                    msg.seq,
                    msg.flags,
                    msg.video_frame_len().unwrap_or(0)
                );

                if let Some(last) = last_client_seq
                    && msg.seq.wrapping_sub(last) != 1
                    && matches!(msg.payload, Payload::VideoFrame(_))
                {
                    waiting_idr = true;
                }
                last_client_seq = Some(msg.seq);

                match msg.payload {
                    Payload::Hello(_) => {
                        send_bye(&mut writer, bye::PROTOCOL_ERROR, "segundo Hello", outgoing_seq).await;
                        break Ok(());
                    }
                    Payload::VideoConfig(cfg) => {
                        let signature = (cfg.width, cfg.height, cfg.sps.clone(), cfg.pps.clone());
                        if config_signature.as_ref() != Some(&signature) {
                            match H264Decoder::new() {
                                Ok(mut d) => {
                                    d.configure(&cfg);
                                    decoder = Some(d);
                                    config_signature = Some(signature);
                                    waiting_idr = true;
                                    let fps = (u32::from(cfg.fps_num) / u32::from(cfg.fps_den).max(1)).max(1);
                                    let _ = events
                                        .send(ServerEvent::VideoConfig {
                                            width: u32::from(cfg.width),
                                            height: u32::from(cfg.height),
                                            fps,
                                        })
                                        .await;
                                    info!("video configurado: {}x{} @{} fps", cfg.width, cfg.height, fps);
                                }
                                Err(err) => {
                                    let _ = events.send(ServerEvent::DecodeError(err.to_string())).await;
                                    break Err(anyhow::anyhow!("no se pudo crear el decoder: {err}"));
                                }
                            }
                        } else if let Some(d) = decoder.as_mut() {
                            d.configure(&cfg);
                        }
                    }
                    Payload::VideoFrame(data) => {
                        let is_keyframe = (msg.flags & 0x01) != 0;
                        let has_param_sets = (msg.flags & 0x02) != 0;

                        if decoder.is_none() {
                            send_bye(&mut writer, bye::PROTOCOL_ERROR, "frame sin VideoConfig", outgoing_seq).await;
                            break Ok(());
                        }
                        if waiting_idr && !is_keyframe {
                            if last_keyframe_request.elapsed() >= KEYFRAME_COOLDOWN {
                                last_keyframe_request = Instant::now();
                                request_keyframe(&mut writer, outgoing_seq).await?;
                                outgoing_seq = outgoing_seq.wrapping_add(1);
                            }
                            continue;
                        }

                        let decoded = match decoder.as_mut() {
                            Some(d) => d.decode(&data, is_keyframe, has_param_sets, msg.timestamp_us),
                            None => {
                                send_bye(&mut writer, bye::PROTOCOL_ERROR, "frame sin VideoConfig", outgoing_seq).await;
                                break Ok(());
                            }
                        };
                        match decoded {
                            Ok(Some(frame)) => {
                                if is_keyframe {
                                    waiting_idr = false;
                                }
                                if let Some(offset) = clock_offset_us {
                                    let now = monotonic_us() as i64;
                                    let capture = msg.timestamp_us as i64 - offset;
                                    let latency_us = (now - capture).clamp(0, 60_000_000);
                                    debug!(
                                        "latencia: now={now} frame_ts={} offset={offset} capture={capture} us={latency_us}",
                                        msg.timestamp_us
                                    );
                                    if last_latency_report.elapsed() >= Duration::from_millis(500) {
                                        last_latency_report = Instant::now();
                                        let _ = events
                                            .send(ServerEvent::LatencyMs((latency_us / 1000) as u32))
                                            .await;
                                    }
                                }
                                // La UI es la única que puede ir lenta: si el canal
                                // está lleno, descartamos el frame decodificado.
                                if let Err(mpsc::error::TrySendError::Full(dropped)) =
                                    frames.try_send(frame)
                                {
                                    debug!("frame descartado: la UI no consume tan rápido");
                                    drop(dropped);
                                }
                            }
                            Ok(None) => {}
                            Err(DecodeError::MissingParameters) => {
                                waiting_idr = true;
                            }
                            Err(err) => {
                                warn!("error decodificando frame {}: {err}", msg.seq);
                                let _ = events
                                    .send(ServerEvent::DecodeError(err.to_string()))
                                    .await;
                            }
                        }
                    }
                    Payload::Ping(p) => {
                        let pong = Message::new(Payload::Pong(Pong {
                            ping_id: p.ping_id,
                            echo_time_us: p.send_time_us,
                            recv_time_us: monotonic_us(),
                        }))
                        .with_seq(outgoing_seq);
                        outgoing_seq = outgoing_seq.wrapping_add(1);
                        write_message(&mut writer, &pong).await?;
                    }
                    Payload::Pong(p) => {
                        // §11.2: t0 y t2 son del reloj del desktop; t1 (recv_time_us)
                        // es del teléfono. offset ≈ t1 - (t0 + t2)/2.
                        let t0 = p.echo_time_us;
                        let t1 = p.recv_time_us;
                        let t2 = monotonic_us();
                        let rtt = t2.saturating_sub(t0);
                        if rtt > 0 && rtt < min_rtt_us {
                            min_rtt_us = rtt;
                        }
                        if rtt <= min_rtt_us.saturating_mul(3) {
                            let sample = t1 as i64 - ((t0 as i128 + t2 as i128) / 2) as i64;
                            let smoothed = match clock_offset_us {
                                None => sample,
                                Some(previous) => previous + (sample - previous) / 10,
                            };
                            clock_offset_us = Some(smoothed);
                        }
                    }
                    Payload::Control(c) => {
                        // Un CONTROL con flag RESPONSE es la respuesta a nuestro
                        // RequestKeyframe: no se vuelve a responder (evita bucle).
                        if (msg.flags & 0x04) != 0 {
                            continue;
                        }
                        // Operaciones desconocidas: responder status=1 sin cerrar (§10.3).
                        let status = if c.op == 0x01 { 0 } else { 1 };
                        let response = Message::new(Payload::Control(Control {
                            op: c.op,
                            status,
                            request_id: c.request_id,
                            data: Vec::new(),
                        }))
                        .with_flags(0x04)
                        .with_seq(outgoing_seq);
                        outgoing_seq = outgoing_seq.wrapping_add(1);
                        write_message(&mut writer, &response).await?;
                    }
                    Payload::Bye(b) => {
                        info!("el teléfono se despidió: {} ({})", b.msg, b.reason);
                        break Ok(());
                    }
                    Payload::HelloAck(_) => {
                        send_bye(&mut writer, bye::PROTOCOL_ERROR, "HelloAck del cliente", outgoing_seq).await;
                        break Ok(());
                    }
                }
            }
            _ = ping_interval.tick() => {
                ping_id = ping_id.wrapping_add(1);
                let ping = Message::new(Payload::Ping(Ping {
                    ping_id,
                    send_time_us: monotonic_us(),
                }))
                .with_seq(outgoing_seq);
                outgoing_seq = outgoing_seq.wrapping_add(1);
                write_message(&mut writer, &ping).await?;
            }
        }
    };

    // 3. Cierre y liberación de sesión.
    busy.store(false, Ordering::Release);
    *session.lock().await = Some(Session {
        id: session_id,
        resume_token,
        disconnected_at: Instant::now(),
    });
    result
}

async fn request_keyframe<W>(writer: &mut W, seq: u32) -> Result<()>
where
    W: tokio::io::AsyncWrite + Unpin,
{
    use std::sync::atomic::{AtomicU32, Ordering};
    static NEXT_REQUEST: AtomicU32 = AtomicU32::new(1);
    let request_id = NEXT_REQUEST.fetch_add(1, Ordering::Relaxed);
    let control = Message::new(Payload::Control(Control {
        op: 0x01, // RequestKeyframe
        status: 0,
        request_id,
        data: Vec::new(),
    }))
    .with_seq(seq);
    write_message(writer, &control).await?;
    debug!("keyframe solicitado (request_id={request_id})");
    Ok(())
}

fn monotonic_us() -> u64 {
    static START: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
    let start = START.get_or_init(Instant::now);
    start.elapsed().as_micros() as u64
}
