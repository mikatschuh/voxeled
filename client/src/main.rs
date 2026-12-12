use std::{fs, time::Instant};

use glam::{DVec3, Vec2, Vec3};
use input::InputEvents;
use winit::{dpi::PhysicalSize, event::Event, event_loop::EventLoopWindowTarget};

use crate::{
    config::{Config, ConfigFile, LiveConfig, send_pending_config},
    event_loop::{EventHandler, make_window},
    gpu::{ShaderSettings, projection::View, window::Window},
    hot_reload::HotReload,
};
use voxine::{
    ComposableGenerator, DeltaTimeMeter, Frustum, Gen3D, Noise, cam_controller::CamController,
    config::EngineConfig, physics::Aabb,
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

    make_window::<State>();
}

struct State<'a> {
    delta_time: DeltaTimeMeter,

    gpu: gpu::Gpu<'a>,

    engine_channel: voxine::RenderThreadChannels,
    config: Config,

    hot_reload: HotReload,
    config_hash: blake3::Hash,
    pending_config: Option<LiveConfig>,

    input_events: InputEvents,
    frames_drawn: usize,
    change_mesh: bool,
    toggle_impl: bool,
    paused: bool,
}

impl EventHandler<'static> for State<'static> {
    fn new(window: &'static winit::window::Window) -> Self {
        let root = std::env::current_dir().expect("working directory");
        let hot_reload = HotReload::new(&root).expect("start hot reload watcher");
        let (config, config_hash) =
            ConfigFile::load(hot_reload.config_path()).expect("load startup config");

        let delta_time = DeltaTimeMeter::new();
        let input_event_filter = InputEvents::new().expect("input event filter");
        input_event_filter.set_mouse_wheel_active(window.has_focus());

        let seed: u64 = 0x21b9_cabc_bf21_272e; // 0x6bfb_9999_77f4_cd52;
        println!("world seed: {:16x}", seed);

        Self {
            engine_channel: voxine::engine_thread(
                EngineConfig::from(&config),
                CamController::new(
                    Vec3::from_array(config.starting_pos),
                    0.,
                    0.,
                    true,
                    &config.camera,
                    delta_time.reader(),
                ),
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
                            octaves: 8,
                            scale: DVec3::splat(1000.),
                            predicate: Box::new(|x: f64| x * (1. - (-x / 0.1).exp()) < 0.6),
                        },
                        voxine::VoxelTypes::Air,
                    ), /* * ComposableGenerator::gen_3d(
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
                       )*/
            )
            .unwrap(),
            gpu: pollster::block_on(gpu::Gpu::connect_to(
                window,
                wgpu::PresentMode::AutoVsync,
                &config,
            )),

            hot_reload,
            config_hash,
            pending_config: None,

            input_events: input_event_filter,
            frames_drawn: 0,
            change_mesh: true,
            toggle_impl: true,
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
        let delta_seconds = self.delta_time.reader().get_f32();

        self.poll_hot_reload();
        self.input_events.poll_gamepad(window.focused());

        let input_map = self.input_events.input_map();

