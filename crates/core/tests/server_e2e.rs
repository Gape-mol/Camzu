//! Prueba de extremo a extremo del servidor con un stream H.264 real.
//! Generado con: ffmpeg -f lavfi -i testsrc2=size=128x96:rate=30 -t 1
//!   -c:v libx264 -preset ultrafast -g 15 -pix_fmt yuv420p -f h264 test.h264

use std::{
    net::SocketAddr,
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
        mpsc as std_mpsc,
    },
    time::Duration,
};

use camzu_core::{
    Frame, FrameBuffer, PixelFormat, VirtualCamera,
    protocol::{
        Bye, CAP_CONTROL, CAP_PAUSE, CAP_REMOTE_CONFIG, CAP_RESUME, Control, FLAG_RESPONSE, Hello,
        Message, Payload, TOKEN_LEN, VideoConfig, ack, bye, control_op, read_message,
        write_message,
    },
    server::{DisconnectOrigin, Server, ServerConfig, ServerEvent, StreamSettings},
};
use tokio::{net::TcpStream, sync::mpsc, time::timeout};

const SAMPLE: &[u8] = include_bytes!("data/test.h264");

/// Divide un stream Annex-B en NAL units (sin start code).
fn split_annex_b(data: &[u8]) -> Vec<&[u8]> {
    let mut starts = Vec::new();
    let mut i = 0;
    while i + 3 < data.len() {
        if data[i] == 0 && data[i + 1] == 0 && data[i + 2] == 1 {
            starts.push(i + 3);
            i += 3;
        } else if i + 4 < data.len()
            && data[i] == 0
            && data[i + 1] == 0
            && data[i + 2] == 0
            && data[i + 3] == 1
        {
            starts.push(i + 4);
            i += 4;
        } else {
            i += 1;
        }
    }
    starts.windows(2).map(|w| &data[w[0]..w[1]]).collect()
}

fn with_start_code(nal: &[u8]) -> Vec<u8> {
    let mut out = vec![0, 0, 0, 1];
    out.extend_from_slice(nal);
    out
}

/// Empareja y envía el stream de prueba completo por `stream`.
async fn connect_and_stream(stream: &mut TcpStream, token: [u8; TOKEN_LEN]) {
    let hello = Message::new(Payload::Hello(Hello {
        auth_method: 0,
        token,
        session_id: 0,
        min_version: 0,
        max_version: 0,
        capabilities: CAP_CONTROL | CAP_RESUME,
        name: "test".into(),
    }))
    .with_seq(0);
    write_message(stream, &hello).await.expect("enviar Hello");

    let mut buf = Vec::new();
    let ack = timeout(Duration::from_secs(2), read_message(stream, &mut buf))
        .await
        .expect("timeout esperando HelloAck")
        .expect("leer HelloAck");
    match ack.payload {
        Payload::HelloAck(a) => assert_eq!(a.status, ack::OK, "hello rechazado: {}", a.msg),
        _ => panic!("se esperaba HelloAck"),
    }

    let nals = split_annex_b(SAMPLE);
    let sps = nals
        .iter()
        .find(|n| n[0] & 0x1f == 7)
        .map(|n| n.to_vec())
        .expect("SPS");
    let pps = nals
        .iter()
        .find(|n| n[0] & 0x1f == 8)
        .map(|n| n.to_vec())
        .expect("PPS");

    let mut seq = 1u32;
    let config = Message::new(Payload::VideoConfig(VideoConfig {
        codec: 1,
        width: 128,
        height: 96,
        fps_num: 30,
        fps_den: 1,
        bitrate_bps: 500_000,
        rotation_deg: 0,
        sps: sps.clone(),
        pps: pps.clone(),
    }))
    .with_seq(seq);
    write_message(stream, &config)
        .await
        .expect("enviar VideoConfig");

    for nal in nals {
        let nal_type = nal[0] & 0x1f;
        if nal_type == 7 || nal_type == 8 {
            continue; // ya van en el keyframe
        }
        seq += 1;
        let is_idr = nal_type == 5;
        let mut payload = Vec::new();
        if is_idr {
            payload.extend(with_start_code(&sps));
            payload.extend(with_start_code(&pps));
        }
        payload.extend(with_start_code(nal));
        let flags = if is_idr { 0x03 } else { 0 };
        let frame_msg = Message::new(Payload::VideoFrame(payload))
            .with_seq(seq)
            .with_flags(flags)
            .with_timestamp(seq as u64 * 33_333);
        write_message(stream, &frame_msg)
            .await
            .expect("enviar VideoFrame");
    }
}

