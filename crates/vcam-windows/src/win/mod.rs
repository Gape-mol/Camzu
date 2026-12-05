//! Lado escritor de la cámara virtual: crea el anillo NV12 en un fichero
//! mapeado y publica frames. El media source de FrameServer lo lee por la misma
//! ruta (`camzu_vcam_ipc::frame_file_path`).
//!
//! La parte de `MFCreateVirtualCamera` (registro del dispositivo y contador de
//! viewers) es la fase 0 del plan: mientras no exista el media source, el anillo
//! se crea pero nadie lo consume.

use anyhow::{Context, Result, bail};
use camzu_core::{Frame, FrameBuffer, PixelFormat, VirtualCamera};
use std::sync::atomic::Ordering;

use camzu_vcam_ipc::{
    RingLayout, RingWriter, frame_file_path, read_viewers, shm::MappedFile, viewers_counter,
};
use tracing::{debug, info, warn};

mod device;

use device::DeviceHandle;

/// Formato fijo de la cámara virtual. Discord, OBS y compañía negocian el
/// media type una sola vez al abrir la cámara; si el dispositivo se volviera a
/// registrar (o el anillo cambiara de tamaño) cada vez que el teléfono cambia
/// de resolución o fps, se quedarían congelados hasta reabrirla. Por eso el
/// dispositivo y el anillo son siempre 1920x1080 a 30 fps y el decodificador
/// escala cualquier stream a ese tamaño.
const DEFAULT_WIDTH: u32 = 1920;
const DEFAULT_HEIGHT: u32 = 1080;
const DEFAULT_FPS: u32 = 30;

/// Cámara virtual de Windows.
#[derive(Default)]
pub struct WindowsVirtualCamera {
    state: Option<State>,
    device: Option<DeviceHandle>,
    enabled: bool,
}

impl WindowsVirtualCamera {
    /// Crea el anillo por defecto, registra la DLL COM y el dispositivo MF.
    /// Si algo falla, la app sigue funcionando con solo la preview.
    pub fn register(&mut self) {
        if self
            .ensure_ring(DEFAULT_WIDTH, DEFAULT_HEIGHT, DEFAULT_FPS)
            .is_err()
        {
            return;
        }
        if device::is_registered() && !device::installed_is_current() {
            warn!(
                "la DLL del media source instalada no coincide con la de esta versión: \
                 ejecuta `Camzu.exe --install-vcam` como administrador para actualizarla"
            );
        }
        if !device::is_registered()
            && let Err(err) = device::install_source()
        {
            warn!(
                "media source no instalado: {err:#}. Ejecuta `Camzu.exe --install-vcam` como administrador"
            );
            return;
        }
        match device::register_device(DEFAULT_WIDTH, DEFAULT_HEIGHT, DEFAULT_FPS) {
            Ok(device) => {
                self.device = Some(device);
                self.enabled = true;
            }
            Err(err) => warn!("no se pudo crear «Camzu Camera»: {err:#}"),
        }
    }

    /// Instala la DLL en `%ProgramData%\Camzu` y registra el CLSID en HKLM.
    /// Debe llamarse desde un proceso elevado (`--install-vcam`).
    pub fn install() -> Result<()> {
        device::install_source()
    }

    /// Quita el dispositivo y el registro COM (al cerrar la app o con
    /// `--uninstall-vcam`).
    pub fn unregister(&mut self) -> Result<()> {
        self.device = None;
        self.enabled = false;
        device::unregister_com()
    }

    /// Número de aplicaciones usando la cámara virtual, leído del anillo.
    pub fn viewers() -> u32 {
        read_viewers()
    }

    fn ensure_ring(&mut self, width: u32, height: u32, fps: u32) -> Result<()> {
        if let Some(state) = &self.state
            && state.width == width
            && state.height == height
        {
            return Ok(());
        }
        // Un cambio de resolución recrea el mapeo; el media source vuelve a
        // adjuntarse porque el tamaño del fichero cambia.
        self.state = None;

        let layout = RingLayout::new(width, height)?;
        let path = frame_file_path();
        let mapping = MappedFile::create(&path, layout.total_bytes())
            .with_context(|| format!("no se pudo mapear {}", path.display()))?;
        // SAFETY: `mapping` mide al menos `total_bytes` y está alineado a página
        // (más que SLOT_ALIGN); `create` no publica el magic hasta el final.
        let writer = unsafe {
            RingWriter::create(mapping.as_non_null(), mapping.len(), width, height, false)
        }
        .context("no se pudo inicializar el anillo de la cámara virtual")?;
        // Un proceso anterior puede haber dejado el contador a 1 al cerrarse.
        // SAFETY: `mapping` mantiene viva la vista y mide al menos la cabecera.
        unsafe { viewers_counter(mapping.as_non_null()).store(0, Ordering::Release) };

        self.state = Some(State {
            _mapping: mapping,
            writer,
            width,
            height,
        });
        info!(
            "cámara virtual: anillo NV12 {width}x{height} a {fps} fps en {}",
            path.display()
        );
        Ok(())
    }
}

