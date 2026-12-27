use std::{cell::Cell, rc::Rc, time::Instant};

use block2::ConcreteBlock;
use objc2::{class, msg_send, runtime::AnyObject};
use winit::{
    dpi::{PhysicalPosition, PhysicalSize},
    event::WindowEvent,
    keyboard::{Key, ModifiersState, NamedKey},
    platform::macos::WindowExtMacOS,
    window::{Fullscreen, Window},
};

use super::WindowMode;
mod capture;
use capture::{Capture, Mode};

pub(super) fn disable_mouse_coalescing() {
    // SAFETY: AppKit is initialized and we're on the main event-loop thread.
    unsafe {
        let _: () = msg_send![class!(NSEvent), setMouseCoalescingEnabled: false];
        let enabled: bool = msg_send![class!(NSEvent), isMouseCoalescingEnabled];
        log::info!("AppKit mouse coalescing enabled: {enabled}");
    }
}

#[derive(Default)]
pub(super) struct Presentation {
    capture: Option<Capture>,
    mode: Mode,
    hidden: bool,
    option_only: bool,
    windowed: Option<WindowedState>,
    exiting: Option<FullscreenExit>,
}

impl Presentation {
    pub(super) fn request(&mut self, window: &Window, requested: WindowMode) {
        self.release();
        self.mode = Mode::Desktop;
        if let Some(saved) = self.windowed.take() {
            if window.simple_fullscreen() {
                window.set_simple_fullscreen(false);
                // winit 0.29 restores the saved content rect as a frame, losing
                // a title bar's height on every trip through simple fullscreen.
                let _ = window.request_inner_size(saved.size);
                if let Some(position) = saved.position {
                    window.set_outer_position(position);
                }
            }
            // SAFETY: Restore the same NSWindow's saved collection behavior on the main thread.
            unsafe {
                let _: () = msg_send![ns_window(window), setCollectionBehavior: saved.behavior];
            }
        }
        if self.exiting.is_some() {
            // Apply the latest config once AppKit has finished restoring the window.
            return;
        }
        if requested == WindowMode::Fullscreen {
            window.set_fullscreen(Some(Fullscreen::Borderless(window.current_monitor())));
        } else if window.fullscreen().is_some() {
            self.exiting = Some(FullscreenExit::observe(window));
            window.set_fullscreen(None);
        } else if requested == WindowMode::Exclusive {
            self.mode = Mode::Exclusive;
            self.windowed = Some(prepare_desktop_window(window));
        }
    }

    pub(super) fn handle_event(&mut self, window: &Window, event: &WindowEvent, focused: bool) {
        self.mode = self.mode.on_event(event, focused, Instant::now());
        match event {
            WindowEvent::Occluded(hidden) => self.hidden = *hidden,
            WindowEvent::Focused(false) => self.option_only = false,
            WindowEvent::ModifiersChanged(keys) => {
                self.option_only = keys.state() == ModifiersState::ALT
            }
            WindowEvent::KeyboardInput { event, .. }
                if self.option_only
                    && focused
                    && window.simple_fullscreen()
                    && event.state.is_pressed()
                    && !event.repeat
                    && event.logical_key == Key::Named(NamedKey::Enter) =>
            {
                self.mode = self.mode.toggle();
            }
            _ => {}
        }
        if self.hidden
            || self.mode != Mode::Exclusive
            || matches!(event, WindowEvent::Focused(false))
        {
            self.release();
        }
    }

    pub(super) fn after_draw(
        &mut self,
        window: &'static Window,
        requested: WindowMode,
        focused: bool,
    ) {
        if self.exiting.as_ref().is_some_and(|exit| exit.done.get()) {
            self.exiting = None;
            self.request(window, requested);
            return;
        }
        if self.windowed.is_none() || self.hidden || !focused {
            return;
        }
        // Let AppKit place the titled window on a desktop before expanding it.
        if !window.simple_fullscreen() {
            enter_desktop_fullscreen(window);
            return;
        }
        if self.mode == Mode::Exclusive && !Capture::update(&mut self.capture, window) {
            self.mode = Mode::Desktop;
        }
    }

