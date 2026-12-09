use brainstorm_core::CanvasState;
use brainstorm_renderer::world_to_camera_relative;
use gtk4::gdk;
use gtk4::prelude::*;
use gtk4::{
    Application, ApplicationWindow, Button, DrawingArea, EventControllerMotion, GestureDrag,
    GestureStylus, HeaderBar, Label,
};
use std::cell::RefCell;
use std::rc::Rc;

const APP_ID: &str = "com.github.phil.brainstorm";

fn is_pointer_fallback(gesture: &GestureDrag) -> bool {
    gesture.device().is_some_and(|device| {
        matches!(
            device.source(),
            gdk::InputSource::Mouse | gdk::InputSource::Touchpad
        )
    })
}

fn main() {
    let app = Application::builder().application_id(APP_ID).build();

    app.connect_activate(build_ui);
    app.run();
}

fn build_ui(app: &Application) {
    let canvas_state = Rc::new(RefCell::new(CanvasState::new()));

    let window = ApplicationWindow::builder()
        .application(app)
        .title("Brainstorm – Stylus Prototype")
        .default_width(1100)
        .default_height(750)
        .build();

    let header_bar = HeaderBar::new();
    window.set_titlebar(Some(&header_bar));

    let clear_button = Button::with_label("Clear");
    header_bar.pack_start(&clear_button);

    let status_label = Label::new(Some(
        "Source: None | Pressure: 0.00 | Tilt: 0.0/0.0 | Strokes: 0",
    ));
    header_bar.pack_end(&status_label);

    let drawing_area = DrawingArea::new();
    drawing_area.set_hexpand(true);
    drawing_area.set_vexpand(true);
    window.set_child(Some(&drawing_area));

    // Drawing function
    {
        let canvas_state = Rc::clone(&canvas_state);
        drawing_area.set_draw_func(move |_area, cr, width, height| {
            // White background
            cr.set_source_rgb(1.0, 1.0, 1.0);
            let _ = cr.paint();

            let state = canvas_state.borrow();
            let vw = width as f64;
            let vh = height as f64;

            // Helper to draw a single stroke
            let draw_stroke = |cr: &gtk4::cairo::Context, stroke: &brainstorm_core::Stroke| {
                if stroke.points.is_empty() {
                    return;
                }

                cr.set_source_rgb(0.1, 0.1, 0.1);
                cr.set_line_cap(gtk4::cairo::LineCap::Round);
                cr.set_line_join(gtk4::cairo::LineJoin::Round);

                let mut iter = stroke.points.iter();
                if let Some(first) = iter.next() {
                    let rel_first = world_to_camera_relative(first.pos, &state.camera);
                    let sx = rel_first.x as f64 + vw * 0.5;
                    let sy = rel_first.y as f64 + vh * 0.5;
                    cr.move_to(sx, sy);

                    let mut prev_pressure = first.pressure;

                    for pt in iter {
                        let rel = world_to_camera_relative(pt.pos, &state.camera);
                        let curr_sx = rel.x as f64 + vw * 0.5;
                        let curr_sy = rel.y as f64 + vh * 0.5;

                        // Pressure sensitive width interpolation
                        let avg_pressure = (prev_pressure + pt.pressure) * 0.5;
                        let line_width = stroke.base_width * (0.2 + 1.3 * avg_pressure as f64);
                        cr.set_line_width(line_width);

                        cr.line_to(curr_sx, curr_sy);
                        let _ = cr.stroke();

                        cr.move_to(curr_sx, curr_sy);
                        prev_pressure = pt.pressure;
                    }

                    // If stroke has only 1 point, draw a dot
                    if stroke.points.len() == 1 {
                        let line_width = stroke.base_width * (0.2 + 1.3 * first.pressure as f64);
                        cr.set_line_width(line_width);
                        cr.arc(sx, sy, line_width * 0.5, 0.0, std::f64::consts::PI * 2.0);
                        let _ = cr.fill();
                    }
                }
            };

            // Draw completed strokes
            for stroke in &state.strokes {
                draw_stroke(cr, stroke);
            }

            // Draw active stroke if any
            if let Some(ref stroke) = state.active_stroke {
                draw_stroke(cr, stroke);
            }
        });
    }

    // Clear button callback
    {
        let canvas_state = Rc::clone(&canvas_state);
        let drawing_area = drawing_area.clone();
        let status_label = status_label.clone();
        clear_button.connect_clicked(move |_| {
            canvas_state.borrow_mut().clear();
            drawing_area.queue_draw();
            status_label.set_text("Source: None | Pressure: 0.00 | Tilt: 0.0/0.0 | Strokes: 0");
        });
    }

    // Stylus Gesture
    let stylus = GestureStylus::new();
    // Hide cursor while stylus is hovering or drawing; restore when mouse/touchpad moves
    {
        let drawing_area_prox = drawing_area.clone();
        stylus.connect_proximity(move |_gesture, _x, _y| {
            drawing_area_prox.set_cursor_from_name(Some("none"));
        });
    }

    {
        let canvas_state = Rc::clone(&canvas_state);
        let drawing_area = drawing_area.clone();
        let status_label = status_label.clone();

        stylus.connect_down(move |gesture, x, y| {
            drawing_area.set_cursor_from_name(Some("none"));
            let pressure = gesture.axis(gdk::AxisUse::Pressure).unwrap_or(0.5) as f32;
            let xtilt = gesture.axis(gdk::AxisUse::Xtilt).unwrap_or(0.0);
            let ytilt = gesture.axis(gdk::AxisUse::Ytilt).unwrap_or(0.0);

            let state = canvas_state.borrow();
            let vw = drawing_area.width() as f64;
            let vh = drawing_area.height() as f64;
            let world_pt = state.camera.screen_to_world(x, y, vw, vh);
            drop(state);

            canvas_state
                .borrow_mut()
                .begin_stroke(4.0, world_pt, pressure);

            let stroke_count = canvas_state.borrow().strokes.len() + 1;
            status_label.set_text(&format!(
                "Source: Stylus | Pressure: {:.2} | Tilt: {:.1}/{:.1} | Strokes: {}",
                pressure, xtilt, ytilt, stroke_count
            ));

            drawing_area.queue_draw();
        });
    }

    {
        let canvas_state = Rc::clone(&canvas_state);
        let drawing_area = drawing_area.clone();
        let status_label = status_label.clone();

        stylus.connect_motion(move |gesture, x, y| {
            let pressure = gesture.axis(gdk::AxisUse::Pressure).unwrap_or(0.5) as f32;
            let xtilt = gesture.axis(gdk::AxisUse::Xtilt).unwrap_or(0.0);
            let ytilt = gesture.axis(gdk::AxisUse::Ytilt).unwrap_or(0.0);

            let state = canvas_state.borrow();
            let vw = drawing_area.width() as f64;
            let vh = drawing_area.height() as f64;
            let world_pt = state.camera.screen_to_world(x, y, vw, vh);
            drop(state);

            canvas_state.borrow_mut().append_point(world_pt, pressure);

            let stroke_count = canvas_state.borrow().strokes.len();
            status_label.set_text(&format!(
                "Source: Stylus | Pressure: {:.2} | Tilt: {:.1}/{:.1} | Strokes: {}",
                pressure, xtilt, ytilt, stroke_count
            ));

            drawing_area.queue_draw();
        });
    }

    {
        let canvas_state = Rc::clone(&canvas_state);
        let drawing_area = drawing_area.clone();
        let status_label = status_label.clone();

        stylus.connect_up(move |gesture, x, y| {
            let pressure = gesture.axis(gdk::AxisUse::Pressure).unwrap_or(0.5) as f32;
            let state = canvas_state.borrow();
            let vw = drawing_area.width() as f64;
            let vh = drawing_area.height() as f64;
            let world_pt = state.camera.screen_to_world(x, y, vw, vh);
            drop(state);

            {
                let mut c = canvas_state.borrow_mut();
                c.append_point(world_pt, pressure);
                c.end_stroke();
            }

            let stroke_count = canvas_state.borrow().strokes.len();
            status_label.set_text(&format!(
                "Source: Stylus | Pressure: {:.2} | Tilt: 0.0/0.0 | Strokes: {}",
                pressure, stroke_count
            ));

            drawing_area.queue_draw();
        });
    }

    drawing_area.add_controller(stylus);

    // Mouse Fallback (GestureDrag) with Palm Rejection (ignoring touch/tablet touch sources)
    let drag = GestureDrag::new();
    {
        let canvas_state = Rc::clone(&canvas_state);
        let drawing_area = drawing_area.clone();
        let status_label = status_label.clone();

        drag.connect_drag_begin(move |gesture, x, y| {
            // Palm rejection: allow Mouse/Touchpad fallback, ignore Touchscreen and Pen (handled by GestureStylus).
            if !is_pointer_fallback(gesture) {
                return;
            }

            let state = canvas_state.borrow();
            let vw = drawing_area.width() as f64;
            let vh = drawing_area.height() as f64;
            let world_pt = state.camera.screen_to_world(x, y, vw, vh);
            drop(state);

            // Constant pressure 0.5 for mouse fallback
            canvas_state.borrow_mut().begin_stroke(4.0, world_pt, 0.5);

            let stroke_count = canvas_state.borrow().strokes.len() + 1;
            status_label.set_text(&format!(
                "Source: Mouse | Pressure: 0.50 (Fixed) | Tilt: N/A | Strokes: {}",
                stroke_count
            ));

            drawing_area.queue_draw();
        });
    }

    {
        let canvas_state = Rc::clone(&canvas_state);
        let drawing_area = drawing_area.clone();

        drag.connect_drag_update(move |gesture, offset_x, offset_y| {
            if !is_pointer_fallback(gesture) {
                return;
            }

            if let Some((start_x, start_y)) = gesture.start_point() {
                let x = start_x + offset_x;
                let y = start_y + offset_y;

                let state = canvas_state.borrow();
                let vw = drawing_area.width() as f64;
                let vh = drawing_area.height() as f64;
                let world_pt = state.camera.screen_to_world(x, y, vw, vh);
                drop(state);

                canvas_state.borrow_mut().append_point(world_pt, 0.5);
                drawing_area.queue_draw();
            }
        });
    }

    {
        let canvas_state = Rc::clone(&canvas_state);
        let drawing_area = drawing_area.clone();
        let status_label = status_label.clone();

        drag.connect_drag_end(move |gesture, offset_x, offset_y| {
            if !is_pointer_fallback(gesture) {
                return;
            }

            if let Some((start_x, start_y)) = gesture.start_point() {
                let x = start_x + offset_x;
                let y = start_y + offset_y;

                let state = canvas_state.borrow();
                let vw = drawing_area.width() as f64;
                let vh = drawing_area.height() as f64;
                let world_pt = state.camera.screen_to_world(x, y, vw, vh);
                drop(state);

                {
                    let mut c = canvas_state.borrow_mut();
                    c.append_point(world_pt, 0.5);
                    c.end_stroke();
                }

                let stroke_count = canvas_state.borrow().strokes.len();
                status_label.set_text(&format!(
                    "Source: Mouse | Pressure: 0.50 (Fixed) | Tilt: N/A | Strokes: {}",
                    stroke_count
                ));

                drawing_area.queue_draw();
            }
        });
    }

    drawing_area.add_controller(drag);

    // Restore visible cursor when moving with Mouse or Touchpad, or leaving the canvas
    let motion = EventControllerMotion::new();
    {
        let drawing_area_motion = drawing_area.clone();
        motion.connect_motion(move |controller, _x, _y| {
            if let Some(device) = controller.current_event_device() {
                if matches!(
                    device.source(),
                    gdk::InputSource::Mouse | gdk::InputSource::Touchpad
                ) {
                    drawing_area_motion.set_cursor_from_name(None);
                }
            }
        });
    }
    {
        let drawing_area_leave = drawing_area.clone();
        motion.connect_leave(move |_controller| {
            drawing_area_leave.set_cursor_from_name(None);
        });
    }
    drawing_area.add_controller(motion);

    window.present();
}
