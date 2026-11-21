pub struct Frame {
    pub width: u32,
    pub height: u32,
    pub data: Vec<u8>,
    pub timestamp_us: u64,
}

pub trait VirtualCamera {
    fn start(&mut self, width: u32, height: u32, fps: u32) -> anyhow::Result<()>;
    fn write_frame(&mut self, frame: &Frame) -> anyhow::Result<()>;
    fn stop(&mut self) -> anyhow::Result<()>;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frame_has_expected_size() {
        let f = Frame {
            width: 2,
            height: 2,
            data: vec![0; 16],
            timestamp_us: 0,
        };
        assert_eq!(f.data.len(), (f.width * f.height * 4) as usize);
    }
}
