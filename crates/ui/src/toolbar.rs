use std::collections::HashSet;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ToolItemId {
    Pen,
    Eraser,
    Select,
    Colors,
    Sizes,
    Undo,
    Redo,
    ResetView,
    Clear,
    Open,
    Save,
    Insert,
    Theme,
    Debug,
}

impl ToolItemId {
    pub const fn as_str(&self) -> &'static str {
        match self {
            Self::Pen => "Pen",
            Self::Eraser => "Eraser",
            Self::Select => "Select",
            Self::Colors => "Colors",
            Self::Sizes => "Sizes",
            Self::Undo => "Undo",
            Self::Redo => "Redo",
            Self::ResetView => "ResetView",
            Self::Clear => "Clear",
            Self::Open => "Open",
            Self::Save => "Save",
            Self::Insert => "Insert",
            Self::Theme => "Theme",
            Self::Debug => "Debug",
        }
    }

    #[allow(clippy::should_implement_trait)]
    pub fn from_str(s: &str) -> Option<Self> {
        match s.trim() {
            "Pen" => Some(Self::Pen),
            "Eraser" => Some(Self::Eraser),
            "Select" => Some(Self::Select),
            "Colors" => Some(Self::Colors),
            "Sizes" => Some(Self::Sizes),
            "Undo" => Some(Self::Undo),
            "Redo" => Some(Self::Redo),
            "ResetView" => Some(Self::ResetView),
            "Clear" => Some(Self::Clear),
            "Open" => Some(Self::Open),
            "Save" => Some(Self::Save),
            "Insert" => Some(Self::Insert),
            "Theme" => Some(Self::Theme),
            "Debug" => Some(Self::Debug),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolbarConfig {
    pub id: u64,
    pub x: i32,
    pub y: i32,
    pub vertical: bool,
    pub items: Vec<ToolItemId>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolbarLayout {
    pub toolbars: Vec<ToolbarConfig>,
    pub next_id: u64,
}

impl Default for ToolbarLayout {
    fn default() -> Self {
        Self {
            toolbars: vec![
                ToolbarConfig {
                    id: 1,
                    x: 16,
                    y: 14,
                    vertical: false,
                    items: vec![
                        ToolItemId::Pen,
                        ToolItemId::Eraser,
                        ToolItemId::Select,
                        ToolItemId::Colors,
                        ToolItemId::Sizes,
                        ToolItemId::Undo,
                        ToolItemId::Redo,
                        ToolItemId::ResetView,
                        ToolItemId::Clear,
                    ],
                },
                ToolbarConfig {
                    id: 2,
                    x: 740,
                    y: 14,
                    vertical: false,
                    items: vec![
                        ToolItemId::Open,
                        ToolItemId::Save,
                        ToolItemId::Insert,
                        ToolItemId::Theme,
                        ToolItemId::Debug,
                    ],
                },
            ],
            next_id: 3,
        }
    }
}

impl ToolbarLayout {
    pub fn move_item(
        &mut self,
        item: ToolItemId,
        target_toolbar_id: u64,
        insert_before: Option<ToolItemId>,
    ) {
        if insert_before == Some(item) {
            return;
        }
        if !self.toolbars.iter().any(|tb| tb.id == target_toolbar_id) {
            return;
        }

        for tb in &mut self.toolbars {
            tb.items.retain(|&existing| existing != item);
        }

        if let Some(target) = self
            .toolbars
            .iter_mut()
            .find(|tb| tb.id == target_toolbar_id)
        {
            if let Some(before_item) = insert_before {
                if let Some(pos) = target.items.iter().position(|&x| x == before_item) {
                    target.items.insert(pos, item);
                } else {
                    target.items.push(item);
                }
            } else {
                target.items.push(item);
            }
        }

        self.toolbars.retain(|tb| !tb.items.is_empty());
    }

    pub fn split_item_to_new_toolbar(&mut self, item: ToolItemId, x: i32, y: i32) -> u64 {
        for tb in &mut self.toolbars {
            tb.items.retain(|&existing| existing != item);
        }
        self.toolbars.retain(|tb| !tb.items.is_empty());

        let new_id = self.next_id;
        self.next_id += 1;
        self.toolbars.push(ToolbarConfig {
            id: new_id,
            x,
            y,
            vertical: false,
            items: vec![item],
        });
        new_id
    }

    pub fn toggle_orientation(&mut self, toolbar_id: u64) {
        if let Some(tb) = self.toolbars.iter_mut().find(|tb| tb.id == toolbar_id) {
            tb.vertical = !tb.vertical;
        }
    }

    pub fn set_position(&mut self, toolbar_id: u64, x: i32, y: i32) {
        if let Some(tb) = self.toolbars.iter_mut().find(|tb| tb.id == toolbar_id) {
            tb.x = x;
            tb.y = y;
        }
    }

    pub fn config_path() -> Option<PathBuf> {
        std::env::var_os("HOME")
            .filter(|h| !h.is_empty())
            .map(|h| PathBuf::from(h).join(".config/brainstorm/toolbars.conf"))
    }

    pub fn load_or_default() -> Self {
        let Some(path) = Self::config_path() else {
            return Self::default();
        };
        Self::load_from_path(&path)
    }

    pub fn save(&self) {
        let Some(path) = Self::config_path() else {
            return;
        };
        self.save_to_path(&path);
    }

    fn load_from_path(path: &Path) -> Self {
        let Ok(contents) = std::fs::read_to_string(path) else {
            return Self::default();
        };
        Self::from_conf_str(&contents)
    }

    fn save_to_path(&self, path: &Path) {
        if let Some(parent) = path.parent() {
            if std::fs::create_dir_all(parent).is_err() {
                return;
            }
        }
        let _ = std::fs::write(path, self.to_conf_string());
    }

    fn to_conf_string(&self) -> String {
        let mut out = String::new();
        for tb in &self.toolbars {
            if tb.items.is_empty() {
                continue;
            }
            let orient = if tb.vertical { "v" } else { "h" };
            out.push_str(&format!("{},{},{}", tb.x, tb.y, orient));
            for item in &tb.items {
                out.push(',');
                out.push_str(item.as_str());
            }
            out.push('\n');
        }
        out
    }

    fn from_conf_str(contents: &str) -> Self {
        let mut toolbars = Vec::new();
        let mut seen = HashSet::new();
        let mut next_id = 1_u64;

        for line in contents.lines() {
            let line = line.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let mut parts = line.split(',');
            let Some(x_str) = parts.next() else {
                continue;
            };
            let Some(y_str) = parts.next() else {
                continue;
            };
            let Some(orient_str) = parts.next() else {
                continue;
            };

            let Ok(x) = x_str.trim().parse::<i32>() else {
                continue;
            };
            let Ok(y) = y_str.trim().parse::<i32>() else {
                continue;
            };
            let vertical = match orient_str.trim() {
                "v" => true,
                "h" => false,
                _ => continue,
            };

            let mut items = Vec::new();
            for item_str in parts {
                if let Some(item) = ToolItemId::from_str(item_str) {
                    if seen.insert(item) {
                        items.push(item);
                    }
                }
            }

            if !items.is_empty() {
                toolbars.push(ToolbarConfig {
                    id: next_id,
                    x,
                    y,
                    vertical,
                    items,
                });
                next_id += 1;
            }
        }

        if toolbars.is_empty() {
            Self::default()
        } else {
            Self { toolbars, next_id }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn move_item_within_same_toolbar() {
        let mut layout = ToolbarLayout::default();
        layout.move_item(ToolItemId::Clear, 1, Some(ToolItemId::Pen));
        assert_eq!(
            layout.toolbars[0].items,
            vec![
                ToolItemId::Clear,
                ToolItemId::Pen,
                ToolItemId::Eraser,
                ToolItemId::Select,
                ToolItemId::Colors,
                ToolItemId::Sizes,
                ToolItemId::Undo,
                ToolItemId::Redo,
                ToolItemId::ResetView,
            ]
        );

        layout.move_item(ToolItemId::Clear, 1, None);
        assert_eq!(
            layout.toolbars[0].items,
            ToolbarLayout::default().toolbars[0].items
        );
    }

    #[test]
    fn move_item_between_toolbars_and_removes_empty() {
        let mut layout = ToolbarLayout::default();
        let new_id = layout.split_item_to_new_toolbar(ToolItemId::Debug, 300, 100);
        assert_eq!(layout.toolbars.len(), 3);

        // Move the sole item of toolbar `new_id` into toolbar 1; `new_id` must be removed.
        layout.move_item(ToolItemId::Debug, 1, Some(ToolItemId::Undo));
        assert_eq!(layout.toolbars.len(), 2);
        assert!(layout.toolbars.iter().all(|tb| tb.id != new_id));
        let pos = layout.toolbars[0]
            .items
            .iter()
            .position(|&i| i == ToolItemId::Debug);
        assert_eq!(pos, Some(5));
    }

    #[test]
    fn split_item_to_new_toolbar_creates_toolbar_and_cleans_empty() {
        let mut layout = ToolbarLayout {
            toolbars: vec![ToolbarConfig {
                id: 1,
                x: 10,
                y: 20,
                vertical: false,
                items: vec![ToolItemId::Pen],
            }],
            next_id: 2,
        };

        let created_id = layout.split_item_to_new_toolbar(ToolItemId::Pen, 200, 120);
        assert_eq!(created_id, 2);
        assert_eq!(layout.toolbars.len(), 1);
        assert_eq!(layout.toolbars[0].id, 2);
        assert_eq!(layout.toolbars[0].x, 200);
        assert_eq!(layout.toolbars[0].y, 120);
        assert_eq!(layout.toolbars[0].items, vec![ToolItemId::Pen]);
    }

    #[test]
    fn toggle_orientation_flips_vertical() {
        let mut layout = ToolbarLayout::default();
        assert!(!layout.toolbars[0].vertical);
        layout.toggle_orientation(1);
        assert!(layout.toolbars[0].vertical);
        layout.toggle_orientation(1);
        assert!(!layout.toolbars[0].vertical);
    }

    #[test]
    fn save_and_load_roundtrip() {
        let mut layout = ToolbarLayout::default();
        let split_id = layout.split_item_to_new_toolbar(ToolItemId::Debug, 420, 88);
        layout.toggle_orientation(split_id);
        layout.set_position(1, 32, 48);
        layout.move_item(ToolItemId::Theme, 1, Some(ToolItemId::Pen));

        let serialized = layout.to_conf_string();
        let parsed = ToolbarLayout::from_conf_str(&serialized);
        assert_eq!(parsed, layout);

        let unique = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let temp_path = std::env::temp_dir().join(format!("brainstorm_tb_test_{unique}.conf"));
        layout.save_to_path(&temp_path);
        let loaded = ToolbarLayout::load_from_path(&temp_path);
        let _ = std::fs::remove_file(&temp_path);
        assert_eq!(loaded, layout);
    }
}
