//! Media source COM de la cámara virtual de Windows.
//!
//! FrameServer carga esta DLL dentro de su proceso y activa el CLSID
//! `camzu-vcam-ipc::SOURCE_CLSID`. El media source publica un único stream NV12
//! y lee los frames del anillo compartido con `Camzu.exe`.

#[cfg(windows)]
mod frame;
#[cfg(windows)]
mod log;
#[cfg(windows)]
mod win;

#[cfg(not(windows))]
pub fn stub() {
    // El workspace debe compilar en Linux; la DLL no hace nada fuera de Windows.
}
