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
            CrackedStone => include_bytes!("dirt-4.0.png"),
            Stone => include_bytes!("stone-2.2.png"),
            Dirt0 => include_bytes!("dirt-4.0.png"),
            Dirt1 => include_bytes!("dirt-4.1.png"),
            Debug => include_bytes!("debug_occlusion.png"),
        }
    }
}
