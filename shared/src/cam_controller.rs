use std::f32::consts::{FRAC_PI_2, PI};

use glam::{Vec2, Vec3};
use serde::{Deserialize, Serialize};

use crate::physics::{Aabb, TCBody, Trajectory, Voxel};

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
    pub standart_speed: f32,
    pub max_speed: f32,
    pub acc_change_sensitivity: f32,
    pub falling_multiplier: f32,
    pub sensitivity: f32,
}

#[derive(Debug, Clone, Copy)]
pub struct PlayerInput {
    pub camera: CameraController,
    pub movement: Vec3,
    // Absolute counter so later render frames cannot overwrite a press.
    pub jump_seq: u64,
}

impl PlayerInput {
    pub(crate) fn tick(
        &self,
        body: &mut TCBody,
        dt: f32,
        jump: bool,
        voxel: &impl Voxel,
        config: &CameraConfig,
    ) -> Trajectory {
        let walking = !self.camera.free_cam;
        let mut acceleration = self.camera.acceleration(self.movement);
        if walking {
            if Aabb::player(body.pos()).is_on_ground(voxel) {
                if jump {
                    body.add_impulse(Vec3::Y * config.jump_impulse);
                }
            } else {
                acceleration = acceleration * 0.1 + Vec3::NEG_Y * config.gravity;
            }
        }
        body.step_with_auto_step(
            dt,
            Vec3::splat(config.drag),
            acceleration,
            voxel,
            (config.voxel_restitution, config.voxel_friction),
            walking,
        )
    }
}

/// View and movement controls. Only the tick thread owns the simulated body.
#[derive(Debug, Clone, Copy)]
pub struct CameraController {
    free_cam: bool,
    speed: f32, // camera speed

    yaw: f32, // source of truth
    pitch: f32,
    inverted: bool,

    dir: Vec3,
    up: Vec3,
}

impl CameraController {
    pub fn new(yaw: f32, pitch: f32, free_cam: bool, config: &CameraConfig) -> Self {
        let mut controller = Self {
            free_cam,
            speed: config.standart_speed,

            yaw,
            pitch,
            inverted: false,
            dir: Vec3::ZERO,
            up: Vec3::Y,
        };

        controller.normalize_angles();
        controller.update_basis();
        controller
    }

    /// Dreht die Kamera um einen Winkel multipliziert mit der Kamera Sensitivität.
    pub fn rotate(&mut self, angle: Vec2) {
        let control_sign = self.control_sign();
        self.yaw += angle.x * control_sign;
        self.pitch += angle.y * control_sign;

        self.normalize_angles();
        self.update_basis();
    }

    /// Bewegt die Kamera in eine Richtung relativ zur Richtung in die die Kamera zeigt.
    fn acceleration(&self, input_vector: Vec3) -> Vec3 {
        let (yaw_sin, yaw_cos) = self.yaw.sin_cos();
        let forward = if self.free_cam {
            self.dir
        } else {
            Vec3::new(yaw_cos, 0.0, yaw_sin)
        };
        let right = (Vec3::new(-yaw_sin, 0.0, yaw_cos) * self.control_sign()).normalize();
        let mut direction = forward * input_vector.x + right * input_vector.z;
        if self.free_cam {
            direction += self.up * input_vector.y;
        }
        direction * (self.speed * 0.5)
    }

    pub fn update_speed(&mut self, change: f32, config: &CameraConfig) {
        self.speed *= (change).exp();

        self.speed = self.speed.clamp(
            config.standart_speed / config.max_speed,
            config.standart_speed * config.max_speed,
        );

        log::info!("new speed: {}", self.speed);
    }

    pub fn toggle_free_cam(&mut self) {
        self.free_cam = !self.free_cam
    }

    pub fn free_cam(&self) -> bool {
        self.free_cam
    }

    pub fn horizontal_dir(&self) -> Vec3 {
        let (sin, cos) = self.yaw.sin_cos();
        Vec3::new(cos, 0., sin)
    }

    pub fn dir(&self) -> Vec3 {
        self.dir
    }

    pub fn up(&self) -> Vec3 {
        self.up
    }

    fn update_basis(&mut self) {
        self.dir = dir_from_angle(self.yaw, self.pitch);
        self.up = Vec3::Y * self.control_sign();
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

    fn control_sign(&self) -> f32 {
        if self.inverted { -1.0 } else { 1.0 }
    }
}
