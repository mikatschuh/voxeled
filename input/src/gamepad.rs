use gilrs::{Axis, Button, EventType, Gilrs};
use glam::{Vec2, Vec3};

use crate::InputMap;

#[derive(Default)]
pub struct GamepadState {
    movement: Vec3,
    look: Vec2,
    speed_steps: isize,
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

    pub fn input_vector(&self) -> Vec3 {
        self.movement
    }

    pub fn turning(&self, delta_seconds: f32) -> Vec2 {
        self.look * delta_seconds.min(0.1)
    }

    pub fn scroll_steps(&self) -> isize {
        self.speed_steps
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stick_look_scales_with_frame_time() {
        let state = GamepadState {
            look: Vec2::new(-1.0, 0.5),
            ..Default::default()
        };
        assert_eq!(state.turning(0.025), Vec2::new(-0.025, 0.0125));
        assert_eq!(state.turning(0.05), state.turning(0.025) * 2.);
        assert_eq!(state.turning(1.), state.turning(0.1));
    }

    #[test]
    fn start_pauses_and_dpad_changes_speed() {
        let mut state = GamepadState::default();
        let mut actions = InputMap::default();
        state.press_button(Button::Start, &mut actions);
        assert!(actions.pause);
        state.press_button(Button::DPadDown, &mut actions);
        assert_eq!(state.scroll_steps(), -1);
        state.press_button(Button::DPadUp, &mut actions);
        state.press_button(Button::DPadUp, &mut actions);
        assert_eq!(state.scroll_steps(), 1);
    }
}
