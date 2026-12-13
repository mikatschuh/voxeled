use std::ops::Mul;

use glam::{DVec3, IVec3};

use super::{Layer, ShapeGenerator};
use crate::{
    ComposableGenerator, Gen2D, Gen3D, GenBox, random::Noise, voxel::VoxelTypes, world_gen::Seed,
};

impl Mul for ComposableGenerator {
    type Output = Self;
    fn mul(mut self, mut rhs: Self) -> Self::Output {
        self.gen_stack.append(&mut rhs.gen_stack);

        self
    }
}

impl ComposableGenerator {
    pub fn gen_3d(gen3d: Gen3D, material: VoxelTypes) -> Self {
        Self {
            gen_stack: vec![Layer {
                generator: ShapeGenerator::Gen3D(gen3d),
                material,
            }],
        }
    }

    pub fn gen_2d(gen2d: Gen2D, material: VoxelTypes) -> Self {
        Self {
            gen_stack: vec![Layer {
                generator: ShapeGenerator::Gen2D(gen2d),
                material,
            }],
        }
    }

    pub fn gen_box(min: IVec3, max: IVec3, material: VoxelTypes) -> Self {
        Self {
            gen_stack: vec![Layer {
                generator: ShapeGenerator::Box(GenBox {
                    invert: true,
                    min,
                    max,
                }),
                material,
            }],
        }
    }

    pub fn gen_cube(min: IVec3, max: IVec3, material: VoxelTypes) -> Self {
        Self {
            gen_stack: vec![Layer {
                generator: ShapeGenerator::Box(GenBox {
                    invert: false,
                    min,
                    max,
                }),
                material,
            }],
        }
    }

    pub fn full(material: VoxelTypes) -> Self {
        Self {
            gen_stack: vec![Layer {
                generator: ShapeGenerator::Full,
                material,
            }],
        }
    }

    pub fn dirt(seed: Seed) -> Self {
        Self::full(VoxelTypes::Dirt1)
            * Self::gen_3d(
                Gen3D {
                    noise: Noise::new(seed as u32),
                    octaves: 2,
                    scale: DVec3::splat(30.),
                    predicate: Box::new(|x: f64| x >= 0.5 || x.is_nan()),
                },
                VoxelTypes::Dirt0,
            )
            * Self::gen_3d(
                Gen3D {
                    noise: Noise::new(seed as u32),
                    octaves: 3,
                    scale: DVec3::splat(10.),
                    predicate: Box::new(|x: f64| x >= 0.7 || x.is_nan()),
                },
                VoxelTypes::Stone,
            )
    }

    pub fn mountains_and_valleys(seed: Seed) -> Self {
        Self::dirt(seed)
            * Self::gen_2d(
                Gen2D {
                    invert: true,

                    noise: Noise::new(seed as u32),
                    scale: DVec3::new(20., 1200., 20.),
                    base_height: 0.,
                    octaves: 3,
                },
                VoxelTypes::Air,
            )
    }

    pub fn rain_drops(seed: Seed) -> Self {
        Self {
            gen_stack: vec![Layer {
                generator: ShapeGenerator::Gen3D(Gen3D {
                    noise: Noise::new(seed as u32),
                    octaves: 1,
                    scale: DVec3::splat(5.),
                    predicate: Box::new(|x: f64| x >= 0.8 || x.is_nan()),
                }),
                material: VoxelTypes::Stone,
            }],
        }
    }

    pub fn open_caves(seed: Seed) -> Self {
        Self {
            gen_stack: vec![Layer {
                generator: ShapeGenerator::Gen3D(Gen3D {
                    noise: Noise::new(seed as u32),
                    scale: DVec3::splat(32.),
                    predicate: Box::new(|x: f64| x >= 0.5 || x.is_nan()),
                    octaves: 9,
                }),
                material: VoxelTypes::Stone,
            }],
        }
    }
}
