use std::{fs, path::Path};

use glam::{Vec2, Vec3};
use serde::{Deserialize, Serialize};
use voxine::{camera::CameraConfig, config::TickConfig};

#[derive(Deserialize, Serialize, Clone, Copy, Debug, Default, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum WindowMode {
    Windowed,
    Fullscreen,
    #[default]
    Desktop,
}

#[derive(Deserialize, Serialize, Clone, Copy, Debug)]
#[serde(rename_all = "lowercase")]
pub enum Vsync {
    On,
    Off,
}

impl From<Vsync> for wgpu::PresentMode {
    fn from(vsync: Vsync) -> Self {
        match vsync {
            Vsync::On => Self::AutoVsync,
            Vsync::Off => Self::AutoNoVsync,
        }
    }
}

#[derive(Deserialize, Serialize, Clone, Debug)]
#[serde(rename_all = "kebab-case")]
pub struct ConfigFile {
    pub full_detail_distance: f32,
    pub full_detail_generation_distance: f32,
    pub task_cancelation_lod_threshold: voxine::Lod,
    pub render_distance: f32,
    pub max_chunks: usize,

    pub print_tps: bool,
    pub print_tps_per: Option<f64>,
    pub target_tps: f64,
    pub max_replay: usize,

    pub camera: CameraConfig,

    #[serde(default)]
    pub window_mode: WindowMode,
    #[serde(default)]
    pub capture_display: bool,
    pub vsync: Vsync,
    pub print_perf: bool,
    pub gpu_mesh_upload_time: f64,
    pub gamepad_scrolling_multiplier: f32,
    pub gui_scale: u32,
    pub stick_multiplier: [f32; 2],

    pub spawn_point: [f32; 3],
    pub fov: f32,
    pub near_plane: f32,

    pub worker_count: usize,

    pub task_queue_cap: usize,
    pub worker_config_queue_cap: usize,
    pub discarded_tasks_queue_cap: usize,
    pub mesh_queue_cap: usize,
    pub chunk_queue_cap: usize,
    pub collider_queue_cap: usize,
    pub solid_map_queue_cap: usize,
}

pub struct Config {
    pub full_detail_distance: f32,
    pub full_detail_generation_distance: f32,
    pub task_cancelation_lod_threshold: voxine::Lod,
    pub render_distance: f32,

    pub print_tps_per: Option<f64>,
    pub target_tps: f64,
    pub max_replay: usize,

    pub camera: CameraConfig,
    pub window_mode: WindowMode,
    pub capture_display: bool,
    pub vsync: Vsync,
    pub print_perf: bool,
    pub gpu_mesh_upload_time: f64,
    pub gamepad_scrolling_multiplier: f32,
    pub gui_scale: u32,
    pub stick_multiplier: Vec2,

    pub spawn_point: Vec3,
    pub fov: f32,
    pub near_plane: f32,

    pub worker_count: usize,

    pub task_queue_cap: usize,
    pub worker_config_queue_cap: usize,
    pub discarded_tasks_queue_cap: usize,
    pub mesh_queue_cap: usize,
    pub chunk_queue_cap: usize,
    pub collider_queue_cap: usize,
    pub solid_map_queue_cap: usize,
}

#[derive(PartialEq)]
pub struct BootConfig {
    pub fov: f32,
    pub near_plane: f32,

    pub worker_count: usize,

    pub task_queue_cap: usize,
    pub worker_config_queue_cap: usize,
    pub discarded_tasks_queue_cap: usize,
    pub mesh_queue_cap: usize,
    pub chunk_queue_cap: usize,
    pub collider_queue_cap: usize,
    pub solid_map_queue_cap: usize,
}

pub struct LiveConfig {
    pub window_mode: WindowMode,
    pub capture_display: bool,
    pub full_detail_distance: f32,
    pub full_detail_generation_distance: f32,
    pub task_cancelation_lod_threshold: voxine::Lod,
    pub render_distance: f32,

    pub print_tps_per: Option<f64>,
    pub target_tps: f64,