async fn serve(
    server: Server,
) -> (
    mpsc::Receiver<Frame>,
    SocketAddr,
    tokio::task::JoinHandle<anyhow::Result<()>>,
) {
    let (frames_tx, frames_rx) = mpsc::channel(1);
    let (events_tx, mut events_rx) = mpsc::channel(16);
    let handle = tokio::spawn(server.run(frames_tx, events_tx));

    let addr = loop {
        let event = timeout(Duration::from_secs(2), events_rx.recv())
            .await
            .expect("timeout esperando Listening")
            .expect("canal de eventos cerrado");
        if let ServerEvent::Listening(addr) = event {
            break addr;
        }
    };
    (frames_rx, addr, handle)
}

#[tokio::test]
async fn server_decodes_h264_to_rgba() {
    let token = [0x42u8; TOKEN_LEN];
    let (mut frames_rx, addr, server) = serve(Server::new(ServerConfig {
        bind_addr: "127.0.0.1:0".parse().unwrap(),
        token,
        device_name: "test".into(),
    }))
    .await;

    let mut stream = TcpStream::connect(addr)
        .await
        .expect("conectar al servidor");
    connect_and_stream(&mut stream, token).await;

    let frame = timeout(Duration::from_secs(5), frames_rx.recv())
        .await
        .expect("timeout esperando frame decodificado")
        .expect("canal de frames cerrado");
    assert_eq!(frame.width, 128);
    assert_eq!(frame.height, 96);
    // El canal de frames lleva la vista previa RGBA, no el frame YUV completo.
    assert_eq!(frame.format, PixelFormat::Rgba);
    assert_eq!(frame.strides[0], 128 * 4);
    assert_eq!(frame.planes[0].len(), 128 * 96 * 4);
    assert!(
        frame.planes[0].iter().any(|b| *b != 0),
        "frame completamente negro"
    );

    server.abort();
}

#[derive(Debug, Clone)]
struct Committed {
    width: u32,
    height: u32,
    format: PixelFormat,
    y: Vec<u8>,
    uv: Vec<u8>,
}

/// Cámara virtual de prueba: escribe directo en sus propios planos y guarda una
/// copia al publicar.
struct TestCamera {
    planes: [Vec<u8>; 3],
    size: (u32, u32),
    committed: Arc<Mutex<Option<Committed>>>,
    writes: Arc<AtomicUsize>,
}

impl TestCamera {
    fn new() -> (Self, Arc<Mutex<Option<Committed>>>, Arc<AtomicUsize>) {
        let committed = Arc::new(Mutex::new(None));
        let writes = Arc::new(AtomicUsize::new(0));
        (
            Self {
                planes: [Vec::new(), Vec::new(), Vec::new()],
                size: (0, 0),
                committed: Arc::clone(&committed),
                writes: Arc::clone(&writes),
            },
            committed,
            writes,
        )
    }
}

impl VirtualCamera for TestCamera {
    fn preferred_format(&self) -> PixelFormat {
        PixelFormat::Nv12
    }

    fn start(&mut self, width: u32, height: u32, _fps: u32) -> anyhow::Result<()> {
        self.size = (width, height);
        Ok(())
    }

    fn write_frame(&mut self, _frame: &Frame) -> anyhow::Result<()> {
        self.writes.fetch_add(1, Ordering::Relaxed);
        Ok(())
    }

    fn begin_frame(
        &mut self,
        width: u32,
        height: u32,
        _timestamp_us: u64,
    ) -> Option<FrameBuffer<'_>> {
        let width = width.max(self.size.0);
        let height = height.max(self.size.1);
        self.size = (width, height);
        self.planes[0].resize(width as usize * height as usize, 0);
        self.planes[1].resize(width as usize * (height as usize).div_ceil(2), 0);
        self.planes[2].clear();
        let [y, uv, empty] = &mut self.planes;
        Some(FrameBuffer {
            width,
            height,
            format: PixelFormat::Nv12,
            full_range: false,
            timestamp_us: 0,
            planes: [y, uv, empty],
            strides: [width as usize, width as usize, 0],
        })
    }

    fn commit_frame(&mut self) -> anyhow::Result<()> {
        let (width, height) = self.size;
        *self.committed.lock().expect("mutex") = Some(Committed {
            width,
            height,
            format: PixelFormat::Nv12,
            y: self.planes[0].clone(),
            uv: self.planes[1].clone(),
        });
        Ok(())
    }

    fn cancel_frame(&mut self) {}

    fn stop(&mut self) -> anyhow::Result<()> {
        Ok(())
    }
}

