//! Registro COM y ciclo de vida del dispositivo `MFCreateVirtualCamera`.
//!
//! Todo MF se ejecuta en un hilo propio: `MFCreateVirtualCamera` puede mostrar
//! el diálogo de permiso de privacidad y nunca debe llamarse desde el reactor ni
//! desde el event loop de Slint.

use std::{
    path::{Path, PathBuf},
    sync::mpsc::{self, Receiver, RecvTimeoutError, Sender},
    thread::{self, JoinHandle},
};

use anyhow::{Context, Result};
use camzu_vcam_ipc::source_clsid_string;
use windows::{
    Win32::{
        Foundation::WIN32_ERROR,
        Media::MediaFoundation::{
            IMFAsyncCallback, MF_VERSION, MFCreateVirtualCamera, MFSTARTUP_FULL, MFShutdown,
            MFStartup, MFVirtualCameraAccess_CurrentUser, MFVirtualCameraLifetime_Session,
            MFVirtualCameraType_SoftwareCameraSource,
        },
        System::Com::{COINIT_MULTITHREADED, CoInitializeEx, CoUninitialize},
        System::Registry::{
            HKEY, HKEY_LOCAL_MACHINE, KEY_READ, KEY_WRITE, REG_OPTION_NON_VOLATILE, REG_SZ,
            RegCloseKey, RegCreateKeyExW, RegDeleteTreeW, RegOpenKeyExW, RegSetValueExW,
        },
    },
    core::{HSTRING, PCWSTR},
};

/// El media source lo cargan FrameServer y Frame Server Monitor (Local Service
/// y Local System), así que el registro debe estar en HKLM y la DLL en una
/// ruta legible por esos servicios. Requiere administrador.
fn clsid_key() -> String {
    format!(r"Software\Classes\CLSID\{}", source_clsid_string())
}

/// Comprueba si ya existe el registro COM sin necesidad de administrador.
pub fn is_registered() -> bool {
    let path = HSTRING::from(clsid_key());
    let mut handle = HKEY::default();
    // SAFETY: `path` es válido y `handle` se inicializa.
    let code = unsafe { RegOpenKeyExW(HKEY_LOCAL_MACHINE, &path, None, KEY_READ, &mut handle) };
    if code.is_ok() {
        // SAFETY: la clave se abrió arriba.
        unsafe {
            let _ = RegCloseKey(handle);
        }
        return true;
    }
    false
}

/// Copia la DLL a `%ProgramData%\\Camzu`, prepara la carpeta compartida con el
/// anillo (con ACL para FrameServer) y registra el CLSID en HKLM.
pub fn install_source() -> Result<()> {
    let dll = source_dll_path()?;
    let installed = installed_dll_path();
    if let Some(parent) = installed.parent() {
        std::fs::create_dir_all(parent).context("no se pudo crear el directorio de instalación")?;
    }

    // FrameServer (LocalService) escribe el contador de viewers en el anillo:
    // la carpeta necesita una ACL explícita.
    let run_dir = camzu_vcam_ipc::shared_dir();
    std::fs::create_dir_all(&run_dir)
        .with_context(|| format!("no se pudo crear {}", run_dir.display()))?;
    camzu_vcam_ipc::acl::grant_dir(&run_dir)
        .with_context(|| format!("no se pudieron fijar los permisos de {}", run_dir.display()))?;

    // Limpieza de DLLs antiguas que no se pudieron borrar en instalaciones previas.
    if let Some(parent) = installed.parent() {
        remove_stale_dlls(parent);
    }

    if let Err(err) = std::fs::copy(&dll, &installed) {
        // FrameServer mantiene la DLL cargada y Windows no deja sobrescribirla,
        // pero sí renombrarla: la apartamos y copiamos la nueva en su sitio.
        tracing::info!("copia directa de la DLL falló ({err}); renombrando la anterior");
        let aside = installed.with_extension(format!("dll.old{}", std::process::id()));
        std::fs::rename(&installed, &aside)
            .with_context(|| format!("no se pudo apartar {}", installed.display()))?;
        std::fs::copy(&dll, &installed)
            .with_context(|| format!("no se pudo copiar la DLL a {}", installed.display()))?;
        let _ = std::fs::remove_file(&aside);
    }
    register_com(&installed)?;
    tracing::info!(
        "media source instalado en {}; carpeta compartida {}",
        installed.display(),
        run_dir.display()
    );
    Ok(())
}

