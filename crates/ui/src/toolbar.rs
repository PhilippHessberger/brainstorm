use std::collections::HashSet;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ToolItemId {
    Pen,
    Eraser,
    Select,
    ColorBlack,
    ColorBlue,
    ColorRed,
    ColorGreen,
    ColorOrange,
    ColorPurple,
    ColorWhite,
    ColorCustom,
    SizeSmall,
    SizeMedium,
    SizeLarge,
    Undo,
    Redo,
    ResetView,
    Clear,
    Open,
    Save,
    Insert,
    Theme,
    Fullscreen,
    Debug,
}

impl ToolItemId {
    pub const fn as_str(&self) -> &'static str {
        match self {
            Self::Pen => "Pen",
            Self::Eraser => "Eraser",
            Self::Select => "Select",
            Self::ColorBlack => "ColorBlack",
            Self::ColorBlue => "ColorBlue",
            Self::ColorRed => "ColorRed",
            Self::ColorGreen => "ColorGreen",
            Self::ColorOrange => "ColorOrange",
            Self::ColorPurple => "ColorPurple",
            Self::ColorWhite => "ColorWhite",
            Self::ColorCustom => "ColorCustom",
            Self::SizeSmall => "SizeSmall",
            Self::SizeMedium => "SizeMedium",
            Self::SizeLarge => "SizeLarge",
            Self::Undo => "Undo",
            Self::Redo => "Redo",
            Self::ResetView => "ResetView",
            Self::Clear => "Clear",
            Self::Open => "Open",
            Self::Save => "Save",
            Self::Insert => "Insert",
            Self::Theme => "Theme",
            Self::Fullscreen => "Fullscreen",
            Self::Debug => "Debug",
        }
    }

    #[allow(clippy::should_implement_trait)]
    pub fn from_str(s: &str) -> Option<Self> {
        match s.trim() {
            "Pen" => Some(Self::Pen),
            "Eraser" => Some(Self::Eraser),
            "Select" => Some(Self::Select),
            "ColorBlack" => Some(Self::ColorBlack),
            "ColorBlue" => Some(Self::ColorBlue),
            "ColorRed" => Some(Self::ColorRed),
            "ColorGreen" => Some(Self::ColorGreen),
            "ColorOrange" => Some(Self::ColorOrange),
            "ColorPurple" => Some(Self::ColorPurple),
            "ColorWhite" => Some(Self::ColorWhite),
            "ColorCustom" => Some(Self::ColorCustom),
            "SizeSmall" => Some(Self::SizeSmall),
            "SizeMedium" => Some(Self::SizeMedium),
            "SizeLarge" => Some(Self::SizeLarge),
            "Undo" => Some(Self::Undo),
            "Redo" => Some(Self::Redo),
            "ResetView" => Some(Self::ResetView),
            "Clear" => Some(Self::Clear),
            "Open" => Some(Self::Open),
            "Save" => Some(Self::Save),
            "Insert" => Some(Self::Insert),
            "Theme" => Some(Self::Theme),
            "Fullscreen" => Some(Self::Fullscreen),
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
    pub rows: Vec<Vec<ToolItemId>>,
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
                    y: 12,
                    vertical: false,
                    rows: vec![
                        vec![
                            ToolItemId::Pen,
                            ToolItemId::Eraser,
                            ToolItemId::Select,
                            ToolItemId::SizeSmall,
                            ToolItemId::SizeMedium,
                            ToolItemId::SizeLarge,
                            ToolItemId::Undo,
                            ToolItemId::Redo,
                            ToolItemId::ResetView,
                            ToolItemId::Clear,
                        ],
                        vec![
                            ToolItemId::ColorBlack,
                            ToolItemId::ColorBlue,
                            ToolItemId::ColorRed,
                            ToolItemId::ColorGreen,
                            ToolItemId::ColorOrange,
                            ToolItemId::ColorPurple,
                            ToolItemId::ColorWhite,
                            ToolItemId::ColorCustom,
                        ],
                    ],
                },
                ToolbarConfig {
                    id: 2,
                    x: 480,
                    y: 12,
                    vertical: false,
                    rows: vec![vec![
                        ToolItemId::Open,
                        ToolItemId::Save,
                        ToolItemId::Insert,
                        ToolItemId::Theme,
                        ToolItemId::Fullscreen,
                        ToolItemId::Debug,
                    ]],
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
        target_tb_id: u64,
        target_row: usize,
        insert_before: Option<ToolItemId>,
    ) {
        if insert_before == Some(item) {
            return;
        }
        if !self.toolbars.iter().any(|tb| tb.id == target_tb_id) {
            return;
        }

        // Remove `item` from all rows without pruning target's empty rows yet,
        // so `target_row` still addresses the intended row index.
        for tb in &mut self.toolbars {
            for row in &mut tb.rows {
                row.retain(|&existing| existing != item);
            }
        }

        if let Some(target) = self.toolbars.iter_mut().find(|tb| tb.id == target_tb_id) {
            if target.rows.is_empty() {
                target.rows.push(vec![item]);
            } else {
                let row_idx = target_row.min(target.rows.len() - 1);
                let row = &mut target.rows[row_idx];
                if let Some(before_item) = insert_before {
                    if let Some(pos) = row.iter().position(|&x| x == before_item) {
                        row.insert(pos, item);
                    } else {
                        row.push(item);
                    }
                } else {
                    row.push(item);
                }
            }
        }

        for tb in &mut self.toolbars {
            tb.rows.retain(|row| !row.is_empty());
        }
        self.toolbars.retain(|tb| !tb.rows.is_empty());
    }

    pub fn merge_toolbars(&mut self, source_id: u64, target_id: u64) -> bool {
        if source_id == target_id {
            return false;
        }
        if !self.toolbars.iter().any(|tb| tb.id == target_id) {
            return false;
        }
        let Some(src_idx) = self.toolbars.iter().position(|tb| tb.id == source_id) else {
            return false;
        };

        let source = self.toolbars.remove(src_idx);
        if let Some(target) = self.toolbars.iter_mut().find(|tb| tb.id == target_id) {
            target
                .rows
                .extend(source.rows.into_iter().filter(|row| !row.is_empty()));
        }
        true
    }

    pub fn split_item_to_new_toolbar(&mut self, item: ToolItemId, x: i32, y: i32) -> u64 {
        for tb in &mut self.toolbars {
            for row in &mut tb.rows {
                row.retain(|&existing| existing != item);
            }
            tb.rows.retain(|row| !row.is_empty());
        }
        self.toolbars.retain(|tb| !tb.rows.is_empty());

        let new_id = self.next_id;
        self.next_id += 1;
        self.toolbars.push(ToolbarConfig {
            id: new_id,
            x,
            y,
            vertical: false,
            rows: vec![vec![item]],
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
            let non_empty_rows: Vec<&Vec<ToolItemId>> =
                tb.rows.iter().filter(|r| !r.is_empty()).collect();
            if non_empty_rows.is_empty() {
                continue;
            }
            let orient = if tb.vertical { "v" } else { "h" };
            out.push_str(&format!("v2;{};{};{};", tb.x, tb.y, orient));
            for (r_idx, row) in non_empty_rows.iter().enumerate() {
                if r_idx > 0 {
                    out.push('|');
                }
                for (i_idx, item) in row.iter().enumerate() {
                    if i_idx > 0 {
                        out.push(',');
                    }
                    out.push_str(item.as_str());
                }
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
            if line.is_empty() || line.starts_with('#') || !line.starts_with("v2;") {
                continue;
            }
            let mut parts = line.split(';');
            let Some(version) = parts.next() else {
                continue;
            };
            if version != "v2" {
                continue;
            }
            let Some(x_str) = parts.next() else {
                continue;
            };
            let Some(y_str) = parts.next() else {
                continue;
            };
            let Some(orient_str) = parts.next() else {
                continue;
            };
            let Some(rows_str) = parts.next() else {
                continue;
            };
            if parts.next().is_some() {
                continue;
            }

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

            let mut rows = Vec::new();
            for row_str in rows_str.split('|') {
                let mut row = Vec::new();
                for item_str in row_str.split(',') {
                    if let Some(item) = ToolItemId::from_str(item_str) {
                        if seen.insert(item) {
                            row.push(item);
                        }
                    }
                }
                if !row.is_empty() {
                    rows.push(row);
                }
            }

            if !rows.is_empty() {
                toolbars.push(ToolbarConfig {
                    id: next_id,
                    x,
                    y,
                    vertical,
                    rows,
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
    fn move_item_within_row_between_rows_and_between_toolbars() {
        let mut layout = ToolbarLayout::default();

        // Within row 0 of toolbar 1
        layout.move_item(ToolItemId::Clear, 1, 0, Some(ToolItemId::Pen));
        assert_eq!(
            layout.toolbars[0].rows[0],
            vec![
                ToolItemId::Clear,
                ToolItemId::Pen,
                ToolItemId::Eraser,
                ToolItemId::Select,
                ToolItemId::SizeSmall,
                ToolItemId::SizeMedium,
                ToolItemId::SizeLarge,
                ToolItemId::Undo,
                ToolItemId::Redo,
                ToolItemId::ResetView,
            ]
        );

        // Move to end of row 1 of toolbar 1
        layout.move_item(ToolItemId::Clear, 1, 1, None);
        assert!(!layout.toolbars[0].rows[0].contains(&ToolItemId::Clear));
        assert_eq!(
            layout.toolbars[0].rows[1].last().copied(),
            Some(ToolItemId::Clear)
        );

        // Split out a single item into toolbar 3, then move it back into toolbar 1 row 0.
        // Toolbar 3 must be cleaned up automatically.
        let new_id = layout.split_item_to_new_toolbar(ToolItemId::Debug, 300, 100);
        assert_eq!(layout.toolbars.len(), 3);
        layout.move_item(ToolItemId::Debug, 1, 0, Some(ToolItemId::Undo));
        assert_eq!(layout.toolbars.len(), 2);
        assert!(layout.toolbars.iter().all(|tb| tb.id != new_id));
        let pos = layout.toolbars[0].rows[0]
            .iter()
            .position(|&i| i == ToolItemId::Debug);
        assert_eq!(pos, Some(6));
    }

    #[test]
    fn merge_toolbars_creates_multi_row_and_rejects_self() {
        let mut layout = ToolbarLayout::default();
        assert!(!layout.merge_toolbars(1, 1));
        assert!(!layout.merge_toolbars(99, 1));
        assert!(!layout.merge_toolbars(1, 99));

        // Merge toolbar 2 (1 row) into toolbar 1 (2 rows) -> 3 rows!
        assert!(layout.merge_toolbars(2, 1));
        assert_eq!(layout.toolbars.len(), 1);
        assert_eq!(layout.toolbars[0].id, 1);
        assert_eq!(layout.toolbars[0].rows.len(), 3);
        assert_eq!(
            layout.toolbars[0].rows[2],
            vec![
                ToolItemId::Open,
                ToolItemId::Save,
                ToolItemId::Insert,
                ToolItemId::Theme,
                ToolItemId::Fullscreen,
                ToolItemId::Debug,
            ]
        );

        // Split one item and merge it back as a 4th row
        let split_id = layout.split_item_to_new_toolbar(ToolItemId::Debug, 200, 120);
        assert!(layout.merge_toolbars(split_id, 1));
        assert_eq!(layout.toolbars.len(), 1);
        assert_eq!(layout.toolbars[0].rows.len(), 4);
        assert_eq!(layout.toolbars[0].rows[3], vec![ToolItemId::Debug]);
    }

    #[test]
    fn split_item_to_new_toolbar_creates_toolbar_and_cleans_empty() {
        let mut layout = ToolbarLayout {
            toolbars: vec![ToolbarConfig {
                id: 1,
                x: 10,
                y: 20,
                vertical: false,
                rows: vec![vec![ToolItemId::Pen]],
            }],
            next_id: 2,
        };

        let created_id = layout.split_item_to_new_toolbar(ToolItemId::Pen, 200, 120);
        assert_eq!(created_id, 2);
        assert_eq!(layout.toolbars.len(), 1);
        assert_eq!(layout.toolbars[0].id, 2);
        assert_eq!(layout.toolbars[0].x, 200);
        assert_eq!(layout.toolbars[0].y, 120);
        assert_eq!(layout.toolbars[0].rows, vec![vec![ToolItemId::Pen]]);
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
    fn save_and_load_roundtrip_and_v1_fallback() {
        let mut layout = ToolbarLayout::default();
        let split_id = layout.split_item_to_new_toolbar(ToolItemId::Debug, 420, 88);
        layout.toggle_orientation(split_id);
        layout.set_position(1, 32, 48);
        layout.move_item(ToolItemId::Theme, 1, 1, Some(ToolItemId::ColorBlack));

        let serialized = layout.to_conf_string();
        assert!(serialized.lines().all(|l| l.starts_with("v2;")));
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

        // Legacy v1 format without `v2;` must fall back to default layout
        let legacy = "16,14,h,Pen,Eraser,Select,Colors,Sizes,Undo,Redo,ResetView,Clear\n\
                      740,14,h,Open,Save,Insert,Theme,Debug\n";
        assert_eq!(
            ToolbarLayout::from_conf_str(legacy),
            ToolbarLayout::default()
        );
    }
}
