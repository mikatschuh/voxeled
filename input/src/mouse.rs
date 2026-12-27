use std::{
    ffi::{c_char, c_void},
    sync::{Arc, Mutex},
};

use block2::{Block, ConcreteBlock};
use glam::Vec2;
use objc2::{
    msg_send,
    rc::Id,
    runtime::{AnyClass, AnyObject},
};

#[link(name = "GameController", kind = "framework")]
unsafe extern "C" {}

unsafe extern "C" {
    fn dispatch_queue_create(label: *const c_char, attr: *const c_void) -> *mut AnyObject;
}

type MotionBlock = Block<(*mut AnyObject, f32, f32), ()>;

pub(super) struct Mouse {
    device: Id<AnyObject>,
    previous_queue: Id<AnyObject>,
    pending: Arc<Mutex<(Vec2, usize)>>,
    trace: bool,
}

impl Mouse {
    // GameController discovers devices asynchronously, including after hotplug.
    pub(super) fn sample(slot: &mut Option<Self>) -> Option<Vec2> {
        let class = AnyClass::get("GCMouse")?;
        // SAFETY: Access the current device on the main thread. The array and
        // its elements remain alive for the duration of this autorelease pool.
        let device: *mut AnyObject = unsafe {
            let current: *mut AnyObject = msg_send![class, current];
            if current.is_null() {
                let mice: *mut AnyObject = msg_send![class, mice];
                msg_send![mice, firstObject]
            } else {
                current
            }
        };
        if slot
            .as_ref()
            .is_none_or(|m| Id::as_ptr(&m.device) != device)
        {
            *slot = None;
            // SAFETY: Retain the selected GCMouse across redraws.
            *slot = Self::attach(unsafe { Id::retain(device) }?);
        }
        let mouse = slot.as_ref()?;
        let (delta, count) = std::mem::take(&mut *mouse.pending.lock().ok()?);
        if mouse.trace {
            println!("native {count} {} {}", delta.x, delta.y);
        }
        Some(delta)
    }

    fn attach(device: Id<AnyObject>) -> Option<Self> {
        let pending = Arc::new(Mutex::new((Vec2::ZERO, 0usize)));
        let motion = pending.clone();
        let callback = ConcreteBlock::new(move |_: *mut AnyObject, x: f32, y: f32| {
            if let Ok(mut sample) = motion.lock() {
                // GameController's positive Y points up, winit's points down.
                sample.0 += Vec2::new(x, -y);
                sample.1 += 1;
            }
        })
        .copy();
        // SAFETY: GCMouse retains its queue and copies the block. The callback
        // touches only shared Rust data, including during teardown.
        unsafe {
            let input: *mut AnyObject = msg_send![&*device, mouseInput];
            if input.is_null() {
                return None;
            }
            let old: *mut AnyObject = msg_send![&*device, handlerQueue];
            let previous_queue = Id::retain(old)?;
            let queue = Id::new(dispatch_queue_create(
                c"vox.mouse".as_ptr(),
                std::ptr::null(),
            ))?;
            let _: () = msg_send![&*device, setHandlerQueue: &*queue];
            let _: () = msg_send![input, setMouseMovedHandler: &*callback];
            log::info!("Using GameController mouse motion");
            Some(Self {
                device,
                previous_queue,
                pending,
                trace: std::env::var_os("VOX_TIMING").is_some(),
            })
        }
    }
}

impl Drop for Mouse {
    fn drop(&mut self) {
        // SAFETY: Both the device and its original queue are retained by self.
        unsafe {
            let input: *mut AnyObject = msg_send![&*self.device, mouseInput];
            if !input.is_null() {
                let _: () = msg_send![input, setMouseMovedHandler: std::ptr::null::<MotionBlock>()];
            }
            let _: () = msg_send![&*self.device, setHandlerQueue: &*self.previous_queue];
        }
    }
}
