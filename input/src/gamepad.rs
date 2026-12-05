use gilrs::{Axis, Button, EventType, Gilrs};
use glam::{Vec2, Vec3};

use crate::{InputMap, Vectors};

// Express stick look in mouse-delta units per second so it uses the camera sensitivity.
const LOOK_UNITS_PER_SECOND: f32 = 1200.0;

#[derive(Default)]
pub struct GamepadState {
    movement: Vec3,
    look: Vec2,
    speed_steps: i32,
}

impl GamepadState {
    pub fn poll(&mut self, gilrs: &mut Gilrs, input_map: &mut InputMap, focused: bool) {
        *self = Self::default();

        while let Some(event) = gilrs.next_event() {
            if let EventType::ButtonPressed(button, _) = event.event
                && focused
                && gilrs
                    .gamepads()
                    .next()
                    .is_some_and(|(id, _)| id == event.id)
            {
                self.press_button(button, input_map);
            }
        }

        if focused && let Some((_, gamepad)) = gilrs.gamepads().next() {
            self.movement = Vec3::new(
                gamepad.value(Axis::LeftStickY),
                f32::from(gamepad.is_pressed(Button::South))
                    - f32::from(gamepad.is_pressed(Button::East)),
                gamepad.value(Axis::LeftStickX),
            );
            self.look = Vec2::new(
                gamepad.value(Axis::RightStickX),
                -gamepad.value(Axis::RightStickY),
            );
        }
    }

    fn press_button(&mut self, button: Button, input_map: &mut InputMap) {
        match button {
            Button::Start => input_map.pause = true,
            Button::DPadUp => self.speed_steps += 1,
            Button::DPadDown => self.speed_steps -= 1,
            _ => {}
        }
    }

    pub fn vectors(&self, delta_seconds: f32) -> Vectors {
        Vectors {
            movement_vector: self.movement,
            turning_vector: self.look * LOOK_UNITS_PER_SECOND * delta_seconds.min(0.1),
            scrolling: self.speed_steps as f32,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stick_look_scales_with_frame_time() {
        let state = GamepadState {
            movement: Vec3::new(0.5, 1.0, -0.5),
            look: Vec2::new(-1.0, 0.5),
            ..Default::default()
        };
        let slow_frame = state.vectors(1.0 / 30.0);
        let fast_frame = state.vectors(1.0 / 60.0);
        assert_eq!(slow_frame.movement_vector, fast_frame.movement_vector);
        assert_eq!(slow_frame.turning_vector, fast_frame.turning_vector * 2.0);
        assert!(
            fast_frame
                .turning_vector
                .abs_diff_eq(Vec2::new(-20.0, 10.0), 0.00001)
        );
    }

    #[test]
    fn start_pauses_and_dpad_changes_speed() {
        let mut state = GamepadState::default();
        let mut actions = InputMap::default();
        state.press_button(Button::Start, &mut actions);
        assert!(actions.pause);
        state.press_button(Button::DPadDown, &mut actions);
        assert_eq!(state.vectors(0.0).scrolling, -1.);
        state.press_button(Button::DPadUp, &mut actions);
        state.press_button(Button::DPadUp, &mut actions);
        assert_eq!(state.vectors(0.0).scrolling, 1.);
    }
}
