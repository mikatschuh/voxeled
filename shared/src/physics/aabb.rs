use glam::{DVec3, IVec3, Vec3};

use super::collision::EPSILON;

pub const PIXEL_PLAYER_HEIGHT: f32 = 46.;
pub const PIXEL_PLAYER_WIDTH: f32 = 16.;

pub const PLAYER_HEIGHT: f32 = PIXEL_PLAYER_HEIGHT / 16.;
pub const PLAYER_WIDTH: f32 = PIXEL_PLAYER_WIDTH / 16.;
pub const HEAD_HEIGHT: f32 = PLAYER_WIDTH;
pub(super) const PLAYER_MIN_EXTENTS: Vec3 = Vec3::new(
    PLAYER_WIDTH / 2.,
    PLAYER_HEIGHT - HEAD_HEIGHT / 2.,
    PLAYER_WIDTH / 2.,
);
pub(super) const PLAYER_MAX_EXTENTS: Vec3 =
    Vec3::new(PLAYER_WIDTH / 2., HEAD_HEIGHT / 2., PLAYER_WIDTH / 2.);

#[derive(Clone, Debug, PartialEq)]
pub struct Aabb {
    pub min: Vec3,
    pub max: Vec3,
}

impl Aabb {
    pub fn player(pos: Vec3) -> Self {
        Self::player_at(pos.as_dvec3())
    }

    pub fn player_at(pos: DVec3) -> Self {
        let min_extends = PLAYER_MIN_EXTENTS.as_dvec3();
        let max_extends = PLAYER_MAX_EXTENTS.as_dvec3();
        let mut min = (pos - min_extends).as_vec3();
        // Reconstructing the box from its center can round a resting foot into the floor.
        let bottom = min.y.round();
        if (min.y - bottom).abs() <= EPSILON {
            min.y = bottom;
        }
        Self {
            min,
            max: (pos + max_extends).as_vec3(),
        }
    }

    pub fn new(pos: Vec3, half_extends: Vec3) -> Self {
        Self {
            min: pos - half_extends,
            max: pos + half_extends,
        }
    }

    pub fn player_pos(&self) -> Vec3 {
        self.min + PLAYER_MIN_EXTENTS
    }

    pub fn move_by(&mut self, delta: Vec3) {
        self.min += delta;
        self.max += delta;
    }

    pub fn move_x(&mut self, delta: f32) {
        self.min.x += delta;
        self.max.x += delta;
    }

    pub fn move_y(&mut self, delta: f32) {
        self.min.y += delta;
        self.max.y += delta;
    }

    pub fn move_z(&mut self, delta: f32) {
        self.min.z += delta;
        self.max.z += delta;
    }

    pub fn blocks(&self) -> (IVec3, IVec3) {
        (
            self.min.floor().as_ivec3(),
            self.max.ceil().as_ivec3() - IVec3::ONE,
        )
    }
}
