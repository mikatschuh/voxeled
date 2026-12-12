use gilrs::Gilrs;
use glam::{Vec2, Vec3, Vec3Swizzles};
use winit::event::Event;

#[cfg(target_os = "macos")]
use crate::wheel::MouseWheel;
use crate::{error::InputResult, gamepad::GamepadState, keyboard::KeyboardState, settings::KeyMap};

mod error;
mod gamepad;
mod keyboard;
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
    wheel: Option<wheel::MouseWheel>,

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
    pub remesh: bool,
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
            wheel: wheel::MouseWheel::open()
                .map_err(|error| eprintln!("{error}"))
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

    pub fn poll_gamepad(&mut self, focused: bool) {
        self.gamepad_state
            .poll(&mut self.gilrs, &mut self.input_map, focused);
    }

    pub fn clamped_3d_input(&self) -> Vec3 {
        (self.keyboard_state.input_vector() + self.gamepad_state.input_vector())
            .clamp_length_max(1.)
    }

    pub fn clamped_2d_input(&self) -> Vec2 {
        (self.keyboard_state.input_vector().xz() + self.gamepad_state.input_vector().xz())
            .clamp_length_max(1.)
    }

    pub fn turn(&self, delta_seconds: f32, stick_multipier: Vec2) -> Vec2 {
        self.keyboard_state.turning() + self.gamepad_state.turning(delta_seconds) * stick_multipier
    }

    pub fn scroll(&self, gamepad_multipier: f32) -> f32 {
        let gamepad = self.gamepad_state.scroll_steps();

        #[cfg(target_os = "macos")]
        let mouse = self.wheel.as_ref().map_or(0, wheel::MouseWheel::adjustment);
        #[cfg(not(target_os = "macos"))]
        let mouse = self.keyboard_state.scroll_steps();

        gamepad as f32 * gamepad_multipier + mouse as f32
    }

    pub fn input_map(&self) -> &InputMap {
        &self.input_map
    }

    pub fn set_mouse_wheel_active(&self, active: bool) {
        #[cfg(target_os = "macos")]
        if let Some(wheel) = &self.wheel {
            wheel.set_active(active);
        }
    }

    pub fn end_frame(&mut self) {
        #[cfg(target_os = "macos")]
        self.wheel.as_ref().map(MouseWheel::clear);

        self.keyboard_state.end_frame();
        self.input_map = InputMap::default();
    }

    pub fn clear_input(&mut self) {
        self.keyboard_state = KeyboardState::default();
        self.gamepad_state = GamepadState::default();
        self.input_map = InputMap::default();

        #[cfg(target_os = "macos")]
        if let Some(wheel) = &self.wheel {
            wheel.clear();
        }
    }
}
