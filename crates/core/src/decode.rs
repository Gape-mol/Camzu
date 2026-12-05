//! Decodificación H.264 → YUV (cámara virtual) y RGBA reducido (vista previa).
//!
//! Los access units llegan en Annex-B desde `Protocol::VideoFrame`. Aceptamos
//! start codes de 3 y 4 bytes y alimentamos SPS/PPS antes del primer IDR.
//!
//! El decodificador NUNCA produce RGBA a resolución completa: si solo hace
//! falta la vista previa, `swscale` escala directamente al tamaño reducido.

use crate::{Frame, FrameBuffer, PixelFormat, protocol::VideoConfig};
use ffmpeg::{
    codec::{self, packet::Packet},
    error::{self, Error as FfmpegError},
    ffi,
    format::Pixel,
    frame,
    software::scaling,
};
use thiserror::Error;
use tracing::warn;

/// Tamaño máximo de la copia RGBA que se envía a Slint.
pub const PREVIEW_MAX: (u32, u32) = (480, 270);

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
    #[error("el buffer de la cámara virtual no admite este frame")]
    InvalidTarget,
}

/// Qué salidas debe producir el decodificador para este frame.
#[derive(Debug, Clone, Copy, Default)]
pub struct FrameTargets {
    /// Emitir el frame YUV a resolución completa para la cámara virtual.
    pub yuv: bool,
    /// Emitir una copia RGBA escalada que no supere este tamaño.
    pub preview_max: Option<(u32, u32)>,
}

/// Resultado de decodificar un access unit.
#[derive(Debug, Default)]
pub struct Decoded {
    pub yuv: Option<Frame>,
    pub preview: Option<Frame>,
}

type ScalerKey = (Pixel, u32, u32, Pixel, u32, u32);

pub struct H264Decoder {
    decoder: codec::decoder::Video,
    yuv_scaler: Option<(ScalerKey, scaling::Context)>,
    preview_scaler: Option<(ScalerKey, scaling::Context)>,
    sps: Vec<u8>,
    pps: Vec<u8>,
    /// Access unit reensamblado; se reutiliza entre frames.
    au: Vec<u8>,
    pts: i64,
}

