use std::time::Instant;

use glam::Vec3;
use voxine::{LOCAL_PLAYER_ID, RenderSnapshot, camera::CameraController};

use crate::gpu::PlayerSprite;

pub fn sample_sprites(
    snapshot: &RenderSnapshot,
    now: Instant,
    sprites: &mut Vec<PlayerSprite>,
    detached_camera: Option<&CameraController>,
) -> Vec3 {
    sprites.clear();
    let mut entities = snapshot.entities.iter();
    let player = entities.next().expect("snapshot includes local player");
    debug_assert_eq!(player.id, LOCAL_PLAYER_ID);
    let sample = |entity: &voxine::EntityUpdate| {
        entity
            .path
            .sample_at(now, snapshot.published, snapshot.interval)
    };
    let pos = sample(player);
    if let Some(camera) = detached_camera {
        sprites.push(PlayerSprite {
            pos,
            facing: camera.horizontal_dir(),
            look: camera.dir(),
            up: camera.up(),
        });
    }
    sprites.extend(entities.map(|entity| PlayerSprite {
        pos: sample(entity),
        facing: entity.facing,
        look: entity.look,
        up: entity.up,
    }));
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
        let update = |id, pos: Vec3| EntityUpdate {
            id,
            path: Trajectory::stationary(pos.as_dvec3()),
            facing: Vec3::Z,
            look: Vec3::Z,
            up: Vec3::Y,
        };
        let mut snapshot = RenderSnapshot {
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
            Vec3::ONE
        );
        assert_eq!(sprites.len(), 3);
        snapshot.entities.remove(2);
        sample_sprites(&snapshot, now, &mut sprites, None);
        assert_eq!(sprites.len(), 2);
        assert_eq!(sprites[0].pos, Vec3::X);
        assert_eq!(sprites[1].pos, Vec3::Z);

        snapshot.entities.swap(1, 2);
        snapshot.entities.push(update(99, -Vec3::X));
        snapshot.entities[1].look = -Vec3::Y;
        sample_sprites(&snapshot, now, &mut sprites, None);
        assert_eq!(sprites.len(), 3);
        assert_eq!(sprites[0].pos, Vec3::Z);
        assert_eq!(sprites[0].look, -Vec3::Y);
        assert_eq!(sprites[2].pos, -Vec3::X);

        snapshot.entities.truncate(1);
        sample_sprites(&snapshot, now, &mut sprites, None);
        assert!(sprites.is_empty());
        let (config, _) = ConfigFile::load(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../config.toml")
                .as_path(),
        )
        .unwrap();
        let camera = CameraController::new(0., 0., true, &config.camera);
        sample_sprites(&snapshot, now, &mut sprites, Some(&camera));
        assert_eq!(sprites.len(), 1);
        assert_eq!(sprites[0].pos, Vec3::ONE);
        assert_eq!(sprites[0].look, camera.dir());
    }
}
