//! Servidor TCP del lado desktop (rol servidor del protocolo v0).
//!
//! El reactor de tokio solo lee, parsea y reenvía access units. FFmpeg vive en
//! un hilo dedicado (`camzu-decode`) con una cola de un frame para que los
//! `Ping`/`Pong` nunca esperen a la decodificación.

use std::{
    collections::{HashMap, VecDeque},
    net::SocketAddr,
    sync::{
        Arc, Condvar, Mutex as StdMutex, MutexGuard,
        atomic::{AtomicBool, AtomicI64, AtomicU32, Ordering},
    },
    time::{Duration, Instant},
};

use anyhow::{Context, Result};
use subtle::ConstantTimeEq;
use tokio::{
    io::{AsyncWriteExt, split},
    net::{TcpListener, TcpStream},
    sync::{Mutex, mpsc, watch},
    time,
};
use tracing::{debug, info, warn};

use crate::{
    Frame, VirtualCamera,
    decode::{DecodeError, FrameTargets, H264Decoder, PREVIEW_MAX},
    protocol::{
        Bye, CAP_CONTROL, CAP_PAUSE, CAP_REMOTE_CONFIG, CAP_RESUME, Control, FLAG_KEYFRAME,
        FLAG_PARAM_SETS, FLAG_RESPONSE, HelloAck, Message, Payload, Ping, Pong, ProtocolError,
        TOKEN_LEN, ack, bye, control_op, generate_token, read_message, write_message,
    },
};

/// Cámara virtual compartida entre conexiones: el hilo `camzu-decode` es el
/// único que la bloquea, así que el mutex no se disputa.
pub type SharedVirtualCamera = Arc<StdMutex<Box<dyn VirtualCamera + Send>>>;

const HELLO_TIMEOUT: Duration = Duration::from_secs(5);
const IDLE_TIMEOUT: Duration = Duration::from_secs(10);
const PING_INTERVAL: Duration = Duration::from_secs(3);
const RESUME_WINDOW: Duration = Duration::from_secs(60);
const KEYFRAME_COOLDOWN: Duration = Duration::from_millis(250);
/// §10.3: una petición de control sin respuesta se marca fallida, pero no cierra.
const CONTROL_TIMEOUT: Duration = Duration::from_secs(2);
/// Valor interno (no viaja en el protocolo) para marcar "petición en vuelo".
pub const CONTROL_PENDING: u8 = 255;
/// Si tras pedir `Resume` no llega vídeo en este plazo, se reintenta.
const RESUME_VIDEO_TIMEOUT: Duration = Duration::from_secs(5);
const MAX_RESUME_RETRIES: u32 = 3;
/// Con el streaming activo y sin ningún frame en este plazo, se cierra la
/// conexión: el teléfono puede seguir respondiendo `Ping` con la cámara
/// bloqueada, y así la UI vuelve a «esperando» y el móvil puede reconectar.
const VIDEO_STALL_TIMEOUT: Duration = Duration::from_secs(10);
const LATENCY_INTERVAL: Duration = Duration::from_millis(500);
const NO_OFFSET: i64 = i64::MIN;

#[derive(Debug, Clone)]
pub struct ServerConfig {
    pub bind_addr: SocketAddr,
    pub token: [u8; TOKEN_LEN],
    pub device_name: String,
}

/// Configuración que el usuario eligió en el desktop. `None` significa que se
/// respeta lo que anuncie el móvil; se envía al teléfono solo cuando el usuario
/// toca un selector (y se reenvía al reconectar).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StreamSettings {
    pub width: u16,
    pub height: u16,
    pub fps: u16,
    /// 0 = automático (lo decide el encoder del teléfono).
    pub bitrate_bps: u32,
    /// 0 trasera, 1 frontal.
    pub lens: u8,
}

/// Interés agregado del desktop: si hay que transmitir, si se necesita la
/// copia RGBA para la vista previa y cuántas apps tienen abierta la cámara
/// virtual.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StreamRequest {
    pub streaming: bool,
    pub preview: bool,
    /// Consumidores con un stream abierto sobre la cámara virtual. Si es 0 no
    /// se decodifica YUV a resolución completa.
    pub vcam_viewers: u32,
    pub desired: Option<StreamSettings>,
}

impl Default for StreamRequest {
    fn default() -> Self {
        Self {
            streaming: true,
            preview: true,
            vcam_viewers: 0,
            desired: None,
        }
    }
}

/// Quién inició la desconexión. La UI lo usa para distinguir «Desconectar» del
/// PC de un cierre deliberado del teléfono; los cortes de red son `Error`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DisconnectOrigin {
    Phone,
    Pc,
    Error,
}

