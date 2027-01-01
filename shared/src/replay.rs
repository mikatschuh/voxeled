use std::collections::{HashMap, VecDeque};

use crate::{
    camera::{JumpSeq, PlayerInput, Rotation},
    physics::Body,
    tick::EntityID,
};

#[derive(Default)]
pub struct ReplayBuffer {
    pub start: Entities,
    pub start_jump_seq: HashMap<EntityID, JumpSeq>,
    /// The current tick is at the front
    pub inputs: VecDeque<InputFrame>,
    pub entity_events: VecDeque<EntityEvents>,
}

#[derive(Default)]
pub struct Entities {
    /// Tickable Entities
    pub owned_entities: HashMap<EntityID, PlayerEntity>,
    /// Entities whiches positions are taken from somewhere else
    pub foreign_entities: HashMap<EntityID, PlayerEntity>,
}
#[derive(Clone)]
pub struct PlayerEntity {
    pub body: Body,
    pub rot: Rotation,
}

pub type EntityMap = HashMap<EntityID, PlayerEntity>;
pub type InputFrame = HashMap<EntityID, PlayerInput>;
pub type EntityEvents = HashMap<EntityID, EntityEvent>;

#[derive(Clone)]
pub enum EntityEvent {
    Spawn(PlayerEntity),
    #[allow(unused)]
    Despawn,
}
