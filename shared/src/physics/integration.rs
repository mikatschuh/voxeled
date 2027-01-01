use glam::{DVec3, Vec3};

use super::{
    Aabb, VoxelCollider,
    aabb::{PLAYER_MAX_EXTENTS, PLAYER_MIN_EXTENTS},
    collision::SweepHit,
};

const MAX_CONTACTS_PER_STEP: usize = 16;
const RESTING_SPEED: f32 = 0.05;
const AUTO_STEP_HEIGHT: f32 = 1.0;

// Start, up to four endpoints per contact (hit, lift, traverse, land), and end.
const MAX_POINTS: usize = 2 + 4 * MAX_CONTACTS_PER_STEP;

#[derive(Clone, Debug)]
pub struct Trajectory {
    points: arrayvec::ArrayVec<Point, MAX_POINTS>,
}

#[derive(Clone, Debug)]
struct Point {
    time: f32,
    pos: DVec3,
    // Rates of progress along the incoming segment, relative to uniform motion.
    rates: [f32; 2],
}

impl Trajectory {
    pub fn stationary(pos: DVec3) -> Self {
        let mut points = arrayvec::ArrayVec::new();
        points.push(Point {
            time: 0.0,
            pos,
            rates: [1.0; 2],
        });
        Self { points }
    }

    pub fn sample(&self, alpha: f32) -> Vec3 {
        let alpha = alpha.clamp(0.0, 1.0);
        let mut prev = &self.points[0];
        for point in &self.points[1..] {
            if alpha < point.time {
                let t = f64::from((alpha - prev.time) / (point.time - prev.time));
                // Hermite interpolates only progress along the collision sweep.
                let [start, end] = point.rates.map(f64::from);
                let progress = t + t * (1.0 - t) * ((1.0 - t) * (start - 1.0) + t * (1.0 - end));
                return prev.pos.lerp(point.pos, progress.clamp(0.0, 1.0)).as_vec3();
            }
            prev = point;
        }
        prev.pos.as_vec3()
    }

    fn motion(&mut self, time: f32, pos: DVec3, duration: f32, start: Vec3, end: Vec3) {
        let chord = pos - self.points.last().unwrap().pos;
        let length_squared = chord.length_squared();
        let rates = if length_squared > 0.0 {
            // Project endpoint velocities onto the sweep. Slopes in [0, 3]
            // keep the unit Hermite cubic monotone even near a reversal.
            [start, end].map(|v| {
                (v.as_dvec3().dot(chord) * f64::from(duration) / length_squared).clamp(0.0, 3.0)
                    as f32
            })
        } else {
            [1.0; 2]
        };
        self.points.push(Point { time, pos, rates });
    }

    // Only the forward sweep consumes simulation time. Share its visual time
    // across the three accepted sweeps at constant speed along the path.
    fn climb(&mut self, step: &StepUp, end: f32) {
        let &Point {
            time: start, pos, ..
        } = self.points.last().unwrap();
        let lift = pos.distance(step.raised);
        let across = step.raised.distance(step.forward);
        let down = step.forward.distance(step.landing);
        let duration = end - start;
        let total = lift + across + down;
        for (time, pos) in [
            (start + duration * (lift / total) as f32, step.raised),
            (
                (start + duration * ((lift + across) / total) as f32).min(end),
                step.forward,
            ),
            (end, step.landing),
        ] {
            self.points.push(Point {
                time,
                pos,
                rates: [1.0; 2],
            });
        }
    }
}

struct StepUp {
    raised: DVec3,
    forward: DVec3,
    landing: DVec3,
    fraction: f32,
}

fn snap_to_contact(pos: &mut DVec3, hit: &SweepHit) {
    let face_offset = if hit.normal > 0.0 {
        PLAYER_MIN_EXTENTS[hit.axis]
    } else {
        -PLAYER_MAX_EXTENTS[hit.axis]
    };
    pos[hit.axis] = f64::from(hit.boundary) + f64::from(face_offset);
}

