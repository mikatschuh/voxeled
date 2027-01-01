use std::time::Instant;

use glam::{DVec3, Vec2, Vec3};
use input::InputEvents;
use winit::{dpi::PhysicalSize, event::Event, event_loop::EventLoopWindowTarget, window::Window};

use crate::{
    config::{Config, ConfigFile, WindowMode},
    event_loop::{EventHandler, build_window, make_window, set_cursor_captured},
    gpu::{PlayerSprite, projection::View},
    hot_reload::HotReload,
    sprite::{Playback, sample_sprites},
};
use voxine::{
    ComposableGenerator, DeltaTime, Gen3D, Noise,
    camera::{PlayerCamera, PlayerInput},
    config::TickConfig,
    frustum::Frustum,
    tick::{EntityID, EntityInputUpdate, Update},
};

mod config;
#[allow(dead_code)]
mod error;
mod event_loop;
mod gpu;
mod hot_reload;
mod sprite;
mod timing;

fn main() {
    env_logger::Builder::from_env(
        env_logger::Env::default().default_filter_or("warn,client=info,voxine=info"),
    )
    .init();
    make_window::<FrameThread>();
}

struct FrameThread<'a> {
    delta_time: DeltaTime,
    gpu: gpu::Gpu<'a>,

    tick_handle: voxine::tick::TickHandle,

    /// Data surrounding the player or alternatively if the spawn command has to be retried
    player: Result<Player, bool>,
    sprites: Vec<PlayerSprite>,

    config: Config,
    hot_reload: HotReload,
    config_hash: blake3::Hash,
    pending_config_update: Option<Config>,

    input_events: InputEvents,
    frames_drawn: usize,
    timing: Option<timing::Timing>,
    change_mesh: bool,
    paused: bool,
}

const LOCAL_PLAYER_ID: EntityID = 0;
#[derive(Debug)]
struct Player {
    camera: PlayerCamera,
    jump_seq: u64,
    playback: Playback,

    camera_detatched: bool,
}

