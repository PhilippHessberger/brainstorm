#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod theme;
mod toolbar;

use brainstorm_core::{
    Camera, CanvasState, HistoryDelta, MediaItem, MediaKind, StrokeColor, WorldPoint,
};
use brainstorm_net::{
    BoardSnapshot, NetEvent, NetManager, NetMediaAsset, NetMediaItem, NetMessage, NetStroke,
    SessionRequestKind, DEFAULT_TCP_PORT,
};
use brainstorm_renderer::gpu::GpuRenderer;
use brainstorm_renderer::media::{decode_image_bytes, inspect_pdf, PdfRenderWorker};
use brainstorm_renderer::RenderConfig;
use gtk4::prelude::*;
use gtk4::{
    gdk, gio, glib, Application, ApplicationWindow, Button, CheckButton, CssProvider, Entry,
    EventControllerKey, EventControllerMotion, EventControllerScroll, EventControllerScrollFlags,
    Frame, GLArea, GestureClick, GestureDrag, GestureStylus, GestureZoom, HeaderBar, Label,
    MenuButton, Orientation, Overlay, Popover, Separator, SpinButton,
};
use std::cell::{Cell, RefCell};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use theme::ThemeConfig;
use toolbar::{
    cell_pixel_pos, drag_handle_slot, HexCoord, ToolItemId, ToolbarLayout, HEX_H, HEX_W,
};

const APP_ID: &str = "com.github.phil.brainstorm";
const DEFAULT_WINDOW_TITLE: &str = "Brainstorm – GPU Infinite Canvas";
const ERASER_SCREEN_RADIUS: f64 = 14.0;
const HEX_UI_CSS: &str = "
.hex-theme-btn,
.hex-theme-btn > button,
.hex-theme-btn > button:hover,
.hex-theme-btn > button:active,
.hex-theme-btn > button:checked {
    background-color: transparent;
    background-image: none;
    border: none;
    box-shadow: none;
    padding: 0;
    min-width: 0;
    min-height: 0;
    color: inherit;
}
";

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
    hex_drawing_areas: &Rc<RefCell<Vec<gtk4::DrawingArea>>>,
) {
    css_provider.load_from_string(&theme.to_css());
    theme.apply_to_render_config(&mut render_config.borrow_mut());
    theme.save();
    for da in hex_drawing_areas.borrow().iter() {
        da.queue_draw();
    }
    queue_both();
}

fn rgba_from_rgb(rgb: [f32; 3]) -> gdk::RGBA {
    gdk::RGBA::new(rgb[0], rgb[1], rgb[2], 1.0)
}

fn colors_match(a: StrokeColor, b: StrokeColor) -> bool {
    (a.r - b.r).abs() < 0.005 && (a.g - b.g).abs() < 0.005 && (a.b - b.b).abs() < 0.005
}

fn mix_rgb_f64(a: [f32; 3], b: [f32; 3], t: f64, alpha: f64) -> [f64; 4] {
    [
        a[0] as f64 * (1.0 - t) + b[0] as f64 * t,
        a[1] as f64 * (1.0 - t) + b[1] as f64 * t,
        a[2] as f64 * (1.0 - t) + b[2] as f64 * t,
        alpha,
    ]
}

