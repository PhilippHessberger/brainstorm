mod theme;
mod toolbar;

use brainstorm_core::{Camera, CanvasState, MediaItem, MediaKind, StrokeColor, WorldPoint};
use brainstorm_renderer::gpu::GpuRenderer;
use brainstorm_renderer::media::{decode_image_bytes, inspect_pdf, PdfRenderWorker};
use brainstorm_renderer::RenderConfig;
use gtk4::prelude::*;
use gtk4::{
    gdk, gio, glib, Application, ApplicationWindow, Button, CheckButton, CssProvider,
    EventControllerKey, EventControllerMotion, EventControllerScroll, EventControllerScrollFlags,
    Frame, GLArea, GestureClick, GestureDrag, GestureStylus, GestureZoom, HeaderBar, Label,
    MenuButton, Orientation, Overlay, Popover, Separator, SpinButton, ToggleButton,
};
use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use theme::ThemeConfig;
use toolbar::{ToolItemId, ToolbarLayout};

const APP_ID: &str = "com.github.phil.brainstorm";
const DEFAULT_WINDOW_TITLE: &str = "Brainstorm – GPU Infinite Canvas";
const ERASER_SCREEN_RADIUS: f64 = 14.0;
const CELL_HALF_STEP: i32 = 18;

const PALETTE_DEFS: [(StrokeColor, &str, &str); 7] = [
    (StrokeColor::BLACK, "swatch-black", "Schwarz (1)"),
    (StrokeColor::BLUE, "swatch-blue", "Blau (2)"),
    (StrokeColor::RED, "swatch-red", "Rot (3)"),
    (StrokeColor::GREEN, "swatch-green", "Grün (4)"),
    (StrokeColor::ORANGE, "swatch-orange", "Orange (5)"),
    (StrokeColor::PURPLE, "swatch-purple", "Violett (6)"),
    (
        StrokeColor::new(0.96, 0.96, 0.96),
        "swatch-white",
        "Weiß (7)",
    ),
];

const WIDTH_DEFS: [(&str, f64, &str); 3] = [
    ("•", 2.0, "Feine Stiftdicke (2 px)"),
    ("●", 4.0, "Mittlere Stiftdicke (4 px)"),
    ("⬤", 8.0, "Dicke Stiftdicke (8 px)"),
];

#[derive(Clone, Copy, PartialEq, Eq)]
enum ActiveTool {
    Pen,
    Eraser,
    Select,
}

#[derive(Clone)]
enum TransformMode {
    Move {
        start_world: WorldPoint,
        orig_x: f64,
        orig_y: f64,
    },
    Scale {
        orig_center: WorldPoint,
        orig_dist: f64,
        orig_w: f64,
        orig_h: f64,
    },
    Rotate {
        orig_center: WorldPoint,
        start_angle: f64,
        orig_rotation: f64,
    },
}

#[derive(Clone)]
struct TransformDragState {
    item_id: u64,
    before: MediaItem,
    mode: TransformMode,
}

fn apply_theme_update(
    theme: &ThemeConfig,
    css_provider: &CssProvider,
    render_config: &Rc<RefCell<RenderConfig>>,
    queue_both: &Rc<dyn Fn()>,
) {
    css_provider.load_from_string(&theme.to_css());
    theme.apply_to_render_config(&mut render_config.borrow_mut());
    theme.save();
    queue_both();
}