// SAFETY: los punteros crudos de FFmpeg (`AVCodecContext` y `SwsContext`) son
// propiedad exclusiva de este `H264Decoder`. Nunca se comparten: el decoder
// vive en el hilo `camzu-decode` y solo ese hilo lo usa. FFmpeg permite usar un
// contexto en un hilo distinto siempre que no haya acceso concurrente.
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
            yuv_scaler: None,
            preview_scaler: None,
            sps: Vec::new(),
            pps: Vec::new(),
            au: Vec::with_capacity(128 * 1024),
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
    ///
    /// Si `direct` es `Some`, el YUV se escribe en ese buffer (sin `Frame`
    /// intermedio) y `Decoded::yuv` queda vacío; `targets.yuv` se ignora. El
    /// llamador debe publicar el buffer con `commit_frame` o liberarlo con
    /// `cancel_frame`.
    #[allow(clippy::too_many_arguments)]
    pub fn decode(
        &mut self,
        access_unit: &[u8],
        keyframe: bool,
        param_sets: bool,
        timestamp_us: u64,
        targets: FrameTargets,
        mut direct: Option<&mut FrameBuffer<'_>>,
    ) -> Result<Option<Decoded>, DecodeError> {
        if !param_sets && (self.sps.is_empty() || self.pps.is_empty()) {
            return Err(DecodeError::MissingParameters);
        }

        self.au.clear();
        if keyframe && !param_sets && !self.sps.is_empty() && !self.pps.is_empty() {
            self.au.extend_from_slice(&start_code());
            self.au.extend_from_slice(&self.sps);
            self.au.extend_from_slice(&start_code());
            self.au.extend_from_slice(&self.pps);
        }
        self.au.extend_from_slice(access_unit);
        if self.au.is_empty() {
            return Ok(None);
        }

        let mut packet = Packet::new(self.au.len());
        if let Some(dst) = packet.data_mut() {
            dst.copy_from_slice(&self.au);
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

        let mut result: Option<Decoded> = None;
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

            let mut out = Decoded::default();
            if let Some(buffer) = direct.as_deref_mut() {
                self.write_yuv_direct(&decoded, buffer)?;
            } else if targets.yuv {
                out.yuv = Some(self.scale_yuv(&decoded, timestamp_us)?);
            }
            if let Some((max_w, max_h)) = targets.preview_max {
                out.preview = Some(self.scale_preview(&decoded, max_w, max_h, timestamp_us)?);
            }
            result = Some(out);
        }
        Ok(result)
    }

    /// Escribe el YUV directamente en el buffer del backend, sin `Frame`
    /// intermedio. Si el formato coincide se copian los planos; si no, una sola
    /// pasada de `swscale` escribe ya en el destino.
    fn write_yuv_direct(
        &mut self,
        decoded: &frame::Video,
        dst: &mut FrameBuffer<'_>,
    ) -> Result<(), DecodeError> {
        let src_format = decoded.format();
        let dst_format = match dst.format {
            PixelFormat::I420 => Pixel::YUV420P,
            PixelFormat::Nv12 => Pixel::NV12,
            PixelFormat::Rgba => return Err(DecodeError::InvalidTarget),
        };
        dst.full_range = matches!(src_format, Pixel::YUVJ420P) && dst.format == PixelFormat::I420;

        if src_format == dst_format
            && decoded.width() == dst.width
            && decoded.height() == dst.height
        {
            return copy_planes_into(decoded, dst);
        }

        let key = (
            src_format,
            decoded.width(),
            decoded.height(),
            dst_format,
            dst.width,
            dst.height,
        );
        if self.yuv_scaler.as_ref().map(|(k, _)| k) != Some(&key) {
            let scaler = scaling::Context::get(
                src_format,
                decoded.width(),
                decoded.height(),
                dst_format,
                dst.width,
                dst.height,
                scaling::Flags::BILINEAR,
            )?;
            self.yuv_scaler = Some((key, scaler));
        }

        let mut data = [std::ptr::null_mut::<u8>(); 4];
        let mut lines = [0i32; 4];
        for (index, plane) in dst.planes.iter_mut().enumerate() {
            if !plane.is_empty() {
                data[index] = plane.as_mut_ptr();
                lines[index] =
                    i32::try_from(dst.strides[index]).map_err(|_| DecodeError::InvalidTarget)?;
            }
        }

        let Some((_, scaler)) = self.yuv_scaler.as_mut() else {
            return Err(DecodeError::InvalidTarget);
        };
        // SAFETY: `decoded` pertenece al decoder y sigue vivo durante la
        // llamada; `scaler` se creó para su formato y tamaño exactos; cada
        // puntero de `data` apunta a un plano de `dst` con capacidad para
        // `dst.height` filas de `lines`, que el backend garantiza.
        let written = unsafe {
            let source = decoded.as_ptr();
            ffi::sws_scale(
                scaler.as_mut_ptr(),
                (*source).data.as_ptr() as *const *const u8,
                (*source).linesize.as_ptr(),
                0,
                i32::try_from(decoded.height()).map_err(|_| DecodeError::InvalidTarget)?,
                data.as_ptr(),
                lines.as_ptr(),
            )
        };
        if written <= 0 {
            return Err(DecodeError::InvalidTarget);
        }
        Ok(())
    }

    fn scale_preview(
        &mut self,
        decoded: &frame::Video,
        max_w: u32,
        max_h: u32,
        timestamp_us: u64,
    ) -> Result<Frame, DecodeError> {
        let (out_w, out_h) = fit_size(decoded.width(), decoded.height(), max_w, max_h);
        let key = (
            decoded.format(),
            decoded.width(),
            decoded.height(),
            Pixel::RGBA,
            out_w,
            out_h,
        );
        if self.preview_scaler.as_ref().map(|(k, _)| k) != Some(&key) {
            let scaler = scaling::Context::get(
                decoded.format(),
                decoded.width(),
                decoded.height(),
                Pixel::RGBA,
                out_w,
                out_h,
                scaling::Flags::BILINEAR,
            )?;
            self.preview_scaler = Some((key, scaler));
        }

        let mut rgba = frame::Video::new(Pixel::RGBA, out_w, out_h);
        if let Some((_, scaler)) = self.preview_scaler.as_mut() {
            scaler.run(decoded, &mut rgba)?;
        }

        let mut out = Frame {
            width: out_w,
            height: out_h,
            format: PixelFormat::Rgba,
            planes: [Vec::new(), Vec::new(), Vec::new()],
            strides: [0; 3],
            full_range: false,
            timestamp_us,
        };
        copy_plane(
            &rgba,
            0,
            out_w as usize * 4,
            out_h as usize,
            &mut out.planes[0],
            &mut out.strides[0],
        );
        Ok(out)
    }

    fn scale_yuv(
        &mut self,
        decoded: &frame::Video,
        timestamp_us: u64,
    ) -> Result<Frame, DecodeError> {
        let width = decoded.width();
        let height = decoded.height();
        let mut out = Frame {
            width,
            height,
            format: PixelFormat::I420,
            planes: [Vec::new(), Vec::new(), Vec::new()],
            strides: [0; 3],
            full_range: false,
            timestamp_us,
        };

        match decoded.format() {
            Pixel::YUV420P | Pixel::YUVJ420P => {
                out.full_range = decoded.format() == Pixel::YUVJ420P;
                copy_i420(decoded, &mut out);
                Ok(out)
            }
            Pixel::NV12 => {
                out.format = PixelFormat::Nv12;
                copy_plane(
                    decoded,
                    0,
                    width as usize,
                    height as usize,
                    &mut out.planes[0],
                    &mut out.strides[0],
                );
                copy_plane(
                    decoded,
                    1,
                    width as usize,
                    (height / 2) as usize,
                    &mut out.planes[1],
                    &mut out.strides[1],
                );
                Ok(out)
            }
            _ => {
                // Formato exótico (10 bits, YUYV…): una única conversión a I420.
                let key = (
                    decoded.format(),
                    width,
                    height,
                    Pixel::YUV420P,
                    width,
                    height,
                );
                if self.yuv_scaler.as_ref().map(|(k, _)| k) != Some(&key) {
                    let scaler = scaling::Context::get(
                        decoded.format(),
                        width,
                        height,
                        Pixel::YUV420P,
                        width,
                        height,
                        scaling::Flags::BILINEAR,
                    )?;
                    self.yuv_scaler = Some((key, scaler));
                }
                let mut i420 = frame::Video::new(Pixel::YUV420P, width, height);
                if let Some((_, scaler)) = self.yuv_scaler.as_mut() {
                    scaler.run(decoded, &mut i420)?;
                }
                copy_i420(&i420, &mut out);
                Ok(out)
            }
        }
    }
}

