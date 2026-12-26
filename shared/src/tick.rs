use std::{
    collections::{HashMap, HashSet},
    thread,
    time::{Duration, Instant},
};

use glam::{IVec3, Vec3};
use rtrb::RingBuffer;
use tokio::io;

use crate::{
    Chunk, ComposableGenerator, MeshReceiver, MeshSender,
    camera::{PlayerCamera, PlayerInput},
    chunk::ChunkID,
    config::{ConfigUpdate, TickConfig, WorkerConfig},
    flood_fill::{SphereFiller, chunk_neighbors},
    mesh::MeshUpload,
    meshing::{BitMap2D, BitMap3D},
    mpsc,
    physics::{Body, Trajectory},
    worker::{self, Context, Task},
    worker_pool::Threadpool,
    worker_spsc::WorkerSPMC,
};

const MAX_LOD: usize = 16;

pub enum Update {
    SpawnPlayer,
    ConfigUpdate(ConfigUpdate),
    ShutDown,
}

pub const LOCAL_PLAYER_ID: usize = 0;

/// A snapshot containing all live entities.
#[derive(Debug)]
pub struct RenderSnapshot {
    pub published: Instant,
    pub interval: Duration,
    pub entities: Vec<EntityUpdate>,
}

#[derive(Debug)]
pub struct EntityUpdate {
    pub id: usize,
    pub path: Trajectory,
    pub facing: Vec3,
    pub look: Vec3,
    pub up: Vec3,
}

impl Trajectory {
    pub fn avg_velocity(&self, interval: &Duration) -> f32 {
        self.sample(0.0).distance(self.sample(1.0)) / interval.as_secs_f32()
    }

    pub fn sample_at(&self, at: Instant, published: Instant, interval: Duration) -> Vec3 {
        let elapsed = at.saturating_duration_since(published);
        self.sample(elapsed.as_secs_f32() / interval.as_secs_f32())
    }
}

pub struct InputSnapshot {
    pub inputs: Vec<EntityInputUpdate>,
}

pub struct EntityInputUpdate {
    pub id: usize,
    pub input: PlayerInput,
}

pub struct TickHandle {
    pub updates_tx: rtrb::Producer<Update>,
    pub mesh_update_rx: Option<MeshReceiver>,
    pub input_tx: mpsc::Sender<InputSnapshot>,
    pub render_snapshot_rx: mpsc::Receiver<RenderSnapshot>,
}

pub struct FrameHandle {
    pub updates_rx: rtrb::Consumer<Update>,
    pub mesh_update_tx: Option<MeshSender>,
    pub input_rx: mpsc::Receiver<InputSnapshot>,
    pub render_snapshot_tx: mpsc::Sender<RenderSnapshot>,
}

pub struct PlayerEntity {
    pub input: PlayerInput,
    pub body: Body,
    pub filler: SphereFiller,
}

fn chunk_rounded(body: &Body) -> Vec3 {
    (body.pos() / 32.).round()
}

#[derive(Default)]
struct Entities {
    next_id: usize,
    live: HashMap<usize, PlayerEntity>,
}

// Gameplay currently starts with only the local player.
#[allow(dead_code)]
impl Entities {
    fn spawn(&mut self, entity: PlayerEntity) -> usize {
        let id = self.next_id;
        self.spawn_at_id(id, entity);
        id
    }

    fn spawn_at_id(&mut self, id: usize, entity: PlayerEntity) {
        self.live.insert(id, entity);
        if id >= self.next_id {
            self.next_id = id.checked_add(1).expect("entity IDs exhausted");
        }
    }

    fn despawn(&mut self, id: usize) -> Option<PlayerEntity> {
        self.live.remove(&id)
    }
}

pub struct TickThread {
    frame_handle: FrameHandle,
    config: TickConfig,
    pending_worker_config_update: Option<WorkerConfig>,

    _threadpool: Threadpool<Context>,
    worker_tx: WorkerSPMC,

    retry_chunk: Option<ChunkID>,

    submitted_chunks: HashSet<ChunkID>,
    chunks: HashMap<ChunkID, Chunk>,
    chunk_rx: mpsc::Receiver<(ChunkID, Chunk)>,

    solid_map: [HashMap<ChunkID, BitMap2D>; 6],
    solid_map_rx: mpsc::Receiver<(ChunkID, Box<[BitMap2D; 6]>)>,

    collider: HashMap<IVec3, BitMap3D>,
    collider_rx: mpsc::Receiver<(IVec3, Box<[[u32; 32]; 32]>)>,

    entities: Entities,

    tick_count: usize,
    last_tps_print: usize,
    time_window: Instant,
}

