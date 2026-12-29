use winit::{
    dpi::PhysicalSize,
    event::{Event, WindowEvent},
    event_loop::{ControlFlow, EventLoop, EventLoopWindowTarget},
    window::{CursorGrabMode, Window, WindowBuilder, WindowId},
};

use crate::config::WindowMode;
#[cfg(not(target_os = "macos"))]
use winit::window::Fullscreen;

pub trait EventHandler {
    fn new(target: &EventLoopWindowTarget<()>) -> (&'static Window, Self);
    fn window_settings(&self) -> (WindowMode, bool);
    fn paused(&self) -> bool;

    fn handle_event(&mut self, event: &Event<()>, own_window_id: WindowId);

    fn draw_frame(
        &mut self,
        window: &Window,
        focused: bool,
        control_flow: &EventLoopWindowTarget<()>,
    );

    fn reconfigure(&mut self);
    fn window_focus_changed(&mut self, window: &Window, focused: bool);
    fn resize_window(&mut self, new_size: PhysicalSize<u32>);
}

#[cfg(target_os = "macos")]
mod macos;

pub fn build_window(target: &EventLoopWindowTarget<()>, mode: WindowMode) -> &'static Window {
    let mut builder = WindowBuilder::new()
        .with_title("Voxeled")
        .with_transparent(false);
    if mode == WindowMode::Windowed {
        builder = builder.with_inner_size(PhysicalSize::new(2000, 2000));
    }
    #[cfg(target_os = "macos")]
    if mode == WindowMode::Desktop {
        // Set the Space policy before AppKit first orders the window onscreen.
        builder = builder.with_visible(false);
    }
    let window = builder.build(target).expect("create window");
    set_cursor_captured(&window, window.has_focus());
    Box::leak(Box::new(window))
}

pub fn set_cursor_captured(window: &Window, captured: bool) {
    let mode = if captured {
        CursorGrabMode::Locked
    } else {
        CursorGrabMode::None
    };
    window.set_cursor_grab(mode).expect("set cursor grab");
    window.set_cursor_visible(!captured);

    // On refocus winit may already cache the cursor as visible. Reset the
    // icon to force AppKit to refresh its cursor rectangles.
    #[cfg(target_os = "macos")]
    if !captured && window.has_focus() {
        window.set_cursor_icon(winit::window::CursorIcon::Default);
    }
}

#[cfg(not(target_os = "macos"))]
fn exclusive_fullscreen(monitor: Option<winit::monitor::MonitorHandle>) -> Fullscreen {
    if let Some(display) = &monitor {
        let size = display.size();
        if let Some(mode) = display
            .video_modes()
            .filter(|mode| mode.size() == size)
            .max_by_key(|mode| (mode.refresh_rate_millihertz(), mode.bit_depth()))
        {
            return Fullscreen::Exclusive(mode);
        }
    }
    log::warn!("No matching display mode, selecting fullscreen");
    Fullscreen::Borderless(monitor)
}

fn report_display(window: &Window) {
    if let Some(display) = window.current_monitor() {
        let size = display.size();
        let refresh = display
            .refresh_rate_millihertz()
            .map(|rate| format!("{:.3} Hz", rate as f64 / 1000.0))
            .unwrap_or_else(|| "unknown refresh rate".into());
        log::info!(
            "Display: {}x{}, {refresh}, {}x scale",
            size.width,
            size.height,
            display.scale_factor()
        );
    }
}

fn request_window_mode(
    window: &Window,
    (requested, capture): (WindowMode, bool),
    #[cfg(target_os = "macos")] presentation: &mut macos::Presentation,
) {
    log::info!("Window mode requested: {requested:?}");
    #[cfg(target_os = "macos")]
    presentation.request(window, requested, capture);
    #[cfg(not(target_os = "macos"))]
    window.set_fullscreen(match requested {
        WindowMode::Windowed => None,
        _ if capture => Some(exclusive_fullscreen(window.current_monitor())),
        _ => Some(Fullscreen::Borderless(window.current_monitor())),
    });
    report_display(window);
}

pub fn make_window<E: EventHandler>() {
    let event_loop = EventLoop::new().unwrap();
    let (window, mut handler) = E::new(&event_loop);
    #[cfg(target_os = "macos")]
    if std::env::var_os("VOX_UNCOALESCED").is_some() {
        macos::disable_mouse_coalescing();
    }
    let mut focused = window.has_focus();
    #[cfg(not(target_os = "macos"))]
    let mut applied = handler.window_settings();
    #[cfg(target_os = "macos")]
    let mut presentation = macos::Presentation::default();

    event_loop
        .run(|event, target| match event {
            Event::Resumed => {
                #[cfg(not(target_os = "macos"))]
                {
                    applied = handler.window_settings();
                }
                request_window_mode(
                    window,
                    handler.window_settings(),
                    #[cfg(target_os = "macos")]
                    &mut presentation,
                );
            }
            Event::WindowEvent { event, window_id } if window_id == window.id() => {
                #[cfg(target_os = "macos")]
                presentation.handle_event(&event);
                match event {
                    WindowEvent::Occluded(occluded) => {
                        target.set_control_flow(if occluded {
                            ControlFlow::Wait
                        } else {
                            ControlFlow::Poll
                        });
                        handler.reconfigure();
                    }
                    WindowEvent::Focused(has_focus) if focused != has_focus => {
                        focused = has_focus;
                        handler.window_focus_changed(window, focused);
                    }
                    WindowEvent::CloseRequested => target.exit(),
                    WindowEvent::Resized(size) => handler.resize_window(size),
                    WindowEvent::RedrawRequested => {
                        #[cfg(target_os = "macos")]
                        let (previous_mode, previous_capture) = handler.window_settings();
                        handler.draw_frame(window, focused, target);
                        let (mode, capture) = handler.window_settings();
                        #[cfg(target_os = "macos")]
                        {
                            if mode != previous_mode {
                                request_window_mode(window, (mode, capture), &mut presentation);
                            } else if capture != previous_capture {
                                presentation.set_capture(capture);
                            }
                            presentation.after_draw(window, mode, focused, handler.paused());
                        }
                        #[cfg(not(target_os = "macos"))]
                        {
                            let requested = (mode, capture && !handler.paused() && focused);
                            if requested != applied {
                                request_window_mode(window, requested);
                                applied = requested;
                            }
                        }
                        window.request_redraw();
                    }
                    _ if focused => {
                        handler.handle_event(&Event::WindowEvent { event, window_id }, window_id)
                    }
                    _ => {}
                }
            }
            Event::LoopExiting => {
                #[cfg(target_os = "macos")]
                presentation.release();
                #[cfg(not(target_os = "macos"))]
                if matches!(window.fullscreen(), Some(Fullscreen::Exclusive(_))) {
                    window.set_fullscreen(None);
                }
            }
            Event::Suspended => target.exit(),
            _ if focused => handler.handle_event(&event, window.id()),
            _ => {}
        })
        .expect("event loop failed");
}
