use gilrs::Gilrs;
use glam::{Vec2, Vec3};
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

#[derive(Default)]
pub struct Vectors {
    pub movement_vector: Vec3,

    pub turning_vector: Vec2,
    pub scrolling: f32,
}

impl Vectors {
    fn combine(self, other: Vectors) -> Vectors {
        Vectors {
            movement_vector: (self.movement_vector + other.movement_vector)
                .clamp(Vec3::NEG_ONE, Vec3::ONE),
            turning_vector: self.turning_vector + other.turning_vector,
            scrolling: self.scrolling + other.scrolling,
        }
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

    pub fn get(&self, delta_seconds: f32) -> (Vectors, &InputMap) {
        let keyboard = self.keyboard_state.vectors();
        #[cfg(target_os = "macos")]
        let keyboard = Vectors {
            scrolling: self
                .wheel
                .as_ref()
                .map_or(0.0, wheel::MouseWheel::adjustment),
            ..keyboard
        };
        (
            keyboard.combine(self.gamepad_state.vectors(delta_seconds)),
            &self.input_map,
        )
    }

    pub fn set_mouse_wheel_active(&self, _active: bool) {
        #[cfg(target_os = "macos")]
        if let Some(wheel) = &self.wheel {
            wheel.set_active(_active);
        }
    }

    pub fn end_frame(&mut self) {
        #[cfg(target_os = "macos")]
        self.wheel.as_ref().map(MouseWheel::clear);

        self.keyboard_state.end_frame();
        self.input_map = InputMap::default();
    }

    pub fn clear_keyboard_input(&mut self) {
        self.keyboard_state = KeyboardState::default();
        self.input_map = InputMap::default();
    }
}
