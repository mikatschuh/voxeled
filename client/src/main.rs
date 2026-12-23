use std::{
    collections::HashMap,
    time::{Duration, Instant},
};

use glam::{DVec3, Vec2, Vec3};
use input::InputEvents;
use winit::{dpi::PhysicalSize, event::Event, event_loop::EventLoopWindowTarget};

use crate::{
    config::{Config, ConfigFile},
    event_loop::{EventHandler, make_window},
    gpu::{PlayerSprite, projection::View, window::Window},
    hot_reload::HotReload,
};
use voxine::{
    ComposableGenerator, DeltaTime, EntityUpdate, Gen3D, Noise, PlayerEntity,
    camera::{CameraController, PlayerInput},
    config::TickConfig,
    physics::{Body, Trajectory},
};

mod config;
#[allow(dead_code)]
mod error;
mod event_loop;
mod gpu;
mod hot_reload;
#[allow(unused)]
mod playground;

fn main() {
    env_logger::init(); // this logs error messages
    make_window::<FrameThread>();
}

struct FrameThread<'a> {
    delta_time: DeltaTime,
    gpu: gpu::Gpu<'a>,

    tick_handle: voxine::TickHandle,
    camera: CameraController,
    jump_seq: u64,
    /// Entity IDs to indexes into the sprites
    entity_ids: HashMap<usize, usize>,
    snapshot: Option<Snapshot>,
    sprites: Vec<PlayerSprite>,

    config: Config,
    hot_reload: HotReload,
    config_hash: blake3::Hash,
    pending_config_update: Option<Config>,

    input_events: InputEvents,
    frames_drawn: usize,
    change_mesh: bool,
    camera_detatched: bool,
    paused: bool,
}

struct Snapshot {
    published: Instant,
    interval: Duration,
    paths: Vec<Trajectory>,
}

impl EventHandler<'static> for FrameThread<'static> {
    fn new(window: &'static winit::window::Window) -> Self {
        let root = std::env::current_dir().expect("working directory");
        let hot_reload = HotReload::new(&root).expect("start hot reload watcher");
        let (config, config_hash) =
            ConfigFile::load(hot_reload.config_path()).expect("load startup config");

        let delta_time = DeltaTime::new();
        let input_event_filter = InputEvents::new().expect("input event filter");
        input_event_filter.set_mouse_wheel_active(window.has_focus());

        let seed: u64 = 0x21b9_cabc_bf21_272e; // 0x6bfb_9999_77f4_cd52;
        println!("world seed: {:16x}", seed);

        let pos = Vec3::ZERO;
        let camera = CameraController::new(0., 0., true, &config.camera);
        let jump_seq = 0;
        Self {
            camera,
            jump_seq,
            entity_ids: HashMap::from([(0, 0)]),
            snapshot: None,
            sprites: vec![gpu::PlayerSprite {
                pos,
                facing: camera.horizontal_dir(),
                look: camera.dir(),
                up: camera.up(),
            }],

            tick_handle: voxine::tick_thread(
                TickConfig::from(&config),
                PlayerEntity {
                    inputs: PlayerInput {
                        camera,
                        input_vector: Vec3::ZERO,
                        jump_seq,
                    },
                    body: Body::at(pos),
                },
                ComposableGenerator::dirt(seed >> 31)
                    /* * ComposableGenerator::gen_2d(
                        voxine::Gen2D {
                            invert: true,
                            noise: Noise::new((seed ^ 0x19_af_2b_7c_e8_9a_7d_d3) as u32),
                            octaves: 13,
                            base_height: -1.,
                            scale: DVec3::new(10_000., 15., 10_000.),
                        },
                        voxine::VoxelTypes::Air,
                    )*/
                    * ComposableGenerator::gen_3d(
                        Gen3D {
                            noise: Noise::new(seed as u32),
                            octaves: 1,
                            scale: DVec3::splat(70.),
                            predicate: Box::new(|x: f64| x * (1. - (-x / 0.3).exp()) < 0.6),
                        },
                        voxine::VoxelTypes::Air,
                    ), /* * ComposableGenerator::gen_2d(
                           voxine::Gen2D {
                               invert: false,
                               noise: Noise::new((seed ^ 0x19_af_2b_7c_e8_9a_7d_d3) as u32),
                               octaves: 13,
                               base_height: -1000.,
                               scale: DVec3::new(10_000., 15., 10_000.),
                           },
                           voxine::VoxelTypes::Stone,
                       ) * ComposableGenerator::gen_3d(
                              Gen3D {
                                  noise: Noise::new(seed as u32),
                                  octaves: 3,
                                  scale: DVec3::splat(100.),
                                  predicate: Box::new(|x: f64| {
                                      let value = x.powf(5.);
                                      value >= 0.5 || value.is_nan()
                                  }),
                              },
                              voxine::VoxelTypes::Air,
                          ) */
            )
            .unwrap(),
            gpu: pollster::block_on(gpu::Gpu::connect_to(window, &config)),

            hot_reload,
            config_hash,
            pending_config_update: None,

            input_events: input_event_filter,
            frames_drawn: 0,
            change_mesh: true,
            camera_detatched: false,
            paused: false,
            delta_time,
            config,
        }
    }

    fn handle_event(&mut self, event: &Event<()>, own_window_id: winit::window::WindowId) {
        self.input_events.process_winit_event(event, own_window_id);
    }

