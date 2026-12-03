use std::{array, collections::HashMap};

use glam::{IVec3, Vec3};

use crate::{
    block_axis,
    chunk::{CHUNK_SIZE, ChunkID},
    meshing::BitMap3D,
    physics::Aabb,
};

pub(super) const EPSILON: f32 = 0.00001;

pub(super) struct SweepHit {
    pub fraction: f32,
    pub axis: usize,
    pub boundary: f32,
    pub normal: f32,
}

pub trait Voxel {
    fn solid_at(&self, pos: IVec3) -> bool;

    fn volume_collides(&self, (start_corner, end_corner): (IVec3, IVec3)) -> bool {
        (start_corner.x..=end_corner.x)
            .flat_map(move |x| {
                (start_corner.y..=end_corner.y)
                    .flat_map(move |y| (start_corner.z..=end_corner.z).map(move |z| (x, y, z)))
            })
            .any(|(x, y, z)| self.solid_at(IVec3::new(x, y, z)))
    }
}

impl Voxel for HashMap<ChunkID, BitMap3D> {
    fn solid_at(&self, pos: IVec3) -> bool {
        let chunk_size = CHUNK_SIZE as i32;
        let coords = pos.to_array();
        let chunk_pos = IVec3::from_array(coords.map(|axis| axis.div_euclid(chunk_size)));
        let [x, y, z] = coords.map(|axis| axis.rem_euclid(chunk_size) as usize);

        self.get(&ChunkID::new(0, chunk_pos))
            .is_some_and(|bitmap| bitmap[x][y] & (1_u32 << (31 - z)) != 0)
    }
}

impl Aabb {
    pub fn is_on_ground(&self, voxel: &impl Voxel) -> bool {
        let ground_y = block_axis(self.min.y);
        if (ground_y as f32 - self.min.y).abs() > EPSILON {
            return false;
        }

        let mut blocked = self.blocks();
        blocked.0.y -= 1;
        blocked.1.y = blocked.0.y;
        voxel.volume_collides(blocked)
    }

    /// Finds the first contact along a straight displacement, including at its end.
    pub(super) fn first_hit(&self, voxel: &impl Voxel, delta: Vec3) -> Option<SweepHit> {
        if delta == Vec3::ZERO || voxel.volume_collides(self.blocks()) {
            return None;
        }

        let positive = delta.to_array().map(|movement| movement > 0.0);
        let leading_face: [f32; 3] = array::from_fn(|axis| {
            if positive[axis] {
                self.max[axis]
            } else {
                self.min[axis]
            }
        });
        let mut next_boundary: [f32; 3] = array::from_fn(|axis| {
            if positive[axis] {
                leading_face[axis].ceil()
            } else {
                leading_face[axis].floor()
            }
        });

        loop {
            let fraction_to_boundary: [f32; 3] = array::from_fn(|axis| {
                if delta[axis] == 0.0 {
                    f32::INFINITY
                } else {
                    ((next_boundary[axis] - leading_face[axis]) / delta[axis]).max(0.0)
                }
            });
            let fraction = fraction_to_boundary[0]
                .min(fraction_to_boundary[1])
                .min(fraction_to_boundary[2]);
            if fraction > 1.0 {
                return None;
            }

            let crossing = fraction_to_boundary.map(|time| time == fraction);
            // These are the minimal fractions
            let mut at_boundary = self.clone();
            at_boundary.step(delta * fraction);
            let (mut min_block, mut max_block) = at_boundary.blocks();

            // Exclude entering layers until their crossing clears.
            for axis in 0..3 {
                if crossing[axis] {
                    let boundary = next_boundary[axis] as i32;
                    if positive[axis] {
                        max_block[axis] = boundary - 1;
                    } else {
                        min_block[axis] = boundary;
                    }
                }
            }

            // Resolve ties in X, Y, Z order.
            for axis in 0..3 {
                if !crossing[axis] {
                    continue;
                }

                let boundary = next_boundary[axis];
                let entered = if positive[axis] {
                    boundary as i32
                } else {
                    boundary as i32 - 1
                };
                let (mut slab_min, mut slab_max) = (min_block, max_block);
                slab_min[axis] = entered;
                slab_max[axis] = entered;
                if voxel.volume_collides((slab_min, slab_max)) {
                    return Some(SweepHit {
                        fraction,
                        axis,
                        boundary,
                        normal: -delta[axis].signum(),
                    });
                }
                if positive[axis] {
                    max_block[axis] = entered;
                } else {
                    min_block[axis] = entered;
                }
                next_boundary[axis] += delta[axis].signum();
                // Stop if the next voxel boundary cannot be represented.
                if next_boundary[axis] == boundary {
                    return None;
                }
            }
        }
    }
}

