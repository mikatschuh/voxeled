use glam::{Vec2, Vec3};
use std::time::{Duration, Instant};
use voxine::{RenderSnapshot, camera::PlayerCamera};

#[derive(Default)]
pub struct Timing {
    pose: Option<(Vec3, Vec3)>,
    events: usize,
    mouse: Vec2,
    previous: Option<(Instant, usize, Instant, Duration)>,
    frames: Vec<f64>,
    publications: Vec<f64>,
    errors: Vec<f64>,
    skipped: usize,
    clamped: usize,
    elapsed: Duration,
}

impl Timing {
    pub fn mouse_motion(&mut self, delta: (f64, f64)) {
        if let Some((last, ..)) = self.previous {
            println!(
                "mouse {} {} {}",
                last.elapsed().as_secs_f64() * 1000.,
                delta.0,
                delta.1
            );
        }
        self.events += 1;
        self.mouse += Vec2::new(delta.0 as f32, delta.1 as f32);
    }

    pub fn record(
        &mut self,
        now: Instant,
        snapshot: &RenderSnapshot,
        pos: Vec3,
        camera: &PlayerCamera,
        focal: f32,
    ) {
        let mouse = std::mem::take(&mut self.mouse);
        let events = std::mem::take(&mut self.events);
        let dir = camera.rot.dir;
        let previous_pose = self.pose.replace((pos, dir));
        let RenderSnapshot {
            tick,
            published,
            interval,
            ..
        } = *snapshot;
        let age = now.duration_since(published);
        let Some((last, prev_tick, prev_published, prev_interval)) =
            self.previous.replace((now, tick, published, interval))
        else {
            return;
        };
        if interval != prev_interval {
            return;
        }
        let dt = now - last;
        let ticks = tick - prev_tick;
        if ticks == 1 {
            self.publications
                .push((published - prev_published).as_secs_f64() * 1000.);
        }
        self.skipped += ticks.saturating_sub(1);
        self.clamped += usize::from(age >= interval);
        // Compare progress along the sampled trajectories to wall time, including
        // partial ticks on both ends and any snapshots the renderer missed.
        let advance = interval.as_secs_f64() * ticks as f64 + age.min(interval).as_secs_f64()
            - (last - prev_published).min(interval).as_secs_f64();
        self.errors.push((advance - dt.as_secs_f64()) * 1000.);
        if let Some((old_pos, old_dir)) = previous_pose {
            let right = dir.cross(camera.rot.up).normalize();
            let up = right.cross(dir);
            let project = |v: Vec3| Vec2::new(v.dot(right), -v.dot(up)) * focal / v.dot(dir);
            let step = pos - old_pos;
            // Reproject a static point 10 world units down the previous center ray.
            let rotation = project(old_dir);
            let total = project(old_dir * 10. - step);
            println!(
                "motion {} {} {} {} {} {} {} {} {} {} {} {} {} {}",
                dt.as_secs_f64() * 1000.,
                events,
                mouse.x,
                mouse.y,
                step.length(),
                step.dot(right),
                step.dot(up),
                step.dot(dir),
                rotation.x,
                rotation.y,
                total.x,
                total.y,
                self.errors.last().unwrap(),
                focal
            );
        }
        self.frames.push(dt.as_secs_f64() * 1000.);
        self.elapsed += dt;
        if self.elapsed >= Duration::from_secs(2) {
            let count = self.frames.len();
            let slow = self.errors.iter().filter(|&&e| e < -1.).count();
            let fast = self.errors.iter().filter(|&&e| e > 1.).count();
            println!(
                "timing {count} frames, ms [min/median/p95/max] frame {} publication {} playback error {} | >1ms behind {slow} ahead {fast} clamped {} skipped ticks {}",
                summary(&mut self.frames),
                summary(&mut self.publications),
                summary(&mut self.errors),
                self.clamped,
                self.skipped
            );
            self.elapsed = Duration::ZERO;
            self.clamped = 0;
            self.skipped = 0;
        }
    }
}

fn summary(values: &mut Vec<f64>) -> String {
    if values.is_empty() {
        return "n/a".into();
    }
    values.sort_unstable_by(f64::total_cmp);
    let n = values.len();
    let result = format!(
        "{:.2}/{:.2}/{:.2}/{:.2}",
        values[0],
        values[n / 2],
        values[n * 95 / 100],
        values[n - 1]
    );
    values.clear();
    result
}
