use std::{
    f32::consts::{PI, TAU},
    time::{Duration, Instant},
};

use glam::{Vec2, Vec3};
use voxine::{
    camera::{PlayerCamera, Rotation},
    tick::RenderSnapshot,
};

use crate::{LOCAL_PLAYER_ID, gpu::PlayerSprite};

/// Keep the current trajectory until its scheduled end, even if the next
/// snapshot arrives early.
#[derive(Debug)]
pub struct Playback {
    current: RenderSnapshot,
    next: Option<RenderSnapshot>,
    start: Instant,
    duration: Duration,
}

impl Playback {
    fn target_start(snapshot: &RenderSnapshot) -> Instant {
        snapshot.published + (snapshot.interval / 4).min(Duration::from_millis(15))
    }

    pub fn new(current: RenderSnapshot) -> Self {
        Self {
            start: Self::target_start(&current),
            duration: current.interval,
            current,
            next: None,
        }
    }

    fn advance(&mut self, now: Instant) {
        let end = self.start + self.duration;
        if now >= end
            && let Some(next) = self.next.take()
        {
            // After a buffer underrun, hold the endpoint until publication.
            self.start = end.max(next.published);
            let target = Self::target_start(&next);
            let error = target.saturating_duration_since(self.start).as_secs_f64()
                - self.start.saturating_duration_since(target).as_secs_f64();
            let interval = next.interval.as_secs_f64();
            // Correct a fifth of the phase error per tick, limited to 5%.
            self.duration = next
                .interval
                .mul_f64(1.0 + (0.2 * error / interval).clamp(-0.05, 0.05));
            self.current = next;
        }
    }

    pub fn sample(
        &mut self,
        now: Instant,
        latest: Option<RenderSnapshot>,
    ) -> (&RenderSnapshot, f32) {
        self.advance(now);
        if let Some(latest) = latest {
            if latest.tick != self.current.tick + 1 || latest.interval != self.current.interval {
                // Missing trajectories or a TPS change invalidate the schedule.
                *self = Self::new(latest);
            } else {
                self.next = Some(latest);
                self.advance(now);
            }
        }
        let alpha = (now.saturating_duration_since(self.start).as_secs_f64()
            / self.duration.as_secs_f64())
        .min(1.0);
        (&self.current, alpha as f32)
    }
}

pub fn sample_sprites(
    snapshot: &RenderSnapshot,
    alpha: f32,
    sprites: &mut Vec<PlayerSprite>,
    detached_camera: Option<&PlayerCamera>,
) -> Option<Vec3> {
    sprites.clear();
    let mut local_pos = None;
    for entity in &snapshot.entities {
        let pos = entity.path.sample(alpha);
        let rot = if entity.id == LOCAL_PLAYER_ID {
            local_pos = Some(pos);
            let Some(camera) = detached_camera else {
                continue;
            };
            camera.rot
        } else {
            interpolate_rotation(entity.rot_start, entity.rot_end, alpha)
        };
        sprites.push(PlayerSprite {
            pos,
            facing: rot.horizontal_dir(),
            look: rot.dir,
            up: rot.up,
        });
    }
    local_pos
}

fn interpolate_rotation(mut start: Rotation, end: Rotation, alpha: f32) -> Rotation {
    if alpha == 0.0 {
        return start;
    }
    if alpha == 1.0 {
        return end;
    }

    // Undo the yaw flip at a pole so the pitch can travel through it.
    let (yaw, pitch) = if start.inverted != end.inverted {
        (end.yaw + PI, PI - end.pitch)
    } else {
        (end.yaw, end.pitch)
    };
    let shortest = |angle: f32| (angle + PI).rem_euclid(TAU) - PI;
    let delta = Vec2::new(shortest(yaw - start.yaw), shortest(pitch - start.pitch));
    let sign = if start.inverted { -1.0 } else { 1.0 };
    start.rotate(delta * (alpha * sign));
    start
}

#[cfg(test)]
mod tests {
    use crate::config::ConfigFile;

    use super::*;
    use voxine::{physics::Trajectory, tick::EntityUpdate};