#[tokio::test]
async fn viewers_enable_direct_nv12_into_vcam() {
    let token = [0x43u8; TOKEN_LEN];
    let (camera, committed, writes) = TestCamera::new();
    let server = Server::new(ServerConfig {
        bind_addr: "127.0.0.1:0".parse().unwrap(),
        token,
        device_name: "test".into(),
    })
    .with_vcam(Box::new(camera));
    let handle = server.handle();
    handle.set_vcam_viewers(1);

    let (mut frames_rx, addr, server_task) = serve(server).await;
    let mut stream = TcpStream::connect(addr)
        .await
        .expect("conectar al servidor");
    connect_and_stream(&mut stream, token).await;

    let mut committed_frame = None;
    for _ in 0..40 {
        if let Some(frame) = committed.lock().expect("mutex").clone() {
            committed_frame = Some(frame);
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let frame = committed_frame.expect("la cámara virtual no recibió ningún frame");
    assert_eq!(frame.width, 128);
    assert_eq!(frame.height, 96);
    assert_eq!(frame.format, PixelFormat::Nv12);
    assert_eq!(frame.y.len(), 128 * 96);
    assert_eq!(frame.uv.len(), 128 * 48);
    assert!(frame.y.iter().any(|b| *b != 0), "Y completamente negro");
    assert_eq!(
        writes.load(Ordering::Relaxed),
        0,
        "no debería usarse la ruta con copia intermedia"
    );

    // La preview sigue llegando aunque el YUV vaya a la cámara virtual.
    let preview = timeout(Duration::from_secs(2), frames_rx.recv())
        .await
        .expect("timeout esperando preview")
        .expect("canal cerrado");
    assert_eq!(preview.format, PixelFormat::Rgba);

    server_task.abort();
}

#[tokio::test]
async fn without_viewers_no_yuv_is_produced() {
    let token = [0x44u8; TOKEN_LEN];
    let (camera, committed, writes) = TestCamera::new();
    let server = Server::new(ServerConfig {
        bind_addr: "127.0.0.1:0".parse().unwrap(),
        token,
        device_name: "test".into(),
    })
    .with_vcam(Box::new(camera));

    let (_frames_rx, addr, server_task) = serve(server).await;
    let mut stream = TcpStream::connect(addr)
        .await
        .expect("conectar al servidor");
    connect_and_stream(&mut stream, token).await;

    tokio::time::sleep(Duration::from_millis(500)).await;
    assert!(
        committed.lock().expect("mutex").is_none(),
        "no debería publicarse YUV sin consumidores"
    );
    assert_eq!(writes.load(Ordering::Relaxed), 0);

    server_task.abort();
}

/// «Desconectar» en el PC: el teléfono recibe un `Bye` y la UI recibe
/// `ClientDisconnected` (antes los cierres limpios no avisaban a la UI).
#[tokio::test]
async fn desktop_disconnect_sends_bye_and_notifies_ui() {
    let token = [0x24u8; TOKEN_LEN];
    let server = Server::new(ServerConfig {
        bind_addr: "127.0.0.1:0".parse().unwrap(),
        token,
        device_name: "Camzu test".into(),
    });
    let handle = server.handle();
    let (frames_tx, _frames_rx) = mpsc::channel(1);
    let (events_tx, mut events_rx) = mpsc::channel(16);
    tokio::spawn(server.run(frames_tx, events_tx));

    let addr = loop {
        let event = timeout(Duration::from_secs(2), events_rx.recv())
            .await
            .expect("timeout esperando Listening")
            .expect("canal de eventos cerrado");
        if let ServerEvent::Listening(addr) = event {
            break addr;
        }
    };

    let mut stream = TcpStream::connect(addr).await.expect("conectar");
    let hello = Message::new(Payload::Hello(Hello {
        auth_method: 0,
        token,
        session_id: 0,
        min_version: 0,
        max_version: 0,
        capabilities: CAP_CONTROL | CAP_RESUME,
        name: "test".into(),
    }))
    .with_seq(0);
    write_message(&mut stream, &hello).await.expect("Hello");
    let mut buf = Vec::new();
    let ack = timeout(Duration::from_secs(2), read_message(&mut stream, &mut buf))
        .await
        .expect("timeout HelloAck")
        .expect("leer HelloAck");
    assert!(matches!(ack.payload, Payload::HelloAck(ref a) if a.status == ack::OK));

    // Esperar a que la UI vea la conexión antes de desconectar.
    loop {
        let event = timeout(Duration::from_secs(2), events_rx.recv())
            .await
            .expect("timeout esperando ClientConnected")
            .expect("canal de eventos cerrado");
        if matches!(event, ServerEvent::ClientConnected(_)) {
            break;
        }
    }

    handle.disconnect();

    let bye = loop {
        let msg = timeout(Duration::from_secs(2), read_message(&mut stream, &mut buf))
            .await
            .expect("timeout esperando Bye")
            .expect("leer mensaje");
        if let Payload::Bye(b) = msg.payload {
            break b;
        }
    };
    assert_eq!(bye.reason, 0);

    let reason = loop {
        let event = timeout(Duration::from_secs(2), events_rx.recv())
            .await
            .expect("timeout esperando ClientDisconnected")
            .expect("canal de eventos cerrado");
        if let ServerEvent::ClientDisconnected { origin, reason } = event {
            assert_eq!(origin, DisconnectOrigin::Pc);
            break reason;
        }
    };
    assert!(reason.contains("PC"), "motivo inesperado: {reason}");
}

/// El teléfono envía `Bye(NORMAL)`: el desktop deja de transmitir, avisa a la
/// UI con `origin = Phone` y olvida la sesión (el `resume_token` ya no sirve).
#[tokio::test]
async fn phone_disconnect_invalidates_session_and_notifies_ui() {
    let token = [0x35u8; TOKEN_LEN];
    let server = Server::new(ServerConfig {
        bind_addr: "127.0.0.1:0".parse().unwrap(),
        token,
        device_name: "Camzu test".into(),
    });
    let (frames_tx, _frames_rx) = mpsc::channel(1);
    let (events_tx, mut events_rx) = mpsc::channel(16);
    tokio::spawn(server.run(frames_tx, events_tx));

    let addr = loop {
        let event = timeout(Duration::from_secs(2), events_rx.recv())
            .await
            .expect("timeout esperando Listening")
            .expect("canal de eventos cerrado");
        if let ServerEvent::Listening(addr) = event {
            break addr;
        }
    };

    let mut stream = TcpStream::connect(addr).await.expect("conectar");
    let hello = Message::new(Payload::Hello(Hello {
        auth_method: 0,
        token,
        session_id: 0,
        min_version: 0,
        max_version: 0,
        capabilities: CAP_CONTROL | CAP_RESUME,
        name: "test".into(),
    }))
    .with_seq(0);
    write_message(&mut stream, &hello).await.expect("Hello");
    let mut buf = Vec::new();
    let ack = timeout(Duration::from_secs(2), read_message(&mut stream, &mut buf))
        .await
        .expect("timeout HelloAck")
        .expect("leer HelloAck");
    let Payload::HelloAck(hello_ack) = ack.payload else {
        panic!("se esperaba HelloAck");
    };
    assert_eq!(hello_ack.status, ack::OK);

    loop {
        let event = timeout(Duration::from_secs(2), events_rx.recv())
            .await
            .expect("timeout esperando ClientConnected")
            .expect("canal de eventos cerrado");
        if matches!(event, ServerEvent::ClientConnected(_)) {
            break;
        }
    }

    let bye = Message::new(Payload::Bye(Bye {
        reason: bye::NORMAL,
        msg: "desconectado desde el móvil".into(),
    }))
    .with_seq(1);
    write_message(&mut stream, &bye)
        .await
        .expect("Bye del teléfono");

    let origin = loop {
        let event = timeout(Duration::from_secs(2), events_rx.recv())
            .await
            .expect("timeout esperando ClientDisconnected")
            .expect("canal de eventos cerrado");
        if let ServerEvent::ClientDisconnected { origin, reason } = event {
            assert!(reason.contains("teléfono"), "motivo inesperado: {reason}");
            break origin;
        }
    };
    assert_eq!(origin, DisconnectOrigin::Phone);

    // La sesión se olvidó: una reanudación con el token anterior se rechaza.
    let mut resume = TcpStream::connect(addr).await.expect("reconectar");
    let hello = Message::new(Payload::Hello(Hello {
        auth_method: 1,
        token: hello_ack.resume_token,
        session_id: hello_ack.session_id,
        min_version: 0,
        max_version: 0,
        capabilities: CAP_CONTROL | CAP_RESUME,
        name: "test".into(),
    }))
    .with_seq(0);
    write_message(&mut resume, &hello)
        .await
        .expect("Hello de reanudación");
    let ack = timeout(Duration::from_secs(2), read_message(&mut resume, &mut buf))
        .await
        .expect("timeout HelloAck de reanudación")
        .expect("leer HelloAck");
    assert!(matches!(ack.payload, Payload::HelloAck(ref a) if a.status == ack::NEED_PAIRING));
}

/// Cerrar la ventana: `request_shutdown` confirma por un canal interno que el
/// `Bye` ya se escribió, sin bloquear al llamador.
#[tokio::test]
async fn close_window_ack_waits_for_bye() {
    let token = [0x46u8; TOKEN_LEN];
    let server = Server::new(ServerConfig {
        bind_addr: "127.0.0.1:0".parse().unwrap(),
        token,
        device_name: "Camzu test".into(),
    });
    let handle = server.handle();
    let (frames_tx, _frames_rx) = mpsc::channel(1);
    let (events_tx, mut events_rx) = mpsc::channel(16);
    tokio::spawn(server.run(frames_tx, events_tx));

    let addr = loop {
        let event = timeout(Duration::from_secs(2), events_rx.recv())
            .await
            .expect("timeout esperando Listening")
            .expect("canal de eventos cerrado");
        if let ServerEvent::Listening(addr) = event {
            break addr;
        }
    };

    let mut stream = TcpStream::connect(addr).await.expect("conectar");
    let hello = Message::new(Payload::Hello(Hello {
        auth_method: 0,
        token,
        session_id: 0,
        min_version: 0,
        max_version: 0,
        capabilities: CAP_CONTROL | CAP_RESUME,
        name: "test".into(),
    }))
    .with_seq(0);
    write_message(&mut stream, &hello).await.expect("Hello");
    let mut buf = Vec::new();
    let ack = timeout(Duration::from_secs(2), read_message(&mut stream, &mut buf))
        .await
        .expect("timeout HelloAck")
        .expect("leer HelloAck");
    assert!(matches!(ack.payload, Payload::HelloAck(ref a) if a.status == ack::OK));
    loop {
        let event = timeout(Duration::from_secs(2), events_rx.recv())
            .await
            .expect("timeout esperando ClientConnected")
            .expect("canal de eventos cerrado");
        if matches!(event, ServerEvent::ClientConnected(_)) {
            break;
        }
    }

    let (ack_tx, ack_rx) = std_mpsc::channel();
    handle.request_shutdown(ack_tx);
    let bye = timeout(Duration::from_secs(2), read_message(&mut stream, &mut buf))
        .await
        .expect("timeout esperando Bye")
        .expect("leer Bye");
    assert!(matches!(bye.payload, Payload::Bye(ref b) if b.reason == bye::NORMAL));
    ack_rx
        .recv_timeout(Duration::from_millis(500))
        .expect("el servidor debía confirmar el cierre");
}

#[tokio::test]
async fn remote_settings_flow_sends_controls_and_applies_video_config() {
    let token = [0x71u8; TOKEN_LEN];
    let server = Server::new(ServerConfig {
        bind_addr: "127.0.0.1:0".parse().unwrap(),
        token,
        device_name: "Camzu test".into(),
    });
    let handle = server.handle();
    let (frames_tx, _frames_rx) = mpsc::channel(1);
    let (events_tx, mut events_rx) = mpsc::channel(16);
    tokio::spawn(server.run(frames_tx, events_tx));

    let addr = loop {
        let event = timeout(Duration::from_secs(2), events_rx.recv())
            .await
            .expect("timeout esperando Listening")
            .expect("canal de eventos cerrado");
        if let ServerEvent::Listening(addr) = event {
            break addr;
        }
    };

    let mut stream = TcpStream::connect(addr).await.expect("conectar");
    let hello = Message::new(Payload::Hello(Hello {
        auth_method: 0,
        token,
        session_id: 0,
        min_version: 0,
        max_version: 0,
        capabilities: CAP_CONTROL | CAP_RESUME | CAP_PAUSE | CAP_REMOTE_CONFIG,
        name: "test".into(),
    }))
    .with_seq(0);
    write_message(&mut stream, &hello).await.expect("Hello");
    let mut buf = Vec::new();
    let ack = timeout(Duration::from_secs(2), read_message(&mut stream, &mut buf))
        .await
        .expect("timeout HelloAck")
        .expect("leer HelloAck");
    assert!(matches!(ack.payload, Payload::HelloAck(ref a) if a.status == ack::OK));
    loop {
        let event = timeout(Duration::from_secs(2), events_rx.recv())
            .await
            .expect("timeout esperando ClientConnected")
            .expect("canal de eventos cerrado");
        if matches!(event, ServerEvent::ClientConnected(_)) {
            break;
        }
    }

    handle.set_stream_settings(StreamSettings {
        width: 1280,
        height: 720,
        fps: 30,
        bitrate_bps: 4_000_000,
        lens: 1,
    });

    let mut got_config = false;
    let mut got_lens = false;
    for _ in 0..10 {
        let msg = timeout(Duration::from_secs(2), read_message(&mut stream, &mut buf))
            .await
            .expect("timeout esperando Control")
            .expect("leer Control");
        if let Payload::Control(c) = msg.payload {
            if msg.flags & FLAG_RESPONSE != 0 {
                continue;
            }
            let response = Message::new(Payload::Control(Control {
                op: c.op,
                status: 0,
                request_id: c.request_id,
                data: Vec::new(),
            }))
            .with_flags(FLAG_RESPONSE)
            .with_seq(1);
            write_message(&mut stream, &response)
                .await
                .expect("respuesta");
            match c.op {
                control_op::SET_VIDEO_CONFIG => {
                    assert_eq!(c.data.len(), 12);
                    assert_eq!(&c.data[0..2], &1280u16.to_le_bytes());
                    assert_eq!(&c.data[2..4], &720u16.to_le_bytes());
                    assert_eq!(&c.data[4..6], &30u16.to_le_bytes());
                    assert_eq!(&c.data[8..12], &4_000_000u32.to_le_bytes());
                    got_config = true;
                }
                control_op::SET_LENS => {
                    assert_eq!(c.data, vec![1]);
                    got_lens = true;
                }
                _ => {}
            }
        }
        if got_config && got_lens {
            break;
        }
    }
    assert!(got_config, "no llegó SetVideoConfig");
    assert!(got_lens, "no llegó SetLens");

    let applied = Message::new(Payload::VideoConfig(VideoConfig {
        codec: 1,
        width: 1280,
        height: 720,
        fps_num: 30,
        fps_den: 1,
        bitrate_bps: 4_000_000,
        rotation_deg: 0,
        sps: vec![0x67, 0x00],
        pps: vec![0x68, 0x00],
    }))
    .with_seq(2);
    write_message(&mut stream, &applied)
        .await
        .expect("VideoConfig");

    let mut saw_result = false;
    let mut saw_bitrate = false;
    for _ in 0..8 {
        let event = timeout(Duration::from_secs(2), events_rx.recv())
            .await
            .expect("timeout esperando eventos")
            .expect("canal de eventos cerrado");
        match event {
            ServerEvent::StreamConfigResult { op, status } => {
                if status == 255 {
                    // Evento interno «en vuelo»; esperamos el resultado real.
                    continue;
                }
                assert_eq!(status, 0);
                if op == control_op::SET_VIDEO_CONFIG {
                    saw_result = true;
                }
            }
            ServerEvent::VideoConfig { bitrate_bps, .. } => {
                assert_eq!(bitrate_bps, 4_000_000);
                saw_bitrate = true;
            }
            _ => {}
        }
        if saw_result && saw_bitrate {
            break;
        }
    }
    assert!(saw_result, "no se publicó el resultado del cambio");
    assert!(saw_bitrate, "el evento VideoConfig no trajo el bitrate");
}
