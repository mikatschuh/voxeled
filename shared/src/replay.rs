use std::{
    collections::{HashMap, VecDeque},
    time::Duration,
};

use either::Either::{self, Left, Right};
use glam::Vec3;

use crate::{
    camera::{CameraConfig, JumpSeq, PlayerCamera, PlayerInput, Rotation},
    physics::{Body, Trajectory},
    tick::{Collider, EntityID, EntityUpdate},
};

#[derive(Default)]
pub struct ReplayBuffer {
    pub start: EntityMap,
    pub start_jump_seq: HashMap<EntityID, JumpSeq>,
    /// Oldest first. Frame i advances state i to state i + 1.
    pub inputs: VecDeque<InputFrame>,
    pub entity_events: VecDeque<EntityEvents>,
}

#[allow(unused)]
#[derive(Default)]
pub struct Entities {
    /// Tickable Entities
    pub owned_entities: EntityMap,
    /// Entities whiches positions are taken from somewhere else
    pub foreign_entities: EntityMap,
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

impl ReplayBuffer {
    pub fn replay(
        &mut self,
        ticks: &mut [EntityMap],
        interval: Duration,
        collider: &Collider,
        camera: &CameraConfig,
        max_replay: usize,
    ) -> Vec<EntityUpdate> {
        let last_frame = self.inputs.len() - 1;
        let mut last_jump_seq: Either<&HashMap<EntityID, JumpSeq>, &InputFrame> =
            Left(&self.start_jump_seq);

        let mut paths: Vec<EntityUpdate> = vec![];
        for i in 0..ticks.len() - 1 {
            // sliding window
            let (t1, t2) = ticks.split_at_mut(i + 1);
            let t1 = &mut t1[i];
            let t2 = &mut t2[0];

            let inputs = &self.inputs[i];
            let mut events = self.entity_events[i].clone();
            for (&id, entity) in t1 {
                if let Some(EntityEvent::Despawn) = events.remove(&id) {
                    continue;
                } else if t2.contains_key(&id) {
                    continue;
                }
                let last_jump_seq = last_jump_seq.either(
                    |j| j.get(&id).cloned(),
                    |is| is.get(&id).map(|p| p.jump_seq),
                );
                let (input, jump) = inputs.get(&id).map_or_else(
                    || {
                        (
                            PlayerInput {
                                camera: PlayerCamera::new(entity.rot, false, camera),
                                input_vec: Vec3::ZERO,
                                jump_seq: 0,
                            },
                            false,
                        )
                    },
                    |i| (*i, last_jump_seq.is_some_and(|j| j != i.jump_seq)),
                );

                let mut entity = entity.clone();
                let path = entity.body.tick(
                    interval.as_secs_f32(),
                    &input.camera,
                    input.input_vec,
                    jump,
                    collider,
                    camera,
                );
                if i == last_frame {
                    paths.push(EntityUpdate {
                        id,
                        path,
                        rot_start: entity.rot,
                        rot_end: input.camera.rot,
                    });
                }
                entity.rot = input.camera.rot;
                t2.insert(id, entity);
            }
            for (id, event) in events {
                if let EntityEvent::Spawn(entity) = event {
                    if i == last_frame {
                        paths.push(EntityUpdate {
                            id,
                            path: Trajectory::stationary(entity.body.pos().as_dvec3()),
                            rot_start: entity.rot,
                            rot_end: entity.rot,
                        });
                    }
                    t2.insert(id, entity);
                }
            }
            last_jump_seq = Right(inputs)
        }
        self.retain(max_replay, ticks);
        paths
    }

    pub(crate) fn retain(&mut self, max_replay: usize, ticks: &[EntityMap]) {
        debug_assert_eq!(ticks.len(), self.inputs.len() + 1);
        debug_assert_eq!(self.inputs.len(), self.entity_events.len());
        let dropped = self.inputs.len().saturating_sub(max_replay);
        if dropped == 0 {
            return;
        }

        // The new baseline includes the effects of every discarded frame.
        self.start.clone_from(&ticks[dropped]);
        self.start_jump_seq = self.inputs[dropped - 1]
            .iter()
            .map(|(&id, input)| (id, input.jump_seq))
            .collect();
        self.inputs.drain(..dropped);
        self.entity_events.drain(..dropped);
    }
}