    fn draw_frame(
        &mut self,
        window: &mut Window<'static>,
        control_flow: &EventLoopWindowTarget<()>,
    ) {
        self.delta_time.update();
        let delta_seconds = self.delta_time.get_seconds() as f32;

        self.poll_hot_reload();
        self.input_events.poll_gamepad(window.focused());

        let input_map = self.input_events.input_map();

        if input_map.pause && window.focused() {
            self.paused = !self.paused;
            self.input_events.set_mouse_wheel_active(!self.paused);
            window.set_cursor_captured(window.focused() && !self.paused);
        }

        let camera = &mut self.camera;
        let accept_input = !self.paused && window.focused();

        let (movement, print_status) = if accept_input {
            if input_map.free_cam {
                camera.toggle_free_cam();
            }
            if input_map.remesh {
                self.change_mesh = !self.change_mesh;
            }
            if input_map.toggle_impl {
                self.camera_detatched = !self.camera_detatched;
            }

            let scroll = self
                .input_events
                .scroll(self.config.gamepad_scrolling_multiplier)
                * self.config.camera.input_acc_change_sensitivity;
            let turn = self
                .input_events
                .turn(delta_seconds, self.config.stick_multiplier)
                * self.config.camera.sensitivity;

            if turn != Vec2::ZERO {
                camera.rotate(Vec2::new(turn.x, -turn.y));
            }
            if scroll != 0. {
                camera.update_input_acc(
                    scroll,
                    self.config.camera.default_input_acc
                        / self.config.camera.max_input_acc_multiple,
                    self.config.camera.default_input_acc
                        * self.config.camera.max_input_acc_multiple,
                );
            }
            if input_map.jump && !camera.free_cam() {
                self.jump_seq = self.jump_seq.wrapping_add(1);
            }

            let movement = if camera.free_cam() {
                self.input_events.clamped_3d_input()
            } else {
                let movement = self.input_events.clamped_2d_input();
                Vec3::new(movement.x, 0., movement.y)
            };
            (movement, input_map.status)
        } else {
            (Vec3::ZERO, false)
        };
        self.tick_handle
            .input_tx
            .push_latest(self.player_input(movement));
        if let Ok(latest) = self.tick_handle.render_snapshot_rx.pop() {
            let mut snapshot = Snapshot {
                published: latest.published,
                interval: latest.interval,
                paths: vec![],
            };
            for (i, EntityUpdate { id, path }) in latest.entities.into_iter().enumerate() {
                if let Some(index) = self.entity_ids.get_mut(&id) {
                    snapshot.paths.push(path);
                    *index = i;
                } else {
                    todo!();
                }
            }
            self.snapshot = Some(latest);
        }
        for entity in self.snapshot {}

        let now = std::time::Instant::now();
        let pos = self
            .snapshot
            .as_ref()
            .map_or(self.config.starting_pos, |s| s.sample(now));
        let camera = &self.camera;
        if print_status {
            let fps = if delta_seconds <= 0.0 {
                0.0
            } else {
                delta_seconds.recip()
            };
            let speed = self.snapshot.as_ref().map_or(0.0, |snapshot| {
                snapshot
                    .paths
                    .avg_velocity(snapshot.paths, &snapshot.interval)
            });
            println!("FPS: {fps}\tpos: {pos:?}\tvel: {:+12.5} kmh", speed * 3.6);
        }
        if !self.camera_detatched {
            self.gpu
                .update_view(View::new(pos, camera.dir(), camera.up()));
        }
        let frustum = Frustum {
            cam_pos: pos / 32.,
            direction: camera.dir(),
            fov: self.config.fov,
            aspect_ratio: window.aspect_ratio,
            max_chunks: self.config.max_chunks,
            max_distance: self.config.render_distance / 32.,
            full_detail_range: self.config.full_detail_distance / 32.,
        };

        if self.change_mesh {
            self.gpu.update_mesh(
                &mut self.tick_handle.mesh_update_rx,
                self.config.gpu_mesh_upload_time,
            );
        }

        let sprite = self.camera_detatched.then(|| gpu::PlayerSprite {
            pos,
            facing: camera.horizontal_dir(),
            look: camera.dir(),
            up: camera.up(),
        });
        self.gpu.draw(frustum, sprite.as_slice(), control_flow);

        self.input_events.end_frame();
        self.frames_drawn += 1;
    }

    fn reconfigure(&mut self) {
        self.gpu.reconfigure();
    }

    fn window_focus_changed(&mut self, window: &Window<'static>) {
        self.input_events
            .set_mouse_wheel_active(window.focused() && !self.paused);
        window.set_cursor_captured(window.focused() && !self.paused);
        if !window.focused() {
            self.paused = true;
            self.tick_handle
                .input_tx
                .push_latest(self.player_input(Vec3::ZERO));
            self.input_events.clear_input();
        }
    }

    fn resize_window(&mut self, new_size: PhysicalSize<u32>) {
        self.gpu.resize(new_size);
    }
}

impl FrameThread<'static> {
    fn player_input(&self, movement: Vec3) -> PlayerInput {
        PlayerInput {
            camera: self.camera,
            input_vector: movement,
            jump_seq: self.jump_seq,
        }
    }
}

impl Drop for FrameThread<'_> {
    fn drop(&mut self) {
        self.tick_handle
            .updates_tx
            .push(voxine::Update::ShutDown)
            .unwrap();
    }
}
