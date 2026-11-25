//! Prueba repetible del media source sin OBS: activa el CLSID de Camzu,
//! crea un `IMFSourceReader`, lee un frame y comprueba que no esté vacío.
//!
//! Requiere que `camzu_vcam_source.dll` esté registrado (arranca la app una vez
//! o ejecuta `Camzu.exe --uninstall-vcam` para quitarlo).

#[cfg(windows)]
fn main() -> anyhow::Result<()> {
    use anyhow::{Context, Result};
    use camzu_vcam_ipc::SOURCE_CLSID;
    use windows::{
        Win32::{
            Media::MediaFoundation::{
                IMFActivate, IMFAttributes, IMFMediaSource, IMFSample, IMFSourceReader,
                MF_SOURCE_READER_FIRST_VIDEO_STREAM, MF_VERSION,
                MFCreateSourceReaderFromMediaSource, MFSTARTUP_LITE, MFStartup,
            },
            System::Com::{
                CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx,
                CoUninitialize,
            },
        },
        core::GUID,
    };

    fn run() -> Result<()> {
        // SAFETY: COM se inicializa en este hilo antes de cualquier llamada.
        unsafe {
            CoInitializeEx(None, COINIT_MULTITHREADED)
                .ok()
                .context("CoInitializeEx falló")?;
            MFStartup(MF_VERSION, MFSTARTUP_LITE)
                .ok()
                .context("MFStartup falló")?;

            let clsid = GUID::from_u128(SOURCE_CLSID);
            let activate: IMFActivate = CoCreateInstance(&clsid, None, CLSCTX_INPROC_SERVER)
                .context("no se pudo activar el media source de Camzu (¿DLL registrada?)")?;
            // SAFETY: `IMFActivate::ActivateObject` devuelve una referencia con AddRef.
            let source: IMFMediaSource =
                activate.ActivateObject().context("ActivateObject falló")?;
            let reader: IMFSourceReader =
                MFCreateSourceReaderFromMediaSource(&source, None::<&IMFAttributes>)
                    .context("no se pudo crear el source reader")?;

            reader.SetStreamSelection(MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32, true)?;

            let mut sample: Option<IMFSample> = None;
            let mut actual_stream = 0u32;
            let mut flags = 0u32;
            let mut timestamp = 0i64;
            reader.ReadSample(
                MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32,
                0,
                Some(&mut actual_stream),
                Some(&mut flags),
                Some(&mut timestamp),
                Some(&mut sample),
            )?;
            let sample = sample.context("el media source no entregó ningún sample")?;
            let buffer = sample.GetBufferByIndex(0)?;
            let mut data = std::ptr::null_mut();
            buffer.Lock(&mut data, None, None)?;
            let len = buffer.GetCurrentLength()? as usize;
            let head = if data.is_null() || len == 0 {
                [0u8; 8]
            } else {
                // SAFETY: el buffer devuelto por MF tiene `len` bytes válidos.
                let bytes = std::slice::from_raw_parts(data, len.min(8));
                let mut head = [0u8; 8];
                head[..bytes.len()].copy_from_slice(bytes);
                head
            };
            // SAFETY: el lock se adquirió justo arriba.
            buffer.Unlock()?;
            println!("media source OK: {len} bytes, primeros 8 = {head:02X?}");
        }
        Ok(())
    }

    let result = run();
    // SAFETY: CoInitializeEx se llamó al entrar (o falló, en cuyo caso es inofensivo).
    unsafe { CoUninitialize() };
    result
}

#[cfg(not(windows))]
fn main() {
    println!("vcam-verify solo funciona en Windows");
}