fn rgba_from_rgb(rgb: [f32; 3]) -> gdk::RGBA {
    gdk::RGBA::new(rgb[0], rgb[1], rgb[2], 1.0)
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
    let theme_config = Rc::new(RefCell::new(ThemeConfig::load_or_default()));
    let theme_css_provider = CssProvider::new();
    let custom_swatch_css_provider = CssProvider::new();
    theme_css_provider.load_from_string(&theme_config.borrow().to_css());
    if let Some(display) = gdk::Display::default() {
        gtk4::style_context_add_provider_for_display(
            &display,
            &theme_css_provider,
            gtk4::STYLE_PROVIDER_PRIORITY_APPLICATION,
        );
        gtk4::style_context_add_provider_for_display(
            &display,
            &custom_swatch_css_provider,
            gtk4::STYLE_PROVIDER_PRIORITY_APPLICATION + 1,
        );
    }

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
    let shift_held = Rc::new(Cell::new(false));
    let selected_media_id: Rc<Cell<Option<u64>>> = Rc::new(Cell::new(None));
    let transform_drag: Rc<RefCell<Option<TransformDragState>>> = Rc::new(RefCell::new(None));
    let pdf_worker = Rc::new(PdfRenderWorker::new());
    let last_cursor = Rc::new(Cell::new((550.0, 375.0)));
    let last_pan_offset = Rc::new(Cell::new((0.0, 0.0)));
    let last_zoom_scale = Rc::new(Cell::new(1.0));
    let last_pinch_center: Rc<Cell<Option<(f64, f64)>>> = Rc::new(Cell::new(None));

    let gpu_state: Rc<RefCell<Option<GpuState>>> = Rc::new(RefCell::new(None));
    let overview_gpu_state: Rc<RefCell<Option<GpuState>>> = Rc::new(RefCell::new(None));

    let mut initial_rc = RenderConfig::default();
    theme_config
        .borrow()
        .apply_to_render_config(&mut initial_rc);
    let render_config = Rc::new(RefCell::new(initial_rc));
    let overview_camera = Rc::new(RefCell::new(Camera::default()));
    let current_file: Rc<RefCell<Option<PathBuf>>> = Rc::new(RefCell::new(initial_path.clone()));

    let window = ApplicationWindow::builder()
        .application(app)
        .title(DEFAULT_WINDOW_TITLE)
        .default_width(1100)
        .default_height(750)
        .build();
    window.add_css_class("brainstorm-window");
    update_window_title(&window, initial_path.as_deref());

    let header_bar = HeaderBar::new();
    header_bar.add_css_class("brainstorm-header");
    window.set_titlebar(Some(&header_bar));

    // Root layout: main_box (canvas overlay + debug panel) above compact status bar
    let root_box = gtk4::Box::new(Orientation::Vertical, 0);
    window.set_child(Some(&root_box));

    // Main layout container: Horizontal Box containing canvas overlay on left, debug_panel on right
    let main_box = gtk4::Box::new(Orientation::Horizontal, 0);
    main_box.set_vexpand(true);
    root_box.append(&main_box);

    let status_label = Label::new(Some(
        "Source: None | Pressure: 0.00 | Zoom: 1.00x | Strokes: 0",
    ));
    status_label.set_xalign(0.0);
    status_label.add_css_class("brainstorm-statusbar");
    root_box.append(&status_label);

    let gl_area = GLArea::new();
    gl_area.set_hexpand(true);
    gl_area.set_vexpand(true);
    gl_area.set_required_version(3, 3);
    gl_area.set_auto_render(true);

    let canvas_overlay = Overlay::new();
    canvas_overlay.set_hexpand(true);
    canvas_overlay.set_vexpand(true);
    canvas_overlay.set_child(Some(&gl_area));
    main_box.append(&canvas_overlay);

    // Modular Floating Toolbar state (populated after actions & debug panel are wired)
    let toolbar_layout = Rc::new(RefCell::new(ToolbarLayout::load_or_default()));
    let toolbar_edit_mode = Rc::new(Cell::new(false));
    let active_toolbar_widgets: Rc<RefCell<Vec<gtk4::Widget>>> = Rc::new(RefCell::new(Vec::new()));
    let active_toolbar_entries: Rc<RefCell<Vec<(u64, gtk4::Widget)>>> =
        Rc::new(RefCell::new(Vec::new()));
    let last_preset_color_idx = Rc::new(Cell::new(0_usize));
    let custom_color: Rc<Cell<Option<StrokeColor>>> = Rc::new(Cell::new(None));
    let using_custom_color = Rc::new(Cell::new(false));
    let is_fullscreen = Rc::new(Cell::new(false));
    let current_undo_btn: Rc<RefCell<Option<Button>>> = Rc::new(RefCell::new(None));
    let current_redo_btn: Rc<RefCell<Option<Button>>> = Rc::new(RefCell::new(None));
    let current_pen_btn: Rc<RefCell<Option<ToggleButton>>> = Rc::new(RefCell::new(None));
    let current_eraser_btn: Rc<RefCell<Option<ToggleButton>>> = Rc::new(RefCell::new(None));
    let current_select_btn: Rc<RefCell<Option<ToggleButton>>> = Rc::new(RefCell::new(None));
    let current_fullscreen_btn: Rc<RefCell<Option<Button>>> = Rc::new(RefCell::new(None));
    let current_color_btns: Rc<RefCell<[Option<ToggleButton>; 7]>> =
        Rc::new(RefCell::new(Default::default()));

    let toggle_fullscreen = {
        let window = window.clone();
        let is_fullscreen = Rc::clone(&is_fullscreen);
        let current_fullscreen_btn = Rc::clone(&current_fullscreen_btn);
        Rc::new(move || {
            let next = !is_fullscreen.get();
            is_fullscreen.set(next);
            if next {
                window.fullscreen();
            } else {
                window.unfullscreen();
            }
            if let Some(ref btn) = *current_fullscreen_btn.borrow() {
                btn.set_icon_name(if next {
                    "view-restore-symbolic"
                } else {
                    "view-fullscreen-symbolic"
                });
            }
        })
    };

    // Debug Panel (Sidebar)
    let debug_panel = gtk4::Box::new(Orientation::Vertical, 8);
    debug_panel.add_css_class("brainstorm-debug-panel");
    debug_panel.set_width_request(340);
    debug_panel.set_visible(false);
    main_box.append(&debug_panel);

    // Helper closure to queue render on both areas when debug panel is visible
    let gl_area_clone_q = gl_area.clone();
    let overview_gl_area_ref: Rc<RefCell<Option<GLArea>>> = Rc::new(RefCell::new(None));
    let debug_panel_ref = debug_panel.clone();

    let overview_gl_area_ref_q = Rc::clone(&overview_gl_area_ref);
    let queue_both: Rc<dyn Fn()> = Rc::new(move || {
        gl_area_clone_q.queue_render();
        if debug_panel_ref.is_visible() {
            if let Some(ref o_area) = *overview_gl_area_ref_q.borrow() {
                if o_area.is_mapped() && o_area.width() > 0 && o_area.height() > 0 {
                    o_area.queue_render();
                }
            }
        }
    });

    // Theme Popover builder (used by Theme MenuButton in modular floating toolbars)
    let build_theme_popover: Rc<dyn Fn() -> Popover> = {
        let window = window.clone();
        let theme_config = Rc::clone(&theme_config);
        let theme_css_provider = theme_css_provider.clone();
        let render_config = Rc::clone(&render_config);
        let queue_both = Rc::clone(&queue_both);
        Rc::new(move || {
            let theme_popover = Popover::new();
            theme_popover.add_css_class("theme-popover");
            let pop_box = gtk4::Box::new(Orientation::Vertical, 8);
            pop_box.set_margin_top(4);
            pop_box.set_margin_bottom(4);
            pop_box.set_margin_start(4);
            pop_box.set_margin_end(4);

            let presets_title = Label::new(Some("Presets"));
            presets_title.set_xalign(0.0);
            pop_box.append(&presets_title);

            let preset_grid = gtk4::Grid::new();
            preset_grid.set_row_spacing(6);
            preset_grid.set_column_spacing(6);
            preset_grid.set_column_homogeneous(true);

            type PresetDef = (&'static str, fn() -> ThemeConfig, i32, i32);
            let preset_defs: [PresetDef; 4] = [
                ("Papier (Hell)", ThemeConfig::paper, 0, 0),
                ("Reinweiß", ThemeConfig::pure_white, 1, 0),
                ("Dark Mode", ThemeConfig::dark, 0, 1),
                ("Sepia", ThemeConfig::sepia, 1, 1),
            ];
            for (label, preset_fn, col, row) in preset_defs {
                let btn = Button::with_label(label);
                let theme_config = Rc::clone(&theme_config);
                let theme_css_provider = theme_css_provider.clone();
                let render_config = Rc::clone(&render_config);
                let queue_both = Rc::clone(&queue_both);
                btn.connect_clicked(move |_| {
                    let next = preset_fn();
                    *theme_config.borrow_mut() = next;
                    apply_theme_update(&next, &theme_css_provider, &render_config, &queue_both);
                });
                preset_grid.attach(&btn, col, row, 1, 1);
            }
            pop_box.append(&preset_grid);

            pop_box.append(&Separator::new(Orientation::Horizontal));

            let custom_title = Label::new(Some("Farben anpassen"));
            custom_title.set_xalign(0.0);
            pop_box.append(&custom_title);

            #[derive(Clone, Copy)]
            enum ThemeField {
                Bg,
                Grid,
                UiBg,
                UiFg,
                UiAccent,
            }

            let field_defs: [(&str, &str, ThemeField); 5] = [
                ("Hintergrundfarbe", "theme-dot-bg", ThemeField::Bg),
                ("Rasterfarbe", "theme-dot-grid", ThemeField::Grid),
                ("UI-Hintergrund", "theme-dot-ui-bg", ThemeField::UiBg),
                ("UI-Text", "theme-dot-ui-fg", ThemeField::UiFg),
                ("Akzentfarbe", "theme-dot-ui-accent", ThemeField::UiAccent),
            ];
            for (label_text, dot_class, field) in field_defs {
                let row_box = gtk4::Box::new(Orientation::Horizontal, 8);
                let dot = gtk4::Box::new(Orientation::Horizontal, 0);
                dot.add_css_class("theme-color-dot");
                dot.add_css_class(dot_class);
                dot.set_valign(gtk4::Align::Center);
                let lbl = Label::new(Some(label_text));
                lbl.set_xalign(0.0);
                lbl.set_hexpand(true);
                row_box.append(&dot);
                row_box.append(&lbl);

                let btn = Button::new();
                btn.set_child(Some(&row_box));
                let window = window.clone();
                let theme_config = Rc::clone(&theme_config);
                let theme_css_provider = theme_css_provider.clone();
                let render_config = Rc::clone(&render_config);
                let queue_both = Rc::clone(&queue_both);
                btn.connect_clicked(move |_| {
                    let current = *theme_config.borrow();
                    let rgb = match field {
                        ThemeField::Bg => current.bg_color,
                        ThemeField::Grid => current.grid_color,
                        ThemeField::UiBg => current.ui_bg,
                        ThemeField::UiFg => current.ui_fg,
                        ThemeField::UiAccent => current.ui_accent,
                    };
                    let initial_rgba = rgba_from_rgb(rgb);
                    let dialog = gtk4::ColorDialog::builder()
                        .title(label_text)
                        .with_alpha(false)
                        .modal(true)
                        .build();

                    let theme_config = Rc::clone(&theme_config);
                    let theme_css_provider = theme_css_provider.clone();
                    let render_config = Rc::clone(&render_config);
                    let queue_both = Rc::clone(&queue_both);
                    dialog.choose_rgba(
                        Some(&window),
                        Some(&initial_rgba),
                        gio::Cancellable::NONE,
                        move |res| {
                            if let Ok(rgba) = res {
                                let next_rgb = [rgba.red(), rgba.green(), rgba.blue()];
                                let mut next = *theme_config.borrow();
                                match field {
                                    ThemeField::Bg => next.bg_color = next_rgb,
                                    ThemeField::Grid => next.grid_color = next_rgb,
                                    ThemeField::UiBg => next.ui_bg = next_rgb,
                                    ThemeField::UiFg => next.ui_fg = next_rgb,
                                    ThemeField::UiAccent => next.ui_accent = next_rgb,
                                }
                                *theme_config.borrow_mut() = next;
                                apply_theme_update(
                                    &next,
                                    &theme_css_provider,
                                    &render_config,
                                    &queue_both,
                                );
                            }
                        },
                    );
                });
                pop_box.append(&btn);
            }

            theme_popover.set_child(Some(&pop_box));
            theme_popover
        })
    };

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
                        None,
                        None,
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
        let theme_config = Rc::clone(&theme_config);
        let queue_both = Rc::clone(&queue_both);

        reset_defaults_btn.connect_clicked(move |_| {
            let mut def = RenderConfig::default();
            theme_config.borrow().apply_to_render_config(&mut def);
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
        let selected_media_id = Rc::clone(&selected_media_id);
        let pdf_worker = Rc::clone(&pdf_worker);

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
                        selected_media_id.get(),
                        Some(pdf_worker.as_ref()),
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
        let current_undo_btn = Rc::clone(&current_undo_btn);
        let current_redo_btn = Rc::clone(&current_redo_btn);
        let toolbar_edit_mode = Rc::clone(&toolbar_edit_mode);
        Rc::new(move || {
            let state = canvas_state.borrow();
            let editing = toolbar_edit_mode.get();
            if let Some(ref btn) = *current_undo_btn.borrow() {
                btn.set_sensitive(editing || state.can_undo());
            }
            if let Some(ref btn) = *current_redo_btn.borrow() {
                btn.set_sensitive(editing || state.can_redo());
            }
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

    let load_board_from_path = {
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
        let pdf_worker = Rc::clone(&pdf_worker);
        let selected_media_id = Rc::clone(&selected_media_id);
        let transform_drag = Rc::clone(&transform_drag);
        Rc::new(
            move |path: &Path| match brainstorm_core::storage::load_board(path) {
                Ok(loaded) => {
                    pdf_worker.clear_in_flight();
                    selected_media_id.set(None);
                    *transform_drag.borrow_mut() = None;
                    let zoom = loaded.camera.zoom;
                    let stroke_count = loaded.stroke_count();
                    *canvas_state.borrow_mut() = loaded;
                    *current_file.borrow_mut() = Some(path.to_path_buf());
                    if gl_area.is_realized() {
                        gl_area.make_current();
                        if gl_area.error().is_none() {
                            if let Some(gpu) = gpu_state.borrow_mut().as_mut() {
                                unsafe {
                                    gpu.renderer.clear_textures();
                                }
                            }
                        }
                    }
                    if let Some(ref o_area) = *overview_gl_area_ref.borrow() {
                        if o_area.is_realized() {
                            o_area.make_current();
                            if o_area.error().is_none() {
                                if let Some(gpu) = overview_gpu_state.borrow_mut().as_mut() {
                                    unsafe {
                                        gpu.renderer.clear_textures();
                                    }
                                }
                            }
                        }
                    }
                    update_window_title(&window, Some(path));
                    sync_history_buttons();
                    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("Board");
                    status_label.set_text(&format!(
                        "Geladen: {name} | Zoom: {} | Strokes: {stroke_count}",
                        format_zoom(zoom)
                    ));
                    queue_both();
                }
                Err(err) => {
                    status_label.set_text(&format!("Fehler beim Öffnen: {err}"));
                }
            },
        )
    };

    let perform_open = {
        let current_file = Rc::clone(&current_file);
        let window = window.clone();
        let status_label = status_label.clone();
        let load_board_from_path = Rc::clone(&load_board_from_path);
        Rc::new(move || {
            let dialog = build_brainstorm_file_dialog("Board öffnen");
            if let Some(ref existing) = *current_file.borrow() {
                dialog.set_initial_file(Some(&gio::File::for_path(existing)));
            }

            let status_label = status_label.clone();
            let load_board_from_path = Rc::clone(&load_board_from_path);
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
                        load_board_from_path(&path);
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

    let insert_file_at_world = {
        let canvas_state = Rc::clone(&canvas_state);
        let gl_area = gl_area.clone();
        let queue_both = Rc::clone(&queue_both);
        let sync_history_buttons = Rc::clone(&sync_history_buttons);
        let status_label = status_label.clone();
        let load_board_from_path = Rc::clone(&load_board_from_path);
        Rc::new(move |path: &Path, target_world: WorldPoint| {
            let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("Datei");
            let ext = path
                .extension()
                .and_then(|e| e.to_str())
                .map(|e| e.to_ascii_lowercase())
                .unwrap_or_default();

            if ext == "brainstorm" {
                load_board_from_path(path);
                return;
            }

            let bytes = match std::fs::read(path) {
                Ok(b) => b,
                Err(err) => {
                    status_label.set_text(&format!("Fehler beim Lesen: {err}"));
                    return;
                }
            };

            let vw = gl_area.width() as f64;
            let zoom = canvas_state.borrow().camera.zoom;

            match ext.as_str() {
                "pdf" => match inspect_pdf(&bytes) {
                    Ok(info) => {
                        let page_w = (vw.max(400.0) * 0.55) / zoom;
                        let aspect = info.page_height_pts / info.page_width_pts.max(1.0);
                        let page_h = page_w * aspect;
                        let gap = page_w * 0.04;
                        let start_x = target_world.x - page_w * 0.5;
                        let start_y = target_world.y - page_h * 0.5;

                        {
                            let mut state = canvas_state.borrow_mut();
                            let asset_id =
                                state.add_media_asset("application/pdf".to_string(), bytes);
                            let mut items = Vec::with_capacity(info.page_count as usize);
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
                        status_label.set_text(&format!("Fehler beim PDF-Import: {err}"));
                    }
                },
                "png" | "jpg" | "jpeg" | "webp" | "bmp" | "gif" => {
                    match decode_image_bytes(&bytes) {
                        Ok(decoded) => {
                            let img_w = (vw.max(400.0) * 0.5) / zoom;
                            let img_h =
                                img_w * (decoded.height as f64 / decoded.width.max(1) as f64);
                            let x = target_world.x - img_w * 0.5;
                            let y = target_world.y - img_h * 0.5;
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
                                let asset_id = state.add_media_asset(mime.to_string(), bytes);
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
                            status_label.set_text(&format!("Fehler beim Bild-Import: {err}"));
                        }
                    }
                }
                _ => {
                    status_label.set_text(&format!("Nicht unterstütztes Dateiformat: {name}"));
                }
            }
        })
    };

    let perform_insert = {
        let canvas_state = Rc::clone(&canvas_state);
        let window = window.clone();
        let status_label = status_label.clone();
        let insert_file_at_world = Rc::clone(&insert_file_at_world);
        Rc::new(move || {
            let dialog = build_media_file_dialog();
            let canvas_state = Rc::clone(&canvas_state);
            let status_label = status_label.clone();
            let insert_file_at_world = Rc::clone(&insert_file_at_world);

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
                        let center = canvas_state.borrow().camera.center;
                        insert_file_at_world(&path, center);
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

    let perform_undo = {
        let canvas_state = Rc::clone(&canvas_state);
        let queue_both = Rc::clone(&queue_both);
        let sync_history_buttons = Rc::clone(&sync_history_buttons);
        let status_label = status_label.clone();
        let selected_media_id = Rc::clone(&selected_media_id);
        let transform_drag = Rc::clone(&transform_drag);
        Rc::new(move || {
            let mut state = canvas_state.borrow_mut();
            if state.undo() {
                if let Some(id) = selected_media_id.get() {
                    if state.media_item(id).is_none() {
                        selected_media_id.set(None);
                    }
                }
                *transform_drag.borrow_mut() = None;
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
        let selected_media_id = Rc::clone(&selected_media_id);
        let transform_drag = Rc::clone(&transform_drag);
        Rc::new(move || {
            let mut state = canvas_state.borrow_mut();
            if state.redo() {
                if let Some(id) = selected_media_id.get() {
                    if state.media_item(id).is_none() {
                        selected_media_id.set(None);
                    }
                }
                *transform_drag.borrow_mut() = None;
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

    // Clear action (with AlertDialog confirmation)
    let perform_clear = {
        let window = window.clone();
        let canvas_state = Rc::clone(&canvas_state);
        let queue_both = Rc::clone(&queue_both);
        let sync_history_buttons = Rc::clone(&sync_history_buttons);
        let status_label = status_label.clone();
        let pdf_worker = Rc::clone(&pdf_worker);
        let selected_media_id = Rc::clone(&selected_media_id);
        let transform_drag = Rc::clone(&transform_drag);
        Rc::new(move || {
            let dialog = gtk4::AlertDialog::builder()
                .message("Alles löschen?")
                .detail("Möchtest du wirklich alle Striche und eingefügten Bilder/PDFs entfernen? (Kann danach mit Strg+Z rückgängig gemacht werden.)")
                .buttons(["Abbrechen", "Alles löschen"])
                .cancel_button(0)
                .default_button(0)
                .modal(true)
                .build();

            let canvas_state = Rc::clone(&canvas_state);
            let queue_both = Rc::clone(&queue_both);
            let sync_history_buttons = Rc::clone(&sync_history_buttons);
            let status_label = status_label.clone();
            let pdf_worker = Rc::clone(&pdf_worker);
            let selected_media_id = Rc::clone(&selected_media_id);
            let transform_drag = Rc::clone(&transform_drag);
            dialog.choose(Some(&window), gio::Cancellable::NONE, move |res| {
                if matches!(res, Ok(1)) {
                    pdf_worker.clear_in_flight();
                    selected_media_id.set(None);
                    *transform_drag.borrow_mut() = None;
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
                }
            });
        })
    };

    // Reset View action
    let perform_reset_view = {
        let canvas_state = Rc::clone(&canvas_state);
        let queue_both = Rc::clone(&queue_both);
        let status_label = status_label.clone();
        Rc::new(move || {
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
        })
    };

    // Dynamic Modular Floating Toolbars builder
    type RebuildCallback = Rc<dyn Fn()>;
    let rebuild_toolbars_cell: Rc<RefCell<Option<RebuildCallback>>> = Rc::new(RefCell::new(None));
    let schedule_rebuild: Rc<dyn Fn()> = {
        let rebuild_toolbars_cell = Rc::clone(&rebuild_toolbars_cell);
        Rc::new(move || {
            let cell = Rc::clone(&rebuild_toolbars_cell);
            glib::idle_add_local_once(move || {
                if let Some(ref f) = *cell.borrow() {
                    f();
                }
            });
        })
    };

    let rebuild_toolbars: Rc<dyn Fn()> = {
        let canvas_overlay = canvas_overlay.clone();
        let toolbar_layout = Rc::clone(&toolbar_layout);
        let toolbar_edit_mode = Rc::clone(&toolbar_edit_mode);
        let active_toolbar_widgets = Rc::clone(&active_toolbar_widgets);
        let active_toolbar_entries = Rc::clone(&active_toolbar_entries);
        let schedule_rebuild = Rc::clone(&schedule_rebuild);
        let window = window.clone();
        let canvas_state = Rc::clone(&canvas_state);
        let active_tool = Rc::clone(&active_tool);
        let active_color = Rc::clone(&active_color);
        let pen_screen_width = Rc::clone(&pen_screen_width);
        let selected_media_id = Rc::clone(&selected_media_id);
        let transform_drag = Rc::clone(&transform_drag);
        let queue_both = Rc::clone(&queue_both);
        let last_preset_color_idx = Rc::clone(&last_preset_color_idx);
        let custom_color = Rc::clone(&custom_color);
        let using_custom_color = Rc::clone(&using_custom_color);
        let is_fullscreen = Rc::clone(&is_fullscreen);
        let toggle_fullscreen = Rc::clone(&toggle_fullscreen);
        let custom_swatch_css_provider = custom_swatch_css_provider.clone();
        let current_undo_btn = Rc::clone(&current_undo_btn);
        let current_redo_btn = Rc::clone(&current_redo_btn);
        let current_pen_btn = Rc::clone(&current_pen_btn);
        let current_eraser_btn = Rc::clone(&current_eraser_btn);
        let current_select_btn = Rc::clone(&current_select_btn);
        let current_fullscreen_btn = Rc::clone(&current_fullscreen_btn);
        let current_color_btns = Rc::clone(&current_color_btns);
        let perform_undo = Rc::clone(&perform_undo);
        let perform_redo = Rc::clone(&perform_redo);
        let perform_reset_view = Rc::clone(&perform_reset_view);
        let perform_clear = Rc::clone(&perform_clear);
        let perform_open = Rc::clone(&perform_open);
        let perform_save = Rc::clone(&perform_save);
        let perform_insert = Rc::clone(&perform_insert);
        let build_theme_popover = Rc::clone(&build_theme_popover);
        let debug_panel = debug_panel.clone();

        Rc::new(move || {
            for old_widget in active_toolbar_widgets.borrow_mut().drain(..) {
                canvas_overlay.remove_overlay(&old_widget);
            }
            active_toolbar_entries.borrow_mut().clear();
            *current_undo_btn.borrow_mut() = None;
            *current_redo_btn.borrow_mut() = None;
            *current_pen_btn.borrow_mut() = None;
            *current_eraser_btn.borrow_mut() = None;
            *current_select_btn.borrow_mut() = None;
            *current_fullscreen_btn.borrow_mut() = None;
            *current_color_btns.borrow_mut() = Default::default();

            let editing = toolbar_edit_mode.get();
            let layout_snapshot = toolbar_layout.borrow().clone();
            let mut tool_group_leader: Option<ToggleButton> = None;
            let mut color_group_leader: Option<ToggleButton> = None;
            let mut size_group_leader: Option<ToggleButton> = None;

            for tb in &layout_snapshot.toolbars {
                let orientation = if tb.vertical {
                    Orientation::Vertical
                } else {
                    Orientation::Horizontal
                };
                let floating_bar = gtk4::Box::new(orientation, 4);
                floating_bar.add_css_class("floating-toolbar");
                if editing {
                    floating_bar.add_css_class("floating-toolbar-editing");
                }
                floating_bar.set_halign(gtk4::Align::Start);
                floating_bar.set_valign(gtk4::Align::Start);
                floating_bar.set_margin_start(tb.x.max(0));
                floating_bar.set_margin_top(tb.y.max(0));

                // Drag handle (move toolbar + double-click to toggle orientation)
                let drag_handle = Label::new(Some("⋮⋮"));
                drag_handle.add_css_class("drag-handle");
                drag_handle.set_halign(gtk4::Align::Center);
                drag_handle.set_valign(gtk4::Align::Center);
                drag_handle.set_tooltip_text(Some(
                    "Ziehen zum Verschieben · Doppelklick: Ausrichtung · Rechtsklick: Edit-Modus",
                ));
                floating_bar.append(&drag_handle);

                {
                    #[derive(Clone, Copy)]
                    struct ToolbarDragOrigin {
                        start_mx: i32,
                        start_my: i32,
                        start_ox: f64,
                        start_oy: f64,
                    }

                    let bar_drag = GestureDrag::new();
                    let drag_origin: Rc<Cell<Option<ToolbarDragOrigin>>> = Rc::new(Cell::new(None));
                    let tb_id = tb.id;

                    {
                        let drag_handle_w = drag_handle.clone();
                        let floating_bar_w = floating_bar.clone();
                        let overlay_w = canvas_overlay.clone();
                        let drag_origin = Rc::clone(&drag_origin);
                        bar_drag.connect_drag_begin(move |gesture, x, y| {
                            gesture.set_state(gtk4::EventSequenceState::Claimed);
                            let pt = gtk4::graphene::Point::new(x as f32, y as f32);
                            if let Some(p) = drag_handle_w.compute_point(&overlay_w, &pt) {
                                drag_origin.set(Some(ToolbarDragOrigin {
                                    start_mx: floating_bar_w.margin_start(),
                                    start_my: floating_bar_w.margin_top(),
                                    start_ox: p.x() as f64,
                                    start_oy: p.y() as f64,
                                }));
                            }
                        });
                    }
                    {
                        let drag_handle_w = drag_handle.clone();
                        let floating_bar_w = floating_bar.clone();
                        let overlay_w = canvas_overlay.clone();
                        let drag_origin = Rc::clone(&drag_origin);
                        bar_drag.connect_drag_update(move |gesture, offset_x, offset_y| {
                            let Some(origin) = drag_origin.get() else {
                                return;
                            };
                            let Some((sx, sy)) = gesture.start_point() else {
                                return;
                            };
                            let pt = gtk4::graphene::Point::new(
                                (sx + offset_x) as f32,
                                (sy + offset_y) as f32,
                            );
                            if let Some(p) = drag_handle_w.compute_point(&overlay_w, &pt) {
                                let max_x = (overlay_w.width() - floating_bar_w.width()).max(0);
                                let max_y = (overlay_w.height() - floating_bar_w.height()).max(0);
                                let nx = (origin.start_mx as f64 + (p.x() as f64 - origin.start_ox))
                                    .round() as i32;
                                let ny = (origin.start_my as f64 + (p.y() as f64 - origin.start_oy))
                                    .round() as i32;
                                floating_bar_w.set_margin_start(nx.clamp(0, max_x));
                                floating_bar_w.set_margin_top(ny.clamp(0, max_y));
                            }
                        });
                    }
                    {
                        let drag_origin = Rc::clone(&drag_origin);
                        let floating_bar_w = floating_bar.clone();
                        let overlay_w = canvas_overlay.clone();
                        let toolbar_layout = Rc::clone(&toolbar_layout);
                        let toolbar_edit_mode = Rc::clone(&toolbar_edit_mode);
                        let active_toolbar_entries = Rc::clone(&active_toolbar_entries);
                        let schedule_rebuild = Rc::clone(&schedule_rebuild);
                        bar_drag.connect_drag_end(move |_gesture, _ox, _oy| {
                            if drag_origin.get().is_some() {
                                let nx = floating_bar_w.margin_start();
                                let ny = floating_bar_w.margin_top();
                                drag_origin.set(None);

                                if toolbar_edit_mode.get() {
                                    if let Some(src_bounds) =
                                        floating_bar_w.compute_bounds(&overlay_w)
                                    {
                                        let merge_target = active_toolbar_entries
                                            .borrow()
                                            .iter()
                                            .find(|(other_id, other_widget)| {
                                                *other_id != tb_id
                                                    && other_widget
                                                        .compute_bounds(&overlay_w)
                                                        .is_some_and(|other_bounds| {
                                                            src_bounds
                                                                .intersection(&other_bounds)
                                                                .is_some()
                                                        })
                                            })
                                            .map(|(other_id, _)| *other_id);

                                        if let Some(target_id) = merge_target {
                                            if toolbar_layout
                                                .borrow_mut()
                                                .merge_toolbars(tb_id, target_id)
                                            {
                                                toolbar_layout.borrow().save();
                                                schedule_rebuild();
                                                return;
                                            }
                                        }
                                    }
                                }

                                toolbar_layout.borrow_mut().set_position(tb_id, nx, ny);
                                toolbar_layout.borrow().save();
                            }
                        });
                    }
                    drag_handle.add_controller(bar_drag);

                    // Double-click on drag handle toggles horizontal/vertical orientation
                    let handle_dbl_click = GestureClick::new();
                    handle_dbl_click.set_button(1);
                    {
                        let toolbar_layout = Rc::clone(&toolbar_layout);
                        let schedule_rebuild = Rc::clone(&schedule_rebuild);
                        handle_dbl_click.connect_pressed(move |gesture, n_press, _x, _y| {
                            if n_press == 2 {
                                gesture.set_state(gtk4::EventSequenceState::Claimed);
                                toolbar_layout.borrow_mut().toggle_orientation(tb_id);
                                toolbar_layout.borrow().save();
                                schedule_rebuild();
                            }
                        });
                    }
                    drag_handle.add_controller(handle_dbl_click);
                }

                // Right-click anywhere on toolbar toggles Edit Mode
                {
                    let right_click = GestureClick::new();
                    right_click.set_button(3);
                    right_click.set_propagation_phase(gtk4::PropagationPhase::Capture);
                    let toolbar_edit_mode = Rc::clone(&toolbar_edit_mode);
                    let schedule_rebuild = Rc::clone(&schedule_rebuild);
                    right_click.connect_pressed(move |gesture, _n_press, _x, _y| {
                        gesture.set_state(gtk4::EventSequenceState::Claimed);
                        toolbar_edit_mode.set(!toolbar_edit_mode.get());
                        schedule_rebuild();
                    });
                    floating_bar.add_controller(right_click);
                }

                // Outer honeycomb rows/columns container
                let rows_box = gtk4::Box::new(
                    if tb.vertical {
                        Orientation::Horizontal
                    } else {
                        Orientation::Vertical
                    },
                    2,
                );

                for (r_idx, row) in tb.rows.iter().enumerate() {
                    let row_box = gtk4::Box::new(
                        if tb.vertical {
                            Orientation::Vertical
                        } else {
                            Orientation::Horizontal
                        },
                        3,
                    );
                    if r_idx % 2 == 1 {
                        if tb.vertical {
                            row_box.set_margin_top(CELL_HALF_STEP);
                        } else {
                            row_box.set_margin_start(CELL_HALF_STEP);
                        }
                    }

                    for &item in row {
                        let item_widget: gtk4::Widget = match item {
                            ToolItemId::Pen => {
                                let btn = ToggleButton::new();
                                btn.set_icon_name("document-edit-symbolic");
                                btn.add_css_class("tool-cell");
                                btn.set_tooltip_text(Some(
                                    "Stift (P) – Mit Stylus oder Maus zeichnen",
                                ));
                                if let Some(ref leader) = tool_group_leader {
                                    btn.set_group(Some(leader));
                                } else {
                                    tool_group_leader = Some(btn.clone());
                                }
                                btn.set_active(active_tool.get() == ActiveTool::Pen);
                                let active_tool = Rc::clone(&active_tool);
                                let selected_media_id = Rc::clone(&selected_media_id);
                                let transform_drag = Rc::clone(&transform_drag);
                                let queue_both = Rc::clone(&queue_both);
                                btn.connect_toggled(move |b| {
                                    if b.is_active() {
                                        active_tool.set(ActiveTool::Pen);
                                        if selected_media_id.get().is_some() {
                                            selected_media_id.set(None);
                                            *transform_drag.borrow_mut() = None;
                                            queue_both();
                                        }
                                    }
                                });
                                *current_pen_btn.borrow_mut() = Some(btn.clone());
                                btn.upcast()
                            }
                            ToolItemId::Eraser => {
                                let btn = ToggleButton::new();
                                btn.set_icon_name("edit-clear-symbolic");
                                btn.add_css_class("tool-cell");
                                btn.set_tooltip_text(Some(
                                    "Radierer (E) – Striche entfernen (oder Stylus-Seitentaste)",
                                ));
                                if let Some(ref leader) = tool_group_leader {
                                    btn.set_group(Some(leader));
                                } else {
                                    tool_group_leader = Some(btn.clone());
                                }
                                btn.set_active(active_tool.get() == ActiveTool::Eraser);
                                let active_tool = Rc::clone(&active_tool);
                                let selected_media_id = Rc::clone(&selected_media_id);
                                let transform_drag = Rc::clone(&transform_drag);
                                let queue_both = Rc::clone(&queue_both);
                                btn.connect_toggled(move |b| {
                                    if b.is_active() {
                                        active_tool.set(ActiveTool::Eraser);
                                        if selected_media_id.get().is_some() {
                                            selected_media_id.set(None);
                                            *transform_drag.borrow_mut() = None;
                                            queue_both();
                                        }
                                    }
                                });
                                *current_eraser_btn.borrow_mut() = Some(btn.clone());
                                btn.upcast()
                            }
                            ToolItemId::Select => {
                                let btn = ToggleButton::new();
                                btn.set_icon_name("object-select-symbolic");
                                btn.add_css_class("tool-cell");
                                btn.set_tooltip_text(Some(
                                    "Auswählen (V) – Bilder & PDFs verschieben, skalieren, drehen, löschen",
                                ));
                                if let Some(ref leader) = tool_group_leader {
                                    btn.set_group(Some(leader));
                                } else {
                                    tool_group_leader = Some(btn.clone());
                                }
                                btn.set_active(active_tool.get() == ActiveTool::Select);
                                let active_tool = Rc::clone(&active_tool);
                                btn.connect_toggled(move |b| {
                                    if b.is_active() {
                                        active_tool.set(ActiveTool::Select);
                                    }
                                });
                                *current_select_btn.borrow_mut() = Some(btn.clone());
                                btn.upcast()
                            }
                            ToolItemId::ColorBlack
                            | ToolItemId::ColorBlue
                            | ToolItemId::ColorRed
                            | ToolItemId::ColorGreen
                            | ToolItemId::ColorOrange
                            | ToolItemId::ColorPurple
                            | ToolItemId::ColorWhite => {
                                let idx = match item {
                                    ToolItemId::ColorBlack => 0,
                                    ToolItemId::ColorBlue => 1,
                                    ToolItemId::ColorRed => 2,
                                    ToolItemId::ColorGreen => 3,
                                    ToolItemId::ColorOrange => 4,
                                    ToolItemId::ColorPurple => 5,
                                    ToolItemId::ColorWhite => 6,
                                    _ => 0,
                                };
                                let (color, css_class, tooltip) = PALETTE_DEFS[idx];
                                let btn = ToggleButton::new();
                                btn.add_css_class("tool-cell");
                                btn.add_css_class("color-cell");
                                btn.add_css_class(css_class);
                                btn.set_tooltip_text(Some(tooltip));
                                if let Some(ref leader) = color_group_leader {
                                    btn.set_group(Some(leader));
                                } else {
                                    color_group_leader = Some(btn.clone());
                                }
                                if !using_custom_color.get() && last_preset_color_idx.get() == idx {
                                    btn.set_active(true);
                                }
                                let active_color = Rc::clone(&active_color);
                                let last_preset_color_idx = Rc::clone(&last_preset_color_idx);
                                let using_custom_color = Rc::clone(&using_custom_color);
                                btn.connect_toggled(move |b| {
                                    if b.is_active() {
                                        active_color.set(color);
                                        last_preset_color_idx.set(idx);
                                        using_custom_color.set(false);
                                    }
                                });
                                current_color_btns.borrow_mut()[idx] = Some(btn.clone());
                                btn.upcast()
                            }
                            ToolItemId::ColorCustom => {
                                let custom_color_btn = ToggleButton::new();
                                custom_color_btn.set_icon_name("color-select-symbolic");
                                custom_color_btn.add_css_class("tool-cell");
                                custom_color_btn.add_css_class("color-cell");
                                custom_color_btn.add_css_class("swatch-custom");
                                custom_color_btn.set_tooltip_text(Some("Eigene Stiftfarbe wählen"));
                                if let Some(ref leader) = color_group_leader {
                                    custom_color_btn.set_group(Some(leader));
                                } else {
                                    color_group_leader = Some(custom_color_btn.clone());
                                }
                                if using_custom_color.get() {
                                    custom_color_btn.set_active(true);
                                }
                                {
                                    let active_color = Rc::clone(&active_color);
                                    let custom_color = Rc::clone(&custom_color);
                                    let using_custom_color = Rc::clone(&using_custom_color);
                                    custom_color_btn.connect_toggled(move |b| {
                                        if b.is_active() {
                                            if let Some(c) = custom_color.get() {
                                                active_color.set(c);
                                                using_custom_color.set(true);
                                            }
                                        }
                                    });
                                }
                                {
                                    let window = window.clone();
                                    let active_color = Rc::clone(&active_color);
                                    let custom_color = Rc::clone(&custom_color);
                                    let using_custom_color = Rc::clone(&using_custom_color);
                                    let custom_swatch_css_provider =
                                        custom_swatch_css_provider.clone();
                                    let custom_color_btn_ref = custom_color_btn.clone();
                                    let current_color_btns = Rc::clone(&current_color_btns);
                                    let last_preset_color_idx = Rc::clone(&last_preset_color_idx);
                                    custom_color_btn.connect_clicked(move |_| {
                                        if editing {
                                            return;
                                        }
                                        let cur = custom_color
                                            .get()
                                            .unwrap_or_else(|| active_color.get());
                                        let initial_rgba = rgba_from_rgb([cur.r, cur.g, cur.b]);
                                        let dialog = gtk4::ColorDialog::builder()
                                            .title("Stiftfarbe wählen")
                                            .with_alpha(false)
                                            .modal(true)
                                            .build();

                                        let active_color = Rc::clone(&active_color);
                                        let custom_color = Rc::clone(&custom_color);
                                        let using_custom_color = Rc::clone(&using_custom_color);
                                        let custom_swatch_css_provider =
                                            custom_swatch_css_provider.clone();
                                        let custom_color_btn_ref = custom_color_btn_ref.clone();
                                        let current_color_btns = Rc::clone(&current_color_btns);
                                        let last_preset_color_idx =
                                            Rc::clone(&last_preset_color_idx);
                                        dialog.choose_rgba(
                                            Some(&window),
                                            Some(&initial_rgba),
                                            gio::Cancellable::NONE,
                                            move |res| match res {
                                                Ok(rgba) => {
                                                    let chosen = StrokeColor::new(
                                                        rgba.red(),
                                                        rgba.green(),
                                                        rgba.blue(),
                                                    );
                                                    custom_color.set(Some(chosen));
                                                    active_color.set(chosen);
                                                    using_custom_color.set(true);
                                                    custom_swatch_css_provider.load_from_string(
                                                        &ThemeConfig::custom_swatch_css([
                                                            chosen.r, chosen.g, chosen.b,
                                                        ]),
                                                    );
                                                    custom_color_btn_ref.set_active(true);
                                                }
                                                Err(_) => {
                                                    if custom_color.get().is_none() {
                                                        if let Some(Some(prev)) = current_color_btns
                                                            .borrow()
                                                            .get(last_preset_color_idx.get())
                                                        {
                                                            prev.set_active(true);
                                                        }
                                                    }
                                                }
                                            },
                                        );
                                    });
                                }
                                custom_color_btn.upcast()
                            }
                            ToolItemId::SizeSmall
                            | ToolItemId::SizeMedium
                            | ToolItemId::SizeLarge => {
                                let idx = match item {
                                    ToolItemId::SizeSmall => 0,
                                    ToolItemId::SizeMedium => 1,
                                    ToolItemId::SizeLarge => 2,
                                    _ => 1,
                                };
                                let (label, width, tooltip) = WIDTH_DEFS[idx];
                                let btn = ToggleButton::with_label(label);
                                btn.add_css_class("tool-cell");
                                btn.set_tooltip_text(Some(tooltip));
                                if let Some(ref leader) = size_group_leader {
                                    btn.set_group(Some(leader));
                                } else {
                                    size_group_leader = Some(btn.clone());
                                }
                                if (width - pen_screen_width.get()).abs() < f64::EPSILON {
                                    btn.set_active(true);
                                }
                                let pen_screen_width = Rc::clone(&pen_screen_width);
                                btn.connect_toggled(move |b| {
                                    if b.is_active() {
                                        pen_screen_width.set(width);
                                    }
                                });
                                btn.upcast()
                            }
                            ToolItemId::Undo => {
                                let btn = Button::from_icon_name("edit-undo-symbolic");
                                btn.add_css_class("tool-cell");
                                btn.set_tooltip_text(Some("Rückgängig (Strg+Z)"));
                                btn.set_sensitive(editing || canvas_state.borrow().can_undo());
                                let perform_undo = Rc::clone(&perform_undo);
                                btn.connect_clicked(move |_| {
                                    if !editing {
                                        perform_undo();
                                    }
                                });
                                *current_undo_btn.borrow_mut() = Some(btn.clone());
                                btn.upcast()
                            }
                            ToolItemId::Redo => {
                                let btn = Button::from_icon_name("edit-redo-symbolic");
                                btn.add_css_class("tool-cell");
                                btn.set_tooltip_text(Some("Wiederholen (Strg+Y)"));
                                btn.set_sensitive(editing || canvas_state.borrow().can_redo());
                                let perform_redo = Rc::clone(&perform_redo);
                                btn.connect_clicked(move |_| {
                                    if !editing {
                                        perform_redo();
                                    }
                                });
                                *current_redo_btn.borrow_mut() = Some(btn.clone());
                                btn.upcast()
                            }
                            ToolItemId::ResetView => {
                                let btn = Button::from_icon_name("view-restore-symbolic");
                                btn.add_css_class("tool-cell");
                                btn.set_tooltip_text(Some("Ansicht zurücksetzen auf 100 % (0)"));
                                let perform_reset_view = Rc::clone(&perform_reset_view);
                                btn.connect_clicked(move |_| {
                                    if !editing {
                                        perform_reset_view();
                                    }
                                });
                                btn.upcast()
                            }
                            ToolItemId::Clear => {
                                let btn = Button::from_icon_name("user-trash-symbolic");
                                btn.add_css_class("tool-cell");
                                btn.set_tooltip_text(Some("Alles löschen (mit Bestätigung)"));
                                let perform_clear = Rc::clone(&perform_clear);
                                btn.connect_clicked(move |_| {
                                    if !editing {
                                        perform_clear();
                                    }
                                });
                                btn.upcast()
                            }
                            ToolItemId::Open => {
                                let btn = Button::from_icon_name("document-open-symbolic");
                                btn.add_css_class("tool-cell");
                                btn.set_tooltip_text(Some("Board öffnen (Strg+O)"));
                                let perform_open = Rc::clone(&perform_open);
                                btn.connect_clicked(move |_| {
                                    if !editing {
                                        perform_open();
                                    }
                                });
                                btn.upcast()
                            }
                            ToolItemId::Save => {
                                let btn = Button::from_icon_name("document-save-symbolic");
                                btn.add_css_class("tool-cell");
                                btn.set_tooltip_text(Some(
                                    "Speichern (Strg+S) · Strg+Shift+S für Speichern unter",
                                ));
                                let perform_save = Rc::clone(&perform_save);
                                btn.connect_clicked(move |_| {
                                    if !editing {
                                        perform_save();
                                    }
                                });
                                btn.upcast()
                            }
                            ToolItemId::Insert => {
                                let btn = Button::from_icon_name("insert-image-symbolic");
                                btn.add_css_class("tool-cell");
                                btn.set_tooltip_text(Some("PDF oder Bild einfügen (Strg+I)"));
                                let perform_insert = Rc::clone(&perform_insert);
                                btn.connect_clicked(move |_| {
                                    if !editing {
                                        perform_insert();
                                    }
                                });
                                btn.upcast()
                            }
                            ToolItemId::Theme => {
                                let btn = MenuButton::builder()
                                    .icon_name("preferences-color-symbolic")
                                    .tooltip_text("Farbschema & Hintergrund anpassen")
                                    .build();
                                btn.add_css_class("tool-cell");
                                if !editing {
                                    btn.set_popover(Some(&build_theme_popover()));
                                }
                                btn.upcast()
                            }
                            ToolItemId::Fullscreen => {
                                let icon_name = if is_fullscreen.get() {
                                    "view-restore-symbolic"
                                } else {
                                    "view-fullscreen-symbolic"
                                };
                                let btn = Button::from_icon_name(icon_name);
                                btn.add_css_class("tool-cell");
                                btn.set_tooltip_text(Some("Vollbild umschalten (F11)"));
                                let toggle_fullscreen = Rc::clone(&toggle_fullscreen);
                                btn.connect_clicked(move |_| {
                                    if !editing {
                                        toggle_fullscreen();
                                    }
                                });
                                *current_fullscreen_btn.borrow_mut() = Some(btn.clone());
                                btn.upcast()
                            }
                            ToolItemId::Debug => {
                                let btn = ToggleButton::new();
                                btn.set_icon_name("utilities-system-monitor-symbolic");
                                btn.add_css_class("tool-cell");
                                btn.set_tooltip_text(Some(
                                    "Debug-Ansicht & LOD-Parameter ein-/ausblenden",
                                ));
                                btn.set_active(debug_panel.is_visible());
                                let debug_panel = debug_panel.clone();
                                btn.connect_toggled(move |b| {
                                    if !editing {
                                        debug_panel.set_visible(b.is_active());
                                    }
                                });
                                btn.upcast()
                            }
                        };

                        if editing {
                            let drag_source = gtk4::DragSource::new();
                            drag_source.set_actions(gdk::DragAction::MOVE);
                            drag_source.set_content(Some(&gdk::ContentProvider::for_value(
                                &item.as_str().to_value(),
                            )));
                            drag_source.set_propagation_phase(gtk4::PropagationPhase::Capture);
                            {
                                let w_for_icon = item_widget.clone();
                                drag_source.connect_drag_begin(move |source, _drag| {
                                    let paintable = gtk4::WidgetPaintable::new(Some(&w_for_icon));
                                    source.set_icon(Some(&paintable), 0, 0);
                                });
                            }
                            item_widget.add_controller(drag_source);

                            let item_drop =
                                gtk4::DropTarget::new(String::static_type(), gdk::DragAction::MOVE);
                            {
                                let toolbar_layout = Rc::clone(&toolbar_layout);
                                let schedule_rebuild = Rc::clone(&schedule_rebuild);
                                let tb_id = tb.id;
                                item_drop.connect_drop(move |_target, value, _x, _y| {
                                    let Ok(src_str) = value.get::<String>() else {
                                        return false;
                                    };
                                    let Some(src_item) = ToolItemId::from_str(&src_str) else {
                                        return false;
                                    };
                                    toolbar_layout.borrow_mut().move_item(
                                        src_item,
                                        tb_id,
                                        r_idx,
                                        Some(item),
                                    );
                                    toolbar_layout.borrow().save();
                                    schedule_rebuild();
                                    true
                                });
                            }
                            item_widget.add_controller(item_drop);
                        }

                        row_box.append(&item_widget);
                    }

                    if editing {
                        let row_drop =
                            gtk4::DropTarget::new(String::static_type(), gdk::DragAction::MOVE);
                        let toolbar_layout = Rc::clone(&toolbar_layout);
                        let schedule_rebuild = Rc::clone(&schedule_rebuild);
                        let tb_id = tb.id;
                        row_drop.connect_drop(move |_target, value, _x, _y| {
                            let Ok(src_str) = value.get::<String>() else {
                                return false;
                            };
                            let Some(src_item) = ToolItemId::from_str(&src_str) else {
                                return false;
                            };
                            toolbar_layout
                                .borrow_mut()
                                .move_item(src_item, tb_id, r_idx, None);
                            toolbar_layout.borrow().save();
                            schedule_rebuild();
                            true
                        });
                        row_box.add_controller(row_drop);
                    }

                    rows_box.append(&row_box);
                }

                floating_bar.append(&rows_box);

                if editing {
                    let bar_drop =
                        gtk4::DropTarget::new(String::static_type(), gdk::DragAction::MOVE);
                    let toolbar_layout = Rc::clone(&toolbar_layout);
                    let schedule_rebuild = Rc::clone(&schedule_rebuild);
                    let tb_id = tb.id;
                    let fallback_row = tb.rows.len().saturating_sub(1);
                    bar_drop.connect_drop(move |_target, value, _x, _y| {
                        let Ok(src_str) = value.get::<String>() else {
                            return false;
                        };
                        let Some(src_item) = ToolItemId::from_str(&src_str) else {
                            return false;
                        };
                        toolbar_layout
                            .borrow_mut()
                            .move_item(src_item, tb_id, fallback_row, None);
                        toolbar_layout.borrow().save();
                        schedule_rebuild();
                        true
                    });
                    floating_bar.add_controller(bar_drop);
                }

                let bar_widget: gtk4::Widget = floating_bar.upcast();
                canvas_overlay.add_overlay(&bar_widget);
                active_toolbar_entries
                    .borrow_mut()
                    .push((tb.id, bar_widget.clone()));
                active_toolbar_widgets.borrow_mut().push(bar_widget);
            }

            if editing {
                let banner = gtk4::Box::new(Orientation::Horizontal, 4);
                banner.add_css_class("floating-toolbar");
                banner.add_css_class("floating-toolbar-editing");
                banner.set_halign(gtk4::Align::Center);
                banner.set_valign(gtk4::Align::Start);
                banner.set_margin_top(12);

                let new_tb_drop_btn = Button::from_icon_name("list-add-symbolic");
                new_tb_drop_btn.add_css_class("tool-cell");
                new_tb_drop_btn.add_css_class("edit-drop-zone");
                new_tb_drop_btn.set_tooltip_text(Some(
                    "Element hierher ziehen, um eine neue Toolbar abzutrennen",
                ));
                {
                    let split_drop =
                        gtk4::DropTarget::new(String::static_type(), gdk::DragAction::MOVE);
                    let toolbar_layout = Rc::clone(&toolbar_layout);
                    let schedule_rebuild = Rc::clone(&schedule_rebuild);
                    split_drop.connect_drop(move |_target, value, _x, _y| {
                        let Ok(src_str) = value.get::<String>() else {
                            return false;
                        };
                        let Some(src_item) = ToolItemId::from_str(&src_str) else {
                            return false;
                        };
                        toolbar_layout
                            .borrow_mut()
                            .split_item_to_new_toolbar(src_item, 200, 120);
                        toolbar_layout.borrow().save();
                        schedule_rebuild();
                        true
                    });
                    new_tb_drop_btn.add_controller(split_drop);
                }
                banner.append(&new_tb_drop_btn);

                let reset_layout_btn = Button::from_icon_name("edit-undo-symbolic");
                reset_layout_btn.add_css_class("tool-cell");
                reset_layout_btn.set_tooltip_text(Some("Standard-Toolbar-Layout wiederherstellen"));
                {
                    let toolbar_layout = Rc::clone(&toolbar_layout);
                    let schedule_rebuild = Rc::clone(&schedule_rebuild);
                    reset_layout_btn.connect_clicked(move |_| {
                        *toolbar_layout.borrow_mut() = ToolbarLayout::default();
                        toolbar_layout.borrow().save();
                        schedule_rebuild();
                    });
                }
                banner.append(&reset_layout_btn);

                let done_btn = Button::from_icon_name("object-select-symbolic");
                done_btn.add_css_class("tool-cell");
                done_btn.set_tooltip_text(Some("Toolbar-Edit-Modus beenden (Esc)"));
                {
                    let toolbar_edit_mode = Rc::clone(&toolbar_edit_mode);
                    let schedule_rebuild = Rc::clone(&schedule_rebuild);
                    done_btn.connect_clicked(move |_| {
                        toolbar_edit_mode.set(false);
                        schedule_rebuild();
                    });
                }
                banner.append(&done_btn);

                canvas_overlay.add_overlay(&banner);
                active_toolbar_widgets.borrow_mut().push(banner.upcast());
            }
        })
    };

    *rebuild_toolbars_cell.borrow_mut() = Some(Rc::clone(&rebuild_toolbars));
    rebuild_toolbars();

    // Select interaction helpers (shared by GestureStylus & GestureDrag)
    let begin_select_interaction = {
        let canvas_state = Rc::clone(&canvas_state);
        let selected_media_id = Rc::clone(&selected_media_id);
        let transform_drag = Rc::clone(&transform_drag);
        let queue_both = Rc::clone(&queue_both);
        Rc::new(move |sx: f64, sy: f64, vw: f64, vh: f64| {
            *transform_drag.borrow_mut() = None;
            let state = canvas_state.borrow();
            let world_pt = state.camera.screen_to_world(sx, sy, vw, vh);

            if let Some(sel_id) = selected_media_id.get() {
                if let Some(item) = state.media_item(sel_id) {
                    let [tl_w, tr_w, br_w, bl_w] = item.corners_world();
                    let tl = state.camera.world_to_screen(tl_w, vw, vh);
                    let tr = state.camera.world_to_screen(tr_w, vw, vh);
                    let br = state.camera.world_to_screen(br_w, vw, vh);
                    let bl = state.camera.world_to_screen(bl_w, vw, vh);

                    let screen_w = (tr.0 - tl.0).hypot(tr.1 - tl.1);
                    let screen_h = (bl.0 - tl.0).hypot(bl.1 - tl.1);
                    if screen_w >= 2.0 && screen_h >= 2.0 {
                        let top_mid = ((tl.0 + tr.0) * 0.5, (tl.1 + tr.1) * 0.5);
                        let up_dx = tl.0 - bl.0;
                        let up_dy = tl.1 - bl.1;
                        let up_len = up_dx.hypot(up_dy);
                        let (ux, uy) = if up_len > 1e-6 {
                            (up_dx / up_len, up_dy / up_len)
                        } else {
                            (0.0, -1.0)
                        };
                        let rot_handle = (top_mid.0 + ux * 26.0, top_mid.1 + uy * 26.0);

                        if (sx - rot_handle.0).hypot(sy - rot_handle.1) <= 16.0 {
                            let orig_center = item.center();
                            let start_angle =
                                (world_pt.y - orig_center.y).atan2(world_pt.x - orig_center.x);
                            *transform_drag.borrow_mut() = Some(TransformDragState {
                                item_id: sel_id,
                                before: item.clone(),
                                mode: TransformMode::Rotate {
                                    orig_center,
                                    start_angle,
                                    orig_rotation: item.rotation,
                                },
                            });
                            drop(state);
                            queue_both();
                            return;
                        }

                        if [tl, tr, br, bl]
                            .iter()
                            .any(|&(cx, cy)| (sx - cx).hypot(sy - cy) <= 16.0)
                        {
                            let orig_center = item.center();
                            let orig_dist = (world_pt.x - orig_center.x)
                                .hypot(world_pt.y - orig_center.y)
                                .max(1e-6);
                            *transform_drag.borrow_mut() = Some(TransformDragState {
                                item_id: sel_id,
                                before: item.clone(),
                                mode: TransformMode::Scale {
                                    orig_center,
                                    orig_dist,
                                    orig_w: item.width,
                                    orig_h: item.height,
                                },
                            });
                            drop(state);
                            queue_both();
                            return;
                        }
                    }
                }
            }

            if let Some(hit_id) = state.hit_test_media(world_pt) {
                selected_media_id.set(Some(hit_id));
                if let Some(item) = state.media_item(hit_id) {
                    *transform_drag.borrow_mut() = Some(TransformDragState {
                        item_id: hit_id,
                        before: item.clone(),
                        mode: TransformMode::Move {
                            start_world: world_pt,
                            orig_x: item.x,
                            orig_y: item.y,
                        },
                    });
                }
            } else {
                selected_media_id.set(None);
            }

            drop(state);
            queue_both();
        })
    };

    let update_select_interaction = {
        let canvas_state = Rc::clone(&canvas_state);
        let transform_drag = Rc::clone(&transform_drag);
        let shift_held = Rc::clone(&shift_held);
        let queue_both = Rc::clone(&queue_both);
        Rc::new(move |sx: f64, sy: f64, vw: f64, vh: f64| {
            let drag_opt = transform_drag.borrow().clone();
            let Some(drag_state) = drag_opt else {
                return;
            };
            let mut state = canvas_state.borrow_mut();
            let world_pt = state.camera.screen_to_world(sx, sy, vw, vh);
            let Some(item) = state.media_item_mut(drag_state.item_id) else {
                return;
            };

            match drag_state.mode {
                TransformMode::Move {
                    start_world,
                    orig_x,
                    orig_y,
                } => {
                    item.x = orig_x + (world_pt.x - start_world.x);
                    item.y = orig_y + (world_pt.y - start_world.y);
                }
                TransformMode::Scale {
                    orig_center,
                    orig_dist,
                    orig_w,
                    orig_h,
                } => {
                    let dist = (world_pt.x - orig_center.x)
                        .hypot(world_pt.y - orig_center.y)
                        .max(1e-6);
                    let factor = (dist / orig_dist).clamp(0.05, 50.0);
                    item.width = orig_w * factor;
                    item.height = orig_h * factor;
                    item.x = orig_center.x - item.width * 0.5;
                    item.y = orig_center.y - item.height * 0.5;
                }
                TransformMode::Rotate {
                    orig_center,
                    start_angle,
                    orig_rotation,
                } => {
                    let angle = (world_pt.y - orig_center.y).atan2(world_pt.x - orig_center.x);
                    let mut rot = orig_rotation + (angle - start_angle);
                    if shift_held.get() {
                        let step = std::f64::consts::PI / 12.0;
                        rot = (rot / step).round() * step;
                    }
                    item.rotation = rot;
                }
            }
            drop(state);
            queue_both();
        })
    };

    let end_select_interaction = {
        let canvas_state = Rc::clone(&canvas_state);
        let transform_drag = Rc::clone(&transform_drag);
        let sync_history_buttons = Rc::clone(&sync_history_buttons);
        let queue_both = Rc::clone(&queue_both);
        Rc::new(move || {
            let Some(drag_state) = transform_drag.borrow_mut().take() else {
                return;
            };
            let mut state = canvas_state.borrow_mut();
            if let Some(after) = state.media_item(drag_state.item_id).cloned() {
                if after != drag_state.before {
                    state.record_media_transform_undo(drag_state.before, after);
                    drop(state);
                    sync_history_buttons();
                }
            }
            queue_both();
        })
    };

    // Stylus Gesture
    let stylus = GestureStylus::new();
    let stylus_erasing = Rc::new(Cell::new(false));
    let stylus_selecting = Rc::new(Cell::new(false));
    let stylus_active = Rc::new(Cell::new(false));
    let stylus_ignoring_stroke = Rc::new(Cell::new(false));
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
        let stylus_selecting = Rc::clone(&stylus_selecting);
        let stylus_active = Rc::clone(&stylus_active);
        let stylus_ignoring_stroke = Rc::clone(&stylus_ignoring_stroke);
        let begin_select_interaction = Rc::clone(&begin_select_interaction);
        let perform_undo = Rc::clone(&perform_undo);

        stylus.connect_down(move |gesture, x, y| {
            // Claim sequence so GestureDrag (mouse fallback) never fires concurrently for stylus events.
            gesture.set_state(gtk4::EventSequenceState::Claimed);
            stylus_active.set(true);
            gl_area.set_cursor_from_name(Some("none"));
            let pressure = gesture.axis(gdk::AxisUse::Pressure).unwrap_or(0.5) as f32;

            let tool_type = gesture.device_tool().map(|t| t.tool_type());
            let hardware_eraser = tool_type == Some(gdk::DeviceToolType::Eraser);

            if gesture
                .current_event_state()
                .intersects(gdk::ModifierType::BUTTON2_MASK | gdk::ModifierType::BUTTON3_MASK)
                && !hardware_eraser
            {
                stylus_selecting.set(false);
                stylus_erasing.set(false);
                stylus_ignoring_stroke.set(true);
                perform_undo();
                return;
            }
            stylus_ignoring_stroke.set(false);

            let state = canvas_state.borrow();
            let vw = gl_area.width() as f64;
            let vh = gl_area.height() as f64;
            let world_pt = state.camera.screen_to_world(x, y, vw, vh);
            let zoom = state.camera.zoom;
            let stroke_count = state.stroke_count();
            drop(state);

            let is_eraser = active_tool.get() == ActiveTool::Eraser || hardware_eraser;

            if active_tool.get() == ActiveTool::Select && !hardware_eraser {
                stylus_erasing.set(false);
                stylus_selecting.set(true);
                begin_select_interaction(x, y, vw, vh);
                status_label.set_text(&format!(
                    "Source: Stylus (Select) | Pressure: {:.2} | Zoom: {} | Strokes: {}",
                    pressure,
                    format_zoom(zoom),
                    stroke_count
                ));
            } else if is_eraser {
                stylus_selecting.set(false);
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
                queue_both();
            } else {
                stylus_selecting.set(false);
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
                queue_both();
            }
        });
    }

    {
        let canvas_state = Rc::clone(&canvas_state);
        let gl_area = gl_area.clone();
        let queue_both = Rc::clone(&queue_both);
        let status_label = status_label.clone();
        let stylus_erasing = Rc::clone(&stylus_erasing);
        let stylus_selecting = Rc::clone(&stylus_selecting);
        let stylus_ignoring_stroke = Rc::clone(&stylus_ignoring_stroke);
        let update_select_interaction = Rc::clone(&update_select_interaction);

        stylus.connect_motion(move |gesture, x, y| {
            if stylus_ignoring_stroke.get() {
                return;
            }
            let pressure = gesture.axis(gdk::AxisUse::Pressure).unwrap_or(0.5) as f32;

            let vw = gl_area.width() as f64;
            let vh = gl_area.height() as f64;

            if stylus_selecting.get() {
                update_select_interaction(x, y, vw, vh);
                return;
            }

            let state = canvas_state.borrow();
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
        let stylus_selecting = Rc::clone(&stylus_selecting);
        let stylus_active = Rc::clone(&stylus_active);
        let stylus_ignoring_stroke = Rc::clone(&stylus_ignoring_stroke);
        let update_select_interaction = Rc::clone(&update_select_interaction);
        let end_select_interaction = Rc::clone(&end_select_interaction);

        stylus.connect_up(move |gesture, x, y| {
            stylus_active.set(false);
            if stylus_ignoring_stroke.get() {
                stylus_ignoring_stroke.set(false);
                return;
            }
            let pressure = gesture.axis(gdk::AxisUse::Pressure).unwrap_or(0.5) as f32;
            let vw = gl_area.width() as f64;
            let vh = gl_area.height() as f64;

            if stylus_selecting.get() {
                update_select_interaction(x, y, vw, vh);
                end_select_interaction();
                stylus_selecting.set(false);
                return;
            }

            let state = canvas_state.borrow();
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

    // 2nd Stylus Side Button -> Undo (e.g. button 2, 3, 8 or 9 when hovering or pressing)
    let stylus_undo_click = GestureClick::new();
    stylus_undo_click.set_button(0);
    {
        let perform_undo = Rc::clone(&perform_undo);
        stylus_undo_click.connect_pressed(move |gesture, _n_press, _x, _y| {
            let tool = gesture.current_event().and_then(|e| e.device_tool());
            if let Some(t) = tool {
                if t.tool_type() != gdk::DeviceToolType::Eraser && gesture.current_button() != 1 {
                    gesture.set_state(gtk4::EventSequenceState::Claimed);
                    perform_undo();
                }
            }
        });
    }
    gl_area.add_controller(stylus_undo_click);

    // Mouse Fallback & Panning GestureDrag
    let drag = GestureDrag::new();
    drag.set_button(0);
    let drag_erasing = Rc::new(Cell::new(false));
    let drag_selecting = Rc::new(Cell::new(false));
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
        let drag_selecting = Rc::clone(&drag_selecting);
        let drag_panning = Rc::clone(&drag_panning);
        let stylus_active = Rc::clone(&stylus_active);
        let begin_select_interaction = Rc::clone(&begin_select_interaction);

        drag.connect_drag_begin(move |gesture, x, y| {
            if stylus_active.get() || !is_pointer_fallback(gesture) {
                return;
            }

            let button = gesture.current_button();
            let is_panning = button == 2 || button == 3 || space_held.get();
            drag_panning.set(is_panning);

            if is_panning {
                drag_erasing.set(false);
                drag_selecting.set(false);
                last_pan_offset.set((0.0, 0.0));
            } else {
                let state = canvas_state.borrow();
                let vw = gl_area.width() as f64;
                let vh = gl_area.height() as f64;
                let world_pt = state.camera.screen_to_world(x, y, vw, vh);
                let zoom = state.camera.zoom;
                let stroke_count = state.stroke_count();
                drop(state);

                if active_tool.get() == ActiveTool::Select {
                    drag_erasing.set(false);
                    drag_selecting.set(true);
                    begin_select_interaction(x, y, vw, vh);
                    status_label.set_text(&format!(
                        "Source: Mouse (Select) | Pressure: 0.50 | Zoom: {} | Strokes: {}",
                        format_zoom(zoom),
                        stroke_count
                    ));
                } else if active_tool.get() == ActiveTool::Eraser {
                    drag_selecting.set(false);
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
                    drag_selecting.set(false);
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
        let drag_selecting = Rc::clone(&drag_selecting);
        let drag_panning = Rc::clone(&drag_panning);
        let stylus_active = Rc::clone(&stylus_active);
        let update_select_interaction = Rc::clone(&update_select_interaction);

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

                let vw = gl_area.width() as f64;
                let vh = gl_area.height() as f64;

                if drag_selecting.get() {
                    update_select_interaction(x, y, vw, vh);
                    return;
                }

                let state = canvas_state.borrow();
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
        let drag_selecting = Rc::clone(&drag_selecting);
        let drag_panning = Rc::clone(&drag_panning);
        let stylus_active = Rc::clone(&stylus_active);
        let update_select_interaction = Rc::clone(&update_select_interaction);
        let end_select_interaction = Rc::clone(&end_select_interaction);

        drag.connect_drag_end(move |gesture, offset_x, offset_y| {
            if stylus_active.get() || !is_pointer_fallback(gesture) {
                return;
            }

            if !drag_panning.get() {
                if drag_selecting.get() {
                    if let Some((start_x, start_y)) = gesture.start_point() {
                        let x = start_x + offset_x;
                        let y = start_y + offset_y;
                        let vw = gl_area.width() as f64;
                        let vh = gl_area.height() as f64;
                        update_select_interaction(x, y, vw, vh);
                    }
                    end_select_interaction();
                    drag_selecting.set(false);
                } else if drag_erasing.get() {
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

    // Drag & Drop for PDFs, images, and .brainstorm files
    let drop_target = gtk4::DropTarget::new(gdk::FileList::static_type(), gdk::DragAction::COPY);
    {
        let canvas_state = Rc::clone(&canvas_state);
        let gl_area = gl_area.clone();
        let insert_file_at_world = Rc::clone(&insert_file_at_world);
        drop_target.connect_drop(move |_target, value, x, y| {
            let Ok(file_list) = value.get::<gdk::FileList>() else {
                return false;
            };
            let vw = gl_area.width() as f64;
            let vh = gl_area.height() as f64;
            let (target_world, zoom) = {
                let state = canvas_state.borrow();
                (
                    state.camera.screen_to_world(x, y, vw, vh),
                    state.camera.zoom,
                )
            };
            let mut dropped_any = false;
            for (idx, file) in file_list.files().into_iter().enumerate() {
                if let Some(path) = file.path() {
                    let offset = (idx as f64) * (24.0 / zoom.max(1e-9));
                    let world_pt =
                        WorldPoint::new(target_world.x + offset, target_world.y + offset);
                    insert_file_at_world(&path, world_pt);
                    dropped_any = true;
                }
            }
            dropped_any
        });
    }
    gl_area.add_controller(drop_target);

    // Scroll Pan & Zoom (EventControllerScroll: Touchpad 2-Finger-Scroll vs. Ctrl/Wheel Zoom)
    let scroll = EventControllerScroll::new(EventControllerScrollFlags::BOTH_AXES);
    {
        let canvas_state = Rc::clone(&canvas_state);
        let gl_area = gl_area.clone();
        let queue_both = Rc::clone(&queue_both);
        let status_label = status_label.clone();
        let last_cursor = Rc::clone(&last_cursor);

        scroll.connect_scroll(move |controller, dx, dy| {
            let ctrl = controller
                .current_event_state()
                .contains(gdk::ModifierType::CONTROL_MASK);
            let unit = controller.unit();
            let is_wheel = unit == gdk::ScrollUnit::Wheel;
            let vw = gl_area.width() as f64;
            let vh = gl_area.height() as f64;

            let mut state = canvas_state.borrow_mut();
            let source = if ctrl || is_wheel {
                let zoom_dy = if is_wheel { dy } else { dy / 20.0 };
                let factor = 1.15_f64.powf(-zoom_dy);
                let (cx, cy) = last_cursor.get();
                state.camera.zoom_at_screen_point(factor, cx, cy, vw, vh);
                "Mouse/Scroll"
            } else {
                let (pan_x, pan_y) = if unit == gdk::ScrollUnit::Surface {
                    (-dx, -dy)
                } else {
                    (-dx * 40.0, -dy * 40.0)
                };
                state.camera.pan_screen_delta(pan_x, pan_y);
                "Touchpad/Pan"
            };
            let zoom = state.camera.zoom;
            let stroke_count = state.stroke_count();
            drop(state);

            queue_both();
            status_label.set_text(&format!(
                "Source: {} | Pressure: 0.00 | Zoom: {} | Strokes: {}",
                source,
                format_zoom(zoom),
                stroke_count
            ));

            glib::Propagation::Stop
        });
    }
    gl_area.add_controller(scroll);

    // Pinch-to-Zoom + 2-Finger Pan (GestureZoom)
    let zoom_gesture = GestureZoom::new();
    {
        let last_zoom_scale = Rc::clone(&last_zoom_scale);
        let last_pinch_center = Rc::clone(&last_pinch_center);
        zoom_gesture.connect_begin(move |gesture, _seq| {
            last_zoom_scale.set(1.0);
            last_pinch_center.set(gesture.bounding_box_center());
        });
    }

    {
        let canvas_state = Rc::clone(&canvas_state);
        let gl_area = gl_area.clone();
        let queue_both = Rc::clone(&queue_both);
        let status_label = status_label.clone();
        let last_zoom_scale = Rc::clone(&last_zoom_scale);
        let last_pinch_center = Rc::clone(&last_pinch_center);

        zoom_gesture.connect_scale_changed(move |gesture, scale| {
            let vw = gl_area.width() as f64;
            let vh = gl_area.height() as f64;
            let center = gesture
                .bounding_box_center()
                .unwrap_or((vw * 0.5, vh * 0.5));

            let mut state = canvas_state.borrow_mut();
            if let Some((prev_x, prev_y)) = last_pinch_center.get() {
                state
                    .camera
                    .pan_screen_delta(center.0 - prev_x, center.1 - prev_y);
            }
            last_pinch_center.set(Some(center));

            let prev_scale = last_zoom_scale.get();
            if prev_scale > 0.0 && scale > 0.0 {
                let factor = scale / prev_scale;
                last_zoom_scale.set(scale);
                state
                    .camera
                    .zoom_at_screen_point(factor, center.0, center.1, vw, vh);
            }
            let zoom = state.camera.zoom;
            let stroke_count = state.stroke_count();
            drop(state);

            queue_both();
            status_label.set_text(&format!(
                "Source: Touch/Pinch | Pressure: 0.00 | Zoom: {} | Strokes: {}",
                format_zoom(zoom),
                stroke_count
            ));
        });
    }
    {
        let last_pinch_center = Rc::clone(&last_pinch_center);
        zoom_gesture.connect_end(move |_gesture, _seq| {
            last_pinch_center.set(None);
        });
    }
    {
        let last_pinch_center = Rc::clone(&last_pinch_center);
        zoom_gesture.connect_cancel(move |_gesture, _seq| {
            last_pinch_center.set(None);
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
        let shift_held = Rc::clone(&shift_held);
        let perform_undo = Rc::clone(&perform_undo);
        let perform_redo = Rc::clone(&perform_redo);
        let perform_save = Rc::clone(&perform_save);
        let perform_save_as = Rc::clone(&perform_save_as);
        let perform_open = Rc::clone(&perform_open);
        let perform_insert = Rc::clone(&perform_insert);
        let active_tool = Rc::clone(&active_tool);
        let active_color = Rc::clone(&active_color);
        let last_preset_color_idx = Rc::clone(&last_preset_color_idx);
        let using_custom_color = Rc::clone(&using_custom_color);
        let current_pen_btn = Rc::clone(&current_pen_btn);
        let current_eraser_btn = Rc::clone(&current_eraser_btn);
        let current_select_btn = Rc::clone(&current_select_btn);
        let current_color_btns = Rc::clone(&current_color_btns);
        let toolbar_edit_mode = Rc::clone(&toolbar_edit_mode);
        let schedule_rebuild = Rc::clone(&schedule_rebuild);
        let toggle_fullscreen = Rc::clone(&toggle_fullscreen);
        let canvas_state = Rc::clone(&canvas_state);
        let selected_media_id = Rc::clone(&selected_media_id);
        let transform_drag = Rc::clone(&transform_drag);
        let sync_history_buttons = Rc::clone(&sync_history_buttons);
        let queue_both = Rc::clone(&queue_both);
        let status_label = status_label.clone();

        key_controller.connect_key_pressed(move |_controller, keyval, _keycode, state| {
            if keyval == gdk::Key::Shift_L || keyval == gdk::Key::Shift_R {
                shift_held.set(true);
                return glib::Propagation::Proceed;
            }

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

            if keyval == gdk::Key::F11 {
                toggle_fullscreen();
                return glib::Propagation::Stop;
            }

            if keyval == gdk::Key::space {
                space_held.set(true);
                glib::Propagation::Stop
            } else if keyval == gdk::Key::p || keyval == gdk::Key::P {
                active_tool.set(ActiveTool::Pen);
                if selected_media_id.get().is_some() {
                    selected_media_id.set(None);
                    *transform_drag.borrow_mut() = None;
                    queue_both();
                }
                if let Some(ref btn) = *current_pen_btn.borrow() {
                    btn.set_active(true);
                }
                glib::Propagation::Stop
            } else if keyval == gdk::Key::e || keyval == gdk::Key::E {
                active_tool.set(ActiveTool::Eraser);
                if selected_media_id.get().is_some() {
                    selected_media_id.set(None);
                    *transform_drag.borrow_mut() = None;
                    queue_both();
                }
                if let Some(ref btn) = *current_eraser_btn.borrow() {
                    btn.set_active(true);
                }
                glib::Propagation::Stop
            } else if keyval == gdk::Key::v || keyval == gdk::Key::V {
                active_tool.set(ActiveTool::Select);
                if let Some(ref btn) = *current_select_btn.borrow() {
                    btn.set_active(true);
                }
                glib::Propagation::Stop
            } else if keyval == gdk::Key::Delete || keyval == gdk::Key::BackSpace {
                if let Some(id) = selected_media_id.get() {
                    let mut state = canvas_state.borrow_mut();
                    let removed = state.remove_media_item_with_undo(id);
                    let zoom = state.camera.zoom;
                    let stroke_count = state.stroke_count();
                    drop(state);
                    selected_media_id.set(None);
                    *transform_drag.borrow_mut() = None;
                    if removed {
                        sync_history_buttons();
                        status_label.set_text(&format!(
                            "Medium gelöscht | Zoom: {} | Strokes: {}",
                            format_zoom(zoom),
                            stroke_count
                        ));
                    }
                    queue_both();
                    glib::Propagation::Stop
                } else {
                    glib::Propagation::Proceed
                }
            } else if keyval == gdk::Key::Escape {
                if toolbar_edit_mode.get() {
                    toolbar_edit_mode.set(false);
                    schedule_rebuild();
                }
                selected_media_id.set(None);
                *transform_drag.borrow_mut() = None;
                queue_both();
                glib::Propagation::Stop
            } else if let Some(idx) = match keyval {
                gdk::Key::_1 => Some(0),
                gdk::Key::_2 => Some(1),
                gdk::Key::_3 => Some(2),
                gdk::Key::_4 => Some(3),
                gdk::Key::_5 => Some(4),
                gdk::Key::_6 => Some(5),
                gdk::Key::_7 => Some(6),
                _ => None,
            } {
                if let Some(Some(btn)) = current_color_btns.borrow().get(idx) {
                    btn.set_active(true);
                } else if let Some(&(color, _, _)) = PALETTE_DEFS.get(idx) {
                    active_color.set(color);
                    last_preset_color_idx.set(idx);
                    using_custom_color.set(false);
                }
                glib::Propagation::Stop
            } else {
                glib::Propagation::Proceed
            }
        });
    }

    {
        let space_held = Rc::clone(&space_held);
        let shift_held = Rc::clone(&shift_held);
        let canvas_state = Rc::clone(&canvas_state);
        let gl_area = gl_area.clone();
        let queue_both = Rc::clone(&queue_both);
        let status_label = status_label.clone();

        key_controller.connect_key_released(move |_controller, keyval, _keycode, state| {
            if keyval == gdk::Key::Shift_L || keyval == gdk::Key::Shift_R {
                shift_held.set(false);
                return;
            }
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

    // Lightweight timer polling asynchronous PDF renders and uploading textures to GPU
    let window_alive = Rc::new(Cell::new(true));
    {
        let window_alive = Rc::clone(&window_alive);
        window.connect_destroy(move |_| {
            window_alive.set(false);
        });
    }
    {
        let pdf_worker = Rc::clone(&pdf_worker);
        let gl_area = gl_area.clone();
        let gpu_state = Rc::clone(&gpu_state);
        let queue_both = Rc::clone(&queue_both);
        let window_alive = Rc::clone(&window_alive);
        glib::timeout_add_local(std::time::Duration::from_millis(25), move || {
            if !window_alive.get() {
                return glib::ControlFlow::Break;
            }
            let results = pdf_worker.poll_results();
            if !results.is_empty() && gl_area.is_realized() {
                gl_area.make_current();
                if gl_area.error().is_none() {
                    if let Some(gpu) = gpu_state.borrow_mut().as_mut() {
                        for res in results {
                            let asset_id = res.asset_id;
                            let page_index = res.page_index;
                            let decoded = res.into_decoded_image();
                            gpu.renderer
                                .upload_decoded_texture(asset_id, page_index, &decoded);
                        }
                    }
                }
                queue_both();
            }
            glib::ControlFlow::Continue
        });
    }

    if let Some(msg) = initial_status {
        status_label.set_text(&msg);
    }

    window.present();
}
