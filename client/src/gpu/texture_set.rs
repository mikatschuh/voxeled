#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Texture {
    CrackedStone,
    Stone,
    Dirt0,
    Dirt1,
    Debug,
}
use Texture::*;

impl Texture {
    pub fn bytes(self) -> &'static [u8] {
        match self {
            CrackedStone => include_bytes!("erdeblock_16x16.png"),
            Stone => include_bytes!("erdeblock_16x16.png"),
            Dirt0 => include_bytes!("erdeblock_16x16.png"),
            Dirt1 => include_bytes!("erdeblock_16x16_2_0.png"),
            Debug => include_bytes!("debug_occlusion.png"),
        }
    }
}