    #[test]
    fn playback_keeps_advancing_across_early_and_late_publications() {
        let origin = Instant::now();
        let at = |ms| origin + Duration::from_millis(ms);
        let snapshot = |tick, ms| RenderSnapshot {
            tick,
            published: at(ms),
            interval: Duration::from_millis(100),
            entities: vec![],
        };
        let mut clock = Playback::new(snapshot(0, 0));
        // Ten milliseconds early. Finish tick zero and carry the frame's
        // excess time into tick one, whose duration corrects by just 2 ms.
        let (current, alpha) = clock.sample(at(90), Some(snapshot(1, 90)));
        assert_eq!((current.tick, alpha), (0, 0.75));
        let (current, alpha) = clock.sample(at(116), None);
        assert_eq!(current.tick, 1);
        assert!((alpha - 1.0 / 98.0).abs() < 1e-6);
        // Ten milliseconds late, still within the buffer.
        let (current, alpha) = clock.sample(at(210), Some(snapshot(2, 210)));
        assert_eq!(current.tick, 1);
        assert!((alpha - 95.0 / 98.0).abs() < 1e-6);
        let (current, alpha) = clock.sample(at(213), None);
        assert_eq!((current.tick, alpha), (2, 0.0));
        // A genuine stall holds the endpoint and resumes without extrapolation.
        assert_eq!(clock.sample(at(340), None).1, 1.0);
        let (current, alpha) = clock.sample(at(350), Some(snapshot(3, 350)));
        assert_eq!((current.tick, alpha), (3, 0.0));
    }

    #[test]
    fn rotation_takes_the_short_path_across_yaw_wrap_and_poles() {
        let mut start = Rotation {
            yaw: 0.0,
            pitch: 0.0,
            inverted: false,
            dir: Vec3::X,
            up: Vec3::Y,
        };
        start.rotate(Vec2::new(PI - 0.1, 0.0));
        let mut end = start;
        end.rotate(Vec2::new(0.2, 0.0));
        assert!(
            interpolate_rotation(start, end, 0.5)
                .dir
                .abs_diff_eq(-Vec3::X, 1e-6)
        );

        for sign in [-1.0, 1.0] {
            let mut end = start;
            end.rotate(Vec2::new(0.0, sign * 2.0));
            let mut expected = start;
            expected.rotate(Vec2::new(0.0, sign * 1.8));
            for rot in [
                interpolate_rotation(start, end, 0.9),
                interpolate_rotation(end, start, 0.1),
            ] {
                assert!(rot.dir.abs_diff_eq(expected.dir, 1e-6));
                assert_eq!(rot.up, -Vec3::Y);
            }
        }
    }

    #[test]
    fn sprites_follow_the_latest_membership_and_order() {
        let now = Instant::now();
        let (config, _) = ConfigFile::load(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../config.toml")
                .as_path(),
        )
        .unwrap();
        let camera = PlayerCamera::new(Rotation::new(0.0, 0.0), true, &config.camera);
        let update = |id, pos: Vec3| EntityUpdate {
            id,
            path: Trajectory::stationary(pos.as_dvec3()),
            rot_start: camera.rot,
            rot_end: camera.rot,
        };
        let mut snapshot = RenderSnapshot {
            tick: 0,
            published: now,
            interval: std::time::Duration::from_millis(20),
            entities: vec![
                update(LOCAL_PLAYER_ID, Vec3::ONE),
                update(42, Vec3::X),
                update(17, Vec3::Y),
                update(83, Vec3::Z),
            ],
        };
        let mut sprites = Vec::new();
        assert_eq!(
            sample_sprites(&snapshot, 0.0, &mut sprites, None),
            Some(Vec3::ONE)
        );
        assert_eq!(sprites.len(), 3);
        snapshot.entities.remove(2);
        sample_sprites(&snapshot, 0.0, &mut sprites, None);
        assert_eq!(sprites.len(), 2);
        assert_eq!(sprites[0].pos, Vec3::X);
        assert_eq!(sprites[1].pos, Vec3::Z);

        snapshot.entities.swap(1, 2);
        snapshot.entities.push(update(99, -Vec3::X));
        snapshot.entities[1].rot_end =
            PlayerCamera::new(Rotation::new(0.8, -0.4), true, &config.camera).rot;
        sample_sprites(&snapshot, 0.25, &mut sprites, None);
        assert_eq!(sprites.len(), 3);
        assert_eq!(sprites[0].pos, Vec3::Z);
        assert!(
            sprites[0]
                .look
                .abs_diff_eq(voxine::camera::dir_from_angle(0.2, -0.1), 1e-6)
        );
        assert_eq!(sprites[2].pos, -Vec3::X);

        snapshot.entities.truncate(1);
        sample_sprites(&snapshot, 0.0, &mut sprites, None);
        assert!(sprites.is_empty());
        sample_sprites(&snapshot, 0.0, &mut sprites, Some(&camera));
        assert_eq!(sprites.len(), 1);
        assert_eq!(sprites[0].pos, Vec3::ONE);
        assert_eq!(sprites[0].look, camera.rot.dir);
    }
}
