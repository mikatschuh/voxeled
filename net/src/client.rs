use voxine::{camera::PlayerInput, tick::TickID};

pub struct ClientMessage {
    pub tick: TickID,
    pub kind: MessageKind,
}

pub enum MessageKind {
    Input(PlayerInput),
}
