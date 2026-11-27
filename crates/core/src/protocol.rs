//! Framing y mensajes del protocolo v0. Ver `docs/PROTOCOL.md` (fuente de verdad).
//!
//! Todos los enteros son little-endian. La cabecera mide 24 bytes y va seguida
//! de `payload_len` bytes. El escritor hace un único `write_all` por mensaje.

use std::io;

use thiserror::Error;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

pub const MAGIC: [u8; 2] = [0x43, 0x5A]; // "CZ"
pub const VERSION: u8 = 0;
pub const HEADER_LEN: u16 = 24;
pub const MAX_HEADER_LEN: u16 = 64;
pub const MAX_PAYLOAD: usize = 4 * 1024 * 1024;
pub const MAX_HELLO: usize = 512;
pub const MAX_HELLO_ACK: usize = 512;
pub const MAX_VIDEO_CONFIG: usize = 4096;
pub const MAX_VIDEO_FRAME: usize = 4 * 1024 * 1024;
pub const MAX_CONTROL: usize = 4096;
pub const MAX_PING: usize = 32;
pub const MAX_PONG: usize = 32;
pub const MAX_BYE: usize = 256;
pub const DEFAULT_PORT: u16 = 52183;
pub const TOKEN_LEN: usize = 32;

/// Capacidades negociadas en el handshake (§7.5).
pub const CAP_CONTROL: u32 = 0x0002;
pub const CAP_RESUME: u32 = 0x0004;
/// El receptor acepta `Control(Pause)` y `Control(Resume)` (§10.2).
pub const CAP_PAUSE: u32 = 0x0008;
/// El receptor acepta `SetVideoConfig` y `SetLens` (§10.2).
pub const CAP_REMOTE_CONFIG: u32 = 0x0010;

/// Operaciones de `Control` (§10.2).
pub mod control_op {
    pub const REQUEST_KEYFRAME: u8 = 0x01;
    /// Desktop → teléfono: liberar cámara y encoder sin cerrar la sesión.
    pub const PAUSE: u8 = 0x02;
    /// Desktop → teléfono: volver a arrancar cámara y encoder.
    pub const RESUME: u8 = 0x03;
    /// Desktop → teléfono: 0 trasera, 1 frontal (1 byte de datos).
    pub const SET_LENS: u8 = 0x12;
    /// Desktop → teléfono: w/h/fps/bitrate (12 bytes de datos).
    pub const SET_VIDEO_CONFIG: u8 = 0x20;
}

/// Genera un token de emparejamiento o de reanudación con el CSPRNG del SO.
pub fn generate_token() -> [u8; TOKEN_LEN] {
    let mut token = [0u8; TOKEN_LEN];
    if getrandom::fill(&mut token).is_err() {
        // Sin CSPRNG no hay emparejamiento seguro: preferimos un token
        // claramente inválido antes que uno predecible.
        return [0xFF; TOKEN_LEN];
    }
    token
}

/// Flags de `VideoFrame` (§4.2).
pub const FLAG_KEYFRAME: u8 = 0x01;
pub const FLAG_PARAM_SETS: u8 = 0x02;
pub const FLAG_RESPONSE: u8 = 0x04;

/// Motivos de `Bye` (§12.2).
pub mod bye {
    pub const NORMAL: u8 = 0;
    pub const APP_QUIT: u8 = 1;
    pub const TIMEOUT: u8 = 2;
    pub const PROTOCOL_ERROR: u8 = 3;
    pub const UNKNOWN_TYPE: u8 = 4;
    pub const PAYLOAD_TOO_LARGE: u8 = 5;
    pub const AUTH_FAILED: u8 = 6;
    pub const CAMERA_ERROR: u8 = 7;
    pub const SHUTDOWN: u8 = 8;
    pub const REPLACED: u8 = 9;
    pub const INTERNAL: u8 = 10;

    /// Un `Bye` con estos motivos es una desconexión deliberada: el receptor
    /// invalida la sesión (no admite `resume`) y no programa reconexión (§12.2).
    pub fn is_terminal(reason: u8) -> bool {
        matches!(reason, NORMAL | APP_QUIT | SHUTDOWN)
    }
}