fn remove_stale_dlls(dir: &Path) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        if name.to_string_lossy().contains(".dll.old") {
            let _ = std::fs::remove_file(entry.path());
        }
    }
}

/// `true` si la DLL instalada en ProgramData es la misma que la que acompaña al
/// ejecutable (mismo tamaño y fecha). Si no, `Camzu.exe --install-vcam` elevado
/// la actualiza; sin eso FrameServer seguiría cargando la versión antigua.
pub fn installed_is_current() -> bool {
    let Ok(source) = source_dll_path() else {
        return true;
    };
    let installed = installed_dll_path();
    let (Ok(a), Ok(b)) = (std::fs::metadata(source), std::fs::metadata(installed)) else {
        return false;
    };
    a.len() == b.len() && a.modified().ok() == b.modified().ok()
}

/// Ruta legible por los servicios de Frame Server.
pub fn installed_dll_path() -> PathBuf {
    let base = std::env::var_os("ProgramData")
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir);
    base.join("Camzu").join("camzu_vcam_source.dll")
}

struct Key(HKEY);

impl Drop for Key {
    fn drop(&mut self) {
        // SAFETY: `self.0` se abrió con RegCreateKeyExW y se cierra una sola vez.
        unsafe {
            let _ = RegCloseKey(self.0);
        }
    }
}

fn create_key(parent: HKEY, path: &str) -> Result<Key> {
    let path = HSTRING::from(path);
    let mut handle = HKEY::default();
    // SAFETY: `path` es un HSTRING con terminador nulo y `handle` se inicializa.
    let code = unsafe {
        RegCreateKeyExW(
            parent,
            &path,
            None,
            PCWSTR::null(),
            REG_OPTION_NON_VOLATILE,
            KEY_WRITE,
            None,
            &mut handle,
            None,
        )
    };
    code.ok()
        .with_context(|| format!("no se pudo crear la clave {path:?}"))?;
    Ok(Key(handle))
}

fn set_string(key: HKEY, name: Option<&str>, value: &str) -> Result<()> {
    let wide: Vec<u16> = value.encode_utf16().chain(std::iter::once(0)).collect();
    // SAFETY: `wide` contiene UTF-16 con terminador; RegSetValueExW solo lee.
    let bytes = unsafe {
        std::slice::from_raw_parts(wide.as_ptr().cast::<u8>(), wide.len() * size_of::<u16>())
    };
    let name = name.map(HSTRING::from);
    // SAFETY: `key` es válido y `bytes` apunta a `wide`, que sigue vivo.
    let code = unsafe {
        RegSetValueExW(
            key,
            name.as_ref()
                .map_or(PCWSTR::null(), |name| PCWSTR(name.as_ptr())),
            None,
            REG_SZ,
            Some(bytes),
        )
    };
    code.ok()
        .with_context(|| format!("no se pudo escribir {name:?}"))?;
    Ok(())
}

/// Registra el CLSID de la DLL del media source para que FrameServer pueda
/// crear el objeto desde otro proceso.
pub fn register_com(dll_path: &Path) -> Result<()> {
    let dll_path = dll_path
        .to_str()
        .context("la ruta de la DLL del media source no es UTF-8")?;
    let key = create_key(HKEY_LOCAL_MACHINE, &clsid_key())
        .context("se necesita administrador: ejecuta Camzu.exe --install-vcam elevado")?;
    set_string(key.0, None, "Camzu Virtual Camera Source")?;
    let server = create_key(key.0, "InprocServer32")?;
    set_string(server.0, None, dll_path)?;
    set_string(server.0, Some("ThreadingModel"), "Both")?;
    Ok(())
}