fn draw_hexagon_path(cr: &gtk4::cairo::Context, w: f64, h: f64, vertical: bool) {
    if !vertical {
        cr.move_to(w * 0.5, 0.75);
        cr.line_to(w - 0.75, h * 0.25);
        cr.line_to(w - 0.75, h * 0.75);
        cr.line_to(w * 0.5, h - 0.75);
        cr.line_to(0.75, h * 0.75);
        cr.line_to(0.75, h * 0.25);
    } else {
        cr.move_to(w * 0.25, 0.75);
        cr.line_to(w * 0.75, 0.75);
        cr.line_to(w - 0.75, h * 0.5);
        cr.line_to(w * 0.75, h - 0.75);
        cr.line_to(w * 0.25, h - 0.75);
        cr.line_to(0.75, h * 0.5);
    }
    cr.close_path();
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum CustomVectorIcon {
    Globe,
    OpenFolder,
    FloppyDisk,
    Bug,
    ColorTheme,
    FullscreenEnter,
    FullscreenExit,
    Trash,
    EyeClosed,
}

fn draw_custom_vector_icon(
    cr: &gtk4::cairo::Context,
    icon: CustomVectorIcon,
    cx: f64,
    cy: f64,
    fg: [f32; 3],
) {
    let _ = cr.save();
    cr.set_source_rgba(fg[0] as f64, fg[1] as f64, fg[2] as f64, 1.0);
    cr.set_line_cap(gtk4::cairo::LineCap::Round);
    cr.set_line_join(gtk4::cairo::LineJoin::Round);

    match icon {
        CustomVectorIcon::Globe => {
            cr.set_line_width(1.4);
            let r = 7.5;

            cr.arc(cx, cy, r, 0.0, std::f64::consts::TAU);
            let _ = cr.stroke();

            cr.move_to(cx - r, cy);
            cr.line_to(cx + r, cy);
            let dy = r * 0.5;
            let dx = (r * r - dy * dy).sqrt();
            cr.move_to(cx - dx, cy - dy);
            cr.line_to(cx + dx, cy - dy);
            cr.move_to(cx - dx, cy + dy);
            cr.line_to(cx + dx, cy + dy);
            let _ = cr.stroke();

            let _ = cr.save();
            cr.translate(cx, cy);
            cr.scale(0.48, 1.0);
            cr.arc(0.0, 0.0, r, 0.0, std::f64::consts::TAU);
            let _ = cr.restore();
            let _ = cr.stroke();
        }
        CustomVectorIcon::OpenFolder => {
            cr.set_line_width(1.4);
            // Back folder body with top-left tab
            cr.move_to(cx - 7.0, cy + 6.0);
            cr.line_to(cx - 7.0, cy - 6.0);
            cr.line_to(cx - 2.0, cy - 6.0);
            cr.line_to(cx - 0.3, cy - 4.0);
            cr.line_to(cx + 5.5, cy - 4.0);
            cr.line_to(cx + 5.5, cy - 0.8);
            let _ = cr.stroke();

            // Angled front flap
            cr.move_to(cx - 7.0, cy + 6.0);
            cr.line_to(cx - 4.5, cy - 0.8);
            cr.line_to(cx + 7.5, cy - 0.8);
            cr.line_to(cx + 5.0, cy + 6.0);
            cr.close_path();
            let _ = cr.stroke();
        }
        CustomVectorIcon::FloppyDisk => {
            cr.set_line_width(1.4);
            // Outer 14x14 body with cut top-right corner
            cr.move_to(cx - 7.0, cy - 7.0);
            cr.line_to(cx + 4.0, cy - 7.0);
            cr.line_to(cx + 7.0, cy - 4.0);
            cr.line_to(cx + 7.0, cy + 7.0);
            cr.line_to(cx - 7.0, cy + 7.0);
            cr.close_path();
            let _ = cr.stroke();

            // Top metal shutter rect + small vertical slot
            cr.rectangle(cx - 4.0, cy - 7.0, 7.0, 5.0);
            let _ = cr.stroke();
            cr.move_to(cx + 0.8, cy - 5.5);
            cr.line_to(cx + 0.8, cy - 3.3);
            let _ = cr.stroke();

            // Bottom label rect
            cr.rectangle(cx - 4.2, cy + 1.0, 8.4, 6.0);
            let _ = cr.stroke();
        }
        CustomVectorIcon::Bug => {
            cr.set_line_width(1.4);
            // Oval body
            let _ = cr.save();
            cr.translate(cx, cy + 1.2);
            cr.scale(4.2, 5.2);
            cr.arc(0.0, 0.0, 1.0, 0.0, std::f64::consts::TAU);
            let _ = cr.restore();
            let _ = cr.stroke();

            // Vertical center split line
            cr.move_to(cx, cy - 4.0);
            cr.line_to(cx, cy + 6.4);
            let _ = cr.stroke();

            // Small semicircular head on top
            cr.arc(
                cx,
                cy - 4.0,
                2.5,
                std::f64::consts::PI,
                std::f64::consts::TAU,
            );
            let _ = cr.stroke();

            // 2 short antennae
            cr.move_to(cx - 1.5, cy - 6.0);
            cr.line_to(cx - 3.6, cy - 7.8);
            cr.move_to(cx + 1.5, cy - 6.0);
            cr.line_to(cx + 3.6, cy - 7.8);
            let _ = cr.stroke();

            // 3 short legs on left and 3 on right
            cr.move_to(cx - 3.7, cy - 1.6);
            cr.line_to(cx - 7.0, cy - 3.2);
            cr.move_to(cx + 3.7, cy - 1.6);
            cr.line_to(cx + 7.0, cy - 3.2);

            cr.move_to(cx - 4.2, cy + 1.2);
            cr.line_to(cx - 7.5, cy + 1.2);
            cr.move_to(cx + 4.2, cy + 1.2);
            cr.line_to(cx + 7.5, cy + 1.2);

            cr.move_to(cx - 3.6, cy + 4.0);
            cr.line_to(cx - 7.0, cy + 5.8);
            cr.move_to(cx + 3.6, cy + 4.0);
            cr.line_to(cx + 7.0, cy + 5.8);
            let _ = cr.stroke();
        }
        CustomVectorIcon::ColorTheme => {
            let r = 3.6;
            cr.set_line_width(1.3);

            // Top circle: hollow outline
            cr.set_source_rgba(fg[0] as f64, fg[1] as f64, fg[2] as f64, 1.0);
            cr.arc(cx, cy - 3.2, r, 0.0, std::f64::consts::TAU);
            let _ = cr.stroke();

            // Bottom-left circle: semi-transparent fill + outline
            cr.arc(cx - 3.6, cy + 2.8, r, 0.0, std::f64::consts::TAU);
            cr.set_source_rgba(fg[0] as f64, fg[1] as f64, fg[2] as f64, 0.45);
            let _ = cr.fill_preserve();
            cr.set_source_rgba(fg[0] as f64, fg[1] as f64, fg[2] as f64, 1.0);
            let _ = cr.stroke();

            // Bottom-right circle: solid filled circle
            cr.arc(cx + 3.6, cy + 2.8, r, 0.0, std::f64::consts::TAU);
            cr.set_source_rgba(fg[0] as f64, fg[1] as f64, fg[2] as f64, 1.0);
            let _ = cr.fill();
        }
        CustomVectorIcon::FullscreenEnter => {
            cr.set_line_width(1.5);
            // 4 corner brackets pointing outward
            cr.move_to(cx - 6.5, cy - 2.7);
            cr.line_to(cx - 6.5, cy - 6.5);
            cr.line_to(cx - 2.7, cy - 6.5);

            cr.move_to(cx + 2.7, cy - 6.5);
            cr.line_to(cx + 6.5, cy - 6.5);
            cr.line_to(cx + 6.5, cy - 2.7);

            cr.move_to(cx - 6.5, cy + 2.7);
            cr.line_to(cx - 6.5, cy + 6.5);
            cr.line_to(cx - 2.7, cy + 6.5);

            cr.move_to(cx + 2.7, cy + 6.5);
            cr.line_to(cx + 6.5, cy + 6.5);
            cr.line_to(cx + 6.5, cy + 2.7);
            let _ = cr.stroke();
        }
        CustomVectorIcon::FullscreenExit => {
            cr.set_line_width(1.5);
            // 4 corner brackets pointing inward
            cr.move_to(cx - 6.2, cy - 2.4);
            cr.line_to(cx - 2.4, cy - 2.4);
            cr.line_to(cx - 2.4, cy - 6.2);

            cr.move_to(cx + 6.2, cy - 2.4);
            cr.line_to(cx + 2.4, cy - 2.4);
            cr.line_to(cx + 2.4, cy - 6.2);

            cr.move_to(cx - 6.2, cy + 2.4);
            cr.line_to(cx - 2.4, cy + 2.4);
            cr.line_to(cx - 2.4, cy + 6.2);

            cr.move_to(cx + 6.2, cy + 2.4);
            cr.line_to(cx + 2.4, cy + 2.4);
            cr.line_to(cx + 2.4, cy + 6.2);
            let _ = cr.stroke();
        }
        CustomVectorIcon::Trash => {
            cr.set_line_width(1.4);
            // Small top handle
            cr.move_to(cx - 2.2, cy - 5.0);
            cr.line_to(cx - 2.2, cy - 6.8);
            cr.line_to(cx + 2.2, cy - 6.8);
            cr.line_to(cx + 2.2, cy - 5.0);
            let _ = cr.stroke();

            // Top lid line
            cr.move_to(cx - 6.5, cy - 5.0);
            cr.line_to(cx + 6.5, cy - 5.0);
            let _ = cr.stroke();

            // Slightly tapered bin body
            cr.move_to(cx - 5.2, cy - 5.0);
            cr.line_to(cx - 4.2, cy + 6.5);
            cr.line_to(cx + 4.2, cy + 6.5);
            cr.line_to(cx + 5.2, cy - 5.0);
            let _ = cr.stroke();

            // 2 vertical inner lines
            cr.move_to(cx - 1.7, cy - 2.4);
            cr.line_to(cx - 1.4, cy + 4.0);
            cr.move_to(cx + 1.7, cy - 2.4);
            cr.line_to(cx + 1.4, cy + 4.0);
            let _ = cr.stroke();
        }
        CustomVectorIcon::EyeClosed => {
            cr.set_line_width(1.4);
            // Almond eye shape
            cr.move_to(cx - 7.5, cy);
            cr.curve_to(cx - 3.5, cy - 5.8, cx + 3.5, cy - 5.8, cx + 7.5, cy);
            cr.curve_to(cx + 3.5, cy + 5.8, cx - 3.5, cy + 5.8, cx - 7.5, cy);
            cr.close_path();
            let _ = cr.stroke();

            // Small center pupil circle
            cr.arc(cx, cy, 2.2, 0.0, std::f64::consts::TAU);
            let _ = cr.stroke();

            // Crisp diagonal slash from bottom-left to top-right
            cr.move_to(cx - 6.5, cy + 5.5);
            cr.line_to(cx + 6.5, cy - 5.5);
            let _ = cr.stroke();
        }
    }

    let _ = cr.restore();
}

fn item_vector_icon(item: ToolItemId, fullscreen: bool) -> Option<CustomVectorIcon> {
    match item {
        ToolItemId::Network => Some(CustomVectorIcon::Globe),
        ToolItemId::Open => Some(CustomVectorIcon::OpenFolder),
        ToolItemId::Save => Some(CustomVectorIcon::FloppyDisk),
        ToolItemId::Debug => Some(CustomVectorIcon::Bug),
        ToolItemId::Theme => Some(CustomVectorIcon::ColorTheme),
        ToolItemId::Fullscreen => Some(if fullscreen {
            CustomVectorIcon::FullscreenExit
        } else {
            CustomVectorIcon::FullscreenEnter
        }),
        ToolItemId::Clear => Some(CustomVectorIcon::Trash),
        _ => None,
    }
}

enum HexForeground {
    None,
    Icon(String),
    Label(String),
    Menu {
        icon_name: Option<String>,
        popover: Option<Popover>,
    },
}

struct HexTileStyle {
    color_fill: Option<StrokeColor>,
    is_active: bool,
    is_ghost: bool,
    live_active: Option<Rc<Cell<bool>>>,
    vector_icon: Option<CustomVectorIcon>,
}

fn build_hex_tile(
    vertical: bool,
    style: HexTileStyle,
    foreground: HexForeground,
    tooltip: Option<&str>,
    theme_config: &Rc<RefCell<ThemeConfig>>,
    hex_drawing_areas: &Rc<RefCell<Vec<gtk4::DrawingArea>>>,
) -> (Overlay, Option<gtk4::Image>, Option<MenuButton>) {
    let (w, h) = if vertical {
        (HEX_H as i32, HEX_W as i32)
    } else {
        (HEX_W as i32, HEX_H as i32)
    };

    let overlay = Overlay::new();
    overlay.set_size_request(w, h);
    if let Some(tip) = tooltip {
        overlay.set_tooltip_text(Some(tip));
    }

    let drawing_area = gtk4::DrawingArea::new();
    drawing_area.set_content_width(w);
    drawing_area.set_content_height(h);
    {
        let theme_config = Rc::clone(theme_config);
        drawing_area.set_draw_func(move |_area, cr, width, height| {
            let wf = width as f64;
            let hf = height as f64;
            let theme = *theme_config.borrow();

            cr.set_line_join(gtk4::cairo::LineJoin::Miter);
            draw_hexagon_path(cr, wf, hf, vertical);

            if style.is_ghost {
                let acc = theme.ui_accent;
                cr.set_source_rgba(acc[0] as f64, acc[1] as f64, acc[2] as f64, 0.12);
                let _ = cr.fill_preserve();
                cr.set_dash(&[4.0, 3.0], 0.0);
                cr.set_line_width(1.5);
                cr.set_source_rgba(acc[0] as f64, acc[1] as f64, acc[2] as f64, 0.65);
                let _ = cr.stroke();
            } else {
                let active =
                    style.is_active || style.live_active.as_ref().is_some_and(|flag| flag.get());
                let fill_rgba = if let Some(c) = style.color_fill {
                    [c.r as f64, c.g as f64, c.b as f64, 1.0]
                } else if active {
                    mix_rgb_f64(theme.ui_bg, theme.ui_accent, 0.24, 0.94)
                } else {
                    [
                        theme.ui_bg[0] as f64,
                        theme.ui_bg[1] as f64,
                        theme.ui_bg[2] as f64,
                        0.94,
                    ]
                };
                cr.set_source_rgba(fill_rgba[0], fill_rgba[1], fill_rgba[2], fill_rgba[3]);
                let _ = cr.fill_preserve();

                if active {
                    let acc = theme.ui_accent;
                    cr.set_line_width(2.5);
                    cr.set_source_rgba(acc[0] as f64, acc[1] as f64, acc[2] as f64, 1.0);
                } else {
                    let fg = theme.ui_fg;
                    cr.set_line_width(1.5);
                    cr.set_source_rgba(fg[0] as f64, fg[1] as f64, fg[2] as f64, 0.35);
                }
                let _ = cr.stroke();

                if let Some(icon) = style.vector_icon {
                    draw_custom_vector_icon(cr, icon, wf * 0.5, hf * 0.5, theme.ui_fg);
                }
            }
        });
    }
    overlay.set_child(Some(&drawing_area));
    hex_drawing_areas.borrow_mut().push(drawing_area);

    let mut image_out = None;
    let mut menu_btn_out = None;
    match foreground {
        HexForeground::None => {}
        HexForeground::Icon(icon_name) => {
            let img = gtk4::Image::from_icon_name(&icon_name);
            img.set_pixel_size(16);
            img.set_halign(gtk4::Align::Center);
            img.set_valign(gtk4::Align::Center);
            img.set_can_target(false);
            overlay.add_overlay(&img);
            image_out = Some(img);
        }
        HexForeground::Label(text) => {
            let lbl = Label::new(Some(&text));
            lbl.set_halign(gtk4::Align::Center);
            lbl.set_valign(gtk4::Align::Center);
            lbl.set_can_target(false);
            overlay.add_overlay(&lbl);
        }
        HexForeground::Menu { icon_name, popover } => {
            let mut builder = MenuButton::builder().has_frame(false);
            if let Some(ref icon) = icon_name {
                builder = builder.icon_name(icon);
            }
            let menu_btn = builder.build();
            if icon_name.is_none() {
                menu_btn.set_child(Some(&gtk4::Box::new(Orientation::Horizontal, 0)));
            }
            menu_btn.add_css_class("flat");
            menu_btn.add_css_class("hex-theme-btn");
            if let Some(pop) = popover {
                menu_btn.set_popover(Some(&pop));
            } else {
                menu_btn.set_can_target(false);
            }
            overlay.add_overlay(&menu_btn);
            menu_btn_out = Some(menu_btn);
        }
    }

    (overlay, image_out, menu_btn_out)
}

fn item_tooltip(item: ToolItemId) -> String {
    match item {
        ToolItemId::Pen => "Stift (P) – Mit Stylus oder Maus zeichnen".to_string(),
        ToolItemId::Eraser => {
            "Radierer (E) – Striche entfernen (oder Stylus-Seitentaste)".to_string()
        }
        ToolItemId::Select => {
            "Auswählen (V) – Bilder & PDFs verschieben, skalieren, drehen, löschen".to_string()
        }
        ToolItemId::ColorBlack => PALETTE_DEFS[0].2.to_string(),
        ToolItemId::ColorBlue => PALETTE_DEFS[1].2.to_string(),
        ToolItemId::ColorRed => PALETTE_DEFS[2].2.to_string(),
        ToolItemId::ColorGreen => PALETTE_DEFS[3].2.to_string(),
        ToolItemId::ColorOrange => PALETTE_DEFS[4].2.to_string(),
        ToolItemId::ColorPurple => PALETTE_DEFS[5].2.to_string(),
        ToolItemId::ColorWhite => PALETTE_DEFS[6].2.to_string(),
        ToolItemId::ColorAdd => "Neue eigene Farb-Tile hinzufügen".to_string(),
        ToolItemId::ColorCustom(rgb) => format!("Eigene Farbe (#{:06X})", rgb & 0x00ff_ffff),
        ToolItemId::SizeSmall => WIDTH_DEFS[0].2.to_string(),
        ToolItemId::SizeMedium => WIDTH_DEFS[1].2.to_string(),
        ToolItemId::SizeLarge => WIDTH_DEFS[2].2.to_string(),
        ToolItemId::Undo => "Rückgängig (Strg+Z)".to_string(),
        ToolItemId::Redo => "Wiederholen (Strg+Y)".to_string(),
        ToolItemId::ResetView => "Ansicht zurücksetzen auf 100 % (0)".to_string(),
        ToolItemId::Clear => "Alles löschen (mit Bestätigung)".to_string(),
        ToolItemId::Open => "Board öffnen (Strg+O)".to_string(),
        ToolItemId::Save => "Speichern (Strg+S) · Strg+Shift+S für Speichern unter".to_string(),
        ToolItemId::Theme => "Farbschema & Hintergrund anpassen".to_string(),
        ToolItemId::Fullscreen => "Vollbild umschalten (F11)".to_string(),
        ToolItemId::Debug => "Debug-Ansicht & LOD-Parameter ein-/ausblenden".to_string(),
        ToolItemId::Network => "Lokales Netzwerk (LAN) – Gemeinsam zeichnen".to_string(),
    }
}

fn item_foreground(item: ToolItemId, menu_popover: Option<Popover>) -> HexForeground {
    match item {
        ToolItemId::Pen => HexForeground::Icon("document-edit-symbolic".to_string()),
        ToolItemId::Eraser => HexForeground::Icon("edit-clear-symbolic".to_string()),
        ToolItemId::Select => HexForeground::Icon("object-select-symbolic".to_string()),
        ToolItemId::ColorAdd => HexForeground::Icon("color-select-symbolic".to_string()),
        ToolItemId::SizeSmall => HexForeground::Label(WIDTH_DEFS[0].0.to_string()),
        ToolItemId::SizeMedium => HexForeground::Label(WIDTH_DEFS[1].0.to_string()),
        ToolItemId::SizeLarge => HexForeground::Label(WIDTH_DEFS[2].0.to_string()),
        ToolItemId::Undo => HexForeground::Icon("edit-undo-symbolic".to_string()),
        ToolItemId::Redo => HexForeground::Icon("edit-redo-symbolic".to_string()),
        ToolItemId::ResetView => HexForeground::Icon("view-restore-symbolic".to_string()),
        ToolItemId::Theme | ToolItemId::Network => HexForeground::Menu {
            icon_name: None,
            popover: menu_popover,
        },
        _ => HexForeground::None,
    }
}

fn attach_hex_click<F>(tile: &Overlay, w: f64, h: f64, on_click: F)
where
    F: Fn() + 'static,
{
    let click = GestureClick::new();
    click.set_button(1);
    click.connect_pressed(|gesture, _n_press, _x, _y| {
        gesture.set_state(gtk4::EventSequenceState::Claimed);
    });
    click.connect_released(move |_gesture, _n_press, x, y| {
        if x >= 0.0 && y >= 0.0 && x <= w && y <= h {
            on_click();
        }
    });
    tile.add_controller(click);
}

type TileDropCallback = Rc<dyn Fn(ToolItemId)>;

struct TileDropZone {
    widget: gtk4::Widget,
    on_drop: TileDropCallback,
}

struct ActiveTileDrag {
    item: ToolItemId,
    source_widget: gtk4::Widget,
    preview: gtk4::Widget,
    grab_offset_x: f64,
    grab_offset_y: f64,
}

#[derive(Clone)]
struct TileDragContext {
    overlay: Overlay,
    drop_zones: Rc<RefCell<Vec<TileDropZone>>>,
    active_drag: Rc<RefCell<Option<ActiveTileDrag>>>,
    on_drop_empty: Rc<RefCell<Option<TileDropCallback>>>,
}

impl TileDragContext {
    fn new(overlay: Overlay) -> Self {
        Self {
            overlay,
            drop_zones: Rc::new(RefCell::new(Vec::new())),
            active_drag: Rc::new(RefCell::new(None)),
            on_drop_empty: Rc::new(RefCell::new(None)),
        }
    }

    fn set_on_drop_empty<F>(&self, on_drop: F)
    where
        F: Fn(ToolItemId) + 'static,
    {
        *self.on_drop_empty.borrow_mut() = Some(Rc::new(on_drop));
    }

    fn clear(&self) {
        if let Some(drag) = self.active_drag.borrow_mut().take() {
            self.overlay.remove_overlay(&drag.preview);
            drag.source_widget.set_opacity(1.0);
        }
        self.drop_zones.borrow_mut().clear();
    }
}

fn attach_tile_drag_source(
    drag_ctx: &TileDragContext,
    widget: &gtk4::Widget,
    item: ToolItemId,
    w: i32,
    h: i32,
) {
    let drag = GestureDrag::new();
    drag.set_button(1);
    drag.set_propagation_phase(gtk4::PropagationPhase::Capture);

    {
        let drag_ctx = drag_ctx.clone();
        let w_for_begin = widget.clone();
        drag.connect_drag_begin(move |gesture, x, y| {
            gesture.set_state(gtk4::EventSequenceState::Claimed);

            if let Some(prev) = drag_ctx.active_drag.borrow_mut().take() {
                drag_ctx.overlay.remove_overlay(&prev.preview);
                prev.source_widget.remove_css_class("hex-tile-dragging");
                prev.source_widget.set_opacity(1.0);
            }

            let paintable = gtk4::WidgetPaintable::new(Some(&w_for_begin));
            let snapshot = paintable.current_image();
            let preview = gtk4::Picture::for_paintable(&snapshot);
            preview.set_can_shrink(false);
            preview.set_size_request(w, h);
            preview.set_can_target(false);
            preview.set_halign(gtk4::Align::Start);
            preview.set_valign(gtk4::Align::Start);
            preview.set_opacity(0.88);

            let origin_pt = gtk4::graphene::Point::new(0.0, 0.0);
            if let Some(p) = w_for_begin.compute_point(&drag_ctx.overlay, &origin_pt) {
                preview.set_margin_start(p.x().round() as i32);
                preview.set_margin_top(p.y().round() as i32);
            }

            let preview_w: gtk4::Widget = preview.upcast();
            preview_w.add_css_class("hex-tile-dragging");
            drag_ctx.overlay.add_overlay(&preview_w);
            w_for_begin.set_opacity(0.35);

            *drag_ctx.active_drag.borrow_mut() = Some(ActiveTileDrag {
                item,
                source_widget: w_for_begin.clone(),
                preview: preview_w,
                grab_offset_x: x,
                grab_offset_y: y,
            });
        });
    }

    {
        let drag_ctx = drag_ctx.clone();
        let w_for_update = widget.clone();
        drag.connect_drag_update(move |gesture, offset_x, offset_y| {
            let Some((sx, sy)) = gesture.start_point() else {
                return;
            };
            let active = drag_ctx.active_drag.borrow();
            let Some(ref state) = *active else {
                return;
            };
            let pt = gtk4::graphene::Point::new((sx + offset_x) as f32, (sy + offset_y) as f32);
            if let Some(p) = w_for_update.compute_point(&drag_ctx.overlay, &pt) {
                let max_x = (drag_ctx.overlay.width() - w).max(0);
                let max_y = (drag_ctx.overlay.height() - h).max(0);
                let nx = (p.x() as f64 - state.grab_offset_x).round() as i32;
                let ny = (p.y() as f64 - state.grab_offset_y).round() as i32;
                state.preview.set_margin_start(nx.clamp(0, max_x));
                state.preview.set_margin_top(ny.clamp(0, max_y));
            }
        });
    }

    {
        let drag_ctx = drag_ctx.clone();
        let w_for_end = widget.clone();
        drag.connect_drag_end(move |gesture, offset_x, offset_y| {
            let Some(state) = drag_ctx.active_drag.borrow_mut().take() else {
                return;
            };
            drag_ctx.overlay.remove_overlay(&state.preview);
            state.source_widget.remove_css_class("hex-tile-dragging");
            state.source_widget.set_opacity(1.0);

            let Some((sx, sy)) = gesture.start_point() else {
                return;
            };
            let pt = gtk4::graphene::Point::new((sx + offset_x) as f32, (sy + offset_y) as f32);
            let Some(drop_pt) = w_for_end.compute_point(&drag_ctx.overlay, &pt) else {
                return;
            };
            let dx = drop_pt.x();
            let dy = drop_pt.y();

            let mut best_match: Option<(f32, TileDropCallback)> = None;
            {
                let zones = drag_ctx.drop_zones.borrow();
                for zone in zones.iter() {
                    if zone.widget == state.source_widget {
                        continue;
                    }
                    let Some(bounds) = zone.widget.compute_bounds(&drag_ctx.overlay) else {
                        continue;
                    };
                    if dx >= bounds.x()
                        && dx <= bounds.x() + bounds.width()
                        && dy >= bounds.y()
                        && dy <= bounds.y() + bounds.height()
                    {
                        let cx = bounds.x() + bounds.width() * 0.5;
                        let cy = bounds.y() + bounds.height() * 0.5;
                        let dist2 = (dx - cx) * (dx - cx) + (dy - cy) * (dy - cy);
                        let is_closer = best_match
                            .as_ref()
                            .is_none_or(|(best_d, _)| dist2 < *best_d);
                        if is_closer {
                            best_match = Some((dist2, Rc::clone(&zone.on_drop)));
                        }
                    }
                }
            }

            if let Some((_, on_drop)) = best_match {
                on_drop(state.item);
            } else {
                let empty_cb = drag_ctx.on_drop_empty.borrow().clone();
                if let Some(on_empty) = empty_cb {
                    on_empty(state.item);
                }
            }
        });
    }

    {
        let drag_ctx = drag_ctx.clone();
        drag.connect_cancel(move |_gesture, _seq| {
            if let Some(state) = drag_ctx.active_drag.borrow_mut().take() {
                drag_ctx.overlay.remove_overlay(&state.preview);
                state.source_widget.remove_css_class("hex-tile-dragging");
                state.source_widget.set_opacity(1.0);
            }
        });
    }

    widget.add_controller(drag);
}

fn attach_tile_drop_target<F>(drag_ctx: &TileDragContext, widget: &gtk4::Widget, on_drop: F)
where
    F: Fn(ToolItemId) + 'static,
{
    drag_ctx.drop_zones.borrow_mut().push(TileDropZone {
        widget: widget.clone(),
        on_drop: Rc::new(on_drop),
    });
}

struct GpuState {
    renderer: GpuRenderer,
    _gl_libs: Vec<libloading::Library>,
}

#[cfg(target_os = "windows")]
fn is_valid_wgl_proc(ptr: *const std::ffi::c_void) -> bool {
    let addr = ptr as usize;
    addr != 0 && addr != 1 && addr != 2 && addr != 3 && addr != usize::MAX
}

#[cfg(target_os = "windows")]
fn load_gl_context() -> (glow::Context, Vec<libloading::Library>) {
    let mut gl_libs = Vec::new();
    let gl_lib = unsafe { libloading::Library::new("opengl32.dll") }.ok();

    type WglGetProcAddrFn =
        unsafe extern "system" fn(*const std::ffi::c_char) -> *const std::ffi::c_void;

    let wgl_get_proc: Option<WglGetProcAddrFn> = gl_lib.as_ref().and_then(|lib| unsafe {
        lib.get::<WglGetProcAddrFn>(b"wglGetProcAddress\0")
            .ok()
            .map(|s| *s)
    });

    let gl = unsafe {
        glow::Context::from_loader_function(|name| {
            let Ok(c_name) = std::ffi::CString::new(name) else {
                return std::ptr::null();
            };
            if let Some(get_proc) = wgl_get_proc {
                let ptr = get_proc(c_name.as_ptr());
                if is_valid_wgl_proc(ptr) {
                    return ptr;
                }
            }
            if let Some(lib) = gl_lib.as_ref() {
                if let Ok(sym) = lib.get::<unsafe extern "system" fn()>(c_name.as_bytes_with_nul())
                {
                    return *sym as *const std::ffi::c_void;
                }
            }
            std::ptr::null()
        })
    };

    if let Some(lib) = gl_lib {
        gl_libs.push(lib);
    }

    (gl, gl_libs)
}

#[cfg(not(target_os = "windows"))]
fn load_gl_context() -> (glow::Context, Vec<libloading::Library>) {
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

    (gl, gl_libs)
}

fn init_gpu_state(area: &GLArea) -> Option<GpuState> {
    area.make_current();
    if let Some(err) = area.error() {
        eprintln!("GLArea error: {err}");
        return None;
    }

    let (gl, gl_libs) = load_gl_context();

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

fn update_window_title(window: &ApplicationWindow, path: Option<&Path>, dirty: bool) {
    let suffix = if dirty { " *" } else { "" };
    if let Some(filename) = path.and_then(|p| p.file_name()).and_then(|n| n.to_str()) {
        window.set_title(Some(&format!("Brainstorm – {filename}{suffix}")));
    } else if dirty {
        window.set_title(Some("Brainstorm – Ungespeichert *"));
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

fn session_request_tooltip(kind: SessionRequestKind) -> &'static str {
    match kind {
        SessionRequestKind::ShareMine => {
            "Dein aktuelles Board mit dieser Person teilen – sie übernimmt deinen Stand und ihr arbeitet gemeinsam weiter."
        }
        SessionRequestKind::NewShared => {
            "Gemeinsam auf einem komplett neuen, leeren Board starten (beide Seiten starten leer)."
        }
        SessionRequestKind::JoinTheirs => {
            "Anfragen, dem aktuellen Board dieser Person beizutreten – du übernimmst ihren Stand und ihr arbeitet gemeinsam weiter."
        }
    }
}

fn build_delta_messages(
    state: &CanvasState,
    delta: HistoryDelta,
    synced_asset_ids: &mut HashSet<u64>,
) -> Vec<NetMessage> {
    match delta {
        HistoryDelta::AddStrokes(strokes) => strokes
            .iter()
            .map(|s| NetMessage::StrokeAdded(NetStroke::from(s)))
            .collect(),
        HistoryDelta::RemoveStrokes(ids) => {
            if ids.is_empty() {
                Vec::new()
            } else {
                vec![NetMessage::StrokesRemoved(ids)]
            }
        }
        HistoryDelta::AddMediaItems(items) => {
            let mut msgs = Vec::new();
            for item in &items {
                if synced_asset_ids.insert(item.asset_id) {
                    if let Some(asset) = state.media_asset(item.asset_id) {
                        msgs.push(NetMessage::MediaAssetAdded(NetMediaAsset::from(asset)));
                    }
                }
            }
            let net_items: Vec<NetMediaItem> = items.iter().map(NetMediaItem::from).collect();
            if !net_items.is_empty() {
                msgs.push(NetMessage::MediaItemsAdded(net_items));
            }
            msgs
        }
        HistoryDelta::RemoveMediaItems(ids) => {
            ids.into_iter().map(NetMessage::MediaRemoved).collect()
        }
        HistoryDelta::TransformMedia(item) => {
            vec![NetMessage::MediaTransformed(NetMediaItem::from(&item))]
        }
        HistoryDelta::ClearAll => vec![NetMessage::BoardCleared],
        HistoryDelta::RestoreAll => {
            for asset in state.media_assets() {
                synced_asset_ids.insert(asset.id);
            }
            vec![NetMessage::BoardSnapshot(BoardSnapshot::from_canvas(state))]
        }
    }
}

fn build_brainstorm_file_dialog(title: &str, current_file: Option<&Path>) -> gtk4::FileDialog {
    let filter = gtk4::FileFilter::new();
    filter.set_name(Some("Brainstorm Boards (*.brainstorm)"));
    filter.add_pattern("*.brainstorm");

    let filters = gio::ListStore::new::<gtk4::FileFilter>();
    filters.append(&filter);

    let dialog = gtk4::FileDialog::builder()
        .title(title)
        .filters(&filters)
        .default_filter(&filter)
        .modal(true)
        .build();

    if let Some(parent) = current_file
        .and_then(|p| p.parent())
        .filter(|p| !p.as_os_str().is_empty())
    {
        dialog.set_initial_folder(Some(&gio::File::for_path(parent)));
    } else if let Some(docs_dir) = glib::user_special_dir(glib::UserDirectory::Documents) {
        dialog.set_initial_folder(Some(&gio::File::for_path(docs_dir)));
    }

    dialog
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

fn config_file_path(file_name: &str) -> Option<PathBuf> {
    #[cfg(target_os = "windows")]
    {
        std::env::var_os("APPDATA")
            .filter(|dir| !dir.is_empty())
            .map(|dir| PathBuf::from(dir).join("brainstorm").join(file_name))
    }
    #[cfg(not(target_os = "windows"))]
    {
        std::env::var_os("HOME")
            .filter(|h| !h.is_empty())
            .map(|h| PathBuf::from(h).join(".config/brainstorm").join(file_name))
    }
}

fn net_config_path() -> Option<PathBuf> {
    config_file_path("net.conf")
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct WindowPrefs {
    width: i32,
    height: i32,
    maximized: bool,
}

impl Default for WindowPrefs {
    fn default() -> Self {
        Self {
            width: 1100,
            height: 750,
            maximized: false,
        }
    }
}

fn load_window_prefs() -> WindowPrefs {
    let mut prefs = WindowPrefs::default();
    let Some(path) = config_file_path("window.conf") else {
        return prefs;
    };
    let Ok(contents) = std::fs::read_to_string(path) else {
        return prefs;
    };
    for line in contents.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let Some((key, val)) = line.split_once('=') else {
            continue;
        };
        let val = val.trim();
        match key.trim() {
            "width" => {
                if let Ok(w) = val.parse::<i32>() {
                    if w >= 300 {
                        prefs.width = w;
                    }
                }
            }
            "height" => {
                if let Ok(h) = val.parse::<i32>() {
                    if h >= 240 {
                        prefs.height = h;
                    }
                }
            }
            "maximized" => match val {
                "true" => prefs.maximized = true,
                "false" => prefs.maximized = false,
                _ => {}
            },
            _ => {}
        }
    }
    prefs
}

fn save_window_prefs(prefs: &WindowPrefs) {
    let Some(path) = config_file_path("window.conf") else {
        return;
    };
    if let Some(parent) = path.parent() {
        if std::fs::create_dir_all(parent).is_err() {
            return;
        }
    }
    let content = format!(
        "width={}\nheight={}\nmaximized={}\n",
        prefs.width, prefs.height, prefs.maximized
    );
    let _ = std::fs::write(path, content);
}

fn default_display_name() -> String {
    std::env::var("USER")
        .ok()
        .or_else(|| std::env::var("USERNAME").ok())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "Brainstorm User".to_string())
}

fn load_display_name() -> String {
    let Some(path) = net_config_path() else {
        return default_display_name();
    };
    let Ok(contents) = std::fs::read_to_string(path) else {
        return default_display_name();
    };
    let trimmed = contents.trim();
    if trimmed.is_empty() {
        default_display_name()
    } else {
        trimmed.to_string()
    }
}

fn save_display_name(name: &str) {
    let Some(path) = net_config_path() else {
        return;
    };
    if let Some(parent) = path.parent() {
        if std::fs::create_dir_all(parent).is_err() {
            return;
        }
    }
    let _ = std::fs::write(path, name.trim());
}

fn parse_target_addr(input: &str) -> Result<std::net::SocketAddr, String> {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return Err("Bitte eine IP-Adresse eingeben".to_string());
    }
    if let Ok(addr) = trimmed.parse::<std::net::SocketAddr>() {
        return Ok(addr);
    }
    if let Ok(ip) = trimmed.parse::<std::net::IpAddr>() {
        return Ok(std::net::SocketAddr::new(ip, DEFAULT_TCP_PORT));
    }
    Err(format!("Ungültige Adresse: {trimmed}"))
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
    let hex_ui_css_provider = CssProvider::new();
    theme_css_provider.load_from_string(&theme_config.borrow().to_css());
    hex_ui_css_provider.load_from_string(HEX_UI_CSS);
    if let Some(display) = gdk::Display::default() {
        gtk4::style_context_add_provider_for_display(
            &display,
            &theme_css_provider,
            gtk4::STYLE_PROVIDER_PRIORITY_APPLICATION,
        );
        gtk4::style_context_add_provider_for_display(
            &display,
            &hex_ui_css_provider,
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

    let net_manager = Rc::new(NetManager::new(load_display_name()));
    let canvas_state = Rc::new(RefCell::new(initial_state));
    canvas_state
        .borrow_mut()
        .set_peer_id_prefix(net_manager.local_peer_id());
    let net_connected_state = Rc::new(Cell::new(false));
    let last_cursor_sent: Rc<Cell<Option<std::time::Instant>>> = Rc::new(Cell::new(None));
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
    let is_dirty: Rc<Cell<bool>> = Rc::new(Cell::new(false));
    let joined_remote_session: Rc<Cell<bool>> = Rc::new(Cell::new(false));
    let closing_confirmed: Rc<Cell<bool>> = Rc::new(Cell::new(false));
    let close_dialog_open: Rc<Cell<bool>> = Rc::new(Cell::new(false));
    let synced_asset_ids: Rc<RefCell<HashSet<u64>>> = Rc::new(RefCell::new(HashSet::new()));

    let wp = load_window_prefs();
    let window = ApplicationWindow::builder()
        .application(app)
        .title(DEFAULT_WINDOW_TITLE)
        .default_width(wp.width)
        .default_height(wp.height)
        .build();
    if wp.maximized {
        window.maximize();
    }
    window.add_css_class("brainstorm-window");
    update_window_title(&window, initial_path.as_deref(), false);

    let set_dirty: Rc<dyn Fn(bool)> = {
        let is_dirty = Rc::clone(&is_dirty);
        let current_file = Rc::clone(&current_file);
        let canvas_state = Rc::clone(&canvas_state);
        let window = window.clone();
        Rc::new(move |dirty: bool| {
            let file_ref = current_file.borrow();
            let effective_dirty = if dirty && file_ref.is_none() {
                let state = canvas_state.borrow();
                state.stroke_count() > 0 || !state.media_items().is_empty()
            } else {
                dirty
            };
            is_dirty.set(effective_dirty);
            update_window_title(&window, file_ref.as_deref(), effective_dirty);
        })
    };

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
    let active_hex_drawing_areas: Rc<RefCell<Vec<gtk4::DrawingArea>>> =
        Rc::new(RefCell::new(Vec::new()));
    let tile_drag_ctx = TileDragContext::new(canvas_overlay.clone());
    let is_fullscreen = Rc::new(Cell::new(false));
    let current_undo_tile: Rc<RefCell<Option<gtk4::Widget>>> = Rc::new(RefCell::new(None));
    let current_redo_tile: Rc<RefCell<Option<gtk4::Widget>>> = Rc::new(RefCell::new(None));
    let current_net_menu_btn: Rc<RefCell<Option<MenuButton>>> = Rc::new(RefCell::new(None));

    type RebuildCallback = Rc<dyn Fn()>;
    let rebuild_toolbars_cell: Rc<RefCell<Option<RebuildCallback>>> = Rc::new(RefCell::new(None));
    let rebuild_pending = Rc::new(Cell::new(false));
    let schedule_rebuild: Rc<dyn Fn()> = {
        let rebuild_toolbars_cell = Rc::clone(&rebuild_toolbars_cell);
        let rebuild_pending = Rc::clone(&rebuild_pending);
        Rc::new(move || {
            if rebuild_pending.replace(true) {
                return;
            }
            let cell = Rc::clone(&rebuild_toolbars_cell);
            let pending = Rc::clone(&rebuild_pending);
            glib::MainContext::default().invoke_local(move || {
                pending.set(false);
                let cb = cell.borrow().clone();
                if let Some(f) = cb {
                    f();
                }
            });
        })
    };

    let toggle_fullscreen = {
        let window = window.clone();
        let is_fullscreen = Rc::clone(&is_fullscreen);
        let schedule_rebuild = Rc::clone(&schedule_rebuild);
        Rc::new(move || {
            let next = !is_fullscreen.get();
            is_fullscreen.set(next);
            if next {
                window.fullscreen();
            } else {
                window.unfullscreen();
            }
            schedule_rebuild();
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

    let clear_all_textures: Rc<dyn Fn()> = {
        let gl_area = gl_area.clone();
        let gpu_state = Rc::clone(&gpu_state);
        let overview_gl_area_ref = Rc::clone(&overview_gl_area_ref);
        let overview_gpu_state = Rc::clone(&overview_gpu_state);
        Rc::new(move || {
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
        })
    };

    // Theme Popover builder (used by Theme MenuButton in modular floating toolbars)
    let build_theme_popover: Rc<dyn Fn() -> Popover> = {
        let window = window.clone();
        let theme_config = Rc::clone(&theme_config);
        let theme_css_provider = theme_css_provider.clone();
        let render_config = Rc::clone(&render_config);
        let queue_both = Rc::clone(&queue_both);
        let active_hex_drawing_areas = Rc::clone(&active_hex_drawing_areas);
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
                let active_hex_drawing_areas = Rc::clone(&active_hex_drawing_areas);
                btn.connect_clicked(move |_| {
                    let next = preset_fn();
                    *theme_config.borrow_mut() = next;
                    apply_theme_update(
                        &next,
                        &theme_css_provider,
                        &render_config,
                        &queue_both,
                        &active_hex_drawing_areas,
                    );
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
                let active_hex_drawing_areas = Rc::clone(&active_hex_drawing_areas);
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
                    let active_hex_drawing_areas = Rc::clone(&active_hex_drawing_areas);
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
                                    &active_hex_drawing_areas,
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
        let set_dirty = Rc::clone(&set_dirty);
        btn_10k.connect_clicked(move |_| {
            canvas_state
                .borrow_mut()
                .generate_stress_test_strokes(10_000);
            set_dirty(true);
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
        let set_dirty = Rc::clone(&set_dirty);
        btn_50k.connect_clicked(move |_| {
            canvas_state
                .borrow_mut()
                .generate_stress_test_strokes(50_000);
            set_dirty(true);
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
        let current_undo_tile = Rc::clone(&current_undo_tile);
        let current_redo_tile = Rc::clone(&current_redo_tile);
        let toolbar_edit_mode = Rc::clone(&toolbar_edit_mode);
        Rc::new(move || {
            let state = canvas_state.borrow();
            let editing = toolbar_edit_mode.get();
            if let Some(ref tile) = *current_undo_tile.borrow() {
                let enabled = editing || state.can_undo();
                tile.set_sensitive(enabled);
                tile.set_opacity(if enabled { 1.0 } else { 0.35 });
            }
            if let Some(ref tile) = *current_redo_tile.borrow() {
                let enabled = editing || state.can_redo();
                tile.set_sensitive(enabled);
                tile.set_opacity(if enabled { 1.0 } else { 0.35 });
            }
        })
    };

    // ==================== LAN Collaboration Popover & Banner ====================
    let net_popover = Popover::new();
    net_popover.add_css_class("theme-popover");
    let net_box = gtk4::Box::new(Orientation::Vertical, 8);
    net_box.set_width_request(300);
    net_box.set_margin_top(10);
    net_box.set_margin_bottom(10);
    net_box.set_margin_start(10);
    net_box.set_margin_end(10);

    let net_title = Label::new(None);
    net_title.set_markup("<b>Lokales Netzwerk (LAN)</b>");
    net_title.set_xalign(0.0);
    net_box.append(&net_title);

    let name_row = gtk4::Box::new(Orientation::Horizontal, 8);
    let name_lbl = Label::new(Some("Name:"));
    let name_entry = Entry::new();
    name_entry.set_text(&net_manager.display_name());
    name_entry.set_hexpand(true);
    {
        let net_manager = Rc::clone(&net_manager);
        name_entry.connect_changed(move |entry| {
            let txt = entry.text().to_string();
            net_manager.set_display_name(txt.clone());
            save_display_name(&txt);
        });
    }
    name_row.append(&name_lbl);
    name_row.append(&name_entry);
    net_box.append(&name_row);

    let addr_label = Label::new(Some(&format!(
        "Deine Adresse: {}",
        net_manager.local_addr_display()
    )));
    addr_label.set_xalign(0.0);
    addr_label.set_selectable(true);
    addr_label.set_wrap(true);
    net_box.append(&addr_label);

    let net_status_row = gtk4::Box::new(Orientation::Horizontal, 8);
    let net_status_label = Label::new(Some("Nicht verbunden"));
    net_status_label.set_xalign(0.0);
    net_status_label.set_hexpand(true);
    net_status_label.set_wrap(true);
    let disconnect_btn = Button::with_label("Trennen");
    disconnect_btn.set_visible(false);
    net_status_row.append(&net_status_label);
    net_status_row.append(&disconnect_btn);
    net_box.append(&net_status_row);

    let update_net_status_ui: Rc<dyn Fn()> = {
        let net_manager = Rc::clone(&net_manager);
        let net_status_label = net_status_label.clone();
        let disconnect_btn = disconnect_btn.clone();
        let net_connected_state = Rc::clone(&net_connected_state);
        let active_hex_drawing_areas = Rc::clone(&active_hex_drawing_areas);
        let synced_asset_ids = Rc::clone(&synced_asset_ids);
        Rc::new(move || {
            let peers = net_manager.connected_peer_names();
            if peers.is_empty() {
                net_status_label.set_text("Nicht verbunden");
                disconnect_btn.set_visible(false);
                net_connected_state.set(false);
                synced_asset_ids.borrow_mut().clear();
            } else {
                let names = peers
                    .iter()
                    .map(|(_, n)| n.as_str())
                    .collect::<Vec<_>>()
                    .join(", ");
                net_status_label.set_text(&format!("Verbunden ({}): {}", peers.len(), names));
                disconnect_btn.set_label(if peers.len() > 1 {
                    "Alle trennen"
                } else {
                    "Trennen"
                });
                disconnect_btn.set_visible(true);
                net_connected_state.set(true);
            }
            for da in active_hex_drawing_areas.borrow().iter() {
                da.queue_draw();
            }
        })
    };

    let clear_local_board_for_session: Rc<dyn Fn()> = {
        let canvas_state = Rc::clone(&canvas_state);
        let clear_all_textures = Rc::clone(&clear_all_textures);
        let pdf_worker = Rc::clone(&pdf_worker);
        let selected_media_id = Rc::clone(&selected_media_id);
        let transform_drag = Rc::clone(&transform_drag);
        let sync_history_buttons = Rc::clone(&sync_history_buttons);
        let queue_both = Rc::clone(&queue_both);
        Rc::new(move || {
            pdf_worker.clear_in_flight();
            selected_media_id.set(None);
            *transform_drag.borrow_mut() = None;
            canvas_state.borrow_mut().apply_remote_clear();
            clear_all_textures();
            sync_history_buttons();
            queue_both();
        })
    };

    net_box.append(&Separator::new(Orientation::Horizontal));

    let peers_title = Label::new(Some("Gefundene Nutzer im LAN"));
    peers_title.set_xalign(0.0);
    net_box.append(&peers_title);

    let peers_box = gtk4::Box::new(Orientation::Vertical, 4);
    net_box.append(&peers_box);

    net_box.append(&Separator::new(Orientation::Horizontal));

    let direct_title = Label::new(Some("Direkt verbinden (IP:Port)"));
    direct_title.set_xalign(0.0);
    net_box.append(&direct_title);

    let ip_entry = Entry::new();
    ip_entry.set_placeholder_text(Some("z. B. 192.168.1.25:47892"));
    net_box.append(&ip_entry);

    let direct_btn_row = gtk4::Box::new(Orientation::Horizontal, 6);
    direct_btn_row.set_homogeneous(true);
    for (btn_label, kind) in [
        ("Teilen", SessionRequestKind::ShareMine),
        ("Neu", SessionRequestKind::NewShared),
        ("Beitreten", SessionRequestKind::JoinTheirs),
    ] {
        let btn = Button::with_label(btn_label);
        btn.set_tooltip_text(Some(session_request_tooltip(kind)));
        let ip_entry = ip_entry.clone();
        let net_manager = Rc::clone(&net_manager);
        let status_label = status_label.clone();
        btn.connect_clicked(move |_| match parse_target_addr(&ip_entry.text()) {
            Ok(addr) => {
                net_manager.send_request(addr, kind);
                status_label.set_text(&format!("Anfrage gesendet an {addr}..."));
            }
            Err(err) => {
                status_label.set_text(&err);
            }
        });
        direct_btn_row.append(&btn);
    }
    net_box.append(&direct_btn_row);

    net_popover.set_child(Some(&net_box));

    let refresh_peers_ui: Rc<dyn Fn()> = {
        let peers_box = peers_box.clone();
        let net_manager = Rc::clone(&net_manager);
        let status_label = status_label.clone();
        Rc::new(move || {
            while let Some(child) = peers_box.first_child() {
                peers_box.remove(&child);
            }
            let peers = net_manager.discovered_peers();
            if peers.is_empty() {
                let empty_lbl = Label::new(Some("Suche nach anderen Brainstorm-Nutzern..."));
                empty_lbl.set_xalign(0.0);
                empty_lbl.set_wrap(true);
                peers_box.append(&empty_lbl);
                return;
            }
            for peer in peers {
                let row = gtk4::Box::new(Orientation::Horizontal, 4);
                let peer_lbl = Label::new(Some(&format!("{} ({})", peer.name, peer.tcp_addr.ip())));
                peer_lbl.set_xalign(0.0);
                peer_lbl.set_hexpand(true);
                peer_lbl.set_ellipsize(gtk4::pango::EllipsizeMode::End);
                row.append(&peer_lbl);

                for (btn_label, kind) in [
                    ("Teilen", SessionRequestKind::ShareMine),
                    ("Neu", SessionRequestKind::NewShared),
                    ("Beitreten", SessionRequestKind::JoinTheirs),
                ] {
                    let btn = Button::with_label(btn_label);
                    btn.set_tooltip_text(Some(session_request_tooltip(kind)));
                    let net_manager = Rc::clone(&net_manager);
                    let status_label = status_label.clone();
                    let tcp_addr = peer.tcp_addr;
                    let peer_name = peer.name.clone();
                    btn.connect_clicked(move |_| {
                        net_manager.send_request(tcp_addr, kind);
                        status_label.set_text(&format!("Anfrage gesendet an {peer_name}..."));
                    });
                    row.append(&btn);
                }
                peers_box.append(&row);
            }
        })
    };

    {
        let refresh_peers_ui = Rc::clone(&refresh_peers_ui);
        net_popover.connect_show(move |_| {
            refresh_peers_ui();
        });
    }

    let incoming_banner = gtk4::Box::new(Orientation::Horizontal, 8);
    incoming_banner.add_css_class("brainstorm-statusbar");
    incoming_banner.set_halign(gtk4::Align::Center);
    incoming_banner.set_valign(gtk4::Align::Start);
    incoming_banner.set_margin_top(12);
    incoming_banner.set_visible(false);

    let incoming_label = Label::new(None);
    let accept_btn = Button::with_label("Annehmen");
    let decline_btn = Button::with_label("Ablehnen");
    incoming_banner.append(&incoming_label);
    incoming_banner.append(&accept_btn);
    incoming_banner.append(&decline_btn);
    canvas_overlay.add_overlay(&incoming_banner);

    let pending_request_kind: Rc<Cell<Option<SessionRequestKind>>> = Rc::new(Cell::new(None));

    {
        let incoming_banner = incoming_banner.clone();
        let pending_request_kind = Rc::clone(&pending_request_kind);
        let canvas_state = Rc::clone(&canvas_state);
        let net_manager = Rc::clone(&net_manager);
        let clear_local_board_for_session = Rc::clone(&clear_local_board_for_session);
        let synced_asset_ids = Rc::clone(&synced_asset_ids);
        let set_dirty = Rc::clone(&set_dirty);
        accept_btn.connect_clicked(move |_| {
            incoming_banner.set_visible(false);
            let kind = pending_request_kind.take();
            match kind {
                Some(SessionRequestKind::JoinTheirs) => {
                    let snap = {
                        let state = canvas_state.borrow();
                        let mut synced = synced_asset_ids.borrow_mut();
                        synced.clear();
                        for asset in state.media_assets() {
                            synced.insert(asset.id);
                        }
                        BoardSnapshot::from_canvas(&state)
                    };
                    net_manager.respond_to_request(true, Some(snap));
                }
                Some(SessionRequestKind::NewShared) => {
                    clear_local_board_for_session();
                    set_dirty(false);
                    net_manager.respond_to_request(true, None);
                }
                Some(SessionRequestKind::ShareMine) | None => {
                    net_manager.respond_to_request(true, None);
                }
            }
        });
    }

    {
        let incoming_banner = incoming_banner.clone();
        let pending_request_kind = Rc::clone(&pending_request_kind);
        let net_manager = Rc::clone(&net_manager);
        decline_btn.connect_clicked(move |_| {
            incoming_banner.set_visible(false);
            pending_request_kind.set(None);
            net_manager.respond_to_request(false, None);
        });
    }

    let save_to_path_returning: Rc<dyn Fn(PathBuf) -> bool> = {
        let canvas_state = Rc::clone(&canvas_state);
        let current_file = Rc::clone(&current_file);
        let window = window.clone();
        let status_label = status_label.clone();
        let set_dirty = Rc::clone(&set_dirty);
        let joined_remote_session = Rc::clone(&joined_remote_session);
        Rc::new(move |path: PathBuf| {
            let state = canvas_state.borrow();
            let res = brainstorm_core::storage::save_board(&path, &state);
            let zoom = state.camera.zoom;
            let stroke_count = state.stroke_count();
            drop(state);

            match res {
                Ok(()) => {
                    *current_file.borrow_mut() = Some(path.clone());
                    joined_remote_session.set(false);
                    set_dirty(false);
                    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("Board");
                    status_label.set_text(&format!(
                        "Gespeichert: {name} | Zoom: {} | Strokes: {stroke_count}",
                        format_zoom(zoom)
                    ));
                    true
                }
                Err(err) => {
                    status_label.set_text(&format!("Fehler beim Speichern: {err}"));
                    let dialog = gtk4::AlertDialog::builder()
                        .message("Fehler beim Speichern")
                        .detail(&err)
                        .buttons(["OK"])
                        .default_button(0)
                        .modal(true)
                        .build();
                    dialog.show(Some(&window));
                    false
                }
            }
        })
    };

    type SaveDoneCallback = Box<dyn FnOnce()>;
    let perform_save_as_then: Rc<dyn Fn(Option<SaveDoneCallback>)> = {
        let current_file = Rc::clone(&current_file);
        let window = window.clone();
        let status_label = status_label.clone();
        let save_to_path_returning = Rc::clone(&save_to_path_returning);
        Rc::new(move |on_saved: Option<SaveDoneCallback>| {
            let current_path = current_file.borrow().clone();
            let dialog =
                build_brainstorm_file_dialog("Board speichern unter", current_path.as_deref());
            if let Some(ref existing) = current_path {
                dialog.set_initial_file(Some(&gio::File::for_path(existing)));
            } else {
                dialog.set_initial_name(Some("untitled.brainstorm"));
            }

            let status_label = status_label.clone();
            let save_to_path_returning = Rc::clone(&save_to_path_returning);
            let on_saved_cell = Rc::new(RefCell::new(on_saved));
            dialog.save(
                Some(&window),
                gio::Cancellable::NONE,
                move |res| match res {
                    Ok(file) => {
                        if let Some(path) = file.path() {
                            if save_to_path_returning(ensure_brainstorm_extension(path)) {
                                if let Some(cb) = on_saved_cell.borrow_mut().take() {
                                    cb();
                                }
                            }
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

    let perform_save_as = {
        let perform_save_as_then = Rc::clone(&perform_save_as_then);
        Rc::new(move || {
            perform_save_as_then(None);
        })
    };

    let perform_save = {
        let current_file = Rc::clone(&current_file);
        let save_to_path_returning = Rc::clone(&save_to_path_returning);
        let perform_save_as = Rc::clone(&perform_save_as);
        Rc::new(move || {
            let existing = current_file.borrow().clone();
            if let Some(path) = existing {
                let _ = save_to_path_returning(path);
            } else {
                perform_save_as();
            }
        })
    };

    let maybe_prompt_save_after_disconnect: Rc<dyn Fn()> = {
        let joined_remote_session = Rc::clone(&joined_remote_session);
        let canvas_state = Rc::clone(&canvas_state);
        let window = window.clone();
        let perform_save_as = Rc::clone(&perform_save_as);
        let set_dirty = Rc::clone(&set_dirty);
        Rc::new(move || {
            if !joined_remote_session.replace(false) {
                return;
            }
            let has_content = {
                let state = canvas_state.borrow();
                state.stroke_count() > 0 || !state.media_items().is_empty()
            };
            if !has_content {
                return;
            }
            let dialog = gtk4::AlertDialog::builder()
                .message("Session beendet – Board speichern?")
                .detail("Die Verbindung zur gemeinsamen Session wurde getrennt. Möchtest du das Board lokal speichern?")
                .buttons(["Verwerfen", "Speichern"])
                .cancel_button(0)
                .default_button(1)
                .modal(true)
                .build();
            let perform_save_as = Rc::clone(&perform_save_as);
            let set_dirty = Rc::clone(&set_dirty);
            dialog.choose(
                Some(&window),
                gio::Cancellable::NONE,
                move |res| match res {
                    Ok(1) => perform_save_as(),
                    Ok(0) => set_dirty(false),
                    _ => {}
                },
            );
        })
    };

    {
        let net_manager = Rc::clone(&net_manager);
        let gpu_state = Rc::clone(&gpu_state);
        let update_net_status_ui = Rc::clone(&update_net_status_ui);
        let schedule_rebuild = Rc::clone(&schedule_rebuild);
        let queue_both = Rc::clone(&queue_both);
        let status_label = status_label.clone();
        let maybe_prompt_save_after_disconnect = Rc::clone(&maybe_prompt_save_after_disconnect);
        disconnect_btn.connect_clicked(move |_| {
            if let Some(gpu) = gpu_state.borrow_mut().as_mut() {
                gpu.renderer.clear_remote_cursors();
            }
            net_manager.disconnect();
            update_net_status_ui();
            schedule_rebuild();
            status_label.set_text("LAN-Verbindung getrennt");
            queue_both();
            maybe_prompt_save_after_disconnect();
        });
    }

    let load_board_from_path = {
        let canvas_state = Rc::clone(&canvas_state);
        let current_file = Rc::clone(&current_file);
        let queue_both = Rc::clone(&queue_both);
        let sync_history_buttons = Rc::clone(&sync_history_buttons);
        let status_label = status_label.clone();
        let clear_all_textures = Rc::clone(&clear_all_textures);
        let net_manager = Rc::clone(&net_manager);
        let pdf_worker = Rc::clone(&pdf_worker);
        let selected_media_id = Rc::clone(&selected_media_id);
        let transform_drag = Rc::clone(&transform_drag);
        let set_dirty = Rc::clone(&set_dirty);
        Rc::new(
            move |path: &Path| match brainstorm_core::storage::load_board(path) {
                Ok(mut loaded) => {
                    pdf_worker.clear_in_flight();
                    selected_media_id.set(None);
                    *transform_drag.borrow_mut() = None;
                    loaded.set_peer_id_prefix(net_manager.local_peer_id());
                    let zoom = loaded.camera.zoom;
                    let stroke_count = loaded.stroke_count();
                    *canvas_state.borrow_mut() = loaded;
                    *current_file.borrow_mut() = Some(path.to_path_buf());
                    clear_all_textures();
                    set_dirty(false);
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
            let current_path = current_file.borrow().clone();
            let dialog = build_brainstorm_file_dialog("Board öffnen", current_path.as_deref());
            if let Some(ref existing) = current_path {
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
        let net_manager = Rc::clone(&net_manager);
        let set_dirty = Rc::clone(&set_dirty);
        let synced_asset_ids = Rc::clone(&synced_asset_ids);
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

                        let (net_asset, net_items) = {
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
                            let created_ids = state.add_media_items_with_undo(items);
                            if net_manager.is_connected() {
                                let asset = state.media_asset(asset_id).map(NetMediaAsset::from);
                                let net_items: Vec<NetMediaItem> = created_ids
                                    .iter()
                                    .filter_map(|&id| state.media_item(id).map(NetMediaItem::from))
                                    .collect();
                                (asset, net_items)
                            } else {
                                (None, Vec::new())
                            }
                        };
                        if net_manager.is_connected() {
                            if let Some(asset) = net_asset {
                                synced_asset_ids.borrow_mut().insert(asset.id);
                                net_manager.send_message(NetMessage::MediaAssetAdded(asset));
                            }
                            if !net_items.is_empty() {
                                net_manager.send_message(NetMessage::MediaItemsAdded(net_items));
                            }
                        }

                        set_dirty(true);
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

                            let (net_asset, net_items) = {
                                let mut state = canvas_state.borrow_mut();
                                let asset_id = state.add_media_asset(mime.to_string(), bytes);
                                let created_ids = state.add_media_items_with_undo(vec![(
                                    asset_id,
                                    MediaKind::Image,
                                    x,
                                    y,
                                    img_w,
                                    img_h,
                                )]);
                                if net_manager.is_connected() {
                                    let asset =
                                        state.media_asset(asset_id).map(NetMediaAsset::from);
                                    let net_items: Vec<NetMediaItem> = created_ids
                                        .iter()
                                        .filter_map(|&id| {
                                            state.media_item(id).map(NetMediaItem::from)
                                        })
                                        .collect();
                                    (asset, net_items)
                                } else {
                                    (None, Vec::new())
                                }
                            };
                            if net_manager.is_connected() {
                                if let Some(asset) = net_asset {
                                    synced_asset_ids.borrow_mut().insert(asset.id);
                                    net_manager.send_message(NetMessage::MediaAssetAdded(asset));
                                }
                                if !net_items.is_empty() {
                                    net_manager
                                        .send_message(NetMessage::MediaItemsAdded(net_items));
                                }
                            }

                            set_dirty(true);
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

    let apply_history_step: Rc<dyn Fn(bool)> = {
        let canvas_state = Rc::clone(&canvas_state);
        let queue_both = Rc::clone(&queue_both);
        let sync_history_buttons = Rc::clone(&sync_history_buttons);
        let status_label = status_label.clone();
        let selected_media_id = Rc::clone(&selected_media_id);
        let transform_drag = Rc::clone(&transform_drag);
        let net_manager = Rc::clone(&net_manager);
        let set_dirty = Rc::clone(&set_dirty);
        let synced_asset_ids = Rc::clone(&synced_asset_ids);
        Rc::new(move |is_redo: bool| {
            let mut state = canvas_state.borrow_mut();
            let delta = if is_redo {
                state.redo_with_delta()
            } else {
                state.undo_with_delta()
            };
            let Some(delta) = delta else {
                return;
            };
            if let Some(id) = selected_media_id.get() {
                if state.media_item(id).is_none() {
                    selected_media_id.set(None);
                }
            }
            *transform_drag.borrow_mut() = None;
            let zoom = state.camera.zoom;
            let stroke_count = state.stroke_count();
            let messages = if net_manager.is_connected() {
                build_delta_messages(&state, delta, &mut synced_asset_ids.borrow_mut())
            } else {
                Vec::new()
            };
            drop(state);
            set_dirty(true);
            for msg in messages {
                net_manager.send_message(msg);
            }
            sync_history_buttons();
            queue_both();
            let source_label = if is_redo { "Redo" } else { "Undo" };
            status_label.set_text(&format!(
                "Source: {source_label} | Pressure: 0.00 | Zoom: {} | Strokes: {}",
                format_zoom(zoom),
                stroke_count
            ));
        })
    };

    let perform_undo = {
        let apply_history_step = Rc::clone(&apply_history_step);
        Rc::new(move || apply_history_step(false))
    };

    let perform_redo = {
        let apply_history_step = Rc::clone(&apply_history_step);
        Rc::new(move || apply_history_step(true))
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
        let net_manager = Rc::clone(&net_manager);
        let set_dirty = Rc::clone(&set_dirty);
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
            let net_manager = Rc::clone(&net_manager);
            let set_dirty = Rc::clone(&set_dirty);
            dialog.choose(Some(&window), gio::Cancellable::NONE, move |res| {
                if matches!(res, Ok(1)) {
                    pdf_worker.clear_in_flight();
                    selected_media_id.set(None);
                    *transform_drag.borrow_mut() = None;
                    let mut state = canvas_state.borrow_mut();
                    let had_content = state.stroke_count() > 0 || !state.media_items().is_empty();
                    state.clear();
                    let zoom = state.camera.zoom;
                    let stroke_count = state.stroke_count();
                    drop(state);
                    if had_content {
                        set_dirty(true);
                    }
                    if net_manager.is_connected() {
                        net_manager.send_message(NetMessage::BoardCleared);
                    }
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

    let rebuild_toolbars: Rc<dyn Fn()> = {
        let canvas_overlay = canvas_overlay.clone();
        let toolbar_layout = Rc::clone(&toolbar_layout);
        let toolbar_edit_mode = Rc::clone(&toolbar_edit_mode);
        let active_toolbar_widgets = Rc::clone(&active_toolbar_widgets);
        let active_toolbar_entries = Rc::clone(&active_toolbar_entries);
        let active_hex_drawing_areas = Rc::clone(&active_hex_drawing_areas);
        let tile_drag_ctx = tile_drag_ctx.clone();
        let theme_config = Rc::clone(&theme_config);
        let schedule_rebuild = Rc::clone(&schedule_rebuild);
        let window = window.clone();
        let canvas_state = Rc::clone(&canvas_state);
        let active_tool = Rc::clone(&active_tool);
        let active_color = Rc::clone(&active_color);
        let pen_screen_width = Rc::clone(&pen_screen_width);
        let selected_media_id = Rc::clone(&selected_media_id);
        let transform_drag = Rc::clone(&transform_drag);
        let queue_both = Rc::clone(&queue_both);
        let is_fullscreen = Rc::clone(&is_fullscreen);
        let toggle_fullscreen = Rc::clone(&toggle_fullscreen);
        let current_undo_tile = Rc::clone(&current_undo_tile);
        let current_redo_tile = Rc::clone(&current_redo_tile);
        let perform_undo = Rc::clone(&perform_undo);
        let perform_redo = Rc::clone(&perform_redo);
        let perform_reset_view = Rc::clone(&perform_reset_view);
        let perform_clear = Rc::clone(&perform_clear);
        let perform_open = Rc::clone(&perform_open);
        let perform_save = Rc::clone(&perform_save);
        let build_theme_popover = Rc::clone(&build_theme_popover);
        let net_popover = net_popover.clone();
        let current_net_menu_btn = Rc::clone(&current_net_menu_btn);
        let net_connected_state = Rc::clone(&net_connected_state);
        let debug_panel = debug_panel.clone();

        Rc::new(move || {
            tile_drag_ctx.clear();
            if let Some(old_btn) = current_net_menu_btn.borrow_mut().take() {
                old_btn.set_popover(None::<&Popover>);
            }
            for old_widget in active_toolbar_widgets.borrow_mut().drain(..) {
                canvas_overlay.remove_overlay(&old_widget);
            }
            active_toolbar_entries.borrow_mut().clear();
            active_hex_drawing_areas.borrow_mut().clear();
            *current_undo_tile.borrow_mut() = None;
            *current_redo_tile.borrow_mut() = None;

            let editing = toolbar_edit_mode.get();
            let layout_snapshot = toolbar_layout.borrow().clone();

            for tb in &layout_snapshot.toolbars {
                if tb.cells.is_empty() {
                    continue;
                }

                let fixed = gtk4::Fixed::new();
                fixed.add_css_class("floating-toolbar");
                fixed.set_halign(gtk4::Align::Start);
                fixed.set_valign(gtk4::Align::Start);
                fixed.set_margin_start(tb.x.max(0));
                fixed.set_margin_top(tb.y.max(0));

                let (tile_w, tile_h) = if tb.vertical {
                    (HEX_H as i32, HEX_W as i32)
                } else {
                    (HEX_W as i32, HEX_H as i32)
                };

                let handle_coord = drag_handle_slot(tb);
                let ghost_slots = if editing {
                    ToolbarLayout::free_neighbor_slots(tb)
                } else {
                    Vec::new()
                };

                let mut all_coords = Vec::with_capacity(1 + tb.cells.len() + ghost_slots.len());
                all_coords.push(handle_coord);
                all_coords.extend(tb.cells.iter().map(|c| c.coord));
                all_coords.extend(ghost_slots.iter().copied());

                let render_min_col = all_coords.iter().map(|c| c.col).min().unwrap_or(0);
                let render_min_row = all_coords.iter().map(|c| c.row).min().unwrap_or(0) & !1;

                // Drag handle tile (⋮⋮)
                let (drag_handle, _, _) = build_hex_tile(
                    tb.vertical,
                    HexTileStyle {
                        color_fill: None,
                        is_active: false,
                        is_ghost: false,
                        live_active: None,
                        vector_icon: None,
                    },
                    HexForeground::Label("⋮⋮".to_string()),
                    Some("Ziehen zum Verschieben · Doppelklick: Ausrichtung · Rechtsklick: Edit-Modus"),
                    &theme_config,
                    &active_hex_drawing_areas,
                );
                drag_handle.set_cursor_from_name(Some("grab"));
                drag_handle.set_opacity(0.8);
                let (hx, hy) =
                    cell_pixel_pos(handle_coord, render_min_col, render_min_row, tb.vertical);
                fixed.put(&drag_handle, hx, hy);

                {
                    #[derive(Clone, Copy)]
                    struct ToolbarDragOrigin {
                        start_mx: i32,
                        start_my: i32,
                        start_ox: f64,
                        start_oy: f64,
                    }

                    let bar_drag = GestureDrag::new();
                    bar_drag.set_button(1);
                    let drag_origin: Rc<Cell<Option<ToolbarDragOrigin>>> = Rc::new(Cell::new(None));
                    let tb_id = tb.id;

                    {
                        let drag_handle_w = drag_handle.clone();
                        let fixed_w = fixed.clone();
                        let overlay_w = canvas_overlay.clone();
                        let drag_origin = Rc::clone(&drag_origin);
                        bar_drag.connect_drag_begin(move |gesture, x, y| {
                            gesture.set_state(gtk4::EventSequenceState::Claimed);
                            let pt = gtk4::graphene::Point::new(x as f32, y as f32);
                            if let Some(p) = drag_handle_w.compute_point(&overlay_w, &pt) {
                                drag_origin.set(Some(ToolbarDragOrigin {
                                    start_mx: fixed_w.margin_start(),
                                    start_my: fixed_w.margin_top(),
                                    start_ox: p.x() as f64,
                                    start_oy: p.y() as f64,
                                }));
                            }
                        });
                    }
                    {
                        let drag_handle_w = drag_handle.clone();
                        let fixed_w = fixed.clone();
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
                                let max_x = (overlay_w.width() - fixed_w.width()).max(0);
                                let max_y = (overlay_w.height() - fixed_w.height()).max(0);
                                let nx = (origin.start_mx as f64 + (p.x() as f64 - origin.start_ox))
                                    .round() as i32;
                                let ny = (origin.start_my as f64 + (p.y() as f64 - origin.start_oy))
                                    .round() as i32;
                                fixed_w.set_margin_start(nx.clamp(0, max_x));
                                fixed_w.set_margin_top(ny.clamp(0, max_y));
                            }
                        });
                    }
                    {
                        let drag_origin = Rc::clone(&drag_origin);
                        let fixed_w = fixed.clone();
                        let overlay_w = canvas_overlay.clone();
                        let toolbar_layout = Rc::clone(&toolbar_layout);
                        let toolbar_edit_mode = Rc::clone(&toolbar_edit_mode);
                        let active_toolbar_entries = Rc::clone(&active_toolbar_entries);
                        let schedule_rebuild = Rc::clone(&schedule_rebuild);
                        bar_drag.connect_drag_end(move |_gesture, _ox, _oy| {
                            if drag_origin.get().is_some() {
                                let nx = fixed_w.margin_start();
                                let ny = fixed_w.margin_top();
                                drag_origin.set(None);

                                if toolbar_edit_mode.get() {
                                    if let Some(src_bounds) = fixed_w.compute_bounds(&overlay_w) {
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
                    fixed.add_controller(right_click);
                }

                // Real hexagon tiles
                for &cell in &tb.cells {
                    let item = cell.item;
                    let color_fill = item.stroke_color();
                    let is_active = match item {
                        ToolItemId::Pen => active_tool.get() == ActiveTool::Pen,
                        ToolItemId::Eraser => active_tool.get() == ActiveTool::Eraser,
                        ToolItemId::Select => active_tool.get() == ActiveTool::Select,
                        ToolItemId::SizeSmall => {
                            (pen_screen_width.get() - WIDTH_DEFS[0].1).abs() < f64::EPSILON
                        }
                        ToolItemId::SizeMedium => {
                            (pen_screen_width.get() - WIDTH_DEFS[1].1).abs() < f64::EPSILON
                        }
                        ToolItemId::SizeLarge => {
                            (pen_screen_width.get() - WIDTH_DEFS[2].1).abs() < f64::EPSILON
                        }
                        ToolItemId::Debug => debug_panel.is_visible(),
                        _ => color_fill.is_some_and(|c| colors_match(c, active_color.get())),
                    };

                    let menu_popover = if !editing {
                        match item {
                            ToolItemId::Theme => Some(build_theme_popover()),
                            ToolItemId::Network => Some(net_popover.clone()),
                            _ => None,
                        }
                    } else {
                        None
                    };
                    let foreground =
                        if editing && matches!(item, ToolItemId::Theme | ToolItemId::Network) {
                            HexForeground::None
                        } else {
                            item_foreground(item, menu_popover)
                        };
                    let live_active = if item == ToolItemId::Network {
                        Some(Rc::clone(&net_connected_state))
                    } else {
                        None
                    };

                    let tip = item_tooltip(item);
                    let (tile, _, menu_btn_opt) = build_hex_tile(
                        tb.vertical,
                        HexTileStyle {
                            color_fill,
                            is_active,
                            is_ghost: false,
                            live_active,
                            vector_icon: item_vector_icon(item, is_fullscreen.get()),
                        },
                        foreground,
                        Some(&tip),
                        &theme_config,
                        &active_hex_drawing_areas,
                    );

                    match item {
                        ToolItemId::Undo => {
                            let enabled = editing || canvas_state.borrow().can_undo();
                            tile.set_sensitive(enabled);
                            tile.set_opacity(if enabled { 1.0 } else { 0.35 });
                            *current_undo_tile.borrow_mut() = Some(tile.clone().upcast());
                        }
                        ToolItemId::Redo => {
                            let enabled = editing || canvas_state.borrow().can_redo();
                            tile.set_sensitive(enabled);
                            tile.set_opacity(if enabled { 1.0 } else { 0.35 });
                            *current_redo_tile.borrow_mut() = Some(tile.clone().upcast());
                        }
                        ToolItemId::Network if !editing => {
                            *current_net_menu_btn.borrow_mut() = menu_btn_opt;
                        }
                        _ => {}
                    }

                    let tile_widget: gtk4::Widget = tile.clone().upcast();

                    if editing {
                        attach_tile_drag_source(&tile_drag_ctx, &tile_widget, item, tile_w, tile_h);

                        let toolbar_layout = Rc::clone(&toolbar_layout);
                        let schedule_rebuild = Rc::clone(&schedule_rebuild);
                        let tb_id = tb.id;
                        let target_coord = cell.coord;
                        attach_tile_drop_target(&tile_drag_ctx, &tile_widget, move |src_item| {
                            toolbar_layout.borrow_mut().place_item_at(
                                src_item,
                                tb_id,
                                target_coord,
                            );
                            toolbar_layout.borrow().save();
                            schedule_rebuild();
                        });
                    } else if !matches!(item, ToolItemId::Theme | ToolItemId::Network) {
                        let click = GestureClick::new();
                        click.set_button(1);
                        click.connect_pressed(|gesture, _n_press, _x, _y| {
                            gesture.set_state(gtk4::EventSequenceState::Claimed);
                        });

                        let toolbar_edit_mode = Rc::clone(&toolbar_edit_mode);
                        let toolbar_layout = Rc::clone(&toolbar_layout);
                        let schedule_rebuild = Rc::clone(&schedule_rebuild);
                        let active_tool = Rc::clone(&active_tool);
                        let active_color = Rc::clone(&active_color);
                        let pen_screen_width = Rc::clone(&pen_screen_width);
                        let selected_media_id = Rc::clone(&selected_media_id);
                        let transform_drag = Rc::clone(&transform_drag);
                        let queue_both = Rc::clone(&queue_both);
                        let window = window.clone();
                        let toggle_fullscreen = Rc::clone(&toggle_fullscreen);
                        let perform_undo = Rc::clone(&perform_undo);
                        let perform_redo = Rc::clone(&perform_redo);
                        let perform_reset_view = Rc::clone(&perform_reset_view);
                        let perform_clear = Rc::clone(&perform_clear);
                        let perform_open = Rc::clone(&perform_open);
                        let perform_save = Rc::clone(&perform_save);
                        let debug_panel = debug_panel.clone();
                        let tb_id = tb.id;

                        click.connect_released(move |_gesture, _n_press, x, y| {
                            if toolbar_edit_mode.get() {
                                return;
                            }
                            if x < 0.0 || y < 0.0 || x > tile_w as f64 || y > tile_h as f64 {
                                return;
                            }

                            if let Some(color) = item.stroke_color() {
                                active_color.set(color);
                                if active_tool.get() != ActiveTool::Pen {
                                    active_tool.set(ActiveTool::Pen);
                                    if selected_media_id.get().is_some() {
                                        selected_media_id.set(None);
                                        *transform_drag.borrow_mut() = None;
                                        queue_both();
                                    }
                                }
                                schedule_rebuild();
                                return;
                            }

                            match item {
                                ToolItemId::Pen => {
                                    active_tool.set(ActiveTool::Pen);
                                    if selected_media_id.get().is_some() {
                                        selected_media_id.set(None);
                                        *transform_drag.borrow_mut() = None;
                                        queue_both();
                                    }
                                    schedule_rebuild();
                                }
                                ToolItemId::Eraser => {
                                    active_tool.set(ActiveTool::Eraser);
                                    if selected_media_id.get().is_some() {
                                        selected_media_id.set(None);
                                        *transform_drag.borrow_mut() = None;
                                        queue_both();
                                    }
                                    schedule_rebuild();
                                }
                                ToolItemId::Select => {
                                    active_tool.set(ActiveTool::Select);
                                    schedule_rebuild();
                                }
                                ToolItemId::ColorAdd => {
                                    let cur = active_color.get();
                                    let initial_rgba = rgba_from_rgb([cur.r, cur.g, cur.b]);
                                    let dialog = gtk4::ColorDialog::builder()
                                        .title("Neue eigene Farbe")
                                        .with_alpha(false)
                                        .modal(true)
                                        .build();

                                    let toolbar_layout = Rc::clone(&toolbar_layout);
                                    let active_color = Rc::clone(&active_color);
                                    let active_tool = Rc::clone(&active_tool);
                                    let selected_media_id = Rc::clone(&selected_media_id);
                                    let transform_drag = Rc::clone(&transform_drag);
                                    let queue_both = Rc::clone(&queue_both);
                                    let schedule_rebuild = Rc::clone(&schedule_rebuild);
                                    dialog.choose_rgba(
                                        Some(&window),
                                        Some(&initial_rgba),
                                        gio::Cancellable::NONE,
                                        move |res| {
                                            if let Ok(rgba) = res {
                                                let r = (rgba.red().clamp(0.0, 1.0) * 255.0).round()
                                                    as u32;
                                                let g = (rgba.green().clamp(0.0, 1.0) * 255.0)
                                                    .round()
                                                    as u32;
                                                let b = (rgba.blue().clamp(0.0, 1.0) * 255.0)
                                                    .round()
                                                    as u32;
                                                let rgb = (r << 16) | (g << 8) | b;
                                                let new_item = toolbar_layout
                                                    .borrow_mut()
                                                    .add_custom_color(rgb, tb_id);
                                                toolbar_layout.borrow().save();
                                                if let Some(sc) = new_item.stroke_color() {
                                                    active_color.set(sc);
                                                }
                                                if active_tool.get() != ActiveTool::Pen {
                                                    active_tool.set(ActiveTool::Pen);
                                                    if selected_media_id.get().is_some() {
                                                        selected_media_id.set(None);
                                                        *transform_drag.borrow_mut() = None;
                                                        queue_both();
                                                    }
                                                }
                                                schedule_rebuild();
                                            }
                                        },
                                    );
                                }
                                ToolItemId::SizeSmall => {
                                    pen_screen_width.set(WIDTH_DEFS[0].1);
                                    schedule_rebuild();
                                }
                                ToolItemId::SizeMedium => {
                                    pen_screen_width.set(WIDTH_DEFS[1].1);
                                    schedule_rebuild();
                                }
                                ToolItemId::SizeLarge => {
                                    pen_screen_width.set(WIDTH_DEFS[2].1);
                                    schedule_rebuild();
                                }
                                ToolItemId::Undo => perform_undo(),
                                ToolItemId::Redo => perform_redo(),
                                ToolItemId::ResetView => perform_reset_view(),
                                ToolItemId::Clear => perform_clear(),
                                ToolItemId::Open => perform_open(),
                                ToolItemId::Save => perform_save(),
                                ToolItemId::Fullscreen => toggle_fullscreen(),
                                ToolItemId::Debug => {
                                    debug_panel.set_visible(!debug_panel.is_visible());
                                    schedule_rebuild();
                                }
                                _ => {}
                            }
                        });
                        tile.add_controller(click);
                    }

                    let (px, py) =
                        cell_pixel_pos(cell.coord, render_min_col, render_min_row, tb.vertical);
                    fixed.put(&tile, px, py);
                }

                // Ghost drop slots in Edit Mode
                for ghost_coord in ghost_slots {
                    let (ghost_tile, _, _) = build_hex_tile(
                        tb.vertical,
                        HexTileStyle {
                            color_fill: None,
                            is_active: false,
                            is_ghost: true,
                            live_active: None,
                            vector_icon: None,
                        },
                        HexForeground::None,
                        Some("Tile hier ablegen"),
                        &theme_config,
                        &active_hex_drawing_areas,
                    );
                    let ghost_widget: gtk4::Widget = ghost_tile.clone().upcast();
                    let toolbar_layout = Rc::clone(&toolbar_layout);
                    let schedule_rebuild = Rc::clone(&schedule_rebuild);
                    let tb_id = tb.id;
                    attach_tile_drop_target(&tile_drag_ctx, &ghost_widget, move |src_item| {
                        toolbar_layout
                            .borrow_mut()
                            .place_item_at(src_item, tb_id, ghost_coord);
                        toolbar_layout.borrow().save();
                        schedule_rebuild();
                    });
                    let (gx, gy) =
                        cell_pixel_pos(ghost_coord, render_min_col, render_min_row, tb.vertical);
                    fixed.put(&ghost_tile, gx, gy);
                }

                let bar_widget: gtk4::Widget = fixed.upcast();
                canvas_overlay.add_overlay(&bar_widget);
                active_toolbar_entries
                    .borrow_mut()
                    .push((tb.id, bar_widget.clone()));
                active_toolbar_widgets.borrow_mut().push(bar_widget);
            }

            if editing {
                let banner = gtk4::Fixed::new();
                banner.add_css_class("floating-toolbar-banner");
                banner.set_halign(gtk4::Align::Center);
                banner.set_valign(gtk4::Align::Start);
                banner.set_margin_top(12);

                // Row 0 (col = 0..4): Action hexagon tiles (+, conceal, reset, done)
                let (new_tb_tile, _, _) = build_hex_tile(
                    false,
                    HexTileStyle {
                        color_fill: None,
                        is_active: false,
                        is_ghost: false,
                        live_active: None,
                        vector_icon: None,
                    },
                    HexForeground::Icon("list-add-symbolic".to_string()),
                    Some("Tile hierher ziehen für eine neue Toolbar"),
                    &theme_config,
                    &active_hex_drawing_areas,
                );
                {
                    let toolbar_layout = Rc::clone(&toolbar_layout);
                    let schedule_rebuild = Rc::clone(&schedule_rebuild);
                    let tile_w: gtk4::Widget = new_tb_tile.clone().upcast();
                    attach_tile_drop_target(&tile_drag_ctx, &tile_w, move |src_item| {
                        toolbar_layout
                            .borrow_mut()
                            .split_item_to_new_toolbar(src_item, 200, 140);
                        toolbar_layout.borrow().save();
                        schedule_rebuild();
                    });
                }
                let (p0x, p0y) = cell_pixel_pos(HexCoord::new(0, 0), 0, 0, false);
                banner.put(&new_tb_tile, p0x, p0y);

                let (hide_tile, _, _) = build_hex_tile(
                    false,
                    HexTileStyle {
                        color_fill: None,
                        is_active: false,
                        is_ghost: false,
                        live_active: None,
                        vector_icon: Some(CustomVectorIcon::EyeClosed),
                    },
                    HexForeground::None,
                    Some("Tile hierher ziehen zum Verstecken"),
                    &theme_config,
                    &active_hex_drawing_areas,
                );
                {
                    let toolbar_layout = Rc::clone(&toolbar_layout);
                    let schedule_rebuild = Rc::clone(&schedule_rebuild);
                    let tile_w: gtk4::Widget = hide_tile.clone().upcast();
                    attach_tile_drop_target(&tile_drag_ctx, &tile_w, move |src_item| {
                        toolbar_layout.borrow_mut().hide_item(src_item);
                        toolbar_layout.borrow().save();
                        schedule_rebuild();
                    });
                }
                let (p1x, p1y) = cell_pixel_pos(HexCoord::new(1, 0), 0, 0, false);
                banner.put(&hide_tile, p1x, p1y);

                let (reset_tile, _, _) = build_hex_tile(
                    false,
                    HexTileStyle {
                        color_fill: None,
                        is_active: false,
                        is_ghost: false,
                        live_active: None,
                        vector_icon: None,
                    },
                    HexForeground::Icon("edit-undo-symbolic".to_string()),
                    Some("Standard-Toolbar-Layout wiederherstellen"),
                    &theme_config,
                    &active_hex_drawing_areas,
                );
                {
                    let toolbar_layout = Rc::clone(&toolbar_layout);
                    let schedule_rebuild = Rc::clone(&schedule_rebuild);
                    attach_hex_click(&reset_tile, HEX_W, HEX_H, move || {
                        *toolbar_layout.borrow_mut() = ToolbarLayout::default();
                        toolbar_layout.borrow().save();
                        schedule_rebuild();
                    });
                }
                let (p2x, p2y) = cell_pixel_pos(HexCoord::new(2, 0), 0, 0, false);
                banner.put(&reset_tile, p2x, p2y);

                let (done_tile, _, _) = build_hex_tile(
                    false,
                    HexTileStyle {
                        color_fill: None,
                        is_active: false,
                        is_ghost: false,
                        live_active: None,
                        vector_icon: None,
                    },
                    HexForeground::Icon("object-select-symbolic".to_string()),
                    Some("Toolbar-Edit-Modus beenden (Esc)"),
                    &theme_config,
                    &active_hex_drawing_areas,
                );
                {
                    let toolbar_edit_mode = Rc::clone(&toolbar_edit_mode);
                    let schedule_rebuild = Rc::clone(&schedule_rebuild);
                    attach_hex_click(&done_tile, HEX_W, HEX_H, move || {
                        toolbar_edit_mode.set(false);
                        schedule_rebuild();
                    });
                }
                let (p3x, p3y) = cell_pixel_pos(HexCoord::new(3, 0), 0, 0, false);
                banner.put(&done_tile, p3x, p3y);

                // Row 1: Hidden items tray interlocked below row 0, always followed by blue dashed ghost drop slots
                let hidden_count = layout_snapshot.hidden_items.len();
                for (idx, &hidden_item) in layout_snapshot.hidden_items.iter().enumerate() {
                    let color_fill = hidden_item.stroke_color();
                    let foreground =
                        if matches!(hidden_item, ToolItemId::Theme | ToolItemId::Network) {
                            HexForeground::None
                        } else {
                            item_foreground(hidden_item, None)
                        };
                    let (hidden_tile, _, _) = build_hex_tile(
                        false,
                        HexTileStyle {
                            color_fill,
                            is_active: false,
                            is_ghost: false,
                            live_active: None,
                            vector_icon: item_vector_icon(hidden_item, is_fullscreen.get()),
                        },
                        foreground,
                        Some("Ziehen, um diese Tile wieder in eine Toolbar zu legen"),
                        &theme_config,
                        &active_hex_drawing_areas,
                    );
                    hidden_tile.add_css_class("hidden-tray");
                    let hidden_w: gtk4::Widget = hidden_tile.clone().upcast();
                    attach_tile_drag_source(
                        &tile_drag_ctx,
                        &hidden_w,
                        hidden_item,
                        HEX_W as i32,
                        HEX_H as i32,
                    );
                    {
                        let toolbar_layout = Rc::clone(&toolbar_layout);
                        let schedule_rebuild = Rc::clone(&schedule_rebuild);
                        attach_tile_drop_target(&tile_drag_ctx, &hidden_w, move |src_item| {
                            toolbar_layout.borrow_mut().hide_item(src_item);
                            toolbar_layout.borrow().save();
                            schedule_rebuild();
                        });
                    }
                    let (hx, hy) = cell_pixel_pos(HexCoord::new(idx as i32, 1), 0, 0, false);
                    banner.put(&hidden_tile, hx, hy);
                }

                // Always show blue dashed ghost drop slots in row 1 so users can dock tiles to hide them
                let total_row1_slots = (hidden_count + 1).max(3);
                for slot_idx in hidden_count..total_row1_slots {
                    let slot_icon = if hidden_count == 0 && slot_idx == 0 {
                        Some(CustomVectorIcon::EyeClosed)
                    } else {
                        None
                    };
                    let (ghost_tile, _, _) = build_hex_tile(
                        false,
                        HexTileStyle {
                            color_fill: None,
                            is_active: false,
                            is_ghost: true,
                            live_active: None,
                            vector_icon: slot_icon,
                        },
                        HexForeground::None,
                        Some("Tile hierher ziehen zum Verstecken"),
                        &theme_config,
                        &active_hex_drawing_areas,
                    );
                    let toolbar_layout = Rc::clone(&toolbar_layout);
                    let schedule_rebuild = Rc::clone(&schedule_rebuild);
                    let ghost_w: gtk4::Widget = ghost_tile.clone().upcast();
                    attach_tile_drop_target(&tile_drag_ctx, &ghost_w, move |src_item| {
                        toolbar_layout.borrow_mut().hide_item(src_item);
                        toolbar_layout.borrow().save();
                        schedule_rebuild();
                    });
                    let (gx, gy) = cell_pixel_pos(HexCoord::new(slot_idx as i32, 1), 0, 0, false);
                    banner.put(&ghost_tile, gx, gy);
                }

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
        let net_manager = Rc::clone(&net_manager);
        let set_dirty = Rc::clone(&set_dirty);
        Rc::new(move || {
            let Some(drag_state) = transform_drag.borrow_mut().take() else {
                return;
            };
            let mut state = canvas_state.borrow_mut();
            if let Some(after) = state.media_item(drag_state.item_id).cloned() {
                if after != drag_state.before {
                    let net_item = if net_manager.is_connected() {
                        Some(NetMediaItem::from(&after))
                    } else {
                        None
                    };
                    state.record_media_transform_undo(drag_state.before, after);
                    drop(state);
                    set_dirty(true);
                    if let Some(item) = net_item {
                        net_manager.send_message(NetMessage::MediaTransformed(item));
                    }
                    sync_history_buttons();
                }
            }
            queue_both();
        })
    };

    let maybe_send_cursor_move = {
        let net_manager = Rc::clone(&net_manager);
        let canvas_state = Rc::clone(&canvas_state);
        let gl_area = gl_area.clone();
        let active_color = Rc::clone(&active_color);
        let last_cursor_sent = Rc::clone(&last_cursor_sent);
        Rc::new(move |x: f64, y: f64| {
            if !net_manager.is_connected() {
                return;
            }
            let now = std::time::Instant::now();
            let should_send = match last_cursor_sent.get() {
                Some(prev) => now.duration_since(prev) >= std::time::Duration::from_millis(60),
                None => true,
            };
            if !should_send {
                return;
            }
            let vw = gl_area.width() as f64;
            let vh = gl_area.height() as f64;
            if vw <= 0.0 || vh <= 0.0 {
                return;
            }
            last_cursor_sent.set(Some(now));
            let world_pt = canvas_state.borrow().camera.screen_to_world(x, y, vw, vh);
            let c = active_color.get();
            net_manager.send_message(NetMessage::CursorMove {
                peer_id: net_manager.local_peer_id(),
                x: world_pt.x,
                y: world_pt.y,
                color: [c.r, c.g, c.b],
            });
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
        let maybe_send_cursor_move = Rc::clone(&maybe_send_cursor_move);

        stylus.connect_motion(move |gesture, x, y| {
            if stylus_ignoring_stroke.get() {
                return;
            }
            maybe_send_cursor_move(x, y);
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
        let net_manager = Rc::clone(&net_manager);
        let set_dirty = Rc::clone(&set_dirty);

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
                let ids = canvas_state.borrow_mut().end_erase_returning();
                if !ids.is_empty() {
                    set_dirty(true);
                    if net_manager.is_connected() {
                        net_manager.send_message(NetMessage::StrokesRemoved(ids));
                    }
                }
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
                let added_stroke = {
                    let mut c = canvas_state.borrow_mut();
                    c.append_point(world_pt, pressure);
                    c.end_stroke_returning()
                };
                if let Some(stroke) = added_stroke {
                    set_dirty(true);
                    if net_manager.is_connected() {
                        net_manager.send_message(NetMessage::StrokeAdded(NetStroke::from(&stroke)));
                    }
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
        let net_manager = Rc::clone(&net_manager);
        let set_dirty = Rc::clone(&set_dirty);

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
                    let ids = canvas_state.borrow_mut().end_erase_returning();
                    if !ids.is_empty() {
                        set_dirty(true);
                        if net_manager.is_connected() {
                            net_manager.send_message(NetMessage::StrokesRemoved(ids));
                        }
                    }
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

                    let added_stroke = {
                        let mut c = canvas_state.borrow_mut();
                        c.append_point(world_pt, 0.5);
                        c.end_stroke_returning()
                    };
                    if let Some(stroke) = added_stroke {
                        set_dirty(true);
                        if net_manager.is_connected() {
                            net_manager
                                .send_message(NetMessage::StrokeAdded(NetStroke::from(&stroke)));
                        }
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

    // Drag & Drop onto empty canvas in Edit Mode deletes color tiles
    {
        let toolbar_edit_mode = Rc::clone(&toolbar_edit_mode);
        let toolbar_layout = Rc::clone(&toolbar_layout);
        let schedule_rebuild = Rc::clone(&schedule_rebuild);
        let status_label = status_label.clone();
        tile_drag_ctx.set_on_drop_empty(move |src_item| {
            if !toolbar_edit_mode.get() || src_item.stroke_color().is_none() {
                return;
            }
            if toolbar_layout.borrow_mut().delete_color_item(src_item) {
                toolbar_layout.borrow().save();
                schedule_rebuild();
                status_label.set_text("Farbe entfernt");
            }
        });
    }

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
        let maybe_send_cursor_move = Rc::clone(&maybe_send_cursor_move);
        let stylus_active = Rc::clone(&stylus_active);

        motion.connect_motion(move |controller, x, y| {
            last_cursor.set((x, y));
            if !stylus_active.get() {
                maybe_send_cursor_move(x, y);
            }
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
        let toolbar_edit_mode = Rc::clone(&toolbar_edit_mode);
        let schedule_rebuild = Rc::clone(&schedule_rebuild);
        let toggle_fullscreen = Rc::clone(&toggle_fullscreen);
        let canvas_state = Rc::clone(&canvas_state);
        let selected_media_id = Rc::clone(&selected_media_id);
        let transform_drag = Rc::clone(&transform_drag);
        let sync_history_buttons = Rc::clone(&sync_history_buttons);
        let queue_both = Rc::clone(&queue_both);
        let status_label = status_label.clone();
        let net_manager = Rc::clone(&net_manager);
        let set_dirty = Rc::clone(&set_dirty);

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
                schedule_rebuild();
                glib::Propagation::Stop
            } else if keyval == gdk::Key::e || keyval == gdk::Key::E {
                active_tool.set(ActiveTool::Eraser);
                if selected_media_id.get().is_some() {
                    selected_media_id.set(None);
                    *transform_drag.borrow_mut() = None;
                    queue_both();
                }
                schedule_rebuild();
                glib::Propagation::Stop
            } else if keyval == gdk::Key::v || keyval == gdk::Key::V {
                active_tool.set(ActiveTool::Select);
                schedule_rebuild();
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
                        set_dirty(true);
                        if net_manager.is_connected() {
                            net_manager.send_message(NetMessage::MediaRemoved(id));
                        }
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
                if let Some(&(color, _, _)) = PALETTE_DEFS.get(idx) {
                    active_color.set(color);
                    schedule_rebuild();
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
        let window_for_focus = window.clone();

        key_controller.connect_key_released(move |_controller, keyval, _keycode, state| {
            if keyval == gdk::Key::Shift_L || keyval == gdk::Key::Shift_R {
                shift_held.set(false);
                return;
            }
            if gtk4::prelude::GtkWindowExt::focus(&window_for_focus)
                .is_some_and(|w| w.is::<gtk4::Editable>())
            {
                space_held.set(false);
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
    let persist_window_and_camera: Rc<dyn Fn(&ApplicationWindow)> = {
        let is_fullscreen = Rc::clone(&is_fullscreen);
        let net_manager = Rc::clone(&net_manager);
        let current_file = Rc::clone(&current_file);
        let canvas_state = Rc::clone(&canvas_state);
        Rc::new(move |win: &ApplicationWindow| {
            if !is_fullscreen.get() && win.width() >= 300 && win.height() >= 240 {
                let maximized = win.is_maximized();
                let (width, height) = if maximized {
                    let prev = load_window_prefs();
                    (prev.width, prev.height)
                } else {
                    (win.width(), win.height())
                };
                save_window_prefs(&WindowPrefs {
                    width,
                    height,
                    maximized,
                });
            }
            if !net_manager.is_connected() {
                if let Some(path) = current_file.borrow().clone() {
                    let _ = brainstorm_core::storage::save_camera_only(
                        &path,
                        &canvas_state.borrow().camera,
                    );
                }
            }
        })
    };
    {
        let canvas_state = Rc::clone(&canvas_state);
        let is_dirty = Rc::clone(&is_dirty);
        let set_dirty = Rc::clone(&set_dirty);
        let closing_confirmed = Rc::clone(&closing_confirmed);
        let close_dialog_open = Rc::clone(&close_dialog_open);
        let current_file = Rc::clone(&current_file);
        let save_to_path_returning = Rc::clone(&save_to_path_returning);
        let perform_save_as_then = Rc::clone(&perform_save_as_then);
        let persist_window_and_camera = Rc::clone(&persist_window_and_camera);
        window.connect_close_request(move |win| {
            let is_empty_unbacked = current_file.borrow().is_none() && {
                let state = canvas_state.borrow();
                state.stroke_count() == 0 && state.media_items().is_empty()
            };
            if !is_dirty.get() || closing_confirmed.get() || is_empty_unbacked {
                persist_window_and_camera(win);
                return glib::Propagation::Proceed;
            }
            if close_dialog_open.get() {
                return glib::Propagation::Stop;
            }
            close_dialog_open.set(true);

            let dialog = gtk4::AlertDialog::builder()
                .message("Ungespeicherte Änderungen")
                .detail("Möchtest du deine Änderungen vor dem Schließen speichern?")
                .buttons(["Abbrechen", "Verwerfen", "Speichern"])
                .cancel_button(0)
                .default_button(2)
                .modal(true)
                .build();

            let set_dirty = Rc::clone(&set_dirty);
            let closing_confirmed = Rc::clone(&closing_confirmed);
            let close_dialog_open = Rc::clone(&close_dialog_open);
            let current_file = Rc::clone(&current_file);
            let save_to_path_returning = Rc::clone(&save_to_path_returning);
            let perform_save_as_then = Rc::clone(&perform_save_as_then);
            let persist_window_and_camera = Rc::clone(&persist_window_and_camera);
            let parent_win = win.clone();
            let win = win.clone();
            dialog.choose(Some(&parent_win), gio::Cancellable::NONE, move |res| {
                close_dialog_open.set(false);
                match res {
                    Ok(1) => {
                        set_dirty(false);
                        closing_confirmed.set(true);
                        persist_window_and_camera(&win);
                        win.close();
                    }
                    Ok(2) => {
                        let existing = current_file.borrow().clone();
                        if let Some(path) = existing {
                            if save_to_path_returning(path) {
                                set_dirty(false);
                                closing_confirmed.set(true);
                                persist_window_and_camera(&win);
                                win.close();
                            }
                        } else {
                            let set_dirty = Rc::clone(&set_dirty);
                            let closing_confirmed = Rc::clone(&closing_confirmed);
                            let persist_window_and_camera = Rc::clone(&persist_window_and_camera);
                            let win = win.clone();
                            perform_save_as_then(Some(Box::new(move || {
                                set_dirty(false);
                                closing_confirmed.set(true);
                                persist_window_and_camera(&win);
                                win.close();
                            })));
                        }
                    }
                    _ => {}
                }
            });

            glib::Propagation::Stop
        });
    }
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
        let net_manager = Rc::clone(&net_manager);
        let net_popover = net_popover.clone();
        let refresh_peers_ui = Rc::clone(&refresh_peers_ui);
        let incoming_banner = incoming_banner.clone();
        let incoming_label = incoming_label.clone();
        let pending_request_kind = Rc::clone(&pending_request_kind);
        let canvas_state = Rc::clone(&canvas_state);
        let clear_all_textures = Rc::clone(&clear_all_textures);
        let clear_local_board_for_session = Rc::clone(&clear_local_board_for_session);
        let update_net_status_ui = Rc::clone(&update_net_status_ui);
        let schedule_rebuild = Rc::clone(&schedule_rebuild);
        let selected_media_id = Rc::clone(&selected_media_id);
        let transform_drag = Rc::clone(&transform_drag);
        let sync_history_buttons = Rc::clone(&sync_history_buttons);
        let status_label = status_label.clone();
        let current_file = Rc::clone(&current_file);
        let set_dirty = Rc::clone(&set_dirty);
        let joined_remote_session = Rc::clone(&joined_remote_session);
        let synced_asset_ids = Rc::clone(&synced_asset_ids);
        let maybe_prompt_save_after_disconnect = Rc::clone(&maybe_prompt_save_after_disconnect);
        let mut peer_refresh_ticks: u32 = 0;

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

            peer_refresh_ticks = peer_refresh_ticks.wrapping_add(1);
            if peer_refresh_ticks >= 40 {
                peer_refresh_ticks = 0;
                if net_popover.is_visible() {
                    refresh_peers_ui();
                }
            }

            for event in net_manager.poll_events() {
                match event {
                    NetEvent::IncomingRequest {
                        from_peer_id: _,
                        from_name,
                        kind,
                    } => {
                        pending_request_kind.set(Some(kind));
                        let msg = match kind {
                            SessionRequestKind::ShareMine => {
                                format!("{from_name} möchte sein Board mit dir teilen.")
                            }
                            SessionRequestKind::NewShared => {
                                format!(
                                    "{from_name} lädt dich zu einem neuen gemeinsamen Board ein."
                                )
                            }
                            SessionRequestKind::JoinTheirs => {
                                format!("{from_name} möchte deinem aktuellen Board beitreten.")
                            }
                        };
                        incoming_label.set_text(&msg);
                        incoming_banner.set_visible(true);
                    }
                    NetEvent::RequestDeclined { by_name } => {
                        status_label.set_text(&format!("{by_name} hat die Einladung abgelehnt"));
                    }
                    NetEvent::SessionStarted {
                        peer_id,
                        peer_name,
                        send_snapshot,
                        clear_local,
                    } => {
                        if clear_local {
                            clear_local_board_for_session();
                            *current_file.borrow_mut() = None;
                            set_dirty(false);
                        }
                        if send_snapshot {
                            let snap = {
                                let state = canvas_state.borrow();
                                let mut synced = synced_asset_ids.borrow_mut();
                                synced.clear();
                                for asset in state.media_assets() {
                                    synced.insert(asset.id);
                                }
                                BoardSnapshot::from_canvas(&state)
                            };
                            net_manager.send_message_to(peer_id, NetMessage::BoardSnapshot(snap));
                            joined_remote_session.set(false);
                        } else {
                            joined_remote_session
                                .set(clear_local && current_file.borrow().is_none());
                        }
                        update_net_status_ui();
                        schedule_rebuild();
                        status_label.set_text(&format!("Verbunden mit {peer_name} (Live)"));
                        queue_both();
                    }
                    NetEvent::MessageReceived {
                        from_peer_id,
                        message,
                    } => match message {
                        NetMessage::BoardSnapshot(snap) => {
                            let cam = canvas_state.borrow().camera;
                            let mut next = snap.into_canvas(cam);
                            next.set_peer_id_prefix(net_manager.local_peer_id());
                            {
                                let mut synced = synced_asset_ids.borrow_mut();
                                synced.clear();
                                for asset in next.media_assets() {
                                    synced.insert(asset.id);
                                }
                            }
                            *canvas_state.borrow_mut() = next;
                            set_dirty(false);
                            clear_all_textures();
                            pdf_worker.clear_in_flight();
                            selected_media_id.set(None);
                            *transform_drag.borrow_mut() = None;
                            sync_history_buttons();
                            queue_both();
                        }
                        NetMessage::StrokeAdded(ns) => {
                            canvas_state
                                .borrow_mut()
                                .apply_remote_stroke(ns.into_core());
                            queue_both();
                        }
                        NetMessage::StrokesRemoved(ids) => {
                            canvas_state.borrow_mut().apply_remote_remove_strokes(&ids);
                            queue_both();
                        }
                        NetMessage::MediaAssetAdded(na) => {
                            synced_asset_ids.borrow_mut().insert(na.id);
                            canvas_state
                                .borrow_mut()
                                .apply_remote_media_asset(na.into_core());
                        }
                        NetMessage::MediaItemsAdded(nis) => {
                            let items = nis.into_iter().map(NetMediaItem::into_core).collect();
                            canvas_state.borrow_mut().apply_remote_media_items(items);
                            queue_both();
                        }
                        NetMessage::MediaTransformed(ni) => {
                            canvas_state
                                .borrow_mut()
                                .apply_remote_transform_media(ni.into_core());
                            queue_both();
                        }
                        NetMessage::MediaRemoved(id) => {
                            if selected_media_id.get() == Some(id) {
                                selected_media_id.set(None);
                                *transform_drag.borrow_mut() = None;
                            }
                            canvas_state.borrow_mut().apply_remote_remove_media(id);
                            queue_both();
                        }
                        NetMessage::BoardCleared => {
                            clear_local_board_for_session();
                        }
                        NetMessage::CursorMove {
                            peer_id,
                            x,
                            y,
                            color,
                        } => {
                            let cid = if peer_id != 0 { peer_id } else { from_peer_id };
                            if let Some(gpu) = gpu_state.borrow_mut().as_mut() {
                                gpu.renderer
                                    .set_remote_cursor(cid, Some((WorldPoint::new(x, y), color)));
                            }
                            gl_area.queue_render();
                        }
                        NetMessage::Disconnect => {
                            if let Some(gpu) = gpu_state.borrow_mut().as_mut() {
                                gpu.renderer.set_remote_cursor(from_peer_id, None);
                            }
                            update_net_status_ui();
                            if !net_manager.is_connected() {
                                if let Some(gpu) = gpu_state.borrow_mut().as_mut() {
                                    gpu.renderer.clear_remote_cursors();
                                }
                                schedule_rebuild();
                                maybe_prompt_save_after_disconnect();
                            }
                            status_label.set_text("Partner hat die Verbindung getrennt");
                            queue_both();
                        }
                        NetMessage::SessionRequest { .. } | NetMessage::SessionResponse { .. } => {}
                    },
                    NetEvent::PeerDisconnected {
                        peer_id,
                        peer_name,
                        reason,
                        remaining_peers,
                    } => {
                        if let Some(gpu) = gpu_state.borrow_mut().as_mut() {
                            gpu.renderer.set_remote_cursor(peer_id, None);
                        }
                        if remaining_peers > 0 {
                            update_net_status_ui();
                            status_label.set_text(&format!(
                                "{peer_name} hat die Session verlassen ({remaining_peers} noch verbunden)"
                            ));
                            queue_both();
                        } else {
                            if let Some(gpu) = gpu_state.borrow_mut().as_mut() {
                                gpu.renderer.clear_remote_cursors();
                            }
                            update_net_status_ui();
                            schedule_rebuild();
                            status_label.set_text(&format!("Verbindung getrennt ({reason})"));
                            queue_both();
                            maybe_prompt_save_after_disconnect();
                        }
                    }
                    NetEvent::Error(err) => {
                        status_label.set_text(&format!("Netzwerk-Fehler: {err}"));
                    }
                }
            }

            glib::ControlFlow::Continue
        });
    }

    sync_history_buttons();

    if let Some(msg) = initial_status {
        status_label.set_text(&msg);
    }

    window.present();
}
