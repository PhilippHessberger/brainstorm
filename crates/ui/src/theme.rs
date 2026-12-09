use brainstorm_renderer::RenderConfig;
use std::path::PathBuf;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ThemeConfig {
    pub bg_color: [f32; 3],
    pub grid_color: [f32; 3],
    pub ui_bg: [f32; 3],
    pub ui_fg: [f32; 3],
    pub ui_accent: [f32; 3],
}

const fn rgb_u8(r: u8, g: u8, b: u8) -> [f32; 3] {
    [r as f32 / 255.0, g as f32 / 255.0, b as f32 / 255.0]
}

fn mix_rgb(a: [f32; 3], b: [f32; 3], t: f32) -> [f32; 3] {
    let t = t.clamp(0.0, 1.0);
    [
        a[0] + (b[0] - a[0]) * t,
        a[1] + (b[1] - a[1]) * t,
        a[2] + (b[2] - a[2]) * t,
    ]
}

fn to_u8(c: f32) -> u8 {
    (c.clamp(0.0, 1.0) * 255.0).round() as u8
}

fn css_rgb(c: [f32; 3]) -> String {
    format!("rgb({}, {}, {})", to_u8(c[0]), to_u8(c[1]), to_u8(c[2]))
}

fn css_rgba(c: [f32; 3], alpha: f32) -> String {
    format!(
        "rgba({}, {}, {}, {:.3})",
        to_u8(c[0]),
        to_u8(c[1]),
        to_u8(c[2]),
        alpha.clamp(0.0, 1.0)
    )
}

fn relative_luminance(c: [f32; 3]) -> f32 {
    0.2126 * c[0] + 0.7152 * c[1] + 0.0722 * c[2]
}

fn contrasting_fg(bg: [f32; 3]) -> &'static str {
    if relative_luminance(bg) > 0.52 {
        "#0f172a"
    } else {
        "#ffffff"
    }
}

impl Default for ThemeConfig {
    fn default() -> Self {
        Self::paper()
    }
}

impl ThemeConfig {
    pub const fn paper() -> Self {
        Self {
            bg_color: rgb_u8(0xfb, 0xfa, 0xf8),
            grid_color: rgb_u8(0x99, 0x99, 0x99),
            ui_bg: rgb_u8(0xf4, 0xf3, 0xef),
            ui_fg: rgb_u8(0x1e, 0x29, 0x3b),
            ui_accent: rgb_u8(0x25, 0x63, 0xeb),
        }
    }

    pub const fn pure_white() -> Self {
        Self {
            bg_color: rgb_u8(0xff, 0xff, 0xff),
            grid_color: rgb_u8(0x99, 0x99, 0x99),
            ui_bg: rgb_u8(0xf8, 0xfa, 0xfc),
            ui_fg: rgb_u8(0x0f, 0x17, 0x2a),
            ui_accent: rgb_u8(0x25, 0x63, 0xeb),
        }
    }

    pub const fn dark() -> Self {
        Self {
            bg_color: rgb_u8(0x16, 0x18, 0x1d),
            grid_color: rgb_u8(0x50, 0x56, 0x66),
            ui_bg: rgb_u8(0x1f, 0x23, 0x2b),
            ui_fg: rgb_u8(0xe2, 0xe8, 0xf0),
            ui_accent: rgb_u8(0x38, 0xbd, 0xf8),
        }
    }

    pub const fn sepia() -> Self {
        Self {
            bg_color: rgb_u8(0xf5, 0xee, 0xdc),
            grid_color: rgb_u8(0xa6, 0x98, 0x7e),
            ui_bg: rgb_u8(0xec, 0xe2, 0xc8),
            ui_fg: rgb_u8(0x3b, 0x2f, 0x1e),
            ui_accent: rgb_u8(0xb4, 0x53, 0x09),
        }
    }

    pub fn apply_to_render_config(&self, rc: &mut RenderConfig) {
        rc.bg_color = self.bg_color;
        rc.grid_fine_color = mix_rgb(self.grid_color, self.bg_color, 0.45);
        rc.grid_coarse_color = self.grid_color;
    }

