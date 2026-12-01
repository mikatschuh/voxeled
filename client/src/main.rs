use glam::{Vec2, Vec3};
use input::InputEventCollector;
use winit::{dpi::PhysicalSize, event::Event, event_loop::EventLoopWindowTarget};

use crate::{
    config::{Config, LiveConfig},
    event_loop::make_window,
    gpu::{projection::View, window::Window},
};
use voxine::{
    ComposableGenerator, DeltaTimeMeter, Frustum, Gen2D, Gen3D, Noise,
    cam_controller::CamController, physics::Aabb,
};

mod config;
#[allow(dead_code)]
mod error;
mod event_loop;
mod gpu;
#[allow(unused)]
mod playground;

const RENDER_DISTANCE: f32 = 200. / 32.;
const GRAVITY: f32 = 9.81;
const WALK_JUMP_SPEED: f32 = 5000.;

fn main() {
    env_logger::init(); // this logs error messages

    make_window::<EventHandler>();
}

struct EventHandler<'a> {
    delta_time: DeltaTimeMeter,

    gpu: gpu::Gpu<'a>,

    engine_channel: voxine::RenderThreadChannels,
    config: Config,
    config_updates: rtrb::Consumer<LiveConfig>,

    input_event_filter: InputEventCollector,
    frames_drawn: usize,
    change_mesh: bool,
    toggle_impl: bool,
    paused: bool,
}

impl event_loop::EventHandler<'static> for EventHandler<'static> {
    fn new(window: &'static winit::window::Window) -> Self {
        let (config, config_updates) = voxine::config_loader::config_thread::<
            config::ConfigFile,
            config::Config,
            LiveConfig,
            config::Error,
        >("config.toml".into())
        .expect("config");

        let delta_time = DeltaTimeMeter::new();

        let seed: u64 = 0x6b_fb_99_99_77_f4_cd_52; //random::get_random(0, u64::MAX);
        println!("world seed: {:16x}", seed);

        Self {
            engine_channel: voxine::engine_thread(
                config.clone().engine_config(),
                CamController::new(
                    Vec3::from_array(config.starting_pos),
                    0.,
                    0.,
                    true,
                    delta_time.reader(),
                    config.camera.clone(),
                ),
                ComposableGenerator::dirt(seed >> 31)
                    * ComposableGenerator::gen_2d(
                        Gen2D {
                            invert: true,
                            noise: Noise::new((seed ^ 0x19_af_2b_7c_e8_9a_7d_d3) as u32),
                            octaves: 13,
                            base_height: -1.,
                            x_scale: 5000.,
                            y_scale: 15.,
                            z_scale: 5000.,
                        },
                        voxine::VoxelTypes::Air,
                    )
                    * ComposableGenerator::gen_3d(
                        Gen3D {
                            noise: Noise::new(seed as u32),
                            octaves: 8,
                            x_scale: 100.,
                            y_scale: 100.,
                            z_scale: 100.,
                            exponent: 3.,
                            threshold: 0.2,
                        },
                        voxine::VoxelTypes::Air,
                    ),
            )
            .unwrap(),
            gpu: pollster::block_on(gpu::Gpu::connect_to(
                window,
                wgpu::PresentMode::AutoVsync,
                &config,
            )),

            input_event_filter: input::InputEventCollector::new().expect("input event filter"),
            frames_drawn: 0,
            change_mesh: true,
            toggle_impl: true,
            paused: false,
            delta_time,
            config,
            config_updates,
        }
    }

    fn handle_input_event(&mut self, event: &Event<()>, own_window_id: winit::window::WindowId) {
        self.input_event_filter
            .process_input_event(event, own_window_id);
    }

    fn poll_gamepad(&mut self, focused: bool) {
        self.input_event_filter.poll_gamepad(focused);
    }

    fn generate_frame(
        &mut self,
        window: &mut Window<'static>,
        control_flow: &EventLoopWindowTarget<()>,
    ) {
        self.delta_time.update();

        let camera_config = if let Ok(config_update) = self.config_updates.pop() {
            self.config.update(config_update.clone());
            let camera = config_update.camera.clone();
            self.engine_channel
                .updates
                .push(voxine::Update::ConfigUpdate {
                    update: config_update.engine_config_update(),
                })
                .expect("update");
            Some(camera)
        } else {
            None
        };

        let delta_seconds = self.delta_time.reader().get_f32();
        let (vectors, input_map) = self.input_event_filter.get(delta_seconds);

        if input_map.pause && window.focused() {
            self.paused = !self.paused;
            window.set_cursor_captured(window.focused() && !self.paused);
        }
        if input_map.remesh {
            self.change_mesh = !self.change_mesh;
        }
        if input_map.toggle_impl {
            self.toggle_impl = !self.toggle_impl;
        }

        let frustum = {
            let mut camera = self.engine_channel.player.write();
            if let Some(camera_config) = camera_config {
                camera.update_config(camera_config)
            }

            if !self.paused && window.focused() {
                let prev_cam_pos = camera.pos();

                if input_map.free_cam {
                    // camera.toggle_free_cam();
                }

                if vectors.turning_vector != Vec2::ZERO {
                    camera.rotate_around_angle(vectors.turning_vector.x, -vectors.turning_vector.y);
                }

                if vectors.scrolling != 0 {
                    camera.update_speed(vectors.scrolling);
                }

                let free_cam = camera.free_cam();
                let on_ground = false; // !free_cam && collision::is_on_ground(server, camera.pos());

                camera.add_input(vectors.movement_vector);
                if !free_cam {
                    camera.add_acc(Vec3::new(0.0, GRAVITY, 0.0));
                    if input_map.jump && on_ground {
                        camera.add_acc(Vec3::new(0.0, -WALK_JUMP_SPEED, 0.0));
                    }
                }

                let dt = camera.delta_time();
                if dt.is_finite() && dt > 0.0 {
                    let voxels = self.engine_channel.voxel_collider.read();
                    camera.advance_pos(|start, end| {
                        let mut aabb = Aabb::player(start);
                        aabb.sweepy_collision(&*voxels, end - start, 0.01);
                        aabb.player_pos()
                    });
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

        self.input_event_filter.end_frame();
        self.frames_drawn += 1;
    }

    fn reconfigure(&mut self) {
        self.gpu.reconfigure();
    }

    fn window_focus_changed(&mut self, window: &Window<'static>) {
        window.set_cursor_captured(window.focused() && !self.paused);
        if !window.focused() {
            self.input_event_filter.clear_keyboard_input();
        }
    }

    fn resize_window(&mut self, new_size: PhysicalSize<u32>) {
        self.gpu.resize(new_size);
    }
}

impl Drop for EventHandler<'_> {
    fn drop(&mut self) {
        self.engine_channel
            .updates
            .push(voxine::Update::ShutDown)
            .unwrap()
    }
}
