//! Anillo NV12 en memoria compartida entre `Camzu.exe` y el media source que
//! FrameServer carga en otro proceso.
//!
//! El layout es portable (solo `std` y atómicos) para poder probarlo en
//! cualquier SO; el mapeo de fichero lo pone `camzu-vcam-windows`. El anillo
//! tiene tres slots con estados atómicos (`FREE`/`WRITING`/`READY`/`READING`):
//! el escritor nunca toca un slot que un lector está copiando y el lector nunca
//! lee uno a medio escribir.
//!
//! ```text
//! offset 0                 HEADER_BYTES                    total
//! ┌────────────────────────┬──────────┬──────────┬──────────┐
//! │ cabecera (metadatos)   │ slot 0   │ slot 1   │ slot 2   │
//! └────────────────────────┴──────────┴──────────┴──────────┘
//! ```
//!
//! Cada slot es NV12 empaquetado: `width * height` bytes de Y seguidos de
//! `width * ceil(height / 2)` bytes de UV intercalado. El media source copia el
//! slot entero a la memoria del `IMFSample`, que es la única copia obligatoria.

use std::{
    ptr::NonNull,
    sync::atomic::{AtomicU32, AtomicU64, Ordering},
};

use thiserror::Error;

/// Identifica el anillo como de Camzu (`CVMZ` en little-endian).
pub const MAGIC: u32 = 0x5A4D_5643;
/// Versión del layout. Cambiarla invalida mapeos antiguos.
pub const VERSION: u32 = 1;
/// Slots del anillo: uno en escritura, uno listo y uno en lectura como máximo.
pub const SLOTS: usize = 3;
/// La cabecera ocupa una página para que los datos empiecen alineados.
pub const HEADER_BYTES: usize = 4096;
/// Alineación de cada slot.
pub const SLOT_ALIGN: usize = 64;

pub const SLOT_FREE: u32 = 0;
pub const SLOT_WRITING: u32 = 1;
pub const SLOT_READY: u32 = 2;
pub const SLOT_READING: u32 = 3;

const MAGIC_OFF: usize = 0;
const VERSION_OFF: usize = 4;
const WIDTH_OFF: usize = 8;
const HEIGHT_OFF: usize = 12;
const FORMAT_OFF: usize = 16;
const FULL_RANGE_OFF: usize = 20;
const SLOT_COUNT_OFF: usize = 24;
const SLOT_BYTES_OFF: usize = 28;
const STATE_OFF: usize = 64;
const GEN_OFF: usize = 96;
const TS_OFF: usize = 160;
const PUBLISHED_OFF: usize = 224;
/// Número de consumidores con el media source abierto. Lo escribe la DLL dentro
/// de FrameServer y lo lee `Camzu.exe` cada segundo.
const VIEWERS_OFF: usize = 228;

/// CLSID del media source (`camzu-vcam-source.dll`). El `sourceId` que se pasa a
/// `MFCreateVirtualCamera` debe ser exactamente este GUID en formato de registro.
pub const SOURCE_CLSID: u128 = 0xC4A7_E1B2_3D45_4F6A_9B18_7D2E_5F0A_1C43;

/// Devuelve el CLSID como `{XXXXXXXX-XXXX-XXXX-XXXX-XXXXXXXXXXXX}`.
pub fn source_clsid_string() -> String {
    let b = SOURCE_CLSID.to_be_bytes();
    format!(
        "{{{:02X}{:02X}{:02X}{:02X}-{:02X}{:02X}-{:02X}{:02X}-{:02X}{:02X}-{:02X}{:02X}{:02X}{:02X}{:02X}{:02X}}}",
        b[0],
        b[1],
        b[2],
        b[3],
        b[4],
        b[5],
        b[6],
        b[7],
        b[8],
        b[9],
        b[10],
        b[11],
        b[12],
        b[13],
        b[14],
        b[15]
    )
}

