use brainstorm_core::StrokeColor;
use std::collections::{HashSet, VecDeque};
use std::path::{Path, PathBuf};

pub const HEX_W: f64 = 38.0;
pub const HEX_H: f64 = 44.0;
pub const HEX_ROW_STEP: f64 = 33.0;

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
    ColorAdd,
    ColorCustom(u32),
    SizeSmall,
    SizeMedium,
    SizeLarge,
    Undo,
    Redo,
    ResetView,
    Clear,
    Open,
    Save,
    Theme,
    Fullscreen,
    Debug,
    Network,
}

impl ToolItemId {
    pub fn as_token(&self) -> String {
        match self {
            Self::Pen => "Pen".to_string(),
            Self::Eraser => "Eraser".to_string(),
            Self::Select => "Select".to_string(),
            Self::ColorBlack => "ColorBlack".to_string(),
            Self::ColorBlue => "ColorBlue".to_string(),
            Self::ColorRed => "ColorRed".to_string(),
            Self::ColorGreen => "ColorGreen".to_string(),
            Self::ColorOrange => "ColorOrange".to_string(),
            Self::ColorPurple => "ColorPurple".to_string(),
            Self::ColorWhite => "ColorWhite".to_string(),
            Self::ColorAdd => "ColorAdd".to_string(),
            Self::ColorCustom(rgb) => format!("ColorCustom:{:06x}", rgb & 0x00ff_ffff),
            Self::SizeSmall => "SizeSmall".to_string(),
            Self::SizeMedium => "SizeMedium".to_string(),
            Self::SizeLarge => "SizeLarge".to_string(),
            Self::Undo => "Undo".to_string(),
            Self::Redo => "Redo".to_string(),
            Self::ResetView => "ResetView".to_string(),
            Self::Clear => "Clear".to_string(),
            Self::Open => "Open".to_string(),
            Self::Save => "Save".to_string(),
            Self::Theme => "Theme".to_string(),
            Self::Fullscreen => "Fullscreen".to_string(),
            Self::Debug => "Debug".to_string(),
            Self::Network => "Network".to_string(),
        }
    }

    pub fn from_token(s: &str) -> Option<Self> {
        let s = s.trim();
        if let Some(hex) = s.strip_prefix("ColorCustom:") {
            let hex = hex.trim();
            if hex.is_empty() || hex.len() > 6 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
                return None;
            }
            return u32::from_str_radix(hex, 16)
                .ok()
                .map(|rgb| Self::ColorCustom(rgb & 0x00ff_ffff));
        }

