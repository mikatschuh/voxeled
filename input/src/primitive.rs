use std::{ops::Range, time::Instant};

/// Tracks the state of a button.
#[derive(PartialEq, Clone, Copy, Debug)]
pub enum FrameState {
    NotPressed,

    JustPressed,
    Pressed,

    JustReleased,
    Released,
}

impl From<FrameState> for bool {
    fn from(state: FrameState) -> Self {
        match state {
            FrameState::JustPressed | FrameState::Pressed => true,
            FrameState::NotPressed | FrameState::Released | FrameState::JustReleased => false,
        }
    }
}

#[derive(Clone, Debug)]
pub struct InputState {
    pub state: FrameState,
    pub timestamp: Instant,
}

impl Default for InputState {
    fn default() -> Self {
        Self {
            state: FrameState::NotPressed,
            timestamp: Instant::now(),
        }
    }
}

#[allow(dead_code)]
impl InputState {
    pub(super) fn end_frame(&mut self) {
        self.state = match self.state {
            FrameState::JustPressed => FrameState::Pressed,
            FrameState::JustReleased => FrameState::Released,
            _ => return,
        }
    }

    pub fn release(&mut self) {
        self.state = match self.state {
            FrameState::NotPressed | FrameState::JustPressed | FrameState::Pressed => {
                FrameState::JustReleased
            }

            FrameState::JustReleased => FrameState::Released,

            _ => return,
        };

        self.timestamp = Instant::now();
    }

    pub fn press(&mut self) {
        self.state = match self.state {
            FrameState::NotPressed | FrameState::JustReleased | FrameState::Released => {
                FrameState::JustPressed
            }
            // FrameState::JustPressed => FrameState::Pressed,
            _ => return,
        };

        self.timestamp = Instant::now()
    }

    /// Returns whether the button was pressed this frame.
    /// Returns true only if the button was up in the previous frame.
    pub fn just_pressed(&self) -> bool {
        self.state == FrameState::JustPressed
    }

    /// Returns whether the button is currently down.
    pub fn pressed(&self) -> bool {
        self.state.into()
    }

    /// Returns whether the button was released this frame.
    pub fn just_released(&self) -> bool {
        self.state == FrameState::JustReleased
    }

    /// Returns how long the button has been held down, in seconds.
    pub fn time_pressed(&self) -> Option<f64> {
        if self.state.into() {
            Some(self.timestamp.elapsed().as_secs_f64())
        } else {
            None
        }
    }

    pub fn timestamp(&self) -> f64 {
        if self.state.into() {
            self.timestamp.elapsed().as_secs_f64()
        } else {
            0.0
        }
    }

    /// Returns how long the button has been released, in seconds.
    pub fn time_released(&self) -> Option<f64> {
        if !<FrameState as Into<bool>>::into(self.state) {
            Some(self.timestamp.elapsed().as_secs_f64())
        } else {
            None
        }
    }

    /// Checks whether the button has been held down for a duration within the given range.
    pub fn pressed_for(&self, time: Range<f64>) -> bool {
        if <FrameState as Into<bool>>::into(self.state) {
            let time_pressed = self.timestamp.elapsed().as_secs_f64();
            time.start <= time_pressed && time_pressed <= time.end
        } else {
            false
        }
    }

    /// Checks whether the button has been released for a duration
    /// within the given range.
    pub fn released_for(&self, time: Range<f64>) -> bool {
        if let FrameState::JustReleased | FrameState::Released = self.state {
            let time_released = self.timestamp.elapsed().as_secs_f64();
            time.start <= time_released && time_released <= time.end
        } else {
            false
        }
    }
}