/// Carpeta compartida entre `Camzu.exe` y FrameServer.
///
/// FrameServer ejecuta el media source como `LOCAL SERVICE`/`SYSTEM`, así que ni
/// `%LOCALAPPDATA%` ni `%TEMP%` del usuario sirven: dentro de ese proceso
/// apuntan al perfil del servicio y el anillo nunca aparecía. `%ProgramData%` es
/// igual para todos. `--install-vcam` (elevado) crea la carpeta con una ACL que
/// deja escribir al usuario y a FrameServer.
pub fn shared_dir() -> std::path::PathBuf {
    let base = std::env::var_os("ProgramData")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| std::path::PathBuf::from(r"C:\ProgramData"));
    base.join("Camzu").join("run")
}

/// Ruta del fichero que hace de memoria compartida entre `Camzu.exe` y
/// FrameServer. Es un fichero normal (sin objeto kernel con nombre) para que el
/// media source pueda abrirlo desde otro proceso/usuario.
pub fn frame_file_path() -> std::path::PathBuf {
    shared_dir().join("vcam-frame.bin")
}

/// Registro de diagnóstico del media source (lo escribe la DLL dentro de
/// FrameServer, que no tiene consola).
pub fn source_log_path() -> std::path::PathBuf {
    shared_dir().join("vcam-source.log")
}

/// Contador atómico de consumidores dentro de la cabecera compartida.
///
/// # Safety
/// `base` debe apuntar a un mapeo del fichero de Camzu de al menos
/// `HEADER_BYTES` bytes que siga vivo mientras se use la referencia.
pub unsafe fn viewers_counter(base: NonNull<u8>) -> &'static AtomicU32 {
    // SAFETY: el llamador garantiza un mapeo válido; VIEWERS_OFF está dentro de
    // la cabecera y el campo está alineado a 4 bytes.
    unsafe { &*base.as_ptr().add(VIEWERS_OFF).cast::<AtomicU32>() }
}

/// Lee el número de aplicaciones usando la cámara virtual desde el proceso de
/// la app. Devuelve 0 si el fichero aún no existe o no se puede mapear.
#[cfg(windows)]
pub fn read_viewers() -> u32 {
    let Ok(mapping) = shm::MappedFile::open_full(&frame_file_path()) else {
        return 0;
    };
    if mapping.len() < HEADER_BYTES {
        return 0;
    }
    // SAFETY: `mapping` mantiene viva la vista mientras leemos el atómico.
    unsafe { viewers_counter(mapping.as_non_null()).load(Ordering::Acquire) }
}

/// Fuera de Windows no hay cámara virtual, así que nunca hay viewers.
#[cfg(not(windows))]
pub fn read_viewers() -> u32 {
    0
}

#[cfg(windows)]
pub mod acl;
#[cfg(windows)]
pub mod shm;

/// Formato que anuncia el anillo. Solo NV12 en v1.
pub const FORMAT_NV12: u32 = 0;

#[derive(Debug, Error, Clone, Copy, PartialEq, Eq)]
pub enum RingError {
    #[error("la memoria compartida es demasiado pequeña: {0} bytes")]
    TooSmall(usize),
    #[error("cabecera inválida (magic o versión)")]
    InvalidHeader,
    #[error("dimensiones inválidas: {0}x{1}")]
    InvalidSize(u32, u32),
    #[error("no hay ningún frame en escritura")]
    NoActiveFrame,
    #[error("el frame no cabe en un slot")]
    FrameTooLarge,
}

/// Layout calculado a partir de la resolución. Determinista para que ambos
/// procesos obtengan los mismos offsets sin negociación.
#[derive(Debug, Clone, Copy)]
pub struct RingLayout {
    pub width: u32,
    pub height: u32,
    pub y_bytes: usize,
    pub uv_bytes: usize,
    pub slot_bytes: usize,
    slot_stride: usize,
}

impl RingLayout {
    pub fn new(width: u32, height: u32) -> Result<Self, RingError> {
        if width == 0 || height == 0 || !width.is_multiple_of(2) || !height.is_multiple_of(2) {
            return Err(RingError::InvalidSize(width, height));
        }
        let width_usize = width as usize;
        let height_usize = height as usize;
        let y_bytes = width_usize
            .checked_mul(height_usize)
            .ok_or(RingError::InvalidSize(width, height))?;
        let uv_bytes = width_usize
            .checked_mul(height_usize.div_ceil(2))
            .ok_or(RingError::InvalidSize(width, height))?;
        let slot_bytes = y_bytes
            .checked_add(uv_bytes)
            .ok_or(RingError::InvalidSize(width, height))?;
        let slot_stride = align_up(slot_bytes, SLOT_ALIGN);
        Ok(Self {
            width,
            height,
            y_bytes,
            uv_bytes,
            slot_bytes,
            slot_stride,
        })
    }

