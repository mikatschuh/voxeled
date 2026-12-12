use std::fmt;

use glam::{DVec3, IVec3};

use crate::{
    ChunkID, VoxelType,
    chunk::{CHUNK_VOLUME, DenseChunk, idx_to_coord},
    random::Noise,
    voxel::{self, VoxelTypes},
};

pub mod generators;

pub type Seed = u64;
pub trait Generator: Clone + Send + Sync + 'static {
    fn generate(&mut self, chunk_id: ChunkID) -> (DenseChunk, bool);
}

#[derive(Debug, Clone)]
pub enum ShapeGenerator {
    Gen2D(Gen2D),
    Gen3D(Gen3D),
    Box(GenBox),
    Full,
}

#[derive(Debug, Clone)]
pub struct Gen2D {
    pub invert: bool,

    pub noise: Noise,
    pub octaves: usize,
    pub base_height: f64,
    pub scale: DVec3,
}

/// A placement closure with state that can be cloned for each generation worker.
pub trait PlacementPredicate: FnMut(f64) -> bool + Send + Sync + 'static {
    fn clone_box(&self) -> Box<dyn PlacementPredicate>;
}

impl<F> PlacementPredicate for F
where
    F: FnMut(f64) -> bool + Clone + Send + Sync + 'static,
{
    fn clone_box(&self) -> Box<dyn PlacementPredicate> {
        Box::new(self.clone())
    }
}

impl Clone for Box<dyn PlacementPredicate> {
    fn clone(&self) -> Self {
        self.as_ref().clone_box()
    }
}

impl fmt::Debug for dyn PlacementPredicate {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("PlacementPredicate")
    }
}

#[derive(Debug, Clone)]
pub struct Gen3D {
    pub noise: Noise,
    pub octaves: usize,
    pub scale: DVec3,
    /// Receives raw octave noise. Returning false skips the material write.
    pub predicate: Box<dyn PlacementPredicate>,
}

#[derive(Debug, Clone)]
pub struct GenBox {
    pub invert: bool,
    pub min: IVec3,
    pub max: IVec3,
}

#[derive(Debug, Clone)]
pub struct ComposableGenerator {
    gen_stack: Vec<Layer>,
}

#[derive(Debug, Clone)]
struct Layer {
    generator: ShapeGenerator,
    material: VoxelTypes,
}

impl Generator for ComposableGenerator {
    fn generate(&mut self, chunk: ChunkID) -> (DenseChunk, bool) {
        let mut voxel = voxel::fill(VoxelTypes::Air as u16);
        for layer in &mut self.gen_stack {
            let material = layer.material as u16;
            match &mut layer.generator {
                ShapeGenerator::Gen2D(generator) => generator.generate(chunk, &mut voxel, material),
                ShapeGenerator::Gen3D(generator) => generator.generate(chunk, &mut voxel, material),
                ShapeGenerator::Box(generator) => generator.generate(chunk, &mut voxel, material),
                ShapeGenerator::Full => {
                    (0..CHUNK_VOLUME).for_each(|i| voxel[i] = material);
                    false
                }
            };
        }
        let empty = voxel.iter().all(|voxel| !voxel::is_solid_u32(*voxel));

        (voxel, empty)
    }
}

impl Gen2D {
    fn generate(&self, chunk: ChunkID, voxel: &mut DenseChunk, material: VoxelType) -> bool {
        for (x, plane) in voxel.chunks_mut(32 * 32).enumerate() {
            for z in 0..32 {
                let pos_x = (x as i32 + chunk.pos.x * 32) << chunk.lod;
                let pos_z = (z as i32 + chunk.pos.z * 32) << chunk.lod;

                let height = self.noise.get_octaves(
                    pos_x as f64 / self.scale.x,
                    0.0,
                    pos_z as f64 / self.scale.z,
                    1.,
                    self.octaves,
                );
                let tweaked =
                    ((2.0_f64.powf(height * self.scale.y)) - self.base_height).round() as i32;
                let local_chunk_height =
                    ((tweaked >> chunk.lod) - chunk.pos.y * 32).clamp(0, 32) as usize;
                if self.invert {
                    for y in local_chunk_height..32 {
                        plane[y * 32 + z] = material;
                    }
                } else {
                    for y in 0..local_chunk_height {
                        plane[y * 32 + z] = material;
                    }
                }
            }
        }
        false
    }
}

