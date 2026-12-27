use std::{
    f32::consts::{PI, TAU},
    time::Instant,
};

use glam::{Vec2, Vec3};
use voxine::{
    RenderSnapshot,
    camera::{PlayerCamera, Rotation},
};

use crate::{LOCAL_PLAYER_ID, gpu::PlayerSprite};

pub fn sample_sprites(
    snapshot: &RenderSnapshot,
    now: Instant,
    sprites: &mut Vec<PlayerSprite>,
    detached_camera: Option<&PlayerCamera>,
) -> Option<Vec3> {
    sprites.clear();
    let elapsed = now.saturating_duration_since(snapshot.published);
    let alpha = (elapsed.as_secs_f32() / snapshot.interval.as_secs_f32()).min(1.0);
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
    use voxine::{EntityUpdate, physics::Trajectory};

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
        let camera = PlayerCamera::new(0., 0., true, &config.camera);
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
            sample_sprites(&snapshot, now, &mut sprites, None),
            Some(Vec3::ONE)
        );
        assert_eq!(sprites.len(), 3);
        snapshot.entities.remove(2);
        sample_sprites(&snapshot, now, &mut sprites, None);
        assert_eq!(sprites.len(), 2);
        assert_eq!(sprites[0].pos, Vec3::X);
        assert_eq!(sprites[1].pos, Vec3::Z);

        snapshot.entities.swap(1, 2);
        snapshot.entities.push(update(99, -Vec3::X));
        snapshot.entities[1].rot_end = PlayerCamera::new(0.8, -0.4, true, &config.camera).rot;
        sample_sprites(&snapshot, now + snapshot.interval / 4, &mut sprites, None);
        assert_eq!(sprites.len(), 3);
        assert_eq!(sprites[0].pos, Vec3::Z);
        assert!(
            sprites[0]
                .look
                .abs_diff_eq(voxine::camera::dir_from_angle(0.2, -0.1), 1e-6)
        );
        assert_eq!(sprites[2].pos, -Vec3::X);

        snapshot.entities.truncate(1);
        sample_sprites(&snapshot, now, &mut sprites, None);
        assert!(sprites.is_empty());
        sample_sprites(&snapshot, now, &mut sprites, Some(&camera));
        assert_eq!(sprites.len(), 1);
        assert_eq!(sprites[0].pos, Vec3::ONE);
        assert_eq!(sprites[0].look, camera.rot.dir);
    }
}