struct State {
    /// Mantiene viva la vista mapeada mientras exista el escritor. El nombre
    /// lleva guion bajo porque solo se usa por su `Drop`.
    _mapping: MappedFile,
    writer: RingWriter,
    width: u32,
    height: u32,
}

impl VirtualCamera for WindowsVirtualCamera {
    fn preferred_format(&self) -> PixelFormat {
        PixelFormat::Nv12
    }

    fn start(&mut self, width: u32, height: u32, fps: u32) -> Result<()> {
        // El formato de la cámara no depende del stream: solo se garantiza que
        // el anillo existe. Cambiar resolución/fps/lente en el teléfono no
        // toca el dispositivo registrado.
        if self.state.is_none() {
            self.ensure_ring(DEFAULT_WIDTH, DEFAULT_HEIGHT, DEFAULT_FPS)?;
        }
        debug!(
            "stream {width}x{height}@{fps} -> cámara virtual fija {DEFAULT_WIDTH}x{DEFAULT_HEIGHT}"
        );
        Ok(())
    }

    fn begin_frame(
        &mut self,
        width: u32,
        height: u32,
        timestamp_us: u64,
    ) -> Option<FrameBuffer<'_>> {
        // El tamaño pedido es el del stream; el anillo es fijo y el
        // decodificador escala al tamaño del buffer devuelto.
        let _ = (width, height);
        let state = self.state.as_mut()?;
        let ring = state.writer.begin(timestamp_us)?;
        Some(FrameBuffer {
            width: ring.width,
            height: ring.height,
            format: PixelFormat::Nv12,
            full_range: ring.full_range,
            timestamp_us: ring.timestamp_us,
            planes: ring.planes,
            strides: ring.strides,
        })
    }

    fn commit_frame(&mut self) -> Result<()> {
        let Some(state) = self.state.as_mut() else {
            return Ok(());
        };
        state.writer.commit()?;
        Ok(())
    }

    fn cancel_frame(&mut self) {
        if let Some(state) = self.state.as_mut() {
            state.writer.cancel();
        }
    }

    /// Fallback para backends que no usan `begin_frame`. El decodificador usa la
    /// ruta directa, así que esto solo se ejecuta en pruebas o integraciones
    /// antiguas.
    fn write_frame(&mut self, frame: &Frame) -> Result<()> {
        if frame.format == PixelFormat::Rgba {
            bail!("la cámara virtual no acepta RGBA");
        }
        let Some(mut buffer) = self.begin_frame(frame.width, frame.height, frame.timestamp_us)
        else {
            bail!(
                "el anillo de la cámara virtual no cubre {}x{}",
                frame.width,
                frame.height
            );
        };
        match frame.format {
            PixelFormat::Nv12 => copy_planes(&mut buffer, frame)?,
            PixelFormat::I420 => copy_i420_to_nv12(&mut buffer, frame)?,
            PixelFormat::Rgba => unreachable!("se rechazó arriba"),
        }
        self.commit_frame()
    }

    fn stop(&mut self) -> Result<()> {
        // El anillo y el dispositivo se conservan: el media source muestra la
        // imagen de espera cuando dejan de llegar frames (STALE_AFTER) y el
        // siguiente stream reutiliza el mismo formato sin que las aplicaciones
        // tengan que reabrir la cámara.
        debug!("cámara virtual en espera");
        Ok(())
    }
}

/// Copia Y y UV de un `Frame` NV12 respetando los strides del destino.
fn copy_planes(dst: &mut FrameBuffer<'_>, src: &Frame) -> Result<()> {
    let width = src.width as usize;
    let height = src.height as usize;
    if dst.width as usize != width || dst.height as usize != height {
        bail!("tamaño de destino distinto al del frame");
    }
    let chroma_h = height.div_ceil(2);
    copy_rows(
        &src.planes[0],
        src.strides[0],
        &mut *dst.planes[0],
        dst.strides[0],
        width,
        height,
    )?;
    copy_rows(
        &src.planes[1],
        src.strides[1],
        &mut *dst.planes[1],
        dst.strides[1],
        width,
        chroma_h,
    )?;
    Ok(())
}