/// Quita el registro COM. No toca el dispositivo MF, que vive solo mientras la
/// app está abierta (`MFVirtualCameraLifetime_Session`).
pub fn unregister_com() -> Result<()> {
    let path = HSTRING::from(clsid_key());
    // SAFETY: `path` es válido y HKEY_LOCAL_MACHINE es una clave predefinida.
    let code = unsafe { RegDeleteTreeW(HKEY_LOCAL_MACHINE, &path) };
    if code == WIN32_ERROR(2) {
        return Ok(()); // no existía
    }
    code.ok()
        .context("no se pudo quitar el registro COM de Camzu (¿se necesita administrador?)")
}

/// Ruta esperada de la DLL junto al ejecutable.
pub fn source_dll_path() -> Result<PathBuf> {
    let exe = std::env::current_exe().context("no se pudo obtener la ruta del ejecutable")?;
    Ok(exe
        .parent()
        .context("el ejecutable no tiene directorio padre")?
        .join("camzu_vcam_source.dll"))
}

/// Dispositivo MF registrado. Al soltarlo se detiene el hilo y Windows retira
/// la cámara de la lista de dispositivos.
pub struct DeviceHandle {
    stop: Option<Sender<()>>,
    thread: Option<JoinHandle<()>>,
}

impl Drop for DeviceHandle {
    fn drop(&mut self) {
        if let Some(stop) = self.stop.take() {
            let _ = stop.send(());
        }
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// Crea el dispositivo «Camzu Camera» en un hilo propio.
pub fn register_device(width: u32, height: u32, fps: u32) -> Result<DeviceHandle> {
    let (stop, stopped) = mpsc::channel();
    let thread = thread::Builder::new()
        .name("camzu-vcam-mf".into())
        .spawn(move || device_thread(width, height, fps, stopped))
        .context("no se pudo crear el hilo de la cámara virtual")?;
    Ok(DeviceHandle {
        stop: Some(stop),
        thread: Some(thread),
    })
}

fn device_thread(_width: u32, _height: u32, _fps: u32, stopped: Receiver<()>) {
    let result = (|| -> Result<()> {
        // SAFETY: inicializamos COM en este hilo antes de cualquier llamada MF.
        unsafe {
            CoInitializeEx(None, COINIT_MULTITHREADED)
                .ok()
                .context("CoInitializeEx falló en el hilo de la cámara virtual")?;
            MFStartup(MF_VERSION, MFSTARTUP_FULL)
                .ok()
                .context("MFStartup falló")?;

            let name = HSTRING::from("Camzu Camera");
            let source_id = HSTRING::from(source_clsid_string());
            let camera = MFCreateVirtualCamera(
                MFVirtualCameraType_SoftwareCameraSource,
                MFVirtualCameraLifetime_Session,
                MFVirtualCameraAccess_CurrentUser,
                &name,
                &source_id,
                None,
            )
            .context("no se pudo registrar «Camzu Camera» (¿Windows 11 22000+?)")?;
            camera
                .Start(None::<&IMFAsyncCallback>)
                .context("no se pudo iniciar el dispositivo de cámara virtual")?;
            tracing::info!("cámara virtual registrada: Camzu Camera");

            while stopped.recv_timeout(std::time::Duration::from_millis(500))
                == Err(RecvTimeoutError::Timeout)
            {}

            let _ = camera.Stop();
            let _ = camera.Shutdown();
            let _ = MFShutdown();
        }
        Ok(())
    })();
    if let Err(err) = result {
        tracing::warn!("cámara virtual no disponible: {err:#}");
    }
    // SAFETY: CoInitializeEx se llamó al entrar en este hilo (o falló, en cuyo
    // caso CoUninitialize es inofensivo).
    unsafe { CoUninitialize() };
}