impl Gen3D {
    fn generate(&mut self, chunk: ChunkID, voxel: &mut DenseChunk, material: VoxelType) -> bool {
        let mut wrote_material = false;
        for (i, voxel) in voxel.iter_mut().enumerate() {
            let coord = idx_to_coord(i);

            let pos = IVec3::new(
                (coord.x as i32 + chunk.pos.x * 32) << chunk.lod,
                (coord.y as i32 + chunk.pos.y * 32) << chunk.lod,
                (coord.z as i32 + chunk.pos.z * 32) << chunk.lod,
            );

            let val = self.noise.get_octaves(
                pos.x as f64 / self.scale.x,
                pos.y as f64 / self.scale.y,
                pos.z as f64 / self.scale.z,
                1.,
                self.octaves,
            );

            if (self.predicate)(val) {
                *voxel = material;
                wrote_material = true;
            }
        }
        wrote_material
    }
}

impl GenBox {
    fn generate(&self, chunk: ChunkID, voxel: &mut DenseChunk, material: VoxelType) -> bool {
        let mut empty = false;
        for (i, voxel) in voxel.iter_mut().enumerate() {
            let coord = idx_to_coord(i);

            let pos = IVec3::new(
                (coord.x as i32 + chunk.pos.x * 32) << chunk.lod,
                (coord.y as i32 + chunk.pos.y * 32) << chunk.lod,
                (coord.z as i32 + chunk.pos.z * 32) << chunk.lod,
            );

            *voxel = if pos.cmpge(self.min).all() && pos.cmplt(self.max).all() {
                if self.invert {
                    continue;
                }
                empty = true;
                material
            } else if self.invert {
                empty = true;
                material
            } else {
                continue;
            }
        }
        empty
    }
}

#[cfg(test)]
mod tests {
    use glam::{DVec3, IVec3};

    use crate::{ChunkID, Noise, voxel::VoxelTypes};

    use super::{ComposableGenerator, Gen3D, Generator};

    #[test]
    fn gen3d_uses_z_coordinate_for_world_z() {
        let chunk_pos = IVec3::new(-1, 0, 1);
        let chunk = ChunkID::new(1, chunk_pos);
        let noise = Noise::new(1);
        let scale = DVec3::new(11., 13., 17.);
        let air = VoxelTypes::Air as u16;
        let stone = VoxelTypes::Stone as u16;
        let mut out = [air; 32 * 32 * 32];
        let mut gen3d = Gen3D {
            noise: noise.clone(),
            octaves: 1,
            scale,
            predicate: Box::new(|x| x >= 0.5),
        };

        gen3d.generate(chunk, &mut out, stone);

        assert!(out.contains(&stone));
        assert!(out.contains(&air));
        for x in 0..32 {
            for y in 0..32 {
                for z in 0..32 {
                    let idx = x * 32 * 32 + y * 32 + z;
                    let pos = (chunk_pos * 32 + IVec3::new(x as i32, y as i32, z as i32)) * 2;
                    let pos = pos.as_dvec3() / scale;
                    let sample = noise.get_octaves(pos.x, pos.y, pos.z, 1., 1);
                    assert_eq!(out[idx], if sample >= 0.5 { stone } else { air });
                }
            }
        }
    }

    #[test]
    fn placement_predicate_keeps_state_and_skips_rejected_voxels() {
        let mut first_sample = true;
        let mut generator = ComposableGenerator::full(VoxelTypes::Stone)
            * ComposableGenerator::gen_3d(
                Gen3D {
                    noise: Noise::new(1),
                    octaves: 1,
                    scale: DVec3::splat(5.),
                    predicate: Box::new(move |_| std::mem::replace(&mut first_sample, false)),
                },
                VoxelTypes::Air,
            );
        let mut cloned = generator.clone();
        let chunk = ChunkID::new(0, IVec3::ZERO);
        let stone = VoxelTypes::Stone as u16;
        let (first, empty) = generator.generate(chunk);
        assert!(!empty);
        assert_eq!(first[0], VoxelTypes::Air as u16);
        assert!(first[1..].iter().all(|&value| value == stone));
        assert!(
            generator
                .generate(chunk)
                .0
                .iter()
                .all(|&value| value == stone)
        );
        assert_eq!(cloned.generate(chunk).0, first);
    }
}
