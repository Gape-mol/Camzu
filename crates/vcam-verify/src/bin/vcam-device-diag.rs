//! Lista las cámaras que Media Foundation ve en este equipo. Útil para
//! comprobar que «Camzu Camera (Windows Virtual Camera)» está registrada.

#[cfg(windows)]
fn main() {
    use windows::{
        Win32::{
            Media::MediaFoundation::{
                MF_DEVSOURCE_ATTRIBUTE_FRIENDLY_NAME, MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE,
                MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE_VIDCAP_GUID, MF_VERSION, MFCreateAttributes,
                MFEnumDeviceSources, MFSTARTUP_FULL, MFShutdown, MFStartup,
            },
            System::Com::{COINIT_MULTITHREADED, CoInitializeEx, CoTaskMemFree, CoUninitialize},
        },
        core::PWSTR,
    };

    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        let _ = MFStartup(MF_VERSION, MFSTARTUP_FULL);

        let mut attrs = None;
        let _ = MFCreateAttributes(&mut attrs, 1);
        if let Some(attrs) = attrs {
            let _ = attrs.SetGUID(
                &MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE,
                &MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE_VIDCAP_GUID,
            );
            let mut sources = std::ptr::null_mut();
            let mut count = 0u32;
            if MFEnumDeviceSources(&attrs, &mut sources, &mut count).is_ok() {
                for source in std::slice::from_raw_parts(sources, count as usize) {
                    let name = source.as_ref().and_then(|activate| {
                        let mut text = PWSTR::null();
                        let mut len = 0u32;
                        activate
                            .GetAllocatedString(
                                &MF_DEVSOURCE_ATTRIBUTE_FRIENDLY_NAME,
                                &mut text,
                                &mut len,
                            )
                            .ok()
                            .map(|()| text.to_string().unwrap_or_default())
                    });
                    println!("{}", name.unwrap_or_else(|| "?".into()));
                }
                CoTaskMemFree(Some(sources.cast()));
            }
        }
        let _ = MFShutdown();
    }
    unsafe { CoUninitialize() };
}

#[cfg(not(windows))]
fn main() {}