    pub fn slot_offset(&self, index: usize) -> usize {
        HEADER_BYTES + index * self.slot_stride
    }

    pub fn total_bytes(&self) -> usize {
        HEADER_BYTES + SLOTS * self.slot_stride
    }
}

const fn align_up(value: usize, align: usize) -> usize {
    (value + align - 1) & !(align - 1)
}

/// Configuración publicada por el escritor y leída por el media source.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RingConfig {
    pub width: u32,
    pub height: u32,
    pub full_range: bool,
    pub slot_bytes: usize,
}

/// Frame prestado por el escritor para que `swscale` escriba directo en el slot.
///
/// Tiene la misma forma que `camzu_core::FrameBuffer`, pero `camzu-vcam-ipc` no
/// depende de `camzu-core` a propósito: la DLL del media source no debe enlazar
/// FFmpeg. `camzu-vcam-windows` lo convierte a `FrameBuffer`.
pub struct RingFrame<'a> {
    pub width: u32,
    pub height: u32,
    pub full_range: bool,
    pub timestamp_us: u64,
    /// `[Y, UV, vacío]`; NV12 empaquetado.
    pub planes: [&'a mut [u8]; 3],
    pub strides: [usize; 3],
}

/// Lado escritor. Vive en el hilo `camzu-decode` dentro de `Camzu.exe`.
pub struct RingWriter {
    base: NonNull<u8>,
    layout: RingLayout,
    full_range: bool,
    active: Option<usize>,
    active_timestamp: u64,
}

// SAFETY: el puntero apunta a un mapeo de fichero, no a memoria de un hilo. El
// `Mutex` del servidor garantiza que solo un hilo use el escritor a la vez.
unsafe impl Send for RingWriter {}

impl RingWriter {
    /// Inicializa la cabecera sobre memoria ya reservada (`total_bytes`).
    ///
    /// # Safety
    /// `base` debe apuntar a `len` bytes alineados a `SLOT_ALIGN`, escribibles y
    /// que sobrevivan mientras viva el escritor.
    pub unsafe fn create(
        base: NonNull<u8>,
        len: usize,
        width: u32,
        height: u32,
        full_range: bool,
    ) -> Result<Self, RingError> {
        let layout = RingLayout::new(width, height)?;
        if len < layout.total_bytes() {
            return Err(RingError::TooSmall(len));
        }
        // SAFETY: el llamador garantiza `len` bytes escribibles; todos los
        // offsets usados están dentro de `layout.total_bytes() <= len`.
        unsafe {
            std::ptr::write_bytes(base.as_ptr(), 0, HEADER_BYTES);
            write_u32(base, MAGIC_OFF, 0);
            write_u32(base, VERSION_OFF, VERSION);
            write_u32(base, WIDTH_OFF, width);
            write_u32(base, HEIGHT_OFF, height);
            write_u32(base, FORMAT_OFF, FORMAT_NV12);
            write_u32(base, FULL_RANGE_OFF, u32::from(full_range));
            write_u32(base, SLOT_COUNT_OFF, SLOTS as u32);
            write_u32(base, SLOT_BYTES_OFF, layout.slot_bytes as u32);
            // El magic se publica al final, con Release, para que un lector que
            // vea un magic válido vea también el resto de la cabecera.
            atomic_u32(base, MAGIC_OFF).store(MAGIC, Ordering::Release);
        }
        Ok(Self {
            base,
            layout,
            full_range,
            active: None,
            active_timestamp: 0,
        })
    }

    pub fn layout(&self) -> RingLayout {
        self.layout
    }

