use std::{cell::Cell, rc::Rc};

use block2::ConcreteBlock;
use core_graphics::event::{CGEventField, CGEventType, EventField};
use objc2::{Encoding, RefEncode, class, msg_send, rc::Id, runtime::AnyObject};

pub(super) struct MouseWheel {
    monitor: Id<AnyObject>,
    pending: Rc<Cell<isize>>,
}

impl MouseWheel {
    pub(super) fn open() -> Result<Self, &'static str> {
        // SAFETY: AppKit delivers local events on the main thread. Rc also keeps
        // removal and reads of the pending count on that same thread.
        let main_thread: bool = unsafe { msg_send![class!(NSThread), isMainThread] };
        if !main_thread {
            return Err("The mouse wheel monitor requires the main thread");
        }

        let pending = Rc::new(Cell::new(0isize));
        let steps = pending.clone();
        let callback = ConcreteBlock::new(move |event: *mut AnyObject| {
            // SAFETY: The monitor mask restricts this callback to live scroll events.
            let ticks = unsafe { wheel_ticks(event) };
            steps.set(steps.get().saturating_add(ticks));
            event
        })
        .copy();

        let mask = 1usize << CGEventType::ScrollWheel as u32;
        // SAFETY: AppKit copies the block. Retain the returned token until removal.
        let monitor = unsafe {
            let token: *mut AnyObject = msg_send![class!(NSEvent),
                addLocalMonitorForEventsMatchingMask: mask handler: &*callback];
            Id::retain(token)
        }
        .ok_or("Could not install the local mouse wheel monitor")?;
        Ok(Self { monitor, pending })
    }

    pub(super) fn take_steps(&self) -> isize {
        self.pending.take()
    }
}

impl Drop for MouseWheel {
    fn drop(&mut self) {
        // SAFETY: This is the token returned by our main-thread registration.
        unsafe {
            let _: () = msg_send![class!(NSEvent), removeMonitor: &*self.monitor];
        }
    }
}

// NSEvent lends its CGEventRef for the duration of the callback.
#[repr(C)]
struct EventRef {
    _opaque: [u8; 0],
}

unsafe impl RefEncode for EventRef {
    const ENCODING_REF: Encoding = Encoding::Pointer(&Encoding::Struct("__CGEvent", &[]));
}

#[link(name = "CoreGraphics", kind = "framework")]
unsafe extern "C" {
    fn CGEventGetIntegerValueField(event: *const EventRef, field: CGEventField) -> i64;
}

unsafe fn wheel_ticks(event: *mut AnyObject) -> isize {
    // SAFETY: The caller supplies an NSEventTypeScrollWheel event. Its window
    // and borrowed Core Graphics event are used only during this callback.
    unsafe {
        let window: *mut AnyObject = msg_send![event, window];
        if window.is_null() || !msg_send![window, isKeyWindow] {
            return 0;
        }
        let cg_event: *const EventRef = msg_send![event, CGEvent];
        if cg_event.is_null() {
            return 0;
        }
        let continuous =
            CGEventGetIntegerValueField(cg_event, EventField::SCROLL_WHEEL_EVENT_IS_CONTINUOUS);
        let vertical =
            CGEventGetIntegerValueField(cg_event, EventField::SCROLL_WHEEL_EVENT_DELTA_AXIS_1);
        let inverted: bool = msg_send![event, isDirectionInvertedFromDevice];
        discrete_ticks(continuous != 0, vertical as isize, inverted)
    }
}

fn discrete_ticks(continuous: bool, vertical: isize, inverted: bool) -> isize {
    if continuous {
        return 0;
    }
    if inverted {
        vertical.saturating_neg()
    } else {
        vertical
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_physical_direction_and_multiple_ticks() {
        assert_eq!(discrete_ticks(false, 3, false), 3);
        assert_eq!(discrete_ticks(false, -3, true), 3);
        assert_eq!(discrete_ticks(false, -1, false), -1);
    }

    #[test]
    fn ignores_continuous_and_horizontal_scroll() {
        assert_eq!(discrete_ticks(true, 5, false), 0);
        assert_eq!(discrete_ticks(false, 0, true), 0);
    }
}