#[derive(Debug, Clone)]
pub enum ServerEvent {
    Listening(SocketAddr),
    ClientConnected(SocketAddr),
    ClientDisconnected {
        origin: DisconnectOrigin,
        reason: String,
    },
    DecodeError(String),
    /// Configuración de vídeo anunciada por el teléfono (puede cambiar en vivo).
    VideoConfig {
        width: u32,
        height: u32,
        fps: u32,
        bitrate_bps: u32,
    },
    /// El teléfono admite (o no) los cambios remotos de cámara.
    RemoteConfigSupported(bool),
    /// Resultado de un `SetVideoConfig`/`SetLens`; `status` sigue §10.3.
    StreamConfigResult {
        op: u8,
        status: u8,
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
    /// Estado de pausa confirmado por el teléfono. `supported = false` cuando
    /// el teléfono no anuncia `CAP_PAUSE`.
    StreamState {
        streaming: bool,
        supported: bool,
    },
}

#[derive(Debug, Clone)]
struct Session {
    id: u32,
    resume_token: [u8; TOKEN_LEN],
    disconnected_at: Instant,
}

/// Firma del `VideoConfig`: incluye fps para recrear la cámara virtual si cambia.
type ConfigSignature = (u16, u16, u16, u16, Vec<u8>, Vec<u8>);

/// Petición de control en vuelo. `streaming` solo se rellena para Pause/Resume.
struct PendingControl {
    op: u8,
    created: Instant,
    streaming: Option<bool>,
}

/// Permite a la UI rotar el token y publicar el interés de transmisión.
#[derive(Clone)]
pub struct ServerHandle {
    token: Arc<Mutex<[u8; TOKEN_LEN]>>,
    stream: watch::Sender<StreamRequest>,
    /// Contador de peticiones de desconexión; cada conexión lo observa.
    disconnect: watch::Sender<u64>,
    /// `true` mientras haya un teléfono autenticado. Evita registrar acks de
    /// cierre cuando no hay conexión (o esta aún está en el handshake).
    busy: Arc<AtomicBool>,
    /// Confirmaciones internas para el cierre de la ventana: se responden cuando
    /// el servidor ha escrito el `Bye`. No viajan por la red (§12.1).
    shutdown_acks: Arc<StdMutex<Vec<std::sync::mpsc::Sender<()>>>>,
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

    /// Pide al teléfono que transmita o que libere cámara/encoder.
    pub fn set_streaming(&self, streaming: bool) {
        self.stream.send_if_modified(|request| {
            if request.streaming == streaming {
                false
            } else {
                request.streaming = streaming;
                true
            }
        });
    }

    /// Activa o desactiva la conversión RGBA para la vista previa.
    pub fn set_preview(&self, preview: bool) {
        self.stream.send_if_modified(|request| {
            if request.preview == preview {
                false
            } else {
                request.preview = preview;
                true
            }
        });
    }

    /// Publica cuántas apps están consumiendo la cámara virtual. Lo calcula el
    /// backend (`SOURCE_START`/`SOURCE_STOP`); con 0 no se produce YUV completo.
    pub fn set_vcam_viewers(&self, viewers: u32) {
        self.stream.send_if_modified(|request| {
            if request.vcam_viewers == viewers {
                false
            } else {
                request.vcam_viewers = viewers;
                true
            }
        });
    }

    /// El usuario eligió resolución/fps/bitrate/cámara en Ajustes.
    pub fn set_stream_settings(&self, settings: StreamSettings) {
        self.stream.send_if_modified(|request| {
            if request.desired == Some(settings) {
                false
            } else {
                request.desired = Some(settings);
                true
            }
        });
    }

    /// Cierra la conexión del teléfono actual (botón «Desconectar»). Envía un
    /// `Bye` y olvida la sesión, así que el teléfono tendrá que volver a
    /// emparejarse con un QR nuevo. Sin teléfono conectado no hace nada.
    pub fn disconnect(&self) {
        self.disconnect
            .send_modify(|count| *count = count.wrapping_add(1));
    }

    /// Cierre de la ventana: pide desconexión y registra un ack que se responde
    /// cuando el `Bye` ya está escrito. Si no hay teléfono conectado se responde
    /// de inmediato. El llamado NO debe bloquear el event loop de la UI.
    pub fn request_shutdown(&self, ack: std::sync::mpsc::Sender<()>) {
        if !self.busy.load(Ordering::Acquire) {
            let _ = ack.send(());
            return;
        }
        if let Ok(mut acks) = self.shutdown_acks.lock() {
            acks.push(ack);
        }
        self.disconnect
            .send_modify(|count| *count = count.wrapping_add(1));
    }

    pub fn stream_request(&self) -> StreamRequest {
        *self.stream.borrow()
    }
}

pub struct Server {
    config: ServerConfig,
    token: Arc<Mutex<[u8; TOKEN_LEN]>>,
    stream: watch::Sender<StreamRequest>,
    disconnect: watch::Sender<u64>,
    busy: Arc<AtomicBool>,
    shutdown_acks: Arc<StdMutex<Vec<std::sync::mpsc::Sender<()>>>>,
    vcam: Option<SharedVirtualCamera>,
}

impl Server {
    pub fn new(config: ServerConfig) -> Self {
        let token = Arc::new(Mutex::new(config.token));
        let (stream, _) = watch::channel(StreamRequest::default());
        let (disconnect, _) = watch::channel(0u64);
        Self {
            config,
            token,
            stream,
            disconnect,
            busy: Arc::new(AtomicBool::new(false)),
            shutdown_acks: Arc::new(StdMutex::new(Vec::new())),
            vcam: None,
        }
    }

    /// Instala la cámara virtual. Debe registrarse al arrancar la app: el
    /// dispositivo tiene que existir antes de que llegue el primer `VideoConfig`
    /// para que una app pueda abrirlo y aparezca el primer viewer.
    pub fn with_vcam(mut self, vcam: Box<dyn VirtualCamera + Send>) -> Self {
        self.vcam = Some(Arc::new(StdMutex::new(vcam)));
        self
    }

