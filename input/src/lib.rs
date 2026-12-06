use gilrs::Gilrs;
use glam::{Vec2, Vec3};
use winit::event::Event;

use crate::{error::InputResult, gamepad::GamepadState, keyboard::KeyboardState, settings::KeyMap};

mod error;
mod gamepad;
mod keyboard;
mod primitive;
mod settings;

pub struct InputEventCollector {
    keyboard_state: KeyboardState,
    gamepad_state: GamepadState,

    key_map: KeyMap,
    input_map: InputMap,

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

impl InputEventCollector {
    pub fn new() -> InputResult<Self> {
        Ok(InputEventCollector {
            keyboard_state: KeyboardState::default(),
            gamepad_state: GamepadState::default(),

            key_map: KeyMap::from_file("keymap.json")?,
            input_map: InputMap::default(),

            gilrs: Gilrs::new().expect("Gilrs"),
        })
    }

    pub fn process_input_event(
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
        (
            self.keyboard_state
                .vectors()
                .combine(self.gamepad_state.vectors(delta_seconds)),
            &self.input_map,
        )
    }

    pub fn end_frame(&mut self) {
        self.keyboard_state.end_frame();
        self.input_map = InputMap::default();
    }

    pub fn clear_keyboard_input(&mut self) {
        self.keyboard_state = KeyboardState::default();
        self.input_map = InputMap::default();
    }
}
