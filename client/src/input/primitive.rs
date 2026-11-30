use std::{ops::Range, time::Instant};

/// Enthält den Zustand einer Taste.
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
    pub(super) fn frame_done(&mut self) {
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

    /// Methode die zurück gibt ob eine Taste in diesem Frame gedrückt wurde.
    /// Die Methode gibt nur wahr zurück wenn die Taste im vorherigen Frame nicht gedrückt wurde.
    pub fn just_pressed(&self) -> bool {
        self.state == FrameState::JustPressed
    }

    /// Methode die zurückgibt ob die Taste gerade gedrückt ist.
    pub fn pressed(&self) -> bool {
        self.state.into()
    }

    /// Methode die zurück gibt ob eine Taste in diesem Frame losgelassen wurde.
    pub fn just_released(&self) -> bool {
        self.state == FrameState::JustReleased
    }

    /// Methode die die Zeit in Nanosekunden zurückgibt die die Taste aktuell schon gedrückt wurde.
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

    /// Methode die die Zeit in Nanosekunden zurückgibt die die Taste jetzt schon losgelassen wurde.
    pub fn time_released(&self) -> Option<f64> {
        if !<FrameState as Into<bool>>::into(self.state) {
            Some(self.timestamp.elapsed().as_secs_f64())
        } else {
            None
        }
    }

    /// Methode die überprüft ob sich die Zeit die eine Taste schon gedrückt wurde in einem gegebenen Bereich befindet.
    pub fn pressed_for(&self, time: Range<f64>) -> bool {
        if <FrameState as Into<bool>>::into(self.state) {
            let time_pressed = self.timestamp.elapsed().as_secs_f64();
            time.start <= time_pressed && time_pressed <= time.end
        } else {
            false
        }
    }

    /// Methode die überprüft ob sich die Zeit die eine Taste schon nicht mehr gedrückt wurde
    /// in einem gegebenen Bereich befindet.
    pub fn released_for(&self, time: Range<f64>) -> bool {
        if let FrameState::JustReleased | FrameState::Released = self.state {
            let time_released = self.timestamp.elapsed().as_secs_f64();
            time.start <= time_released && time_released <= time.end
        } else {
            false
        }
    }
}