    /// Reclama un slot libre y devuelve sus planos para que `swscale` escriba
    /// directo. `None` si no hay slot libre (se descarta el frame).
    pub fn begin(&mut self, timestamp_us: u64) -> Option<RingFrame<'_>> {
        if self.active.is_some() {
            return None;
        }
        let index = (0..SLOTS).find(|&index| {
            self.state(index)
                .compare_exchange(
                    SLOT_FREE,
                    SLOT_WRITING,
                    Ordering::Acquire,
                    Ordering::Relaxed,
                )
                .is_ok()
        })?;
        self.active = Some(index);
        self.active_timestamp = timestamp_us;

        // SAFETY: el slot `index` está en WRITING, así que es exclusivo del
        // escritor, y su región mide exactamente `layout.slot_bytes`.
        let (y, uv) = unsafe {
            let slot = self.base.as_ptr().add(self.layout.slot_offset(index));
            (
                std::slice::from_raw_parts_mut(slot, self.layout.y_bytes),
                std::slice::from_raw_parts_mut(slot.add(self.layout.y_bytes), self.layout.uv_bytes),
            )
        };
        let empty: &mut [u8] = &mut [];
        Some(RingFrame {
            width: self.layout.width,
            height: self.layout.height,
            full_range: self.full_range,
            timestamp_us,
            planes: [y, uv, empty],
            strides: [self.layout.width as usize, self.layout.width as usize, 0],
        })
    }

    /// Publica el slot reclamado por `begin` como el frame más reciente.
    pub fn commit(&mut self) -> Result<(), RingError> {
        let Some(index) = self.active.take() else {
            return Err(RingError::NoActiveFrame);
        };
        let generation = self.published().load(Ordering::Relaxed) + 1;
        self.timestamp(index)
            .store(self.active_timestamp, Ordering::Relaxed);
        self.generation(index).store(generation, Ordering::Relaxed);
        self.state(index).store(SLOT_READY, Ordering::Release);
        self.published().store(generation, Ordering::Release);
        Ok(())
    }

    /// Devuelve el slot a `FREE` sin publicarlo.
    pub fn cancel(&mut self) {
        if let Some(index) = self.active.take() {
            self.state(index).store(SLOT_FREE, Ordering::Release);
        }
    }

    fn state(&self, index: usize) -> &AtomicU32 {
        // SAFETY: la cabecera mide HEADER_BYTES y STATE_OFF + 4*SLOTS está
        // dentro; `base` está alineado a SLOT_ALIGN y el offset es múltiplo de 4.
        unsafe { atomic_u32(self.base, STATE_OFF + index * 4) }
    }

    fn generation(&self, index: usize) -> &AtomicU64 {
        // SAFETY: GEN_OFF + 8*SLOTS cabe en la cabecera y el offset es múltiplo
        // de 8; `base` está alineado a 64.
        unsafe { atomic_u64(self.base, GEN_OFF + index * 8) }
    }

    fn timestamp(&self, index: usize) -> &AtomicU64 {
        // SAFETY: igual que `generation`.
        unsafe { atomic_u64(self.base, TS_OFF + index * 8) }
    }

    fn published(&self) -> &AtomicU64 {
        // SAFETY: PUBLISHED_OFF cabe en la cabecera y está alineado a 8.
        unsafe { atomic_u64(self.base, PUBLISHED_OFF) }
    }
}

/// Lado lector. Vive en el proceso de FrameServer (la DLL del media source).
pub struct RingReader {
    base: NonNull<u8>,
    layout: RingLayout,
    config: RingConfig,
}

// SAFETY: mismo razonamiento que `RingWriter`: apunta a un mapeo de fichero.
unsafe impl Send for RingReader {}

