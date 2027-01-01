use voxine::{physics::Body, tick::TickID};

pub struct ServerMessage {
    pub tick: TickID,
    pub kind: MessageKind,
}

pub enum MessageKind {
    Correction(Body),
    EntityUpdate(Vec<(u64, Body)>),
}
