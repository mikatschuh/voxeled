use std::{
    fs,
    path::{Path, PathBuf},
    sync::mpsc::{self, Receiver},
    time::{Duration, Instant},
};

use notify::{Event, EventKind, RecommendedWatcher, RecursiveMode, Watcher};
use voxine::{config::ConfigUpdate, tick::Update};

use crate::{
    FrameThread,
    config::{BootConfig, ConfigFile, LiveConfig},
    gpu::ShaderSettings,
};

const QUIET_PERIOD: Duration = Duration::from_millis(100);

pub struct HotReload {
    _watcher: RecommendedWatcher,
    events: Receiver<notify::Result<Event>>,
    paths: ReloadPaths,
}

struct ReloadPaths {
    config: PathBuf,
    shader: PathBuf,
    config_deadline: Option<Instant>,
    shader_deadline: Option<Instant>,
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct ReloadRequests {
    pub config: bool,
    pub shader: bool,
}

impl HotReload {
    pub fn new(root: &Path) -> notify::Result<Self> {
        let paths = ReloadPaths::new(root);
        let (tx, events) = mpsc::channel();
        let mut watcher = RecommendedWatcher::new(tx, notify::Config::default())?;
        watcher.watch(root, RecursiveMode::NonRecursive)?;
        watcher.watch(&paths.shader, RecursiveMode::Recursive)?;
        Ok(Self {
            _watcher: watcher,
            events,
            paths,
        })
    }

    pub fn config_path(&self) -> &Path {
        &self.paths.config
    }

    pub fn poll(&mut self, now: Instant) -> ReloadRequests {
        for event in self.events.try_iter() {
            match event {
                Ok(event) => self.paths.record(&event, now),
                Err(error) => log::warn!("Hot reload watcher: {error}"),
            }
        }
        self.paths.take_ready(now)
    }
}

impl ReloadPaths {
    fn new(root: &Path) -> Self {
        Self {
            config: root.join("config.toml"),
            shader: root.join("shader"),
            config_deadline: None,
            shader_deadline: None,
        }
    }

    fn record(&mut self, event: &Event, now: Instant) {
        if matches!(event.kind, EventKind::Access(_)) {
            return;
        }

        for path in &event.paths {
            if path == &self.config {
                self.config_deadline = Some(now + QUIET_PERIOD);
            }
            if path.starts_with(&self.shader) {
                self.shader_deadline = Some(now + QUIET_PERIOD);
            }
        }
    }

    fn take_ready(&mut self, now: Instant) -> ReloadRequests {
        fn take_due(deadline: &mut Option<Instant>, now: Instant) -> bool {
            if deadline.is_some_and(|deadline| deadline <= now) {
                *deadline = None;
                return true;
            }
            false
        }

        ReloadRequests {
            config: take_due(&mut self.config_deadline, now),
            shader: take_due(&mut self.shader_deadline, now),
        }
    }
}

impl FrameThread<'_> {
    pub(crate) fn poll_hot_reload(&mut self) {
        let requests = self.hot_reload.poll(Instant::now());

        let old_shader_settings = ShaderSettings::from(&self.config);
        if requests.config {
            let path = self.hot_reload.config_path();
            match fs::read(path) {
                Ok(data) => {
                    let hash = blake3::hash(&data);
                    if hash != self.config_hash {
                        self.config_hash = hash;
                        match ConfigFile::parse(&data) {
                            Ok(new_config) => {
                                let old_boot_config = BootConfig::from(&self.config);
                                let new_boot_config = BootConfig::from(&new_config);
                                if old_boot_config != new_boot_config {
                                    log::warn!(
                                        "Applied changes to the config which can only be applied on restart!"
                                    )
                                }

                                self.pending_config_update = Some(new_config);
                            }
                            Err(error) => {
                                log::error!("Could not reload {}: {error}", path.display())
                            }
                        }
                    }
                }
                Err(error) => log::error!("Could not reload {}: {error}", path.display()),
            }
        }

        let reloaded = self.try_update_config_success();

        let settings = ShaderSettings::from(&self.config);
        if requests.shader || reloaded && settings != old_shader_settings {
            match pollster::block_on(self.gpu.reload_shader(settings)) {
                Ok(()) => log::info!("Reloaded shaders"),
                Err(error) => log::warn!("Reloading shaders: {error}"),
            }
        }
    }

    pub fn try_update_config_success(&mut self) -> bool {
        if let Some(pending) = &self.pending_config_update {
            let live_config = LiveConfig::from(pending);
            let update = Update::ConfigUpdate(ConfigUpdate::from(&live_config));
            if self.tick_handle.updates_tx.push(update).is_ok() {
                self.config.update(live_config);
                self.gpu.set_present_mode(self.config.vsync.into());
                self.gpu.set_print_perf(self.config.print_perf);
                self.pending_config_update = None;
                log::info!("Reloaded config.toml");
                return true;
            }
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use notify::event::{AccessKind, ModifyKind, RenameMode};

    use super::*;

    #[test]
    fn ignores_access_and_unrelated_paths() {
        let root = Path::new("/project");
        let mut paths = ReloadPaths::new(root);
        let now = Instant::now();

        paths.record(
            &Event::new(EventKind::Access(AccessKind::Read)).add_path(root.join("config.toml")),
            now,
        );
        paths.record(
            &Event::new(EventKind::Any).add_path(root.join("shaders/other.wgsl")),
            now,
        );

        assert_eq!(
            paths.take_ready(now + QUIET_PERIOD),
            ReloadRequests::default()
        );
    }

    #[test]
    fn coalesces_bursts_without_delaying_the_other_target() {
        let root = Path::new("/project");
        let mut paths = ReloadPaths::new(root);
        let now = Instant::now();
        let delay = Duration::from_millis(50);
        let replacement = Event::new(EventKind::Modify(ModifyKind::Name(RenameMode::Both)))
            .add_path(root.join("config.tmp"))
            .add_path(root.join("config.toml"));
        let shader_edit =
            Event::new(EventKind::Any).add_path(root.join("shader/helpers/edit.wgsl"));

        paths.record(&replacement, now);
        paths.record(&shader_edit, now);
        paths.record(&shader_edit, now + delay);

        assert_eq!(paths.take_ready(now + delay), ReloadRequests::default());
        assert_eq!(
            paths.take_ready(now + QUIET_PERIOD),
            ReloadRequests {
                config: true,
                shader: false
            },
        );
        assert_eq!(
            paths.take_ready(now + QUIET_PERIOD + delay),
            ReloadRequests {
                config: false,
                shader: true
            },
        );
        assert_eq!(
            paths.take_ready(now + QUIET_PERIOD + delay),
            ReloadRequests::default()
        );

        paths.record(&replacement, now);
        paths.record(&shader_edit, now);
        assert_eq!(
            paths.take_ready(now + QUIET_PERIOD),
            ReloadRequests {
                config: true,
                shader: true
            },
        );
    }
}