        if input_map.pause && window.focused() {
            self.paused = !self.paused;
            self.input_events.set_mouse_wheel_active(!self.paused);
            window.set_cursor_captured(window.focused() && !self.paused);
        }
        let frustum = {
            let mut camera = self.engine_channel.player.write();

            if !self.paused && window.focused() {
                if input_map.free_cam {
                    camera.toggle_free_cam();
                }
                if input_map.remesh {
                    self.change_mesh = !self.change_mesh;
                }
                if input_map.toggle_impl {
                    self.toggle_impl = !self.toggle_impl;
                }

                let scroll =
                    self.input_events.scroll(3.) * self.config.camera.acc_change_sensitivity;
                let turn = self.input_events.turn(delta_seconds, Vec2::splat(1200.0))
                    * self.config.camera.sensitivity;

                if turn != Vec2::ZERO {
                    camera.rotate(Vec2::new(turn.x, -turn.y));
                }
                if scroll != 0. {
                    camera.update_speed(scroll, &self.config.camera);
                }

                let prev_cam_pos = camera.pos();
                let dt = camera.delta_time();
                if dt.is_finite() && dt > 0.0 {
                    let voxels = self.engine_channel.voxel_collider.read();
                    if camera.free_cam() {
                        camera.add_input(self.input_events.clamped_3d_input(), 1.);
                    } else {
                        let input_vector = self.input_events.clamped_2d_input();
                        let input_vector = Vec3::new(input_vector.x, 0., input_vector.y);

                        if Aabb::player(camera.pos()).is_on_ground(&*voxels) {
                            camera.add_input(input_vector, 1.);
                            if input_map.jump {
                                camera.jump(self.config.camera.jump_impulse);
                            }
                        } else {
                            camera.add_input(input_vector, 0.1);
                            camera.apply_gravity(self.config.camera.gravity);
                        }
                    }
                    camera.advance_pos(&*voxels, &self.config.camera);
                }

                if input_map.status {
                    let dt = camera.delta_time();
                    let fps = if dt.is_finite() && dt > 0.0 {
                        1.0 / dt
                    } else {
                        0.0
                    };
                    let vel_kmh = if dt.is_finite() && dt > 0.0 {
                        (camera.pos() - prev_cam_pos).length() / dt / 3.6
                    } else {
                        0.0
                    };
                    println!(
                        "FPS: {}\tpos: [{}]\tvel: {:+12.5} kmh",
                        fps,
                        camera
                            .pos()
                            .to_array()
                            .map(|n| format!("{:+10.3}", n))
                            .into_iter()
                            .reduce(|acc, s| acc + ", " + &s)
                            .unwrap(),
                        vel_kmh
                    );
                }

                self.gpu.update_view(View::new(
                    camera.pos(),
                    camera.dir(),
                    if camera.up().signum().y >= 0. {
                        Vec3::Y
                    } else {
                        Vec3::NEG_Y
                    },
                ));
            }
            Frustum {
                cam_pos: camera.pos() / 32.,
                direction: camera.dir(),
                fov: self.config.fov,
                aspect_ratio: window.aspect_ratio,
                max_chunks: self.config.max_chunks,
                max_distance: self.config.render_distance / 32.,
                full_detail_range: self.config.full_detail_distance / 32.,
            }
        };

        if self.change_mesh {
            self.gpu.update_mesh(
                &mut self.engine_channel.mesh_updates,
                self.config.gpu_mesh_upload_time,
            );
        }

        self.gpu.draw(frustum, control_flow);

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
            self.input_events.clear_input();
        }
    }

    fn resize_window(&mut self, new_size: PhysicalSize<u32>) {
        self.gpu.resize(new_size);
    }
}

impl State<'_> {
    fn poll_hot_reload(&mut self) {
        let requests = self.hot_reload.poll(Instant::now());

        if requests.config {
            let path = self.hot_reload.config_path();
            match fs::read(path) {
                Ok(data) => {
                    let hash = blake3::hash(&data);
                    if hash != self.config_hash {
                        self.config_hash = hash;
                        match ConfigFile::parse(&data) {
                            Ok(config) => self.pending_config = Some(LiveConfig::from(&config)),
                            Err(error) => log::warn!("Reloading {}: {error}", path.display()),
                        }
                    }
                }
                Err(error) => log::warn!("Reloading {}: {error}", path.display()),
            }
        }

        let previous_settings = ShaderSettings::from(&self.config);
        if let Some(update) =
            send_pending_config(&mut self.pending_config, &mut self.engine_channel.updates)
        {
            self.config.update(update);
            log::info!("Reloaded config.toml");
        }

        let settings = ShaderSettings::from(&self.config);
        if requests.shader || settings != previous_settings {
            match pollster::block_on(self.gpu.reload_shader(settings)) {
                Ok(()) => log::info!("Reloaded shaders"),
                Err(error) => log::warn!("Reloading shaders: {error}"),
            }
        }
    }
}

impl Drop for State<'_> {
    fn drop(&mut self) {
        self.engine_channel
            .updates
            .push(voxine::Update::ShutDown)
            .unwrap();
    }
}