fn try_step_up(
    pos: DVec3,
    voxel: &impl VoxelCollider,
    wall: &SweepHit,
    mut forward: Vec3,
) -> Option<StepUp> {
    forward.y = 0.0;
    let start = Aabb::player_at(pos);
    if voxel.volume_collides(start.blocks()) || !start.is_on_ground(voxel) {
        return None;
    }

    let up = Vec3::Y * AUTO_STEP_HEIGHT;
    if start
        .first_hit(voxel, up)
        .is_some_and(|hit| hit.fraction < 1.0)
    {
        return None;
    }

    let mut raised_pos = pos + up.as_dvec3();
    let raised = Aabb::player_at(raised_pos);
    if voxel.volume_collides(raised.blocks()) {
        return None;
    }
    let raised_hit = raised.first_hit(voxel, forward);
    let fraction = raised_hit.as_ref().map_or(1.0, |hit| hit.fraction);
    raised_pos += forward.as_dvec3() * f64::from(fraction);
    if let Some(hit) = raised_hit {
        snap_to_contact(&mut raised_pos, &hit);
    }
    if (raised_pos[wall.axis] - pos[wall.axis]) * f64::from(wall.normal) >= 0.0 {
        return None;
    }

    let forward = raised_pos;
    let landing = Aabb::player_at(raised_pos).first_hit(voxel, -up)?;
    if landing.boundary <= start.min.y {
        return None;
    }
    snap_to_contact(&mut raised_pos, &landing);
    Some(StepUp {
        raised: pos + up.as_dvec3(),
        forward,
        landing: raised_pos,
        fraction,
    })
}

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

fn integrate(
    velocity: Vec3,
    acceleration: Vec3,
    drag: Vec3,
    support: Vec3,
    friction: f32,
    time: f32,
) -> (Vec3, Vec3) {
    let mut displacement = Vec3::ZERO;
    let mut end_velocity = Vec3::ZERO;
    for axis in 0..3 {
        // Integrate dv/dt = a - k*v. Expand near zero to avoid cancellation.
        let x = drag[axis] * time;
        let (decay, first, second) = if x.abs() < 0.01 {
            let first = 1.0 - x * (0.5 - x / 6.0);
            let second = 0.5 - x * (1.0 / 6.0 - x / 24.0);
            (1.0 - x * first, first, second)
        } else {
            let change = (-x).exp_m1();
            let first = -change / x;
            (1.0 + change, first, (1.0 - first) / x)
        };
        let v = velocity[axis];
        let dv = acceleration[axis] * time;
        end_velocity[axis] = v * decay + dv * first;
        displacement[axis] = time * (v * first + dv * second);
    }

    // Approximate only the friction contribution with a trapezoid.
    let free_velocity = end_velocity;
    for (axis, load) in support.to_array().into_iter().enumerate() {
        apply_friction(&mut end_velocity, axis, friction * load * time);
    }
    if end_velocity != free_velocity {
        displacement += (end_velocity - free_velocity) * (0.5 * time);
        // Static friction prevents any travel along axes held at rest.
        let sticking = velocity.cmpeq(Vec3::ZERO) & end_velocity.cmpeq(Vec3::ZERO);
        displacement = Vec3::select(sticking, Vec3::ZERO, displacement);
    }
    (displacement, end_velocity)
}

#[derive(Debug, Clone)]
pub struct Body {
    pos: DVec3,
    velocity: Vec3,
}

impl Body {
    pub fn new(pos: Vec3, velocity: Vec3) -> Self {
        Self {
            pos: pos.as_dvec3(),
            velocity,
        }
    }

    pub fn at(pos: Vec3) -> Self {
        Self {
            pos: pos.as_dvec3(),
            velocity: Vec3::ZERO,
        }
    }

    /// Immediately changes velocity in world units per second.
    #[inline]
    pub fn add_impulse(&mut self, delta_velocity: Vec3) {
        self.velocity += delta_velocity;
    }

    /// Advances the body using one Coulomb coefficient for sticking and sliding.
    /// `drag` gives the linear drag rate per axis in inverse seconds. Zero disables drag.
    pub fn step(
        &mut self,
        time: f32,
        drag: Vec3,
        acceleration: Vec3,
        voxel: &impl VoxelCollider,
        restitution: f32,
        friction: f32,
    ) {
        self.step_with_auto_step(
            time,
            drag,
            acceleration,
            voxel,
            (restitution, friction),
            None,
        );
    }

