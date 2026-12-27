use std::time::{Duration, Instant};

use glam::{Vec2, Vec3};
#[cfg(not(target_os = "macos"))]
use winit::event::MouseScrollDelta;
use winit::{
    dpi::PhysicalPosition,
    event::{DeviceEvent, Event, WindowEvent},
    keyboard::{KeyCode, PhysicalKey},
    window::WindowId,
};

use crate::{InputMap, primitive::InputState, settings::KeyMap};

#[cfg(not(target_os = "macos"))]
const VEC32_ZERO: PhysicalPosition<f32> = PhysicalPosition::new(0., 0.);
const VEC64_ZERO: PhysicalPosition<f64> = PhysicalPosition::new(0., 0.);
pub const DOUBLE_CLICK_TIMESPAN: Duration = Duration::from_millis(500);

#[derive(Default)]
pub struct KeyboardState {
    forward: bool,
    backwards: bool,
    left: bool,
    right: bool,
    up: bool,
    down: bool,

    mouse_motion: Option<PhysicalPosition<f64>>,
    #[cfg(not(target_os = "macos"))]
    mouse_wheel: Option<PhysicalPosition<f32>>,

    jump: InputState,
    last_jump_press: Option<Instant>,
}

impl KeyboardState {
    fn update_jump(&mut self, input_map: &mut InputMap, pressed: bool, repeat: bool, now: Instant) {
        if !pressed {
            self.jump.release();
        } else if !repeat && !self.jump.pressed() {
            self.jump.press();
            input_map.jump = true;

            if self
                .last_jump_press
                .is_some_and(|last| now.duration_since(last) <= DOUBLE_CLICK_TIMESPAN)
            {
                input_map.free_cam = true;
                self.last_jump_press = None;
            } else {
                self.last_jump_press = Some(now);
            }
        }
    }

    pub fn input_vector(&self) -> Vec3 {
        Vec3::new(
            self.forward as u32 as f32 - self.backwards as u32 as f32,
            self.up as u32 as f32 - self.down as u32 as f32,
            self.right as u32 as f32 - self.left as u32 as f32,
        )
    }

    #[cfg(target_os = "macos")]
    pub(super) fn set_motion(&mut self, delta: Vec2) {
        self.mouse_motion = Some(PhysicalPosition::new(delta.x.into(), delta.y.into()));
    }

    pub fn turning(&self) -> Vec2 {
        let mouse_motion = self.mouse_motion.unwrap_or(VEC64_ZERO);
        Vec2::new(mouse_motion.x as f32, mouse_motion.y as f32)
    }

    #[cfg(not(target_os = "macos"))]
    pub fn scroll_steps(&self) -> isize {
        self.mouse_motion.map_or(0, |p| p.y as isize)
    }

