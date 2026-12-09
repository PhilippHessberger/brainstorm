use brainstorm_core::{CanvasState, WorldPoint};
use brainstorm_renderer::{
    adaptive_grid_spacing, classify_stroke_lod, clip_segment_to_rect, clip_thick_segment_to_rect,
    world_to_camera_relative, StrokeLod,
};
use gtk4::gdk;
use gtk4::prelude::*;
use gtk4::{
    glib, Application, ApplicationWindow, Button, DrawingArea, EventControllerKey,
    EventControllerMotion, EventControllerScroll, EventControllerScrollFlags, GestureDrag,
    GestureStylus, GestureZoom, HeaderBar, Label,
};
use std::cell::{Cell, RefCell};
use std::rc::Rc;

const APP_ID: &str = "com.github.phil.brainstorm";
const PEN_SCREEN_WIDTH: f64 = 4.0;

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
    let last_cursor = Rc::new(Cell::new((550.0, 375.0))); // Default center approx
    let last_pan_offset = Rc::new(Cell::new((0.0, 0.0)));
    let last_zoom_scale = Rc::new(Cell::new(1.0));

    let window = ApplicationWindow::builder()
        .application(app)
        .title("Brainstorm – Infinite Canvas")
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
            let zoom = state.camera.zoom;
            let viewport_world = state.camera.visible_world_bounds(vw, vh);

            // 1. Draw adaptive infinite dot grid
            let fine_spacing = adaptive_grid_spacing(zoom, 24.0);
            let coarse_spacing = fine_spacing * 10.0;

            let fine_px = fine_spacing * zoom;
            // Opacity calculation between 24.0 and 240.0
            let fine_alpha = ((fine_px - 24.0) / (240.0 - 24.0)).clamp(0.05, 0.35);
            let coarse_alpha = 0.45;

            // Draw adaptive infinite-zoom dot grid (zero allocations, batched fill per grid level)
            {
                let min_x = viewport_world.min_x;
                let max_x = viewport_world.max_x;
                let min_y = viewport_world.min_y;
                let max_y = viewport_world.max_y;
                let half_w = vw * 0.5;
                let half_h = vh * 0.5;

                // Fine grid
                let start_fx = (min_x / fine_spacing).floor() as i64;
                let end_fx = (max_x / fine_spacing).ceil() as i64;
                let start_fy = (min_y / fine_spacing).floor() as i64;
                let end_fy = (max_y / fine_spacing).ceil() as i64;

                if (end_fx - start_fx).max(0) <= 200 && (end_fy - start_fy).max(0) <= 200 {
                    cr.set_source_rgba(0.7, 0.7, 0.7, fine_alpha);
                    for xi in start_fx..=end_fx {
                        let gx = xi as f64 * fine_spacing;
                        for yi in start_fy..=end_fy {
                            let gy = yi as f64 * fine_spacing;
                            let s_pt =
                                world_to_camera_relative(WorldPoint::new(gx, gy), &state.camera);
                            let px = s_pt.x as f64 + half_w;
                            let py = s_pt.y as f64 + half_h;
                            cr.new_sub_path();
                            cr.arc(px, py, 1.1, 0.0, std::f64::consts::PI * 2.0);
                        }
                    }
                    let _ = cr.fill();
                }

                // Coarse grid
                let start_cx = (min_x / coarse_spacing).floor() as i64;
                let end_cx = (max_x / coarse_spacing).ceil() as i64;
                let start_cy = (min_y / coarse_spacing).floor() as i64;
                let end_cy = (max_y / coarse_spacing).ceil() as i64;

                if (end_cx - start_cx).max(0) <= 200 && (end_cy - start_cy).max(0) <= 200 {
                    cr.set_source_rgba(0.5, 0.5, 0.5, coarse_alpha);
                    for xi in start_cx..=end_cx {
                        let gx = xi as f64 * coarse_spacing;
                        for yi in start_cy..=end_cy {
                            let gy = yi as f64 * coarse_spacing;
                            let s_pt =
                                world_to_camera_relative(WorldPoint::new(gx, gy), &state.camera);
                            let px = s_pt.x as f64 + half_w;
                            let py = s_pt.y as f64 + half_h;
                            cr.new_sub_path();
                            cr.arc(px, py, 1.8, 0.0, std::f64::consts::PI * 2.0);
                        }
                    }
                    let _ = cr.fill();
                }
            }

            // Helper to draw a stroke with geometry-preserving screen-space LOD + exact clipping (no width cap!)
            const WIDE_STROKE_THRESHOLD_PX: f64 = 1024.0;
            let draw_stroke_lod_impl =
                |cr: &gtk4::cairo::Context,
                 stroke: &brainstorm_core::Stroke,
                 min_segment_px: f64| {
                    let len = stroke.points.len();
                    if len == 0 {
                        return;
                    }

                    cr.set_source_rgb(0.1, 0.1, 0.1);
                    cr.set_line_cap(gtk4::cairo::LineCap::Round);
                    cr.set_line_join(gtk4::cairo::LineJoin::Round);

                    let first = stroke.points[0];
                    let (mut prev_sx, mut prev_sy) =
                        state.camera.world_to_screen(first.pos, vw, vh);

                    if len == 1 {
                        let raw_width = stroke.base_width
                            * state.camera.zoom
                            * (0.2 + 1.3 * first.pressure as f64);
                        let alpha = (raw_width / 0.5).clamp(0.04, 1.0);
                        cr.set_source_rgba(0.1, 0.1, 0.1, alpha);
                        if raw_width > WIDE_STROKE_THRESHOLD_PX {
                            if let Some(poly) = clip_thick_segment_to_rect(
                                prev_sx, prev_sy, prev_sx, prev_sy, raw_width, 0.0, 0.0, vw, vh,
                            ) {
                                let pts = poly.as_slice();
                                cr.move_to(pts[0].0, pts[0].1);
                                for &(px, py) in &pts[1..] {
                                    cr.line_to(px, py);
                                }
                                cr.close_path();
                                let _ = cr.fill();
                            }
                        } else {
                            let line_width = raw_width.max(0.5);
                            let pad = line_width * 0.6 + 4.0;
                            if prev_sx >= -pad
                                && prev_sx <= vw + pad
                                && prev_sy >= -pad
                                && prev_sy <= vh + pad
                            {
                                cr.set_line_width(line_width);
                                cr.arc(
                                    prev_sx,
                                    prev_sy,
                                    line_width * 0.5,
                                    0.0,
                                    std::f64::consts::PI * 2.0,
                                );
                                let _ = cr.fill();
                            }
                        }
                        return;
                    }

                    let mut prev_pressure = first.pressure;
                    let min_dist_sq = min_segment_px * min_segment_px;
                    let draw_clipped_segment =
                        |x0: f64, y0: f64, x1: f64, y1: f64, p0: f32, p1: f32| {
                            let avg_pressure = (p0 + p1) * 0.5;
                            let raw_width = stroke.base_width
                                * state.camera.zoom
                                * (0.2 + 1.3 * avg_pressure as f64);
                            let alpha = (raw_width / 0.5).clamp(0.04, 1.0);

                            if raw_width > WIDE_STROKE_THRESHOLD_PX {
                                // Exact f64 band polygon clipped to viewport: zero width capping, zero Cairo overflow.
                                if let Some(poly) = clip_thick_segment_to_rect(
                                    x0, y0, x1, y1, raw_width, 0.0, 0.0, vw, vh,
                                ) {
                                    let pts = poly.as_slice();
                                    cr.set_source_rgba(0.1, 0.1, 0.1, alpha);
                                    cr.move_to(pts[0].0, pts[0].1);
                                    for &(px, py) in &pts[1..] {
                                        cr.line_to(px, py);
                                    }
                                    cr.close_path();
                                    let _ = cr.fill();
                                }
                            } else {
                                let line_width = raw_width.max(0.5);
                                let pad = line_width * 0.6 + 4.0;
                                if let Some(((cx0, cy0), (cx1, cy1))) = clip_segment_to_rect(
                                    x0,
                                    y0,
                                    x1,
                                    y1,
                                    -pad,
                                    -pad,
                                    vw + pad,
                                    vh + pad,
                                ) {
                                    cr.set_source_rgba(0.1, 0.1, 0.1, alpha);
                                    cr.set_line_width(line_width);
                                    cr.move_to(cx0, cy0);
                                    cr.line_to(cx1, cy1);
                                    let _ = cr.stroke();
                                }
                            }
                        };

                    let last_idx = len - 1;
                    for (i, pt) in stroke.points.iter().enumerate().skip(1) {
                        let (curr_sx, curr_sy) = state.camera.world_to_screen(pt.pos, vw, vh);
                        let dx = curr_sx - prev_sx;
                        let dy = curr_sy - prev_sy;
                        // Only skip intermediate points that are sub-pixel close on screen; never distort geometry.
                        if i != last_idx && (dx * dx + dy * dy) < min_dist_sq {
                            continue;
                        }
                        draw_clipped_segment(
                            prev_sx,
                            prev_sy,
                            curr_sx,
                            curr_sy,
                            prev_pressure,
                            pt.pressure,
                        );
                        prev_sx = curr_sx;
                        prev_sy = curr_sy;
                        prev_pressure = pt.pressure;
                    }
                };

            // 2. Render completed strokes with LOD classification
            for stroke in &state.strokes {
                match classify_stroke_lod(stroke, &state.camera, &viewport_world) {
                    StrokeLod::Culled => {}
                    StrokeLod::DotHint => {
                        if let Some(bbox) = stroke.bounds {
                            let center_world = bbox.center();
                            let (sx, sy) = state.camera.world_to_screen(center_world, vw, vh);
                            cr.set_source_rgba(0.25, 0.45, 0.75, 0.55);
                            cr.arc(sx, sy, 1.8, 0.0, std::f64::consts::PI * 2.0);
                            let _ = cr.fill();
                        }
                    }
                    StrokeLod::Full { min_segment_px } => {
                        draw_stroke_lod_impl(cr, stroke, min_segment_px);
                    }
                }
            }

            // 3. Draw active stroke fully
            if let Some(ref stroke) = state.active_stroke {
                draw_stroke_lod_impl(cr, stroke, 0.0);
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
            status_label.set_text("Source: None | Pressure: 0.00 | Zoom: 1.00x | Strokes: 0");
        });
    }

    // Reset View button callback
    {
        let canvas_state = Rc::clone(&canvas_state);
        let drawing_area = drawing_area.clone();
        let status_label = status_label.clone();
        reset_view_button.connect_clicked(move |_| {
            let mut state = canvas_state.borrow_mut();
            state.camera.reset();
            let zoom = state.camera.zoom;
            let strokes_count = state.strokes.len();
            drop(state);
            drawing_area.queue_draw();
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
            let _xtilt = gesture.axis(gdk::AxisUse::Xtilt).unwrap_or(0.0);
            let _ytilt = gesture.axis(gdk::AxisUse::Ytilt).unwrap_or(0.0);

            let state = canvas_state.borrow();
            let vw = drawing_area.width() as f64;
            let vh = drawing_area.height() as f64;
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

            drawing_area.queue_draw();
        });
    }

    {
        let canvas_state = Rc::clone(&canvas_state);
        let drawing_area = drawing_area.clone();
        let status_label = status_label.clone();

        stylus.connect_motion(move |gesture, x, y| {
            let pressure = gesture.axis(gdk::AxisUse::Pressure).unwrap_or(0.5) as f32;

            let state = canvas_state.borrow();
            let vw = drawing_area.width() as f64;
            let vh = drawing_area.height() as f64;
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

            drawing_area.queue_draw();
        });
    }

    drawing_area.add_controller(stylus);

    // Mouse Fallback & Panning GestureDrag
    let drag = GestureDrag::new();
    drag.set_button(0); // Listen to all buttons / drags

    {
        let canvas_state = Rc::clone(&canvas_state);
        let drawing_area = drawing_area.clone();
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
                // Drawing fallback
                let state = canvas_state.borrow();
                let vw = drawing_area.width() as f64;
                let vh = drawing_area.height() as f64;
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
                drawing_area.queue_draw();
            }
        });
    }

    {
        let canvas_state = Rc::clone(&canvas_state);
        let drawing_area = drawing_area.clone();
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
                drawing_area.queue_draw();
            } else if let Some((start_x, start_y)) = gesture.start_point() {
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
                    let vw = drawing_area.width() as f64;
                    let vh = drawing_area.height() as f64;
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

                    drawing_area.queue_draw();
                }
            }
        });
    }

    drawing_area.add_controller(drag);

    // Scroll Zoom (EventControllerScroll)
    let scroll = EventControllerScroll::new(EventControllerScrollFlags::VERTICAL);
    {
        let canvas_state = Rc::clone(&canvas_state);
        let drawing_area = drawing_area.clone();
        let status_label = status_label.clone();
        let last_cursor = Rc::clone(&last_cursor);

        scroll.connect_scroll(move |_controller, _dx, dy| {
            let factor = 1.15_f64.powf(-dy);
            let vw = drawing_area.width() as f64;
            let vh = drawing_area.height() as f64;
            let (cx, cy) = last_cursor.get();

            let mut state = canvas_state.borrow_mut();
            state.camera.zoom_at_screen_point(factor, cx, cy, vw, vh);
            let zoom = state.camera.zoom;
            let stroke_count = state.strokes.len();
            drop(state);

            drawing_area.queue_draw();
            status_label.set_text(&format!(
                "Source: Mouse/Scroll | Pressure: 0.00 | Zoom: {} | Strokes: {}",
                format_zoom(zoom),
                stroke_count
            ));

            glib::Propagation::Stop
        });
    }
    drawing_area.add_controller(scroll);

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
        let drawing_area = drawing_area.clone();
        let status_label = status_label.clone();
        let last_zoom_scale = Rc::clone(&last_zoom_scale);

        zoom_gesture.connect_scale_changed(move |gesture, scale| {
            let prev_scale = last_zoom_scale.get();
            if prev_scale > 0.0 && scale > 0.0 {
                let factor = scale / prev_scale;
                last_zoom_scale.set(scale);

                let vw = drawing_area.width() as f64;
                let vh = drawing_area.height() as f64;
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

                drawing_area.queue_draw();
                status_label.set_text(&format!(
                    "Source: Touch/Pinch | Pressure: 0.00 | Zoom: {} | Strokes: {}",
                    format_zoom(zoom),
                    stroke_count
                ));
            }
        });
    }
    drawing_area.add_controller(zoom_gesture);

    // Motion tracking for cursor position and cursor hiding
    let motion = EventControllerMotion::new();
    {
        let drawing_area_motion = drawing_area.clone();
        let last_cursor = Rc::clone(&last_cursor);

        motion.connect_motion(move |controller, x, y| {
            last_cursor.set((x, y));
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

    // Keyboard Controller on Window (Space for panning, +, -, 0 for zoom)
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
        let drawing_area = drawing_area.clone();
        let status_label = status_label.clone();

        key_controller.connect_key_released(move |_controller, keyval, _keycode, _state| {
            if keyval == gdk::Key::space {
                space_held.set(false);
            } else {
                // Handle zoom shortcuts: +, -, 0
                let vw = drawing_area.width() as f64;
                let vh = drawing_area.height() as f64;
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
                    drawing_area.queue_draw();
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