/// Copia los planos de un frame al buffer del backend respetando strides.
fn copy_planes_into(src: &frame::Video, dst: &mut FrameBuffer<'_>) -> Result<(), DecodeError> {
    let width = src.width() as usize;
    let height = src.height() as usize;
    let chroma_w = width.div_ceil(2);
    let chroma_h = height.div_ceil(2);
    let planes: [(usize, usize, usize); 3] = match dst.format {
        PixelFormat::I420 => [
            (0, width, height),
            (1, chroma_w, chroma_h),
            (2, chroma_w, chroma_h),
        ],
        PixelFormat::Nv12 => [(0, width, height), (1, width, chroma_h), (2, 0, 0)],
        PixelFormat::Rgba => return Err(DecodeError::InvalidTarget),
    };

    for (index, row_bytes, rows) in planes {
        if row_bytes == 0 || rows == 0 {
            continue;
        }
        let dst_stride = dst.strides[index];
        if dst_stride < row_bytes || dst.planes[index].len() < dst_stride * (rows - 1) + row_bytes {
            return Err(DecodeError::InvalidTarget);
        }
        let src_stride = src.stride(index);
        if src_stride < row_bytes {
            return Err(DecodeError::InvalidTarget);
        }
        let source = src.data(index);
        for row in 0..rows {
            let start = row * src_stride;
            let Some(source_row) = source.get(start..start + row_bytes) else {
                return Err(DecodeError::InvalidTarget);
            };
            let target = row * dst_stride;
            dst.planes[index][target..target + row_bytes].copy_from_slice(source_row);
        }
    }
    Ok(())
}

/// Copia los tres planos de un frame I420 contiguo.
fn copy_i420(src: &frame::Video, out: &mut Frame) {
    let width = src.width() as usize;
    let height = src.height() as usize;
    copy_plane(
        src,
        0,
        width,
        height,
        &mut out.planes[0],
        &mut out.strides[0],
    );
    copy_plane(
        src,
        1,
        width / 2,
        height / 2,
        &mut out.planes[1],
        &mut out.strides[1],
    );
    copy_plane(
        src,
        2,
        width / 2,
        height / 2,
        &mut out.planes[2],
        &mut out.strides[2],
    );
}

/// Copia un plano respetando el stride de FFmpeg y dejándolo empaquetado.
fn copy_plane(
    src: &frame::Video,
    plane: usize,
    row_bytes: usize,
    rows: usize,
    dst: &mut Vec<u8>,
    out_stride: &mut usize,
) {
    dst.clear();
    dst.reserve(row_bytes.saturating_mul(rows));
    let src_data = src.data(plane);
    let src_stride = src.stride(plane);
    for y in 0..rows {
        let start = y * src_stride;
        let end = start + row_bytes;
        if end > src_data.len() {
            break;
        }
        dst.extend_from_slice(&src_data[start..end]);
    }
    *out_stride = row_bytes;
}

