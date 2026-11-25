//! Registro mínimo en fichero. La DLL vive dentro de FrameServer, que no tiene
//! consola ni depurador, y sin trazas es imposible saber por qué una app
//! (Discord, OBS…) no recibe vídeo.
//!
//! El fichero está en `%ProgramData%\Camzu\run\vcam-source.log`. Se trunca al
//! superar 256 KiB para no crecer sin límite.

use std::{
    fs::{File, OpenOptions},
    io::Write,
    sync::Mutex,
    time::{SystemTime, UNIX_EPOCH},
};

use camzu_vcam_ipc::source_log_path;

const MAX_BYTES: u64 = 256 * 1024;

static LOG: Mutex<Option<File>> = Mutex::new(None);

pub fn write(args: std::fmt::Arguments<'_>) {
    let Ok(mut guard) = LOG.lock() else {
        return;
    };
    if guard.is_none() {
        let path = source_log_path();
        let too_big = std::fs::metadata(&path).is_ok_and(|meta| meta.len() > MAX_BYTES);
        let mut options = OpenOptions::new();
        options.create(true).write(true);
        if too_big {
            options.truncate(true);
        } else {
            options.append(true);
        }
        *guard = options.open(path).ok();
    }
    if let Some(file) = guard.as_mut() {
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default();
        let _ = writeln!(
            file,
            "{}.{:03} pid={} tid={:?} {args}",
            now.as_secs(),
            now.subsec_millis(),
            std::process::id(),
            std::thread::current().id()
        );
    }
}

macro_rules! vlog {
    ($($arg:tt)*) => {
        $crate::log::write(format_args!($($arg)*))
    };
}
pub(crate) use vlog;
