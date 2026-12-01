use glam::{BVec3, DVec3, Vec3};

#[derive(Debug, Clone)]
pub struct TCBody {
    pos: DVec3,
    velocity: Vec3,
    pending_impulse: Vec3,
}

impl TCBody {
    pub fn new(pos: Vec3) -> Self {
        Self {
            pos: pos.as_dvec3(),
            velocity: Vec3::ZERO,
            pending_impulse: Vec3::ZERO,
        }
    }

    /// Queues a velocity change in world units per second for the next step.
    pub fn add_impulse(&mut self, delta_velocity: Vec3) {
        self.pending_impulse += delta_velocity;
    }

    pub fn step(
        &mut self,
        time: f32,
        damping: Vec3,
        acceleration: Vec3,
        resolve: impl FnOnce(Vec3, Vec3) -> (Vec3, BVec3),
    ) {
        let start = self.pos();
        let velocity = self.velocity * damping + std::mem::take(&mut self.pending_impulse);
        self.velocity = velocity + acceleration * time;
        let displacement = (velocity + self.velocity) * (0.5 * time);
        let intended = self.pos + displacement.as_dvec3();
        let (resolved, blocked) = resolve(start, intended.as_vec3());
        // Keep sub-voxel precision on axes where the sweep found no collision.
        self.pos = DVec3::select(blocked, resolved.as_dvec3(), intended);
        self.velocity = Vec3::select(blocked, Vec3::ZERO, self.velocity);
    }

    pub fn pos(&self) -> Vec3 {
        self.pos.as_vec3()
    }
}

#[derive(Debug, Clone)]
pub struct Body {
    prev_pos: Vec3,
    pos: Vec3,

    pending_impuls: Vec3,
}

impl Body {
    pub fn new(pos: Vec3) -> Self {
        Self {
            prev_pos: pos,
            pos,
            pending_impuls: Vec3::ZERO,
        }
    }

    pub fn add_impuls(&mut self, acc: Vec3) {
        self.pending_impuls += acc
    }

    pub fn step_time(&mut self, damping_coef: f32) {
        let vel = self.pos - self.prev_pos;

        self.prev_pos = self.pos;
        self.pos += (vel + self.pending_impuls) * (-damping_coef).exp();
        self.pending_impuls = Vec3::ZERO;
    }

    pub fn constrain(&mut self, mut constrain: impl FnMut(Vec3, Vec3) -> Vec3) {
        self.pos = constrain(self.prev_pos, self.pos)
    }

    pub fn pos(&self) -> Vec3 {
        self.pos
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn impulses_accumulate_and_are_applied_once() {
        let resolve = |_, end| (end, BVec3::FALSE);
        for fps in [30.0, 60.0, 240.0] {
            let dt: f32 = 1.0 / fps;
            let damping = Vec3::splat((-dt).exp());
            let mut body = TCBody::new(Vec3::ZERO);
            body.add_impulse(Vec3::Y);
            body.add_impulse(Vec3::Y * 2.3);

            body.step(dt, damping, Vec3::ZERO, resolve);
            assert_eq!(body.velocity, Vec3::Y * 3.3);
            assert!((body.pos().y - 3.3 * dt).abs() < 0.00001);

            body.step(dt, damping, Vec3::ZERO, resolve);
            assert_eq!(body.velocity, Vec3::Y * 3.3 * damping);
        }
    }

    #[test]
    fn jump_reaches_the_same_height_at_different_frame_rates() {
        for fps in [30, 60, 240] {
            let mut body = TCBody::new(Vec3::ZERO);
            body.add_impulse(Vec3::Y * 3.3);
            let mut peak: f32 = 0.0;
            for _ in 0..fps {
                body.step(1.0 / fps as f32, Vec3::ONE, Vec3::NEG_Y * 9.81, |_, end| {
                    (end, BVec3::FALSE)
                });
                peak = peak.max(body.pos().y);
            }
            assert!((peak - 0.555).abs() < 0.002, "peak at {fps} FPS was {peak}");
        }
    }

    #[test]
    fn gravity_accumulates_at_high_altitude_across_different_frame_times() {
        let gravity = Vec3::NEG_Y * 9.81;
        let start = Vec3::Y * 4874.0;
        for frames_per_second in [30, 240, 1000] {
            let mut body = TCBody::new(start);
            for _ in 0..frames_per_second {
                body.step(
                    1.0 / frames_per_second as f32,
                    Vec3::ONE,
                    gravity,
                    |_, end| (end, BVec3::FALSE),
                );
            }
            assert!(body.velocity.abs_diff_eq(gravity, 0.001));
            assert!(body.pos().abs_diff_eq(start + gravity * 0.5, 0.001));
        }
    }

    #[test]
    fn floor_contact_clears_only_the_blocked_velocity() {
        let mut body = TCBody::new(Vec3::Y);
        body.step(0.5, Vec3::ONE, Vec3::new(2.0, -10.0, 0.0), |_, mut end| {
            end.y = 0.0;
            (end, BVec3::new(false, true, false))
        });

        assert_eq!(body.pos(), Vec3::X * 0.25);
        assert_eq!(body.velocity, Vec3::X);
    }
}
