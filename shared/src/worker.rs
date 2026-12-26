use glam::{IVec3, UVec3};

use crate::{
    Chunk, ChunkID, ComposableGenerator, Generator, MeshSender, VoxelType, VoxelTypes,
    chunk::{DenseChunk, idx_to_coord},
    config::WorkerConfig,
    mesh::Mesh,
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

    pub world_generator: ComposableGenerator,

    pub chunk_tx: mpsc::Sender<(ChunkID, Chunk)>,
    pub collider_tx: mpsc::Sender<(IVec3, Box<BitMap3D>)>,
    pub solid_map_tx: mpsc::Sender<(ChunkID, Box<[BitMap2D; 6]>)>,

    pub meshes: Option<MeshSender>,
}

#[derive(Debug)]
pub enum Task {
    GenerateChunk {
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
                GenerateChunk { chunk, neighbors } => self.generate_chunk(chunk, neighbors),
            }
        }
        unreachable!()
    }
}

impl Context {
    pub fn generate_chunk(&mut self, chunk: ChunkID, neighbors: Box<[BitMap2D; 6]>) {
        let (data, empty) = self.world_generator.generate(chunk);
        if empty {
            if let ChunkID { pos, lod: 0 } = chunk {
                self.collider_tx
                    .push_wait((pos, Box::new([[0u32; 32]; 32])))
            };
            if let Some(meshes) = &mut self.meshes {
                meshes.push_wait((chunk, Mesh::new().bytes()))
            };
            self.solid_map_tx
                .push_wait((chunk, Box::new([[0u32; 32]; 6])));
            if chunk.lod == 0 {
                self.chunk_tx
                    .push_wait((chunk, Chunk::fill(VoxelTypes::Air as VoxelType)));
            }
            return;
        }

        if let ChunkID { pos, lod: 0 } = chunk {
            let collider = Box::new(get_z_aligned_collider(&data));
            self.collider_tx.push_wait((pos, collider));
        }

        if let Some(meshes) = &mut self.meshes {
            let solid_maps = Box::new(get_axis_aligned_solid_maps(&data));
            let mesh = generate_mesh(&data, map_visible(&solid_maps, &neighbors));
            meshes.push_wait((chunk, mesh.bytes()));
            self.solid_map_tx
                .push_wait((chunk, Box::new(get_edges(*solid_maps))));
        }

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
