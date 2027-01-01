use std::{
    collections::{HashMap, HashSet, VecDeque},
    ops::Not,
    thread,
    time::{Duration, Instant},
};

use either::Either::{self, Left, Right};
use glam::{IVec3, Vec3};
use rtrb::RingBuffer;
use tokio::io;

use crate::{
    Chunk, ChunkCoord, ComposableGenerator, MeshReceiver, MeshSender,
    camera::{JumpSeq, PlayerInput, Rotation},
    chunk::ChunkID,
    chunk_rounded,
    config::{ConfigUpdate, TickConfig, WorkerConfig},
    flood_fill::{SphereFiller, chunk_neighbors},
    mesh::MeshUpload,
    meshing::{BitMap2D, BitMap3D},
    mpsc,
    physics::{Aabb, Body, Trajectory, VoxelCollider},
    replay::{EntityEvent, EntityEvents, EntityMap, InputFrame, PlayerEntity, ReplayBuffer},
    worker::{self, Context, Task},
    worker_pool::Threadpool,
    worker_spsc::WorkerSPMC,
};

const MAX_LOD: usize = 16;

pub type TickID = u64;
pub type EntityID = u32;

pub enum Update {
    SpawnPlayer { id: EntityID },
    ConfigUpdate(ConfigUpdate),
    ShutDown,
}

/// A snapshot containing all live entities.
#[derive(Debug)]
pub struct RenderSnapshot {
    pub tick: TickID,
    pub published: Instant,
    pub interval: Duration,
    pub entities: Vec<EntityUpdate>,
}

#[derive(Debug)]
pub struct EntityUpdate {
    pub id: EntityID,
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

pub struct TickCorrection {
    pub tick: TickID,
    pub entities: Vec<CorrectedEntity>,
}

pub struct CorrectedEntity {
    id: EntityID,
    entity: PlayerEntity,
}

pub type InputSnapshot = Vec<EntityInputUpdate>;
pub struct EntityInputUpdate {
    pub id: EntityID,
    pub input: PlayerInput,
}

pub struct TickHandle {
    pub updates_tx: rtrb::Producer<Update>,
    pub position_tx: Option<rtrb::Producer<TickCorrection>>,
    pub input_tx: mpsc::Sender<InputSnapshot>,

    pub mesh_update_rx: Option<MeshReceiver>,
    pub render_snapshot_rx: mpsc::Receiver<RenderSnapshot>,
}

pub struct Filler {
    id: EntityID,
    center: Vec3,
    filler: SphereFiller,
    retry_chunk: Option<ChunkID>,
}

/// Generates chunk generation tasks by fairly distributing time to every players filler.
fn generate_chunks(
    fillers: &mut VecDeque<Filler>,
    full_detail_distance: f32,
    generation_distance: f32,
    mut has_time: impl FnMut() -> bool,
    mut submit: impl FnMut(ChunkID) -> bool,
) {
    while let Some(mut filler) = fillers.pop_front() {
        if !has_time() {
            return;
        }
        let chunk = filler.retry_chunk.take().or_else(|| {
            filler
                .filler
                .advance(filler.center, full_detail_distance, generation_distance)
        });
        if let Some(chunk) = chunk
            && !submit(chunk)
        {
            // Every worker rejected this LOD. Retry here next tick.
            filler.retry_chunk = Some(chunk);
            return;
        }
        if !filler.filler.candidates.is_empty() {
            fillers.push_back(filler);
        }
    }
}

pub type Collider = HashMap<ChunkCoord, BitMap3D>;
pub struct TickThread {
    updates_rx: rtrb::Consumer<Update>,
    config: TickConfig,
    pending_worker_config_update: Option<WorkerConfig>,

    _threadpool: Threadpool<Context>,
    worker_tx: WorkerSPMC,

    players_left_to_spawn: VecDeque<EntityID>,
    fillers: VecDeque<Filler>,

    submitted_chunks: HashSet<ChunkID>,
    chunks: HashMap<ChunkID, Chunk>,
    chunk_rx: mpsc::Receiver<(ChunkID, Chunk)>,

    solid_map: [HashMap<ChunkID, BitMap2D>; 6],
    solid_map_rx: mpsc::Receiver<(ChunkID, Box<[BitMap2D; 6]>)>,

    collider: Collider,
    collider_rx: mpsc::Receiver<(IVec3, Box<[[u32; 32]; 32]>)>,

    replay_buffer: ReplayBuffer,
    position_rx: Option<rtrb::Consumer<TickCorrection>>,
    input_rx: mpsc::Receiver<InputSnapshot>,
    render_snapshot_tx: mpsc::Sender<RenderSnapshot>,

