use std::{cell::Cell, ffi::c_void, ptr::NonNull, rc::Rc};

use objc2_core_foundation::{
    CFDictionary, CFNumber, CFRetained, CFRunLoop, CFString, kCFRunLoopCommonModes,
};
use objc2_io_kit::{
    IOHIDAccessType, IOHIDCheckAccess, IOHIDManager, IOHIDRequestType, IOHIDValue,
    kHIDPage_GenericDesktop, kHIDUsage_GD_Mouse, kHIDUsage_GD_Wheel, kIOHIDDeviceUsageKey,
    kIOHIDDeviceUsagePageKey, kIOHIDElementUsageKey, kIOHIDElementUsagePageKey,
    kIOHIDOptionsTypeNone,
};

const ADJUSTMENT_PER_NOTCH: f32 = 0.025;

pub(super) struct MouseWheel {
    manager: CFRetained<IOHIDManager>,
    run_loop: CFRetained<CFRunLoop>,
    mode: &'static CFString,
    steps: Rc<WheelSteps>,
}

impl MouseWheel {
    pub(super) fn open() -> Result<Self, String> {
        let run_loop = CFRunLoop::main().ok_or("Main run loop is unavailable")?;
        if !CFRunLoop::current().is_some_and(|current| std::ptr::eq(&*current, &*run_loop)) {
            return Err("Mouse wheel must be initialized on the main run loop".into());
        }
        // SAFETY: Core Foundation exports this process-lifetime constant.
        let mode =
            unsafe { kCFRunLoopCommonModes }.ok_or("Common run loop modes are unavailable")?;
        if IOHIDCheckAccess(IOHIDRequestType::ListenEvent) != IOHIDAccessType::Granted {
            return Err(
                "Mouse wheel access is unavailable. Allow Input Monitoring for the client in macOS System Settings, then restart it."
                    .into(),
            );
        }

        let manager = IOHIDManager::new(None, kIOHIDOptionsTypeNone);
        let mouse = usage_match(
            kIOHIDDeviceUsagePageKey,
            kIOHIDDeviceUsageKey,
            kHIDUsage_GD_Mouse,
        );
        let wheel = usage_match(
            kIOHIDElementUsagePageKey,
            kIOHIDElementUsageKey,
            kHIDUsage_GD_Wheel,
        );
        // SAFETY: The dictionaries contain Core Foundation strings and numeric HID usages.
        unsafe {
            manager.set_device_matching(Some(mouse.as_opaque()));
            manager.set_input_value_matching(Some(wheel.as_opaque()));
        }
        let status = manager.open(kIOHIDOptionsTypeNone);
        if status != 0 {
            manager.close(kIOHIDOptionsTypeNone);
            return Err(format!(
                "Could not open mouse wheel input (IOKit error {status:#x})"
            ));
        }

        let steps = Rc::new(WheelSteps::default());
        // SAFETY: The callback runs on this thread's run loop. The Rc keeps the context
        // alive until Drop unschedules the manager and unregisters the callback.
        unsafe {
            manager.register_input_value_callback(
                Some(wheel_input),
                Rc::as_ptr(&steps).cast_mut().cast(),
            );
            manager.schedule_with_run_loop(&run_loop, mode);
        }
        Ok(Self {
            manager,
            run_loop,
            mode,
            steps,
        })
    }

    pub(super) fn set_active(&self, active: bool) {
        self.steps.set_active(active);
    }

    pub(super) fn adjustment(&self) -> f32 {
        self.steps.adjustment()
    }

    pub(super) fn clear(&self) {
        self.steps.clear();
    }
}

impl Drop for MouseWheel {
    fn drop(&mut self) {
        // SAFETY: The Rc makes this type thread-bound, so teardown runs on the same thread
        // as registration. The context remains alive throughout teardown.
        unsafe {
            self.manager
                .unschedule_from_run_loop(&self.run_loop, self.mode);
            self.manager
                .register_input_value_callback(None, std::ptr::null_mut());
        }
        self.manager.close(kIOHIDOptionsTypeNone);
    }
}

fn usage_match(
    page_key: &std::ffi::CStr,
    usage_key: &std::ffi::CStr,
    usage: u32,
) -> CFRetained<CFDictionary<CFString, CFNumber>> {
    CFDictionary::from_slices(
        &[
            &*CFString::from_str(page_key.to_str().expect("ASCII IOKit key")),
            &*CFString::from_str(usage_key.to_str().expect("ASCII IOKit key")),
        ],
        &[
            &*CFNumber::new_i32(kHIDPage_GenericDesktop as i32),
            &*CFNumber::new_i32(usage as i32),
        ],
    )
}

unsafe extern "C-unwind" fn wheel_input(
    context: *mut c_void,
    status: i32,
    _sender: *mut c_void,
    value: NonNull<IOHIDValue>,
) {
    if status != 0 {
        return;
    }
    // SAFETY: IOKit provides a live input value for this callback. The context points
    // to the WheelSteps retained by MouseWheel for the lifetime of the registration.
    let (steps, value) = unsafe { (&*context.cast::<WheelSteps>(), value.as_ref()) };
    let element = value.element();
    if element.usage_page() == kHIDPage_GenericDesktop
        && element.usage() == kHIDUsage_GD_Wheel
        && element.is_relative()
    {
        steps.record(value.integer_value());
    }
}

#[derive(Default)]
struct WheelSteps {
    active: Cell<bool>,
    pending: Cell<isize>,
}

impl WheelSteps {
    fn set_active(&self, active: bool) {
        self.active.set(active);
        self.clear();
    }

    fn clear(&self) {
        self.pending.set(0);
    }

    fn record(&self, count: isize) {
        if self.active.get() {
            self.pending.set(self.pending.get().saturating_add(count));
        }
    }

    fn adjustment(&self) -> f32 {
        // Preserve the vertical sign used by the camera's original wheel handler.
        -(self.pending.get() as f32) * ADJUSTMENT_PER_NOTCH
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preserves_signed_counts_and_accumulates_reports() {
        let steps = WheelSteps::default();
        steps.set_active(true);
        steps.record(1);
        assert_eq!(steps.adjustment(), -ADJUSTMENT_PER_NOTCH);
        steps.record(-3);
        assert_eq!(steps.adjustment(), 2.0 * ADJUSTMENT_PER_NOTCH);
        steps.record(2);
        assert_eq!(steps.adjustment(), 0.0);
        steps.record(3);
        steps.clear();
        assert_eq!(steps.adjustment(), 0.0);
    }

    #[test]
    fn clears_pending_steps_when_gameplay_becomes_inactive() {
        let steps = WheelSteps::default();
        steps.record(1);
        steps.set_active(true);
        assert_eq!(steps.adjustment(), 0.0);
        steps.record(2);
        steps.set_active(false);
        assert_eq!(steps.adjustment(), 0.0);
        steps.record(3);
        steps.set_active(true);
        assert_eq!(steps.adjustment(), 0.0);
        steps.record(-1);
        assert_eq!(steps.adjustment(), ADJUSTMENT_PER_NOTCH);
    }
}