impl RingReader {
    /// Se engancha a un anillo ya inicializado.
    ///
    /// # Safety
    /// `base` debe apuntar a `len` bytes alineados a `SLOT_ALIGN` y legibles
    /// mientras viva el lector.
    pub unsafe fn attach(base: NonNull<u8>, len: usize) -> Result<Self, RingError> {
        if len < HEADER_BYTES {
            return Err(RingError::TooSmall(len));
        }
        // SAFETY: `len >= HEADER_BYTES`; los offsets leídos caben.
        let (magic, version, width, height, format, full_range, slot_count, slot_bytes) = unsafe {
            (
                atomic_u32(base, MAGIC_OFF).load(Ordering::Acquire),
                read_u32(base, VERSION_OFF),
                read_u32(base, WIDTH_OFF),
                read_u32(base, HEIGHT_OFF),
                read_u32(base, FORMAT_OFF),
                read_u32(base, FULL_RANGE_OFF),
                read_u32(base, SLOT_COUNT_OFF),
                read_u32(base, SLOT_BYTES_OFF),
            )
        };
        if magic != MAGIC || version != VERSION || slot_count != SLOTS as u32 {
            return Err(RingError::InvalidHeader);
        }
        if format != FORMAT_NV12 {
            return Err(RingError::InvalidHeader);
        }
        let layout = RingLayout::new(width, height)?;
        if slot_bytes as usize != layout.slot_bytes {
            return Err(RingError::InvalidHeader);
        }
        if len < layout.total_bytes() {
            return Err(RingError::TooSmall(len));
        }
        let config = RingConfig {
            width,
            height,
            full_range: full_range != 0,
            slot_bytes: layout.slot_bytes,
        };
        Ok(Self {
            base,
            layout,
            config,
        })
    }

    pub fn config(&self) -> RingConfig {
        self.config
    }

    /// `true` si hay algún frame publicado que nadie ha leído todavía. No toma
    /// el slot: sirve para decidir si merece la pena reservar un buffer.
    pub fn has_ready(&self) -> bool {
        (0..SLOTS).any(|index| self.state(index).load(Ordering::Acquire) == SLOT_READY)
    }

    /// Reclama el frame `READY` más reciente. Si otro lector se lo lleva antes,
    /// devuelve `None`.
    pub fn acquire(&mut self) -> Option<FrameGuard<'_>> {
        let mut best: Option<(usize, u64)> = None;
        for index in 0..SLOTS {
            if self.state(index).load(Ordering::Acquire) == SLOT_READY {
                let generation = self.generation(index).load(Ordering::Acquire);
                if best.is_none_or(|(_, current)| generation > current) {
                    best = Some((index, generation));
                }
            }
        }
        let (index, generation) = best?;
        if self
            .state(index)
            .compare_exchange(
                SLOT_READY,
                SLOT_READING,
                Ordering::Acquire,
                Ordering::Relaxed,
            )
            .is_err()
        {
            return None;
        }
        let timestamp_us = self.timestamp(index).load(Ordering::Acquire);
        Some(FrameGuard {
            base: self.base,
            layout: self.layout,
            index,
            generation,
            timestamp_us,
            _lifetime: std::marker::PhantomData,
        })
    }

    fn state(&self, index: usize) -> &AtomicU32 {
        // SAFETY: igual que en el escritor.
        unsafe { atomic_u32(self.base, STATE_OFF + index * 4) }
    }

    fn generation(&self, index: usize) -> &AtomicU64 {
        // SAFETY: igual que en el escritor.
        unsafe { atomic_u64(self.base, GEN_OFF + index * 8) }
    }

    fn timestamp(&self, index: usize) -> &AtomicU64 {
        // SAFETY: igual que en el escritor.
        unsafe { atomic_u64(self.base, TS_OFF + index * 8) }
    }
}

/// Frame prestado por el anillo. Mientras viva, el slot está en `READING` y el
/// escritor no puede reutilizarlo. Al soltarlo vuelve a `FREE`.
pub struct FrameGuard<'a> {
    base: NonNull<u8>,
    layout: RingLayout,
    index: usize,
    generation: u64,
    timestamp_us: u64,
    // El guard presta el lector para que no se pueda reclamar otro frame a la
    // vez; el dato vive en el mapeo, no en el lector.
    _lifetime: std::marker::PhantomData<&'a mut RingReader>,
}

impl FrameGuard<'_> {
    /// Bytes NV12 empaquetados del slot (Y y luego UV).
    pub fn data(&self) -> &[u8] {
        // SAFETY: el slot está en READING, es exclusivo del lector y mide
        // `layout.slot_bytes`.
        unsafe {
            std::slice::from_raw_parts(
                self.base.as_ptr().add(self.layout.slot_offset(self.index)),
                self.layout.slot_bytes,
            )
        }
    }

    pub fn timestamp_us(&self) -> u64 {
        self.timestamp_us
    }

    pub fn generation(&self) -> u64 {
        self.generation
    }
}