/// Copia filas de `src` a `dst` con strides distintos.
fn copy_rows(
    src: &[u8],
    src_stride: usize,
    dst: &mut [u8],
    dst_stride: usize,
    row_bytes: usize,
    rows: usize,
) -> Result<()> {
    if rows == 0 || row_bytes == 0 {
        return Ok(());
    }
    if src_stride < row_bytes || src.len() < src_stride * (rows - 1) + row_bytes {
        bail!("plano de origen demasiado pequeño");
    }
    if dst_stride < row_bytes || dst.len() < dst_stride * (rows - 1) + row_bytes {
        bail!("plano de destino demasiado pequeño");
    }
    for row in 0..rows {
        let from = row * src_stride;
        let to = row * dst_stride;
        dst[to..to + row_bytes].copy_from_slice(&src[from..from + row_bytes]);
    }
    Ok(())
}

/// Convierte I420 (U y V separados) a NV12 (UV intercalado) sin `swscale`: es la
/// ruta de respaldo, el decoder ya escribe NV12 directo.
fn copy_i420_to_nv12(dst: &mut FrameBuffer<'_>, src: &Frame) -> Result<()> {
    let width = src.width as usize;
    let height = src.height as usize;
    if dst.width as usize != width || dst.height as usize != height {
        bail!("tamaño de destino distinto al del frame");
    }
    let chroma_w = width.div_ceil(2);
    let chroma_h = height.div_ceil(2);
    copy_rows(
        &src.planes[0],
        src.strides[0],
        &mut *dst.planes[0],
        dst.strides[0],
        width,
        height,
    )?;

    let uv_stride = dst.strides[1];
    let uv_len = uv_stride * (chroma_h - 1) + chroma_w * 2;
    if dst.planes[1].len() < uv_len {
        bail!("plano UV de destino demasiado pequeño");
    }
    for row in 0..chroma_h {
        let u_row = row * src.strides[1];
        let v_row = row * src.strides[2];
        let out = row * uv_stride;
        for col in 0..chroma_w {
            let Some(u) = src.planes[1].get(u_row + col) else {
                bail!("plano U de origen demasiado pequeño");
            };
            let Some(v) = src.planes[2].get(v_row + col) else {
                bail!("plano V de origen demasiado pequeño");
            };
            dst.planes[1][out + col * 2] = *u;
            dst.planes[1][out + col * 2 + 1] = *v;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(width: u32, height: u32, format: PixelFormat) -> Frame {
        Frame::new_yuv(width, height, format, 0)
    }

    #[test]
    fn nv12_copy_matches_source() {
        let src = frame(4, 4, PixelFormat::Nv12);
        let (mut y, mut uv, mut empty) = (vec![0u8; 16], vec![0u8; 8], Vec::new());
        let mut dst = FrameBuffer {
            width: 4,
            height: 4,
            format: PixelFormat::Nv12,
            full_range: false,
            timestamp_us: 0,
            planes: [&mut y, &mut uv, &mut empty],
            strides: [4, 4, 0],
        };
        copy_planes(&mut dst, &src).expect("copia NV12");
        assert_eq!(dst.planes[0], src.planes[0]);
        assert_eq!(dst.planes[1], src.planes[1]);
    }

    #[test]
    fn i420_interleaves_uv() {
        let mut src = frame(4, 4, PixelFormat::I420);
        src.planes[1].fill(10);
        src.planes[2].fill(20);
        let (mut y, mut uv, mut empty) = (vec![0u8; 16], vec![0u8; 8], Vec::new());
        let mut dst = FrameBuffer {
            width: 4,
            height: 4,
            format: PixelFormat::Nv12,
            full_range: false,
            timestamp_us: 0,
            planes: [&mut y, &mut uv, &mut empty],
            strides: [4, 4, 0],
        };
        copy_i420_to_nv12(&mut dst, &src).expect("conversión I420");
        assert!(
            dst.planes[1]
                .iter()
                .enumerate()
                .all(|(i, v)| *v == if i % 2 == 0 { 10 } else { 20 })
        );
    }
}
