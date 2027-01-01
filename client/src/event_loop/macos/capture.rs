//! We verified that display capture results in way more consistent frame times

use super::ns_window;
use core_graphics::display::{
    CGDisplay, CGDisplayCapture, CGDisplayRelease, CGShieldingWindowLevel,
};
use objc2::msg_send;
use winit::{platform::macos::MonitorHandleExtMacOS, window::Window};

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
        let monitor = window
            .current_monitor()
            .filter(|monitor| window.has_focus() && window.inner_size() == monitor.size());
        let id = monitor.map(|monitor| monitor.native_id());
        if slot.as_ref().map(|capture| capture.display) != id {
            *slot = None;
            if let Some(id) = id {
                *slot = Self::acquire(window, id);
                if slot.is_none() {
                    log::warn!("Exclusive capture unavailable, keeping fullscreen");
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