    /// The [`TickID`] of the last completed tick
    tick: TickID,
    last_tps_print: TickID,
    time_window: Instant,
}

impl TickThread {
    fn new(
        config: TickConfig,
        world_generator: ComposableGenerator,
        updates_rx: rtrb::Consumer<Update>,
        mesh_update_tx: Option<MeshSender>,
        position_rx: Option<rtrb::Consumer<TickCorrection>>,
        input_rx: mpsc::Receiver<InputSnapshot>,
        render_snapshot_tx: mpsc::Sender<RenderSnapshot>,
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

            meshes: mesh_update_tx.clone(),
        })?;

        let state = TickThread {
            pending_worker_config_update: None,
            chunks: HashMap::with_capacity(10_000),
            players_left_to_spawn: VecDeque::new(),
            fillers: VecDeque::new(),
            submitted_chunks: HashSet::with_capacity(10_000),
            collider: HashMap::<IVec3, BitMap3D>::with_capacity(10_000),
            replay_buffer: ReplayBuffer::default(),
            solid_map: [
                HashMap::with_capacity(10_000),
                HashMap::with_capacity(10_000),
                HashMap::with_capacity(10_000),
                HashMap::with_capacity(10_000),
                HashMap::with_capacity(10_000),
                HashMap::with_capacity(10_000),
            ],
            tick: 0,
            last_tps_print: 0,
            time_window: Instant::now(),
            updates_rx,
            position_rx,
            input_rx,
            render_snapshot_tx,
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

        // Receive Updates
        for _ in 0..self.updates_rx.slots() {
            let Ok(update) = self.updates_rx.pop() else {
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

        let entity_events = self.try_spawning_players();

        let (entity_updates, [t1, t2]) = self.tick_entities(entity_events, interval);
        // End of observable tick
        self.render_snapshot_tx.push_latest(RenderSnapshot {
            tick: self.tick,
            published: Instant::now(),
            interval,
            entities: entity_updates,
        });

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

        self.fillers = std::mem::take(&mut self.fillers)
            .into_iter()
            .filter_map(|mut filler| {
                let center = chunk_rounded(t2.get(&filler.id)?.body.pos());
                if t1.get(&filler.id).is_none_or(|t1| t1.body.pos() != center) {
                    filler.filler.restart(center);
                    filler.retry_chunk = None;
                }
                Some(filler)
            })
            .collect();
        let generation_budget = interval - interval / 4;
        generate_chunks(
            &mut self.fillers,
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

        // tick measurement
        self.tick += 1;
        let time_elapsed = self.time_window.elapsed().as_secs_f64();
        if let Some(time_per_print) = self.config.print_tps_per
            && time_elapsed >= time_per_print
        {
            println!(
                "tps  {}\tqueued-tasks  {}",
                ((self.tick - self.last_tps_print) as f64 / time_elapsed).round() as usize,
                self.worker_tx.len()
            );
            self.last_tps_print = self.tick;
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

    fn try_spawning_players(&mut self) -> EntityEvents {
        let mut events = EntityEvents::new();
        if self.players_left_to_spawn.is_empty() {
            return events;
        }

        let pos = match spawn_point(self.config.spawn_point, &self.collider) {
            Ok(pos) => pos,
            Err(missing) => {
                // Before the first spawn there is no player flood fill to load terrain.
                submit_chunk(
                    ChunkID::new(0, missing),
                    &mut self.submitted_chunks,
                    &self.solid_map,
                    &mut self.worker_tx,
                );
                return events;
            }
        };
        while let Some(id) = self.players_left_to_spawn.pop_front() {
            events.insert(
                id,
                EntityEvent::Spawn(PlayerEntity {
                    rot: Rotation::new(0.0, 0.0),
                    body: Body::at(pos),
                }),
            );
        }
        events
    }

    fn tick_entities(
        &mut self,
        events: EntityEvents,
        interval: Duration,
    ) -> (Vec<EntityUpdate>, [EntityMap; 2]) {
        // collect inputs
        let current_inputs = self.input_rx.pop().into_iter().flatten();
        let input_frame: InputFrame = current_inputs.map(|e| (e.id, e.input)).collect(); // expects no duplicate inputs
        self.replay_buffer.inputs.push_back(input_frame); // The current tick

        // collect events
        self.replay_buffer.entity_events.push_back(events);

        // collect authoritative position updates
        let mut corrections = vec![];
        if let Some(position_rx) = &mut self.position_rx {
            while let Ok(p) = position_rx.pop() {
                corrections.push(p)
            }
        }
        corrections.sort_by_cached_key(|p| p.tick);

        /* // remove already overridden updates
        let mut overridding_updates: HashSet<EntityID> = HashSet::new();
        let from_latest_onwards = corrections.into_iter().rev();
        from_latest_onwards.for_each(|mut position_update| {
            position_update
                .entities
                .retain(|e| overridding_updates.insert(e.id));
        }); */

        let end_tick = self.tick + 1;
        let start_tick = end_tick - self.replay_buffer.inputs.len() as TickID; // (+1) for the newly collected inputs
        if let Some(first) = corrections.first()
            && start_tick < first.tick
        {
            todo!(
                "too early - no replay possible, reset everything to the point of correction, \
                except when that is already overridden by later updates"
            )
        }

        // write into better form
        let mut ticks: Vec<HashMap<EntityID, PlayerEntity>> = vec![];
        let mut initial_state = std::mem::take(&mut self.replay_buffer.start.owned_entities);
        initial_state.extend(std::mem::take(
            &mut self.replay_buffer.start.foreign_entities,
        ));
        let mut entities = ticks.insert_mut(0, initial_state);
        let mut tick = start_tick;
        for correction in corrections.iter_mut() {
            while correction.tick > tick && tick < end_tick {
                entities = ticks.insert_mut(ticks.len(), HashMap::new());
                tick += 1;
            }
            entities.extend(
                std::mem::take(&mut correction.entities)
                    .into_iter()
                    .map(|c| (c.id, c.entity)),
            );
        }
        // fill up
        for _ in tick..end_tick {
            ticks.push(HashMap::new());
        }
        debug_assert!(ticks.len() >= 2);

        let mut last_jump_seq: Either<&HashMap<EntityID, JumpSeq>, &InputFrame> =
            Left(&self.replay_buffer.start_jump_seq); // Either would be more fitting

        let mut paths: Vec<EntityUpdate> = vec![];
        for i in 0..ticks.len() - 1 {
            // sliding window
            let (t1, t2) = ticks.split_at_mut(i + 1);
            let t1 = &t1[0];
            let t2 = &mut t2[0];

            let inputs = &self.replay_buffer.inputs[i];
            let mut events = self.replay_buffer.entity_events[i].clone();
            for (&id, entity) in t1 {
                if let Some(EntityEvent::Despawn) = events.remove(&id) {
                    continue;
                } else if t2.contains_key(&id) {
                    continue;
                }
                let input = inputs.get(&id).unwrap();
                let jump = last_jump_seq.either(
                    |j| j.get(&id).is_some_and(|js| *js != input.jump_seq),
                    |is| is.get(&id).is_some_and(|i| i.jump_seq != input.jump_seq),
                );

                let mut entity = entity.clone();
                let path = entity.body.tick(
                    interval.as_secs_f32(),
                    &input.camera,
                    input.input_vec,
                    jump,
                    &self.collider,
                    &self.config.camera,
                );
                if i == (end_tick - start_tick - 1) as usize {
                    paths.push(EntityUpdate {
                        id,
                        path,
                        rot_start: entity.rot,
                        rot_end: input.camera.rot,
                    });
                }
                entity.rot = input.camera.rot;
                t2.insert(id, entity);
            }
            for (id, event) in events {
                if let EntityEvent::Spawn(entity) = event {
                    t2.insert(id, entity);
                }
            }
            last_jump_seq = Right(inputs)
        }
        (paths, ticks.last_chunk_mut::<2>().unwrap().clone())
    }
}

/// Returns the validated spawn position or else the chunk missing to complete the search
fn spawn_point(
    default_spawn_point: Vec3,
    collider: &HashMap<IVec3, BitMap3D>,
) -> Result<Vec3, IVec3> {
    let collides = |(min, max): (IVec3, IVec3)| {
        let lo = crate::chunk(min);
        let hi = crate::chunk(max);
        for x in lo.x..=hi.x {
            for y in lo.y..=hi.y {
                for z in lo.z..=hi.z {
                    let chunk = IVec3::new(x, y, z);
                    if !collider.contains_key(&chunk) {
                        return Err(chunk);
                    }
                }
            }
        }
        Ok(collider.volume_collides((min, max)))
    };

    // Move the insert point up out of blocks
    let mut player = Aabb::player(default_spawn_point);
    if collides(player.blocks())? {
        player.move_y(player.min.y.ceil() - player.min.y);
        while collides(player.blocks())? {
            player.move_y(1.0);
        }
        // The last blocking layer is directly beneath the feet.
        return Ok(player.player_pos());
    }

    // Move it onto the floor
    player.move_onto_floor(collides)?;
    Ok(player.player_pos())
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

    let (position_tx, position_rx) = config
        .authoritative
        .not()
        .then(|| RingBuffer::new(8))
        .unzip();
    let (mesh_update_tx, mesh_update_rx) = config
        .generate_meshes
        .then(|| mpsc::new::<(ChunkID, MeshUpload)>(config.mesh_queue_cap))
        .unzip();

    thread::Builder::new()
        .name("tick thread".to_owned())
        .spawn(move || -> Result<(), io::Error> {
            let mut state = TickThread::new(
                config,
                world_generator,
                updates_rx,
                mesh_update_tx,
                position_rx,
                input_rx,
                render_snapshot_tx,
            )?;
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
        position_tx,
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
        assert_eq!(spawn_point(start, &collider), Err(IVec3::Y));
        collider.insert(IVec3::Y, [[0; 32]; 32]);
        let pos = spawn_point(start, &collider).unwrap();
        assert_eq!(Aabb::player(pos).min, Vec3::Y * 32.);
        assert_eq!(spawn_point(start + Vec3::Y * 12., &collider), Ok(pos));
    }

    #[test]
    fn clear_spawn_stays_under_a_low_ceiling() {
        let mut blocks = [[0; 32]; 32];
        blocks[0][0] = u32::MAX;
        blocks[0][4] = u32::MAX;
        let collider = HashMap::from([(IVec3::ZERO, blocks)]);
        let start = Vec3::new(0.5, 3.45, 0.5);
        let pos = spawn_point(start, &collider).unwrap();
        assert_eq!(Aabb::player(pos).min.y, 1.);
    }

    #[test]
    fn spawn_checks_both_sides_of_a_chunk_edge_when_descending() {
        let start = Vec3::new(0., 8., 0.5);
        let mut collider = HashMap::from([(IVec3::ZERO, [[0; 32]; 32])]);
        assert_eq!(spawn_point(start, &collider), Err(IVec3::NEG_X));
        let mut neighbor = [[0; 32]; 32];
        neighbor[31][2] = 1 << 31;
        collider.insert(IVec3::NEG_X, neighbor);
        let pos = spawn_point(start, &collider).unwrap();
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
        let mut entities = HashMap::default();
        let centers = [Vec3::ZERO, Vec3::X * 10., Vec3::Z * 10.];
        let mut positions = HashMap::new();
        for (i, center) in centers.into_iter().enumerate() {
            entities.insert(i as EntityID, test_player(center * 32.));
            positions.insert(i as EntityID, center);
        }
        let mut start = 1;
        let mut chunks = HashSet::new();
        for _ in 0..3 {
            let mut turn = true;
            generate_chunks(
                &positions,
                &mut entities,
                &mut start,
                4.,
                8.,
                || std::mem::take(&mut turn),
                |chunk| {
                    chunks.insert(chunk);
                    true
                },
            );
        }
        assert_eq!(start, 1);
        assert_eq!(
            chunks,
            centers.map(|center| ChunkID::from_pos(center, 0)).into()
        );
    }

    #[test]
    fn blocked_final_retry_survives_another_players_restart() {
        let mut entities = HashMap::default();
        let mut player = test_player(Vec3::ZERO);
        player.filler.candidates.clear();
        let retry = ChunkID::from_pos(Vec3::X, 0);
        player.retry_chunk = Some(retry);
        entities.insert(0, player);
        let mut start = 0;
        entities.insert(1, test_player(Vec3::Z * 320.));
        let positions = HashMap::from([(start, Vec3::ZERO)]);
        let mut attempts = Vec::new();
        generate_chunks(
            &positions,
            &mut entities,
            &mut start,
            4.,
            1.,
            || true,
            |chunk| {
                attempts.push(chunk);
                chunk != retry
            },
        );
        assert_eq!(attempts, [retry]);
        assert_eq!(entities[&start].retry_chunk, Some(retry));

        attempts.clear();
        generate_chunks(
            &positions,
            &mut entities,
            &mut start,
            4.,
            1.,
            || true,
            |chunk| {
                attempts.push(chunk);
                true
            },
        );
        assert!(attempts.starts_with(&[retry, ChunkID::from_pos(Vec3::Z * 10., 0)]));
        assert_eq!(entities[&start].retry_chunk, None);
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