impl TickThread {
    fn new(
        config: TickConfig,
        world_generator: ComposableGenerator,
        frame_handle: FrameHandle,
    ) -> Result<TickThread, io::Error> {
        let mut worker_tx = WorkerSPMC::new();

        let (chunk_tx, chunk_rx) = mpsc::new(config.chunk_queue_cap);
        let (collider_tx, collider_rx) = mpsc::new(config.collider_queue_cap);
        let (solid_maps_tx, solid_map_rx) = mpsc::new(config.solid_map_queue_cap);

        let worker_count = num_cpus::get()
            .saturating_sub(2)
            .min(config.worker_count)
            .max(1); // minus main + tick thread
        let _threadpool = Threadpool::new(worker_count, |_| worker::Context {
            config: WorkerConfig::from(&config),
            config_queue: worker_tx.add_config_queue(config.worker_config_queue_cap),

            task_queues: worker_tx.add_task_queues(config.task_queue_cap, MAX_LOD),

            world_generator: world_generator.clone(),

            chunk_tx: chunk_tx.clone(),
            collider_tx: collider_tx.clone(),
            solid_map_tx: solid_maps_tx.clone(),

            meshes: frame_handle.mesh_update_tx.clone(),
        })?;

        let state = TickThread {
            pending_worker_config_update: None,
            chunks: HashMap::with_capacity(10_000),
            retry_chunk: None,
            submitted_chunks: HashSet::with_capacity(10_000),
            collider: HashMap::<IVec3, BitMap3D>::with_capacity(10_000),
            entities: Entities::default(),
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
            worker_tx,
            solid_map_rx,
            config,
        };

        print_info!("setup complete");
        Ok(state)
    }

