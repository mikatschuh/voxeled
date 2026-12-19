use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
    thread,
    time::{Duration, Instant},
};

use glam::Vec3;
use parking_lot::RwLock;
use rtrb::RingBuffer;
use tokio::io;

use crate::{
    Chunk, ComposableGenerator, MeshReceiver,
    cam_controller::PlayerInput,
    chunk::ChunkID,
    config::{ConfigUpdate, TickConfig, WorkerConfig},
    flood_fill::{SphereGeneratorAllocations, chunk_neighbors},
    mesh::MeshUpload,
    meshing::{BitMap2D, BitMap3D},
    mpsc,
    physics::{TCBody, Trajectory},
    worker::{self, Context, Task},
    worker_pool::Threadpool,
    worker_spsc::WorkerSPMC,
};

const MAX_LOD: usize = 16;

pub enum Update {
    ConfigUpdate { update: ConfigUpdate },
    ShutDown,
}

pub struct PlayerSnapshot {
    path: Trajectory,
    published: Instant,
    interval: Duration,
}

impl PlayerSnapshot {
    pub fn speed(&self) -> f32 {
        self.path.sample(0.0).distance(self.path.sample(1.0)) / self.interval.as_secs_f32()
    }

    pub fn sample(&self, now: Instant) -> Vec3 {
        let elapsed = now.saturating_duration_since(self.published);
        self.path
            .sample(elapsed.as_secs_f32() / self.interval.as_secs_f32())
    }
}

pub struct TickHandle {
    pub updates: rtrb::Producer<Update>,
    pub mesh_updates: MeshReceiver,
    pub inputs: mpsc::Sender<PlayerInput>,
    pub trajectories: mpsc::Receiver<PlayerSnapshot>,
}

pub struct FrameHandle {
    updates: rtrb::Consumer<Update>,
    mesh_updates: mpsc::Sender<(ChunkID, MeshUpload)>,
    inputs: mpsc::Receiver<PlayerInput>,
    trajectories: mpsc::Sender<PlayerSnapshot>,
}

pub struct TickThread {
    frame_handle: FrameHandle,
    config: TickConfig,
    pending_worker_config_update: Option<WorkerConfig>,

    _threadpool: Threadpool<Context>,
    worker_tx: WorkerSPMC,
    discarded_tasks_rx: mpsc::Receiver<ChunkID>,

    generation: SphereGeneratorAllocations,
    chunks_left: usize,
    retry_chunk: Option<ChunkID>,

    submitted_chunks: HashSet<ChunkID>,
    chunks: HashMap<ChunkID, Chunk>,
    chunk_rx: mpsc::Receiver<(ChunkID, Chunk)>,

    solid_map: [HashMap<ChunkID, BitMap2D>; 6],
    solid_map_rx: mpsc::Receiver<(ChunkID, Box<[BitMap2D; 6]>)>,

    collider: HashMap<ChunkID, BitMap3D>,
    collider_rx: mpsc::Receiver<(ChunkID, Box<[[u32; 32]; 32]>)>,

    player: TCBody,
    last_player_pos: Option<Vec3>,
    worker_pos: Arc<RwLock<Vec3>>,
    input: Option<PlayerInput>,
    jump_seq: u64,

    tick_count: usize,
    last_tps_print: usize,
    time_window: Instant,
}

impl TickThread {
    fn new(
        config: TickConfig,
        start: Vec3,
        world_generator: ComposableGenerator,
        frame_handle: FrameHandle,
    ) -> Result<TickThread, io::Error> {
        let mut working_class = WorkerSPMC::new();

        let (chunk_tx, chunk_rx) = mpsc::new(config.chunk_queue_cap);
        let (discarded_tasks_tx, discarded_tasks_rx) = mpsc::new(config.discarded_tasks_queue_cap);
        let (collider_tx, collider_rx) = mpsc::new(config.collider_queue_cap);
        let (solid_maps_tx, solid_map_rx) = mpsc::new(config.solid_map_queue_cap);

        let worker_count = num_cpus::get()
            .saturating_sub(2)
            .min(config.worker_count)
            .max(1); // minus main + tick thread
        let worker_pos = Arc::new(RwLock::new(start));
        let _threadpool = Threadpool::new(worker_count, |_| worker::Context {
            config: WorkerConfig::from(&config),
            config_queue: working_class.add_config_queue(config.worker_config_queue_cap),

            task_queues: working_class.add_task_queues(config.task_queue_cap, MAX_LOD),
            player_pos: worker_pos.clone(),

            world_generator: world_generator.clone(),

            canceled_tasks: discarded_tasks_tx.clone(),

            chunk_tx: chunk_tx.clone(),
            collider_tx: collider_tx.clone(),
            solid_map_tx: solid_maps_tx.clone(),

            meshes: frame_handle.mesh_updates.clone(),
        })?;

        let state = TickThread {
            pending_worker_config_update: None,
            last_player_pos: None,
            generation: SphereGeneratorAllocations::default(config.max_chunks),
            chunks: HashMap::with_capacity(10_000),
            chunks_left: 0,
            retry_chunk: None,
            submitted_chunks: HashSet::with_capacity(10_000),
            collider: HashMap::<ChunkID, BitMap3D>::with_capacity(10_000),
            input: None,
            jump_seq: 0,
            player: TCBody::new(start),
            solid_map: [
                HashMap::with_capacity(10_000),
                HashMap::with_capacity(10_000),
                HashMap::with_capacity(10_000),
                HashMap::with_capacity(10_000),
                HashMap::with_capacity(10_000),
                HashMap::with_capacity(10_000),
            ],
            tick_count: 0,
            last_tps_print: 0,
            time_window: Instant::now(),
            frame_handle,
            chunk_rx,
            collider_rx,
            _threadpool,
            worker_tx: working_class,
            worker_pos,
            discarded_tasks_rx,
            solid_map_rx,
            config,
        };

        print_info!("setup complete");
        Ok(state)
    }

