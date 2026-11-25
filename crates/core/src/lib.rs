//! Núcleo del desktop de Camzu: protocolo, red, decodificación y trait de
//! cámara virtual. Este crate debe compilar en cualquier sistema operativo.

pub mod decode;
pub mod protocol;
pub mod server;

pub use protocol::generate_token;

/// Formato de los planos de un [`Frame`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PixelFormat {
    /// YUV 4:2:0 planar (I420/YUV420P): Y, U y V en tres planos.
    #[default]
    I420,
    /// YUV 4:2:0 semi-planar: Y y UV entrelazado en dos planos.
    Nv12,
    /// RGBA de 8 bits por canal. Solo lo usa la vista previa del escritorio.
    Rgba,
}

/// Fotograma decodificado.
///
/// Los planos están empaquetados (sin padding entre filas) y `strides` indica
/// cuántos bytes ocupa cada fila de cada plano. La cámara virtual consume YUV;
/// la UI recibe una copia RGBA reducida.
#[derive(Debug, Clone)]
pub struct Frame {
    pub width: u32,
    pub height: u32,
    pub format: PixelFormat,
    pub planes: [Vec<u8>; 3],
    pub strides: [usize; 3],
    /// `true` si el YUV usa rango completo (YUVJ420P); `false` si es limitado.
    pub full_range: bool,
    pub timestamp_us: u64,
}

/// Buffer de salida prestado por una cámara virtual para que el decodificador
/// escriba el frame **directo en el destino**, sin `Frame` intermedio ni copia
/// extra.
///
/// El backend garantiza que `planes`/`strides` describen un frame completo del
/// tamaño y formato anunciados. `strides[i]` es la distancia en bytes entre
/// filas consecutivas del plano `i`.
pub struct FrameBuffer<'a> {
    pub width: u32,
    pub height: u32,
    pub format: PixelFormat,
    /// `true` si el YUV de destino usa rango completo.
    pub full_range: bool,
    pub timestamp_us: u64,
    pub planes: [&'a mut [u8]; 3],
    pub strides: [usize; 3],
}

impl FrameBuffer<'_> {
    /// Bytes útiles por fila del plano, sin contar el padding del stride.
    pub fn row_bytes(&self, plane: usize) -> usize {
        match (self.format, plane) {
            (PixelFormat::Rgba, 0) => self.width as usize * 4,
            (PixelFormat::I420 | PixelFormat::Nv12, 0) => self.width as usize,
            (PixelFormat::I420, 1 | 2) => (self.width as usize).div_ceil(2),
            // NV12 guarda U y V intercalados: una fila cromática mide lo mismo
            // que una fila de luma.
            (PixelFormat::Nv12, 1) => self.width as usize,
            _ => 0,
        }
    }
}

impl Frame {
    /// Frame RGBA opaco, útil para tests y para la vista previa.
    pub fn new_rgba(width: u32, height: u32, timestamp_us: u64) -> Self {
        Self {
            width,
            height,
            format: PixelFormat::Rgba,
            planes: [
                vec![0; (width as usize * height as usize * 4).max(1)],
                Vec::new(),
                Vec::new(),
            ],
            strides: [(width as usize * 4).max(1), 0, 0],
            full_range: false,
            timestamp_us,
        }
    }

    /// Plano principal (Y en YUV, RGBA en la vista previa).
    pub fn primary(&self) -> &[u8] {
        &self.planes[0]
    }