    fn tick(&mut self) -> Result<(), ()> {
        let tick_start = Instant::now();

        // update configs
        for _ in 0..self.frame_handle.updates_rx.slots() {
            let Ok(update) = self.frame_handle.updates_rx.pop() else {
                break;
            };
            use Update::*;
            match update {
                SpawnPlayer => {
                    let body = Body::at(self.config.player_starting_pos);
                    self.entities.spawn(PlayerEntity {
                        input: PlayerInput {
                            camera: PlayerCamera::new(0.0, 0.0, true, &self.config.camera),
                            input_vec: Vec3::ZERO,
                            jump_seq: 0,
                        },
                        filler: SphereFiller::new(chunk_rounded(&body), 10_000),
                        body,
                    });
                }
                ConfigUpdate(update) => {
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

        // Collect input from FrameHandle
        let jumps = self
            .frame_handle
            .input_rx
            .pop()
            .map(|i| i.inputs)
            .into_iter()
            .flatten()
            .filter_map(|EntityInputUpdate { id, input }| {
                let entity = self
                    .entities
                    .live
                    .get_mut(&id)
                    .expect("Only sends valid Entity-IDs");
                let jump = entity.input.jump_seq != input.jump_seq;
                entity.input = input;
                jump.then_some(id)
            })
            .collect::<HashSet<usize>>();

        let last_player_positions = self
            .entities
            .live
            .iter()
            .map(|(&id, p)| (id, chunk_rounded(&p.body)))
            .collect::<HashMap<usize, Vec3>>();
        let entities = self
            .entities
            .live
            .iter_mut()
            .map(|(&id, entity)| (id, entity, jumps.contains(&id)))
            .map(|(id, entity, jump)| {
                let camera = &entity.input.camera;
                let path = entity.body.tick(
                    interval.as_secs_f32(),
                    camera,
                    entity.input.input_vec,
                    jump,
                    &self.collider,
                    &self.config.camera,
                );
                EntityUpdate {
                    id,
                    path,
                    facing: camera.horizontal_dir(),
                    look: camera.dir(),
                    up: camera.up(),
                }
            })
            .collect();

        self.frame_handle
            .render_snapshot_tx
            .push_latest(RenderSnapshot {
                published: Instant::now(),
                interval,
                entities,
            });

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

        // Reset filler if player moved
        let mut fillers = self
            .entities
            .live
            .iter_mut()
            .map(|(id, player)| {
                let new_player_pos = chunk_rounded(&player.body);
                if Some(&new_player_pos) != last_player_positions.get(id) {
                    player.filler.restart(new_player_pos);
                    self.retry_chunk = None;
                }
                (new_player_pos, &mut player.filler)
            })
            .collect::<Vec<_>>();

        // Resume the flood fill next tick, including any full worker queue.
        for i in (0..fillers.len()).cycle() {
            let filler = &mut fillers[i];
            if tick_start.elapsed() >= interval - interval / 4 {
                break;
            }
            let chunk = if let Some(chunk) = self.retry_chunk.take() {
                chunk
            } else if filler.1.candidates.is_empty() {
                break;
            } else if let Some(chunk) = filler.1.advance(
                filler.0,
                self.config.full_detail_distance,
                self.config.total_generation_distance,
            ) {
                chunk
            } else {
                continue;
            };

            if !self.submitted_chunks.contains(&chunk) {
                let neighbors = chunk_neighbors(chunk);
                let task = Task::GenerateChunk {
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
    world_generator: ComposableGenerator,
) -> Result<TickHandle, io::Error> {
    // frame thread interface
    let (updates_tx, updates_rx) = RingBuffer::new(16);

    let (input_tx, input_rx) = mpsc::new::<InputSnapshot>(1);
    let (render_snapshot_tx, render_snapshot_rx) = mpsc::new::<RenderSnapshot>(1);

    let (mesh_update_tx, mesh_update_rx) = if config.generate_meshes {
        let (a, b) = mpsc::new::<(ChunkID, MeshUpload)>(config.mesh_queue_cap);
        (Some(a), Some(b))
    } else {
        (None, None)
    };

    let frame_handle = FrameHandle {
        updates_rx,
        mesh_update_tx,
        input_rx,
        render_snapshot_tx,
    };

    thread::Builder::new()
        .name("tick thread".to_owned())
        .spawn(move || -> Result<(), io::Error> {
            let mut state = TickThread::new(config, world_generator, frame_handle)?;
            loop {
                if state.tick().is_err() {
                    break;
                }
            }
            print_info!("SHUTDOWN");
            Ok(())
        })?;

    Ok(TickHandle {
        updates_tx,
        input_tx,
        render_snapshot_rx,
        mesh_update_rx,
    })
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

    fn test_player(pos: Vec3) -> PlayerEntity {
        use crate::camera::{CameraConfig, PlayerCamera};
        let config = CameraConfig {
            drag: 1.,
            voxel_friction: 0.,
            voxel_restitution: 0.,
            jump_impulse: 12.,
            gravity: 30.,
            default_input_acc: 25.,
            max_input_acc_multiple: 1.,
            input_acc_change_sensitivity: 1.,
            air_control: 1.,
            sensitivity: 1.,
        };
        let body = Body::at(pos);
        PlayerEntity {
            filler: SphereFiller::new(chunk_rounded(&body), 10_000),
            input: PlayerInput {
                camera: PlayerCamera::new(0., 0., false, &config),
                input_vec: Vec3::ZERO,
                jump_seq: 0,
            },
            body,
        }
    }

    #[test]
    fn stationary_spawn_starts_generation_in_chunk_coordinates() {
        let mut player = test_player(Vec3::new(-299., 2275., 629.));
        let center = Vec3::new(-9., 71., 20.);
        assert_eq!(
            player.filler.advance(center, 4., 8.),
            Some(ChunkID::from_pos(center, 0))
        );
    }

    #[test]
    fn despawning_preserves_other_ids() {
        let mut entities = Entities::default();
        entities.spawn_at_id(LOCAL_PLAYER_ID, test_player(Vec3::ZERO));
        let first = entities.spawn(test_player(Vec3::X));
        let middle = entities.spawn(test_player(Vec3::Y));
        let last = entities.spawn(test_player(Vec3::Z));
        assert_ne!(first, LOCAL_PLAYER_ID);
        assert_eq!(entities.despawn(middle).unwrap().body.pos(), Vec3::Y);
        let new = entities.spawn(test_player(Vec3::ZERO));
        assert_ne!(new, middle);
        assert_eq!(entities.live[&first].body.pos(), Vec3::X);
        assert_eq!(entities.live[&last].body.pos(), Vec3::Z);
        assert!(!entities.live.contains_key(&middle));
    }

    #[test]
    fn playback_uses_the_completed_tick_and_holds_during_an_overrun() {
        let interval = tick_interval(60.0);
        let mut player = Body::at(Vec3::ZERO);
        player.add_impulse(Vec3::X * 60.0);
        let empty = HashMap::<IVec3, BitMap3D>::new();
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
            tx.push_latest(RenderSnapshot {
                entities: vec![EntityUpdate {
                    id: LOCAL_PLAYER_ID,
                    path,
                    facing: Vec3::X,
                    look: Vec3::X,
                    up: Vec3::Y,
                }],
                published,
                interval,
            });
        }
        let latest = rx.pop().unwrap();
        assert!(rx.pop().is_err());
        let sample = |at| {
            latest.entities[0]
                .path
                .sample_at(at, latest.published, latest.interval)
        };
        assert!((sample(published).x - 1.0).abs() < 1e-5);
        assert!((sample(published + interval / 2).x - 1.5).abs() < 1e-5);
        assert_eq!(sample(published + interval * 5), player.pos());
    }

    #[test]
    fn converts_ticks_per_second_to_a_tick_interval() {
        assert_eq!(tick_interval(4.0), Duration::from_millis(250));
        assert_eq!(tick_interval(0.5), Duration::from_secs(2));
        assert_eq!(tick_interval(0.0), tick_interval(60.0));
    }
}
