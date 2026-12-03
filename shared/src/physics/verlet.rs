use glam::{DVec3, Vec3};

use super::{
    Aabb, Voxel,
    aabb::{PLAYER_MAX_EXTENTS, PLAYER_MIN_EXTENTS},
};

const MAX_CONTACTS_PER_STEP: usize = 16;
const RESTING_SPEED: f32 = 0.05;

fn apply_friction(velocity: &mut Vec3, axis: usize, speed_limit: f32) {
    if speed_limit <= 0.0 {
        return;
    }

    let mut tangent = *velocity;
    tangent[axis] = 0.0;
    let speed = tangent.length();
    if speed > 0.0 {
        *velocity -= tangent * (speed_limit / speed).min(1.0);
    }
}

fn velocity_after(
    velocity: Vec3,
    acceleration: Vec3,
    support: Vec3,
    friction: f32,
    time: f32,
) -> Vec3 {
    let mut velocity = velocity + acceleration * time;
    for (axis, load) in support.to_array().into_iter().enumerate() {
        apply_friction(&mut velocity, axis, friction * load * time);
    }
    velocity
}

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

    /// Advances the body using one Coulomb coefficient for sticking and sliding.
    pub fn step(
        &mut self,
        time: f32,
        damping: Vec3,
        mut acceleration: Vec3,
        voxel: &impl Voxel,
        restitution: f32,
        friction: f32,
    ) {
        self.velocity = self.velocity * damping + std::mem::take(&mut self.pending_impulse);
        let mut support = Vec3::ZERO;
        let mut remaining = time;
        for _ in 0..MAX_CONTACTS_PER_STEP {
            if remaining <= 0.0 {
                break;
            }

            // Sweep one straight chord for the remaining time under acceleration.
            let end_velocity =
                velocity_after(self.velocity, acceleration, support, friction, remaining);
            let displacement = (self.velocity + end_velocity) * (0.5 * remaining);
            let Some(hit) = Aabb::player_at(self.pos).first_hit(voxel, displacement) else {
                self.pos += displacement.as_dvec3();
                self.velocity = end_velocity;
                break;
            };

            let elapsed = remaining * hit.fraction;
            self.pos += displacement.as_dvec3() * f64::from(hit.fraction);
            let face_offset = if hit.normal > 0.0 {
                PLAYER_MIN_EXTENTS[hit.axis]
            } else {
                -PLAYER_MAX_EXTENTS[hit.axis]
            };
            self.pos[hit.axis] = f64::from(hit.boundary) + f64::from(face_offset);
            self.velocity = velocity_after(self.velocity, acceleration, support, friction, elapsed);
            remaining -= elapsed;

            let normal_speed = self.velocity[hit.axis] * hit.normal;
            let rebound_speed = -normal_speed * restitution;
            if acceleration[hit.axis] * hit.normal < 0.0 && rebound_speed <= RESTING_SPEED {
                // Support cancels inward acceleration for the rest of this tick.
                self.velocity[hit.axis] = 0.0;
                support[hit.axis] = acceleration[hit.axis].abs();
                acceleration[hit.axis] = 0.0;
            } else if normal_speed <= 0.0 {
                self.velocity[hit.axis] = rebound_speed * hit.normal;
            }

            // The change in normal velocity is the normal impulse per unit mass.
            let normal_change = self.velocity[hit.axis] * hit.normal - normal_speed;
            apply_friction(&mut self.velocity, hit.axis, friction * normal_change);
        }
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
    use glam::IVec3;

    use super::*;

    struct Empty;

    impl Voxel for Empty {
        fn solid_at(&self, _: IVec3) -> bool {
            false
        }
    }

    struct Floor;

    impl Voxel for Floor {
        fn solid_at(&self, pos: IVec3) -> bool {
            pos.y == 0
        }
    }

    struct Walls;

    impl Voxel for Walls {
        fn solid_at(&self, pos: IVec3) -> bool {
            pos.x == -1 || pos.x == 1
        }
    }

    #[test]
    fn asymmetric_player_cannot_push_through_a_z_wall() {
        struct ZWall;
        impl Voxel for ZWall {
            fn solid_at(&self, pos: IVec3) -> bool {
                pos.z == 0
            }
        }

        for (start_z, direction) in [(-0.5, 1.0), (1.5, -1.0)] {
            let mut body = TCBody::new(Vec3::new(0.5, 4.0, start_z));
            body.add_impulse(Vec3::Z * direction * 2.0);
            body.step(0.25, Vec3::ONE, Vec3::ZERO, &ZWall, 0.0, 0.0);
            assert_eq!(
                body.velocity.z, 0.0,
                "initial impact in direction {direction}"
            );

            for _ in 0..24 {
                body.step(0.1, Vec3::ONE, Vec3::Z * direction * 10.0, &ZWall, 0.0, 0.0);
            }
            let hitbox = Aabb::player_at(body.pos);
            let face = if direction > 0.0 {
                hitbox.max.z
            } else {
                hitbox.min.z
            };
            let boundary = if direction > 0.0 { 0.0 } else { 1.0 };
            assert_eq!(face, boundary, "after pushing in direction {direction}");
        }
    }

    #[test]
    fn impulses_accumulate_and_are_applied_once() {
        for fps in [30.0, 60.0, 240.0] {
            let dt: f32 = 1.0 / fps;
            let damping = Vec3::splat((-dt).exp());
            let mut body = TCBody::new(Vec3::ZERO);
            body.add_impulse(Vec3::Y);
            body.add_impulse(Vec3::Y * 2.3);

            body.step(dt, damping, Vec3::ZERO, &Empty, 0.0, 0.0);
            assert_eq!(body.velocity, Vec3::Y * 3.3);
            assert!((body.pos().y - 3.3 * dt).abs() < 0.00001);

            body.step(dt, damping, Vec3::ZERO, &Empty, 0.0, 0.0);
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
                body.step(
                    1.0 / fps as f32,
                    Vec3::ONE,
                    Vec3::NEG_Y * 9.81,
                    &Empty,
                    0.0,
                    0.0,
                );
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
                    &Empty,
                    0.0,
                    0.0,
                );
            }
            assert!(body.velocity.abs_diff_eq(gravity, 0.001));
            assert!(body.pos().abs_diff_eq(start + gravity * 0.5, 0.001));
        }
    }

    #[test]
    fn resting_contact_cancels_gravity_while_allowing_horizontal_motion() {
        let mut body = TCBody::new(Vec3::new(0.5, 1.0 + PLAYER_MIN_EXTENTS.y, 0.5));
        for _ in 0..2 {
            body.step(0.5, Vec3::ONE, Vec3::new(2.0, -10.0, 0.0), &Floor, 0.5, 0.0);
        }

        assert_eq!(body.pos(), Vec3::new(1.5, 1.0 + PLAYER_MIN_EXTENTS.y, 0.5));
        assert_eq!(body.velocity, Vec3::X * 2.0);
    }

    #[test]
    fn bounce_uses_impact_velocity_and_integrates_gravity_afterward() {
        let mut body = TCBody::new(Vec3::new(0.5, 2.0 + PLAYER_MIN_EXTENTS.y, 0.5));
        body.add_impulse(Vec3::NEG_Y * 2.0);
        body.step(1.0, Vec3::ONE, Vec3::NEG_Y * 4.0, &Floor, 1.0, 0.0);

        // The chord hits after 0.25 s. Impact speed is 3, then gravity acts for 0.75 s.
        assert!((body.pos().y - (2.125 + PLAYER_MIN_EXTENTS.y)).abs() < 0.00001);
        assert!(body.velocity.abs_diff_eq(Vec3::ZERO, 0.00001));
    }

    #[test]
    fn body_can_bounce_off_two_walls_in_one_tick() {
        let mut body = TCBody::new(Vec3::splat(0.5));
        body.add_impulse(Vec3::new(1.0, 0.0, 0.25));
        let gap = 1.0 - PLAYER_MIN_EXTENTS.x - PLAYER_MAX_EXTENTS.x;
        let expected_x = 0.5 + 0.3 - 2.0 * gap;
        body.step(0.3, Vec3::ONE, Vec3::ZERO, &Walls, 1.0, 0.0);
        assert!(
            body.pos()
                .abs_diff_eq(Vec3::new(expected_x, 0.5, 0.575), 0.00001)
        );
        assert_eq!(body.velocity, Vec3::new(1.0, 0.0, 0.25));

        body.step(0.05, Vec3::ONE, Vec3::ZERO, &Walls, 1.0, 0.0);
        assert!(
            body.pos()
                .abs_diff_eq(Vec3::new(expected_x + 0.05, 0.5, 0.5875), 0.00001)
        );
    }

    #[test]
    fn impact_at_the_end_of_a_tick_updates_velocity() {
        let mut body = TCBody::new(Vec3::splat(0.5));
        let wall_contact = 1.0 - f64::from(PLAYER_MIN_EXTENTS.x);
        body.pos.x = wall_contact - 0.125;
        body.add_impulse(Vec3::X);
        body.step(0.125, Vec3::ONE, Vec3::ZERO, &Walls, 0.5, 0.0);

        assert_eq!(body.pos.x, wall_contact);
        assert_eq!(body.velocity, Vec3::NEG_X * 0.5);
    }

    #[test]
    fn impact_friction_uses_the_normal_impulse_and_clamps_tangential_speed() {
        let wall_contact = 1.0 - f64::from(PLAYER_MIN_EXTENTS.x);
        for (tangent, expected) in [(1.0, 0.4), (0.25, 0.0)] {
            let mut body = TCBody::new(Vec3::splat(0.5));
            body.pos.x = wall_contact - 0.125;
            body.add_impulse(Vec3::new(1.0, 0.75 * tangent, tangent));
            body.step(0.125, Vec3::ONE, Vec3::ZERO, &Walls, 0.5, 0.5);

            assert!(
                body.velocity
                    .abs_diff_eq(Vec3::new(-0.5, 0.75 * expected, expected), 0.00001)
            );
        }
    }

    #[test]
    fn resting_friction_slows_sliding_at_the_same_rate_across_tick_sizes() {
        for ticks in [4, 16] {
            let mut body = TCBody::new(Vec3::new(0.5, 1.0 + PLAYER_MIN_EXTENTS.y, 0.5));
            body.add_impulse(Vec3::X * 6.0);
            for _ in 0..ticks {
                body.step(
                    1.0 / ticks as f32,
                    Vec3::ONE,
                    Vec3::NEG_Y * 10.0,
                    &Floor,
                    0.5,
                    0.25,
                );
            }

            assert_eq!(body.velocity, Vec3::X * 3.5);
            assert_eq!(body.pos(), Vec3::new(5.25, 1.0 + PLAYER_MIN_EXTENTS.y, 0.5));
        }
    }

    #[test]
    fn resting_friction_holds_against_input_below_the_friction_limit() {
        let start = Vec3::new(0.5, 1.0 + PLAYER_MIN_EXTENTS.y, 0.5);
        let mut body = TCBody::new(start);
        let acceleration = Vec3::new(2.0, -10.0, 0.0);
        body.step(0.25, Vec3::ONE, acceleration, &Floor, 0.5, 0.25);
        assert_eq!(body.velocity, Vec3::ZERO);
        assert_eq!(body.pos(), start);

        body.step(0.25, Vec3::ONE, acceleration, &Empty, 0.5, 0.25);
        assert_eq!(body.velocity, acceleration * 0.25);
    }
}
