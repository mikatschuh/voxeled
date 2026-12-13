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
    config::{ConfigUpdate, EngineConfig, WorkerConfig},
    flood_fill::{SphereGeneratorAllocations, chunk_neighbors},
    mesh::MeshUpload,
    meshing::{BitMap2D, BitMap3D},
    mpsc,
    physics::{TCBody, Trajectory},
    worker::{self, Task},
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

pub struct RenderThreadChannels {
    pub updates: rtrb::Producer<Update>,
    pub inputs: mpsc::Sender<PlayerInput>,
    pub trajectories: mpsc::Receiver<PlayerSnapshot>,
    pub mesh_updates: MeshReceiver,
}

pub fn engine_thread(
    mut config: EngineConfig,
    start: Vec3,
    world_generator: ComposableGenerator,
) -> Result<RenderThreadChannels, io::Error> {
    // render thread interface
    let (updates, mut updates_recv) = RingBuffer::new(16);

    let (inputs, input_rx) = mpsc::new::<PlayerInput>(1);
    let (trajectory_tx, trajectories) = mpsc::new(1);

    let (mesh_updates_tx, mesh_updates_rx) =
        mpsc::new::<(ChunkID, MeshUpload)>(config.mesh_queue_cap);

    thread::Builder::new()
        .name("engine thread".to_owned())
        .spawn(move || -> Result<(), io::Error> {
            let mut player = TCBody::new(start);
            let worker_pos = Arc::new(RwLock::new(start));
            let mut collider = HashMap::<ChunkID, BitMap3D>::new();
            let mut input = None;
            let mut last_jump = 0;
            let worker_count = num_cpus::get()
                .saturating_sub(2)
                .min(config.worker_count)
                .max(1); // minus main + engine thread

            let mut working_class = WorkerSPMC::new();

            let (chunk_tx, chunk_submission_queue) =
                mpsc::new::<(ChunkID, Chunk)>(config.chunk_queue_cap);

            let mut submitted_chunks: HashSet<ChunkID> = HashSet::with_capacity(10_000);
            let (discarded_tasks_tx, discarded_tasks_queue) =
                mpsc::new(config.discarded_tasks_queue_cap);

            let (collider_tx, collider_submission_queue) = mpsc::new(config.collider_queue_cap);

            let (solid_maps_tx, solid_map_queue) =
                mpsc::new::<(ChunkID, Box<[BitMap2D; 6]>)>(config.solid_map_queue_cap);

            let threadpool = Threadpool::new(worker_count, |_| worker::Context {
                config: WorkerConfig::from(&config),
                config_queue: working_class.add_config_queue(config.engine_worker_config_queue_cap),

                task_queues: working_class.add_task_queues(config.task_queue_cap, MAX_LOD),
                player_pos: worker_pos.clone(),

                world_generator: world_generator.clone(),

                canceled_tasks: discarded_tasks_tx.clone(),

                chunk_tx: chunk_tx.clone(),
                collider_tx: collider_tx.clone(),
                solid_map_tx: solid_maps_tx.clone(),

                meshes: mesh_updates_tx.clone(),
            })?;

            let mut generation = SphereGeneratorAllocations::default(config.max_chunks);
            let mut players_last_pos = None;
            let mut chunks_left = 0;
            let mut retry_chunk = None;
            let mut pending_worker_config = None;

            let mut chunks: HashMap<ChunkID, Chunk> = HashMap::with_capacity(10_000);

            let mut solid_maps: [HashMap<ChunkID, BitMap2D>; 6] = [
                HashMap::with_capacity(10_000),
                HashMap::with_capacity(10_000),
                HashMap::with_capacity(10_000),
                HashMap::with_capacity(10_000),
                HashMap::with_capacity(10_000),
                HashMap::with_capacity(10_000),
            ];
            print_info!("setup complete");

            let mut time_window = Instant::now();
            let mut tick_count = 0_usize;
            'tick_loop: loop {
                let tick_start = Instant::now();

                // update configs
                for _ in 0..updates_recv.slots() {
                    let Ok(update) = updates_recv.pop() else {
                        break;
                    };
                    use Update::*;
                    match update {
                        ConfigUpdate { update } => {
                            if config.full_detail_distance != update.full_detail_distance
                                || config.total_generation_distance
                                    != update.total_generation_distance
                                || config.max_chunks != update.max_chunks
                                || config.task_cancelation_lod_threshold
                                    != update.task_cancelation_lod_threshold
                            {
                                players_last_pos = None;
                            }
                            let new_worker_config = WorkerConfig::from(&update);
                            if new_worker_config != WorkerConfig::from(&config) {
                                pending_worker_config = Some(new_worker_config);
                            }
                            config.update(update);
                        }
                        ShutDown => break 'tick_loop,
                    }
                }

                let interval = tick_interval(config.target_tps);
                // Install collision data before movement, without draining
                // an unbounded worker backlog on the critical path.
                for _ in 0..256 {
                    if tick_start.elapsed() >= interval / 8 {
                        break;
                    }
                    let Ok((chunk, map)) = collider_submission_queue.pop() else {
                        break;
                    };
                    collider.insert(chunk, *map);
                }

                if let Ok(latest) = input_rx.pop() {
                    input = Some(latest);
                }
                if let Some(controls) = &input {
                    let jump = controls.jump_count != last_jump;
                    last_jump = controls.jump_count;
                    // Exactly one simulation interval, even after an overrun.
                    let path = controls.tick(
                        &mut player,
                        interval.as_secs_f32(),
                        jump,
                        &collider,
                        &config.camera,
                    );
                    *worker_pos.write() = player.pos();
                    trajectory_tx.push_latest(PlayerSnapshot {
                        path,
                        published: Instant::now(),
                        interval,
                    });
                }

                if let Some(update) = &pending_worker_config
                    && working_class.try_submit_config(update)
                {
                    pending_worker_config = None;
                }

                // Give each output queue a turn before revisiting any of them.
                for _ in 0..512 {
                    if tick_start.elapsed() >= interval / 3 {
                        break;
                    }
                    let mut received = false;
                    if let Ok(chunk) = discarded_tasks_queue.pop() {
                        submitted_chunks.remove(&chunk);
                        received = true;
                    }
                    if let Ok((id, chunk)) = chunk_submission_queue.pop() {
                        chunks.insert(id, chunk);
                        received = true;
                    }
                    if let Ok((chunk, maps)) = solid_map_queue.pop() {
                        for (dst, map) in solid_maps.iter_mut().zip(*maps) {
                            dst.insert(chunk, map);
                        }
                        received = true;
                    }
                    if !received {
                        break;
                    }
                }

                let center = (player.pos() / 32.).round();
                if Some(center) != players_last_pos {
                    players_last_pos = Some(center);
                    generation.restart(center);
                    chunks_left = config.max_chunks;
                    retry_chunk = None;
                }

                // Resume the flood fill next tick, including any full worker queue.
                for _ in 0..4096 {
                    if chunks_left == 0 || tick_start.elapsed() >= interval - interval / 4 {
                        break;
                    }
                    let chunk = if let Some(chunk) = retry_chunk.take() {
                        chunk
                    } else {
                        if generation.candidates.is_empty() {
                            break;
                        }
                        let Some(chunk) = generation.advance(
                            center,
                            config.full_detail_distance,
                            config.total_generation_distance,
                        ) else {
                            continue;
                        };
                        chunk
                    };
                    if !submitted_chunks.contains(&chunk) {
                        let neighbors = chunk_neighbors(chunk);
                        let task = Task::GenerateChunkAndMesh {
                            chunk,
                            neighbors: Box::new(std::array::from_fn(|axis| {
                                solid_maps[axis]
                                    .get(&neighbors[axis])
                                    .copied()
                                    .unwrap_or_default()
                            })),
                        };
                        if !working_class.try_submit_task(chunk, task) {
                            retry_chunk = Some(chunk);
                            break;
                        }
                        submitted_chunks.insert(chunk);
                    }
                    chunks_left -= 1;
                }

                // tick measurement
                tick_count += 1;
                let time_elapsed = time_window.elapsed().as_secs_f64();
                if let Some(time_per_print) = config.print_tps_per
                    && time_elapsed >= time_per_print
                {
                    print_info!(
                        "tps  {}\tqueued-tasks  {}",
                        (tick_count as f64 / time_elapsed).round() as usize,
                        working_class.len()
                    );
                    tick_count = 0;
                    time_window = Instant::now();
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
            }
            print_info!("SHUTDOWN");

            drop(threadpool);
            Ok(())
        })?;

    Ok(RenderThreadChannels {
        updates,
        inputs,
        trajectories,
        mesh_updates: mesh_updates_rx,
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