    #[allow(clippy::wrong_self_convention)]
    pub fn to_css(&self) -> String {
        let canvas_bg = css_rgb(self.bg_color);
        let grid_col = css_rgb(self.grid_color);
        let ui_bg = css_rgb(self.ui_bg);
        let ui_fg = css_rgb(self.ui_fg);
        let ui_accent = css_rgb(self.ui_accent);
        let accent_fg = contrasting_fg(self.ui_accent);
        let toolbar_bg = css_rgba(self.ui_bg, 0.94);
        let border_subtle = css_rgba(self.ui_fg, 0.14);
        let border_strong = css_rgba(self.ui_fg, 0.24);
        let ui_border = css_rgba(self.ui_fg, 0.28);
        let hover_bg = css_rgba(self.ui_fg, 0.09);
        let active_bg = css_rgba(self.ui_accent, 0.18);
        let sep_color = css_rgba(self.ui_fg, 0.16);
        let ring_inner = css_rgb(self.ui_bg);
        let input_bg = if relative_luminance(self.ui_bg) > 0.5 {
            "rgba(255, 255, 255, 0.72)".to_string()
        } else {
            "rgba(15, 18, 24, 0.55)".to_string()
        };
        let shadow_color = if relative_luminance(self.ui_bg) > 0.5 {
            "rgba(15, 23, 42, 0.14)"
        } else {
            "rgba(0, 0, 0, 0.42)"
        };

        format!(
            "
            .brainstorm-window {{
                background-color: {ui_bg};
                color: {ui_fg};
            }}
            headerbar.brainstorm-header {{
                background-color: {ui_bg};
                background-image: none;
                color: {ui_fg};
                border-bottom: 1px solid {border_subtle};
                box-shadow: none;
                min-height: 28px;
                padding: 0 6px;
            }}
            headerbar.brainstorm-header windowcontrols button {{
                min-height: 22px;
                min-width: 22px;
                padding: 0;
            }}
            headerbar.brainstorm-header button,
            headerbar.brainstorm-header togglebutton,
            headerbar.brainstorm-header menubutton > button {{
                color: {ui_fg};
                background-color: transparent;
                background-image: none;
                border: 1px solid transparent;
                border-radius: 8px;
                min-width: 30px;
                min-height: 30px;
                padding: 2px 6px;
            }}
            headerbar.brainstorm-header button:hover,
            headerbar.brainstorm-header togglebutton:hover,
            headerbar.brainstorm-header menubutton > button:hover {{
                background-color: {hover_bg};
                border-color: {border_subtle};
            }}
            headerbar.brainstorm-header togglebutton:checked,
            headerbar.brainstorm-header menubutton > button:checked {{
                background-color: {ui_accent};
                color: {accent_fg};
                border-color: {ui_accent};
            }}
            .brainstorm-statusbar {{
                background-color: {ui_bg};
                color: {ui_fg};
                border-top: 1px solid {border_subtle};
                padding: 3px 10px;
                font-size: 0.9em;
            }}
            .brainstorm-debug-panel {{
                background-color: {ui_bg};
                color: {ui_fg};
                border-left: 1px solid {border_subtle};
                padding: 8px;
            }}
            .brainstorm-debug-panel button,
            .brainstorm-debug-panel spinbutton {{
                color: {ui_fg};
                background-color: {input_bg};
                background-image: none;
                border: 1px solid {border_subtle};
                border-radius: 6px;
            }}
            .brainstorm-debug-panel button:hover {{
                background-color: {hover_bg};
            }}
            .brainstorm-debug-panel frame {{
                border: 1px solid {border_subtle};
                border-radius: 8px;
            }}
            .theme-popover contents {{
                background-color: {ui_bg};
                color: {ui_fg};
                border: 1px solid {border_subtle};
                border-radius: 12px;
                padding: 8px;
            }}
            .theme-popover button {{
                color: {ui_fg};
                background-color: {input_bg};
                background-image: none;
                border: 1px solid {border_subtle};
                border-radius: 8px;
                padding: 4px 10px;
            }}
            .theme-popover button:hover {{
                background-color: {active_bg};
                border-color: {ui_accent};
            }}
            .theme-color-dot {{
                min-width: 14px;
                min-height: 14px;
                border-radius: 50%;
                border: 1px solid {border_strong};
            }}
            .theme-dot-bg {{ background-color: {canvas_bg}; }}
            .theme-dot-grid {{ background-color: {grid_col}; }}
            .theme-dot-ui-bg {{ background-color: {ui_bg}; }}
            .theme-dot-ui-fg {{ background-color: {ui_fg}; }}
            .theme-dot-ui-accent {{ background-color: {ui_accent}; }}
            .floating-toolbar {{
                background-color: transparent;
                color: {ui_fg};
                border: none;
                box-shadow: none;
                padding: 0;
            }}
            .floating-toolbar-banner {{
                background-color: {toolbar_bg};
                color: {ui_fg};
                border-radius: 14px;
                padding: 5px 10px;
                border: 1px solid {border_subtle};
                box-shadow: 0 4px 16px {shadow_color};
            }}
            .hidden-tray {{
                opacity: 0.65;
            }}
            @keyframes hex-wiggle {{
                0% {{ transform: rotate(-2.5deg); }}
                50% {{ transform: rotate(2.5deg); }}
                100% {{ transform: rotate(-2.5deg); }}
            }}
            .hex-tile-wiggle {{
                animation: hex-wiggle 0.24s ease-in-out infinite;
            }}
            .hex-tile-wiggle-alt {{
                animation: hex-wiggle 0.24s ease-in-out -0.12s infinite;
            }}
            .hex-tile-dragging {{
                animation: hex-wiggle 0.16s ease-in-out infinite;
                opacity: 0.85;
            }}
            .floating-toolbar-editing {{
                border: 2px dashed {ui_accent};
            }}
            .floating-toolbar .edit-drop-zone {{
                border: 1.5px dashed {ui_accent};
                border-radius: 9px;
                padding: 0;
            }}
            .floating-toolbar separator {{
                background-color: {sep_color};
                margin: 2px 3px;
            }}
            .floating-toolbar .drag-handle {{
                cursor: grab;
                opacity: 0.55;
                padding: 0 4px;
                color: {ui_fg};
                font-weight: 700;
            }}
            .floating-toolbar .drag-handle:hover {{
                opacity: 0.9;
            }}
            .floating-toolbar .tool-cell {{
                min-width: 34px;
                min-height: 34px;
                padding: 0;
                border-radius: 9px;
                border: 1.5px solid {ui_border};
                color: {ui_fg};
                background-image: none;
                box-shadow: none;
            }}
            .floating-toolbar .tool-cell:not(.color-cell) {{
                background-color: transparent;
            }}
            .floating-toolbar .tool-cell:hover {{
                border-color: {ui_fg};
            }}
            .floating-toolbar .tool-cell:not(.color-cell):hover {{
                background-color: {hover_bg};
            }}
            .floating-toolbar .tool-cell:checked {{
                border: 2px solid {ui_accent};
                box-shadow: 0 0 0 1.5px {ui_accent} inset;
            }}
            .floating-toolbar .tool-cell:not(.color-cell):checked {{
                background-color: {ui_accent};
                color: {accent_fg};
            }}
            .floating-toolbar .tool-cell:disabled {{
                opacity: 0.35;
            }}
            .floating-toolbar menubutton.tool-cell {{
                min-width: 0;
                min-height: 0;
                padding: 0;
                border: none;
                background-color: transparent;
                box-shadow: none;
            }}
            .floating-toolbar menubutton.tool-cell > button {{
                min-width: 34px;
                min-height: 34px;
                padding: 0;
                border-radius: 9px;
                border: 1.5px solid {ui_border};
                color: {ui_fg};
                background-color: transparent;
                background-image: none;
                box-shadow: none;
            }}
            .floating-toolbar menubutton.tool-cell > button:hover {{
                background-color: {hover_bg};
                border-color: {ui_fg};
            }}
            .floating-toolbar menubutton.tool-cell > button:checked {{
                background-color: {ui_accent};
                color: {accent_fg};
                border: 2px solid {ui_accent};
                box-shadow: 0 0 0 1.5px {ui_accent} inset;
            }}
            .floating-toolbar .color-cell {{
                min-width: 34px;
                min-height: 34px;
                padding: 0;
                border-radius: 9px;
                background-image: none;
                border: 1.5px solid {ui_border};
                box-shadow: none;
            }}
            .floating-toolbar .color-cell:hover {{
                border-color: {ui_fg};
            }}
            .floating-toolbar .color-cell:checked {{
                border: 2px solid {ui_accent};
                box-shadow: 0 0 0 1.5px {ui_accent} inset, 0 0 0 3px {ring_inner} inset;
            }}
            .swatch-black {{ background-color: #1a1a1a; }}
            .swatch-blue {{ background-color: #1c5ed6; }}
            .swatch-red {{ background-color: #d92b2b; }}
            .swatch-green {{ background-color: #1f8c45; }}
            .swatch-orange {{ background-color: #e87a14; }}
            .swatch-purple {{ background-color: #7d3bed; }}
            .swatch-white {{ background-color: #f5f5f5; }}
            .swatch-custom {{
                color: {ui_fg};
                background-color: {hover_bg};
                font-weight: 700;
            }}
            "
        )
    }

    pub fn config_path() -> Option<PathBuf> {
        std::env::var_os("HOME")
            .filter(|h| !h.is_empty())
            .map(|h| PathBuf::from(h).join(".config/brainstorm/theme.conf"))
    }

    pub fn load_or_default() -> Self {
        let Some(path) = Self::config_path() else {
            return Self::default();
        };
        let Ok(contents) = std::fs::read_to_string(path) else {
            return Self::default();
        };
        Self::from_conf_str(&contents)
    }

    pub fn save(&self) {
        let Some(path) = Self::config_path() else {
            return;
        };
        if let Some(parent) = path.parent() {
            if std::fs::create_dir_all(parent).is_err() {
                return;
            }
        }
        let _ = std::fs::write(path, self.to_conf_string());
    }

    fn to_conf_string(self) -> String {
        format!(
            "bg_color={:.6},{:.6},{:.6}\n\
             grid_color={:.6},{:.6},{:.6}\n\
             ui_bg={:.6},{:.6},{:.6}\n\
             ui_fg={:.6},{:.6},{:.6}\n\
             ui_accent={:.6},{:.6},{:.6}\n",
            self.bg_color[0],
            self.bg_color[1],
            self.bg_color[2],
            self.grid_color[0],
            self.grid_color[1],
            self.grid_color[2],
            self.ui_bg[0],
            self.ui_bg[1],
            self.ui_bg[2],
            self.ui_fg[0],
            self.ui_fg[1],
            self.ui_fg[2],
            self.ui_accent[0],
            self.ui_accent[1],
            self.ui_accent[2],
        )
    }

    fn from_conf_str(contents: &str) -> Self {
        let mut cfg = Self::default();
        for line in contents.lines() {
            let line = line.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let Some((key, val)) = line.split_once('=') else {
                continue;
            };
            let Some(rgb) = parse_rgb_triple(val) else {
                continue;
            };
            match key.trim() {
                "bg_color" => cfg.bg_color = rgb,
                "grid_color" => cfg.grid_color = rgb,
                "ui_bg" => cfg.ui_bg = rgb,
                "ui_fg" => cfg.ui_fg = rgb,
                "ui_accent" => cfg.ui_accent = rgb,
                _ => {}
            }
        }
        cfg
    }
}

fn parse_rgb_triple(s: &str) -> Option<[f32; 3]> {
    let mut parts = s.split(',');
    let r: f32 = parts.next()?.trim().parse().ok()?;
    let g: f32 = parts.next()?.trim().parse().ok()?;
    let b: f32 = parts.next()?.trim().parse().ok()?;
    if parts.next().is_some() || !r.is_finite() || !g.is_finite() || !b.is_finite() {
        return None;
    }
    Some([r.clamp(0.0, 1.0), g.clamp(0.0, 1.0), b.clamp(0.0, 1.0)])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip_conf_serialization() {
        let dark = ThemeConfig::dark();
        let serialized = dark.to_conf_string();
        let parsed = ThemeConfig::from_conf_str(&serialized);
        for (a, b) in [
            (dark.bg_color, parsed.bg_color),
            (dark.grid_color, parsed.grid_color),
            (dark.ui_bg, parsed.ui_bg),
            (dark.ui_fg, parsed.ui_fg),
            (dark.ui_accent, parsed.ui_accent),
        ] {
            assert!((a[0] - b[0]).abs() < 1e-5);
            assert!((a[1] - b[1]).abs() < 1e-5);
            assert!((a[2] - b[2]).abs() < 1e-5);
        }
    }

    #[test]
    fn malformed_lines_fall_back_gracefully() {
        let parsed =
            ThemeConfig::from_conf_str("bad_line\nbg_color=1.0,nan,0.0\nui_accent=0.2,0.4,0.8\n");
        assert_eq!(parsed.bg_color, ThemeConfig::default().bg_color);
        assert!((parsed.ui_accent[2] - 0.8).abs() < 1e-6);
    }

    #[test]
    fn apply_to_render_config_sets_bg_and_grids() {
        let theme = ThemeConfig::sepia();
        let mut rc = RenderConfig::default();
        theme.apply_to_render_config(&mut rc);
        assert_eq!(rc.bg_color, theme.bg_color);
        assert_eq!(rc.grid_coarse_color, theme.grid_color);
        assert!(rc.grid_fine_color != rc.grid_coarse_color);
    }

    #[test]
    fn css_contains_expected_selectors() {
        let css = ThemeConfig::paper().to_css();
        for selector in [
            ".brainstorm-window",
            "headerbar.brainstorm-header",
            ".brainstorm-statusbar",
            ".brainstorm-debug-panel",
            ".floating-toolbar",
            ".floating-toolbar-banner",
            ".hidden-tray",
            ".hex-tile-wiggle",
            ".hex-tile-wiggle-alt",
            ".hex-tile-dragging",
            ".floating-toolbar-editing",
            ".floating-toolbar .edit-drop-zone",
            ".floating-toolbar .tool-cell",
            ".floating-toolbar .color-cell",
            ".floating-toolbar .drag-handle",
            ".swatch-custom",
        ] {
            assert!(css.contains(selector), "missing selector {selector}");
        }
    }
}