        match s {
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
            "ColorAdd" => Some(Self::ColorAdd),
            "SizeSmall" => Some(Self::SizeSmall),
            "SizeMedium" => Some(Self::SizeMedium),
            "SizeLarge" => Some(Self::SizeLarge),
            "Undo" => Some(Self::Undo),
            "Redo" => Some(Self::Redo),
            "ResetView" => Some(Self::ResetView),
            "Clear" => Some(Self::Clear),
            "Open" => Some(Self::Open),
            "Save" => Some(Self::Save),
            "Theme" => Some(Self::Theme),
            "Fullscreen" => Some(Self::Fullscreen),
            "Debug" => Some(Self::Debug),
            "Network" => Some(Self::Network),
            _ => None,
        }
    }

    pub fn stroke_color(&self) -> Option<StrokeColor> {
        match self {
            Self::ColorBlack => Some(StrokeColor::BLACK),
            Self::ColorBlue => Some(StrokeColor::BLUE),
            Self::ColorRed => Some(StrokeColor::RED),
            Self::ColorGreen => Some(StrokeColor::GREEN),
            Self::ColorOrange => Some(StrokeColor::ORANGE),
            Self::ColorPurple => Some(StrokeColor::PURPLE),
            Self::ColorWhite => Some(StrokeColor::new(0.96, 0.96, 0.96)),
            Self::ColorCustom(rgb) => {
                let r = ((rgb >> 16) & 0xff) as f32 / 255.0;
                let g = ((rgb >> 8) & 0xff) as f32 / 255.0;
                let b = (rgb & 0xff) as f32 / 255.0;
                Some(StrokeColor::new(r, g, b))
            }
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct HexCoord {
    pub col: i32,
    pub row: i32,
}

impl HexCoord {
    pub const fn new(col: i32, row: i32) -> Self {
        Self { col, row }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HexCell {
    pub coord: HexCoord,
    pub item: ToolItemId,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolbarConfig {
    pub id: u64,
    pub x: i32,
    pub y: i32,
    pub vertical: bool,
    pub cells: Vec<HexCell>,
}

pub fn hex_neighbors(c: HexCoord) -> [HexCoord; 6] {
    if c.row.rem_euclid(2) == 0 {
        [
            HexCoord::new(c.col - 1, c.row),
            HexCoord::new(c.col + 1, c.row),
            HexCoord::new(c.col - 1, c.row - 1),
            HexCoord::new(c.col, c.row - 1),
            HexCoord::new(c.col - 1, c.row + 1),
            HexCoord::new(c.col, c.row + 1),
        ]
    } else {
        [
            HexCoord::new(c.col - 1, c.row),
            HexCoord::new(c.col + 1, c.row),
            HexCoord::new(c.col, c.row - 1),
            HexCoord::new(c.col + 1, c.row - 1),
            HexCoord::new(c.col, c.row + 1),
            HexCoord::new(c.col + 1, c.row + 1),
        ]
    }
}

pub fn cell_pixel_pos(c: HexCoord, min_col: i32, min_row: i32, vertical: bool) -> (f64, f64) {
    let col_offset = (c.col - min_col) as f64 * HEX_W
        + if c.row.rem_euclid(2) != 0 {
            HEX_W * 0.5
        } else {
            0.0
        };
    let row_offset = (c.row - min_row) as f64 * HEX_ROW_STEP;
    if vertical {
        (row_offset, col_offset)
    } else {
        (col_offset, row_offset)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolbarLayout {
    pub toolbars: Vec<ToolbarConfig>,
    pub hidden_items: Vec<ToolItemId>,
    pub next_id: u64,
}

fn row_cells(row: i32, items: &[ToolItemId]) -> Vec<HexCell> {
    items
        .iter()
        .enumerate()
        .map(|(col, &item)| HexCell {
            coord: HexCoord::new(col as i32, row),
            item,
        })
        .collect()
}

impl Default for ToolbarLayout {
    fn default() -> Self {
        let mut tb1_cells = row_cells(
            0,
            &[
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
        );
        tb1_cells.extend(row_cells(
            1,
            &[
                ToolItemId::ColorBlack,
                ToolItemId::ColorBlue,
                ToolItemId::ColorRed,
                ToolItemId::ColorGreen,
                ToolItemId::ColorOrange,
                ToolItemId::ColorPurple,
                ToolItemId::ColorWhite,
                ToolItemId::ColorAdd,
            ],
        ));

        let tb2_cells = row_cells(
            0,
            &[
                ToolItemId::Open,
                ToolItemId::Save,
                ToolItemId::Theme,
                ToolItemId::Fullscreen,
                ToolItemId::Debug,
                ToolItemId::Network,
            ],
        );

        Self {
            toolbars: vec![
                ToolbarConfig {
                    id: 1,
                    x: 16,
                    y: 12,
                    vertical: false,
                    cells: tb1_cells,
                },
                ToolbarConfig {
                    id: 2,
                    x: 460,
                    y: 12,
                    vertical: false,
                    cells: tb2_cells,
                },
            ],
            hidden_items: Vec::new(),
            next_id: 3,
        }
    }
}

pub fn drag_handle_slot(tb: &ToolbarConfig) -> HexCoord {
    if let Some(anchor) = tb
        .cells
        .iter()
        .map(|c| c.coord)
        .min_by_key(|c| (c.row, c.col))
    {
        HexCoord::new(anchor.col - 1, anchor.row)
    } else {
        HexCoord::new(-1, 0)
    }
}

fn nearest_free_neighbor(
    start: HexCoord,
    occupied: &HashSet<HexCoord>,
    reserved: Option<HexCoord>,
) -> HexCoord {
    let mut visited = HashSet::new();
    let mut queue = VecDeque::new();
    visited.insert(start);
    queue.push_back(start);

    while let Some(curr) = queue.pop_front() {
        for next in hex_neighbors(curr) {
            if !occupied.contains(&next) && reserved != Some(next) {
                return next;
            }
            if visited.insert(next) {
                queue.push_back(next);
            }
        }
    }

    HexCoord::new(start.col + 1, start.row)
}

impl ToolbarLayout {
    pub fn normalize_toolbar(tb: &mut ToolbarConfig) {
        let Some(min_col) = tb.cells.iter().map(|c| c.coord.col).min() else {
            return;
        };
        let min_row = tb.cells.iter().map(|c| c.coord.row).min().unwrap_or(0);
        let row_shift = min_row & !1;
        if min_col == 0 && row_shift == 0 {
            return;
        }
        for cell in &mut tb.cells {
            cell.coord.col -= min_col;
            cell.coord.row -= row_shift;
        }
    }

    pub fn place_item_at(&mut self, item: ToolItemId, target_tb_id: u64, coord: HexCoord) {
        if !self.toolbars.iter().any(|tb| tb.id == target_tb_id) {
            return;
        }

        let old_pos = self.toolbars.iter().find_map(|tb| {
            tb.cells
                .iter()
                .find(|c| c.item == item)
                .map(|c| (tb.id, c.coord))
        });

        if old_pos == Some((target_tb_id, coord)) {
            self.hidden_items.retain(|&i| i != item);
            return;
        }

        let displaced = self
            .toolbars
            .iter()
            .find(|tb| tb.id == target_tb_id)
            .and_then(|tb| tb.cells.iter().find(|c| c.coord == coord).map(|c| c.item));

        self.hidden_items.retain(|&i| i != item);

        match (old_pos, displaced) {
            (Some((src_tb_id, old_coord)), Some(other_item)) => {
                // Swap `item` and `other_item` between their coordinates.
                if src_tb_id == target_tb_id {
                    if let Some(target_tb) =
                        self.toolbars.iter_mut().find(|tb| tb.id == target_tb_id)
                    {
                        if let Some(cell) = target_tb.cells.iter_mut().find(|c| c.coord == coord) {
                            cell.item = item;
                        }
                        if let Some(cell) = target_tb
                            .cells
                            .iter_mut()
                            .find(|c| c.coord == old_coord && c.item == item)
                        {
                            cell.item = other_item;
                        }
                    }
                } else {
                    if let Some(target_tb) =
                        self.toolbars.iter_mut().find(|tb| tb.id == target_tb_id)
                    {
                        if let Some(cell) = target_tb.cells.iter_mut().find(|c| c.coord == coord) {
                            cell.item = item;
                        }
                    }
                    if let Some(src_tb) = self.toolbars.iter_mut().find(|tb| tb.id == src_tb_id) {
                        if let Some(cell) = src_tb
                            .cells
                            .iter_mut()
                            .find(|c| c.coord == old_coord && c.item == item)
                        {
                            cell.item = other_item;
                        }
                    }
                }
            }
            (None, Some(other_item)) => {
                if let Some(target_tb) = self.toolbars.iter_mut().find(|tb| tb.id == target_tb_id) {
                    let occupied: HashSet<HexCoord> =
                        target_tb.cells.iter().map(|c| c.coord).collect();
                    let reserved = Some(drag_handle_slot(target_tb));
                    let fallback = nearest_free_neighbor(coord, &occupied, reserved);
                    if let Some(cell) = target_tb.cells.iter_mut().find(|c| c.coord == coord) {
                        cell.item = item;
                    }
                    target_tb.cells.push(HexCell {
                        coord: fallback,
                        item: other_item,
                    });
                    Self::normalize_toolbar(target_tb);
                }
            }
            (_, None) => {
                for tb in &mut self.toolbars {
                    tb.cells.retain(|c| c.item != item);
                }
                if let Some(target_tb) = self.toolbars.iter_mut().find(|tb| tb.id == target_tb_id) {
                    target_tb.cells.push(HexCell { coord, item });
                    Self::normalize_toolbar(target_tb);
                }
                self.toolbars.retain(|tb| !tb.cells.is_empty());
                if let Some((src_tb_id, _)) = old_pos.filter(|(id, _)| *id != target_tb_id) {
                    if let Some(src_tb) = self.toolbars.iter_mut().find(|tb| tb.id == src_tb_id) {
                        Self::normalize_toolbar(src_tb);
                    }
                }
            }
        }
    }

    pub fn add_custom_color(&mut self, rgb: u32, preferred_tb_id: u64) -> ToolItemId {
        let item = ToolItemId::ColorCustom(rgb & 0x00ff_ffff);

        if self
            .toolbars
            .iter()
            .any(|tb| tb.cells.iter().any(|c| c.item == item))
        {
            return item;
        }

        self.hidden_items.retain(|&i| i != item);

        let target_id = if self.toolbars.iter().any(|tb| tb.id == preferred_tb_id) {
            Some(preferred_tb_id)
        } else {
            self.toolbars
                .iter()
                .find(|tb| tb.cells.iter().any(|c| c.item == ToolItemId::ColorAdd))
                .or_else(|| self.toolbars.first())
                .map(|tb| tb.id)
        };

        let Some(target_id) = target_id else {
            let new_id = self.next_id;
            self.next_id += 1;
            self.toolbars.push(ToolbarConfig {
                id: new_id,
                x: 16,
                y: 12,
                vertical: false,
                cells: vec![HexCell {
                    coord: HexCoord::new(0, 0),
                    item,
                }],
            });
            return item;
        };

        if let Some(target_tb) = self.toolbars.iter_mut().find(|tb| tb.id == target_id) {
            let occupied: HashSet<HexCoord> = target_tb.cells.iter().map(|c| c.coord).collect();
            let reserved = Some(drag_handle_slot(target_tb));
            let chosen = if let Some(add_cell) = target_tb
                .cells
                .iter()
                .find(|c| c.item == ToolItemId::ColorAdd)
            {
                nearest_free_neighbor(add_cell.coord, &occupied, reserved)
            } else if let Some(max_row1_col) = target_tb
                .cells
                .iter()
                .filter(|c| c.coord.row == 1)
                .map(|c| c.coord.col)
                .max()
            {
                let end_of_row1 = HexCoord::new(max_row1_col + 1, 1);
                if !occupied.contains(&end_of_row1) && reserved != Some(end_of_row1) {
                    end_of_row1
                } else {
                    Self::free_neighbor_slots(target_tb)
                        .into_iter()
                        .next()
                        .unwrap_or(HexCoord::new(0, 0))
                }
            } else {
                Self::free_neighbor_slots(target_tb)
                    .into_iter()
                    .next()
                    .unwrap_or(HexCoord::new(0, 0))
            };

            target_tb.cells.push(HexCell {
                coord: chosen,
                item,
            });
            Self::normalize_toolbar(target_tb);
        }

        item
    }

    pub fn hide_item(&mut self, item: ToolItemId) {
        for tb in &mut self.toolbars {
            tb.cells.retain(|c| c.item != item);
        }
        self.toolbars.retain(|tb| !tb.cells.is_empty());
        for tb in &mut self.toolbars {
            Self::normalize_toolbar(tb);
        }
        if !self.hidden_items.contains(&item) {
            self.hidden_items.push(item);
        }
    }

    pub fn delete_color_item(&mut self, item: ToolItemId) -> bool {
        if item.stroke_color().is_none() {
            return false;
        }
        let mut removed = false;
        for tb in &mut self.toolbars {
            let before = tb.cells.len();
            tb.cells.retain(|c| c.item != item);
            if tb.cells.len() != before {
                removed = true;
            }
        }
        let hidden_before = self.hidden_items.len();
        self.hidden_items.retain(|&i| i != item);
        if self.hidden_items.len() != hidden_before {
            removed = true;
        }
        self.toolbars.retain(|tb| !tb.cells.is_empty());
        for tb in &mut self.toolbars {
            Self::normalize_toolbar(tb);
        }
        removed
    }

    pub fn split_item_to_new_toolbar(&mut self, item: ToolItemId, x: i32, y: i32) -> u64 {
        self.hidden_items.retain(|&i| i != item);
        for tb in &mut self.toolbars {
            tb.cells.retain(|c| c.item != item);
        }
        self.toolbars.retain(|tb| !tb.cells.is_empty());
        for tb in &mut self.toolbars {
            Self::normalize_toolbar(tb);
        }

        let new_id = self.next_id;
        self.next_id += 1;
        self.toolbars.push(ToolbarConfig {
            id: new_id,
            x,
            y,
            vertical: false,
            cells: vec![HexCell {
                coord: HexCoord::new(0, 0),
                item,
            }],
        });
        new_id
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
            if source.cells.is_empty() {
                return true;
            }
            if target.cells.is_empty() {
                target.cells = source.cells;
                Self::normalize_toolbar(target);
                return true;
            }

            let target_max_row = target.cells.iter().map(|c| c.coord.row).max().unwrap_or(0);
            let src_min_row = source.cells.iter().map(|c| c.coord.row).min().unwrap_or(0);
            let row_offset = (target_max_row + 1) - src_min_row;

            let mut occupied: HashSet<HexCoord> = target.cells.iter().map(|c| c.coord).collect();
            for cell in source.cells {
                let candidate = HexCoord::new(cell.coord.col, cell.coord.row + row_offset);
                let final_coord = if occupied.contains(&candidate) {
                    nearest_free_neighbor(candidate, &occupied, None)
                } else {
                    candidate
                };
                occupied.insert(final_coord);
                target.cells.push(HexCell {
                    coord: final_coord,
                    item: cell.item,
                });
            }
            Self::normalize_toolbar(target);
        }
        true
    }

    pub fn free_neighbor_slots(tb: &ToolbarConfig) -> Vec<HexCoord> {
        if tb.cells.is_empty() {
            return Vec::new();
        }
        let reserved = drag_handle_slot(tb);
        let occupied: HashSet<HexCoord> = tb.cells.iter().map(|c| c.coord).collect();
        let mut seen = HashSet::new();
        let mut slots = Vec::new();

        for cell in &tb.cells {
            for neighbor in hex_neighbors(cell.coord) {
                if !occupied.contains(&neighbor) && neighbor != reserved && seen.insert(neighbor) {
                    slots.push(neighbor);
                }
            }
        }
        slots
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
        #[cfg(target_os = "windows")]
        {
            std::env::var_os("APPDATA")
                .filter(|dir| !dir.is_empty())
                .map(|dir| PathBuf::from(dir).join("brainstorm").join("toolbars.conf"))
        }
        #[cfg(not(target_os = "windows"))]
        {
            std::env::var_os("HOME")
                .filter(|h| !h.is_empty())
                .map(|h| PathBuf::from(h).join(".config/brainstorm/toolbars.conf"))
        }
    }

    pub fn ensure_item_in_last_toolbar(&mut self, item: ToolItemId) {
        let already_present = self
            .toolbars
            .iter()
            .any(|tb| tb.cells.iter().any(|c| c.item == item))
            || self.hidden_items.contains(&item);
        if already_present {
            return;
        }
        if let Some(last_tb) = self.toolbars.last_mut() {
            let occupied: HashSet<HexCoord> = last_tb.cells.iter().map(|c| c.coord).collect();
            let reserved = Some(drag_handle_slot(last_tb));
            let coord = if let Some(anchor) = last_tb.cells.last().map(|c| c.coord) {
                nearest_free_neighbor(anchor, &occupied, reserved)
            } else {
                HexCoord::new(0, 0)
            };
            last_tb.cells.push(HexCell { coord, item });
            Self::normalize_toolbar(last_tb);
        }
    }

    pub fn load_or_default() -> Self {
        let mut layout = match Self::config_path() {
            Some(path) => Self::load_from_path(&path),
            None => Self::default(),
        };
        layout.ensure_item_in_last_toolbar(ToolItemId::Network);
        layout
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
            if tb.cells.is_empty() {
                continue;
            }
            let orient = if tb.vertical { "v" } else { "h" };
            out.push_str(&format!("v3;{};{};{};", tb.x, tb.y, orient));
            for (idx, cell) in tb.cells.iter().enumerate() {
                if idx > 0 {
                    out.push(',');
                }
                out.push_str(&format!(
                    "{}:{}:{}",
                    cell.coord.col,
                    cell.coord.row,
                    cell.item.as_token()
                ));
            }
            out.push('\n');
        }
        if !self.hidden_items.is_empty() {
            out.push_str("v3hidden;");
            for (idx, item) in self.hidden_items.iter().enumerate() {
                if idx > 0 {
                    out.push(',');
                }
                out.push_str(&item.as_token());
            }
            out.push('\n');
        }
        out
    }

    fn from_conf_str(contents: &str) -> Self {
        let mut toolbars = Vec::new();
        let mut seen_items = HashSet::new();
        let mut pending_hidden = Vec::new();
        let mut next_id = 1_u64;

        for line in contents.lines() {
            let line = line.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }

            if let Some(rest) = line.strip_prefix("v3hidden;") {
                for token in rest.split(',') {
                    if let Some(item) = ToolItemId::from_token(token) {
                        pending_hidden.push(item);
                    }
                }
                continue;
            }

            if !line.starts_with("v3;") {
                continue;
            }

            let mut parts = line.split(';');
            let Some(version) = parts.next() else {
                continue;
            };
            if version != "v3" {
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
            let Some(cells_str) = parts.next() else {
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

            let mut cells = Vec::new();
            let mut seen_coords = HashSet::new();
            for cell_str in cells_str.split(',') {
                let mut cparts = cell_str.trim().splitn(3, ':');
                let Some(col_str) = cparts.next() else {
                    continue;
                };
                let Some(row_str) = cparts.next() else {
                    continue;
                };
                let Some(token_str) = cparts.next() else {
                    continue;
                };
                let Ok(col) = col_str.trim().parse::<i32>() else {
                    continue;
                };
                let Ok(row) = row_str.trim().parse::<i32>() else {
                    continue;
                };
                let Some(item) = ToolItemId::from_token(token_str) else {
                    continue;
                };
                let coord = HexCoord::new(col, row);
                if seen_coords.contains(&coord) || !seen_items.insert(item) {
                    continue;
                }
                seen_coords.insert(coord);
                cells.push(HexCell { coord, item });
            }

            if !cells.is_empty() {
                toolbars.push(ToolbarConfig {
                    id: next_id,
                    x,
                    y,
                    vertical,
                    cells,
                });
                next_id += 1;
            }
        }

        if toolbars.is_empty() {
            Self::default()
        } else {
            let mut hidden_items = Vec::new();
            for item in pending_hidden {
                if seen_items.insert(item) {
                    hidden_items.push(item);
                }
            }
            Self {
                toolbars,
                hidden_items,
                next_id,
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn find_item(tb: &ToolbarConfig, item: ToolItemId) -> Option<HexCoord> {
        tb.cells.iter().find(|c| c.item == item).map(|c| c.coord)
    }

    #[test]
    fn token_and_stroke_color_roundtrip() {
        let custom = ToolItemId::ColorCustom(0x1a2b3c);
        assert_eq!(custom.as_token(), "ColorCustom:1a2b3c");
        assert_eq!(ToolItemId::from_token("ColorCustom:1a2b3c"), Some(custom));
        assert_eq!(
            ToolItemId::from_token("ColorAdd"),
            Some(ToolItemId::ColorAdd)
        );
        assert_eq!(ToolItemId::from_token("ColorCustom"), None);

        let sc = custom.stroke_color().expect("custom stroke color");
        assert!((sc.r - 0x1a as f32 / 255.0).abs() < 1e-6);
        assert!((sc.g - 0x2b as f32 / 255.0).abs() < 1e-6);
        assert!((sc.b - 0x3c as f32 / 255.0).abs() < 1e-6);

        assert_eq!(
            ToolItemId::ColorBlack.stroke_color(),
            Some(StrokeColor::BLACK)
        );
        assert_eq!(ToolItemId::ColorAdd.stroke_color(), None);
        assert_eq!(ToolItemId::Pen.stroke_color(), None);
    }

    #[test]
    fn place_item_at_swaps_and_shifts() {
        let mut layout = ToolbarLayout::default();

        // Swap two items within toolbar 1
        let pen_coord = find_item(&layout.toolbars[0], ToolItemId::Pen).unwrap();
        let eraser_coord = find_item(&layout.toolbars[0], ToolItemId::Eraser).unwrap();
        layout.place_item_at(ToolItemId::Pen, 1, eraser_coord);
        assert_eq!(
            find_item(&layout.toolbars[0], ToolItemId::Pen),
            Some(eraser_coord)
        );
        assert_eq!(
            find_item(&layout.toolbars[0], ToolItemId::Eraser),
            Some(pen_coord)
        );

        // Swap across toolbars (Debug from tb2 onto Pen's slot in tb1)
        let debug_coord = find_item(&layout.toolbars[1], ToolItemId::Debug).unwrap();
        layout.place_item_at(ToolItemId::Debug, 1, eraser_coord);
        assert_eq!(
            find_item(&layout.toolbars[0], ToolItemId::Debug),
            Some(eraser_coord)
        );
        assert_eq!(
            find_item(&layout.toolbars[1], ToolItemId::Pen),
            Some(debug_coord)
        );

        // Place from hidden onto occupied slot -> shifts displaced item to free neighbor
        layout.hide_item(ToolItemId::Clear);
        assert!(layout.hidden_items.contains(&ToolItemId::Clear));
        let count_before = layout.toolbars[0].cells.len();
        layout.place_item_at(ToolItemId::Clear, 1, eraser_coord);
        assert!(!layout.hidden_items.contains(&ToolItemId::Clear));
        let clear_pos = find_item(&layout.toolbars[0], ToolItemId::Clear);
        let debug_pos = find_item(&layout.toolbars[0], ToolItemId::Debug);
        assert!(clear_pos.is_some());
        assert!(debug_pos.is_some());
        assert_ne!(clear_pos, debug_pos);
        assert!(hex_neighbors(clear_pos.unwrap()).contains(&debug_pos.unwrap()));
        assert_eq!(layout.toolbars[0].cells.len(), count_before + 1);
    }

    #[test]
    fn add_custom_color_places_next_to_color_add_and_restores_hidden() {
        let mut layout = ToolbarLayout::default();
        let c1 = layout.add_custom_color(0xff3366, 1);
        assert_eq!(c1, ToolItemId::ColorCustom(0xff3366));
        assert_eq!(
            find_item(&layout.toolbars[0], c1),
            Some(HexCoord::new(8, 1))
        );

        // Adding the same color again does not duplicate
        let len_after_c1 = layout.toolbars[0].cells.len();
        layout.add_custom_color(0xff3366, 1);
        assert_eq!(layout.toolbars[0].cells.len(), len_after_c1);

        // Adding a second distinct custom color creates another tile
        let c2 = layout.add_custom_color(0x00ccaa, 1);
        assert_ne!(c1, c2);
        assert!(find_item(&layout.toolbars[0], c2).is_some());
        assert_eq!(layout.toolbars[0].cells.len(), len_after_c1 + 1);

        // Hiding c1 and re-adding it brings it back from hidden_items
        layout.hide_item(c1);
        assert!(layout.hidden_items.contains(&c1));
        assert_eq!(find_item(&layout.toolbars[0], c1), None);
        layout.add_custom_color(0xff3366, 1);
        assert!(!layout.hidden_items.contains(&c1));
        assert!(find_item(&layout.toolbars[0], c1).is_some());
    }

    #[test]
    fn hide_item_and_restore_via_place_item_at() {
        let mut layout = ToolbarLayout::default();
        layout.hide_item(ToolItemId::Theme);
        assert_eq!(layout.hidden_items, vec![ToolItemId::Theme]);
        assert_eq!(find_item(&layout.toolbars[1], ToolItemId::Theme), None);

        // Hiding twice does not duplicate in hidden_items
        layout.hide_item(ToolItemId::Theme);
        assert_eq!(layout.hidden_items, vec![ToolItemId::Theme]);

        // Restore to a free slot in toolbar 1
        let target_slot = HexCoord::new(8, 1);
        layout.place_item_at(ToolItemId::Theme, 1, target_slot);
        assert!(layout.hidden_items.is_empty());
        assert_eq!(
            find_item(&layout.toolbars[0], ToolItemId::Theme),
            Some(target_slot)
        );
    }

    #[test]
    fn free_neighbor_slots_excludes_occupied_and_drag_handle() {
        let tb = ToolbarConfig {
            id: 1,
            x: 0,
            y: 0,
            vertical: false,
            cells: vec![HexCell {
                coord: HexCoord::new(0, 0),
                item: ToolItemId::Pen,
            }],
        };

        let slots = ToolbarLayout::free_neighbor_slots(&tb);
        // 6 neighbors around (0, 0), minus (-1, 0) reserved for drag handle => 5 slots
        assert_eq!(slots.len(), 5);
        assert!(!slots.contains(&HexCoord::new(-1, 0)));
        assert!(!slots.contains(&HexCoord::new(0, 0)));
        assert!(slots.contains(&HexCoord::new(1, 0)));
        assert!(slots.contains(&HexCoord::new(0, 1)));
    }

    #[test]
    fn merge_toolbars_appends_collision_free_and_rejects_self() {
        let mut layout = ToolbarLayout::default();
        assert!(!layout.merge_toolbars(1, 1));
        assert!(!layout.merge_toolbars(99, 1));
        assert!(!layout.merge_toolbars(1, 99));

        let total_before = layout.toolbars[0].cells.len() + layout.toolbars[1].cells.len();
        assert!(layout.merge_toolbars(2, 1));
        assert_eq!(layout.toolbars.len(), 1);
        assert_eq!(layout.toolbars[0].cells.len(), total_before);

        let coords: HashSet<HexCoord> = layout.toolbars[0].cells.iter().map(|c| c.coord).collect();
        assert_eq!(coords.len(), total_before);
        // Toolbar 2's row 0 items were shifted below toolbar 1's max row (row 1 -> row 2)
        assert_eq!(
            find_item(&layout.toolbars[0], ToolItemId::Open),
            Some(HexCoord::new(0, 2))
        );
    }

    #[test]
    fn toggle_orientation_and_cell_pixel_pos_row0_left_when_vertical() {
        let mut layout = ToolbarLayout::default();
        assert!(!layout.toolbars[0].vertical);
        layout.toggle_orientation(1);
        assert!(layout.toolbars[0].vertical);

        let (x0, y0) = cell_pixel_pos(HexCoord::new(0, 0), 0, 0, true);
        let (x1, y1) = cell_pixel_pos(HexCoord::new(0, 1), 0, 0, true);
        let (x2, y2) = cell_pixel_pos(HexCoord::new(1, 0), 0, 0, true);

        // In vertical mode, row 0 is leftmost (x = 0) and row 1 is to the right (x = HEX_ROW_STEP)
        assert_eq!((x0, y0), (0.0, 0.0));
        assert_eq!(x1, HEX_ROW_STEP);
        assert_eq!(y1, HEX_W * 0.5);
        assert_eq!((x2, y2), (0.0, HEX_W));

        // Horizontal mode checks
        let (hx0, hy0) = cell_pixel_pos(HexCoord::new(0, 0), 0, 0, false);
        let (hx1, hy1) = cell_pixel_pos(HexCoord::new(0, 1), 0, 0, false);
        assert_eq!((hx0, hy0), (0.0, 0.0));
        assert_eq!((hx1, hy1), (HEX_W * 0.5, HEX_ROW_STEP));
    }

    #[test]
    fn normalize_toolbar_preserves_row_parity() {
        let mut tb = ToolbarConfig {
            id: 1,
            x: 0,
            y: 0,
            vertical: false,
            cells: vec![
                HexCell {
                    coord: HexCoord::new(2, 1),
                    item: ToolItemId::ColorBlack,
                },
                HexCell {
                    coord: HexCoord::new(3, 2),
                    item: ToolItemId::Pen,
                },
            ],
        };
        ToolbarLayout::normalize_toolbar(&mut tb);
        // min_col = 2 -> col shifts by -2; min_row = 1 -> row_shift = 1 & !1 = 0 (parity preserved!)
        assert_eq!(tb.cells[0].coord, HexCoord::new(0, 1));
        assert_eq!(tb.cells[1].coord, HexCoord::new(1, 2));

        let mut tb2 = ToolbarConfig {
            id: 2,
            x: 0,
            y: 0,
            vertical: false,
            cells: vec![HexCell {
                coord: HexCoord::new(2, 2),
                item: ToolItemId::Pen,
            }],
        };
        ToolbarLayout::normalize_toolbar(&mut tb2);
        // min_row = 2 -> row_shift = 2 (even!) -> row becomes 0
        assert_eq!(tb2.cells[0].coord, HexCoord::new(0, 0));
    }

    #[test]
    fn v3_save_load_roundtrip_and_legacy_fallback() {
        let mut layout = ToolbarLayout::default();
        let custom = layout.add_custom_color(0xab12ef, 1);
        let split_id = layout.split_item_to_new_toolbar(ToolItemId::Debug, 420, 88);
        layout.toggle_orientation(split_id);
        layout.set_position(1, 32, 48);
        layout.hide_item(ToolItemId::Fullscreen);
        layout.place_item_at(ToolItemId::Theme, 1, HexCoord::new(9, 1));

        let serialized = layout.to_conf_string();
        assert!(serialized
            .lines()
            .all(|l| l.starts_with("v3;") || l.starts_with("v3hidden;")));
        let parsed = ToolbarLayout::from_conf_str(&serialized);
        assert_eq!(parsed, layout);
        assert!(parsed.toolbars[0].cells.iter().any(|c| c.item == custom));
        assert_eq!(parsed.hidden_items, vec![ToolItemId::Fullscreen]);

        let unique = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let temp_path = std::env::temp_dir().join(format!("brainstorm_tb_v3_test_{unique}.conf"));
        layout.save_to_path(&temp_path);
        let loaded = ToolbarLayout::load_from_path(&temp_path);
        let _ = std::fs::remove_file(&temp_path);
        assert_eq!(loaded, layout);

        // Legacy v2 / v1 formats must fall back to default layout
        let legacy_v2 = "v2;16;12;h;Pen,Eraser|ColorBlack,ColorCustom\n";
        assert_eq!(
            ToolbarLayout::from_conf_str(legacy_v2),
            ToolbarLayout::default()
        );
    }

    #[test]
    fn drag_handle_slot_is_adjacent_to_top_left_existing_tile() {
        let tb = ToolbarConfig {
            id: 1,
            x: 0,
            y: 0,
            vertical: false,
            cells: vec![
                HexCell {
                    coord: HexCoord::new(2, 0),
                    item: ToolItemId::Pen,
                },
                HexCell {
                    coord: HexCoord::new(0, 1),
                    item: ToolItemId::Eraser,
                },
            ],
        };
        let handle = drag_handle_slot(&tb);
        assert_eq!(handle, HexCoord::new(1, 0));
        assert!(hex_neighbors(HexCoord::new(2, 0)).contains(&handle));
    }

    #[test]
    fn network_item_token_and_migration_into_last_toolbar() {
        assert_eq!(ToolItemId::Network.as_token(), "Network");
        assert_eq!(ToolItemId::from_token("Network"), Some(ToolItemId::Network));
        assert_eq!(ToolItemId::from_token("Insert"), None);

        let def = ToolbarLayout::default();
        assert_eq!(
            find_item(&def.toolbars[1], ToolItemId::Network),
            Some(HexCoord::new(5, 0))
        );

        let old_conf = "\
v3;16;12;h;0:0:Pen,1:0:Eraser
v3;460;12;h;0:0:Open,1:0:Save,2:0:Insert,3:0:Theme,4:0:Fullscreen,5:0:Debug
";
        let mut layout = ToolbarLayout::from_conf_str(old_conf);
        assert_eq!(layout.toolbars[1].cells.len(), 5);
        assert_eq!(find_item(&layout.toolbars[1], ToolItemId::Network), None);
        layout.ensure_item_in_last_toolbar(ToolItemId::Network);
        assert_eq!(
            find_item(&layout.toolbars[1], ToolItemId::Network),
            Some(HexCoord::new(6, 0))
        );

        // If Network is hidden, migration must not re-add it
        let hidden_conf = "\
v3;16;12;h;0:0:Pen
v3hidden;Network
";
        let mut hidden_layout = ToolbarLayout::from_conf_str(hidden_conf);
        hidden_layout.ensure_item_in_last_toolbar(ToolItemId::Network);
        assert_eq!(
            find_item(&hidden_layout.toolbars[0], ToolItemId::Network),
            None
        );
        assert_eq!(hidden_layout.hidden_items, vec![ToolItemId::Network]);
    }

    #[test]
    fn delete_color_item_removes_color_and_rejects_non_color() {
        let mut layout = ToolbarLayout::default();
        let snapshot_before = layout.clone();

        // Non-color tiles must be rejected without modifying the layout
        assert!(!layout.delete_color_item(ToolItemId::Pen));
        assert!(!layout.delete_color_item(ToolItemId::ColorAdd));
        assert_eq!(layout, snapshot_before);

        // Custom color in toolbar is removed
        let custom = layout.add_custom_color(0x33aa77, 1);
        assert!(find_item(&layout.toolbars[0], custom).is_some());
        assert!(layout.delete_color_item(custom));
        assert_eq!(find_item(&layout.toolbars[0], custom), None);
        assert!(!layout.delete_color_item(custom));

        // Preset Color* tile in toolbar is removed
        assert!(find_item(&layout.toolbars[0], ToolItemId::ColorRed).is_some());
        assert!(layout.delete_color_item(ToolItemId::ColorRed));
        assert_eq!(find_item(&layout.toolbars[0], ToolItemId::ColorRed), None);

        // Hidden color tile is also removed from hidden_items
        layout.hide_item(ToolItemId::ColorBlue);
        assert!(layout.hidden_items.contains(&ToolItemId::ColorBlue));
        assert!(layout.delete_color_item(ToolItemId::ColorBlue));
        assert!(!layout.hidden_items.contains(&ToolItemId::ColorBlue));

        // Deleting sole color tile in a split toolbar removes the empty toolbar
        let split_id = layout.split_item_to_new_toolbar(ToolItemId::ColorGreen, 300, 200);
        assert!(layout.toolbars.iter().any(|tb| tb.id == split_id));
        assert!(layout.delete_color_item(ToolItemId::ColorGreen));
        assert!(!layout.toolbars.iter().any(|tb| tb.id == split_id));
    }
}