    fn tick(&mut self) -> Result<(), ()> {
        let tick_start = Instant::now();

        // update configs
        for _ in 0..self.frame_handle.updates.slots() {
            let Ok(update) = self.frame_handle.updates.pop() else {
                break;
            };
            use Update::*;
            match update {
                ConfigUpdate { update } => {
                    if self.config.full_detail_distance != update.full_detail_distance
                        || self.config.total_generation_distance != update.total_generation_distance
                        || self.config.max_chunks != update.max_chunks
                        || self.config.task_cancelation_lod_threshold
                            != update.task_cancelation_lod_threshold
                    {
                        self.last_player_pos = None;
                    }
                    let new_worker_config = WorkerConfig::from(&update);
                    if new_worker_config != WorkerConfig::from(&self.config) {
                        self.pending_worker_config_update = Some(new_worker_config);
                    }
                    self.config.update(update);
                }
                ShutDown => return Err(()),
            }
        }

        let interval = tick_interval(self.config.target_tps);

        // Install collision data before movement, without draining
        // an unbounded worker backlog on the critical path.
        for _ in 0..256 {
            if tick_start.elapsed() >= interval / 8 {
                break;
            }
            let Ok((chunk, map)) = self.collider_rx.pop() else {
                break;
            };
            self.collider.insert(chunk, *map);
        }

        if let Ok(latest) = self.frame_handle.inputs.pop() {
            self.input = Some(latest);
        }
        if let Some(controls) = &self.input {
            let jump = controls.jump_seq != self.jump_seq;
            self.jump_seq = controls.jump_seq;
            // Exactly one simulation interval, even after an overrun.
            let path = controls.tick(
                &mut self.player,
                interval.as_secs_f32(),
                jump,
                &self.collider,
                &self.config.camera,
            );
            *self.worker_pos.write() = self.player.pos();
            self.frame_handle.trajectories.push_latest(PlayerSnapshot {
                path,
                published: Instant::now(),
                interval,
            });
        }

        if let Some(update) = &self.pending_worker_config_update
            && self.worker_tx.try_submit_config(update).is_ok()
        {
            self.pending_worker_config_update = None;
        }

        // Give each output queue a turn before revisiting any of them.
        for _ in 0..512 {
            if tick_start.elapsed() >= interval / 3 {
                break;
            }
            let mut received_something = false;
            if let Ok(chunk) = self.discarded_tasks_rx.pop() {
                self.submitted_chunks.remove(&chunk);
                received_something = true;
            }
            if let Ok((id, chunk)) = self.chunk_rx.pop() {
                self.chunks.insert(id, chunk);
                received_something = true;
            }
            if let Ok((chunk, maps)) = self.solid_map_rx.pop() {
                for (dst, map) in self.solid_map.iter_mut().zip(*maps) {
                    dst.insert(chunk, map);
                }
                received_something = true;
            }
            if !received_something {
                break;
            }
        }

        let center = (self.player.pos() / 32.).round();
        if Some(center) != self.last_player_pos {
            self.last_player_pos = Some(center);
            self.generation.restart(center);
            self.chunks_left = self.config.max_chunks;
            self.retry_chunk = None;
        }

        // Resume the flood fill next tick, including any full worker queue.
        for _ in 0..4096 {
            if self.chunks_left == 0 || tick_start.elapsed() >= interval - interval / 4 {
                break;
            }
            let chunk = if let Some(chunk) = self.retry_chunk.take() {
                chunk
            } else {
                if self.generation.candidates.is_empty() {
                    break;
                }
                let Some(chunk) = self.generation.advance(
                    center,
                    self.config.full_detail_distance,
                    self.config.total_generation_distance,
                ) else {
                    continue;
                };
                chunk
            };
            if !self.submitted_chunks.contains(&chunk) {
                let neighbors = chunk_neighbors(chunk);
                let task = Task::GenerateChunkAndMesh {
                    chunk,
                    neighbors: Box::new(std::array::from_fn(|axis| {
                        self.solid_map[axis]
                            .get(&neighbors[axis])
                            .copied()
                            .unwrap_or_default()
                    })),
                };
                if !self.worker_tx.try_submit_task(chunk, task) {
                    self.retry_chunk = Some(chunk);
                    break;
                }
                self.submitted_chunks.insert(chunk);
            }
            self.chunks_left -= 1;
        }

        // tick measurement
        self.tick_count += 1;
        let time_elapsed = self.time_window.elapsed().as_secs_f64();
        if let Some(time_per_print) = self.config.print_tps_per
            && time_elapsed >= time_per_print
        {
            print_info!(
                "tps  {}\tqueued-tasks  {}",
                ((self.tick_count - self.last_tps_print) as f64 / time_elapsed).round() as usize,
                self.worker_tx.len()
            );
            self.last_tps_print = self.tick_count;
            self.time_window = Instant::now();
        }

        // Long sleeps can overshoot by several milliseconds. Recheck
        // the budget near the deadline without spinning or catching up.
        while let Some(remaining) = interval.checked_sub(tick_start.elapsed()) {
            if remaining <= Duration::from_millis(1) {
                thread::sleep(remaining);
                break;
            }
            thread::sleep(remaining - remaining / 5);
        }
        Ok(())
    }
}

