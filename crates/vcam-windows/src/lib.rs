use camzu_core::{Frame, VirtualCamera};

#[derive(Default)]
pub struct WindowsVirtualCamera;

impl VirtualCamera for WindowsVirtualCamera {
    fn start(&mut self, _width: u32, _height: u32, _fps: u32) -> anyhow::Result<()> {
        anyhow::bail!("vcam-windows aún no implementado")
    }

    fn write_frame(&mut self, _frame: &Frame) -> anyhow::Result<()> {
        anyhow::bail!("vcam-windows aún no implementado")
    }

    fn stop(&mut self) -> anyhow::Result<()> {
        Ok(())
    }
}
