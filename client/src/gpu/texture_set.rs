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
            CrackedStone => include_bytes!("dirt-2.png"),
            Stone => include_bytes!("dirt-2.png"),
            Dirt0 => include_bytes!("dirt-3.png"),
            Dirt1 => include_bytes!("dirt-2.png"),
            Debug => include_bytes!("dirt-2.png"),
        }
    }
}
