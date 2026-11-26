//! Lector del anillo compartido dentro de FrameServer.
//!
//! El media type que se anuncia a FrameServer es fijo mientras vive el source,
//! así que el lector solo acepta un anillo con exactamente esa configuración.
//! Si `Camzu.exe` cambia de resolución vuelve a registrar la cámara y FrameServer
//! crea un source nuevo con la configuración nueva.

use std::{
    path::PathBuf,
    time::{Duration, Instant},
};

use camzu_vcam_ipc::{
    HEADER_BYTES, RingConfig, RingReader, frame_file_path, shm::MappedFile as Shm,
};

use crate::log::vlog;

/// Cuánto esperamos entre intentos de enganche cuando no hay anillo válido.
const ATTACH_INTERVAL: Duration = Duration::from_secs(1);

pub struct FrameReader {
    path: PathBuf,
    advertised: RingConfig,
    // El orden importa: `reader` apunta dentro de `mapping`.
    reader: Option<RingReader>,
    mapping: Option<Shm>,
    last_attach: Option<Instant>,
    logged_mismatch: bool,
}

impl FrameReader {
    /// Configuración por defecto mientras no exista el escritor.
    pub const DEFAULT: RingConfig = RingConfig {
        width: 1280,
        height: 720,
        full_range: false,
        slot_bytes: 1280 * 720 + 1280 * 360,
    };

    /// Lee la configuración del anillo si existe y es válido; si no, la de
    /// por defecto. Es la que se anuncia en el media type.
    pub fn advertised_config() -> RingConfig {
        let path = frame_file_path();
        match Self::probe(&path) {
            Some((_, _, config)) => config,
            None => Self::DEFAULT,
        }
    }

    pub fn new(advertised: RingConfig) -> Self {
        let mut reader = Self {
            path: frame_file_path(),
            advertised,
            reader: None,
            mapping: None,
            last_attach: None,
            logged_mismatch: false,
        };
        reader.attach();
        reader
    }

    pub fn is_attached(&self) -> bool {
        self.reader.is_some()
    }

    fn probe(path: &std::path::Path) -> Option<(Shm, RingReader, RingConfig)> {
        let len = std::fs::metadata(path).ok()?.len() as usize;
        if len < HEADER_BYTES {
            return None;
        }
        let mapping = Shm::open_full(path).ok()?;
        // SAFETY: `mapping` mantiene viva la vista y mide al menos la cabecera.
        let reader = unsafe { RingReader::attach(mapping.as_non_null(), mapping.len()) }.ok()?;
        let config = reader.config();
        Some((mapping, reader, config))
    }

    fn attach(&mut self) {
        self.last_attach = Some(Instant::now());
        let Some((mapping, reader, config)) = Self::probe(&self.path) else {
            return;
        };
        if config.width != self.advertised.width || config.height != self.advertised.height {
            if !self.logged_mismatch {
                self.logged_mismatch = true;
                vlog!(
                    "anillo {}x{} distinto del anunciado {}x{}: esperando re-registro",
                    config.width,
                    config.height,
                    self.advertised.width,
                    self.advertised.height
                );
            }
            return;
        }
        vlog!("anillo enganchado: {}x{}", config.width, config.height);
        self.logged_mismatch = false;
        self.reader = Some(reader);
        self.mapping = Some(mapping);
    }

    /// Reintenta engancharse como mucho una vez por segundo.
    pub fn poll_attach(&mut self) {
        if self.reader.is_some() {
            return;
        }
        if self
            .last_attach
            .is_none_or(|at| at.elapsed() >= ATTACH_INTERVAL)
        {
            self.attach();
        }
    }

    /// `true` si el escritor publicó un frame que aún no hemos copiado.
    pub fn has_new(&self) -> bool {
        self.reader.as_ref().is_some_and(RingReader::has_ready)
    }

    /// Copia el frame más reciente (una sola copia anillo → `dst`). `dst` debe
    /// medir exactamente `advertised.slot_bytes`.
    pub fn copy_new(&mut self, dst: &mut [u8]) -> bool {
        let Some(reader) = self.reader.as_mut() else {
            return false;
        };
        let Some(frame) = reader.acquire() else {
            return false;
        };
        let data = frame.data();
        if data.len() != dst.len() {
            return false;
        }
        dst.copy_from_slice(data);
        true
    }
}

/// Barras SMPTE en Y y UV neutro (128). Se genera una vez.
pub fn fill_bars(bytes: &mut [u8], width: u32, height: u32) {
    const Y: [u8; 8] = [226, 195, 131, 100, 63, 32, 228, 16];
    let width = width as usize;
    let height = height as usize;
    let y_bytes = width * height;
    if bytes.len() < y_bytes {
        return;
    }
    for row in 0..height {
        let start = row * width;
        for col in 0..width {
            bytes[start + col] = Y[(col * 8 / width.max(1)).min(7)];
        }
    }
    for byte in bytes[y_bytes..].iter_mut() {
        *byte = 128;
    }
}

/// Imagen «Esperando tu teléfono…» (diseño de Figma) en NV12 1280x720, rango limitado.
static WAITING_NV12: &[u8] = include_bytes!("../assets/waiting_1280x720.nv12");
const WAITING_W: usize = 1280;
const WAITING_H: usize = 720;

/// Rellena `bytes` (NV12 `width`x`height`) con la pantalla de espera, escalando por
/// vecino más cercano si el anillo anuncia otro tamaño. Si el tamaño no es válido
/// (impar o buffer corto) cae a las barras de color.
pub fn fill_waiting(bytes: &mut [u8], width: u32, height: u32) {
    let w = width as usize;
    let h = height as usize;
    if w == 0
        || h == 0
        || !w.is_multiple_of(2)
        || !h.is_multiple_of(2)
        || bytes.len() < w * h * 3 / 2
    {
        fill_bars(bytes, width, height);
        return;
    }
    if w == WAITING_W && h == WAITING_H {
        bytes[..WAITING_NV12.len()].copy_from_slice(WAITING_NV12);
        return;
    }
    let src_uv = &WAITING_NV12[WAITING_W * WAITING_H..];
    for row in 0..h {
        let sy = row * WAITING_H / h;
        for col in 0..w {
            bytes[row * w + col] = WAITING_NV12[sy * WAITING_W + col * WAITING_W / w];
        }
    }
    let (dst_y, dst_uv) = bytes.split_at_mut(w * h);
    let _ = dst_y;
    for row in 0..h / 2 {
        let sy = row * (WAITING_H / 2) / (h / 2);
        for pair in 0..w / 2 {
            let sx = pair * (WAITING_W / 2) / (w / 2);
            let s = sy * WAITING_W + sx * 2;
            let d = row * w + pair * 2;
            dst_uv[d] = src_uv[s];
            dst_uv[d + 1] = src_uv[s + 1];
        }
    }
}
