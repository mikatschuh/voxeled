use glam::{IVec3, Vec3};

pub mod camera;
pub mod config;
pub mod error;
pub mod frustum;
pub mod mpsc;
pub mod physics;
pub mod tick;

mod bitvec;
mod chunk;
mod flood_fill;
mod mesh;
mod meshing;
mod random;
mod replay;
mod worker;
mod worker_pool;
mod worker_spsc;
mod world_gen;

mod time;
mod voxel;

pub fn block(v: Vec3) -> IVec3 {
    v.floor().as_ivec3()
}

pub type ChunkCoord = IVec3;
pub fn chunk(block: IVec3) -> ChunkCoord {
    ChunkCoord::from_array(
        block
            .to_array()
            .map(|v| v.div_euclid(chunk::CHUNK_SIZE as i32)),
    )
}

pub fn chunk_rounded(pos: Vec3) -> Vec3 {
    (pos / 32.).round()
}

pub fn block_axis(n: f32) -> i32 {
    n.floor() as i32
}

pub type MeshReceiver = MpscReceiver<(ChunkID, MeshUpload)>;
pub type MeshSender = MpscSender<(ChunkID, MeshUpload)>;

pub use chunk::{Chunk, ChunkID, Lod, VoxelType};
pub use flood_fill::SphereFiller;
pub use mesh::{Instance, MeshUpload, TextureID};
pub use mpsc::{Receiver as MpscReceiver, Sender as MpscSender, new as mpsc_channel};
pub use random::Noise;
pub use time::DeltaTime;
pub use voxel::VoxelTypes;
pub use world_gen::{
    ComposableGenerator, Gen2D, Gen3D, GenBox, Generator, PlacementPredicate, Seed,
};
pub mod spsc {
    pub use rtrb::Consumer;
    pub use rtrb::Producer;
}