impl Drop for FrameGuard<'_> {
    fn drop(&mut self) {
        // SAFETY: el slot está en READING y solo este guard puede liberarlo.
        unsafe { atomic_u32(self.base, STATE_OFF + self.index * 4) }
            .store(SLOT_FREE, Ordering::Release);
    }
}

/// # Safety
/// `base` debe apuntar a una región válida y alineada a 4 durante la vida del
/// atómico devuelto.
unsafe fn atomic_u32(base: NonNull<u8>, offset: usize) -> &'static AtomicU32 {
    // SAFETY: el llamador garantiza la alineación y la validez.
    unsafe { &*base.as_ptr().add(offset).cast::<AtomicU32>() }
}

/// # Safety
/// `base` debe apuntar a una región válida y alineada a 8 durante la vida del
/// atómico devuelto.
unsafe fn atomic_u64(base: NonNull<u8>, offset: usize) -> &'static AtomicU64 {
    // SAFETY: el llamador garantiza la alineación y la validez.
    unsafe { &*base.as_ptr().add(offset).cast::<AtomicU64>() }
}

/// # Safety
/// `base..base+offset+4` debe ser escribible.
unsafe fn write_u32(base: NonNull<u8>, offset: usize, value: u32) {
    // SAFETY: el llamador garantiza la región; `write_unaligned` no exige
    // alineación.
    unsafe {
        base.as_ptr()
            .add(offset)
            .cast::<u32>()
            .write_unaligned(value)
    }
}