    /// Frame YUV con planos empaquetados del tamaño correcto. Útil para tests y
    /// para backends que entregan un frame completo.
    pub fn new_yuv(width: u32, height: u32, format: PixelFormat, timestamp_us: u64) -> Self {
        let w = width as usize;
        let h = height as usize;
        let (y_len, u_len, v_len, strides) = match format {
            PixelFormat::I420 => {
                let chroma_w = w.div_ceil(2);
                let chroma_h = h.div_ceil(2);
                (
                    w * h,
                    chroma_w * chroma_h,
                    chroma_w * chroma_h,
                    [w, chroma_w, chroma_w],
                )
            }
            PixelFormat::Nv12 => (w * h, w * h.div_ceil(2), 0, [w, w, 0]),
            PixelFormat::Rgba => (w * h * 4, 0, 0, [w * 4, 0, 0]),
        };
        Self {
            width,
            height,
            format,
            planes: [vec![0; y_len], vec![0; u_len], vec![0; v_len]],
            strides,
            full_range: false,
            timestamp_us,
        }
    }
}

pub trait VirtualCamera {
    /// Formato que el backend escribe sin conversión adicional.
    fn preferred_format(&self) -> PixelFormat {
        PixelFormat::Nv12
    }

    fn start(&mut self, width: u32, height: u32, fps: u32) -> anyhow::Result<()>;
    fn write_frame(&mut self, frame: &Frame) -> anyhow::Result<()>;
    fn stop(&mut self) -> anyhow::Result<()>;

    /// Pide el buffer de salida del próximo frame para escribirlo sin copia
    /// intermedia.
    ///
    /// Devuelve `None` si el backend no soporta escritura directa o no tiene un
    /// slot libre; en ese caso el llamador usa [`write_frame`](Self::write_frame).
    /// Si se obtiene un buffer pero el frame no llega a producirse, hay que
    /// llamar a [`cancel_frame`](Self::cancel_frame); si se escribe, a
    /// [`commit_frame`](Self::commit_frame).
    fn begin_frame(
        &mut self,
        _width: u32,
        _height: u32,
        _timestamp_us: u64,
    ) -> Option<FrameBuffer<'_>> {
        None
    }

    /// Publica como frame más reciente el buffer entregado por `begin_frame`.
    fn commit_frame(&mut self) -> anyhow::Result<()> {
        Ok(())
    }

    /// Libera el buffer de `begin_frame` sin publicarlo.
    fn cancel_frame(&mut self) {}
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rgba_frame_has_expected_size() {
        let frame = Frame::new_rgba(2, 2, 0);
        assert_eq!(frame.format, PixelFormat::Rgba);
        assert_eq!(frame.strides[0], 8);
        assert_eq!(frame.primary().len(), 16);
    }

    #[test]
    fn yuv_frame_keeps_planes() {
        let frame = Frame {
            width: 4,
            height: 2,
            format: PixelFormat::I420,
            planes: [vec![1; 8], vec![2; 2], vec![3; 2]],
            strides: [4, 2, 2],
            full_range: false,
            timestamp_us: 42,
        };
        assert_eq!(frame.primary().len(), 8);
        assert_eq!(frame.planes[1], vec![2; 2]);
        assert_eq!(frame.timestamp_us, 42);
    }

    #[test]
    fn frame_buffer_row_bytes_follow_the_format() {
        let (mut y, mut u, mut v) = (vec![0; 8], vec![0; 2], vec![0; 2]);
        let i420 = FrameBuffer {
            width: 4,
            height: 2,
            format: PixelFormat::I420,
            full_range: false,
            timestamp_us: 0,
            planes: [&mut y, &mut u, &mut v],
            strides: [4, 2, 2],
        };
        assert_eq!(i420.row_bytes(0), 4);
        assert_eq!(i420.row_bytes(1), 2);
        assert_eq!(i420.row_bytes(2), 2);

        let (mut y, mut uv, mut empty) = (vec![0; 8], vec![0; 4], Vec::new());
        let nv12 = FrameBuffer {
            width: 4,
            height: 2,
            format: PixelFormat::Nv12,
            full_range: false,
            timestamp_us: 0,
            planes: [&mut y, &mut uv, &mut empty],
            strides: [4, 4, 0],
        };
        assert_eq!(nv12.row_bytes(0), 4);
        assert_eq!(nv12.row_bytes(1), 4);
        assert_eq!(nv12.row_bytes(2), 0);
    }
}
