use std::{
    path::{Path, PathBuf},
    sync::mpsc::{self, Receiver},
    time::{Duration, Instant},
};

use notify::{Event, EventKind, RecommendedWatcher, RecursiveMode, Watcher};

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