/// Escala manteniendo el aspecto y sin ampliar frames ya pequeños.
fn fit_size(width: u32, height: u32, max_w: u32, max_h: u32) -> (u32, u32) {
    if width <= max_w && height <= max_h {
        return (width.max(1), height.max(1));
    }
    let scale = (max_w as f64 / width as f64).min(max_h as f64 / height as f64);
    let out_w = ((width as f64 * scale).round() as u32).clamp(1, max_w);
    let out_h = ((height as f64 * scale).round() as u32).clamp(1, max_h);
    (out_w, out_h)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame_buffer<'a>(
        format: PixelFormat,
        width: u32,
        height: u32,
        y: &'a mut Vec<u8>,
        u: &'a mut Vec<u8>,
        v: &'a mut Vec<u8>,
    ) -> FrameBuffer<'a> {
        let (y_len, u_len, v_len) = match format {
            PixelFormat::I420 => (
                width as usize * height as usize,
                (width as usize).div_ceil(2) * (height as usize).div_ceil(2),
                (width as usize).div_ceil(2) * (height as usize).div_ceil(2),
            ),
            PixelFormat::Nv12 => (
                width as usize * height as usize,
                width as usize * (height as usize).div_ceil(2),
                0,
            ),
            PixelFormat::Rgba => (width as usize * height as usize * 4, 0, 0),
        };
        y.resize(y_len, 0);
        u.resize(u_len, 0);
        v.resize(v_len, 0);
        let strides = match format {
            PixelFormat::I420 => [
                width as usize,
                (width as usize).div_ceil(2),
                (width as usize).div_ceil(2),
            ],
            PixelFormat::Nv12 => [width as usize, width as usize, 0],
            PixelFormat::Rgba => [width as usize * 4, 0, 0],
        };
        FrameBuffer {
            width,
            height,
            format,
            full_range: false,
            timestamp_us: 0,
            planes: [y, u, v],
            strides,
        }
    }

    #[test]
    fn preview_fits_without_upscaling() {
        assert_eq!(fit_size(1920, 1080, 480, 270), (480, 270));
        assert_eq!(fit_size(1280, 720, 480, 270), (480, 270));
        assert_eq!(fit_size(128, 96, 480, 270), (128, 96));
        assert_eq!(fit_size(640, 480, 480, 270), (360, 270));
    }

    #[test]
    fn direct_copy_writes_i420_planes_in_place() {
        let mut decoder = H264Decoder::new().expect("decoder h264");
        let mut source = frame::Video::new(Pixel::YUV420P, 4, 4);
        source.data_mut(0).fill(90);
        source.data_mut(1).fill(120);
        source.data_mut(2).fill(60);

        let (mut y, mut u, mut v) = (Vec::new(), Vec::new(), Vec::new());
        let mut dst = frame_buffer(PixelFormat::I420, 4, 4, &mut y, &mut u, &mut v);
        decoder
            .write_yuv_direct(&source, &mut dst)
            .expect("copia directa");

        assert!(dst.planes[0].iter().all(|b| *b == 90));
        assert!(dst.planes[1].iter().all(|b| *b == 120));
        assert!(dst.planes[2].iter().all(|b| *b == 60));
    }

    #[test]
    fn direct_path_converts_i420_to_nv12() {
        let mut decoder = H264Decoder::new().expect("decoder h264");
        let mut source = frame::Video::new(Pixel::YUV420P, 4, 4);
        source.data_mut(0).fill(90);
        source.data_mut(1).fill(120);
        source.data_mut(2).fill(60);

        let (mut y, mut uv, mut unused) = (Vec::new(), Vec::new(), Vec::new());
        let mut dst = frame_buffer(PixelFormat::Nv12, 4, 4, &mut y, &mut uv, &mut unused);
        decoder
            .write_yuv_direct(&source, &mut dst)
            .expect("conversión a NV12");

        assert!(dst.planes[0].iter().all(|b| *b == 90));
        assert_eq!(dst.planes[1].len(), 8);
        assert!(
            dst.planes[1]
                .iter()
                .enumerate()
                .all(|(i, v)| *v == if i % 2 == 0 { 120 } else { 60 }),
            "UV inesperado: {:?}",
            dst.planes[1]
        );
    }

    #[test]
    fn direct_path_rejects_small_buffers() {
        let mut decoder = H264Decoder::new().expect("decoder h264");
        let mut source = frame::Video::new(Pixel::YUV420P, 4, 4);
        source.data_mut(0).fill(1);
        source.data_mut(1).fill(2);
        source.data_mut(2).fill(3);

        let mut y = vec![0u8; 4];
        let (mut u, mut v) = (Vec::new(), Vec::new());
        let mut dst = FrameBuffer {
            width: 4,
            height: 4,
            format: PixelFormat::I420,
            full_range: false,
            timestamp_us: 0,
            planes: [&mut y, &mut u, &mut v],
            strides: [4, 2, 2],
        };
        assert!(matches!(
            decoder.write_yuv_direct(&source, &mut dst),
            Err(DecodeError::InvalidTarget)
        ));
    }
}
