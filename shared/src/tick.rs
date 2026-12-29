use std::{
    collections::{HashMap, HashSet, VecDeque},
    thread,
    time::{Duration, Instant},
};

use glam::{IVec3, Vec3};
use rtrb::RingBuffer;
use tokio::io;

use crate::{
    Chunk, ComposableGenerator, MeshReceiver, MeshSender,
    camera::{PlayerCamera, PlayerInput, Rotation},
    chunk::ChunkID,
    config::{ConfigUpdate, TickConfig, WorkerConfig},
    flood_fill::{SphereFiller, chunk_neighbors},
    mesh::MeshUpload,
    meshing::{BitMap2D, BitMap3D},
    mpsc,
    physics::{Aabb, Body, Trajectory, VoxelCollider},
    worker::{self, Context, Task},
    worker_pool::Threadpool,
    worker_spsc::WorkerSPMC,
};

const MAX_LOD: usize = 16;

pub enum Update {
    SpawnPlayer { id: usize },
    ConfigUpdate(ConfigUpdate),
    ShutDown,
}

/// A snapshot containing all live entities.
#[derive(Debug)]
pub struct RenderSnapshot {
    pub tick: usize,
    pub published: Instant,
    pub interval: Duration,
    pub entities: Vec<EntityUpdate>,
}

#[derive(Debug)]
pub struct EntityUpdate {
    pub id: usize,
    pub path: Trajectory,
    pub rot_start: Rotation,
    pub rot_end: Rotation,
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

pub struct TickOwner {
    pub updates_rx: rtrb::Consumer<Update>,
    pub mesh_update_tx: Option<MeshSender>,
    pub input_rx: mpsc::Receiver<InputSnapshot>,
    pub render_snapshot_tx: mpsc::Sender<RenderSnapshot>,
}

pub struct PlayerEntity {
    pub input: PlayerInput,
    pub body: Body,
    pub filler: SphereFiller,
    retry_chunk: Option<ChunkID>,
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

    /// Generates chunk generation tasks by fairly distributing time to every players filler.
    /// # Returns
    /// - `true` when everyone was able to add all of their tasks
    /// - When there are no players it always returns `false`
    fn generate_chunks(
        &mut self,
        last_positions: &HashMap<usize, Vec3>,
        starting_player: &mut usize,
        full_detail_distance: f32,
        generation_distance: f32,
        mut has_time: impl FnMut() -> bool,
        mut submit: impl FnMut(ChunkID) -> bool,
    ) -> bool {
        let mut fillers = self
            .live
            .iter_mut()
            .filter_map(|(&id, player)| {
                let center = chunk_rounded(&player.body);
                if last_positions.get(&id) != Some(&center) {
                    player.filler.restart(center);
                    player.retry_chunk = None;
                }
                (player.retry_chunk.is_some() || !player.filler.candidates.is_empty())
                    .then_some((id, center, player))
            })
            .collect::<VecDeque<_>>();

        // Resume by player ID even if the active set changed between ticks.
        if let Some(index) = fillers.iter().position(|(id, ..)| id == starting_player) {
            fillers.rotate_left(index);
        }

        let mut first_blocked = None;
        while let Some((id, center, player)) = fillers.pop_front() {
            if !has_time() {
                *starting_player = id;
                return false;
            }
            let chunk = player.retry_chunk.take().or_else(|| {
                player
                    .filler
                    .advance(center, full_detail_distance, generation_distance)
            });
            if let Some(chunk) = chunk
                && !submit(chunk)
            {
                // Leave this player out until next tick. Other workers may have room.
                player.retry_chunk = Some(chunk);
                first_blocked.get_or_insert(id);
                continue;
            }
            if !player.filler.candidates.is_empty() {
                fillers.push_back((id, center, player));
            }
        }

        if let Some(id) = first_blocked {
            *starting_player = id;
            return false;
        }
        true
    }
}

pub struct TickThread {
    owner: TickOwner,
    config: TickConfig,
    pending_worker_config_update: Option<WorkerConfig>,

    _threadpool: Threadpool<Context>,
    worker_tx: WorkerSPMC,

    starting_player: usize,
    initial_chunk_generation: bool,
    players_left_to_spawn: VecDeque<usize>,
    last_spawn_point: Vec3,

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
        frame_handle: TickOwner,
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
            initial_chunk_generation: true,
            starting_player: 0, // doesn't matter, we don't have any players yet
            players_left_to_spawn: VecDeque::new(),
            last_spawn_point: config.spawn_point,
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
            owner: frame_handle,
            chunk_rx,
            collider_rx,
            _threadpool,
            worker_tx,
            solid_map_rx,
            config,
        };

