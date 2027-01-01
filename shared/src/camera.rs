use std::f32::consts::{FRAC_PI_2, PI};

use glam::{Vec2, Vec3};
use serde::{Deserialize, Serialize};

use crate::physics::{Aabb, Body, Trajectory, VoxelCollider};

pub fn dir_from_angle(yaw: f32, pitch: f32) -> Vec3 {
    let (sin_pitch, cos_pitch) = pitch.sin_cos();
    let (sin_yaw, cos_yaw) = yaw.sin_cos();
    Vec3::new(cos_pitch * cos_yaw, sin_pitch, cos_pitch * sin_yaw).normalize()
}

fn wrap_angle(angle: f32) -> f32 {
    (angle + PI).rem_euclid(2.0 * PI) - PI
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "kebab-case")]
pub struct CameraConfig {
    pub drag: f32,
    pub voxel_friction: f32,
    pub voxel_restitution: f32,
    pub jump_impulse: f32,
    pub gravity: f32,
    pub default_input_acc: f32,
    pub max_input_acc_multiple: f32,
    pub input_acc_change_sensitivity: f32,
    pub air_control: f32,
    pub sensitivity: f32,
}

pub type JumpSeq = u64;
#[derive(Debug, Clone, Copy)]
pub struct PlayerInput {
    pub camera: PlayerCamera,
    /// We trust that this is already normalized because of potential gamepad input
    pub input_vec: Vec3,
    /// Absolute counter so later render frames cannot overwrite a press.
    pub jump_seq: JumpSeq,
}

impl Body {
    pub(crate) fn tick(
        &mut self,
        dt: f32,
        camera: &PlayerCamera,
        input_vector: Vec3,
        jump: bool,
        voxel: &impl VoxelCollider,
        config: &CameraConfig,
    ) -> Trajectory {
        let mut acceleration = camera.acceleration(input_vector);
        if !camera.free_cam() {
            let grounded = Aabb::player(self.pos()).is_on_ground(voxel);
            if grounded {
                self.add_impulse(Vec3::Y * config.jump_impulse * jump as u8 as f32);
            }
            acceleration.y -= config.gravity;
        }
        self.step_with_auto_step(
            dt,
            Vec3::splat(config.drag),
            acceleration,
            voxel,
            (config.voxel_restitution, config.voxel_friction),
            (!camera.free_cam()).then_some(config.air_control),
        )
    }
}

/// View and movement controls. Only the tick thread owns the simulated body.
#[derive(Debug, Clone, Copy)]
pub struct PlayerCamera {
    free_cam: bool,
    input_acc: f32, // camera speed

    pub rot: Rotation,
}

#[derive(Debug, Clone, Copy)]
pub struct Rotation {
    pub yaw: f32, // source of truth
    pub pitch: f32,
    pub inverted: bool,

    pub dir: Vec3,
    pub up: Vec3,
}

impl PlayerCamera {
    pub fn new(rot: Rotation, free_cam: bool, config: &CameraConfig) -> Self {
        let mut controller = Self {
            free_cam,
            input_acc: config.default_input_acc,

            rot,
        };

        controller.rot.normalize_angles();
        controller.rot.update_basis();
        controller
    }

    /// Moves the camera relative to its viewing direction.
    fn acceleration(&self, input_vector: Vec3) -> Vec3 {
        let (yaw_sin, yaw_cos) = self.rot.yaw.sin_cos();
        let forward = if self.free_cam {
            self.rot.dir
        } else {
            Vec3::new(yaw_cos, 0.0, yaw_sin)
        };
        let right = (Vec3::new(-yaw_sin, 0.0, yaw_cos) * self.rot.control_sign()).normalize();
        let mut direction = forward * input_vector.x + right * input_vector.z;
        if self.free_cam {
            direction += self.rot.up * input_vector.y;
        }
        direction * self.input_acc
    }

    pub fn update_input_acc(&mut self, change: f32, min: f32, max: f32) {
        self.input_acc *= (change).exp();

        self.input_acc = self.input_acc.clamp(min, max);

        println!("new speed: {}", self.input_acc);
    }

    pub fn toggle_free_cam(&mut self) {
        self.free_cam = !self.free_cam
    }

    pub fn free_cam(&self) -> bool {
        self.free_cam
    }
}

impl Rotation {
    pub fn new(yaw: f32, pitch: f32) -> Self {
        let mut rot = Self {
            yaw,
            pitch,
            inverted: false,
            dir: Vec3::ZERO,
            up: Vec3::Y,
        };
        rot.normalize_angles();
        rot.update_basis();
        rot
    }

    /// Rotates the camera by the given angle scaled by camera sensitivity.
    pub fn rotate(&mut self, angle: Vec2) {
        let control_sign = self.control_sign();
        self.yaw += angle.x * control_sign;
        self.pitch += angle.y * control_sign;

        self.normalize_angles();
        self.update_basis();
    }

    pub fn horizontal_dir(&self) -> Vec3 {
        let (sin, cos) = self.yaw.sin_cos();
        Vec3::new(cos, 0., sin)
    }

    fn normalize_angles(&mut self) {
        while self.pitch > FRAC_PI_2 {
            self.pitch = PI - self.pitch;
            self.yaw += PI;
            self.inverted = !self.inverted;
        }

        while self.pitch < -FRAC_PI_2 {
            self.pitch = -PI - self.pitch;
            self.yaw += PI;
            self.inverted = !self.inverted;
        }

        self.yaw = wrap_angle(self.yaw);
    }

    fn update_basis(&mut self) {
        self.dir = dir_from_angle(self.yaw, self.pitch);
        self.up = Vec3::Y * self.control_sign();
    }

    fn control_sign(&self) -> f32 {
        if self.inverted { -1.0 } else { 1.0 }
    }
}
