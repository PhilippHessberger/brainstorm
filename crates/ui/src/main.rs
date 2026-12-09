use brainstorm_core::CanvasState;
use brainstorm_renderer::gpu::GpuRenderer;
use gtk4::gdk;
use gtk4::prelude::*;
use gtk4::{
    glib, Application, ApplicationWindow, Button, EventControllerKey, EventControllerMotion,
    EventControllerScroll, EventControllerScrollFlags, GLArea, GestureDrag, GestureStylus,
    GestureZoom, HeaderBar, Label,
};
use std::cell::{Cell, RefCell};
use std::rc::Rc;

const APP_ID: &str = "com.github.phil.brainstorm";
const PEN_SCREEN_WIDTH: f64 = 4.0;

struct GpuState {
    renderer: GpuRenderer,
    _gl_libs: Vec<libloading::Library>,
}

fn is_pointer_fallback(gesture: &GestureDrag) -> bool {
    gesture.device().is_some_and(|device| {
        matches!(
            device.source(),
            gdk::InputSource::Mouse | gdk::InputSource::Touchpad
        )
    })
}

fn format_zoom(zoom: f64) -> String {
    if zoom >= 1e4 || (zoom > 0.0 && zoom <= 1e-3) {
        format!("{:.1e}x", zoom)
    } else if zoom >= 10.0 {
        format!("{:.1}x", zoom)
    } else if zoom >= 1.0 {
        format!("{:.2}x", zoom)
    } else {
        format!("{:.4}x", zoom)
    }
}

fn main() {
    let app = Application::builder().application_id(APP_ID).build();

    app.connect_activate(build_ui);
    app.run();
}