/// Códigos de `HelloAck` (§7.4).
pub mod ack {
    pub const OK: u8 = 0;
    pub const INVALID_TOKEN: u8 = 1;
    pub const VERSION_UNSUPPORTED: u8 = 2;
    pub const BUSY: u8 = 3;
    pub const NEED_PAIRING: u8 = 4;
    pub const RATE_LIMITED: u8 = 5;
    pub const INTERNAL_ERROR: u8 = 6;
}

#[derive(Debug, Error)]
pub enum ProtocolError {
    #[error("error de E/S: {0}")]
    Io(#[from] io::Error),
    #[error("magic inválido")]
    InvalidMagic,
    #[error("versión {0} no soportada")]
    UnsupportedVersion(u8),
    #[error("tipo de mensaje desconocido: {0:#04x}")]
    UnknownType(u8),
    #[error("reserved != 0")]
    InvalidReserved,
    #[error("header_len inválido: {0}")]
    InvalidHeaderLen(u16),
    #[error("payload de {len} bytes excede el límite de {limit} para el tipo {ty:#04x}")]
    PayloadTooLarge { ty: u8, len: usize, limit: usize },
    #[error("payload inválido: {0}")]
    InvalidPayload(String),
    #[error("mensaje fuera de orden: {0}")]
    WrongOrder(String),
    #[error("cabecera truncada: se leyeron {0} bytes")]
    TruncatedHeader(usize),
}

impl ProtocolError {
    /// Motivo de `Bye` que debe enviarse antes de cerrar, si aplica.
    pub fn bye_reason(&self) -> u8 {
        match self {
            Self::UnknownType(_) => bye::UNKNOWN_TYPE,
            Self::PayloadTooLarge { .. } => bye::PAYLOAD_TOO_LARGE,
            Self::InvalidMagic => bye::PROTOCOL_ERROR,
            Self::UnsupportedVersion(_) => bye::PROTOCOL_ERROR,
            Self::InvalidReserved
            | Self::InvalidHeaderLen(_)
            | Self::InvalidPayload(_)
            | Self::WrongOrder(_)
            | Self::TruncatedHeader(_) => bye::PROTOCOL_ERROR,
            Self::Io(_) => bye::APP_QUIT,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MessageType {
    Hello = 0x01,
    HelloAck = 0x02,
    VideoConfig = 0x03,
    VideoFrame = 0x04,
    Control = 0x05,
    Ping = 0x06,
    Pong = 0x07,
    Bye = 0x08,
}

impl MessageType {
    fn from_u8(value: u8) -> Option<Self> {
        match value {
            0x01 => Some(Self::Hello),
            0x02 => Some(Self::HelloAck),
            0x03 => Some(Self::VideoConfig),
            0x04 => Some(Self::VideoFrame),
            0x05 => Some(Self::Control),
            0x06 => Some(Self::Ping),
            0x07 => Some(Self::Pong),
            0x08 => Some(Self::Bye),
            _ => None,
        }
    }

    fn limit(self) -> usize {
        match self {
            Self::Hello => MAX_HELLO,
            Self::HelloAck => MAX_HELLO_ACK,
            Self::VideoConfig => MAX_VIDEO_CONFIG,
            Self::VideoFrame => MAX_VIDEO_FRAME,
            Self::Control => MAX_CONTROL,
            Self::Ping => MAX_PING,
            Self::Pong => MAX_PONG,
            Self::Bye => MAX_BYE,
        }
    }
}

#[derive(Debug, Clone)]
pub struct Hello {
    pub auth_method: u8,
    pub token: [u8; TOKEN_LEN],
    pub session_id: u32,
    pub min_version: u8,
    pub max_version: u8,
    pub capabilities: u32,
    pub name: String,
}

#[derive(Debug, Clone)]
pub struct HelloAck {
    pub status: u8,
    pub version: u8,
    pub capabilities: u32,
    pub session_id: u32,
    pub resume_token: [u8; TOKEN_LEN],
    pub msg: String,
}

#[derive(Debug, Clone)]
pub struct VideoConfig {
    pub codec: u8,
    pub width: u16,
    pub height: u16,
    pub fps_num: u16,
    pub fps_den: u16,
    pub bitrate_bps: u32,
    pub rotation_deg: u16,
    pub sps: Vec<u8>,
    pub pps: Vec<u8>,
}

#[derive(Debug, Clone)]
pub struct Control {
    pub op: u8,
    pub status: u8,
    pub request_id: u32,
    pub data: Vec<u8>,
}

#[derive(Debug, Clone)]
pub struct Ping {
    pub ping_id: u32,
    pub send_time_us: u64,
}

#[derive(Debug, Clone)]
pub struct Pong {
    pub ping_id: u32,
    pub echo_time_us: u64,
    pub recv_time_us: u64,
}

#[derive(Debug, Clone)]
pub struct Bye {
    pub reason: u8,
    pub msg: String,
}

#[derive(Debug, Clone)]
pub enum Payload {
    Hello(Hello),
    HelloAck(HelloAck),
    VideoConfig(VideoConfig),
    /// Access unit H.264 en formato Annex-B (start codes de 3 o 4 bytes).
    VideoFrame(Vec<u8>),
    Control(Control),
    Ping(Ping),
    Pong(Pong),
    Bye(Bye),
}

impl Payload {
    fn message_type(&self) -> MessageType {
        match self {
            Self::Hello(_) => MessageType::Hello,
            Self::HelloAck(_) => MessageType::HelloAck,
            Self::VideoConfig(_) => MessageType::VideoConfig,
            Self::VideoFrame(_) => MessageType::VideoFrame,
            Self::Control(_) => MessageType::Control,
            Self::Ping(_) => MessageType::Ping,
            Self::Pong(_) => MessageType::Pong,
            Self::Bye(_) => MessageType::Bye,
        }
    }
}

#[derive(Debug, Clone)]
pub struct Message {
    pub seq: u32,
    pub timestamp_us: u64,
    pub flags: u8,
    pub payload: Payload,
}

impl Message {
    pub fn new(payload: Payload) -> Self {
        Self {
            seq: 0,
            timestamp_us: 0,
            flags: 0,
            payload,
        }
    }

    pub fn with_seq(mut self, seq: u32) -> Self {
        self.seq = seq;
        self
    }

    pub fn with_timestamp(mut self, timestamp_us: u64) -> Self {
        self.timestamp_us = timestamp_us;
        self
    }

    pub fn with_flags(mut self, flags: u8) -> Self {
        self.flags = flags;
        self
    }

    pub fn message_type(&self) -> MessageType {
        self.payload.message_type()
    }

    /// Serializa cabecera + payload en un único buffer contiguo.
    pub fn encode(&self) -> Vec<u8> {
        let body = encode_payload(&self.payload);
        let mut out = Vec::with_capacity(HEADER_LEN as usize + body.len());
        out.extend_from_slice(&MAGIC);
        out.push(VERSION);
        out.push(self.message_type() as u8);
        out.push(self.flags);
        out.push(0); // reserved
        out.extend_from_slice(&HEADER_LEN.to_le_bytes());
        out.extend_from_slice(&self.seq.to_le_bytes());
        out.extend_from_slice(&self.timestamp_us.to_le_bytes());
        out.extend_from_slice(&(body.len() as u32).to_le_bytes());
        out.extend_from_slice(&body);
        out
    }

    pub fn video_frame_len(&self) -> Option<usize> {
        match &self.payload {
            Payload::VideoFrame(data) => Some(data.len()),
            _ => None,
        }
    }
}

struct Encoder(Vec<u8>);

impl Encoder {
    fn new() -> Self {
        Self(Vec::new())
    }

    fn u8(&mut self, v: u8) {
        self.0.push(v);
    }

    fn u16(&mut self, v: u16) {
        self.0.extend_from_slice(&v.to_le_bytes());
    }

    fn u32(&mut self, v: u32) {
        self.0.extend_from_slice(&v.to_le_bytes());
    }

    fn u64(&mut self, v: u64) {
        self.0.extend_from_slice(&v.to_le_bytes());
    }

    fn bytes(&mut self, v: &[u8]) {
        self.0.extend_from_slice(v);
    }

    fn string(&mut self, s: &str, max: usize) {
        let bytes = s.as_bytes();
        let len = bytes.len().min(max);
        self.u16(len as u16);
        self.bytes(&bytes[..len]);
    }

    fn finish(self) -> Vec<u8> {
        self.0
    }
}

fn encode_payload(payload: &Payload) -> Vec<u8> {
    let mut e = Encoder::new();
    match payload {
        Payload::Hello(h) => {
            e.u8(h.auth_method);
            e.u8(0);
            e.bytes(&h.token);
            e.u32(h.session_id);
            e.u8(h.min_version);
            e.u8(h.max_version);
            e.u32(h.capabilities);
            e.string(&h.name, 64);
        }
        Payload::HelloAck(a) => {
            e.u8(a.status);
            e.u8(a.version);
            e.u32(a.capabilities);
            e.u32(a.session_id);
            e.bytes(&a.resume_token);
            e.string(&a.msg, 128);
        }
        Payload::VideoConfig(c) => {
            e.u8(c.codec);
            e.u8(0);
            e.u16(c.width);
            e.u16(c.height);
            e.u16(c.fps_num);
            e.u16(c.fps_den);
            e.u32(c.bitrate_bps);
            e.u16(c.rotation_deg);
            e.u16(c.sps.len() as u16);
            e.bytes(&c.sps);
            e.u16(c.pps.len() as u16);
            e.bytes(&c.pps);
        }
        Payload::VideoFrame(data) => e.bytes(data),
        Payload::Control(c) => {
            e.u8(c.op);
            e.u8(c.status);
            e.u16(0);
            e.u32(c.request_id);
            e.bytes(&c.data);
        }
        Payload::Ping(p) => {
            e.u32(p.ping_id);
            e.u64(p.send_time_us);
        }
        Payload::Pong(p) => {
            e.u32(p.ping_id);
            e.u64(p.echo_time_us);
            e.u64(p.recv_time_us);
        }
        Payload::Bye(b) => {
            e.u8(b.reason);
            e.u8(0);
            e.string(&b.msg, 128);
        }
    }
    e.finish()
}

struct Decoder<'a> {
    data: &'a [u8],
    pos: usize,
}

impl<'a> Decoder<'a> {
    fn new(data: &'a [u8]) -> Self {
        Self { data, pos: 0 }
    }

    fn take(&mut self, n: usize, what: &str) -> Result<&'a [u8], ProtocolError> {
        let end = self
            .pos
            .checked_add(n)
            .filter(|end| *end <= self.data.len())
            .ok_or_else(|| ProtocolError::InvalidPayload(format!("{what} truncado")))?;
        let slice = &self.data[self.pos..end];
        self.pos = end;
        Ok(slice)
    }

    fn u8(&mut self, what: &str) -> Result<u8, ProtocolError> {
        Ok(self.take(1, what)?[0])
    }

    fn u16(&mut self, what: &str) -> Result<u16, ProtocolError> {
        let b = self.take(2, what)?;
        Ok(u16::from_le_bytes([b[0], b[1]]))
    }

    fn u32(&mut self, what: &str) -> Result<u32, ProtocolError> {
        let b = self.take(4, what)?;
        Ok(u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    }

    fn u64(&mut self, what: &str) -> Result<u64, ProtocolError> {
        let b = self.take(8, what)?;
        Ok(u64::from_le_bytes([
            b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7],
        ]))
    }

    fn array<const N: usize>(&mut self, what: &str) -> Result<[u8; N], ProtocolError> {
        let b = self.take(N, what)?;
        let mut out = [0u8; N];
        out.copy_from_slice(b);
        Ok(out)
    }

    fn string(&mut self, max: usize, what: &str) -> Result<String, ProtocolError> {
        let len = self.u16(what)? as usize;
        if len > max {
            return Err(ProtocolError::InvalidPayload(format!(
                "{what} demasiado largo: {len} > {max}"
            )));
        }
        let bytes = self.take(len, what)?;
        String::from_utf8(bytes.to_vec())
            .map_err(|_| ProtocolError::InvalidPayload(format!("{what} no es UTF-8")))
    }

    fn done(&self) -> Result<(), ProtocolError> {
        if self.pos == self.data.len() {
            Ok(())
        } else {
            Err(ProtocolError::InvalidPayload(format!(
                "sobran {} bytes en el payload",
                self.data.len() - self.pos
            )))
        }
    }
}

fn decode_payload(ty: MessageType, data: &[u8]) -> Result<Payload, ProtocolError> {
    let mut d = Decoder::new(data);
    let payload = match ty {
        MessageType::Hello => {
            let auth_method = d.u8("auth_method")?;
            if auth_method > 1 {
                return Err(ProtocolError::InvalidPayload("auth_method inválido".into()));
            }
            let _reserved = d.u8("reserved")?;
            let token = d.array::<TOKEN_LEN>("token")?;
            let session_id = d.u32("session_id")?;
            let min_version = d.u8("min_version")?;
            let max_version = d.u8("max_version")?;
            if min_version > max_version {
                return Err(ProtocolError::UnsupportedVersion(max_version));
            }
            let capabilities = d.u32("capabilities")?;
            let name = d.string(64, "name")?;
            Payload::Hello(Hello {
                auth_method,
                token,
                session_id,
                min_version,
                max_version,
                capabilities,
                name,
            })
        }
        MessageType::HelloAck => {
            let status = d.u8("status")?;
            let version = d.u8("version")?;
            let capabilities = d.u32("capabilities")?;
            let session_id = d.u32("session_id")?;
            let resume_token = d.array::<TOKEN_LEN>("resume_token")?;
            let msg = d.string(128, "msg")?;
            Payload::HelloAck(HelloAck {
                status,
                version,
                capabilities,
                session_id,
                resume_token,
                msg,
            })
        }
        MessageType::VideoConfig => {
            let codec = d.u8("codec")?;
            if codec != 1 {
                return Err(ProtocolError::InvalidPayload(format!(
                    "codec desconocido: {codec}"
                )));
            }
            let _reserved = d.u8("reserved")?;
            let width = d.u16("width")?;
            let height = d.u16("height")?;
            let fps_num = d.u16("fps_num")?;
            let fps_den = d.u16("fps_den")?;
            let bitrate_bps = d.u32("bitrate_bps")?;
            let rotation_deg = d.u16("rotation_deg")?;
            if !(16..=4096).contains(&width)
                || !(16..=2304).contains(&height)
                || width % 2 != 0
                || height % 2 != 0
                || fps_num == 0
                || fps_num > 240
                || fps_den == 0
                || rotation_deg % 90 != 0
            {
                return Err(ProtocolError::InvalidPayload(
                    "parámetros de vídeo inválidos".into(),
                ));
            }
            let sps_len = d.u16("sps_len")? as usize;
            if !(1..=256).contains(&sps_len) {
                return Err(ProtocolError::InvalidPayload("sps_len inválido".into()));
            }
            let sps = d.take(sps_len, "sps")?.to_vec();
            let pps_len = d.u16("pps_len")? as usize;
            if !(1..=256).contains(&pps_len) {
                return Err(ProtocolError::InvalidPayload("pps_len inválido".into()));
            }
            let pps = d.take(pps_len, "pps")?.to_vec();
            Payload::VideoConfig(VideoConfig {
                codec,
                width,
                height,
                fps_num,
                fps_den,
                bitrate_bps,
                rotation_deg,
                sps,
                pps,
            })
        }
        MessageType::VideoFrame => {
            d.pos = data.len();
            Payload::VideoFrame(data.to_vec())
        }
        MessageType::Control => {
            let op = d.u8("op")?;
            let status = d.u8("status")?;
            let _reserved = d.u16("reserved")?;
            let request_id = d.u32("request_id")?;
            let data = d.take(data.len() - d.pos, "control data")?.to_vec();
            Payload::Control(Control {
                op,
                status,
                request_id,
                data,
            })
        }
        MessageType::Ping => Payload::Ping(Ping {
            ping_id: d.u32("ping_id")?,
            send_time_us: d.u64("send_time_us")?,
        }),
        MessageType::Pong => Payload::Pong(Pong {
            ping_id: d.u32("ping_id")?,
            echo_time_us: d.u64("echo_time_us")?,
            recv_time_us: d.u64("recv_time_us")?,
        }),
        MessageType::Bye => Payload::Bye(Bye {
            reason: d.u8("reason")?,
            msg: {
                let _reserved = d.u8("reserved")?;
                d.string(128, "msg")?
            },
        }),
    };
    d.done()?;
    Ok(payload)
}

fn parse_header(
    header: &[u8; HEADER_LEN as usize],
) -> Result<(MessageType, u8, u16, u32, u64, usize), ProtocolError> {
    if header[0..2] != MAGIC {
        return Err(ProtocolError::InvalidMagic);
    }
    if header[2] != VERSION {
        return Err(ProtocolError::UnsupportedVersion(header[2]));
    }
    let ty = MessageType::from_u8(header[3]).ok_or(ProtocolError::UnknownType(header[3]))?;
    let flags = header[4];
    let reserved = header[5];
    if reserved != 0 {
        return Err(ProtocolError::InvalidReserved);
    }
    let header_len = u16::from_le_bytes([header[6], header[7]]);
    if !(HEADER_LEN..=MAX_HEADER_LEN).contains(&header_len) {
        return Err(ProtocolError::InvalidHeaderLen(header_len));
    }
    let seq = u32::from_le_bytes([header[8], header[9], header[10], header[11]]);
    let timestamp_us = u64::from_le_bytes([
        header[12], header[13], header[14], header[15], header[16], header[17], header[18],
        header[19],
    ]);
    let payload_len = u32::from_le_bytes([header[20], header[21], header[22], header[23]]) as usize;
    if payload_len > MAX_PAYLOAD || payload_len > ty.limit() {
        return Err(ProtocolError::PayloadTooLarge {
            ty: header[3],
            len: payload_len,
            limit: ty.limit(),
        });
    }
    Ok((ty, flags, header_len, seq, timestamp_us, payload_len))
}

/// Lee un mensaje completo. El buffer se reutiliza entre lecturas para no
/// reasignar 4 MiB en cada frame.
pub async fn read_message<R>(reader: &mut R, buf: &mut Vec<u8>) -> Result<Message, ProtocolError>
where
    R: AsyncRead + Unpin,
{
    let mut header = [0u8; HEADER_LEN as usize];
    reader.read_exact(&mut header).await.map_err(|e| {
        if e.kind() == io::ErrorKind::UnexpectedEof {
            ProtocolError::TruncatedHeader(0)
        } else {
            ProtocolError::Io(e)
        }
    })?;
    let (ty, flags, header_len, seq, timestamp_us, payload_len) = parse_header(&header)?;
    if header_len > HEADER_LEN {
        let mut extra = vec![0u8; (header_len - HEADER_LEN) as usize];
        reader.read_exact(&mut extra).await?;
    }
    buf.resize(payload_len, 0);
    reader.read_exact(buf).await?;
    let payload = decode_payload(ty, buf)?;
    Ok(Message {
        seq,
        timestamp_us,
        flags,
        payload,
    })
}

/// Escribe un mensaje con una sola syscall de escritura.
pub async fn write_message<W>(writer: &mut W, msg: &Message) -> Result<(), ProtocolError>
where
    W: AsyncWrite + Unpin,
{
    let bytes = msg.encode();
    writer.write_all(&bytes).await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hello_example_matches_protocol() {
        let mut token = [0u8; TOKEN_LEN];
        token.copy_from_slice(b"0123456789abcdef0123456789abcdef");
        let msg = Message::new(Payload::Hello(Hello {
            auth_method: 0,
            token,
            session_id: 0,
            min_version: 0,
            max_version: 0,
            capabilities: CAP_CONTROL | CAP_RESUME,
            name: "Pixel 7".into(),
        }))
        .with_seq(0)
        .with_timestamp(1_234_567);
        let bytes = msg.encode();
        assert_eq!(bytes.len(), 77);
        assert_eq!(&bytes[0..4], &[0x43, 0x5A, 0x00, 0x01]);
        assert_eq!(&bytes[8..12], &0u32.to_le_bytes());
        assert_eq!(u32::from_le_bytes(bytes[20..24].try_into().unwrap()), 53);
        assert_eq!(&bytes[24..26], &0u16.to_le_bytes());
        assert_eq!(&bytes[70..77], b"Pixel 7");
    }

    #[test]
    fn video_config_example_length() {
        let msg = Message::new(Payload::VideoConfig(VideoConfig {
            codec: 1,
            width: 1280,
            height: 720,
            fps_num: 30,
            fps_den: 1,
            bitrate_bps: 4_000_000,
            rotation_deg: 0,
            sps: vec![0x67, 0x42, 0x00, 0x1F, 0xE9, 0x01, 0x40, 0x7B, 0x20],
            pps: vec![0x68, 0xCE, 0x38, 0x80],
        }));
        let bytes = msg.encode();
        assert_eq!(bytes.len(), 24 + 33);
        assert_eq!(u16::from_le_bytes([bytes[26], bytes[27]]), 1280);
        assert_eq!(u16::from_le_bytes([bytes[28], bytes[29]]), 720);
    }

    #[test]
    fn round_trip_all_messages() {
        let messages = [
            Message::new(Payload::Hello(Hello {
                auth_method: 1,
                token: [7; TOKEN_LEN],
                session_id: 42,
                min_version: 0,
                max_version: 0,
                capabilities: CAP_CONTROL,
                name: "Teléfono".into(),
            })),
            Message::new(Payload::HelloAck(HelloAck {
                status: ack::OK,
                version: 0,
                capabilities: CAP_CONTROL | CAP_RESUME,
                session_id: 9,
                resume_token: [3; TOKEN_LEN],
                msg: "ok".into(),
            })),
            Message::new(Payload::VideoConfig(VideoConfig {
                codec: 1,
                width: 640,
                height: 480,
                fps_num: 30,
                fps_den: 1,
                bitrate_bps: 2_000_000,
                rotation_deg: 0,
                sps: vec![0x67, 0x42],
                pps: vec![0x68, 0xCE],
            })),
            Message::new(Payload::VideoFrame(vec![0, 0, 0, 1, 0x65, 0xAA])),
            Message::new(Payload::Control(Control {
                op: 0x01,
                status: 0,
                request_id: 5,
                data: vec![],
            })),
            Message::new(Payload::Ping(Ping {
                ping_id: 1,
                send_time_us: 1234,
            })),
            Message::new(Payload::Pong(Pong {
                ping_id: 1,
                echo_time_us: 1234,
                recv_time_us: 2000,
            })),
            Message::new(Payload::Bye(Bye {
                reason: bye::NORMAL,
                msg: "adiós".into(),
            })),
        ];

        for msg in &messages {
            let bytes = msg.encode();
            let header: &[u8; 24] = bytes[..24].try_into().unwrap();
            let (ty, flags, header_len, seq, timestamp, payload_len) =
                parse_header(header).unwrap();
            assert_eq!(header_len, HEADER_LEN);
            assert_eq!(seq, msg.seq);
            assert_eq!(timestamp, msg.timestamp_us);
            assert_eq!(flags, msg.flags);
            assert_eq!(payload_len, bytes.len() - 24);
            let decoded = decode_payload(ty, &bytes[24..]).unwrap();
            assert_eq!(
                std::mem::discriminant(&decoded),
                std::mem::discriminant(&msg.payload)
            );
        }
    }

    #[test]
    fn rejects_invalid_headers() {
        let good = Message::new(Payload::Ping(Ping {
            ping_id: 1,
            send_time_us: 0,
        }))
        .encode();
        let mut bad = good.clone();
        bad[0] = 0x00;
        assert!(matches!(
            parse_header(bad[..24].try_into().unwrap()),
            Err(ProtocolError::InvalidMagic)
        ));

        let mut bad = good.clone();
        bad[2] = 9;
        assert!(matches!(
            parse_header(bad[..24].try_into().unwrap()),
            Err(ProtocolError::UnsupportedVersion(9))
        ));

        let mut bad = good.clone();
        bad[3] = 0xFF;
        assert!(matches!(
            parse_header(bad[..24].try_into().unwrap()),
            Err(ProtocolError::UnknownType(0xFF))
        ));

        let mut bad = good.clone();
        bad[5] = 1;
        assert!(matches!(
            parse_header(bad[..24].try_into().unwrap()),
            Err(ProtocolError::InvalidReserved)
        ));

        let mut bad = good.clone();
        bad[6..8].copy_from_slice(&100u16.to_le_bytes());
        assert!(matches!(
            parse_header(bad[..24].try_into().unwrap()),
            Err(ProtocolError::InvalidHeaderLen(100))
        ));

        let mut bad = good.clone();
        bad[20..24].copy_from_slice(&(MAX_PING as u32 + 1).to_le_bytes());
        assert!(matches!(
            parse_header(bad[..24].try_into().unwrap()),
            Err(ProtocolError::PayloadTooLarge { .. })
        ));
    }

    #[test]
    fn pause_and_resume_control_round_trip() {
        for op in [control_op::PAUSE, control_op::RESUME] {
            let msg = Message::new(Payload::Control(Control {
                op,
                status: 0,
                request_id: 77,
                data: Vec::new(),
            }))
            .with_seq(3);
            let bytes = msg.encode();
            let header: &[u8; 24] = bytes[..24].try_into().unwrap();
            let (ty, flags, _, seq, _, payload_len) = parse_header(header).unwrap();
            assert_eq!(flags, 0);
            assert_eq!(seq, 3);
            assert_eq!(payload_len, 8);
            match decode_payload(ty, &bytes[24..]).unwrap() {
                Payload::Control(c) => {
                    assert_eq!(c.op, op);
                    assert_eq!(c.status, 0);
                    assert_eq!(c.request_id, 77);
                    assert!(c.data.is_empty());
                }
                other => panic!("se esperaba Control, llegó {other:?}"),
            }
        }
        assert_eq!(CAP_PAUSE, 0x0008);
        assert_ne!(CAP_PAUSE & CAP_CONTROL, CAP_CONTROL);
    }

    #[test]
    fn remote_config_controls_round_trip() {
        let mut data = Vec::new();
        data.extend_from_slice(&1280u16.to_le_bytes());
        data.extend_from_slice(&720u16.to_le_bytes());
        data.extend_from_slice(&30u16.to_le_bytes());
        data.extend_from_slice(&1u16.to_le_bytes());
        data.extend_from_slice(&4_000_000u32.to_le_bytes());
        assert_eq!(data.len(), 12);
        let msg = Message::new(Payload::Control(Control {
            op: control_op::SET_VIDEO_CONFIG,
            status: 0,
            request_id: 12,
            data: data.clone(),
        }))
        .with_seq(4);
        let bytes = msg.encode();
        match decode_payload(msg.message_type(), &bytes[24..]).unwrap() {
            Payload::Control(c) => {
                assert_eq!(c.op, control_op::SET_VIDEO_CONFIG);
                assert_eq!(c.data, data);
            }
            other => panic!("se esperaba Control, llegó {other:?}"),
        }

        let msg = Message::new(Payload::Control(Control {
            op: control_op::SET_LENS,
            status: 0,
            request_id: 13,
            data: vec![1],
        }))
        .with_seq(5);
        let bytes = msg.encode();
        match decode_payload(msg.message_type(), &bytes[24..]).unwrap() {
            Payload::Control(c) => {
                assert_eq!(c.op, control_op::SET_LENS);
                assert_eq!(c.data, vec![1]);
            }
            other => panic!("se esperaba Control, llegó {other:?}"),
        }
        assert_eq!(CAP_REMOTE_CONFIG, 0x0010);
    }

    #[test]
    fn control_response_keeps_response_flag() {
        let msg = Message::new(Payload::Control(Control {
            op: control_op::PAUSE,
            status: 0,
            request_id: 9,
            data: Vec::new(),
        }))
        .with_flags(FLAG_RESPONSE);
        let bytes = msg.encode();
        let header: &[u8; 24] = bytes[..24].try_into().unwrap();
        let (ty, flags, _, _, _, _) = parse_header(header).unwrap();
        assert_eq!(flags & FLAG_RESPONSE, FLAG_RESPONSE);
        match decode_payload(ty, &bytes[24..]).unwrap() {
            Payload::Control(c) => {
                assert_eq!(c.op, control_op::PAUSE);
                assert_eq!(c.request_id, 9);
            }
            other => panic!("se esperaba Control, llegó {other:?}"),
        }
    }

    #[tokio::test]
    async fn read_write_round_trip() {
        let (mut a, mut b) = tokio::io::duplex(4096);
        let msg = Message::new(Payload::VideoFrame(vec![0, 0, 1, 0x41, 0x00])).with_seq(7);
        let expected = msg.encode();
        write_message(&mut a, &msg).await.unwrap();
        let mut buf = Vec::new();
        let got = read_message(&mut b, &mut buf).await.unwrap();
        assert_eq!(got.seq, 7);
        assert_eq!(got.encode(), expected);
    }
}
