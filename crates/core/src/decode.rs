//! Decodificación H.264 → RGBA con FFmpeg (`ffmpeg-next`).
//!
//! Los access units llegan en Annex-B desde `Protocol::VideoFrame`. Aceptamos
//! start codes de 3 y 4 bytes y alimentamos SPS/PPS antes del primer IDR.

use crate::{Frame, protocol::VideoConfig};
use ffmpeg::{
    codec::{self, packet::Packet},
    error::{self, Error as FfmpegError},
    format, frame,
    software::scaling,
};
use thiserror::Error;
use tracing::warn;

#[derive(Debug, Error)]
pub enum DecodeError {
    #[error("no hay decoder H.264 disponible en esta build de FFmpeg")]
    NoDecoder,
    #[error("error de FFmpeg: {0}")]
    Ffmpeg(#[from] FfmpegError),
    #[error("no hay suficientes parámetros para decodificar (falta SPS/PPS o keyframe)")]
    MissingParameters,
    #[error("frame decodificado con tamaño {0}x{1} inválido")]
    InvalidSize(u32, u32),
}

pub struct H264Decoder {
    decoder: codec::decoder::Video,
    scaler: Option<scaling::Context>,
    sps: Vec<u8>,
    pps: Vec<u8>,
    scaler_key: Option<(format::Pixel, u32, u32)>,
    pts: i64,
}

// SAFETY: los punteros crudos de FFmpeg (`AVCodecContext` y `SwsContext`) son
// propiedad exclusiva de este `H264Decoder`. Nunca se comparten: el decoder se
// mueve a la tarea de una única conexión y solo ese task lo usa. FFmpeg permite
// usar un contexto en un hilo distinto siempre que no haya acceso concurrente.
unsafe impl Send for H264Decoder {}

fn start_code() -> [u8; 4] {
    [0, 0, 0, 1]
}

impl H264Decoder {
    pub fn new() -> Result<Self, DecodeError> {
        let codec = codec::decoder::find_by_name("h264").ok_or(DecodeError::NoDecoder)?;
        let context = codec::context::Context::new_with_codec(codec);
        let decoder = context.decoder().open()?.video()?;
        Ok(Self {
            decoder,
            scaler: None,
            sps: Vec::new(),
            pps: Vec::new(),
            scaler_key: None,
            pts: 0,
        })
    }

    /// Guarda los parámetros del stream. El primer frame debe ser un IDR.
    pub fn configure(&mut self, config: &VideoConfig) {
        self.sps.clone_from(&config.sps);
        self.pps.clone_from(&config.pps);
    }

    /// Decodifica un access unit. Devuelve `None` cuando FFmpeg necesita más
    /// datos (buffering de B-frames) o el frame aún no está listo.
    pub fn decode(
        &mut self,
        access_unit: &[u8],
        keyframe: bool,
        param_sets: bool,
        timestamp_us: u64,
    ) -> Result<Option<Frame>, DecodeError> {
        if !param_sets && (self.sps.is_empty() || self.pps.is_empty()) {
            return Err(DecodeError::MissingParameters);
        }

        let mut data = Vec::with_capacity(access_unit.len() + self.sps.len() + self.pps.len() + 8);
        if keyframe && !param_sets && !self.sps.is_empty() && !self.pps.is_empty() {
            data.extend_from_slice(&start_code());
            data.extend_from_slice(&self.sps);
            data.extend_from_slice(&start_code());
            data.extend_from_slice(&self.pps);
        }
        data.extend_from_slice(access_unit);
        if data.is_empty() {
            return Ok(None);
        }

        let mut packet = Packet::new(data.len());
        if let Some(dst) = packet.data_mut() {
            dst.copy_from_slice(&data);
        }
        self.pts = timestamp_us as i64;
        packet.set_pts(Some(self.pts));

        if let Err(err) = self.decoder.send_packet(&packet) {
            match err {
                FfmpegError::Other { errno } if errno == error::EAGAIN => return Ok(None),
                FfmpegError::InvalidData => {
                    warn!("access unit H.264 inválido, descartado");
                    return Ok(None);
                }
                e => return Err(e.into()),
            }
        }

        let mut result: Option<Frame> = None;
        loop {
            let mut decoded = frame::Video::empty();
            match self.decoder.receive_frame(&mut decoded) {
                Ok(()) => {}
                Err(FfmpegError::Other { errno }) if errno == error::EAGAIN => break,
                Err(FfmpegError::Eof) => break,
                Err(e) => return Err(e.into()),
            }

            let width = decoded.width();
            let height = decoded.height();
            if width == 0 || height == 0 || width > 4096 || height > 2304 {
                return Err(DecodeError::InvalidSize(width, height));
            }

            let key = (decoded.format(), width, height);
            if self.scaler_key != Some(key) {
                self.scaler = Some(scaling::Context::get(
                    decoded.format(),
                    width,
                    height,
                    format::Pixel::RGBA,
                    width,
                    height,
                    scaling::Flags::BILINEAR,
                )?);
                self.scaler_key = Some(key);
            }

            let mut rgba = frame::Video::new(format::Pixel::RGBA, width, height);
            if let Some(scaler) = self.scaler.as_mut() {
                scaler.run(&decoded, &mut rgba)?;
            }

            // RGBA es de 8 bits por canal, un único plano; la stride puede ser
            // mayor que width * 4 (alineación de FFmpeg), así que copiamos fila a fila.
            let stride = rgba.stride(0);
            let row_len = width as usize * 4;
            let mut out = vec![0u8; row_len * height as usize];
            let src = rgba.data(0);
            for y in 0..height as usize {
                let src_start = y * stride;
                let dst_start = y * row_len;
                if src_start + row_len > src.len() {
                    break;
                }
                out[dst_start..dst_start + row_len]
                    .copy_from_slice(&src[src_start..src_start + row_len]);
            }

            result = Some(Frame {
                width,
                height,
                data: out,
                timestamp_us,
            });
        }
        Ok(result)
    }
}
