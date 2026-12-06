use std::{fs, path::Path};

use serde::{Deserialize, Serialize};
use voxine::{cam_controller::CameraConfig, config::EngineConfig};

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

    pub camera: CameraConfig,
    pub gpu_mesh_upload_time: f64,

    pub starting_pos: [f32; 3],
    pub fov: f32,
    pub near_plane: f32,

    pub worker_count: usize,

    pub task_queue_cap: usize,
    pub engine_worker_config_queue_cap: usize,
    pub discarded_tasks_queue_cap: usize,
    pub mesh_queue_cap: usize,
    pub chunk_queue_cap: usize,
    pub collider_queue_cap: usize,
    pub solid_map_queue_cap: usize,
}

#[derive(Clone)]
pub struct LiveConfig {
    pub full_detail_distance: f32,
    pub full_detail_generation_distance: f32,
    pub task_cancelation_lod_threshold: voxine::Lod,
    pub render_distance: f32,
    pub max_chunks: usize,

    pub print_tps_per: Option<f64>,
    pub target_tps: f64,

    pub camera: CameraConfig,
    pub gpu_mesh_upload_time: f64,
}

pub struct Config {
    pub full_detail_distance: f32,
    pub full_detail_generation_distance: f32,
    pub task_cancelation_lod_threshold: voxine::Lod,
    pub render_distance: f32,
    pub max_chunks: usize,

    pub print_tps_per: Option<f64>,
    pub target_tps: f64,

    pub camera: CameraConfig,
    pub gpu_mesh_upload_time: f64,

    pub starting_pos: [f32; 3],
    pub fov: f32,
    pub near_plane: f32,

    pub worker_count: usize,

    pub task_queue_cap: usize,
    pub engine_worker_config_queue_cap: usize,
    pub discarded_tasks_queue_cap: usize,
    pub mesh_queue_cap: usize,
    pub chunk_queue_cap: usize,
    pub collider_queue_cap: usize,
    pub solid_map_queue_cap: usize,
}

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
        let ConfigFile {
            full_detail_distance,
            full_detail_generation_distance,
            task_cancelation_lod_threshold,
            render_distance,
            max_chunks,
            print_tps,
            print_tps_per,
            target_tps,
            camera,
            gpu_mesh_upload_time,
            starting_pos,
            fov,
            near_plane,
            worker_count,
            task_queue_cap,
            engine_worker_config_queue_cap,
            discarded_tasks_queue_cap,
            mesh_queue_cap,
            chunk_queue_cap,
            collider_queue_cap,
            solid_map_queue_cap,
        } = self;

        if !render_distance.is_finite() {
            return Err(Error {
                msg: "render-distance must be finite".to_string(),
            });
        }

        Ok(Config {
            full_detail_distance,
            full_detail_generation_distance,
            task_cancelation_lod_threshold,

            render_distance,

            max_chunks,

            print_tps_per: if print_tps {
                match print_tps_per {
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
            target_tps,

            camera,
            gpu_mesh_upload_time,
            starting_pos,
            fov,
            near_plane,

            worker_count: worker_count.min(num_cpus::get()),

            task_queue_cap,
            engine_worker_config_queue_cap,
            discarded_tasks_queue_cap,
            mesh_queue_cap,
            chunk_queue_cap,
            collider_queue_cap,
            solid_map_queue_cap,
        })
    }
}

impl From<&Config> for LiveConfig {
    fn from(value: &Config) -> Self {
        Self {
            full_detail_distance: value.full_detail_distance,
            full_detail_generation_distance: value.full_detail_generation_distance,
            task_cancelation_lod_threshold: value.task_cancelation_lod_threshold,
            render_distance: value.render_distance,
            max_chunks: value.max_chunks,

            print_tps_per: value.print_tps_per,
            target_tps: value.target_tps,

            camera: value.camera.clone(),
            gpu_mesh_upload_time: value.gpu_mesh_upload_time,
        }
    }
}

impl From<&Config> for EngineConfig {
    fn from(value: &Config) -> Self {
        Self {
            full_detail_distance: value.full_detail_generation_distance / 32.,
            task_cancelation_lod_threshold: value.task_cancelation_lod_threshold,
            total_generation_distance: value.render_distance / 32.,
            max_chunks: value.max_chunks,

            print_tps_per: value.print_tps_per,
            target_tps: value.target_tps,

            worker_count: value.worker_count,

            task_queue_cap: value.task_queue_cap,
            engine_worker_config_queue_cap: value.engine_worker_config_queue_cap,
            discarded_tasks_queue_cap: value.discarded_tasks_queue_cap,
            mesh_queue_cap: value.mesh_queue_cap,
            chunk_queue_cap: value.chunk_queue_cap,
            collider_queue_cap: value.collider_queue_cap,
            solid_map_queue_cap: value.solid_map_queue_cap,
        }
    }
}

impl From<&LiveConfig> for voxine::config::ConfigUpdate {
    fn from(value: &LiveConfig) -> Self {
        Self {
            full_detail_distance: value.full_detail_generation_distance / 32.,
            task_cancelation_lod_threshold: value.task_cancelation_lod_threshold,
            total_generation_distance: value.render_distance / 32.,
            max_chunks: value.max_chunks,
            print_tps_per: value.print_tps_per,
            target_tps: value.target_tps,
        }
    }
}

impl Config {
    pub fn update(&mut self, update: LiveConfig) {
        let LiveConfig {
            full_detail_distance,
            full_detail_generation_distance,
            task_cancelation_lod_threshold,
            render_distance,
            max_chunks,
            print_tps_per,
            target_tps,
            camera,
            gpu_mesh_upload_time,
        } = update;

        self.full_detail_distance = full_detail_distance;
        self.full_detail_generation_distance = full_detail_generation_distance;
        self.task_cancelation_lod_threshold = task_cancelation_lod_threshold;
        self.render_distance = render_distance;
        self.max_chunks = max_chunks;
        self.print_tps_per = print_tps_per;
        self.target_tps = target_tps;
        self.camera = camera;
        self.gpu_mesh_upload_time = gpu_mesh_upload_time;
    }
}

pub fn send_pending_config(
    pending: &mut Option<LiveConfig>,
    updates: &mut rtrb::Producer<voxine::Update>,
) -> Option<LiveConfig> {
    let update = pending.as_ref()?.into();
    updates.push(voxine::Update::ConfigUpdate { update }).ok()?;
    pending.take()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn retries_pending_config_when_engine_queue_is_full() {
        let (mut updates, mut receiver) = rtrb::RingBuffer::new(1);
        assert!(updates.push(voxine::Update::ShutDown).is_ok());

        let data = include_bytes!("../../config.toml");
        let mut pending: Option<LiveConfig> = Some((&ConfigFile::parse(data).unwrap()).into());
        let target_tps = pending.as_ref().unwrap().target_tps;

        assert!(send_pending_config(&mut pending, &mut updates).is_none());
        assert!(pending.is_some());
        assert!(matches!(receiver.pop(), Ok(voxine::Update::ShutDown)));

        let applied = send_pending_config(&mut pending, &mut updates).unwrap();
        assert_eq!(applied.target_tps, target_tps);
        assert!(pending.is_none());
        assert!(matches!(
            receiver.pop(),
            Ok(voxine::Update::ConfigUpdate { update }) if update.target_tps == target_tps
        ));
    }
}
