//! ACL del directorio/fichero compartido entre `Camzu.exe` y FrameServer.
//!
//! El media source corre dentro de `svchost` (FrameServer) como `LOCAL SERVICE`
//! o `SYSTEM`. Un fichero creado por el usuario en su perfil hereda una ACL que
//! el servicio no puede abrir, y por eso el anillo no se veía. Aquí damos
//! acceso explícito de lectura/escritura a servicio, sistema, administradores y
//! usuarios autenticados.

use std::{io, os::windows::ffi::OsStrExt, path::Path};

use windows::{
    Win32::{
        Foundation::{HLOCAL, LocalFree},
        Security::{
            ACL,
            Authorization::{
                ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1,
                SE_FILE_OBJECT, SetNamedSecurityInfoW,
            },
            DACL_SECURITY_INFORMATION, GetSecurityDescriptorDacl, PSECURITY_DESCRIPTOR,
            UNPROTECTED_DACL_SECURITY_INFORMATION,
        },
    },
    core::{PCWSTR, PWSTR},
};

/// SY/BA control total; LS (servicio local), NS, AU y AC lectura/escritura.
/// `OICI` hace que los ficheros nuevos hereden estos permisos.
pub const DIR_SDDL: &str = "D:(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)(A;OICI;GRGWGX;;;LS)\
(A;OICI;GRGWGX;;;NS)(A;OICI;GRGWGX;;;AU)(A;OICI;GRGWGX;;;AC)";

/// Mismo reparto para un fichero suelto (sin banderas de herencia).
pub const FILE_SDDL: &str = "D:(A;;FA;;;SY)(A;;FA;;;BA)(A;;GRGWGX;;;LS)\
(A;;GRGWGX;;;NS)(A;;GRGWGX;;;AU)(A;;GRGWGX;;;AC)";

fn wide(text: &std::ffi::OsStr) -> Vec<u16> {
    text.encode_wide().chain(std::iter::once(0)).collect()
}

/// Sustituye la DACL de `path` por la descrita en `sddl`.
pub fn apply_dacl(path: &Path, sddl: &str) -> io::Result<()> {
    let sddl_w = wide(std::ffi::OsStr::new(sddl));
    let mut path_w = wide(path.as_os_str());
    let mut descriptor = PSECURITY_DESCRIPTOR::default();
    // SAFETY: `sddl_w` termina en NUL y vive durante la llamada; el descriptor
    // devuelto se libera con `LocalFree` más abajo.
    unsafe {
        ConvertStringSecurityDescriptorToSecurityDescriptorW(
            PCWSTR(sddl_w.as_ptr()),
            SDDL_REVISION_1,
            &mut descriptor,
            None,
        )
    }
    .map_err(io::Error::other)?;

    let mut present = false.into();
    let mut defaulted = false.into();
    let mut dacl: *mut ACL = std::ptr::null_mut();
    // SAFETY: `descriptor` es válido hasta el `LocalFree`; los punteros de
    // salida apuntan a variables locales.
    let result =
        unsafe { GetSecurityDescriptorDacl(descriptor, &mut present, &mut dacl, &mut defaulted) }
            .map_err(io::Error::other)
            .and_then(|()| {
                // SAFETY: `path_w` termina en NUL; `dacl` apunta dentro de `descriptor`,
                // que sigue vivo. `SetNamedSecurityInfoW` copia la ACL.
                let status = unsafe {
                    SetNamedSecurityInfoW(
                        PWSTR(path_w.as_mut_ptr()),
                        SE_FILE_OBJECT,
                        DACL_SECURITY_INFORMATION | UNPROTECTED_DACL_SECURITY_INFORMATION,
                        None,
                        None,
                        Some(dacl),
                        None,
                    )
                };
                status.ok().map_err(io::Error::other)
            });
    // SAFETY: el descriptor lo reservó la función de conversión con LocalAlloc.
    unsafe {
        let _ = LocalFree(Some(HLOCAL(descriptor.0)));
    }
    result
}

/// Da acceso a FrameServer a un directorio compartido.
pub fn grant_dir(path: &Path) -> io::Result<()> {
    apply_dacl(path, DIR_SDDL)
}

/// Da acceso a FrameServer a un fichero (el anillo de frames).
pub fn grant_file(path: &Path) -> io::Result<()> {
    apply_dacl(path, FILE_SDDL)
}
