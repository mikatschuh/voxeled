use std::time::{Duration, Instant};

use super::ns_window;
use core_graphics::display::{
    CGDisplay, CGDisplayCapture, CGDisplayRelease, CGShieldingWindowLevel,
};
use objc2::{class, msg_send};
use winit::{
    platform::macos::{MonitorHandleExtMacOS, WindowExtMacOS},
    window::Window,
};

const RECAPTURE_DELAY: Duration = Duration::from_secs(1);

#[derive(Clone, Copy, PartialEq, Debug, Default)]
pub(super) enum Mode {
    #[default]
    Desktop,
    Exclusive,
    ShortcutHeld,
    ResumeAt(Instant),
}

impl Mode {
    pub(super) fn toggle(self) -> Self {
        match self {
            Self::Exclusive => Self::Desktop,
            _ => Self::Exclusive,
        }
    }

    pub(super) fn on_event(
        self,
        event: &winit::event::WindowEvent,
        focused: bool,
        now: Instant,
    ) -> Self {
        use winit::event::WindowEvent::*;
        match (self, event) {
            (Self::Desktop, _) => Self::Desktop,
            (_, ModifiersChanged(keys))
                if focused && (keys.state().super_key() || keys.state().control_key()) =>
            {
                Self::ShortcutHeld
            }
            // AppKit can deliver key-up before it reports a Space or app switch.
            (Self::ShortcutHeld, ModifiersChanged(_)) => Self::ResumeAt(now + RECAPTURE_DELAY),
            (Self::ResumeAt(deadline), RedrawRequested) if focused && now >= deadline => {
                Self::Exclusive
            }
            (_, Focused(true)) if !focused => Self::Exclusive,
            _ => self,
        }
    }
}

/// Keep the current HiDPI mode even when it isn't in winit's video mode list.
pub(super) struct Capture {
    display: u32,
    window: &'static Window,
    previous_level: isize,
}

impl Capture {
    fn acquire(window: &'static Window, display: u32) -> Option<Self> {
        let screen = CGDisplay::new(display);
        let mode = screen.display_mode()?;
        let native = ns_window(window);
        // SAFETY: This runs on the event-loop thread with a live NSWindow.
        // AppKit's NSWindowLevel is an NSInteger. The guard releases the
        // display and restores the level on every exit after capture.
        unsafe {
            let previous_level: isize = msg_send![native, level];
            let error = CGDisplayCapture(display);
            if error != 0 {
                log::warn!("CGDisplayCapture failed ({error})");
                return None;
            }
            let capture = Self {
                display,
                window,
                previous_level,
            };
            // The fullscreen window must be above Core Graphics' black shield.
            let level = CGShieldingWindowLevel() as isize + 1;
            let _: () = msg_send![native, setLevel: level];
            let actual: isize = msg_send![native, level];
            if actual != level || screen.display_mode()?.mode_id() != mode.mode_id() {
                log::warn!("Window level or display mode changed during capture");
                return None;
            }
            log::info!(
                "Exclusive display captured: mode {}, {}x{} logical, {}x{} pixels",
                mode.mode_id(),
                mode.width(),
                mode.height(),
                mode.pixel_width(),
                mode.pixel_height()
            );
            Some(capture)
        }
    }

    pub(super) fn update(slot: &mut Option<Self>, window: &'static Window) -> bool {
        let monitor = window.current_monitor().filter(|monitor| {
            window.has_focus()
                && window.simple_fullscreen()
                && window.inner_size() == monitor.size()
        });
        let id = monitor.map(|monitor| monitor.native_id());
        if slot.as_ref().map(|capture| capture.display) != id {
            *slot = None;
            if let Some(id) = id {
                // Modifier events can be missed while another app has focus.
                // Query AppKit only when about to capture, never on the hot path.
                const CONTROL: usize = 1 << 18;
                const COMMAND: usize = 1 << 20;
                // SAFETY: NSEvent's class method returns NSUInteger on the main thread.
                let flags: usize = unsafe { msg_send![class!(NSEvent), modifierFlags] };
                if flags & (COMMAND | CONTROL) != 0 {
                    return true;
                }
                *slot = Self::acquire(window, id);
                if slot.is_none() {
                    log::warn!("Exclusive capture unavailable, keeping desktop fullscreen");
                    return false;
                }
            }
        }
        true
    }
}

impl Drop for Capture {
    fn drop(&mut self) {
        // SAFETY: The event loop retains the window and owns this capture.
        unsafe {
            let error = CGDisplayRelease(self.display);
            if error != 0 {
                log::error!("CGDisplayRelease failed ({error})");
            } else {
                log::info!("Exclusive display released");
            }
            let _: () = msg_send![ns_window(self.window), setLevel: self.previous_level];
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use winit::{event::WindowEvent::*, keyboard::ModifiersState as Keys};

    #[test]
    fn shortcut_release_before_focus_loss_does_not_recapture() {
        let now = Instant::now();
        for key in [Keys::SUPER, Keys::CONTROL] {
            let held = Mode::Exclusive.on_event(&ModifiersChanged(key.into()), true, now);
            assert_eq!(held, Mode::ShortcutHeld);
            let waiting = held.on_event(&ModifiersChanged(Default::default()), true, now);
            assert_eq!(waiting, Mode::ResumeAt(now + RECAPTURE_DELAY));
            assert_eq!(waiting.on_event(&Focused(true), true, now), waiting);
            let away = waiting.on_event(&Focused(false), true, now);
            assert_eq!(
                away.on_event(&RedrawRequested, false, now + RECAPTURE_DELAY),
                away
            );
            assert_eq!(away.on_event(&Focused(true), false, now), Mode::Exclusive);
        }
    }

    #[test]
    fn delay_starts_after_last_modifier_and_restarts_on_another_shortcut() {
        let now = Instant::now();
        let later = now + RECAPTURE_DELAY;
        let held = Mode::Exclusive.on_event(
            &ModifiersChanged((Keys::SUPER | Keys::CONTROL).into()),
            true,
            now,
        );
        let held = held.on_event(&ModifiersChanged(Keys::CONTROL.into()), true, later);
        assert_eq!(held, Mode::ShortcutHeld);
        let release = ModifiersChanged(Default::default());
        let waiting = held.on_event(&release, true, later);
        let deadline = later + RECAPTURE_DELAY;
        assert_eq!(
            waiting.on_event(&RedrawRequested, true, deadline - Duration::from_millis(1)),
            waiting
        );
        assert_eq!(
            waiting.on_event(&RedrawRequested, true, deadline),
            Mode::Exclusive
        );
        let again = waiting.on_event(&ModifiersChanged(Keys::SUPER.into()), true, later);
        assert_eq!(
            again.on_event(&release, true, deadline),
            Mode::ResumeAt(deadline + RECAPTURE_DELAY)
        );
        let manual = Mode::Exclusive.toggle();
        assert_eq!(
            manual.on_event(&Focused(true), false, deadline),
            Mode::Desktop
        );
        assert_eq!(
            manual.on_event(&RedrawRequested, true, deadline),
            Mode::Desktop
        );
    }
}