    pub(super) fn release(&mut self) {
        self.capture = None;
    }
}

// winit clears fullscreen() when the exit starts. Changing the style or
// capturing the display before AppKit finishes can leave the window in its old Space.
struct FullscreenExit {
    observer: *mut AnyObject,
    done: Rc<Cell<bool>>,
}

impl FullscreenExit {
    fn observe(window: &Window) -> Self {
        unsafe extern "C" {
            static NSWindowDidExitFullScreenNotification: *mut AnyObject;
        }
        let done = Rc::new(Cell::new(false));
        let flag = done.clone();
        let callback = ConcreteBlock::new(move |_: *mut AnyObject| flag.set(true)).copy();
        // SAFETY: AppKit posts this window notification on the main thread.
        // The center retains the observer and block until removal in Drop.
        let observer = unsafe {
            let center: *mut AnyObject = msg_send![class!(NSNotificationCenter), defaultCenter];
            msg_send![center, addObserverForName: NSWindowDidExitFullScreenNotification
                object: ns_window(window) queue: std::ptr::null_mut::<AnyObject>()
                usingBlock: &*callback]
        };
        Self { observer, done }
    }
}

impl Drop for FullscreenExit {
    fn drop(&mut self) {
        // SAFETY: Remove our own registered token from the same center.
        unsafe {
            let center: *mut AnyObject = msg_send![class!(NSNotificationCenter), defaultCenter];
            let _: () = msg_send![center, removeObserver: self.observer];
        }
    }
}

fn ns_window(window: &Window) -> *mut objc2::runtime::AnyObject {
    use raw_window_handle::{HasRawWindowHandle, RawWindowHandle};
    let RawWindowHandle::AppKit(handle) = window.raw_window_handle() else {
        unreachable!("expected an AppKit window");
    };
    handle.ns_window.cast()
}

struct WindowedState {
    behavior: usize,
    size: PhysicalSize<u32>,
    position: Option<PhysicalPosition<i32>>,
}

fn prepare_desktop_window(window: &Window) -> WindowedState {
    // Set the Space policy before AppKit first orders the window onscreen.
    // Keep it managed by Mission Control, outside native fullscreen groups.
    const MANAGED: usize = 1 << 2;
    const FULL_SCREEN_NONE: usize = 1 << 9;
    // SAFETY: The event-loop thread owns this live NSWindow. AppKit's
    // NSWindowCollectionBehavior is an NSUInteger.
    let original = unsafe {
        let original: usize = msg_send![ns_window(window), collectionBehavior];
        let _: () = msg_send![ns_window(window), setCollectionBehavior: MANAGED | FULL_SCREEN_NONE];
        original
    };
    if window.is_visible() == Some(false) {
        window.set_visible(true);
    }
    WindowedState {
        behavior: original,
        size: window.inner_size(),
        position: window.outer_position().ok(),
    }
}

fn enter_desktop_fullscreen(window: &Window) {
    if !window.set_simple_fullscreen(true) {
        log::warn!("Could not enter desktop fullscreen");
        return;
    }
    // Simple fullscreen uses auto-hide, which reveals the bars at screen edges.
    // AppKit applies these options only while our application is active.
    const HIDE_DOCK: usize = 1 << 1;
    const HIDE_MENU_BAR: usize = 1 << 3;
    // SAFETY: Called on the main event-loop thread after AppKit startup.
    // NSApplicationPresentationOptions is an NSUInteger.
    unsafe {
        let app: *mut AnyObject = msg_send![class!(NSApplication), sharedApplication];
        let _: () = msg_send![app, setPresentationOptions: HIDE_DOCK | HIDE_MENU_BAR];
    }
}