fn build_ui(app: &Application) {
    let canvas_state = Rc::new(RefCell::new(CanvasState::new()));
    let space_held = Rc::new(Cell::new(false));
    let last_cursor = Rc::new(Cell::new((550.0, 375.0)));
    let last_pan_offset = Rc::new(Cell::new((0.0, 0.0)));
    let last_zoom_scale = Rc::new(Cell::new(1.0));
    let gpu_state: Rc<RefCell<Option<GpuState>>> = Rc::new(RefCell::new(None));

    let window = ApplicationWindow::builder()
        .application(app)
        .title("Brainstorm – GPU Infinite Canvas")
        .default_width(1100)
        .default_height(750)
        .build();

    let header_bar = HeaderBar::new();
    window.set_titlebar(Some(&header_bar));

    let clear_button = Button::with_label("Clear");
    header_bar.pack_start(&clear_button);

    let reset_view_button = Button::with_label("Reset View");
    header_bar.pack_start(&reset_view_button);

    let status_label = Label::new(Some(
        "Source: None | Pressure: 0.00 | Zoom: 1.00x | Strokes: 0",
    ));
    header_bar.pack_end(&status_label);

    let gl_area = GLArea::new();
    gl_area.set_hexpand(true);
    gl_area.set_vexpand(true);
    gl_area.set_required_version(3, 3);
    gl_area.set_auto_render(true);
    window.set_child(Some(&gl_area));

    // GLArea realize
    {
        let gpu_state = Rc::clone(&gpu_state);
        gl_area.connect_realize(move |area| {
            area.make_current();
            if let Some(err) = area.error() {
                eprintln!("GLArea error: {err}");
                return;
            }

            let mut gl_libs = Vec::new();
            let egl_lib = unsafe { libloading::Library::new("libEGL.so.1") }.ok();
            let gl_lib = unsafe { libloading::Library::new("libGL.so.1") }.ok();

            type GetProcAddrFn =
                unsafe extern "C" fn(*const std::ffi::c_char) -> *const std::ffi::c_void;

            let egl_get_proc: Option<GetProcAddrFn> = egl_lib.as_ref().and_then(|lib| unsafe {
                lib.get::<GetProcAddrFn>(b"eglGetProcAddress\0")
                    .ok()
                    .map(|s| *s)
            });
            let glx_get_proc: Option<GetProcAddrFn> = gl_lib.as_ref().and_then(|lib| unsafe {
                lib.get::<GetProcAddrFn>(b"glXGetProcAddress\0")
                    .ok()
                    .map(|s| *s)
            });

            let gl = unsafe {
                glow::Context::from_loader_function(|name| {
                    let Ok(c_name) = std::ffi::CString::new(name) else {
                        return std::ptr::null();
                    };
                    if let Some(get_proc) = egl_get_proc {
                        let ptr = get_proc(c_name.as_ptr());
                        if !ptr.is_null() {
                            return ptr;
                        }
                    }
                    if let Some(get_proc) = glx_get_proc {
                        let ptr = get_proc(c_name.as_ptr());
                        if !ptr.is_null() {
                            return ptr;
                        }
                    }
                    if let Some(lib) = gl_lib.as_ref() {
                        if let Ok(sym) =
                            lib.get::<unsafe extern "C" fn()>(c_name.as_bytes_with_nul())
                        {
                            return *sym as *const std::ffi::c_void;
                        }
                    }
                    std::ptr::null()
                })
            };

            if let Some(lib) = egl_lib {
                gl_libs.push(lib);
            }
            if let Some(lib) = gl_lib {
                gl_libs.push(lib);
            }

            match unsafe { GpuRenderer::new(gl) } {
                Ok(renderer) => {
                    gpu_state.borrow_mut().replace(GpuState {
                        renderer,
                        _gl_libs: gl_libs,
                    });
                }
                Err(e) => {
                    eprintln!("Failed to init GPU renderer: {e}");
                }
            }
        });
    }

    // GLArea render
    {
        let canvas_state = Rc::clone(&canvas_state);
        let gpu_state = Rc::clone(&gpu_state);
        gl_area.connect_render(move |area, _context| {
            let vw = area.width() as f64;
            let vh = area.height() as f64;
            let scale = area.scale_factor();

            if vw > 0.0 && vh > 0.0 {
                if let Some(gpu) = gpu_state.borrow_mut().as_mut() {
                    gpu.renderer.render(&canvas_state.borrow(), vw, vh, scale);
                }
            }
            glib::Propagation::Stop
        });
    }

    // GLArea unrealize
    {
        let gpu_state = Rc::clone(&gpu_state);
        gl_area.connect_unrealize(move |area| {
            area.make_current();
            if area.error().is_none() {
                if let Some(gpu) = gpu_state.borrow_mut().take() {
                    unsafe {
                        gpu.renderer.destroy();
                    }
                }
            }
        });
    }

    // Clear button callback
    {
        let canvas_state = Rc::clone(&canvas_state);
        let gl_area = gl_area.clone();
        let status_label = status_label.clone();
        clear_button.connect_clicked(move |_| {
            canvas_state.borrow_mut().clear();
            gl_area.queue_render();
            status_label.set_text("Source: None | Pressure: 0.00 | Zoom: 1.00x | Strokes: 0");
        });
    }

    // Reset View button callback
    {
        let canvas_state = Rc::clone(&canvas_state);
        let gl_area = gl_area.clone();
        let status_label = status_label.clone();
        reset_view_button.connect_clicked(move |_| {
            let mut state = canvas_state.borrow_mut();
            state.camera.reset();
            let zoom = state.camera.zoom;
            let strokes_count = state.strokes.len();
            drop(state);
            gl_area.queue_render();
            status_label.set_text(&format!(
                "Source: None | Pressure: 0.00 | Zoom: {} | Strokes: {}",
                format_zoom(zoom),
                strokes_count
            ));
        });
    }

    // Stylus Gesture
    let stylus = GestureStylus::new();
    {
        let gl_area_prox = gl_area.clone();
        stylus.connect_proximity(move |_gesture, _x, _y| {
            gl_area_prox.set_cursor_from_name(Some("none"));
        });
    }

    {
        let canvas_state = Rc::clone(&canvas_state);
        let gl_area = gl_area.clone();
        let status_label = status_label.clone();

        stylus.connect_down(move |gesture, x, y| {
            gl_area.set_cursor_from_name(Some("none"));
            let pressure = gesture.axis(gdk::AxisUse::Pressure).unwrap_or(0.5) as f32;

            let state = canvas_state.borrow();
            let vw = gl_area.width() as f64;
            let vh = gl_area.height() as f64;
            let world_pt = state.camera.screen_to_world(x, y, vw, vh);
            let zoom = state.camera.zoom;
            drop(state);

            let world_width = PEN_SCREEN_WIDTH / zoom;
            canvas_state
                .borrow_mut()
                .begin_stroke(world_width, world_pt, pressure);

            let stroke_count = canvas_state.borrow().strokes.len() + 1;
            status_label.set_text(&format!(
                "Source: Stylus | Pressure: {:.2} | Zoom: {} | Strokes: {}",
                pressure,
                format_zoom(zoom),
                stroke_count
            ));

            gl_area.queue_render();
        });
    }

    {
        let canvas_state = Rc::clone(&canvas_state);
        let gl_area = gl_area.clone();
        let status_label = status_label.clone();

        stylus.connect_motion(move |gesture, x, y| {
            let pressure = gesture.axis(gdk::AxisUse::Pressure).unwrap_or(0.5) as f32;

            let state = canvas_state.borrow();
            let vw = gl_area.width() as f64;
            let vh = gl_area.height() as f64;
            let world_pt = state.camera.screen_to_world(x, y, vw, vh);
            let zoom = state.camera.zoom;
            drop(state);

            canvas_state.borrow_mut().append_point(world_pt, pressure);

            let stroke_count = canvas_state.borrow().strokes.len();
            status_label.set_text(&format!(
                "Source: Stylus | Pressure: {:.2} | Zoom: {} | Strokes: {}",
                pressure,
                format_zoom(zoom),
                stroke_count
            ));

            gl_area.queue_render();
        });
    }

    {
        let canvas_state = Rc::clone(&canvas_state);
        let gl_area = gl_area.clone();
        let status_label = status_label.clone();

        stylus.connect_up(move |gesture, x, y| {
            let pressure = gesture.axis(gdk::AxisUse::Pressure).unwrap_or(0.5) as f32;
            let state = canvas_state.borrow();
            let vw = gl_area.width() as f64;
            let vh = gl_area.height() as f64;
            let world_pt = state.camera.screen_to_world(x, y, vw, vh);
            let zoom = state.camera.zoom;
            drop(state);

            {
                let mut c = canvas_state.borrow_mut();
                c.append_point(world_pt, pressure);
                c.end_stroke();
            }

            let stroke_count = canvas_state.borrow().strokes.len();
            status_label.set_text(&format!(
                "Source: Stylus | Pressure: {:.2} | Zoom: {} | Strokes: {}",
                pressure,
                format_zoom(zoom),
                stroke_count
            ));

            gl_area.queue_render();
        });
    }

    gl_area.add_controller(stylus);

    // Mouse Fallback & Panning GestureDrag
    let drag = GestureDrag::new();
    drag.set_button(0);

    {
        let canvas_state = Rc::clone(&canvas_state);
        let gl_area = gl_area.clone();
        let status_label = status_label.clone();
        let space_held = Rc::clone(&space_held);
        let last_pan_offset = Rc::clone(&last_pan_offset);

        drag.connect_drag_begin(move |gesture, x, y| {
            if !is_pointer_fallback(gesture) {
                return;
            }

            let button = gesture.current_button();
            let is_panning = button == 2 || button == 3 || space_held.get();

            if is_panning {
                last_pan_offset.set((0.0, 0.0));
            } else {
                let state = canvas_state.borrow();
                let vw = gl_area.width() as f64;
                let vh = gl_area.height() as f64;
                let world_pt = state.camera.screen_to_world(x, y, vw, vh);
                let zoom = state.camera.zoom;
                drop(state);

                let world_width = PEN_SCREEN_WIDTH / zoom;
                canvas_state
                    .borrow_mut()
                    .begin_stroke(world_width, world_pt, 0.5);

                let stroke_count = canvas_state.borrow().strokes.len() + 1;
                status_label.set_text(&format!(
                    "Source: Mouse | Pressure: 0.50 | Zoom: {} | Strokes: {}",
                    format_zoom(zoom),
                    stroke_count
                ));
                gl_area.queue_render();
            }
        });
    }

    {
        let canvas_state = Rc::clone(&canvas_state);
        let gl_area = gl_area.clone();
        let space_held = Rc::clone(&space_held);
        let last_pan_offset = Rc::clone(&last_pan_offset);

        drag.connect_drag_update(move |gesture, offset_x, offset_y| {
            if !is_pointer_fallback(gesture) {
                return;
            }

            let button = gesture.current_button();
            let is_panning = button == 2 || button == 3 || space_held.get();

            if is_panning {
                let (prev_x, prev_y) = last_pan_offset.get();
                let dx = offset_x - prev_x;
                let dy = offset_y - prev_y;
                last_pan_offset.set((offset_x, offset_y));

                canvas_state.borrow_mut().camera.pan_screen_delta(dx, dy);
                gl_area.queue_render();
            } else if let Some((start_x, start_y)) = gesture.start_point() {
                let x = start_x + offset_x;
                let y = start_y + offset_y;

                let state = canvas_state.borrow();
                let vw = gl_area.width() as f64;
                let vh = gl_area.height() as f64;
                let world_pt = state.camera.screen_to_world(x, y, vw, vh);
                drop(state);

                canvas_state.borrow_mut().append_point(world_pt, 0.5);
                gl_area.queue_render();
            }
        });
    }

    {
        let canvas_state = Rc::clone(&canvas_state);
        let gl_area = gl_area.clone();
        let status_label = status_label.clone();
        let space_held = Rc::clone(&space_held);

        drag.connect_drag_end(move |gesture, offset_x, offset_y| {
            if !is_pointer_fallback(gesture) {
                return;
            }

            let button = gesture.current_button();
            let is_panning = button == 2 || button == 3 || space_held.get();

            if !is_panning {
                if let Some((start_x, start_y)) = gesture.start_point() {
                    let x = start_x + offset_x;
                    let y = start_y + offset_y;

                    let state = canvas_state.borrow();
                    let vw = gl_area.width() as f64;
                    let vh = gl_area.height() as f64;
                    let world_pt = state.camera.screen_to_world(x, y, vw, vh);
                    let zoom = state.camera.zoom;
                    drop(state);

                    {
                        let mut c = canvas_state.borrow_mut();
                        c.append_point(world_pt, 0.5);
                        c.end_stroke();
                    }

                    let stroke_count = canvas_state.borrow().strokes.len();
                    status_label.set_text(&format!(
                        "Source: Mouse | Pressure: 0.50 | Zoom: {} | Strokes: {}",
                        format_zoom(zoom),
                        stroke_count
                    ));

                    gl_area.queue_render();
                }
            }
        });
    }

    gl_area.add_controller(drag);

    // Scroll Zoom (EventControllerScroll)
    let scroll = EventControllerScroll::new(EventControllerScrollFlags::VERTICAL);
    {
        let canvas_state = Rc::clone(&canvas_state);
        let gl_area = gl_area.clone();
        let status_label = status_label.clone();
        let last_cursor = Rc::clone(&last_cursor);

        scroll.connect_scroll(move |_controller, _dx, dy| {
            let factor = 1.15_f64.powf(-dy);
            let vw = gl_area.width() as f64;
            let vh = gl_area.height() as f64;
            let (cx, cy) = last_cursor.get();

            let mut state = canvas_state.borrow_mut();
            state.camera.zoom_at_screen_point(factor, cx, cy, vw, vh);
            let zoom = state.camera.zoom;
            let stroke_count = state.strokes.len();
            drop(state);

            gl_area.queue_render();
            status_label.set_text(&format!(
                "Source: Mouse/Scroll | Pressure: 0.00 | Zoom: {} | Strokes: {}",
                format_zoom(zoom),
                stroke_count
            ));

            glib::Propagation::Stop
        });
    }
    gl_area.add_controller(scroll);

    // Pinch-to-Zoom (GestureZoom)
    let zoom_gesture = GestureZoom::new();
    {
        let last_zoom_scale = Rc::clone(&last_zoom_scale);
        zoom_gesture.connect_begin(move |_gesture, _seq| {
            last_zoom_scale.set(1.0);
        });
    }

    {
        let canvas_state = Rc::clone(&canvas_state);
        let gl_area = gl_area.clone();
        let status_label = status_label.clone();
        let last_zoom_scale = Rc::clone(&last_zoom_scale);

        zoom_gesture.connect_scale_changed(move |gesture, scale| {
            let prev_scale = last_zoom_scale.get();
            if prev_scale > 0.0 && scale > 0.0 {
                let factor = scale / prev_scale;
                last_zoom_scale.set(scale);

                let vw = gl_area.width() as f64;
                let vh = gl_area.height() as f64;
                let center = gesture
                    .bounding_box_center()
                    .unwrap_or((vw * 0.5, vh * 0.5));

                let mut state = canvas_state.borrow_mut();
                state
                    .camera
                    .zoom_at_screen_point(factor, center.0, center.1, vw, vh);
                let zoom = state.camera.zoom;
                let stroke_count = state.strokes.len();
                drop(state);

                gl_area.queue_render();
                status_label.set_text(&format!(
                    "Source: Touch/Pinch | Pressure: 0.00 | Zoom: {} | Strokes: {}",
                    format_zoom(zoom),
                    stroke_count
                ));
            }
        });
    }
    gl_area.add_controller(zoom_gesture);

    // Motion tracking for cursor position and cursor hiding
    let motion = EventControllerMotion::new();
    {
        let gl_area_motion = gl_area.clone();
        let last_cursor = Rc::clone(&last_cursor);

        motion.connect_motion(move |controller, x, y| {
            last_cursor.set((x, y));
            if let Some(device) = controller.current_event_device() {
                if matches!(
                    device.source(),
                    gdk::InputSource::Mouse | gdk::InputSource::Touchpad
                ) {
                    gl_area_motion.set_cursor_from_name(None);
                }
            }
        });
    }
    {
        let gl_area_leave = gl_area.clone();
        motion.connect_leave(move |_controller| {
            gl_area_leave.set_cursor_from_name(None);
        });
    }
    gl_area.add_controller(motion);

    // Keyboard Controller on Window
    let key_controller = EventControllerKey::new();
    {
        let space_held = Rc::clone(&space_held);
        key_controller.connect_key_pressed(move |_controller, keyval, _keycode, _state| {
            if keyval == gdk::Key::space {
                space_held.set(true);
                glib::Propagation::Stop
            } else {
                glib::Propagation::Proceed
            }
        });
    }

    {
        let space_held = Rc::clone(&space_held);
        let canvas_state = Rc::clone(&canvas_state);
        let gl_area = gl_area.clone();
        let status_label = status_label.clone();

        key_controller.connect_key_released(move |_controller, keyval, _keycode, _state| {
            if keyval == gdk::Key::space {
                space_held.set(false);
            } else {
                let vw = gl_area.width() as f64;
                let vh = gl_area.height() as f64;
                let cx = vw * 0.5;
                let cy = vh * 0.5;

                let mut handled = true;
                let mut state = canvas_state.borrow_mut();

                if keyval == gdk::Key::plus
                    || keyval == gdk::Key::equal
                    || keyval == gdk::Key::KP_Add
                {
                    state.camera.zoom_at_screen_point(1.25, cx, cy, vw, vh);
                } else if keyval == gdk::Key::minus || keyval == gdk::Key::KP_Subtract {
                    state.camera.zoom_at_screen_point(0.8, cx, cy, vw, vh);
                } else if keyval == gdk::Key::_0 || keyval == gdk::Key::KP_0 {
                    state.camera.reset();
                } else {
                    handled = false;
                }

                if handled {
                    let zoom = state.camera.zoom;
                    let stroke_count = state.strokes.len();
                    drop(state);
                    gl_area.queue_render();
                    status_label.set_text(&format!(
                        "Source: Keyboard | Pressure: 0.00 | Zoom: {} | Strokes: {}",
                        format_zoom(zoom),
                        stroke_count
                    ));
                }
            }
        });
    }
    window.add_controller(key_controller);

    window.present();
}