    pub(crate) fn step_with_auto_step(
        &mut self,
        time: f32,
        drag: Vec3,
        base_acceleration: Vec3,
        voxel: &impl VoxelCollider,
        (restitution, friction): (f32, f32),
        walking_air_control: Option<f32>,
    ) -> Trajectory {
        let mut path = Trajectory::stationary(self.pos);
        let mut supported = [false; 3];
        let mut remaining = time;
        for _ in 0..MAX_CONTACTS_PER_STEP {
            if remaining <= 0.0 {
                break;
            }

            let mut acceleration = base_acceleration;
            if !supported[1] {
                let control = walking_air_control.unwrap_or(1.0);
                acceleration.x *= control;
                acceleration.z *= control;
            }
            let mut support = Vec3::ZERO;
            for axis in 0..3 {
                if supported[axis] {
                    support[axis] = acceleration[axis].abs();
                    acceleration[axis] = 0.0;
                }
            }

            // Sweep one straight chord for the remaining time under acceleration.
            let (displacement, end_velocity) = integrate(
                self.velocity,
                acceleration,
                drag,
                support,
                friction,
                remaining,
            );
            let bounds = Aabb::player_at(self.pos);
            let mut event = bounds.first_hit(voxel, displacement);
            let mut exits = [false; 3];
            for axis in 0..3 {
                if supported[axis]
                    && let Some(edge) = bounds.support_exit(
                        voxel,
                        displacement,
                        axis,
                        base_acceleration[axis],
                        event.as_ref().map_or(1.0, |hit| hit.fraction),
                    )
                {
                    // Several faces can end together. Re-sweep any tied impact
                    // with the released constraints on the next iteration.
                    if event
                        .as_ref()
                        .is_some_and(|hit| edge.fraction < hit.fraction)
                    {
                        exits = [false; 3];
                    }
                    exits[axis] = true;
                    event = Some(edge);
                }
            }
            let Some(hit) = event else {
                self.pos += displacement.as_dvec3();
                path.motion(1.0, self.pos, remaining, self.velocity, end_velocity);
                self.velocity = end_velocity;
                break;
            };

            let start_velocity = self.velocity;
            let elapsed = remaining * hit.fraction;
            self.pos += displacement.as_dvec3() * f64::from(hit.fraction);
            snap_to_contact(&mut self.pos, &hit);
            (_, self.velocity) = integrate(
                self.velocity,
                acceleration,
                drag,
                support,
                friction,
                elapsed,
            );
            remaining -= elapsed;
            path.motion(
                1.0 - remaining / time,
                self.pos,
                elapsed,
                start_velocity,
                self.velocity,
            );

            if exits.contains(&true) {
                for axis in 0..3 {
                    supported[axis] &= !exits[axis];
                }
                continue;
            }

            if walking_air_control.is_some()
                && hit.axis != 1
                && self.velocity.y <= 0.0
                && remaining > 0.0
            {
                let mut grounded_acceleration = acceleration;
                let mut grounded_support = support;
                grounded_support.y = support.y.max(-acceleration.y);
                grounded_acceleration.y = 0.0;
                let mut grounded_velocity = self.velocity;
                grounded_velocity.y = 0.0;
                apply_friction(&mut grounded_velocity, 1, friction * -self.velocity.y);
                let (forward, _) = integrate(
                    grounded_velocity,
                    grounded_acceleration,
                    drag,
                    grounded_support,
                    friction,
                    remaining,
                );
                if let Some(step) = try_step_up(self.pos, voxel, &hit, forward) {
                    self.pos = step.landing;
                    supported[1] = true;
                    // A second riser can stop the raised sweep before the tick ends.
                    let elapsed = remaining * step.fraction;
                    (_, self.velocity) = integrate(
                        grounded_velocity,
                        grounded_acceleration,
                        drag,
                        grounded_support,
                        friction,
                        elapsed,
                    );
                    remaining -= elapsed;
                    path.climb(&step, 1.0 - remaining / time);
                    continue;
                }
            }

            let normal_speed = self.velocity[hit.axis] * hit.normal;
            let rebound_speed = -normal_speed * restitution;
            if acceleration[hit.axis] * hit.normal < 0.0 && rebound_speed <= RESTING_SPEED {
                // Cancel inward acceleration until the supporting face ends.
                self.velocity[hit.axis] = 0.0;
                supported[hit.axis] = true;
            } else if normal_speed <= 0.0 {
                self.velocity[hit.axis] = rebound_speed * hit.normal;
            }

            // The change in normal velocity is the normal impulse per unit mass.
            let normal_change = self.velocity[hit.axis] * hit.normal - normal_speed;
            apply_friction(&mut self.velocity, hit.axis, friction * normal_change);
        }
        // If the contact limit was reached, hold the last safe position.
        path
    }