/// # Safety
/// `base..base+offset+4` debe ser legible.
unsafe fn read_u32(base: NonNull<u8>, offset: usize) -> u32 {
    // SAFETY: el llamador garantiza la región; `read_unaligned` no exige
    // alineación.
    unsafe { base.as_ptr().add(offset).cast::<u32>().read_unaligned() }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::alloc::Layout;

    /// Memoria alineada a `SLOT_ALIGN` para poder crear el anillo.
    struct Aligned {
        ptr: *mut u8,
        layout: Layout,
    }

    impl Aligned {
        fn zeroed(len: usize) -> Self {
            let layout = Layout::from_size_align(len, SLOT_ALIGN).expect("layout");
            // SAFETY: layout tiene tamaño > 0.
            let ptr = unsafe { std::alloc::alloc_zeroed(layout) };
            assert!(!ptr.is_null(), "alloc");
            Self { ptr, layout }
        }

        fn base(&self) -> NonNull<u8> {
            NonNull::new(self.ptr).expect("ptr")
        }
    }

    impl Drop for Aligned {
        fn drop(&mut self) {
            // SAFETY: se reservó con el mismo layout.
            unsafe { std::alloc::dealloc(self.ptr, self.layout) };
        }
    }

    fn writer() -> (Aligned, RingWriter) {
        let layout = RingLayout::new(64, 32).expect("layout");
        let memory = Aligned::zeroed(layout.total_bytes());
        // SAFETY: memoria alineada y del tamaño total.
        let writer =
            unsafe { RingWriter::create(memory.base(), layout.total_bytes(), 64, 32, false) }
                .expect("crear anillo");
        (memory, writer)
    }

    #[test]
    fn layout_matches_nv12() {
        let layout = RingLayout::new(1280, 720).expect("layout");
        assert_eq!(layout.y_bytes, 1280 * 720);
        assert_eq!(layout.uv_bytes, 1280 * 360);
        assert_eq!(layout.slot_bytes, 1280 * 720 * 3 / 2);
        assert_eq!(layout.slot_offset(0), HEADER_BYTES);
        assert!(layout.slot_offset(1) >= layout.slot_offset(0) + layout.slot_bytes);
        assert_eq!(
            layout.total_bytes(),
            HEADER_BYTES + SLOTS * layout.slot_stride
        );
    }

    #[test]
    fn clsid_string_has_registry_format() {
        assert_eq!(
            source_clsid_string(),
            "{C4A7E1B2-3D45-4F6A-9B18-7D2E5F0A1C43}"
        );
    }

    #[test]
    fn viewers_counter_is_shared() {
        let memory = Aligned::zeroed(HEADER_BYTES);
        // SAFETY: memoria alineada y del tamaño de la cabecera.
        let counter = unsafe { viewers_counter(memory.base()) };
        assert_eq!(counter.load(Ordering::Relaxed), 0);
        counter.store(2, Ordering::Release);
        // SAFETY: la misma vista sigue viva.
        let same = unsafe { viewers_counter(memory.base()) };
        assert_eq!(same.load(Ordering::Acquire), 2);
    }

    #[test]
    fn rejects_odd_dimensions() {
        assert!(matches!(
            RingLayout::new(1279, 720),
            Err(RingError::InvalidSize(_, _))
        ));
        assert!(matches!(
            RingLayout::new(0, 720),
            Err(RingError::InvalidSize(_, _))
        ));
    }

    #[test]
    fn write_then_read_round_trip() {
        let (memory, mut writer) = writer();
        let timestamp = 33_333;
        {
            let buffer = writer.begin(timestamp).expect("slot libre");
            assert_eq!(buffer.width, 64);
            assert_eq!(buffer.planes[0].len(), 64 * 32);
            buffer.planes[0].fill(0xAA);
            buffer.planes[1].fill(0x55);
        }
        writer.commit().expect("commit");

        // SAFETY: la memoria sigue viva y el writer no la libera.
        let mut reader =
            unsafe { RingReader::attach(memory.base(), memory.layout.size()) }.expect("attach");
        let frame = reader.acquire().expect("frame listo");
        assert_eq!(frame.timestamp_us(), timestamp);
        assert_eq!(frame.data().len(), 64 * 32 * 3 / 2);
        assert!(frame.data()[..64 * 32].iter().all(|b| *b == 0xAA));
        assert!(frame.data()[64 * 32..].iter().all(|b| *b == 0x55));
    }

    #[test]
    fn unread_slots_are_not_overwritten() {
        let (_memory, mut writer) = writer();
        // Publica tres frames sin leer: los tres slots quedan READY.
        for _ in 0..SLOTS {
            let buffer = writer.begin(1).expect("slot libre");
            buffer.planes[0][0] = 1;
            writer.commit().expect("commit");
        }
        assert!(
            writer.begin(1).is_none(),
            "no debe reescribir un slot READY sin lector"
        );
    }

    #[test]
    fn reader_frees_slot_for_writer() {
        let (memory, mut writer) = writer();
        for _ in 0..SLOTS {
            let buffer = writer.begin(1).expect("slot libre");
            buffer.planes[0][0] = 1;
            writer.commit().expect("commit");
        }
        assert!(writer.begin(1).is_none(), "los tres slots están ocupados");

        // SAFETY: la memoria sigue viva.
        let mut reader =
            unsafe { RingReader::attach(memory.base(), memory.layout.size()) }.expect("attach");
        {
            let frame = reader.acquire().expect("hay un frame listo");
            assert_eq!(frame.timestamp_us(), 1);
        } // al soltar el guard, el slot vuelve a FREE

        assert!(
            writer.begin(2).is_some(),
            "el escritor debe recuperar el slot liberado"
        );
    }

    #[test]
    fn cancel_returns_slot_to_free() {
        let (memory, mut writer) = writer();
        let buffer = writer.begin(7).expect("slot libre");
        buffer.planes[0].fill(9);
        writer.cancel();

        // El slot volvió a FREE: se puede reutilizar y el lector no ve nada.
        // SAFETY: la memoria sigue viva.
        let mut reader =
            unsafe { RingReader::attach(memory.base(), memory.layout.size()) }.expect("attach");
        assert!(
            reader.acquire().is_none(),
            "un frame cancelado no se publica"
        );
        assert!(writer.begin(8).is_some(), "el slot debe estar libre");
    }

    #[test]
    fn attach_rejects_garbage() {
        let memory = Aligned::zeroed(RingLayout::new(64, 32).expect("layout").total_bytes());
        // SAFETY: memoria válida pero sin magic.
        let result = unsafe { RingReader::attach(memory.base(), memory.layout.size()) };
        assert!(matches!(result, Err(RingError::InvalidHeader)));
    }

    #[test]
    fn commit_without_begin_fails() {
        let (_memory, mut writer) = writer();
        assert_eq!(writer.commit(), Err(RingError::NoActiveFrame));
    }
}
