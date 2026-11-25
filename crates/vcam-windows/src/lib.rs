//! Cámara virtual de Windows.
//!
//! En Windows solo existe en el crate `camzu-vcam-windows`; en otros SO queda un
//! stub para que el workspace compile (y para que el CI de Linux siga pasando).

#[cfg(not(windows))]
use camzu_core::{Frame, PixelFormat, VirtualCamera};

#[cfg(windows)]
mod win;

#[cfg(windows)]
pub use win::WindowsVirtualCamera;

/// Stub para plataformas que no son Windows.
#[cfg(not(windows))]
#[derive(Default)]
pub struct WindowsVirtualCamera;

#[cfg(not(windows))]
impl VirtualCamera for WindowsVirtualCamera {
    fn preferred_format(&self) -> PixelFormat {
        PixelFormat::Nv12
    }

    fn start(&mut self, _width: u32, _height: u32, _fps: u32) -> anyhow::Result<()> {
        anyhow::bail!("vcam-windows solo está disponible en Windows")
    }

    fn write_frame(&mut self, _frame: &Frame) -> anyhow::Result<()> {
        anyhow::bail!("vcam-windows solo está disponible en Windows")
    }

    fn stop(&mut self) -> anyhow::Result<()> {
        Ok(())
    }
}
