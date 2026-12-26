use winit::{
    dpi::PhysicalSize,
    window::{self, WindowId},
};

/// A window wrapper that tracks OS focus and controls cursor capture.
pub struct Window<'a> {
    pub(super) window: &'a window::Window,
    focused: bool,
    size: PhysicalSize<u32>,
    /// Width / height
    pub aspect_ratio: f32,
}
impl<'a> Window<'a> {
    pub fn from(window: &'a window::Window) -> Window<'a> {
        let size = window.inner_size();
        let window = Self {
            focused: window.has_focus(),
            size,
            aspect_ratio: size.width as f32 / size.height as f32,
            window,
        };
        window.set_cursor_captured(window.focused);
        window
    }

    pub fn focused(&self) -> bool {
        self.focused
    }

    pub fn set_focus(&mut self, focused: bool) {
        self.focused = focused;
    }

    pub fn set_cursor_captured(&self, captured: bool) {
        let mode = if captured {
            window::CursorGrabMode::Locked
        } else {
            window::CursorGrabMode::None
        };
        self.window.set_cursor_grab(mode).unwrap();
        self.window.set_cursor_visible(!captured);

        // On refocus, winit may already cache the cursor as visible from focus
        // loss. Resetting the icon forces AppKit to refresh the cursor rects.
        #[cfg(target_os = "macos")]
        if self.focused && !captured {
            self.window.set_cursor_icon(window::CursorIcon::Default);
        }
    }

    /// Sets the window size.
    pub fn resize(&mut self, new_size: PhysicalSize<u32>) {
        self.aspect_ratio = new_size.width as f32 / new_size.height as f32;
        self.size = new_size;
    }

    /// Wraps `winit::window::Window::id()`.
    pub fn id(&self) -> WindowId {
        self.window.id()
    }

    /// Wraps `winit::window::Window::request_redraw()`.
    pub fn request_redraw(&self) {
        self.window.request_redraw()
    }
}
