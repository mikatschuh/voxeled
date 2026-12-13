use std::sync::Arc;

use glam::UVec3;
use parking_lot::RwLock;

use crate::{
    Chunk, ChunkID, ComposableGenerator, Generator,
    chunk::{DenseChunk, idx_to_coord, lod_at_dst},
    config::WorkerConfig,
    mesh::{Mesh, MeshUpload},
    meshing::{
        BitMap2D, BitMap3D, generate_mesh, get_axis_aligned_solid_maps, get_edges, map_visible,
    },
    mpsc, spsc, voxel,
    worker_pool::Runable,
};

#[derive(Debug)]
pub struct Context {
    pub config: WorkerConfig,
    pub config_queue: spsc::Consumer<WorkerConfig>,

    pub task_queues: Vec<spsc::Consumer<Task>>,
    pub player_pos: Arc<RwLock<glam::Vec3>>,

    pub world_generator: ComposableGenerator,

    /// A system to cancel irrelavent tasks.
    pub canceled_tasks: mpsc::Sender<ChunkID>,

    pub chunk_tx: mpsc::Sender<(ChunkID, Chunk)>,
    pub collider_tx: mpsc::Sender<(ChunkID, Box<BitMap3D>)>,
    pub solid_map_tx: mpsc::Sender<(ChunkID, Box<[BitMap2D; 6]>)>,

    pub meshes: mpsc::Sender<(ChunkID, MeshUpload)>,
}

#[derive(Debug)]
pub enum Task {
    GenerateChunkAndMesh {
        chunk: ChunkID,
        neighbors: Box<[BitMap2D; 6]>,
    },
}

impl Runable for Context {
    fn execute_tasks(&mut self) -> bool {
        for i in 0.. {
            if let Some(config_update) = (0..).map_while(|_| self.config_queue.pop().ok()).last() {
                self.config = config_update
            }

            let mut task_queues = self.task_queues.iter_mut();

            let task = loop {
                let Some(task_queue) = task_queues.next() else {
                    return i == 0;
                };

                if let Ok(task) = task_queue.pop() {
                    break task;
                }
            };

            use Task::*;
            match task {
                GenerateChunkAndMesh { chunk, neighbors } => self.generate_chunk(chunk, neighbors),
            }
        }
        unreachable!()
    }
}

impl Context {
    fn gets_canceled(&self, chunk: ChunkID) -> bool {
        let actual_lod = lod_at_dst(
            self.config.full_detail_distance,
            *self.player_pos.read() / 32.,
            chunk.center(),
        );
        if chunk.lod >= actual_lod + self.config.task_cancelation_lod_threshold
            || chunk.lod + self.config.task_cancelation_lod_threshold <= actual_lod
        {
            self.canceled_tasks.push_wait(chunk);
            true
        } else {
            false
        }
    }

    pub fn generate_chunk(&mut self, chunk: ChunkID, neighbors: Box<[BitMap2D; 6]>) {
        if self.gets_canceled(chunk) {
            return;
        }

        let (data, empty) = self.world_generator.generate(chunk);
        if empty {
            self.collider_tx
                .push_wait((chunk, Box::new([[0u32; 32]; 32])));
            self.meshes.push_wait((chunk, Mesh::new().bytes()));
            self.solid_map_tx
                .push_wait((chunk, Box::new([[0u32; 32]; 6])));
            if chunk.lod == 0 {
                self.chunk_tx.push_wait((chunk, Chunk::from_air()));
            }
            return;
        }

        let collider = Box::new(get_z_aligned_collider(&data));
        self.collider_tx.push_wait((chunk, collider));

        let solid_maps = Box::new(get_axis_aligned_solid_maps(&data));
        let mesh = generate_mesh(&data, map_visible(&solid_maps, &neighbors));

        self.meshes.push_wait((chunk, mesh.bytes()));

        self.solid_map_tx
            .push_wait((chunk, Box::new(get_edges(*solid_maps))));

        if chunk.lod == 0 {
            self.chunk_tx.push_wait((chunk, Chunk::from_buffer(&data)));
        }
    }
}

fn get_z_aligned_collider(data: &DenseChunk) -> BitMap3D {
    let mut z_aligned = [[0; 32]; 32];

    // data setup
    for (i, voxel) in data.iter().enumerate() {
        let UVec3 { x, y, z } = idx_to_coord(i);

        let voxel_is_solid_u32 = (voxel::is_physically_solid_u32(*voxel) as u32) << 31;

        if voxel_is_solid_u32 > 0 {
            z_aligned[x as usize][y as usize] |= voxel_is_solid_u32 >> z;
        }
    }
    z_aligned
}