    pub camera: CameraConfig,
    pub vsync: Vsync,
    pub print_perf: bool,
    pub gpu_mesh_upload_time: f64,
    pub gamepad_scrolling_multiplier: f32,
    pub gui_scale: u32,
    pub stick_multiplier: Vec2,
}

#[derive(Debug)]
pub struct Error {
    msg: String,
}

impl From<Error> for voxine::error::ConfigError {
    fn from(value: Error) -> Self {
        voxine::error::ConfigError::Logic { msg: value.msg }
    }
}

impl ConfigFile {
    pub fn parse(data: &[u8]) -> voxine::error::ConfigResult<Config> {
        let config: Self = toml::from_str(std::str::from_utf8(data)?)?;
        Ok(config.check()?)
    }

    pub fn load(path: &Path) -> voxine::error::ConfigResult<(Config, blake3::Hash)> {
        let data = fs::read(path)?;
        Ok((Self::parse(&data)?, blake3::hash(&data)))
    }

    fn check(self) -> Result<Config, Error> {
        if !self.render_distance.is_finite() {
            return Err(Error {
                msg: "render-distance must be finite".to_string(),
            });
        }

        if self.gui_scale == 0 {
            return Err(Error {
                msg: "gui-scale must be positive".into(),
            });
        }

        Ok(Config {
            full_detail_distance: self.full_detail_distance,
            full_detail_generation_distance: self.full_detail_generation_distance,
            task_cancelation_lod_threshold: self.task_cancelation_lod_threshold,

            render_distance: self.render_distance,

            print_tps_per: if self.print_tps {
                match self.print_tps_per {
                    Some(print_tps_per) => Some(print_tps_per),
                    None => {
                        return Err(Error {
                            msg: "print-tps is activated but not print-tps-per".to_string(),
                        });
                    }
                }
            } else {
                None
            },
            target_tps: self.target_tps,
            max_replay: self.max_replay,

            camera: self.camera,
            window_mode: self.window_mode,
            capture_display: self.capture_display,
            vsync: self.vsync,
            print_perf: self.print_perf,
            gpu_mesh_upload_time: self.gpu_mesh_upload_time,
            gui_scale: self.gui_scale,
            stick_multiplier: self.stick_multiplier.into(),
            gamepad_scrolling_multiplier: self.gamepad_scrolling_multiplier,

            spawn_point: self.spawn_point.into(),
            fov: self.fov,
            near_plane: self.near_plane,

            worker_count: self.worker_count.min(num_cpus::get()),

            task_queue_cap: self.task_queue_cap,
            worker_config_queue_cap: self.worker_config_queue_cap,
            discarded_tasks_queue_cap: self.discarded_tasks_queue_cap,
            mesh_queue_cap: self.mesh_queue_cap,
            chunk_queue_cap: self.chunk_queue_cap,
            collider_queue_cap: self.collider_queue_cap,
            solid_map_queue_cap: self.solid_map_queue_cap,
        })
    }
}

impl From<&Config> for BootConfig {
    fn from(value: &Config) -> Self {
        BootConfig {
            fov: value.fov,
            near_plane: value.near_plane,

            worker_count: value.worker_count,

            task_queue_cap: value.task_queue_cap,
            worker_config_queue_cap: value.worker_config_queue_cap,
            discarded_tasks_queue_cap: value.discarded_tasks_queue_cap,
            mesh_queue_cap: value.mesh_queue_cap,
            chunk_queue_cap: value.chunk_queue_cap,
            collider_queue_cap: value.collider_queue_cap,
            solid_map_queue_cap: value.solid_map_queue_cap,
        }
    }
}

