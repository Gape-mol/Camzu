//! Mapeo del fichero de frames en Windows.
//!
//! El fichero es anónimo desde el punto de vista del kernel (no hay objeto con
//! nombre), así que FrameServer lo abre por ruta y lo mapea con su propio
//! `CreateFileMappingW`. El tamaño lo fija el escritor antes de publicar.

use std::{
    fs::OpenOptions,
    io,
    os::windows::{fs::OpenOptionsExt, io::AsRawHandle},
    path::Path,
    ptr::NonNull,
};

use windows::{
    Win32::{
        Foundation::{CloseHandle, HANDLE},
        System::Memory::{
            CreateFileMappingW, FILE_MAP_ALL_ACCESS, MEMORY_MAPPED_VIEW_ADDRESS, MapViewOfFile,
            PAGE_READWRITE, UnmapViewOfFile,
        },
    },
    core::PCWSTR,
};

/// Vista mapeada de solo lectura/escritura sobre el fichero de frames.
pub struct MappedFile {
    mapping: HANDLE,
    view: MEMORY_MAPPED_VIEW_ADDRESS,
    len: usize,
}

// SAFETY: la vista pertenece al proceso; mover el handle a otro hilo no duplica
// la propiedad y el `Mutex` del servidor serializa el acceso al escritor.
unsafe impl Send for MappedFile {}

impl MappedFile {
    /// Crea (o trunca) el fichero y lo mapea con `len` bytes.
    pub fn create(path: &Path, len: usize) -> io::Result<Self> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
            // Solo funciona si la carpeta es nuestra o somos admin; `--install-vcam`
            // ya la dejó lista, así que el fallo aquí se ignora.
            let _ = crate::acl::grant_dir(parent);
        }
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            // Evita que el gestor de caché escriba a disco un fichero que solo
            // sirve de memoria compartida (3 frames NV12 ≈ 4 MB a 30 fps).
            .attributes(0x100) // FILE_ATTRIBUTE_TEMPORARY
            .share_mode(7) // lectura | escritura | borrado: FrameServer lo abre a la vez
            .open(path)?;
        // Si ya existía creado por otra cuenta o versión, no es fatal.
        let _ = crate::acl::grant_file(path);
        // Nunca reducimos el fichero: FrameServer puede tener una vista activa
        // y acceder más allá del nuevo EOF provocaría una violación de acceso.
        if file.metadata()?.len() < len as u64 {
            file.set_len(len as u64)?;
        }
        Self::map(HANDLE(file.as_raw_handle()), len)
    }

    /// Abre un fichero ya creado por el escritor. El media source lo usa.
    pub fn open(path: &Path, len: usize) -> io::Result<Self> {
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .share_mode(7)
            .open(path)?;
        Self::map(HANDLE(file.as_raw_handle()), len)
    }

    /// Abre el mapeo completo usando el tamaño actual del fichero. El media
    /// source no conoce la resolución hasta que lee la cabecera.
    pub fn open_full(path: &Path) -> io::Result<Self> {
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .share_mode(7)
            .open(path)?;
        let len = file.metadata()?.len() as usize;
        Self::map(HANDLE(file.as_raw_handle()), len)
    }

    fn map(file: HANDLE, len: usize) -> io::Result<Self> {
        // SAFETY: `file` es un handle válido mientras `MappedFile` viva; con
        // tamaño 0,0 el mapeo toma el tamaño actual del fichero.
        let mapping =
            unsafe { CreateFileMappingW(file, None, PAGE_READWRITE, 0, 0, PCWSTR::null()) }
                .map_err(io::Error::other)?;
        // SAFETY: `mapping` es válido y pedimos `len` bytes con acceso total.
        let view = unsafe { MapViewOfFile(mapping, FILE_MAP_ALL_ACCESS, 0, 0, len) };
        if view.Value.is_null() {
            let error = io::Error::last_os_error();
            // SAFETY: el mapeo se creó y todavía no se ha cerrado.
            unsafe {
                let _ = CloseHandle(mapping);
            }
            return Err(error);
        }
        Ok(Self { mapping, view, len })
    }

    /// Puntero al inicio de la vista. La vista está alineada a página.
    pub fn as_ptr(&self) -> *mut u8 {
        self.view.Value.cast()
    }

    pub fn as_non_null(&self) -> NonNull<u8> {
        // SAFETY: `map` comprobó que la vista no es nula.
        unsafe { NonNull::new_unchecked(self.view.Value.cast()) }
    }

    pub fn len(&self) -> usize {
        self.len
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }
}

impl Drop for MappedFile {
    fn drop(&mut self) {
        // SAFETY: `view` y `mapping` se crearon en `map` y no se han liberado.
        unsafe {
            let _ = UnmapViewOfFile(self.view);
            let _ = CloseHandle(self.mapping);
        }
    }
}