        log::info!("Tick setup complete");
        Ok(state)
    }

    fn tick(&mut self) -> Result<(), ()> {
        let tick_start = Instant::now();

        // update configs
        for _ in 0..self.owner.updates_rx.slots() {
            let Ok(update) = self.owner.updates_rx.pop() else {
                break;
            };
            use Update::*;
            match update {
                SpawnPlayer { id } => self.players_left_to_spawn.push_back(id),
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

        if let Some(update) = &self.pending_worker_config_update
            && self.worker_tx.try_submit_config(update).is_ok()
        {
            self.pending_worker_config_update = None;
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
        self.try_spawning_players();

        let last_player_positions = self
            .entities
            .live
            .iter()
            .map(|(&id, p)| (id, chunk_rounded(&p.body)))
            .collect::<HashMap<usize, Vec3>>();

        // Tick entities and submit RenderSnapshot
        if !self.initial_chunk_generation {
            // Collect input from FrameHandle
            let mut last_rotations = HashMap::new();
            let jumping_entities: HashSet<usize> = self
                .owner
                .input_rx
                .pop()
                .map(|i| i.inputs)
                .into_iter()
                .flatten()
                .filter_map(|EntityInputUpdate { id, input }| {
                    let entity = self.entities.live.get_mut(&id)?;
                    let jump = entity.input.jump_seq != input.jump_seq;
                    last_rotations.insert(id, entity.input.camera.rot);
                    entity.input = input;
                    jump.then_some(id)
                })
                .collect();

            let entity_update = self
                .entities
                .live
                .iter_mut()
                .map(|(&id, entity)| (id, entity, jumping_entities.contains(&id)))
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
                        rot_start: last_rotations.remove(&id).unwrap_or(camera.rot),
                        rot_end: camera.rot,
                    }
                })
                .collect();

            self.owner.render_snapshot_tx.push_latest(RenderSnapshot {
                tick: self.tick_count,
                published: Instant::now(),
                interval,
                entities: entity_update,
            });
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

        let generation_budget = interval - interval / 4;
        let finished = self.entities.generate_chunks(
            &last_player_positions,
            &mut self.starting_player,
            self.config.full_detail_distance,
            self.config.total_generation_distance,
            || tick_start.elapsed() < generation_budget,
            |chunk| {
                submit_chunk(
                    chunk,
                    &mut self.submitted_chunks,
                    &self.solid_map,
                    &mut self.worker_tx,
                )
            },
        );
        // Nice hack: This works because the workers submit their solid maps after submitting their meshes
        self.initial_chunk_generation &= !(finished && !self.entities.live.is_empty())
            || self.solid_map[0].len() != self.submitted_chunks.len();

        // tick measurement
        self.tick_count += 1;
        let time_elapsed = self.time_window.elapsed().as_secs_f64();
        if let Some(time_per_print) = self.config.print_tps_per
            && time_elapsed >= time_per_print
        {
            println!(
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

    fn try_spawning_players(&mut self) {
        if self.players_left_to_spawn.is_empty() {
            return;
        }

        let pos = match self.valid_spawn_point() {
            Ok(pos) => pos,
            Err(missing) => {
                // Before the first spawn there is no player flood fill to load terrain.
                submit_chunk(
                    ChunkID::new(0, missing),
                    &mut self.submitted_chunks,
                    &self.solid_map,
                    &mut self.worker_tx,
                );
                return;
            }
        };
        while let Some(id) = self.players_left_to_spawn.pop_front() {
            if self.entities.live.is_empty() {
                self.starting_player = id;
            }

            let body = Body::at(pos);
            self.entities.spawn_at_id(
                id,
                PlayerEntity {
                    input: PlayerInput {
                        camera: PlayerCamera::new(0.0, 0.0, true, &self.config.camera),
                        input_vec: Vec3::ZERO,
                        jump_seq: 0,
                    },
                    filler: SphereFiller::new(chunk_rounded(&body), 10_000),
                    retry_chunk: None,
                    body,
                },
            );
        }
    }

    /// Returns the validated spawn position or else the chunk missing to complete the search
    fn valid_spawn_point(&mut self) -> Result<Vec3, IVec3> {
        let collides = |(min, max): (IVec3, IVec3)| {
            let lo = crate::chunk(min);
            let hi = crate::chunk(max);
            for x in lo.x..=hi.x {
                for y in lo.y..=hi.y {
                    for z in lo.z..=hi.z {
                        let chunk = IVec3::new(x, y, z);
                        if !self.collider.contains_key(&chunk) {
                            return Err(chunk);
                        }
                    }
                }
            }
            Ok(self.collider.volume_collides((min, max)))
        };

        // Check validity
        let mut player = Aabb::player(self.last_spawn_point);
        if !self.collider.volume_collides(player.blocks()) {
            if player.is_on_ground(&self.collider) {
                return Ok(self.last_spawn_point);
            }

            player.move_onto_floor(collides)?;
            return Ok(player.player_pos());
        }

        // Conformed the unvalidity of the last spawn point
        let mut player = Aabb::player(self.config.spawn_point);
        if collides(player.blocks())? {
            player.move_y(player.min.y.ceil() - player.min.y);
            while collides(player.blocks())? {
                player.move_y(1.0);
            }
            // The last blocking layer is directly beneath the feet.
            return Ok(player.player_pos());
        }

        // A clear start can be just under a ceiling. Only probe below the feet.
        player.move_onto_floor(collides)?;
        Ok(player.player_pos())
    }
}

fn submit_chunk(
    chunk: ChunkID,
    submitted: &mut HashSet<ChunkID>,
    solid_map: &[HashMap<ChunkID, BitMap2D>; 6],
    worker_tx: &mut WorkerSPMC,
) -> bool {
    if submitted.contains(&chunk) {
        return true;
    }
    let neighbors = chunk_neighbors(chunk);
    let task = Task::GenerateChunk {
        chunk,
        neighbors: Box::new(std::array::from_fn(|axis| {
            solid_map[axis]
                .get(&neighbors[axis])
                .copied()
                .unwrap_or_default()
        })),
    };
    if !worker_tx.try_submit_task(chunk, task) {
        return false;
    }
    submitted.insert(chunk);
    true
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

    let frame_handle = TickOwner {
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
            log::info!("Tick thread shutting down");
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
            retry_chunk: None,
            input: PlayerInput {
                camera: PlayerCamera::new(0., 0., false, &config),
                input_vec: Vec3::ZERO,
                jump_seq: 0,
            },
            body,
        }
    }

    #[test]
    fn spawn_waits_for_headroom_then_rests_on_the_surface() {
        let start = Vec3::new(0.5, 29.7, 0.5);
        let mut collider = HashMap::from([(IVec3::ZERO, [[u32::MAX; 32]; 32])]);
        assert_eq!(spawn_position(start, &collider), Err(IVec3::Y));
        collider.insert(IVec3::Y, [[0; 32]; 32]);
        let pos = spawn_position(start, &collider).unwrap();
        assert_eq!(Aabb::player(pos).min, Vec3::Y * 32.);
        assert_eq!(spawn_position(start + Vec3::Y * 12., &collider), Ok(pos));
    }

    #[test]
    fn clear_spawn_stays_under_a_low_ceiling() {
        let mut blocks = [[0; 32]; 32];
        blocks[0][0] = u32::MAX;
        blocks[0][4] = u32::MAX;
        let collider = HashMap::from([(IVec3::ZERO, blocks)]);
        let start = Vec3::new(0.5, 3.45, 0.5);
        let pos = spawn_position(start, &collider).unwrap();
        assert_eq!(Aabb::player(pos).min.y, 1.);
    }

    #[test]
    fn spawn_checks_both_sides_of_a_chunk_edge_when_descending() {
        let start = Vec3::new(0., 8., 0.5);
        let mut collider = HashMap::from([(IVec3::ZERO, [[0; 32]; 32])]);
        assert_eq!(spawn_position(start, &collider), Err(IVec3::NEG_X));
        let mut neighbor = [[0; 32]; 32];
        neighbor[31][2] = 1 << 31;
        collider.insert(IVec3::NEG_X, neighbor);
        let pos = spawn_position(start, &collider).unwrap();
        assert_eq!(pos, Vec3::new(0., 5.375, 0.5));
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
    fn generation_resumes_with_the_next_player_after_a_short_tick() {
        let mut entities = Entities::default();
        let centers = [Vec3::ZERO, Vec3::X * 10., Vec3::Z * 10.];
        let mut positions = HashMap::new();
        for center in centers {
            positions.insert(entities.spawn(test_player(center * 32.)), center);
        }
        let mut start = 1;
        let mut chunks = HashSet::new();
        for _ in 0..3 {
            let mut turn = true;
            assert!(!entities.generate_chunks(
                &positions,
                &mut start,
                4.,
                8.,
                || std::mem::take(&mut turn),
                |chunk| {
                    chunks.insert(chunk);
                    true
                }
            ));
        }
        assert_eq!(start, 1);
        assert_eq!(
            chunks,
            centers.map(|center| ChunkID::from_pos(center, 0)).into()
        );
    }

    #[test]
    fn blocked_final_retry_survives_another_players_restart() {
        let mut entities = Entities::default();
        let mut player = test_player(Vec3::ZERO);
        player.filler.candidates.clear();
        let retry = ChunkID::from_pos(Vec3::X, 0);
        player.retry_chunk = Some(retry);
        let mut start = entities.spawn(player);
        entities.spawn(test_player(Vec3::Z * 320.));
        let positions = HashMap::from([(start, Vec3::ZERO)]);
        let mut attempts = Vec::new();
        assert!(!entities.generate_chunks(
            &positions,
            &mut start,
            4.,
            1.,
            || true,
            |chunk| {
                attempts.push(chunk);
                chunk != retry
            }
        ));
        assert_eq!(attempts[0], retry);
        assert!(attempts.len() > 1);
        assert_eq!(entities.live[&start].retry_chunk, Some(retry));
    }

    #[test]
    fn despawning_preserves_other_ids() {
        let mut entities = Entities::default();
        entities.spawn_at_id(0, test_player(Vec3::ZERO));
        let first = entities.spawn(test_player(Vec3::X));
        let middle = entities.spawn(test_player(Vec3::Y));
        let last = entities.spawn(test_player(Vec3::Z));
        assert_ne!(first, 0);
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
                None,
            );
            let rotation = test_player(Vec3::ZERO).input.camera.rot;
            tx.push_latest(RenderSnapshot {
                tick: 0,
                entities: vec![EntityUpdate {
                    id: 0,
                    path,
                    rot_start: rotation,
                    rot_end: rotation,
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