    pub fn handle(&self) -> ServerHandle {
        ServerHandle {
            token: Arc::clone(&self.token),
            stream: self.stream.clone(),
            disconnect: self.disconnect.clone(),
            busy: Arc::clone(&self.busy),
            shutdown_acks: Arc::clone(&self.shutdown_acks),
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

        let busy = Arc::clone(&self.busy);
        busy.store(false, Ordering::Release);
        let shutdown_acks = Arc::clone(&self.shutdown_acks);
        let session = Arc::new(Mutex::new(None::<Session>));
        let next_session_id = Arc::new(AtomicU32::new(1));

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
            let stream = self.stream.subscribe();
            let disconnect = self.disconnect.subscribe();
            let vcam = self.vcam.clone();
            let shutdown_acks = Arc::clone(&shutdown_acks);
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
                    stream,
                    disconnect,
                    shutdown_acks,
                    vcam,
                )
                .await
                {
                    warn!("conexión de {peer} cerrada: {err:#}");
                    let _ = events
                        .send(ServerEvent::ClientDisconnected {
                            origin: DisconnectOrigin::Error,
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
    // En el runtime `current_thread` una escritura bloqueada detendría también
    // el keepalive y el cierre de la ventana (§12.1).
    let _ = time::timeout(Duration::from_millis(500), write_message(writer, &bye)).await;
    let _ = time::timeout(Duration::from_millis(100), writer.shutdown()).await;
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
    next_session_id: Arc<AtomicU32>,
    frames: mpsc::Sender<Frame>,
    events: mpsc::Sender<ServerEvent>,
    mut stream: watch::Receiver<StreamRequest>,
    mut disconnect: watch::Receiver<u64>,
    shutdown_acks: Arc<StdMutex<Vec<std::sync::mpsc::Sender<()>>>>,
    vcam: Option<SharedVirtualCamera>,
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
    let peer_caps = hello.capabilities;
    let supports_pause = peer_caps & CAP_PAUSE != 0;
    let supports_remote_config = peer_caps & CAP_REMOTE_CONFIG != 0;

    let mut ack = HelloAck {
        status: ack::OK,
        version: 0,
        capabilities: CAP_CONTROL | CAP_RESUME | CAP_PAUSE | CAP_REMOTE_CONFIG,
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
    let _ = events
        .send(ServerEvent::RemoteConfigSupported(supports_remote_config))
        .await;

    // 2. Hilo de decodificación propio para esta conexión.
    let clock_offset_us = Arc::new(AtomicI64::new(NO_OFFSET));
    let (signal_tx, mut signal_rx) = mpsc::channel::<DecodeSignal>(4);
    let queue = spawn_decode_thread(
        frames.clone(),
        events.clone(),
        signal_tx,
        Arc::clone(&clock_offset_us),
        vcam,
    )?;

    // 3. Estado inicial de transmisión tras el HelloAck.
    let mut sent_streaming: Option<bool> = None;
    let mut sent_settings: Option<StreamSettings> = None;
    let mut pending: HashMap<u32, PendingControl> = HashMap::new();
    let mut resume_deadline: Option<(Instant, u32)> = None;
    let mut video_since_resume = false;
    if supports_pause {
        let request = *stream.borrow_and_update();
        let request_id =
            send_stream_control(&mut writer, request.streaming, &mut outgoing_seq).await?;
        sent_streaming = Some(request.streaming);
        pending.insert(
            request_id,
            PendingControl {
                op: if request.streaming {
                    control_op::RESUME
                } else {
                    control_op::PAUSE
                },
                created: Instant::now(),
                streaming: Some(request.streaming),
            },
        );
        if request.streaming {
            resume_deadline = Some((Instant::now() + RESUME_VIDEO_TIMEOUT, 0));
            video_since_resume = false;
        }
        let _ = events
            .send(ServerEvent::StreamState {
                streaming: request.streaming,
                supported: true,
            })
            .await;
    } else {
        let _ = events
            .send(ServerEvent::StreamState {
                streaming: true,
                supported: false,
            })
            .await;
    }
    // Tras una reconexión se reenvía la configuración que eligió el usuario
    // (§10.2): el móvil la conserva en memoria y puede haberse reiniciado.
    let initial_request = *stream.borrow_and_update();
    if supports_remote_config && let Some(settings) = initial_request.desired {
        let config_id = send_video_config_control(&mut writer, settings, &mut outgoing_seq).await?;
        let lens_id = send_lens_control(&mut writer, settings.lens, &mut outgoing_seq).await?;
        track_settings(&mut pending, config_id, lens_id);
        sent_settings = Some(settings);
    }

    // 4. Bucle de streaming.
    // fps también entra en la firma: cambiar solo la tasa debe recrear el
    // media type de la cámara virtual (no basta con reescalar frames).
    let mut config_signature: Option<ConfigSignature> = None;
    let mut has_config = false;
    // Último frame recibido: un Pong sin vídeo reciente tiene un PTS viejo y
    // no sirve para estimar el desfase de relojes (§11.2).
    let mut last_video_at: Option<Instant> = None;
    // seq es por dirección y cuenta TODOS los mensajes (Pong/Control incluidos).
    let mut last_client_seq: Option<u32> = None;
    let mut waiting_idr = false;
    let mut last_keyframe_request = Instant::now() - KEYFRAME_COOLDOWN;
    let mut ping_id = 0u32;
    let mut bitrate_start = Instant::now();
    let mut bitrate_bytes = 0usize;
    let mut last_activity = Instant::now();
    let mut stream_changed_alive = supports_pause;
    let mut signals_alive = true;
    let mut ping_interval = time::interval(PING_INTERVAL);
    ping_interval.tick().await; // el primer tick es inmediato
    let mut disconnect_alive = true;
    let mut user_disconnect = false;
    let mut origin = DisconnectOrigin::Error;
    let mut end_reason = String::from("conexión cerrada");
    // Último momento con vídeo (o en que se pidió que volviera a haberlo).
    let mut video_stamp = Instant::now();

    // El bucle va dentro de un bloque async para que cualquier `?` (p. ej. un
    // error de escritura) salga del bloque y SIEMPRE pase por la limpieza de
    // abajo. Antes salía de la función con `busy = true`, y el teléfono recibía
    // «ya hay un teléfono conectado» al intentar reconectar.
    // Lectura en una tarea propia: `read_message` usa `read_exact` y NO es
    // cancel-safe. Dentro de `select!`, si otra rama ganaba a mitad de un
    // mensaje, se perdían bytes y el stream quedaba desincronizado. Con un canal
    // (`recv` sí es cancel-safe) la tarea siempre termina cada mensaje. El canal
    // es pequeño para que la presión llegue al teléfono vía TCP.
    let (msg_tx, mut msg_rx) = mpsc::channel::<Result<Message, ProtocolError>>(32);
    let reader_task = tokio::spawn(async move {
        let mut buf = buf;
        loop {
            let msg = read_message(&mut reader, &mut buf).await;
            let failed = msg.is_err();
            if msg_tx.send(msg).await.is_err() || failed {
                break;
            }
        }
    });

    let result: Result<()> = async {
    loop {
        if last_activity.elapsed() > IDLE_TIMEOUT {
            send_bye(&mut writer, bye::TIMEOUT, "sin actividad", outgoing_seq).await;
            end_reason = "el teléfono dejó de responder".into();
            break Ok(());
        }

        tokio::select! {
            msg = msg_rx.recv() => {
                let msg = match msg {
                    Some(Ok(m)) => m,
                    // La tarea lectora terminó sin error pendiente: socket cerrado.
                    None => break Ok(()),
                    Some(Err(ProtocolError::TruncatedHeader(_))) | Some(Err(ProtocolError::Io(_))) => {
                        break Ok(());
                    }
                    Some(Err(err)) => {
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
                        let signature = (
                            cfg.width,
                            cfg.height,
                            cfg.fps_num,
                            cfg.fps_den,
                            cfg.sps.clone(),
                            cfg.pps.clone(),
                        );
                        if config_signature.as_ref() != Some(&signature) {
                            waiting_idr = true;
                            queue.configure(cfg.clone());
                        }
                        config_signature = Some(signature);
                        // Un VideoConfig nuevo invalida el desfase anterior,
                        // aunque solo cambie el bitrate o los fps.
                        clock_offset_us.store(NO_OFFSET, Ordering::Relaxed);
                        last_video_at = None;
                        has_config = true;
                        let fps = (u32::from(cfg.fps_num) / u32::from(cfg.fps_den).max(1)).max(1);
                        // El móvil confirma el cambio de configuración con este
                        // mensaje aunque su respuesta de control se pierda.
                        let applied: Vec<u32> = pending
                            .iter()
                            .filter(|(_, control)| control.op == control_op::SET_VIDEO_CONFIG)
                            .map(|(id, _)| *id)
                            .collect();
                        for id in applied {
                            pending.remove(&id);
                            let _ = events
                                .send(ServerEvent::StreamConfigResult {
                                    op: control_op::SET_VIDEO_CONFIG,
                                    status: 0,
                                })
                                .await;
                        }
                        let _ = events
                            .send(ServerEvent::VideoConfig {
                                width: u32::from(cfg.width),
                                height: u32::from(cfg.height),
                                fps,
                                bitrate_bps: cfg.bitrate_bps,
                            })
                            .await;
                        info!("video configurado: {}x{} @{} fps", cfg.width, cfg.height, fps);
                    }
                    Payload::VideoFrame(data) => {
                        let is_keyframe = (msg.flags & FLAG_KEYFRAME) != 0;
                        let has_param_sets = (msg.flags & FLAG_PARAM_SETS) != 0;
                        last_video_at = Some(Instant::now());
                        video_stamp = Instant::now();

                        if !has_config {
                            send_bye(&mut writer, bye::PROTOCOL_ERROR, "frame sin VideoConfig", outgoing_seq).await;
                            break Ok(());
                        }
                        if waiting_idr && !is_keyframe {
                            maybe_request_keyframe(&mut writer, &mut outgoing_seq, &mut last_keyframe_request).await?;
                            continue;
                        }

                        let request = *stream.borrow();
                        let job = DecodeJob::Frame(DecodeFrame {
                            data,
                            keyframe: is_keyframe,
                            param_sets: has_param_sets,
                            timestamp_us: msg.timestamp_us,
                            preview: request.preview,
                            yuv: request.vcam_viewers > 0,
                        });
                        if !queue.push_frame(job) {
                            // El decodificador va por detrás: se descarta el frame
                            // nuevo y se espera a un IDR (§14.4).
                            waiting_idr = true;
                            maybe_request_keyframe(&mut writer, &mut outgoing_seq, &mut last_keyframe_request).await?;
                            continue;
                        }
                        if is_keyframe {
                            waiting_idr = false;
                            video_since_resume = true;
                            resume_deadline = None;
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
                        let current = clock_offset_us.load(Ordering::Relaxed);
                        let min_rtt = match current {
                            NO_OFFSET => u64::MAX,
                            _ => rtt.max(1),
                        };
                        let fresh_pts = last_video_at
                            .is_some_and(|at| at.elapsed() < Duration::from_secs(1));
                        if fresh_pts && rtt > 0 && rtt <= min_rtt.saturating_mul(3) {
                            let sample = t1 as i64 - ((t0 as i128 + t2 as i128) / 2) as i64;
                            let smoothed = match current {
                                NO_OFFSET => sample,
                                previous => previous + (sample - previous) / 10,
                            };
                            clock_offset_us.store(smoothed, Ordering::Relaxed);
                            debug!("pong t0={t0} t1={t1} t2={t2} rtt={rtt} offset={smoothed}");
                        }
                    }
                    Payload::Control(c) => {
                        if (msg.flags & FLAG_RESPONSE) != 0 {
                            if let Some(control) = pending.remove(&c.request_id) {
                                if let Some(wanted) = control.streaming {
                                    let _ = events
                                        .send(ServerEvent::StreamState {
                                            streaming: wanted,
                                            supported: c.status == 0,
                                        })
                                        .await;
                                } else {
                                    let _ = events
                                        .send(ServerEvent::StreamConfigResult {
                                            op: control.op,
                                            status: c.status,
                                        })
                                        .await;
                                }
                            }
                            continue;
                        }
                        // Operaciones desconocidas: responder status=1 sin cerrar (§10.3).
                        let status = if c.op == control_op::REQUEST_KEYFRAME { 0 } else { 1 };
                        send_control_response(
                            &mut writer,
                            c.op,
                            status,
                            c.request_id,
                            &mut outgoing_seq,
                        )
                        .await?;
                    }
                    Payload::Bye(b) => {
                        info!("el teléfono se despidió: {} ({})", b.msg, b.reason);
                        origin = DisconnectOrigin::Phone;
                        // Solo los motivos deliberados borran la sesión; un
                        // CAMERA_ERROR permite reanudar sin escanear el QR.
                        user_disconnect = bye::is_terminal(b.reason);
                        end_reason = if user_disconnect {
                            "el teléfono se desconectó".into()
                        } else {
                            format!("el teléfono se desconectó: {}", b.msg)
                        };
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

                if sent_streaming != Some(false) && video_stamp.elapsed() > VIDEO_STALL_TIMEOUT {
                    warn!("sin vídeo desde hace {VIDEO_STALL_TIMEOUT:?}: cerrando la conexión");
                    send_bye(&mut writer, bye::TIMEOUT, "sin vídeo", outgoing_seq).await;
                    end_reason = "no llegan frames del teléfono".into();
                    break Ok(());
                }

                if let Some((deadline, retries)) = resume_deadline
                    && Instant::now() >= deadline
                {
                    if retries < MAX_RESUME_RETRIES {
                        let request_id = send_stream_control(&mut writer, true, &mut outgoing_seq).await?;
                        pending.insert(
                            request_id,
                            PendingControl {
                                op: control_op::RESUME,
                                created: Instant::now(),
                                streaming: Some(true),
                            },
                        );
                        let backoff = RESUME_VIDEO_TIMEOUT * (1 << retries);
                        resume_deadline = Some((Instant::now() + backoff, retries + 1));
                        warn!("Resume sin vídeo; reintentando ({}/{MAX_RESUME_RETRIES})", retries + 1);
                    } else {
                        resume_deadline = None;
                        warn!("el teléfono no reanudó el vídeo tras varios intentos");
                    }
                }

                // §10.3: un control sin respuesta se marca fallido pero no cierra.
                let expired: Vec<(u32, u8, Option<bool>)> = pending
                    .iter()
                    .filter(|(_, control)| control.created.elapsed() >= CONTROL_TIMEOUT)
                    .map(|(id, control)| (*id, control.op, control.streaming))
                    .collect();
                for (id, op, streaming) in expired {
                    pending.remove(&id);
                    if let Some(wanted) = streaming {
                        let _ = events
                            .send(ServerEvent::StreamState {
                                streaming: wanted,
                                supported: false,
                            })
                            .await;
                    } else {
                        let _ = events
                            .send(ServerEvent::StreamConfigResult { op, status: 4 })
                            .await;
                    }
                }
            }
            changed = stream.changed(), if stream_changed_alive => {
                if changed.is_err() {
                    stream_changed_alive = false;
                    continue;
                }
                let request = *stream.borrow_and_update();
                let mut touched = false;
                if sent_streaming != Some(request.streaming) {
                    let request_id =
                        send_stream_control(&mut writer, request.streaming, &mut outgoing_seq).await?;
                    sent_streaming = Some(request.streaming);
                    pending.insert(
                        request_id,
                        PendingControl {
                            op: if request.streaming { control_op::RESUME } else { control_op::PAUSE },
                            created: Instant::now(),
                            streaming: Some(request.streaming),
                        },
                    );
                    touched = true;
                    if request.streaming {
                        video_stamp = Instant::now();
                        // El teléfono envía un VideoConfig nuevo; mientras tanto el
                        // desfase anterior (de la pausa) no es válido.
                        clock_offset_us.store(NO_OFFSET, Ordering::Relaxed);
                        last_video_at = None;
                        config_signature = None;
                        waiting_idr = true;
                        video_since_resume = false;
                        resume_deadline = Some((Instant::now() + RESUME_VIDEO_TIMEOUT, 0));
                    } else {
                        resume_deadline = None;
                    }
                    let _ = events
                        .send(ServerEvent::StreamState {
                            streaming: request.streaming,
                            supported: true,
                        })
                        .await;
                }
                if supports_remote_config && sent_settings != request.desired {
                    if let Some(settings) = request.desired {
                        let config_id =
                            send_video_config_control(&mut writer, settings, &mut outgoing_seq).await?;
                        let lens_id =
                            send_lens_control(&mut writer, settings.lens, &mut outgoing_seq).await?;
                        track_settings(&mut pending, config_id, lens_id);
                        sent_settings = request.desired;
                        touched = true;
                        let _ = events
                            .send(ServerEvent::StreamConfigResult {
                                op: control_op::SET_VIDEO_CONFIG,
                                status: CONTROL_PENDING, // la UI muestra «ACTUALIZANDO…»
                            })
                            .await;
                    } else {
                        sent_settings = None;
                    }
                }
                if !touched {
                    continue;
                }
            }
            changed = disconnect.changed(), if disconnect_alive => {
                if changed.is_err() {
                    disconnect_alive = false;
                    continue;
                }
                info!("desconexión pedida desde el PC");
                send_bye(&mut writer, bye::NORMAL, "desconectado desde el PC", outgoing_seq).await;
                user_disconnect = true;
                origin = DisconnectOrigin::Pc;
                end_reason = "desconectado desde el PC".into();
                break Ok(());
            }
            signal = signal_rx.recv(), if signals_alive => {
                match signal {
                    Some(DecodeSignal::NeedKeyframe) => {
                        waiting_idr = true;
                        maybe_request_keyframe(&mut writer, &mut outgoing_seq, &mut last_keyframe_request).await?;
                    }
                    None => signals_alive = false,
                }
            }
        }
        let _ = video_since_resume;
    }
    }
    .await;

    reader_task.abort();

    // 5. Cierre y liberación de sesión (también tras un error de red).
    queue.stop();
    busy.store(false, Ordering::Release);
    // El `Bye` ya se ha escrito (o se ha agotado el timeout): despertar a quien
    // esperaba cerrar la ventana, aunque la conexión haya fallado antes.
    if let Ok(mut acks) = shutdown_acks.lock() {
        for ack in acks.drain(..) {
            let _ = ack.send(());
        }
    }
    *session.lock().await = if user_disconnect {
        // «Desconectar» olvida la sesión: no se puede reanudar sin QR nuevo.
        None
    } else {
        Some(Session {
            id: session_id,
            resume_token,
            disconnected_at: Instant::now(),
        })
    };
    if result.is_ok() {
        // Los cierres limpios (Bye, timeout, desconexión manual) también
        // tienen que llegar a la UI; los errores los notifica `run`.
        let _ = events
            .send(ServerEvent::ClientDisconnected {
                origin,
                reason: end_reason,
            })
            .await;
    }
    result
}

async fn send_control_response<W>(
    writer: &mut W,
    op: u8,
    status: u8,
    request_id: u32,
    seq: &mut u32,
) -> Result<()>
where
    W: tokio::io::AsyncWrite + Unpin,
{
    let response = Message::new(Payload::Control(Control {
        op,
        status,
        request_id,
        data: Vec::new(),
    }))
    .with_flags(FLAG_RESPONSE)
    .with_seq(*seq);
    *seq = seq.wrapping_add(1);
    write_message(writer, &response).await?;
    Ok(())
}

/// Envía `Pause` o `Resume` y devuelve el `request_id` usado.
async fn send_stream_control<W>(writer: &mut W, streaming: bool, seq: &mut u32) -> Result<u32>
where
    W: tokio::io::AsyncWrite + Unpin,
{
    let request_id = next_request_id();
    let op = if streaming {
        control_op::RESUME
    } else {
        control_op::PAUSE
    };
    let control = Message::new(Payload::Control(Control {
        op,
        status: 0,
        request_id,
        data: Vec::new(),
    }))
    .with_seq(*seq);
    *seq = seq.wrapping_add(1);
    write_message(writer, &control).await?;
    debug!("stream: {}", if streaming { "resume" } else { "pause" });
    Ok(request_id)
}

/// `SetVideoConfig`: 12 bytes de datos (§10.2).
async fn send_video_config_control<W>(
    writer: &mut W,
    settings: StreamSettings,
    seq: &mut u32,
) -> Result<u32>
where
    W: tokio::io::AsyncWrite + Unpin,
{
    let request_id = next_request_id();
    let mut data = Vec::with_capacity(12);
    data.extend_from_slice(&settings.width.to_le_bytes());
    data.extend_from_slice(&settings.height.to_le_bytes());
    data.extend_from_slice(&settings.fps.to_le_bytes());
    data.extend_from_slice(&1u16.to_le_bytes());
    data.extend_from_slice(&settings.bitrate_bps.to_le_bytes());
    let control = Message::new(Payload::Control(Control {
        op: control_op::SET_VIDEO_CONFIG,
        status: 0,
        request_id,
        data,
    }))
    .with_seq(*seq);
    *seq = seq.wrapping_add(1);
    write_message(writer, &control).await?;
    debug!(
        "configuración remota: {}x{} @{} fps",
        settings.width, settings.height, settings.fps
    );
    Ok(request_id)
}

/// `SetLens`: 1 byte (0 trasera, 1 frontal).
async fn send_lens_control<W>(writer: &mut W, lens: u8, seq: &mut u32) -> Result<u32>
where
    W: tokio::io::AsyncWrite + Unpin,
{
    let request_id = next_request_id();
    let control = Message::new(Payload::Control(Control {
        op: control_op::SET_LENS,
        status: 0,
        request_id,
        data: vec![lens],
    }))
    .with_seq(*seq);
    *seq = seq.wrapping_add(1);
    write_message(writer, &control).await?;
    Ok(request_id)
}

async fn request_keyframe<W>(writer: &mut W, seq: &mut u32) -> Result<u32>
where
    W: tokio::io::AsyncWrite + Unpin,
{
    let request_id = next_request_id();
    let control = Message::new(Payload::Control(Control {
        op: control_op::REQUEST_KEYFRAME,
        status: 0,
        request_id,
        data: Vec::new(),
    }))
    .with_seq(*seq);
    *seq = seq.wrapping_add(1);
    write_message(writer, &control).await?;
    debug!("keyframe solicitado (request_id={request_id})");
    Ok(request_id)
}

async fn maybe_request_keyframe<W>(
    writer: &mut W,
    seq: &mut u32,
    last_request: &mut Instant,
) -> Result<()>
where
    W: tokio::io::AsyncWrite + Unpin,
{
    if last_request.elapsed() >= KEYFRAME_COOLDOWN {
        *last_request = Instant::now();
        request_keyframe(writer, seq).await?;
    }
    Ok(())
}

fn track_settings(pending: &mut HashMap<u32, PendingControl>, config_id: u32, lens_id: u32) {
    let now = Instant::now();
    pending.insert(
        config_id,
        PendingControl {
            op: control_op::SET_VIDEO_CONFIG,
            created: now,
            streaming: None,
        },
    );
    pending.insert(
        lens_id,
        PendingControl {
            op: control_op::SET_LENS,
            created: now,
            streaming: None,
        },
    );
}

fn next_request_id() -> u32 {
    static NEXT_REQUEST: AtomicU32 = AtomicU32::new(1);
    NEXT_REQUEST.fetch_add(1, Ordering::Relaxed)
}

fn monotonic_us() -> u64 {
    static START: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
    let start = START.get_or_init(Instant::now);
    start.elapsed().as_micros() as u64
}

enum DecodeSignal {
    NeedKeyframe,
}

struct DecodeFrame {
    data: Vec<u8>,
    keyframe: bool,
    param_sets: bool,
    timestamp_us: u64,
    preview: bool,
    /// Hay al menos un viewer de la cámara virtual.
    yuv: bool,
}

enum DecodeJob {
    Configure(crate::protocol::VideoConfig),
    Frame(DecodeFrame),
}

struct DecodeQueueInner {
    jobs: VecDeque<DecodeJob>,
    frame_queued: bool,
    closed: bool,
}

/// Cola de trabajos hacia el hilo de decodificación.
///
/// `Configure`/cierre son controles; para vídeo hay una ventana de **un** frame
/// pendiente (latest-wins). Un keyframe sustituye al frame pendiente; un
/// no-IDR que llega con la cola ocupada se descarta y el reactor pedirá IDR.
struct DecodeQueue {
    inner: StdMutex<DecodeQueueInner>,
    cv: Condvar,
}

impl DecodeQueue {
    fn new() -> Self {
        Self {
            inner: StdMutex::new(DecodeQueueInner {
                jobs: VecDeque::new(),
                frame_queued: false,
                closed: false,
            }),
            cv: Condvar::new(),
        }
    }

    fn lock(&self) -> MutexGuard<'_, DecodeQueueInner> {
        match self.inner.lock() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        }
    }

    fn configure(&self, config: crate::protocol::VideoConfig) {
        let mut guard = self.lock();
        guard.jobs.push_back(DecodeJob::Configure(config));
        drop(guard);
        self.cv.notify_one();
    }

    /// Encola un frame. Devuelve `false` si el frame nuevo se descarta.
    fn push_frame(&self, job: DecodeJob) -> bool {
        let mut guard = self.lock();
        let DecodeJob::Frame(ref frame) = job else {
            return false;
        };
        if guard.frame_queued {
            if !frame.keyframe {
                return false;
            }
            guard
                .jobs
                .retain(|queued| !matches!(queued, DecodeJob::Frame(_)));
        } else {
            guard.frame_queued = true;
        }
        guard.jobs.push_back(job);
        drop(guard);
        self.cv.notify_one();
        true
    }

    fn stop(&self) {
        let mut guard = self.lock();
        guard.jobs.clear();
        guard.frame_queued = false;
        guard.closed = true;
        drop(guard);
        self.cv.notify_all();
    }

    fn pop(&self) -> Option<DecodeJob> {
        let mut guard = self.lock();
        loop {
            if let Some(job) = guard.jobs.pop_front() {
                if matches!(job, DecodeJob::Frame(_)) {
                    guard.frame_queued = false;
                }
                return Some(job);
            }
            if guard.closed {
                return None;
            }
            guard = match self.cv.wait(guard) {
                Ok(guard) => guard,
                Err(poisoned) => poisoned.into_inner(),
            };
        }
    }
}

fn spawn_decode_thread(
    frames: mpsc::Sender<Frame>,
    events: mpsc::Sender<ServerEvent>,
    signals: mpsc::Sender<DecodeSignal>,
    clock_offset_us: Arc<AtomicI64>,
    vcam: Option<SharedVirtualCamera>,
) -> Result<Arc<DecodeQueue>> {
    let queue = Arc::new(DecodeQueue::new());
    let thread_queue = Arc::clone(&queue);
    std::thread::Builder::new()
        .name("camzu-decode".into())
        .spawn(move || decode_loop(thread_queue, frames, events, signals, clock_offset_us, vcam))
        .context("no se pudo crear el hilo camzu-decode")?;
    Ok(queue)
}

fn lock_camera(camera: &SharedVirtualCamera) -> MutexGuard<'_, Box<dyn VirtualCamera + Send>> {
    match camera.lock() {
        Ok(guard) => guard,
        Err(poisoned) => poisoned.into_inner(),
    }
}

fn decode_loop(
    queue: Arc<DecodeQueue>,
    frames: mpsc::Sender<Frame>,
    events: mpsc::Sender<ServerEvent>,
    signals: mpsc::Sender<DecodeSignal>,
    clock_offset_us: Arc<AtomicI64>,
    vcam: Option<SharedVirtualCamera>,
) {
    let mut decoder: Option<H264Decoder> = None;
    let mut size: Option<(u32, u32)> = None;
    let mut camera_ready = false;
    let mut last_latency = Instant::now() - LATENCY_INTERVAL;

    while let Some(job) = queue.pop() {
        match job {
            DecodeJob::Configure(config) => {
                size = Some((u32::from(config.width), u32::from(config.height)));
                if let Some(camera) = vcam.as_ref() {
                    let fps = if config.fps_den == 0 {
                        30
                    } else {
                        (u32::from(config.fps_num) / u32::from(config.fps_den)).max(1)
                    };
                    let mut camera = lock_camera(camera);
                    match camera.start(u32::from(config.width), u32::from(config.height), fps) {
                        Ok(()) => camera_ready = true,
                        Err(err) => {
                            // Degradación elegante: la preview sigue funcionando.
                            camera_ready = false;
                            warn!("no se pudo iniciar la cámara virtual: {err}");
                        }
                    }
                }
                match H264Decoder::new() {
                    Ok(mut new_decoder) => {
                        new_decoder.configure(&config);
                        decoder = Some(new_decoder);
                    }
                    Err(err) => {
                        decoder = None;
                        let _ = events.try_send(ServerEvent::DecodeError(err.to_string()));
                    }
                }
            }
            DecodeJob::Frame(frame) => {
                let Some(decoder) = decoder.as_mut() else {
                    let _ = signals.try_send(DecodeSignal::NeedKeyframe);
                    continue;
                };

                // Con consumidores se escribe directo en la cámara virtual; sin
                // ellos no se produce YUV a resolución completa.
                let mut camera = vcam.as_ref().map(lock_camera);
                let mut direct = if frame.yuv && camera_ready {
                    match (&mut camera, size) {
                        (Some(camera), Some((width, height))) => {
                            camera.begin_frame(width, height, frame.timestamp_us)
                        }
                        _ => None,
                    }
                } else {
                    None
                };
                let used_direct = direct.is_some();
                let targets = FrameTargets {
                    yuv: frame.yuv && camera_ready && !used_direct,
                    preview_max: frame.preview.then_some(PREVIEW_MAX),
                };
                let decoded = decoder.decode(
                    &frame.data,
                    frame.keyframe,
                    frame.param_sets,
                    frame.timestamp_us,
                    targets,
                    direct.as_mut(),
                );

                match decoded {
                    Ok(Some(decoded)) => {
                        if used_direct {
                            if let Some(camera) = camera.as_mut()
                                && let Err(err) = camera.commit_frame()
                            {
                                warn!("no se pudo publicar el frame en la cámara virtual: {err}");
                            }
                        } else if let Some(camera) = camera.as_mut()
                            && let Some(yuv) = decoded.yuv.as_ref()
                            && let Err(err) = camera.write_frame(yuv)
                        {
                            warn!("no se pudo escribir el frame en la cámara virtual: {err}");
                        }

                        let offset = clock_offset_us.load(Ordering::Relaxed);
                        if offset != NO_OFFSET && last_latency.elapsed() >= LATENCY_INTERVAL {
                            last_latency = Instant::now();
                            let now = monotonic_us() as i64;
                            let capture = frame.timestamp_us as i64 - offset;
                            let latency_us = (now - capture).clamp(0, 60_000_000);
                            debug!(
                                "latencia pts={} offset={offset} now={now} us={latency_us}",
                                frame.timestamp_us
                            );
                            let _ =
                                events.try_send(ServerEvent::LatencyMs((latency_us / 1000) as u32));
                        }
                        if let Some(preview) = decoded.preview
                            && let Err(mpsc::error::TrySendError::Full(dropped)) =
                                frames.try_send(preview)
                        {
                            debug!("frame descartado: la UI no consume tan rápido");
                            drop(dropped);
                        }
                    }
                    Ok(None) => {
                        if used_direct && let Some(camera) = camera.as_mut() {
                            camera.cancel_frame();
                        }
                    }
                    Err(DecodeError::MissingParameters) => {
                        if used_direct && let Some(camera) = camera.as_mut() {
                            camera.cancel_frame();
                        }
                        let _ = signals.try_send(DecodeSignal::NeedKeyframe);
                    }
                    Err(err) => {
                        if used_direct && let Some(camera) = camera.as_mut() {
                            camera.cancel_frame();
                        }
                        warn!("error decodificando frame: {err}");
                        let _ = events.try_send(ServerEvent::DecodeError(err.to_string()));
                    }
                }
            }
        }
    }

    if let Some(camera) = vcam.as_ref() {
        let _ = lock_camera(camera).stop();
    }
}
