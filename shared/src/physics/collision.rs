use std::{array, collections::HashMap};

use glam::{IVec3, Vec3};

use crate::{
    block,
    chunk::{CHUNK_SIZE, ChunkID},
    meshing::BitMap3D,
    physics::Aabb,
};

const EPSILON: f32 = 0.00001;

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
    pub fn sweepy_collision(&mut self, voxel: &impl Voxel, mut delta: Vec3, material_coef: f32) {
        // The maximum face is exclusive, so touching a voxel does not count as overlap.
        if voxel.volume_collides((block(self.min), self.max.ceil().as_ivec3() - IVec3::ONE)) {
            self.step(delta);
            return;
        }

        let mut next_boundary: [f32; 3] =
            array::from_fn(|axis| self.leading_boundary(axis, delta[axis]));
        while delta.abs().max_element() > EPSILON {
            let time_to_boundary: [f32; 3] = array::from_fn(|axis| {
                let movement = delta[axis];
                if movement == 0.0 {
                    return f32::INFINITY;
                }
                let face = if movement > 0.0 { self.max } else { self.min }[axis];
                ((next_boundary[axis] - face) / movement).max(0.0)
            });
            let time = time_to_boundary[0]
                .min(time_to_boundary[1])
                .min(time_to_boundary[2]);
            if time > 1.0 {
                self.step(delta);
                return;
            }

            let crossing = time_to_boundary.map(|axis_time| axis_time == time);
            let mut step = delta * time;
            for axis in 0..3 {
                if crossing[axis] {
                    let face = if delta[axis] > 0.0 {
                        self.max
                    } else {
                        self.min
                    }[axis];
                    step[axis] = next_boundary[axis] - face;
                }
            }
            self.step(step);
            if time == 1.0 {
                return;
            }

            // Include the entered layer on each crossing axis so diagonal motion
            // also checks voxels entered through an edge or corner.
            let mut min_block = block(self.min);
            let mut max_block = self.max.ceil().as_ivec3() - IVec3::ONE;
            for axis in 0..3 {
                if crossing[axis] {
                    let boundary = next_boundary[axis] as i32;
                    if delta[axis] > 0.0 {
                        max_block[axis] = boundary;
                    } else {
                        min_block[axis] = boundary - 1;
                    }
                }
            }

            delta *= 1.0 - time;
            for axis in 0..3 {
                if !crossing[axis] {
                    continue;
                }

                let entered = if delta[axis] > 0.0 {
                    max_block[axis]
                } else {
                    min_block[axis]
                };
                let (mut slab_min, mut slab_max) = (min_block, max_block);
                slab_min[axis] = entered;
                slab_max[axis] = entered;
                if voxel.volume_collides((slab_min, slab_max)) {
                    delta[axis] *= -material_coef;
                    next_boundary[axis] = self.leading_boundary(axis, delta[axis]);
                } else {
                    next_boundary[axis] += delta[axis].signum();
                }
            }
        }
    }

    fn leading_boundary(&self, axis: usize, movement: f32) -> f32 {
        if movement > 0.0 {
            self.max[axis].ceil()
        } else {
            self.min[axis].floor()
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
    fn sweepy_stops_at_the_first_wall_in_both_directions() {
        let wall = SingleSolid(IVec3::ZERO);
        for axis in 0..3 {
            for direction in [-1.0, 1.0] {
                let mut start = Vec3::splat(0.5);
                start[axis] -= 2.0 * direction;
                let mut movement = Vec3::ZERO;
                movement[axis] = 4.0 * direction;
                let mut player = Aabb::player(start);
                player.sweepy_collision(&wall, movement, 0.0);
                if direction > 0.0 {
                    assert_eq!(player.max[axis], 0.0, "axis {axis}");
                } else {
                    assert_eq!(player.min[axis], 1.0, "axis {axis}");
                }
                assert!(!wall.solid_at(crate::block(player.player_pos())));
            }
        }
    }

    struct SingleSolid(IVec3);

    impl Voxel for SingleSolid {
        fn solid_at(&self, pos: IVec3) -> bool {
            pos == self.0
        }
    }
}
