use gilrs::Gilrs;
use glam::{Vec2, Vec3, Vec3Swizzles};
use winit::event::Event;

use crate::{error::InputResult, gamepad::GamepadState, keyboard::KeyboardState, settings::KeyMap};
#[cfg(target_os = "macos")]
use crate::{mouse::Mouse, wheel::MouseWheel};

mod error;
mod gamepad;
mod keyboard;
#[cfg(target_os = "macos")]
mod mouse;
mod primitive;
mod settings;
#[cfg(target_os = "macos")]
mod wheel;

pub struct InputEvents {
    keyboard_state: KeyboardState,
    gamepad_state: GamepadState,

    key_map: KeyMap,
    input_map: InputMap,
    #[cfg(target_os = "macos")]
    mouse_wheel: Option<MouseWheel>,
    #[cfg(target_os = "macos")]
    mouse: Option<Mouse>,

    gilrs: Gilrs,
}

pub struct ScrollSteps {
    gamepad: isize,
    mouse: isize,
}

impl ScrollSteps {
    pub fn as_f32(&self, gamepad_sensitivity: f32, mouse_sensitivity: f32) -> f32 {
        self.gamepad as f32 * gamepad_sensitivity + self.mouse as f32 * mouse_sensitivity
    }
}

/// These are inputs that represent a single signal i.e. a specific action. Their buttons can't be held
#[derive(Clone, Debug, Default)]
pub struct InputMap {
    pub pause: bool,
    pub toggle_remesh: bool,
    pub lod_up: bool,
    pub lod_down: bool,
    pub free_cam: bool,
    pub status: bool,
    pub toggle_impl: bool,
    pub jump: bool,
    pub space_double_press: bool,
}

impl InputEvents {
    pub fn new() -> InputResult<Self> {
        Ok(InputEvents {
            keyboard_state: KeyboardState::default(),
            gamepad_state: GamepadState::default(),

            key_map: KeyMap::from_file("keymap.json")?,
            input_map: InputMap::default(),
            #[cfg(target_os = "macos")]
            mouse: None,
            #[cfg(target_os = "macos")]
            mouse_wheel: MouseWheel::open()
                .inspect_err(|error| log::warn!("{error}"))
                .ok(),

            gilrs: Gilrs::new().expect("Gilrs"),
        })
    }

    pub fn process_winit_event(
        &mut self,
        event: &Event<()>,
        own_window_id: winit::window::WindowId,
    ) {
        self.keyboard_state
            .process(&self.key_map, &mut self.input_map, event, own_window_id);
    }

    pub fn clear_input(&mut self) {
        self.keyboard_state = KeyboardState::default();
        self.gamepad_state = GamepadState::default();
        self.input_map = InputMap::default();

        #[cfg(target_os = "macos")]
        {
            self.mouse = None;
            if let Some(wheel) = &self.mouse_wheel {
                wheel.take_steps();
            }
        }
    }

    pub fn poll_gamepad(&mut self, focused: bool) {
        self.gamepad_state
            .poll(&mut self.gilrs, &mut self.input_map, focused);
    }

    pub fn start_frame<'a>(&'a mut self, delta_seconds: f32, focused: bool) -> InputFrame<'a> {
        self.poll_gamepad(focused);
        #[cfg(target_os = "macos")]
        if !focused || self.input_map.pause {
            self.mouse = None;
        } else if let Some(delta) = Mouse::sample(&mut self.mouse) {
            // Replace even a zero delta: winit can deliver the same movement
            // a frame later, after GameController has already reported it.
            self.keyboard_state
                .set_motion(delta * self.key_map.raw_mouse_multiplier);
        }
        InputFrame {
            delta_seconds,
            keyboard_state: &mut self.keyboard_state,
            gamepad_state: &mut self.gamepad_state,
            #[cfg(target_os = "macos")]
            mouse_steps: self.mouse_wheel.as_ref().map_or(0, MouseWheel::take_steps),
            input_map: &mut self.input_map,
        }
    }
}

pub struct InputFrame<'a> {
    delta_seconds: f32,
    keyboard_state: &'a mut KeyboardState,
    gamepad_state: &'a mut GamepadState,
    #[cfg(target_os = "macos")]
    mouse_steps: isize,
    input_map: &'a mut InputMap,
}

impl InputFrame<'_> {
    pub fn input_map(&self) -> &InputMap {
        self.input_map
    }

    pub fn clamped_3d_input(&self) -> Vec3 {
        (self.keyboard_state.input_vector() + self.gamepad_state.input_vector())
            .clamp_length_max(1.)
    }

    pub fn clamped_2d_input(&self) -> Vec2 {
        (self.keyboard_state.input_vector().xz() + self.gamepad_state.input_vector().xz())
            .clamp_length_max(1.)
    }

    pub fn turn(&self, stick_multipier: Vec2) -> Vec2 {
        self.keyboard_state.turning()
            + self.gamepad_state.turning(self.delta_seconds) * stick_multipier
    }

    pub fn scroll(&self) -> isize {
        let gamepad = self.gamepad_state.scroll_steps();

        #[cfg(target_os = "macos")]
        // Paused frames drain the monitor too. Discard the resume frame's
        // ticks because they may have arrived before gameplay resumed.
        let mouse = if self.input_map.pause {
            0
        } else {
            self.mouse_steps
        };
        #[cfg(not(target_os = "macos"))]
        let mouse = self.keyboard_state.scroll_steps();
        gamepad + mouse
    }

    pub fn scroll_f32(&self, gamepad_multipier: f32) -> f32 {
        let gamepad = self.gamepad_state.scroll_steps();

        #[cfg(target_os = "macos")]
        // Paused frames drain the monitor too. Discard the resume frame's
        // ticks because they may have arrived before gameplay resumed.
        let mouse = if self.input_map.pause {
            0
        } else {
            self.mouse_steps
        };
        #[cfg(not(target_os = "macos"))]
        let mouse = self.keyboard_state.scroll_steps();

        gamepad as f32 * gamepad_multipier + mouse as f32
    }
}

impl Drop for InputFrame<'_> {
    fn drop(&mut self) {
        self.keyboard_state.end_frame();
        *self.input_map = InputMap::default();
    }
}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    use super::*;

    #[test]
    fn pause_transition_discards_wheel_ticks() {
        let frame = InputFrame {
            delta_seconds: 0.0,
            keyboard_state: &mut KeyboardState::default(),
            gamepad_state: &mut GamepadState::default(),
            mouse_steps: 3,
            input_map: &mut InputMap::default(),
        };
        assert_eq!(frame.scroll_f32(1.0), 3.0);
        frame.input_map.pause = true;
        assert_eq!(frame.scroll_f32(1.0), 0.0);
    }
}
