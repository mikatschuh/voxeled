use std::time::{Duration, Instant};

use glam::{Vec2, Vec3};
use winit::{
    dpi::PhysicalPosition,
    event::{DeviceEvent, Event, MouseScrollDelta, WindowEvent},
    keyboard::{KeyCode, PhysicalKey},
    window::WindowId,
};

use crate::{InputMap, Vectors, primitive::InputState, settings::KeyMap};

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
    mouse_wheel: Option<PhysicalPosition<f32>>,

    space: InputState,
    last_space_press: Option<Instant>,
}

impl KeyboardState {
    pub fn vectors(&self) -> Vectors {
        Vectors {
            movement_vector: Vec3::new(
                self.forward as u32 as f32 - self.backwards as u32 as f32,
                self.up as u32 as f32 - self.down as u32 as f32,
                self.right as u32 as f32 - self.left as u32 as f32,
            ),
            turning_vector: {
                let mouse_motion = self.mouse_motion.unwrap_or(VEC64_ZERO);
                Vec2::new(mouse_motion.x as f32, mouse_motion.y as f32)
            },
            scrolling: {
                let scrolling_motion = self.mouse_wheel.unwrap_or(VEC32_ZERO);
                scrolling_motion.y.round() as i32
            },
        }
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
            Event::WindowEvent { window_id, event } if own_window_id == *window_id => match event {
                WindowEvent::MouseWheel {
                    delta: MouseScrollDelta::LineDelta(x, y),
                    ..
                } => {
                    self.mouse_wheel = Some(PhysicalPosition::new(
                        self.mouse_wheel.unwrap_or(VEC32_ZERO).x + *x,
                        self.mouse_wheel.unwrap_or(VEC32_ZERO).y - *y,
                    ))
                }
                WindowEvent::MouseWheel {
                    delta: MouseScrollDelta::PixelDelta(delta),
                    ..
                } => {
                    self.mouse_wheel = Some(PhysicalPosition::new(
                        self.mouse_wheel.unwrap_or(VEC32_ZERO).x
                            + delta.x as f32
                                * key_map.touchpad_scroll_sensitivity
                                * if key_map.touchpad_invert_x { -1. } else { 1. },
                        self.mouse_wheel.unwrap_or(VEC32_ZERO).y
                            - delta.y as f32
                                * key_map.touchpad_scroll_sensitivity
                                * if key_map.touchpad_invert_y { -1. } else { 1. },
                    ))
                }

                WindowEvent::KeyboardInput { event, .. } => {
                    let key_code = match event.physical_key {
                        PhysicalKey::Code(key_code) => key_code,
                        _ => return,
                    };
                    let is_pressed = event.state.is_pressed();

                    match key_code {
                        KeyCode::Escape if is_pressed && !event.repeat => {
                            input_map.pause = true;
                        }
                        KeyCode::KeyR if is_pressed => {
                            input_map.remesh = true;
                            return;
                        }
                        KeyCode::Digit2 if is_pressed => {
                            input_map.lod_up = true;
                            return;
                        }
                        KeyCode::Digit1 if is_pressed => {
                            input_map.lod_down = true;
                            return;
                        }
                        KeyCode::KeyP if is_pressed => {
                            input_map.status = true;
                            return;
                        }
                        KeyCode::KeyT if is_pressed => {
                            input_map.toggle_impl = true;
                            return;
                        }

                        KeyCode::Space if !is_pressed => {
                            self.space.release();
                        }

                        KeyCode::Space => {
                            if self.space.released_for(0.0..0.5) {
                                input_map.free_cam = true;
                                println!("space double pressed!")
                            }

                            self.space.press();
                        }
                        _ => {}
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

                    *movement_key = is_pressed
                }
                _ => {}
            },
            _ => {}
        }
    }

    pub(super) fn end_frame(&mut self) {
        self.mouse_motion = None;
        self.mouse_wheel = None;
        self.space.frame_done();
    }
}