#[allow(unused)]
#[cfg(test)]
mod test {
    use std::collections::HashMap;

    use glam::{IVec3, Vec3};

    use crate::{
        chunk::ChunkID,
        physics::{Aabb, Voxel},
    };

    #[test]
    fn collider_reads_bits_across_negative_chunk_boundaries() {
        let mut negative_chunk = [[0_u32; 32]; 32];
        negative_chunk[31][2] = 1;
        let mut positive_chunk = [[0_u32; 32]; 32];
        positive_chunk[31][2] = 1 << 31;
        let collider = HashMap::from([
            (ChunkID::new(0, IVec3::new(-1, 0, -1)), negative_chunk),
            (ChunkID::new(0, IVec3::new(-1, 0, 0)), positive_chunk),
        ]);

        assert!(collider.solid_at(IVec3::new(-1, 2, -1)));
        assert!(collider.solid_at(IVec3::new(-1, 2, 0)));
        assert!(!collider.solid_at(IVec3::new(-1, 2, 1)));
        assert!(!collider.solid_at(IVec3::new(0, 2, 0)));
    }

    #[test]
    fn sweep_detects_small_downward_steps_at_the_floor() {
        for height in [0, 8] {
            let ground = SingleSolid(IVec3::new(0, height - 1, 0));
            let player = Aabb::player(Vec3::new(
                0.5,
                height as f32 + super::super::aabb::PLAYER_MIN_EXTENTS.y,
                0.5,
            ));
            let hit = player
                .first_hit(&ground, Vec3::NEG_Y * (super::EPSILON / 2.0))
                .unwrap();
            assert_eq!(hit.axis, 1);
            assert_eq!(hit.normal, 1.0);
            assert_eq!(hit.fraction, 0.0);
            assert_eq!(hit.boundary, height as f32);
        }
    }

    #[test]
    fn sweep_finds_the_first_wall_in_both_directions() {
        let wall = SingleSolid(IVec3::ZERO);
        for axis in 0..3 {
            for direction in [-1.0, 1.0] {
                let mut start = Vec3::splat(0.5);
                start[axis] -= 2.0 * direction;
                let mut movement = Vec3::ZERO;
                movement[axis] = 4.0 * direction;
                let player = Aabb::new(start, Vec3::splat(0.25));
                let hit = player.first_hit(&wall, movement).unwrap();
                assert_eq!(hit.axis, axis);
                assert_eq!(hit.normal, -direction);
                assert_eq!(hit.boundary, if direction > 0.0 { 0.0 } else { 1.0 });
                assert_eq!(hit.fraction, 0.3125);
            }
        }
    }

    #[test]
    fn sweep_checks_x_first_at_xy_and_xz_corners() {
        let player = Aabb::new(Vec3::splat(0.5), Vec3::splat(0.25));
        for axis in [1, 2] {
            for x_sign in [-1, 1] {
                for other_sign in [-1, 1] {
                    let mut corner = IVec3::X * x_sign;
                    corner[axis] = other_sign;
                    let delta = corner.as_vec3() * 0.5;
                    let hit = player.first_hit(&SingleSolid(corner), delta).unwrap();
                    assert_eq!(hit.axis, axis);
                    assert_eq!(hit.normal, -other_sign as f32);
                    assert_eq!(hit.fraction, 0.5);
                }
            }
        }
    }

    #[test]
    fn sweep_checks_z_last_at_a_three_axis_corner() {
        let voxel = SingleSolid(IVec3::ONE);
        let player = Aabb::new(Vec3::splat(0.5), Vec3::splat(0.25));
        let hit = player.first_hit(&voxel, Vec3::splat(0.5)).unwrap();
        assert_eq!(hit.axis, 2);
        assert_eq!(hit.fraction, 0.5);
    }

    #[test]
    fn sweep_checks_the_x_face_before_entering_z() {
        let voxel = SingleSolid(IVec3::X);
        let player = Aabb::new(Vec3::splat(0.5), Vec3::splat(0.25));
        let hit = player.first_hit(&voxel, Vec3::new(0.5, 0.0, 0.5)).unwrap();
        assert_eq!(hit.axis, 0);
        assert_eq!(hit.fraction, 0.5);
    }

    struct SingleSolid(IVec3);

    impl Voxel for SingleSolid {
        fn solid_at(&self, pos: IVec3) -> bool {
            pos == self.0
        }
    }
}
