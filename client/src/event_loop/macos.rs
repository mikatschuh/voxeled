use std::{cell::Cell, rc::Rc};

use block2::ConcreteBlock;
use objc2::{class, msg_send, runtime::AnyObject};
use winit::{
    dpi::{PhysicalPosition, PhysicalSize},
    event::WindowEvent,
    platform::macos::WindowExtMacOS,
    window::{Fullscreen, Window},
};

use super::WindowMode;
mod capture;
use capture::Capture;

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
    capture_enabled: bool,
    hidden: bool,
    windowed: Option<WindowedState>,
    transition: Option<FullscreenTransition>,
}

impl Presentation {
    pub(super) fn set_capture(&mut self, enabled: bool) {
        self.capture_enabled = enabled;
        if !enabled {
            self.release();
        }
    }

    pub(super) fn request(&mut self, window: &Window, requested: WindowMode, capture: bool) {
        self.capture_enabled = capture;
        self.apply_mode(window, requested);
    }

    fn apply_mode(&mut self, window: &Window, requested: WindowMode) {
        self.release();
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
        if self.transition.is_some() {
            // Apply the latest config once AppKit has finished restoring the window.
            return;
        }
        let native = requested == WindowMode::Fullscreen;
        if native != window.fullscreen().is_some() {
            self.transition = Some(FullscreenTransition::observe(window, native));
            window.set_fullscreen(native.then(|| Fullscreen::Borderless(window.current_monitor())));
        } else if requested == WindowMode::Desktop {
            self.windowed = Some(prepare_desktop_window(window));
        }
    }

    pub(super) fn handle_event(&mut self, event: &WindowEvent) {
        if let WindowEvent::Occluded(hidden) = event {
            self.hidden = *hidden;
        }
        if matches!(
            event,
            WindowEvent::Occluded(true) | WindowEvent::Focused(false)
        ) {
            self.release();
        }
    }

    pub(super) fn after_draw(
        &mut self,
        window: &'static Window,
        requested: WindowMode,
        focused: bool,
        paused: bool,
    ) {
        if let Some(transition) = &self.transition {
            if !transition.done.get() {
                return;
            }
            self.transition = None;
            self.apply_mode(window, requested);
            if self.transition.is_some() {
                return;
            }
        }
        if self.hidden || !focused || requested == WindowMode::Windowed {
            return;
        }
        if requested == WindowMode::Fullscreen && window.fullscreen().is_none() {
            self.release();
            return;
        }
        if self.windowed.is_some() && !window.simple_fullscreen() {
            enter_desktop_fullscreen(window);
            return;
        }
        if paused {
            self.release();
        } else if self.capture_enabled && !Capture::update(&mut self.capture, window) {
            self.capture_enabled = false;
        }
    }

    pub(super) fn release(&mut self) {
        self.capture = None;
    }
}

// winit clears fullscreen() when the exit starts. Changing the style or
// capturing the display before AppKit finishes can leave the window in its old Space.
struct FullscreenTransition {
    observer: *mut AnyObject,
    done: Rc<Cell<bool>>,
}

impl FullscreenTransition {
    fn observe(window: &Window, entering: bool) -> Self {
        unsafe extern "C" {
            static NSWindowDidEnterFullScreenNotification: *mut AnyObject;
            static NSWindowDidExitFullScreenNotification: *mut AnyObject;
        }
        let done = Rc::new(Cell::new(false));
        let flag = done.clone();
        let callback = ConcreteBlock::new(move |_: *mut AnyObject| flag.set(true)).copy();
        // SAFETY: AppKit posts this window notification on the main thread.
        // The center retains the observer and block until removal in Drop.
        let observer = unsafe {
            let center: *mut AnyObject = msg_send![class!(NSNotificationCenter), defaultCenter];
            let name = if entering {
                NSWindowDidEnterFullScreenNotification
            } else {
                NSWindowDidExitFullScreenNotification
            };
            msg_send![center, addObserverForName: name
                object: ns_window(window) queue: std::ptr::null_mut::<AnyObject>()
                usingBlock: &*callback]
        };
        Self { observer, done }
    }
}

impl Drop for FullscreenTransition {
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