impl EventHandler for FrameThread<'static> {
    fn new(target: &EventLoopWindowTarget<()>) -> (&'static Window, Self) {
        let root = std::env::current_dir().expect("working directory");
        let hot_reload = HotReload::new(&root).expect("start hot reload watcher");
        let (config, config_hash) =
            ConfigFile::load(hot_reload.config_path()).expect("load startup config");
        let window = build_window(target, config.window_mode);

        let delta_time = DeltaTime::new();
        let input_event_filter = InputEvents::new().expect("input event filter");

        let seed: u64 = 0x21b9_cabc_bf21_272e; // 0x6bfb_9999_77f4_cd52;
        println!("world seed: {:16x}", seed);

        let world_gen = ComposableGenerator::dirt(seed >> 31)
            * ComposableGenerator::gen_3d(
                Gen3D {
                    noise: Noise::new(seed as u32),
                    octaves: 1,
                    scale: DVec3::splat(70.),
                    predicate: Box::new(|x: f64| x * (1. - (-x / 0.3).exp()) < 0.6),
                },
                voxine::VoxelTypes::Air,
            ) /*
               * ComposableGenerator::gen_2d(
                   voxine::Gen2D {
                       invert: true,
                       noise: Noise::new((seed ^ 0x19_af_2b_7c_e8_9a_7d_d3) as u32),
                       octaves: 13,
                       base_height: -1000.,
                       scale: DVec3::new(10_000., 15., 10_000.),
                   },
                   voxine::VoxelTypes::Air,
               ), * ComposableGenerator::gen_3d(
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
                  ) */;
        let mut tick_handle =
            voxine::tick::tick_thread(TickConfig::from(&config), world_gen).unwrap();
        let retry_spawning = tick_handle
            .updates_tx
            .push(Update::SpawnPlayer {
                id: LOCAL_PLAYER_ID,
            })
            .is_err();
        let state = Self {
            player: Err(retry_spawning),
            sprites: Vec::new(),

            tick_handle,
            gpu: pollster::block_on(gpu::Gpu::connect_to(window, &config)),

            hot_reload,
            config_hash,
            pending_config_update: None,

            input_events: input_event_filter,
            frames_drawn: 0,
            timing: std::env::var_os("VOX_TIMING").map(|_| timing::Timing::default()),
            change_mesh: true,
            paused: false,
            delta_time,
            config,
        };
        (window, state)
    }

    fn paused(&self) -> bool {
        self.paused
    }

    fn window_settings(&self) -> (WindowMode, bool) {
        (self.config.window_mode, self.config.capture_display)
    }

    fn handle_event(&mut self, event: &Event<()>, own_window_id: winit::window::WindowId) {
        if let Some(timing) = &mut self.timing
            && let Event::DeviceEvent {
                event: winit::event::DeviceEvent::MouseMotion { delta },
                ..
            } = event
        {
            timing.mouse_motion(*delta);
        }
        self.input_events.process_winit_event(event, own_window_id);
    }

    fn draw_frame(
        &mut self,
        window: &Window,
        focused: bool,
        control_flow: &EventLoopWindowTarget<()>,
    ) {
        self.delta_time.update();
        let delta_seconds = self.delta_time.get_seconds() as f32;

        self.poll_hot_reload();

        // Update meshes
        if let Some(mesh_update_rx) = &mut self.tick_handle.mesh_update_rx
            && self.change_mesh
        {
            self.gpu
                .update_mesh(mesh_update_rx, self.config.gpu_mesh_upload_time);
        }

        let input_frame = self.input_events.start_frame(delta_seconds, focused);
        let input_map = input_frame.input_map();

        if input_map.pause && focused {
            self.paused = !self.paused;
            set_cursor_captured(window, !self.paused);
        }

        let player = 'blk: {
            match &mut self.player {
                Ok(p) => p,
                Err(retry) => {
                    if *retry {
                        if self
                            .tick_handle
                            .updates_tx
                            .push(Update::SpawnPlayer {
                                id: LOCAL_PLAYER_ID,
                            })
                            .is_ok()
                        {
                            *retry = false;
                        }
                    } else if let Ok(latest) = self.tick_handle.render_snapshot_rx.pop()
                        && let Some(local) =
                            latest.entities.first().filter(|e| e.id == LOCAL_PLAYER_ID)
                    {
                        self.player = Ok(Player {
                            camera: PlayerCamera::new(
                                voxine::camera::Rotation::new(
                                    local.rot_end.yaw,
                                    local.rot_end.pitch,
                                ),
                                true,
                                &self.config.camera,
                            ),
                            camera_detatched: false,
                            jump_seq: 0,
                            playback: Playback::new(latest),
                        });
                        break 'blk self.player.as_mut().unwrap();
                    }
                    drop(input_frame);
                    self.draw_loading_screen(control_flow);
                    return;
                }
            }
        };
        let accept_input = !self.paused && focused;
        let (input_vec, print_status) = if accept_input {
            if input_map.free_cam {
                player.camera.toggle_free_cam();
            }
            if input_map.toggle_remesh {
                self.change_mesh = !self.change_mesh;
            }
            if input_map.toggle_impl {
                player.camera_detatched = !player.camera_detatched;
            }

            let scroll = input_frame.scroll_f32(self.config.gamepad_scrolling_multiplier)
                * self.config.camera.input_acc_change_sensitivity;
            let turn =
                input_frame.turn(self.config.stick_multiplier) * self.config.camera.sensitivity;

            if turn != Vec2::ZERO {
                player.camera.rot.rotate(Vec2::new(turn.x, -turn.y));
            }
            if scroll != 0. {
                player.camera.update_input_acc(
                    scroll,
                    self.config.camera.default_input_acc
                        / self.config.camera.max_input_acc_multiple,
                    self.config.camera.default_input_acc
                        * self.config.camera.max_input_acc_multiple,
                );
            }
            if input_map.jump && !player.camera.free_cam() {
                player.jump_seq = player.jump_seq.wrapping_add(1);
            }

            let input_vec = if player.camera.free_cam() {
                input_frame.clamped_3d_input()
            } else {
                let movement = input_frame.clamped_2d_input();
                Vec3::new(movement.x, 0., movement.y)
            };
            (input_vec, input_map.status)
        } else {
            (Vec3::ZERO, false)
        };

        // Publish Player Input
        self.tick_handle
            .input_tx
            .push_latest(vec![EntityInputUpdate {
                id: LOCAL_PLAYER_ID,
                input: PlayerInput {
                    camera: player.camera,
                    input_vec,
                    jump_seq: player.jump_seq,
                },
            }]);
        let latest = self.tick_handle.render_snapshot_rx.pop().ok();
        let now = Instant::now();
        let (snapshot, alpha) = player.playback.sample(now, latest);
        let camera = &player.camera;
        let pos = sample_sprites(
            snapshot,
            alpha,
            &mut self.sprites,
            player.camera_detatched.then_some(camera),
        )
        .expect("Player can't despawn");
        if let Some(timing) = &mut self.timing {
            timing.record(now, snapshot, alpha, pos, camera, self.gpu.focal_pixels());
        }
        if print_status {
            let fps = if delta_seconds <= 0.0 {
                0.0
            } else {
                delta_seconds.recip()
            };
            let speed = snapshot
                .entities
                .iter()
                .find(|e| e.id == LOCAL_PLAYER_ID)
                .expect("Player can't despawn")
                .path
                .avg_velocity(&snapshot.interval);
            println!("FPS: {fps}\tpos: {pos:?}\tvel: {:+12.5} kmh", speed * 3.6);
        }

        if !player.camera_detatched {
            self.gpu
                .update_view(View::new(pos, camera.rot.dir, camera.rot.up));
        }
        let frustum = Frustum {
            cam_pos: pos / 32.,
            direction: camera.rot.dir,
            fov: self.config.fov,
            aspect_ratio: self.gpu.aspect_ratio(),
            max_distance: self.config.render_distance / 32.,
            full_detail_range: self.config.full_detail_distance / 32.,
        };

        self.gpu
            .draw(gpu::Frame::World(frustum, &self.sprites), control_flow);

        self.frames_drawn += 1;
    }

    fn reconfigure(&mut self) {
        self.gpu.reconfigure();
    }

    fn window_focus_changed(&mut self, window: &Window, focused: bool) {
        set_cursor_captured(window, focused && !self.paused);
        if !focused {
            self.paused = true;
            self.input_events.clear_input();
        }
    }

    fn resize_window(&mut self, new_size: PhysicalSize<u32>) {
        self.gpu.resize(new_size);
    }
}

impl FrameThread<'_> {
    fn draw_loading_screen(&mut self, control_flow: &EventLoopWindowTarget<()>) {
        self.gpu.draw(gpu::Frame::Loading, control_flow);
        self.frames_drawn += 1;
    }
}

impl Drop for FrameThread<'_> {
    fn drop(&mut self) {
        self.tick_handle.updates_tx.push(Update::ShutDown).unwrap();
    }
}
