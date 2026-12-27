use std::time::Instant;

use glam::Vec3;
use voxine::{RenderSnapshot, camera::PlayerCamera};

use crate::{LOCAL_PLAYER_ID, gpu::PlayerSprite};

pub fn sample_sprites(
    snapshot: &RenderSnapshot,
    now: Instant,
    sprites: &mut Vec<PlayerSprite>,
    detached_camera: Option<&PlayerCamera>,
) -> Option<Vec3> {
    sprites.clear();
    let sample = |entity: &voxine::EntityUpdate| {
        entity
            .path
            .sample_at(now, snapshot.published, snapshot.interval)
    };
    let sprite = |pos, camera: &PlayerCamera| PlayerSprite {
        pos,
        facing: camera.horizontal_dir(),
        look: camera.dir(),
        up: camera.up(),
    };

    let pos = if let Some(player) = snapshot.entities.iter().find(|e| e.id == LOCAL_PLAYER_ID) {
        let pos = sample(player);
        if let Some(camera) = detached_camera {
            sprites.push(sprite(pos, camera));
        }
        Some(pos)
    } else {
        None
    };
    sprites.extend(
        snapshot
            .entities
            .iter()
            .map(|entity| sprite(sample(entity), &entity.camera)),
    );
    pos
}

#[cfg(test)]
mod tests {
    use crate::config::ConfigFile;

    use super::*;
    use voxine::{EntityUpdate, physics::Trajectory};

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
            camera,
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
        snapshot.entities[1].camera = PlayerCamera::new(0.7, -0.5, true, &config.camera);
        sample_sprites(&snapshot, now, &mut sprites, None);
        assert_eq!(sprites.len(), 3);
        assert_eq!(sprites[0].pos, Vec3::Z);
        assert_eq!(sprites[0].look, snapshot.entities[1].camera.dir());
        assert_eq!(sprites[2].pos, -Vec3::X);

        snapshot.entities.truncate(1);
        sample_sprites(&snapshot, now, &mut sprites, None);
        assert!(sprites.is_empty());
        sample_sprites(&snapshot, now, &mut sprites, Some(&camera));
        assert_eq!(sprites.len(), 1);
        assert_eq!(sprites[0].pos, Vec3::ONE);
        assert_eq!(sprites[0].look, camera.dir());
    }
}