impl From<&Config> for LiveConfig {
    fn from(value: &Config) -> Self {
        LiveConfig {
            window_mode: value.window_mode,
            capture_display: value.capture_display,
            full_detail_distance: value.full_detail_distance,
            full_detail_generation_distance: value.full_detail_generation_distance,
            task_cancelation_lod_threshold: value.task_cancelation_lod_threshold,
            render_distance: value.render_distance,

            print_tps_per: value.print_tps_per,
            target_tps: value.target_tps,

            camera: value.camera.clone(),
            vsync: value.vsync,
            print_perf: value.print_perf,
            gpu_mesh_upload_time: value.gpu_mesh_upload_time,
            gamepad_scrolling_multiplier: value.gamepad_scrolling_multiplier,
            gui_scale: value.gui_scale,
            stick_multiplier: value.stick_multiplier,
        }
    }
}

impl From<&Config> for TickConfig {
    fn from(value: &Config) -> Self {
        Self {
            full_detail_distance: value.full_detail_generation_distance / 32.,
            task_cancelation_lod_threshold: value.task_cancelation_lod_threshold,
            total_generation_distance: value.render_distance / 32.,

            print_tps_per: value.print_tps_per,
            target_tps: value.target_tps,
            spawn_point: value.spawn_point,
            camera: value.camera.clone(),
            max_replay: value.max_replay,

            worker_count: value.worker_count,

            task_queue_cap: value.task_queue_cap,
            worker_config_queue_cap: value.worker_config_queue_cap,
            discarded_tasks_queue_cap: value.discarded_tasks_queue_cap,
            mesh_queue_cap: value.mesh_queue_cap,
            chunk_queue_cap: value.chunk_queue_cap,
            collider_queue_cap: value.collider_queue_cap,
            solid_map_queue_cap: value.solid_map_queue_cap,

            generate_meshes: true,
            authoritative: false,
        }
    }
}

impl From<&LiveConfig> for voxine::config::ConfigUpdate {
    fn from(value: &LiveConfig) -> Self {
        Self {
            full_detail_distance: value.full_detail_generation_distance / 32.,
            task_cancelation_lod_threshold: value.task_cancelation_lod_threshold,
            total_generation_distance: value.render_distance / 32.,
            print_tps_per: value.print_tps_per,
            target_tps: value.target_tps,
            camera: value.camera.clone(),
        }
    }
}

impl Config {
    pub fn update(&mut self, update: LiveConfig) {
        let LiveConfig {
            window_mode,
            capture_display,
            full_detail_distance,
            full_detail_generation_distance,
            task_cancelation_lod_threshold,
            render_distance,
            print_tps_per,
            target_tps,
            camera,
            vsync,
            print_perf,
            gpu_mesh_upload_time,
            gui_scale,
            stick_multiplier,
            gamepad_scrolling_multiplier,
        } = update;

        self.full_detail_distance = full_detail_distance;
        self.full_detail_generation_distance = full_detail_generation_distance;
        self.task_cancelation_lod_threshold = task_cancelation_lod_threshold;
        self.render_distance = render_distance;
        self.print_tps_per = print_tps_per;
        self.target_tps = target_tps;
        self.camera = camera;
        self.window_mode = window_mode;
        self.capture_display = capture_display;
        self.vsync = vsync;
        self.print_perf = print_perf;
        self.gpu_mesh_upload_time = gpu_mesh_upload_time;
        self.gui_scale = gui_scale;
        self.stick_multiplier = stick_multiplier;
        self.gamepad_scrolling_multiplier = gamepad_scrolling_multiplier;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn window_mode_changes_without_restart() {
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../config.toml");
        let mut file: ConfigFile = toml::from_str(&fs::read_to_string(path).unwrap()).unwrap();
        let mut current = file.clone().check().unwrap();
        let startup = BootConfig::from(&current);
        for mode in [
            WindowMode::Fullscreen,
            WindowMode::Desktop,
            WindowMode::Windowed,
        ] {
            for capture in [false, true] {
                file.capture_display = capture;
                file.window_mode = mode;
                let next = file.clone().check().unwrap();
                assert!(startup == BootConfig::from(&next));
                current.update(LiveConfig::from(&next));
                assert_eq!(current.window_mode, mode);
                assert_eq!(current.capture_display, capture);
            }
        }
    }
}