pub fn tick_thread(
    config: TickConfig,
    start: Vec3,
    world_generator: ComposableGenerator,
) -> Result<TickHandle, io::Error> {
    // frame thread interface
    let (updates_tx, updates_rx) = RingBuffer::new(16);

    let (inputs_tx, input_rx) = mpsc::new::<PlayerInput>(1);
    let (trajectory_tx, trajectories_rx) = mpsc::new(1);

    let (mesh_updates_tx, mesh_updates_rx) =
        mpsc::new::<(ChunkID, MeshUpload)>(config.mesh_queue_cap);

    let frame_handle = FrameHandle {
        updates: updates_rx,
        mesh_updates: mesh_updates_tx,
        inputs: input_rx,
        trajectories: trajectory_tx,
    };

    thread::Builder::new()
        .name("tick thread".to_owned())
        .spawn(move || -> Result<(), io::Error> {
            let mut state = TickThread::new(config, start, world_generator, frame_handle)?;
            loop {
                if state.tick().is_err() {
                    break;
                }
            }
            print_info!("SHUTDOWN");
            Ok(())
        })?;

    let tick_handle = TickHandle {
        updates: updates_tx,
        inputs: inputs_tx,
        trajectories: trajectories_rx,
        mesh_updates: mesh_updates_rx,
    };
    Ok(tick_handle)
}

fn tick_interval(target_tps: f64) -> Duration {
    Duration::try_from_secs_f64(target_tps.recip())
        .ok()
        .filter(|interval| !interval.is_zero())
        .unwrap_or_else(|| Duration::from_secs_f64(1.0 / 60.0))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn playback_uses_the_completed_tick_and_holds_during_an_overrun() {
        let interval = tick_interval(60.0);
        let mut player = TCBody::new(Vec3::ZERO);
        player.add_impulse(Vec3::X * 60.0);
        let empty = HashMap::<ChunkID, BitMap3D>::new();
        let published = Instant::now();
        let (tx, rx) = mpsc::new(1);
        for _ in 0..2 {
            let path = player.step_with_auto_step(
                interval.as_secs_f32(),
                Vec3::ZERO,
                Vec3::ZERO,
                &empty,
                (0.0, 0.0),
                false,
            );
            tx.push_latest(PlayerSnapshot {
                path,
                published,
                interval,
            });
        }
        let latest = rx.pop().unwrap();
        assert!(rx.pop().is_err());
        assert!((latest.sample(published).x - 1.0).abs() < 1e-5);
        assert!((latest.sample(published + interval / 2).x - 1.5).abs() < 1e-5);
        assert_eq!(latest.sample(published + interval * 5), player.pos());
    }

    #[test]
    fn converts_ticks_per_second_to_a_tick_interval() {
        assert_eq!(tick_interval(4.0), Duration::from_millis(250));
        assert_eq!(tick_interval(0.5), Duration::from_secs(2));
        assert_eq!(tick_interval(0.0), tick_interval(60.0));
    }
}