    pub fn process(
        &mut self,
        key_map: &KeyMap,
        input_map: &mut InputMap,

        event: &Event<()>,
        own_window_id: WindowId,
    ) {
        match event {
            Event::DeviceEvent {
                event: DeviceEvent::MouseMotion { delta },
                ..
            } => {
                self.mouse_motion = Some(PhysicalPosition::new(
                    self.mouse_motion.unwrap_or(VEC64_ZERO).x + delta.0,
                    self.mouse_motion.unwrap_or(VEC64_ZERO).y + delta.1,
                ));
            }
            #[cfg(not(target_os = "macos"))]
            Event::WindowEvent {
                window_id,
                event: WindowEvent::MouseWheel { delta, .. },
            } if own_window_id == *window_id => {
                let (x, y) = match delta {
                    MouseScrollDelta::LineDelta(x, y) => (*x, *y),
                    MouseScrollDelta::PixelDelta(delta) => (delta.x as f32, delta.y as f32),
                };
                let pending = self.mouse_wheel.unwrap_or(VEC32_ZERO);
                let sensitivity = key_map.touchpad_scroll_sensitivity;
                self.mouse_wheel = Some(PhysicalPosition::new(
                    pending.x + x * sensitivity * if key_map.touchpad_invert_x { -1. } else { 1. },
                    pending.y - y * sensitivity * if key_map.touchpad_invert_y { -1. } else { 1. },
                ));
            }
            Event::WindowEvent {
                window_id,
                event:
                    WindowEvent::KeyboardInput {
                        event,
                        is_synthetic,
                        ..
                    },
            } if own_window_id == *window_id => {
                let PhysicalKey::Code(key_code) = event.physical_key else {
                    return;
                };
                let is_pressed = event.state.is_pressed();

                if key_code == key_map.up && !is_synthetic {
                    self.update_jump(input_map, is_pressed, event.repeat, Instant::now());
                }

                if is_pressed && !event.repeat {
                    match key_code {
                        KeyCode::Escape => {
                            input_map.pause = true;
                            return;
                        }
                        KeyCode::KeyR => {
                            input_map.toggle_remesh = true;
                            return;
                        }
                        KeyCode::Digit2 => {
                            input_map.lod_up = true;
                            return;
                        }
                        KeyCode::Digit1 => {
                            input_map.lod_down = true;
                            return;
                        }
                        KeyCode::KeyP => {
                            input_map.status = true;
                            return;
                        }
                        KeyCode::KeyB => {
                            input_map.toggle_impl = true;
                            return;
                        }
                        _ => {}
                    }
                }

                let movement_key = match key_code {
                    _ if key_code == key_map.forward => &mut self.forward,
                    _ if key_code == key_map.backwards => &mut self.backwards,
                    _ if key_code == key_map.left => &mut self.left,
                    _ if key_code == key_map.right => &mut self.right,
                    _ if key_code == key_map.up => &mut self.up,
                    _ if key_code == key_map.down => &mut self.down,
                    _ => return,
                };

                *movement_key = is_pressed;
            }
            _ => {}
        }
    }

    pub(super) fn end_frame(&mut self) {
        self.mouse_motion = None;
        #[cfg(not(target_os = "macos"))]
        {
            self.mouse_wheel = None;
        }
        self.jump.end_frame();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(target_os = "macos")]
    #[test]
    fn native_motion_replaces_even_late_winit_deltas() {
        let mut keyboard = KeyboardState::default();
        for delta in [Vec2::new(4., -3.), Vec2::ZERO] {
            keyboard.mouse_motion = Some(PhysicalPosition::new(2., 1.));
            keyboard.set_motion(delta);
            assert_eq!(keyboard.turning(), delta);
            keyboard.end_frame();
            assert_eq!(keyboard.turning(), Vec2::ZERO);
        }
    }

    #[test]
    fn jump_press_pairs_require_a_release_and_do_not_overlap() {
        let mut keyboard = KeyboardState::default();
        let mut actions = InputMap::default();
        let start = Instant::now();

        keyboard.update_jump(&mut actions, false, false, start);
        keyboard.update_jump(&mut actions, true, true, start);
        assert!(!actions.jump);
        assert!(!actions.free_cam);

        keyboard.update_jump(&mut actions, true, false, start);
        assert!(actions.jump);
        assert!(!actions.free_cam);
        keyboard.end_frame();
        actions = InputMap::default();

        let second = start + DOUBLE_CLICK_TIMESPAN;
        keyboard.update_jump(&mut actions, true, true, second);
        keyboard.update_jump(&mut actions, true, false, second);
        assert!(!actions.jump);
        assert!(!actions.free_cam);

        keyboard.update_jump(&mut actions, false, false, second);
        keyboard.update_jump(&mut actions, true, false, second);
        assert!(actions.jump);
        assert!(actions.free_cam);

        actions = InputMap::default();
        keyboard.update_jump(&mut actions, false, false, second);
        keyboard.update_jump(&mut actions, true, false, second);
        assert!(actions.jump);
        assert!(!actions.free_cam);
    }

    #[test]
    fn holding_jump_past_the_press_window_does_not_count_as_a_double_press() {
        let mut keyboard = KeyboardState::default();
        let start = Instant::now();
        keyboard.update_jump(&mut InputMap::default(), true, false, start);

        let later = start + DOUBLE_CLICK_TIMESPAN + Duration::from_millis(1);
        let mut actions = InputMap::default();
        keyboard.update_jump(&mut actions, false, false, later);
        keyboard.update_jump(&mut actions, true, false, later);
        assert!(actions.jump);
        assert!(!actions.free_cam);
    }
}
