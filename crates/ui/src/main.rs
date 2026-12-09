use brainstorm_core::{Camera, CanvasState, MediaKind, StrokeColor};
use brainstorm_renderer::gpu::GpuRenderer;
use brainstorm_renderer::media::{decode_image_bytes, inspect_pdf};
use brainstorm_renderer::RenderConfig;
use gtk4::prelude::*;
use gtk4::{
    gdk, gio, glib, Application, ApplicationWindow, Button, CheckButton, CssProvider,
    EventControllerKey, EventControllerMotion, EventControllerScroll, EventControllerScrollFlags,
    Frame, GLArea, GestureDrag, GestureStylus, GestureZoom, HeaderBar, Label, Orientation,
    Separator, SpinButton, ToggleButton,
};
use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Once;

const APP_ID: &str = "com.github.phil.brainstorm";
const DEFAULT_WINDOW_TITLE: &str = "Brainstorm – GPU Infinite Canvas";
const ERASER_SCREEN_RADIUS: f64 = 14.0;

#[derive(Clone, Copy, PartialEq, Eq)]
enum ActiveTool {
    Pen,
    Eraser,
}

fn install_swatch_css() {
    static INIT: Once = Once::new();
    INIT.call_once(|| {
        if let Some(display) = gdk::Display::default() {
            let provider = CssProvider::new();
            provider.load_from_string(
                "
                .swatch {
                    min-width: 22px;
                    min-height: 22px;
                    padding: 0;
                    border-radius: 50%;
                    border: 2px solid rgba(0, 0, 0, 0.2);
                    background-image: none;
                }
                .swatch:checked {
                    border: 3px solid #222;
                    box-shadow: 0 0 0 2px #ffffff inset;
                }
                .swatch-black { background-color: #1a1a1a; }
                .swatch-blue { background-color: #1c5ed6; }
                .swatch-red { background-color: #d92b2b; }
                .swatch-green { background-color: #1f8c45; }
                .swatch-orange { background-color: #e87a14; }
                .swatch-purple { background-color: #7d3bed; }
                ",
            );
            gtk4::style_context_add_provider_for_display(
                &display,
                &provider,
                gtk4::STYLE_PROVIDER_PRIORITY_APPLICATION,
            );
        }
    });
}

struct GpuState {
    renderer: GpuRenderer,
    _gl_libs: Vec<libloading::Library>,
}

fn init_gpu_state(area: &GLArea) -> Option<GpuState> {
    area.make_current();
    if let Some(err) = area.error() {
        eprintln!("GLArea error: {err}");
        return None;
    }

    let mut gl_libs = Vec::new();
    let egl_lib = unsafe { libloading::Library::new("libEGL.so.1") }.ok();
    let gl_lib = unsafe { libloading::Library::new("libGL.so.1") }.ok();

    type GetProcAddrFn = unsafe extern "C" fn(*const std::ffi::c_char) -> *const std::ffi::c_void;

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
                if let Ok(sym) = lib.get::<unsafe extern "C" fn()>(c_name.as_bytes_with_nul()) {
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
        Ok(renderer) => Some(GpuState {
            renderer,
            _gl_libs: gl_libs,
        }),
        Err(e) => {
            eprintln!("Failed to init GPU renderer: {e}");
            None
        }
    }
}

fn is_pointer_fallback(gesture: &GestureDrag) -> bool {
    // Never treat stylus/tablet events (which carry a DeviceTool) as mouse fallback.
    if gesture
        .current_event()
        .and_then(|ev| ev.device_tool())
        .is_some()
    {
        return false;
    }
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

fn update_window_title(window: &ApplicationWindow, path: Option<&Path>) {
    if let Some(filename) = path.and_then(|p| p.file_name()).and_then(|n| n.to_str()) {
        window.set_title(Some(&format!("Brainstorm – {filename}")));
    } else {
        window.set_title(Some(DEFAULT_WINDOW_TITLE));
    }
}

fn ensure_brainstorm_extension(path: PathBuf) -> PathBuf {
    let has_ext = path
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("brainstorm"));
    if has_ext {
        path
    } else {
        let mut os = path.into_os_string();
        os.push(".brainstorm");
        PathBuf::from(os)
    }
}

fn build_brainstorm_file_dialog(title: &str) -> gtk4::FileDialog {
    let filter = gtk4::FileFilter::new();
    filter.set_name(Some("Brainstorm Boards (*.brainstorm)"));
    filter.add_pattern("*.brainstorm");

    let filters = gio::ListStore::new::<gtk4::FileFilter>();
    filters.append(&filter);

    gtk4::FileDialog::builder()
        .title(title)
        .filters(&filters)
        .default_filter(&filter)
        .modal(true)
        .build()
}

fn build_media_file_dialog() -> gtk4::FileDialog {
    let filter = gtk4::FileFilter::new();
    filter.set_name(Some("PDF & Bilder"));
    for pat in [
        "*.pdf", "*.PDF", "*.png", "*.PNG", "*.jpg", "*.JPG", "*.jpeg", "*.JPEG", "*.webp",
        "*.WEBP", "*.bmp", "*.BMP", "*.gif", "*.GIF",
    ] {
        filter.add_pattern(pat);
    }

    let filters = gio::ListStore::new::<gtk4::FileFilter>();
    filters.append(&filter);

    gtk4::FileDialog::builder()
        .title("PDF oder Bild einfügen")
        .filters(&filters)
        .default_filter(&filter)
        .modal(true)
        .build()
}

fn main() {
    let app = Application::builder()
        .application_id(APP_ID)
        .flags(gio::ApplicationFlags::HANDLES_OPEN)
        .build();

    app.connect_activate(|app| build_ui(app, None));
    app.connect_open(|app, files, _hint| {
        let path = files.first().and_then(|f| f.path());
        build_ui(app, path);
    });
    app.run();
}

fn build_ui(app: &Application, initial_file: Option<PathBuf>) {
    install_swatch_css();

    let (initial_state, initial_path, initial_status) = match initial_file {
        Some(path) => match brainstorm_core::storage::load_board(&path) {
            Ok(loaded) => {
                let zoom = loaded.camera.zoom;
                let count = loaded.stroke_count();
                let name = path
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or("board.brainstorm");
                let msg = format!(
                    "Geöffnet: {} | Zoom: {} | Strokes: {}",
                    name,
                    format_zoom(zoom),
                    count
                );
                (loaded, Some(path), Some(msg))
            }
            Err(err) => (
                CanvasState::new(),
                None,
                Some(format!("Fehler beim Öffnen: {err}")),
            ),
        },
        None => (CanvasState::new(), None, None),
    };

    let canvas_state = Rc::new(RefCell::new(initial_state));
    let active_tool = Rc::new(Cell::new(ActiveTool::Pen));
    let active_color = Rc::new(Cell::new(StrokeColor::BLACK));
    let pen_screen_width = Rc::new(Cell::new(4.0));
    let space_held = Rc::new(Cell::new(false));
    let last_cursor = Rc::new(Cell::new((550.0, 375.0)));
    let last_pan_offset = Rc::new(Cell::new((0.0, 0.0)));
    let last_zoom_scale = Rc::new(Cell::new(1.0));

    let gpu_state: Rc<RefCell<Option<GpuState>>> = Rc::new(RefCell::new(None));
    let overview_gpu_state: Rc<RefCell<Option<GpuState>>> = Rc::new(RefCell::new(None));

    let render_config = Rc::new(RefCell::new(RenderConfig::default()));
    let overview_camera = Rc::new(RefCell::new(Camera::default()));
    let current_file: Rc<RefCell<Option<PathBuf>>> = Rc::new(RefCell::new(initial_path.clone()));

    let window = ApplicationWindow::builder()
        .application(app)
        .title(DEFAULT_WINDOW_TITLE)
        .default_width(1100)
        .default_height(750)
        .build();
    update_window_title(&window, initial_path.as_deref());

    let header_bar = HeaderBar::new();
    window.set_titlebar(Some(&header_bar));

    // HeaderBar left: Pen/Eraser, 6-color palette, S/M/L widths, Undo/Redo
    let tool_box = gtk4::Box::new(Orientation::Horizontal, 4);
    let pen_btn = ToggleButton::with_label("Pen");
    pen_btn.set_active(true);
    pen_btn.set_tooltip_text(Some("Stift (P)"));
    let eraser_btn = ToggleButton::with_label("Eraser");
    eraser_btn.set_group(Some(&pen_btn));
    eraser_btn.set_tooltip_text(Some("Radierer (E)"));
    tool_box.append(&pen_btn);
    tool_box.append(&eraser_btn);
    header_bar.pack_start(&tool_box);

    {
        let active_tool = Rc::clone(&active_tool);
        pen_btn.connect_toggled(move |btn| {
            if btn.is_active() {
                active_tool.set(ActiveTool::Pen);
            }
        });
    }
    {
        let active_tool = Rc::clone(&active_tool);
        eraser_btn.connect_toggled(move |btn| {
            if btn.is_active() {
                active_tool.set(ActiveTool::Eraser);
            }
        });
    }

    let sep1 = Separator::new(Orientation::Vertical);
    header_bar.pack_start(&sep1);

    let palette_box = gtk4::Box::new(Orientation::Horizontal, 4);
    let palette_defs = [
        (StrokeColor::BLACK, "swatch-black", "Schwarz (1)"),
        (StrokeColor::BLUE, "swatch-blue", "Blau (2)"),
        (StrokeColor::RED, "swatch-red", "Rot (3)"),
        (StrokeColor::GREEN, "swatch-green", "Grün (4)"),
        (StrokeColor::ORANGE, "swatch-orange", "Orange (5)"),
        (StrokeColor::PURPLE, "swatch-purple", "Violett (6)"),
    ];
    let mut color_btns: Vec<ToggleButton> = Vec::with_capacity(palette_defs.len());
    for &(color, css_class, tooltip) in &palette_defs {
        let btn = ToggleButton::new();
        btn.add_css_class("swatch");
        btn.add_css_class(css_class);
        btn.set_valign(gtk4::Align::Center);
        btn.set_tooltip_text(Some(tooltip));
        if let Some(first) = color_btns.first() {
            btn.set_group(Some(first));
        } else {
            btn.set_active(true);
        }
        let active_color = Rc::clone(&active_color);
        btn.connect_toggled(move |b| {
            if b.is_active() {
                active_color.set(color);
            }
        });
        palette_box.append(&btn);
        color_btns.push(btn);
    }
    header_bar.pack_start(&palette_box);

    let sep2 = Separator::new(Orientation::Vertical);
    header_bar.pack_start(&sep2);

    let width_box = gtk4::Box::new(Orientation::Horizontal, 4);
    let width_defs: [(&str, f64); 3] = [("S", 2.0), ("M", 4.0), ("L", 8.0)];
    let mut width_first: Option<ToggleButton> = None;
    for (label, width) in width_defs {
        let btn = ToggleButton::with_label(label);
        if let Some(ref first) = width_first {
            btn.set_group(Some(first));
        } else {
            width_first = Some(btn.clone());
        }
        if (width - 4.0).abs() < f64::EPSILON {
            btn.set_active(true);
        }
        let pen_screen_width = Rc::clone(&pen_screen_width);
        btn.connect_toggled(move |b| {
            if b.is_active() {
                pen_screen_width.set(width);
            }
        });
        width_box.append(&btn);
    }
    header_bar.pack_start(&width_box);

    let sep3 = Separator::new(Orientation::Vertical);
    header_bar.pack_start(&sep3);

    let history_box = gtk4::Box::new(Orientation::Horizontal, 4);
    let undo_btn = Button::with_label("↶");
    undo_btn.set_tooltip_text(Some("Rückgängig (Strg+Z)"));
    undo_btn.set_sensitive(false);
    let redo_btn = Button::with_label("↷");
    redo_btn.set_tooltip_text(Some("Wiederholen (Strg+Y)"));
    redo_btn.set_sensitive(false);
    history_box.append(&undo_btn);
    history_box.append(&redo_btn);
    header_bar.pack_start(&history_box);

    // HeaderBar right: Clear, Reset View, Debug, Save, Open
    let clear_button = Button::with_label("Clear");
    header_bar.pack_end(&clear_button);

    let reset_view_button = Button::with_label("Reset View");
    header_bar.pack_end(&reset_view_button);

    let debug_toggle = ToggleButton::with_label("Debug");
    debug_toggle.set_active(false);
    header_bar.pack_end(&debug_toggle);

    let sep_end = Separator::new(Orientation::Vertical);
    header_bar.pack_end(&sep_end);

    let save_button = Button::with_label("Save");
    save_button.set_tooltip_text(Some("Speichern (Strg+S), Strg+Shift+S für Speichern unter"));
    header_bar.pack_end(&save_button);

    let open_button = Button::with_label("Open");
    open_button.set_tooltip_text(Some("Board öffnen (Strg+O)"));
    header_bar.pack_end(&open_button);

    let insert_button = Button::with_label("Insert");
    insert_button.set_tooltip_text(Some("PDF oder Bild einfügen (Strg+I)"));
    header_bar.pack_end(&insert_button);

    // Root layout: main_box (canvas + debug panel) above compact status bar
    let root_box = gtk4::Box::new(Orientation::Vertical, 0);
    window.set_child(Some(&root_box));

    // Main layout container: Horizontal Box containing main GLArea on left, debug_panel on right
    let main_box = gtk4::Box::new(Orientation::Horizontal, 0);
    main_box.set_vexpand(true);
    root_box.append(&main_box);

    let status_label = Label::new(Some(
        "Source: None | Pressure: 0.00 | Zoom: 1.00x | Strokes: 0",
    ));
    status_label.set_xalign(0.0);
    status_label.set_margin_start(8);
    status_label.set_margin_end(8);
    status_label.set_margin_top(2);
    status_label.set_margin_bottom(2);
    root_box.append(&status_label);

    let gl_area = GLArea::new();
    gl_area.set_hexpand(true);
    gl_area.set_vexpand(true);
    gl_area.set_required_version(3, 3);
    gl_area.set_auto_render(true);
    main_box.append(&gl_area);

    // Debug Panel (Sidebar)
    let debug_panel = gtk4::Box::new(Orientation::Vertical, 8);
    debug_panel.set_width_request(340);
    debug_panel.set_margin_top(8);
    debug_panel.set_margin_bottom(8);
    debug_panel.set_margin_start(8);
    debug_panel.set_margin_end(8);
    debug_panel.set_visible(false);
    main_box.append(&debug_panel);

    // Helper closure to queue render on both areas when debug panel is visible
    let gl_area_clone_q = gl_area.clone();
    let overview_gl_area_ref: Rc<RefCell<Option<GLArea>>> = Rc::new(RefCell::new(None));
    let debug_panel_ref = debug_panel.clone();

    let overview_gl_area_ref_q = Rc::clone(&overview_gl_area_ref);
    let queue_both = Rc::new(move || {
        gl_area_clone_q.queue_render();
        if debug_panel_ref.is_visible() {
            if let Some(ref o_area) = *overview_gl_area_ref_q.borrow() {
                if o_area.is_mapped() && o_area.width() > 0 && o_area.height() > 0 {
                    o_area.queue_render();
                }
            }
        }
    });

    // Toggle button action
    {
        let debug_panel = debug_panel.clone();
        debug_toggle.connect_toggled(move |btn| {
            debug_panel.set_visible(btn.is_active());
        });
    }

    // ==================== SECTION 1: Overview (Minimap) ====================
    let overview_label = Label::new(Some("Overview (folgt Hauptzentrum)"));
    overview_label.set_xalign(0.0);
    debug_panel.append(&overview_label);

    let overview_controls_box = gtk4::Box::new(Orientation::Horizontal, 4);
    debug_panel.append(&overview_controls_box);

    let overview_zoom_out_btn = Button::with_label("-");
    let overview_zoom_reset_btn = Button::with_label("1.0x");
    let overview_zoom_in_btn = Button::with_label("+");
    let overview_zoom_label = Label::new(Some("Zoom: 1.00x"));

    overview_controls_box.append(&overview_zoom_out_btn);
    overview_controls_box.append(&overview_zoom_reset_btn);
    overview_controls_box.append(&overview_zoom_in_btn);
    overview_controls_box.append(&overview_zoom_label);

    let overview_gl_area = GLArea::new();
    overview_gl_area.set_width_request(320);
    overview_gl_area.set_height_request(220);
    overview_gl_area.set_required_version(3, 3);
    overview_gl_area.set_auto_render(true);

    let overview_frame = Frame::new(None);
    overview_frame.set_child(Some(&overview_gl_area));
    debug_panel.append(&overview_frame);

    *overview_gl_area_ref.borrow_mut() = Some(overview_gl_area.clone());

    // Overview zoom button actions
    {
        let overview_camera = Rc::clone(&overview_camera);
        let overview_gl_area = overview_gl_area.clone();
        let overview_zoom_label = overview_zoom_label.clone();
        overview_zoom_out_btn.connect_clicked(move |_| {
            let mut cam = overview_camera.borrow_mut();
            cam.zoom = (cam.zoom * 0.75).max(0.001);
            overview_zoom_label.set_text(&format!("Zoom: {}", format_zoom(cam.zoom)));
            overview_gl_area.queue_render();
        });
    }

    {
        let overview_camera = Rc::clone(&overview_camera);
        let overview_gl_area = overview_gl_area.clone();
        let overview_zoom_label = overview_zoom_label.clone();
        overview_zoom_reset_btn.connect_clicked(move |_| {
            let mut cam = overview_camera.borrow_mut();
            cam.zoom = 1.0;
            overview_zoom_label.set_text(&format!("Zoom: {}", format_zoom(cam.zoom)));
            overview_gl_area.queue_render();
        });
    }

    {
        let overview_camera = Rc::clone(&overview_camera);
        let overview_gl_area = overview_gl_area.clone();
        let overview_zoom_label = overview_zoom_label.clone();
        overview_zoom_in_btn.connect_clicked(move |_| {
            let mut cam = overview_camera.borrow_mut();
            cam.zoom = (cam.zoom * 1.3333333333).min(1e6);
            overview_zoom_label.set_text(&format!("Zoom: {}", format_zoom(cam.zoom)));
            overview_gl_area.queue_render();
        });
    }

    // Overview realize / render / unrealize
    {
        let overview_gpu_state = Rc::clone(&overview_gpu_state);
        overview_gl_area.connect_realize(move |area| {
            if let Some(gpu) = init_gpu_state(area) {
                overview_gpu_state.borrow_mut().replace(gpu);
            }
        });
    }

    {
        let canvas_state = Rc::clone(&canvas_state);
        let overview_gpu_state = Rc::clone(&overview_gpu_state);
        let overview_camera = Rc::clone(&overview_camera);
        let gl_area = gl_area.clone();
        let render_config = Rc::clone(&render_config);

        overview_gl_area.connect_render(move |area, _context| {
            let vw = area.width() as f64;
            let vh = area.height() as f64;
            let scale = area.scale_factor();

            if vw > 0.0 && vh > 0.0 {
                let main_vw = gl_area.width() as f64;
                let main_vh = gl_area.height() as f64;
                let state = canvas_state.borrow();
                let main_viewport_world = state.camera.visible_world_bounds(main_vw, main_vh);

                if let Some(gpu) = overview_gpu_state.borrow_mut().as_mut() {
                    let main_cam = state.camera;
                    let mut ov_cam = *overview_camera.borrow();
                    ov_cam.center = main_cam.center;
                    gpu.renderer.render_with_options(
                        &state,
                        Some(&ov_cam),
                        Some(main_viewport_world),
                        Some((&main_cam, main_viewport_world)),
                        &render_config.borrow(),
                        vw,
                        vh,
                        scale,
                    );
                }
            }
            glib::Propagation::Stop
        });
    }

    {
        let overview_gpu_state = Rc::clone(&overview_gpu_state);
        overview_gl_area.connect_unrealize(move |area| {
            area.make_current();
            if area.error().is_none() {
                if let Some(gpu) = overview_gpu_state.borrow_mut().take() {
                    unsafe {
                        gpu.renderer.destroy();
                    }
                }
            }
        });
    }

    // ==================== SECTION 2: Live Metrics ====================
    let metrics_title = Label::new(Some("Live Metrics"));
    metrics_title.set_xalign(0.0);
    debug_panel.append(&metrics_title);

    let stats_label = Label::new(Some(
        "Camera: zoom=1.00x, center=(0.0, 0.0)\nStrokes: total=0, full=0, hint=0, culled=0\nGPU: capsules=0, mega_tris=0",
    ));
    stats_label.set_xalign(0.0);
    stats_label.set_width_chars(38);
    stats_label.set_max_width_chars(42);
    stats_label.set_wrap(true);
    stats_label.set_selectable(true);

    let stats_frame = Frame::new(None);
    stats_frame.set_child(Some(&stats_label));
    debug_panel.append(&stats_frame);

    // ==================== SECTION 3: Live Parameter Control ====================
    let params_title = Label::new(Some("Live Parameters (RenderConfig)"));
    params_title.set_xalign(0.0);
    debug_panel.append(&params_title);

    let create_spin_row = |label_text: &str,
                           min: f64,
                           max: f64,
                           step: f64,
                           digits: u32,
                           default_val: f64|
     -> (gtk4::Box, SpinButton) {
        let row = gtk4::Box::new(Orientation::Horizontal, 8);
        let label = Label::new(Some(label_text));
        label.set_xalign(0.0);
        label.set_hexpand(true);
        row.append(&label);

        let spin = SpinButton::with_range(min, max, step);
        spin.set_digits(digits);
        spin.set_value(default_val);
        spin.set_width_request(100);
        row.append(&spin);

        (row, spin)
    };

    let (cull_row, cull_spin) = create_spin_row(
        "Cull (px)",
        0.0,
        50.0,
        0.1,
        2,
        render_config.borrow().cull_px,
    );
    let (dot_row, dot_spin) = create_spin_row(
        "DotHint (px)",
        0.0,
        100.0,
        0.5,
        2,
        render_config.borrow().dot_hint_px,
    );
    let (seg_row, seg_spin) = create_spin_row(
        "Min segment (px)",
        0.0,
        20.0,
        0.25,
        2,
        render_config.borrow().min_segment_px,
    );
    let (fade_start_row, fade_start_spin) = create_spin_row(
        "Fade Start Radius (px)",
        50.0,
        5000.0,
        50.0,
        0,
        render_config.borrow().fade_start_radius_px,
    );
    let (fade_end_row, fade_end_spin) = create_spin_row(
        "Fade End Radius (px)",
        100.0,
        10_000.0,
        100.0,
        0,
        render_config.borrow().fade_end_radius_px,
    );

    cull_row.set_tooltip_text(Some(
        "Striche, die auf dem Bildschirm kleiner als dieser Wert sind, werden komplett übersprungen (Performance).",
    ));
    dot_row.set_tooltip_text(Some(
        "Striche zwischen Cull und diesem Wert werden beim Rauszoomen als kleiner blauer Hinweis-Punkt gezeichnet.",
    ));
    seg_row.set_tooltip_text(Some(
        "Zwischenpunkte eines Strichs, die näher als dieser Pixel-Abstand beieinanderliegen, werden beim Zeichnen übersprungen.",
    ));
    fade_start_row.set_tooltip_text(Some(
        "Ab diesem Referenz-Radius (in Pixeln) beginnen übergroße Striche weich auszufaden.",
    ));
    fade_end_row.set_tooltip_text(Some(
        "Ab diesem Referenz-Radius sind übergroße Striche komplett ausgefadet und kosten 0 GPU.",
    ));

    debug_panel.append(&cull_row);
    debug_panel.append(&dot_row);
    debug_panel.append(&seg_row);
    debug_panel.append(&fade_start_row);
    debug_panel.append(&fade_end_row);

    let show_grid_check = CheckButton::with_label("Show Grid");
    show_grid_check.set_active(render_config.borrow().show_grid);
    show_grid_check.set_tooltip_text(Some(
        "Blendet das adaptive Infinite-Zoom-Punktraster im Hintergrund ein oder aus.",
    ));
    debug_panel.append(&show_grid_check);

    let color_lod_check = CheckButton::with_label("Color by LOD");
    color_lod_check.set_active(render_config.borrow().color_by_lod);
    color_lod_check.set_tooltip_text(Some(
        "Färbt Striche nach ihrem aktiven Render-Modus/LOD-Level ein (siehe Legende darunter).",
    ));
    debug_panel.append(&color_lod_check);

    let continuous_redraw_check = CheckButton::with_label("Continuous Redraw (VSync)");
    continuous_redraw_check.set_active(false);
    continuous_redraw_check.set_tooltip_text(Some(
        "Rendert jeden Display-Frame (VSync) kontinuierlich neu für Live-Performance-Messungen. Standardmäßig aus (0% Last im Leerlauf).",
    ));
    debug_panel.append(&continuous_redraw_check);

    let legend_label = Label::new(None);
    legend_label.set_xalign(0.0);
    legend_label.set_wrap(true);
    legend_label.set_markup(
        "<span size='small'>\
        <span foreground='#1a8c33'>■</span> <b>Grün:</b> SDF-Capsule (Voll)\n\
        <span foreground='#eb6b0d'>■</span> <b>Orange:</b> Fade-Zone / LOD\n\
        <span foreground='#2673f2'>■</span> <b>Blau:</b> DotHint (Winzig)\n\
        <span foreground='#888888'>■</span> <b>Grau (Overview):</b> Culled / Out\n\
        <span foreground='#e62626'>■</span> <b>Rot:</b> Hauptkamera-Ausschnitt\
        </span>",
    );
    debug_panel.append(&legend_label);

    // Stresstest-Buttons row
    let stress_row = gtk4::Box::new(Orientation::Horizontal, 8);
    let btn_10k = Button::with_label("+10k Strokes");
    let btn_50k = Button::with_label("+50k Strokes");
    let stress_tooltip = "Erzeugt 10.000 / 50.000 Multi-Scale-Teststriche über 5 Zoom-Ebenen für den Performance-Test.";
    btn_10k.set_tooltip_text(Some(stress_tooltip));
    btn_50k.set_tooltip_text(Some(stress_tooltip));
    btn_10k.set_hexpand(true);
    btn_50k.set_hexpand(true);
    stress_row.append(&btn_10k);
    stress_row.append(&btn_50k);
    debug_panel.append(&stress_row);

    let reset_defaults_btn = Button::with_label("Reset Defaults");
    debug_panel.append(&reset_defaults_btn);

    // Continuous redraw tick callback (only active when benchmark checkbox is checked)
    {
        let tick_id: Rc<RefCell<Option<gtk4::TickCallbackId>>> = Rc::new(RefCell::new(None));
        let gl_area_tick = gl_area.clone();
        let qb = Rc::clone(&queue_both);
        continuous_redraw_check.connect_toggled(move |chk| {
            if chk.is_active() {
                if tick_id.borrow().is_none() {
                    let qb_inner = Rc::clone(&qb);
                    let id = gl_area_tick.add_tick_callback(move |_widget, _clock| {
                        qb_inner();
                        glib::ControlFlow::Continue
                    });
                    *tick_id.borrow_mut() = Some(id);
                }
            } else if let Some(id) = tick_id.borrow_mut().take() {
                id.remove();
            }
        });
    }

    // Connect spin & check callbacks to update RenderConfig and queue render
    {
        let rc = Rc::clone(&render_config);
        let qb = Rc::clone(&queue_both);
        cull_spin.connect_value_changed(move |spin| {
            rc.borrow_mut().cull_px = spin.value();
            qb();
        });
    }
    {
        let rc = Rc::clone(&render_config);
        let qb = Rc::clone(&queue_both);
        dot_spin.connect_value_changed(move |spin| {
            rc.borrow_mut().dot_hint_px = spin.value();
            qb();
        });
    }
    {
        let rc = Rc::clone(&render_config);
        let qb = Rc::clone(&queue_both);
        seg_spin.connect_value_changed(move |spin| {
            rc.borrow_mut().min_segment_px = spin.value();
            qb();
        });
    }
    {
        let rc = Rc::clone(&render_config);
        let qb = Rc::clone(&queue_both);
        fade_start_spin.connect_value_changed(move |spin| {
            rc.borrow_mut().fade_start_radius_px = spin.value();
            qb();
        });
    }
    {
        let rc = Rc::clone(&render_config);
        let qb = Rc::clone(&queue_both);
        fade_end_spin.connect_value_changed(move |spin| {
            rc.borrow_mut().fade_end_radius_px = spin.value();
            qb();
        });
    }
    {
        let rc = Rc::clone(&render_config);
        let qb = Rc::clone(&queue_both);
        show_grid_check.connect_toggled(move |chk| {
            rc.borrow_mut().show_grid = chk.is_active();
            qb();
        });
    }
    {
        let rc = Rc::clone(&render_config);
        let qb = Rc::clone(&queue_both);
        color_lod_check.connect_toggled(move |chk| {
            rc.borrow_mut().color_by_lod = chk.is_active();
            qb();
        });
    }

    // Stress test buttons connect handlers
    {
        let canvas_state = Rc::clone(&canvas_state);
        let queue_both = Rc::clone(&queue_both);
        let status_label = status_label.clone();
        btn_10k.connect_clicked(move |_| {
            canvas_state
                .borrow_mut()
                .generate_stress_test_strokes(10_000);
            let state = canvas_state.borrow();
            let zoom = state.camera.zoom;
            let strokes_count = state.stroke_count();
            drop(state);
            queue_both();
            status_label.set_text(&format!(
                "Source: None | Pressure: 0.00 | Zoom: {} | Strokes: {}",
                format_zoom(zoom),
                strokes_count
            ));
        });
    }

    {
        let canvas_state = Rc::clone(&canvas_state);
        let queue_both = Rc::clone(&queue_both);
        let status_label = status_label.clone();
        btn_50k.connect_clicked(move |_| {
            canvas_state
                .borrow_mut()
                .generate_stress_test_strokes(50_000);
            let state = canvas_state.borrow();
            let zoom = state.camera.zoom;
            let strokes_count = state.stroke_count();
            drop(state);
            queue_both();
            status_label.set_text(&format!(
                "Source: None | Pressure: 0.00 | Zoom: {} | Strokes: {}",
                format_zoom(zoom),
                strokes_count
            ));
        });
    }

    // Reset Defaults button callback
    {
        let render_config = Rc::clone(&render_config);
        let cull_spin = cull_spin.clone();
        let dot_spin = dot_spin.clone();
        let seg_spin = seg_spin.clone();
        let fade_start_spin = fade_start_spin.clone();
        let fade_end_spin = fade_end_spin.clone();
        let show_grid_check = show_grid_check.clone();
        let color_lod_check = color_lod_check.clone();
        let queue_both = Rc::clone(&queue_both);

        reset_defaults_btn.connect_clicked(move |_| {
            let def = RenderConfig::default();
            {
                let mut cfg = render_config.borrow_mut();
                *cfg = def;
            }
            cull_spin.set_value(def.cull_px);
            dot_spin.set_value(def.dot_hint_px);
            seg_spin.set_value(def.min_segment_px);
            fade_start_spin.set_value(def.fade_start_radius_px);
            fade_end_spin.set_value(def.fade_end_radius_px);
            show_grid_check.set_active(def.show_grid);
            color_lod_check.set_active(def.color_by_lod);
            queue_both();
        });
    }

    // ==================== GLArea Realize / Render / Unrealize (Main) ====================
    {
        let gpu_state = Rc::clone(&gpu_state);
        gl_area.connect_realize(move |area| {
            if let Some(gpu) = init_gpu_state(area) {
                gpu_state.borrow_mut().replace(gpu);
            }
        });
    }

    {
        let canvas_state = Rc::clone(&canvas_state);
        let gpu_state = Rc::clone(&gpu_state);
        let render_config = Rc::clone(&render_config);
        let stats_label = stats_label.clone();
        let debug_panel = debug_panel.clone();
        let last_stats_text = Rc::new(RefCell::new(String::new()));
        let ema_render_ms = Rc::new(Cell::new(0.0));

        gl_area.connect_render(move |area, _context| {
            let vw = area.width() as f64;
            let vh = area.height() as f64;
            let scale = area.scale_factor();

            if vw > 0.0 && vh > 0.0 {
                if let Some(gpu) = gpu_state.borrow_mut().as_mut() {
                    let t0 = std::time::Instant::now();
                    let stats = gpu.renderer.render_with_options(
                        &canvas_state.borrow(),
                        None,
                        None,
                        None,
                        &render_config.borrow(),
                        vw,
                        vh,
                        scale,
                    );
                    let ms = t0.elapsed().as_secs_f64() * 1000.0;
                    let prev = ema_render_ms.get();
                    let ema = if prev == 0.0 { ms } else { prev * 0.8 + ms * 0.2 };
                    ema_render_ms.set(ema);

                    if debug_panel.is_visible() {
                        let state = canvas_state.borrow();
                        let cam = &state.camera;
                        let stats_text = format!(
                            "Render: {:.2} ms | Zoom: {}\nCenter: ({:.1}, {:.1})\nStrokes: total={}, rtree={}, full={}, hint={}\nGPU: capsules={}",
                            ema,
                            format_zoom(cam.zoom),
                            cam.center.x,
                            cam.center.y,
                            stats.strokes_total,
                            stats.strokes_queried,
                            stats.strokes_full,
                            stats.strokes_dot_hint,
                            stats.capsule_instances,
                        );
                        if *last_stats_text.borrow() != stats_text {
                            *last_stats_text.borrow_mut() = stats_text.clone();
                            let label = stats_label.clone();
                            glib::idle_add_local_once(move || {
                                label.set_text(&stats_text);
                            });
                        }
                    }
                }
            }
            glib::Propagation::Stop
        });
    }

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

    let sync_history_buttons = {
        let canvas_state = Rc::clone(&canvas_state);
        let undo_btn = undo_btn.clone();
        let redo_btn = redo_btn.clone();
        Rc::new(move || {
            let state = canvas_state.borrow();
            undo_btn.set_sensitive(state.can_undo());
            redo_btn.set_sensitive(state.can_redo());
        })
    };

    let save_to_path = {
        let canvas_state = Rc::clone(&canvas_state);
        let current_file = Rc::clone(&current_file);
        let window = window.clone();
        let status_label = status_label.clone();
        Rc::new(move |path: PathBuf| {
            let state = canvas_state.borrow();
            let res = brainstorm_core::storage::save_board(&path, &state);
            let zoom = state.camera.zoom;
            let stroke_count = state.stroke_count();
            drop(state);

            match res {
                Ok(()) => {
                    *current_file.borrow_mut() = Some(path.clone());
                    update_window_title(&window, Some(&path));
                    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("Board");
                    status_label.set_text(&format!(
                        "Gespeichert: {name} | Zoom: {} | Strokes: {stroke_count}",
                        format_zoom(zoom)
                    ));
                }
                Err(err) => {
                    status_label.set_text(&format!("Fehler beim Speichern: {err}"));
                }
            }
        })
    };

    let perform_save_as = {
        let current_file = Rc::clone(&current_file);
        let window = window.clone();
        let status_label = status_label.clone();
        let save_to_path = Rc::clone(&save_to_path);
        Rc::new(move || {
            let dialog = build_brainstorm_file_dialog("Board speichern unter");
            if let Some(ref existing) = *current_file.borrow() {
                dialog.set_initial_file(Some(&gio::File::for_path(existing)));
            } else {
                dialog.set_initial_name(Some("untitled.brainstorm"));
            }

            let status_label = status_label.clone();
            let save_to_path = Rc::clone(&save_to_path);
            dialog.save(
                Some(&window),
                gio::Cancellable::NONE,
                move |res| match res {
                    Ok(file) => {
                        if let Some(path) = file.path() {
                            save_to_path(ensure_brainstorm_extension(path));
                        } else {
                            status_label.set_text(
                                "Fehler beim Speichern: Ausgewählter Pfad ist nicht lokal",
                            );
                        }
                    }
                    Err(err) => {
                        if !err.matches(gtk4::DialogError::Dismissed) {
                            status_label.set_text(&format!("Fehler beim Speichern: {err}"));
                        }
                    }
                },
            );
        })
    };

    let perform_save = {
        let current_file = Rc::clone(&current_file);
        let save_to_path = Rc::clone(&save_to_path);
        let perform_save_as = Rc::clone(&perform_save_as);
        Rc::new(move || {
            let existing = current_file.borrow().clone();
            if let Some(path) = existing {
                save_to_path(path);
            } else {
                perform_save_as();
            }
        })
    };

    let perform_open = {
        let canvas_state = Rc::clone(&canvas_state);
        let current_file = Rc::clone(&current_file);
        let window = window.clone();
        let queue_both = Rc::clone(&queue_both);
        let sync_history_buttons = Rc::clone(&sync_history_buttons);
        let status_label = status_label.clone();
        let gl_area = gl_area.clone();
        let gpu_state = Rc::clone(&gpu_state);
        let overview_gl_area_ref = Rc::clone(&overview_gl_area_ref);
        let overview_gpu_state = Rc::clone(&overview_gpu_state);
        Rc::new(move || {
            let dialog = build_brainstorm_file_dialog("Board öffnen");
            if let Some(ref existing) = *current_file.borrow() {
                dialog.set_initial_file(Some(&gio::File::for_path(existing)));
            }

            let canvas_state = Rc::clone(&canvas_state);
            let current_file = Rc::clone(&current_file);
            let window_cb = window.clone();
            let queue_both = Rc::clone(&queue_both);
            let sync_history_buttons = Rc::clone(&sync_history_buttons);
            let status_label = status_label.clone();
            let gl_area_open = gl_area.clone();
            let gpu_state_open = Rc::clone(&gpu_state);
            let overview_gl_area_ref_open = Rc::clone(&overview_gl_area_ref);
            let overview_gpu_state_open = Rc::clone(&overview_gpu_state);
            dialog.open(
                Some(&window),
                gio::Cancellable::NONE,
                move |res| match res {
                    Ok(file) => {
                        let Some(path) = file.path() else {
                            status_label
                                .set_text("Fehler beim Öffnen: Ausgewählter Pfad ist nicht lokal");
                            return;
                        };
                        match brainstorm_core::storage::load_board(&path) {
                            Ok(loaded) => {
                                let zoom = loaded.camera.zoom;
                                let stroke_count = loaded.stroke_count();
                                *canvas_state.borrow_mut() = loaded;
                                *current_file.borrow_mut() = Some(path.clone());
                                if gl_area_open.is_realized() {
                                    gl_area_open.make_current();
                                    if gl_area_open.error().is_none() {
                                        if let Some(gpu) = gpu_state_open.borrow_mut().as_mut() {
                                            unsafe {
                                                gpu.renderer.clear_textures();
                                            }
                                        }
                                    }
                                }
                                if let Some(ref o_area) = *overview_gl_area_ref_open.borrow() {
                                    if o_area.is_realized() {
                                        o_area.make_current();
                                        if o_area.error().is_none() {
                                            if let Some(gpu) =
                                                overview_gpu_state_open.borrow_mut().as_mut()
                                            {
                                                unsafe {
                                                    gpu.renderer.clear_textures();
                                                }
                                            }
                                        }
                                    }
                                }
                                update_window_title(&window_cb, Some(&path));
                                sync_history_buttons();
                                let name =
                                    path.file_name().and_then(|n| n.to_str()).unwrap_or("Board");
                                status_label.set_text(&format!(
                                    "Geladen: {name} | Zoom: {} | Strokes: {stroke_count}",
                                    format_zoom(zoom)
                                ));
                                queue_both();
                            }
                            Err(err) => {
                                status_label.set_text(&format!("Fehler beim Öffnen: {err}"));
                            }
                        }
                    }
                    Err(err) => {
                        if !err.matches(gtk4::DialogError::Dismissed) {
                            status_label.set_text(&format!("Fehler beim Öffnen: {err}"));
                        }
                    }
                },
            );
        })
    };

    let perform_insert = {
        let canvas_state = Rc::clone(&canvas_state);
        let window = window.clone();
        let gl_area = gl_area.clone();
        let queue_both = Rc::clone(&queue_both);
        let sync_history_buttons = Rc::clone(&sync_history_buttons);
        let status_label = status_label.clone();
        Rc::new(move || {
            let dialog = build_media_file_dialog();
            let canvas_state = Rc::clone(&canvas_state);
            let gl_area = gl_area.clone();
            let queue_both = Rc::clone(&queue_both);
            let sync_history_buttons = Rc::clone(&sync_history_buttons);
            let status_label = status_label.clone();

            dialog.open(
                Some(&window),
                gio::Cancellable::NONE,
                move |res| match res {
                    Ok(file) => {
                        let Some(path) = file.path() else {
                            status_label.set_text(
                                "Fehler beim Einfügen: Ausgewählter Pfad ist nicht lokal",
                            );
                            return;
                        };
                        let bytes = match std::fs::read(&path) {
                            Ok(b) => b,
                            Err(err) => {
                                status_label.set_text(&format!("Fehler beim Lesen: {err}"));
                                return;
                            }
                        };
                        let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("Datei");
                        let ext = path
                            .extension()
                            .and_then(|e| e.to_str())
                            .map(|e| e.to_ascii_lowercase())
                            .unwrap_or_default();

                        let vw = gl_area.width() as f64;
                        let (center, zoom) = {
                            let state = canvas_state.borrow();
                            (state.camera.center, state.camera.zoom)
                        };

                        match ext.as_str() {
                            "pdf" => match inspect_pdf(&bytes) {
                                Ok(info) => {
                                    let page_w = (vw.max(400.0) * 0.55) / zoom;
                                    let aspect =
                                        info.page_height_pts / info.page_width_pts.max(1.0);
                                    let page_h = page_w * aspect;
                                    let gap = page_w * 0.04;
                                    let start_x = center.x - page_w * 0.5;
                                    let start_y = center.y - page_h * 0.5;

                                    {
                                        let mut state = canvas_state.borrow_mut();
                                        let asset_id = state
                                            .add_media_asset("application/pdf".to_string(), bytes);
                                        let mut items =
                                            Vec::with_capacity(info.page_count as usize);
                                        for p in 1..=info.page_count {
                                            let y = start_y + (p - 1) as f64 * (page_h + gap);
                                            items.push((
                                                asset_id,
                                                MediaKind::PdfPage { page_index: p },
                                                start_x,
                                                y,
                                                page_w,
                                                page_h,
                                            ));
                                        }
                                        state.add_media_items_with_undo(items);
                                    }

                                    sync_history_buttons();
                                    queue_both();
                                    status_label.set_text(&format!(
                                        "PDF eingefügt: {name} ({} Seiten)",
                                        info.page_count
                                    ));
                                }
                                Err(err) => {
                                    status_label
                                        .set_text(&format!("Fehler beim PDF-Import: {err}"));
                                }
                            },
                            "png" | "jpg" | "jpeg" | "webp" | "bmp" | "gif" => {
                                match decode_image_bytes(&bytes) {
                                    Ok(decoded) => {
                                        let img_w = (vw.max(400.0) * 0.5) / zoom;
                                        let img_h = img_w
                                            * (decoded.height as f64 / decoded.width.max(1) as f64);
                                        let x = center.x - img_w * 0.5;
                                        let y = center.y - img_h * 0.5;
                                        let mime = match ext.as_str() {
                                            "png" => "image/png",
                                            "jpg" | "jpeg" => "image/jpeg",
                                            "webp" => "image/webp",
                                            "bmp" => "image/bmp",
                                            "gif" => "image/gif",
                                            _ => "application/octet-stream",
                                        };

                                        {
                                            let mut state = canvas_state.borrow_mut();
                                            let asset_id =
                                                state.add_media_asset(mime.to_string(), bytes);
                                            state.add_media_items_with_undo(vec![(
                                                asset_id,
                                                MediaKind::Image,
                                                x,
                                                y,
                                                img_w,
                                                img_h,
                                            )]);
                                        }

                                        sync_history_buttons();
                                        queue_both();
                                        status_label.set_text(&format!(
                                            "Bild eingefügt: {name} ({}x{})",
                                            decoded.width, decoded.height
                                        ));
                                    }
                                    Err(err) => {
                                        status_label
                                            .set_text(&format!("Fehler beim Bild-Import: {err}"));
                                    }
                                }
                            }
                            _ => {
                                status_label
                                    .set_text(&format!("Nicht unterstütztes Dateiformat: {name}"));
                            }
                        }
                    }
                    Err(err) => {
                        if !err.matches(gtk4::DialogError::Dismissed) {
                            status_label.set_text(&format!("Fehler beim Einfügen: {err}"));
                        }
                    }
                },
            );
        })
    };

    {
        let perform_save = Rc::clone(&perform_save);
        save_button.connect_clicked(move |_| {
            perform_save();
        });
    }

    {
        let perform_open = Rc::clone(&perform_open);
        open_button.connect_clicked(move |_| {
            perform_open();
        });
    }

    {
        let perform_insert = Rc::clone(&perform_insert);
        insert_button.connect_clicked(move |_| {
            perform_insert();
        });
    }

    let perform_undo = {
        let canvas_state = Rc::clone(&canvas_state);
        let queue_both = Rc::clone(&queue_both);
        let sync_history_buttons = Rc::clone(&sync_history_buttons);
        let status_label = status_label.clone();
        Rc::new(move || {
            let mut state = canvas_state.borrow_mut();
            if state.undo() {
                let zoom = state.camera.zoom;
                let stroke_count = state.stroke_count();
                drop(state);
                sync_history_buttons();
                queue_both();
                status_label.set_text(&format!(
                    "Source: Undo | Pressure: 0.00 | Zoom: {} | Strokes: {}",
                    format_zoom(zoom),
                    stroke_count
                ));
            }
        })
    };

    let perform_redo = {
        let canvas_state = Rc::clone(&canvas_state);
        let queue_both = Rc::clone(&queue_both);
        let sync_history_buttons = Rc::clone(&sync_history_buttons);
        let status_label = status_label.clone();
        Rc::new(move || {
            let mut state = canvas_state.borrow_mut();
            if state.redo() {
                let zoom = state.camera.zoom;
                let stroke_count = state.stroke_count();
                drop(state);
                sync_history_buttons();
                queue_both();
                status_label.set_text(&format!(
                    "Source: Redo | Pressure: 0.00 | Zoom: {} | Strokes: {}",
                    format_zoom(zoom),
                    stroke_count
                ));
            }
        })
    };

    {
        let perform_undo = Rc::clone(&perform_undo);
        undo_btn.connect_clicked(move |_| {
            perform_undo();
        });
    }

    {
        let perform_redo = Rc::clone(&perform_redo);
        redo_btn.connect_clicked(move |_| {
            perform_redo();
        });
    }

    // Clear button callback
    {
        let canvas_state = Rc::clone(&canvas_state);
        let queue_both = Rc::clone(&queue_both);
        let sync_history_buttons = Rc::clone(&sync_history_buttons);
        let status_label = status_label.clone();
        clear_button.connect_clicked(move |_| {
            let mut state = canvas_state.borrow_mut();
            state.clear();
            let zoom = state.camera.zoom;
            let stroke_count = state.stroke_count();
            drop(state);
            sync_history_buttons();
            queue_both();
            status_label.set_text(&format!(
                "Source: None | Pressure: 0.00 | Zoom: {} | Strokes: {}",
                format_zoom(zoom),
                stroke_count
            ));
        });
    }

    // Reset View button callback
    {
        let canvas_state = Rc::clone(&canvas_state);
        let queue_both = Rc::clone(&queue_both);
        let status_label = status_label.clone();
        reset_view_button.connect_clicked(move |_| {
            let mut state = canvas_state.borrow_mut();
            state.camera.reset();
            let zoom = state.camera.zoom;
            let strokes_count = state.stroke_count();
            drop(state);
            queue_both();
            status_label.set_text(&format!(
                "Source: None | Pressure: 0.00 | Zoom: {} | Strokes: {}",
                format_zoom(zoom),
                strokes_count
            ));
        });
    }

    // Stylus Gesture
    let stylus = GestureStylus::new();
    let stylus_erasing = Rc::new(Cell::new(false));
    let stylus_active = Rc::new(Cell::new(false));
    {
        let gl_area_prox = gl_area.clone();
        stylus.connect_proximity(move |_gesture, _x, _y| {
            gl_area_prox.set_cursor_from_name(Some("none"));
        });
    }

    {
        let canvas_state = Rc::clone(&canvas_state);
        let gl_area = gl_area.clone();
        let queue_both = Rc::clone(&queue_both);
        let status_label = status_label.clone();
        let active_tool = Rc::clone(&active_tool);
        let active_color = Rc::clone(&active_color);
        let pen_screen_width = Rc::clone(&pen_screen_width);
        let stylus_erasing = Rc::clone(&stylus_erasing);
        let stylus_active = Rc::clone(&stylus_active);

        stylus.connect_down(move |gesture, x, y| {
            // Claim sequence so GestureDrag (mouse fallback) never fires concurrently for stylus events.
            gesture.set_state(gtk4::EventSequenceState::Claimed);
            stylus_active.set(true);
            gl_area.set_cursor_from_name(Some("none"));
            let pressure = gesture.axis(gdk::AxisUse::Pressure).unwrap_or(0.5) as f32;

            let state = canvas_state.borrow();
            let vw = gl_area.width() as f64;
            let vh = gl_area.height() as f64;
            let world_pt = state.camera.screen_to_world(x, y, vw, vh);
            let zoom = state.camera.zoom;
            drop(state);

            let side_button_held = gesture
                .current_event_state()
                .intersects(gdk::ModifierType::BUTTON2_MASK | gdk::ModifierType::BUTTON3_MASK);
            let is_eraser = active_tool.get() == ActiveTool::Eraser
                || side_button_held
                || gesture
                    .device_tool()
                    .is_some_and(|t| t.tool_type() == gdk::DeviceToolType::Eraser);

            if is_eraser {
                stylus_erasing.set(true);
                let mut state = canvas_state.borrow_mut();
                state.begin_erase();
                state.erase_at(world_pt, ERASER_SCREEN_RADIUS / zoom);
                let stroke_count = state.stroke_count();
                drop(state);

                status_label.set_text(&format!(
                    "Source: Stylus (Eraser) | Pressure: {:.2} | Zoom: {} | Strokes: {}",
                    pressure,
                    format_zoom(zoom),
                    stroke_count
                ));
            } else {
                stylus_erasing.set(false);
                let world_width = pen_screen_width.get() / zoom;
                canvas_state.borrow_mut().begin_stroke_colored(
                    world_width,
                    active_color.get(),
                    world_pt,
                    pressure,
                );

                let stroke_count = canvas_state.borrow().stroke_count() + 1;
                status_label.set_text(&format!(
                    "Source: Stylus | Pressure: {:.2} | Zoom: {} | Strokes: {}",
                    pressure,
                    format_zoom(zoom),
                    stroke_count
                ));
            }

            queue_both();
        });
    }

    {
        let canvas_state = Rc::clone(&canvas_state);
        let gl_area = gl_area.clone();
        let queue_both = Rc::clone(&queue_both);
        let status_label = status_label.clone();
        let stylus_erasing = Rc::clone(&stylus_erasing);

        stylus.connect_motion(move |gesture, x, y| {
            let pressure = gesture.axis(gdk::AxisUse::Pressure).unwrap_or(0.5) as f32;

            let state = canvas_state.borrow();
            let vw = gl_area.width() as f64;
            let vh = gl_area.height() as f64;
            let world_pt = state.camera.screen_to_world(x, y, vw, vh);
            let zoom = state.camera.zoom;
            drop(state);

            if stylus_erasing.get() {
                let erased = canvas_state
                    .borrow_mut()
                    .erase_at(world_pt, ERASER_SCREEN_RADIUS / zoom);
                if erased > 0 {
                    let stroke_count = canvas_state.borrow().stroke_count();
                    status_label.set_text(&format!(
                        "Source: Stylus (Eraser) | Pressure: {:.2} | Zoom: {} | Strokes: {}",
                        pressure,
                        format_zoom(zoom),
                        stroke_count
                    ));
                    queue_both();
                }
            } else {
                canvas_state.borrow_mut().append_point(world_pt, pressure);

                let stroke_count = canvas_state.borrow().stroke_count() + 1;
                status_label.set_text(&format!(
                    "Source: Stylus | Pressure: {:.2} | Zoom: {} | Strokes: {}",
                    pressure,
                    format_zoom(zoom),
                    stroke_count
                ));

                queue_both();
            }
        });
    }

    {
        let canvas_state = Rc::clone(&canvas_state);
        let gl_area = gl_area.clone();
        let queue_both = Rc::clone(&queue_both);
        let sync_history_buttons = Rc::clone(&sync_history_buttons);
        let status_label = status_label.clone();
        let stylus_erasing = Rc::clone(&stylus_erasing);
        let stylus_active = Rc::clone(&stylus_active);

        stylus.connect_up(move |gesture, x, y| {
            stylus_active.set(false);
            let pressure = gesture.axis(gdk::AxisUse::Pressure).unwrap_or(0.5) as f32;
            let state = canvas_state.borrow();
            let vw = gl_area.width() as f64;
            let vh = gl_area.height() as f64;
            let world_pt = state.camera.screen_to_world(x, y, vw, vh);
            let zoom = state.camera.zoom;
            drop(state);

            if stylus_erasing.get() {
                canvas_state.borrow_mut().end_erase();
                stylus_erasing.set(false);
                sync_history_buttons();

                let stroke_count = canvas_state.borrow().stroke_count();
                status_label.set_text(&format!(
                    "Source: Stylus (Eraser) | Pressure: {:.2} | Zoom: {} | Strokes: {}",
                    pressure,
                    format_zoom(zoom),
                    stroke_count
                ));
            } else {
                {
                    let mut c = canvas_state.borrow_mut();
                    c.append_point(world_pt, pressure);
                    c.end_stroke();
                }
                sync_history_buttons();

                let stroke_count = canvas_state.borrow().stroke_count();
                status_label.set_text(&format!(
                    "Source: Stylus | Pressure: {:.2} | Zoom: {} | Strokes: {}",
                    pressure,
                    format_zoom(zoom),
                    stroke_count
                ));
            }

            queue_both();
        });
    }

    gl_area.add_controller(stylus);

    // Mouse Fallback & Panning GestureDrag
    let drag = GestureDrag::new();
    drag.set_button(0);
    let drag_erasing = Rc::new(Cell::new(false));
    let drag_panning = Rc::new(Cell::new(false));

    {
        let canvas_state = Rc::clone(&canvas_state);
        let gl_area = gl_area.clone();
        let queue_both = Rc::clone(&queue_both);
        let status_label = status_label.clone();
        let space_held = Rc::clone(&space_held);
        let last_pan_offset = Rc::clone(&last_pan_offset);
        let active_tool = Rc::clone(&active_tool);
        let active_color = Rc::clone(&active_color);
        let pen_screen_width = Rc::clone(&pen_screen_width);
        let drag_erasing = Rc::clone(&drag_erasing);
        let drag_panning = Rc::clone(&drag_panning);
        let stylus_active = Rc::clone(&stylus_active);

        drag.connect_drag_begin(move |gesture, x, y| {
            if stylus_active.get() || !is_pointer_fallback(gesture) {
                return;
            }

            let button = gesture.current_button();
            let is_panning = button == 2 || button == 3 || space_held.get();
            drag_panning.set(is_panning);

            if is_panning {
                drag_erasing.set(false);
                last_pan_offset.set((0.0, 0.0));
            } else {
                let state = canvas_state.borrow();
                let vw = gl_area.width() as f64;
                let vh = gl_area.height() as f64;
                let world_pt = state.camera.screen_to_world(x, y, vw, vh);
                let zoom = state.camera.zoom;
                drop(state);

                if active_tool.get() == ActiveTool::Eraser {
                    drag_erasing.set(true);
                    let mut state = canvas_state.borrow_mut();
                    state.begin_erase();
                    state.erase_at(world_pt, ERASER_SCREEN_RADIUS / zoom);
                    let stroke_count = state.stroke_count();
                    drop(state);

                    status_label.set_text(&format!(
                        "Source: Mouse (Eraser) | Pressure: 0.50 | Zoom: {} | Strokes: {}",
                        format_zoom(zoom),
                        stroke_count
                    ));
                    queue_both();
                } else {
                    drag_erasing.set(false);
                    let world_width = pen_screen_width.get() / zoom;
                    canvas_state.borrow_mut().begin_stroke_colored(
                        world_width,
                        active_color.get(),
                        world_pt,
                        0.5,
                    );

                    let stroke_count = canvas_state.borrow().stroke_count() + 1;
                    status_label.set_text(&format!(
                        "Source: Mouse | Pressure: 0.50 | Zoom: {} | Strokes: {}",
                        format_zoom(zoom),
                        stroke_count
                    ));
                    queue_both();
                }
            }
        });
    }

    {
        let canvas_state = Rc::clone(&canvas_state);
        let gl_area = gl_area.clone();
        let queue_both = Rc::clone(&queue_both);
        let status_label = status_label.clone();
        let last_pan_offset = Rc::clone(&last_pan_offset);
        let drag_erasing = Rc::clone(&drag_erasing);
        let drag_panning = Rc::clone(&drag_panning);
        let stylus_active = Rc::clone(&stylus_active);

        drag.connect_drag_update(move |gesture, offset_x, offset_y| {
            if stylus_active.get() || !is_pointer_fallback(gesture) {
                return;
            }

            if drag_panning.get() {
                let (prev_x, prev_y) = last_pan_offset.get();
                let dx = offset_x - prev_x;
                let dy = offset_y - prev_y;
                last_pan_offset.set((offset_x, offset_y));

                canvas_state.borrow_mut().camera.pan_screen_delta(dx, dy);
                queue_both();
            } else if let Some((start_x, start_y)) = gesture.start_point() {
                let x = start_x + offset_x;
                let y = start_y + offset_y;

                let state = canvas_state.borrow();
                let vw = gl_area.width() as f64;
                let vh = gl_area.height() as f64;
                let world_pt = state.camera.screen_to_world(x, y, vw, vh);
                let zoom = state.camera.zoom;
                drop(state);

                if drag_erasing.get() {
                    let erased = canvas_state
                        .borrow_mut()
                        .erase_at(world_pt, ERASER_SCREEN_RADIUS / zoom);
                    if erased > 0 {
                        let stroke_count = canvas_state.borrow().stroke_count();
                        status_label.set_text(&format!(
                            "Source: Mouse (Eraser) | Pressure: 0.50 | Zoom: {} | Strokes: {}",
                            format_zoom(zoom),
                            stroke_count
                        ));
                        queue_both();
                    }
                } else {
                    canvas_state.borrow_mut().append_point(world_pt, 0.5);
                    queue_both();
                }
            }
        });
    }

    {
        let canvas_state = Rc::clone(&canvas_state);
        let gl_area = gl_area.clone();
        let queue_both = Rc::clone(&queue_both);
        let sync_history_buttons = Rc::clone(&sync_history_buttons);
        let status_label = status_label.clone();
        let drag_erasing = Rc::clone(&drag_erasing);
        let drag_panning = Rc::clone(&drag_panning);
        let stylus_active = Rc::clone(&stylus_active);

        drag.connect_drag_end(move |gesture, offset_x, offset_y| {
            if stylus_active.get() || !is_pointer_fallback(gesture) {
                return;
            }

            if !drag_panning.get() {
                if drag_erasing.get() {
                    canvas_state.borrow_mut().end_erase();
                    drag_erasing.set(false);
                    sync_history_buttons();

                    let state = canvas_state.borrow();
                    let zoom = state.camera.zoom;
                    let stroke_count = state.stroke_count();
                    drop(state);

                    status_label.set_text(&format!(
                        "Source: Mouse (Eraser) | Pressure: 0.50 | Zoom: {} | Strokes: {}",
                        format_zoom(zoom),
                        stroke_count
                    ));
                    queue_both();
                } else if let Some((start_x, start_y)) = gesture.start_point() {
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
                    sync_history_buttons();

                    let stroke_count = canvas_state.borrow().stroke_count();
                    status_label.set_text(&format!(
                        "Source: Mouse | Pressure: 0.50 | Zoom: {} | Strokes: {}",
                        format_zoom(zoom),
                        stroke_count
                    ));

                    queue_both();
                }
            }
            drag_panning.set(false);
        });
    }

    gl_area.add_controller(drag);

    // Scroll Zoom (EventControllerScroll)
    let scroll = EventControllerScroll::new(EventControllerScrollFlags::VERTICAL);
    {
        let canvas_state = Rc::clone(&canvas_state);
        let gl_area = gl_area.clone();
        let queue_both = Rc::clone(&queue_both);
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
            let stroke_count = state.stroke_count();
            drop(state);

            queue_both();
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
        let queue_both = Rc::clone(&queue_both);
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
                let stroke_count = state.stroke_count();
                drop(state);

                queue_both();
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
        let perform_undo = Rc::clone(&perform_undo);
        let perform_redo = Rc::clone(&perform_redo);
        let perform_save = Rc::clone(&perform_save);
        let perform_save_as = Rc::clone(&perform_save_as);
        let perform_open = Rc::clone(&perform_open);
        let perform_insert = Rc::clone(&perform_insert);
        let pen_btn = pen_btn.clone();
        let eraser_btn = eraser_btn.clone();
        let color_btns = color_btns.clone();

        key_controller.connect_key_pressed(move |_controller, keyval, _keycode, state| {
            let ctrl = state.contains(gdk::ModifierType::CONTROL_MASK);
            let shift = state.contains(gdk::ModifierType::SHIFT_MASK);

            if ctrl {
                if (keyval == gdk::Key::s || keyval == gdk::Key::S) && !shift {
                    perform_save();
                    return glib::Propagation::Stop;
                }
                if (keyval == gdk::Key::s || keyval == gdk::Key::S) && shift {
                    perform_save_as();
                    return glib::Propagation::Stop;
                }
                if (keyval == gdk::Key::o || keyval == gdk::Key::O) && !shift {
                    perform_open();
                    return glib::Propagation::Stop;
                }
                if (keyval == gdk::Key::i || keyval == gdk::Key::I) && !shift {
                    perform_insert();
                    return glib::Propagation::Stop;
                }
                if (keyval == gdk::Key::z || keyval == gdk::Key::Z) && !shift {
                    perform_undo();
                    return glib::Propagation::Stop;
                }
                if keyval == gdk::Key::y
                    || keyval == gdk::Key::Y
                    || ((keyval == gdk::Key::z || keyval == gdk::Key::Z) && shift)
                {
                    perform_redo();
                    return glib::Propagation::Stop;
                }
                return glib::Propagation::Proceed;
            }

            if keyval == gdk::Key::space {
                space_held.set(true);
                glib::Propagation::Stop
            } else if keyval == gdk::Key::p || keyval == gdk::Key::P {
                pen_btn.set_active(true);
                glib::Propagation::Stop
            } else if keyval == gdk::Key::e || keyval == gdk::Key::E {
                eraser_btn.set_active(true);
                glib::Propagation::Stop
            } else if let Some(idx) = match keyval {
                gdk::Key::_1 => Some(0),
                gdk::Key::_2 => Some(1),
                gdk::Key::_3 => Some(2),
                gdk::Key::_4 => Some(3),
                gdk::Key::_5 => Some(4),
                gdk::Key::_6 => Some(5),
                _ => None,
            } {
                if let Some(btn) = color_btns.get(idx) {
                    btn.set_active(true);
                }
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
        let queue_both = Rc::clone(&queue_both);
        let status_label = status_label.clone();

        key_controller.connect_key_released(move |_controller, keyval, _keycode, state| {
            if state.contains(gdk::ModifierType::CONTROL_MASK) {
                return;
            }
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
                    let stroke_count = state.stroke_count();
                    drop(state);
                    queue_both();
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

    if let Some(msg) = initial_status {
        status_label.set_text(&msg);
    }

    window.present();
}