    pub fn pos(&self) -> Vec3 {
        self.pos.as_vec3()
    }
}

#[cfg(test)]
mod tests {
    use glam::IVec3;

    use super::*;

    struct Empty;

    impl VoxelCollider for Empty {
        fn solid_at(&self, _: IVec3) -> bool {
            false
        }
    }

    struct Floor;

    impl VoxelCollider for Floor {
        fn solid_at(&self, pos: IVec3) -> bool {
            pos.y == 0
        }
    }

    struct StepTerrain<'a>(&'a [IVec3]);

    impl VoxelCollider for StepTerrain<'_> {
        fn solid_at(&self, pos: IVec3) -> bool {
            Floor.solid_at(pos) || self.0.contains(&pos)
        }
    }

    #[test]
    fn walking_climbs_successive_risers_at_different_tick_sizes() {
        for direction in [IVec3::X, IVec3::NEG_X, IVec3::Z, IVec3::NEG_Z] {
            let first = direction;
            let second = first + direction;
            let terrain =
                StepTerrain(&[first + IVec3::Y, second + IVec3::Y, second + IVec3::Y * 2]);
            let start = Vec3::new(0.5, 1.0 + PLAYER_MIN_EXTENTS.y, 0.5);
            for ticks in [1, 30, 240] {
                let mut body = Body::at(start);
                body.add_impulse(direction.as_vec3() * 2.25);
                for _ in 0..ticks {
                    body.step_with_auto_step(
                        1.0 / ticks as f32,
                        Vec3::ZERO,
                        Vec3::NEG_Y * 10.0,
                        &terrain,
                        (0.0, 0.0),
                        Some(1.0),
                    );
                }
                let expected = start + direction.as_vec3() * 2.25 + Vec3::Y * 2.0;
                assert!(
                    body.pos().abs_diff_eq(expected, 0.001),
                    "{direction} at {ticks} ticks: {:?}",
                    body.pos()
                );
                assert!(Aabb::player_at(body.pos).is_on_ground(&terrain));
                assert_eq!(body.velocity, direction.as_vec3() * 2.25);
            }
        }
    }

    #[test]
    fn step_trajectory_lifts_before_crossing_the_riser() {
        let terrain = StepTerrain(&[IVec3::new(1, 1, 0)]);
        let start = Vec3::new(0.5, 1.0 + PLAYER_MIN_EXTENTS.y, 0.5);
        let mut body = Body::at(start);
        body.add_impulse(Vec3::X);
        let path =
            body.step_with_auto_step(1.0, Vec3::ZERO, Vec3::ZERO, &terrain, (0.0, 0.0), Some(1.0));
        let contact_x = 1.0 - PLAYER_MAX_EXTENTS.x;
        let lifting = path.sample(0.3);
        assert!(lifting.y > start.y && lifting.y < start.y + 1.0);
        assert!((lifting.x - contact_x).abs() < 1e-6);
        for i in 0..=100 {
            let pos = path.sample(i as f32 / 100.0);
            assert!(pos.x <= contact_x + 1e-6 || pos.y >= start.y + 1.0);
        }
        assert_eq!(path.sample(0.0), start);
        assert_eq!(path.sample(1.5), body.pos());
    }

    #[test]
    fn walking_rejects_steps_without_clearance_or_a_higher_landing() {
        let tread = IVec3::new(1, 1, 0);
        for (blocks, speed) in [
            (&[tread, tread + IVec3::Y][..], 1.0),
            (&[tread, IVec3::new(0, 4, 0)][..], 1.0),
            (&[tread][..], 2.5),
        ] {
            let mut body = Body::at(Vec3::new(0.5, 1.0 + PLAYER_MIN_EXTENTS.y, 0.5));
            body.add_impulse(Vec3::X * speed);
            body.step_with_auto_step(
                1.0,
                Vec3::ZERO,
                Vec3::NEG_Y * 10.0,
                &StepTerrain(blocks),
                (0.0, 0.0),
                Some(1.0),
            );
            let aabb = Aabb::player_at(body.pos);
            assert_eq!(aabb.max.x, 1.0);
            assert_eq!(aabb.min.y, 1.0);
            assert_eq!(body.velocity, Vec3::ZERO);
        }
    }

    #[test]
    fn step_up_requires_enabled_mode_and_ground_contact() {
        let terrain = StepTerrain(&[IVec3::new(1, 1, 0)]);
        for (auto_step, feet_y, vertical_speed, gravity) in [
            (false, 1.0, 0.0, 0.0),
            (true, 1.0, 3.0, 10.0),
            (true, 1.5, -1.0, 10.0),
        ] {
            let start_x = 1.0 - PLAYER_MAX_EXTENTS.x - 0.025;
            let mut body = Body::at(Vec3::new(start_x, feet_y + PLAYER_MIN_EXTENTS.y, 0.5));
            body.add_impulse(Vec3::new(3.0, vertical_speed, 0.0));
            body.step_with_auto_step(
                1.0 / 30.0,
                Vec3::ZERO,
                Vec3::NEG_Y * gravity,
                &terrain,
                (0.0, 0.0),
                auto_step.then_some(1.0),
            );
            let aabb = Aabb::player_at(body.pos);
            assert_eq!(aabb.max.x, 1.0);
            assert!(aabb.min.y < 2.0);
        }
    }

    struct Walls;

    impl VoxelCollider for Walls {
        fn solid_at(&self, pos: IVec3) -> bool {
            pos.x == -2 || pos.x == 1
        }
    }

    #[test]
    fn asymmetric_player_cannot_push_through_a_z_wall() {
        struct ZWall;
        impl VoxelCollider for ZWall {
            fn solid_at(&self, pos: IVec3) -> bool {
                pos.z == 0
            }
        }

        for (start_z, direction) in [(-0.5, 1.0), (1.5, -1.0)] {
            let mut body = Body::at(Vec3::new(0.5, 4.0, start_z));
            body.add_impulse(Vec3::Z * direction * 2.0);
            body.step(0.25, Vec3::ZERO, Vec3::ZERO, &ZWall, 0.0, 0.0);
            assert_eq!(
                body.velocity.z, 0.0,
                "initial impact in direction {direction}"
            );

            for _ in 0..24 {
                body.step(
                    0.1,
                    Vec3::ZERO,
                    Vec3::Z * direction * 10.0,
                    &ZWall,
                    0.0,
                    0.0,
                );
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
        for tps in [30.0, 60.0, 240.0] {
            let dt: f32 = 1.0 / tps;
            let mut body = Body::at(Vec3::ZERO);
            body.add_impulse(Vec3::Y);
            body.add_impulse(Vec3::Y * 2.3);

            body.step(dt, Vec3::ZERO, Vec3::ZERO, &Empty, 0.0, 0.0);
            assert_eq!(body.velocity, Vec3::Y * 3.3);
            assert!((body.pos().y - 3.3 * dt).abs() < 0.00001);

            body.step(dt, Vec3::ZERO, Vec3::ZERO, &Empty, 0.0, 0.0);
            assert_eq!(body.velocity, Vec3::Y * 3.3);
        }
    }

    #[test]
    fn drag_and_acceleration_give_the_same_motion_across_tick_sizes() {
        for ticks in [1, 30, 240] {
            let mut body = Body::at(Vec3::ZERO);
            for _ in 0..ticks {
                body.step(
                    1.0 / ticks as f32,
                    Vec3::X * 2.0,
                    Vec3::X * 6.0,
                    &Empty,
                    0.0,
                    0.0,
                );
            }
            let expected = 3.0 * (1.0 - (-2.0_f32).exp());
            assert!((body.velocity.x - expected).abs() < 0.00001);
            assert!((body.pos().x - (3.0 - expected / 2.0)).abs() < 0.00001);
        }
    }

    #[test]
    fn wall_bounces_preserve_tangential_drag_and_apply_impulse_once() {
        let mut body = Body::at(Vec3::new(0.0, 0.5, 0.5));
        body.add_impulse(Vec3::new(6.0, 3.3, 1.0));
        body.step(0.3, Vec3::Z * 2.0, Vec3::Z * 4.0, &Walls, 1.0, 0.0);

        // Two elastic bounces reverse X twice. Y is undamped and Z tends toward 2.
        let expected = Vec3::new(6.0, 3.3, 2.0 - (-0.6_f32).exp());
        assert!(body.velocity.abs_diff_eq(expected, 0.00001));
    }

    #[test]
    fn walking_applies_gravity_on_takeoff_but_the_floor_supports_rest() {
        use crate::camera::{CameraConfig, PlayerCamera, PlayerInput};

        let config = CameraConfig {
            drag: 1.0,
            voxel_friction: 0.1,
            voxel_restitution: 0.04,
            jump_impulse: 12.0,
            gravity: 30.0,
            default_input_acc: 25.0,
            max_input_acc_multiple: 1.0,
            input_acc_change_sensitivity: 1.0,
            air_control: 0.2,
            sensitivity: 1.0,
        };
        let input = PlayerInput {
            camera: PlayerCamera::new(crate::camera::Rotation::new(0.0, 0.0), false, &config),
            input_vec: Vec3::ZERO,
            jump_seq: 0,
        };
        let start = Vec3::Y * (1.0 + PLAYER_MIN_EXTENTS.y);
        let mut body = Body::at(start);
        let dt = 0.05;
        body.tick(dt, &input.camera, input.input_vec, false, &Floor, &config);
        assert_eq!(body.pos(), start);
        assert_eq!(body.velocity, Vec3::ZERO);

        body.tick(dt, &input.camera, Vec3::X, true, &Floor, &config);
        let horizontal = config.default_input_acc * config.air_control * (1.0 - (-dt).exp());
        assert!((body.velocity.x - horizontal).abs() < 0.00001);
        let expected = (config.jump_impulse + config.gravity) * (-dt).exp() - config.gravity;
        assert!((body.velocity.y - expected).abs() < 0.00001);
    }

    struct Ledge;

    impl VoxelCollider for Ledge {
        fn solid_at(&self, pos: IVec3) -> bool {
            pos.y == 0 && pos.x < 0
        }
    }

    #[test]
    fn leaving_a_ledge_switches_to_air_control_and_gravity_after_the_last_block() {
        let start = Vec3::new(-1.5, 1.0 + PLAYER_MIN_EXTENTS.y, 0.5);
        let mut body = Body::new(start, Vec3::X * 4.0);
        body.step_with_auto_step(
            1.0,
            Vec3::ZERO,
            Vec3::new(0.0, -10.0, 4.0),
            &Ledge,
            (0.0, 0.0),
            Some(0.25),
        );
        // Half a second on the ground, half a second in the air.
        assert_eq!(body.velocity, Vec3::new(4.0, -5.0, 2.5));
        assert_eq!(body.pos().y, start.y - 1.25);
    }

    #[test]
    fn landing_restores_full_control_for_the_remaining_time() {
        let start = Vec3::new(0.5, 1.0 + PLAYER_MIN_EXTENTS.y + 2.5, 0.5);
        let mut body = Body::at(start);
        body.step_with_auto_step(
            1.0,
            Vec3::ZERO,
            Vec3::new(4.0, -10.0, 0.0),
            &Floor,
            (0.0, 0.0),
            Some(0.25),
        );
        // The floor is halfway along the sweep.
        assert_eq!(body.velocity, Vec3::X * 2.5);
    }

    #[test]
    fn floor_and_wall_can_end_at_the_same_edge() {
        struct Corner;
        impl VoxelCollider for Corner {
            fn solid_at(&self, pos: IVec3) -> bool {
                pos.x < 0 && (pos.y == 0 || pos.z == 1)
            }
        }
        let start = Vec3::new(-1.5, 1.0 + PLAYER_MIN_EXTENTS.y, 0.5);
        let mut body = Body::new(start, Vec3::X * 4.0);
        body.step(
            1.0,
            Vec3::ZERO,
            Vec3::new(0.0, -10.0, 4.0),
            &Corner,
            0.0,
            0.0,
        );
        assert_eq!(body.velocity, Vec3::new(4.0, -5.0, 2.0));
    }

    #[test]
    fn sliding_off_a_ledge_releases_friction() {
        let mut body = Body::new(
            Vec3::new(-1.0, 1.0 + PLAYER_MIN_EXTENTS.y, 0.5),
            Vec3::X * 4.0,
        );
        body.step(1.0, Vec3::ZERO, Vec3::NEG_Y * 10.0, &Ledge, 0.0, 0.2);
        // Full-step displacement is 3, with the edge halfway along the sweep.
        assert_eq!(body.velocity, Vec3::new(3.0, -5.0, 0.0));
    }

    #[test]
    fn ten_tps_playback_eases_vertical_motion_without_overshooting_the_sweep() {
        // With unit drag the apex occurs at ln(1 + 12 / 29.43) seconds.
        let mut body = Body::new(Vec3::ZERO, Vec3::Y * 12.0);
        for tick in 0..7 {
            let path = body.step_with_auto_step(
                0.1,
                Vec3::ONE,
                Vec3::NEG_Y * 29.43,
                &Empty,
                (0.0, 0.0),
                None,
            );
            if tick == 3 {
                // The physical apex lies outside this tick's swept segment.
                let mut previous = path.sample(0.0).y;
                for frame in 1..=10 {
                    let y = path.sample(frame as f32 / 10.0).y;
                    assert!(y <= previous && y >= path.sample(1.0).y);
                    previous = y;
                }
                continue;
            }
            for frame in 0..=10 {
                let t = (tick * 10 + frame) as f64 / 100.0;
                let expected = 41.43 * (1.0 - (-t).exp()) - 29.43 * t;
                let y = path.sample(frame as f32 / 10.0).y;
                assert!((f64::from(y) - expected).abs() < 0.00002, "t={t}, y={y}");
            }
        }
    }

    #[test]
    fn forward_jump_stays_on_the_swept_segment() {
        let mut body = Body::new(Vec3::ZERO, Vec3::new(4.0, 12.0, 0.0));
        let path = body.step_with_auto_step(
            0.1,
            Vec3::ONE,
            Vec3::NEG_Y * 29.43,
            &Empty,
            (0.0, 0.0),
            None,
        );
        let end = body.pos();
        for frame in 1..10 {
            let pos = path.sample(frame as f32 / 10.0);
            assert!(pos.cross(end).length() < 1e-6);
            assert!((0.0..=end.x).contains(&pos.x));
        }
        assert!(path.sample(0.5).x > end.x * 0.5);
    }

    #[test]
    fn jump_reaches_the_same_height_at_different_tick_rates() {
        for tps in [30, 60, 240] {
            let mut body = Body::at(Vec3::ZERO);
            body.add_impulse(Vec3::Y * 3.3);
            let mut peak: f32 = 0.0;
            for _ in 0..tps {
                body.step(
                    1.0 / tps as f32,
                    Vec3::ZERO,
                    Vec3::NEG_Y * 9.81,
                    &Empty,
                    0.0,
                    0.0,
                );
                peak = peak.max(body.pos().y);
            }
            assert!((peak - 0.555).abs() < 0.002, "peak at {tps} TPS was {peak}");
        }
    }

    #[test]
    fn gravity_accumulates_at_high_altitude_across_different_tick_sizes() {
        let gravity = Vec3::NEG_Y * 9.81;
        let start = Vec3::Y * 4874.0;
        for ticks_per_second in [30, 240, 1000] {
            let mut body = Body::at(start);
            for _ in 0..ticks_per_second {
                body.step(
                    1.0 / ticks_per_second as f32,
                    Vec3::ZERO,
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
        let mut body = Body::at(Vec3::new(0.5, 1.0 + PLAYER_MIN_EXTENTS.y, 0.5));
        for _ in 0..2 {
            body.step(
                0.5,
                Vec3::ZERO,
                Vec3::new(2.0, -10.0, 0.0),
                &Floor,
                0.5,
                0.0,
            );
        }

        assert_eq!(body.pos(), Vec3::new(1.5, 1.0 + PLAYER_MIN_EXTENTS.y, 0.5));
        assert_eq!(body.velocity, Vec3::X * 2.0);
    }

    #[test]
    fn bounce_uses_impact_velocity_and_integrates_gravity_afterward() {
        let mut body = Body::at(Vec3::new(0.5, 2.0 + PLAYER_MIN_EXTENTS.y, 0.5));
        body.add_impulse(Vec3::NEG_Y * 2.0);
        body.step(1.0, Vec3::ZERO, Vec3::NEG_Y * 4.0, &Floor, 1.0, 0.0);

        // The chord hits after 0.25 s. Impact speed is 3, then gravity acts for 0.75 s.
        assert!((body.pos().y - (2.125 + PLAYER_MIN_EXTENTS.y)).abs() < 0.00001);
        assert!(body.velocity.abs_diff_eq(Vec3::ZERO, 0.00001));
    }

    #[test]
    fn trajectory_reaches_the_wall_at_impact_before_rebounding() {
        let wall = 1.0 - PLAYER_MAX_EXTENTS.x;
        let mut body = Body::at(Vec3::new(wall - 0.125, 0.5, 0.5));
        body.add_impulse(Vec3::X);
        let path = body.step_with_auto_step(0.15, Vec3::ZERO, Vec3::ZERO, &Walls, (1.0, 0.0), None);
        assert!((path.sample(0.125 / 0.15).x - wall).abs() < 1e-6);
        assert!(path.sample(1.0).x < wall);
        assert_eq!(path.sample(1.0), body.pos());
    }

    #[test]
    fn body_can_bounce_off_two_walls_in_one_tick() {
        let mut body = Body::at(Vec3::new(0.0, 0.5, 0.5));
        body.add_impulse(Vec3::new(6.0, 0.0, 0.25));
        let gap = 2.0 - PLAYER_MIN_EXTENTS.x - PLAYER_MAX_EXTENTS.x;
        let expected_x = 6.0 * 0.3 - 2.0 * gap;
        body.step(0.3, Vec3::ZERO, Vec3::ZERO, &Walls, 1.0, 0.0);
        assert!(
            body.pos()
                .abs_diff_eq(Vec3::new(expected_x, 0.5, 0.575), 0.00001)
        );
        assert_eq!(body.velocity, Vec3::new(6.0, 0.0, 0.25));

        body.step(0.05, Vec3::ZERO, Vec3::ZERO, &Walls, 1.0, 0.0);
        assert!(
            body.pos()
                .abs_diff_eq(Vec3::new(expected_x + 6.0 * 0.05, 0.5, 0.5875), 0.00001)
        );
    }

    #[test]
    fn impact_at_the_end_of_a_tick_updates_velocity() {
        let mut body = Body::at(Vec3::splat(0.5));
        let wall_contact = 1.0 - f64::from(PLAYER_MAX_EXTENTS.x);
        body.pos.x = wall_contact - 0.125;
        body.add_impulse(Vec3::X);
        body.step(0.125, Vec3::ZERO, Vec3::ZERO, &Walls, 0.5, 0.0);

        assert_eq!(body.pos.x, wall_contact);
        assert_eq!(body.velocity, Vec3::NEG_X * 0.5);
    }

    #[test]
    fn impact_friction_uses_the_normal_impulse_and_clamps_tangential_speed() {
        let wall_contact = 1.0 - f64::from(PLAYER_MAX_EXTENTS.x);
        for (tangent, expected) in [(1.0, 0.4), (0.25, 0.0)] {
            let mut body = Body::at(Vec3::splat(0.5));
            body.pos.x = wall_contact - 0.125;
            body.add_impulse(Vec3::new(1.0, 0.75 * tangent, tangent));
            body.step(0.125, Vec3::ZERO, Vec3::ZERO, &Walls, 0.5, 0.5);

            assert!(
                body.velocity
                    .abs_diff_eq(Vec3::new(-0.5, 0.75 * expected, expected), 0.00001)
            );
        }
    }

    #[test]
    fn resting_friction_slows_sliding_at_the_same_rate_across_tick_sizes() {
        for ticks in [4, 16] {
            let mut body = Body::at(Vec3::new(0.5, 1.0 + PLAYER_MIN_EXTENTS.y, 0.5));
            body.add_impulse(Vec3::X * 6.0);
            for _ in 0..ticks {
                body.step(
                    1.0 / ticks as f32,
                    Vec3::ZERO,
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
        let mut body = Body::at(start);
        let acceleration = Vec3::new(2.0, -10.0, 0.0);
        for drag in [Vec3::ZERO, Vec3::ONE] {
            body.step(0.25, drag, acceleration, &Floor, 0.5, 0.25);
            assert_eq!(body.velocity, Vec3::ZERO);
            assert_eq!(body.pos(), start);
        }

        body.step(0.25, Vec3::ZERO, acceleration, &Empty, 0.5, 0.25);
        assert_eq!(body.velocity, acceleration * 0.25);
    }
}
