pub mod storage;

#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct WorldPoint {
    pub x: f64,
    pub y: f64,
}

impl WorldPoint {
    pub fn new(x: f64, y: f64) -> Self {
        Self { x, y }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct BBox {
    pub min_x: f64,
    pub min_y: f64,
    pub max_x: f64,
    pub max_y: f64,
}

impl BBox {
    pub fn from_point(p: WorldPoint) -> Self {
        Self {
            min_x: p.x,
            min_y: p.y,
            max_x: p.x,
            max_y: p.y,
        }
    }

    pub fn expand_point(&mut self, p: WorldPoint) {
        if p.x < self.min_x {
            self.min_x = p.x;
        }
        if p.x > self.max_x {
            self.max_x = p.x;
        }
        if p.y < self.min_y {
            self.min_y = p.y;
        }
        if p.y > self.max_y {
            self.max_y = p.y;
        }
    }

    pub fn intersects(&self, other: &BBox) -> bool {
        self.min_x <= other.max_x
            && self.max_x >= other.min_x
            && self.min_y <= other.max_y
            && self.max_y >= other.min_y
    }

    pub fn width(&self) -> f64 {
        self.max_x - self.min_x
    }

    pub fn height(&self) -> f64 {
        self.max_y - self.min_y
    }

    pub fn center(&self) -> WorldPoint {
        WorldPoint {
            x: (self.min_x + self.max_x) * 0.5,
            y: (self.min_y + self.max_y) * 0.5,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct StrokePoint {
    pub pos: WorldPoint,
    pub pressure: f32,
}

impl StrokePoint {
    pub fn new(pos: WorldPoint, pressure: f32) -> Self {
        Self {
            pos,
            pressure: pressure.clamp(0.0, 1.0),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct StrokeRTreeEntry {
    pub id: u64,
    pub slot: usize,
    pub min: [f64; 2],
    pub max: [f64; 2],
}

impl rstar::RTreeObject for StrokeRTreeEntry {
    type Envelope = rstar::AABB<[f64; 2]>;

    fn envelope(&self) -> Self::Envelope {
        rstar::AABB::from_corners(self.min, self.max)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct StrokeColor {
    pub r: f32,
    pub g: f32,
    pub b: f32,
}

impl StrokeColor {
    pub const BLACK: Self = Self {
        r: 0.10,
        g: 0.10,
        b: 0.10,
    };
    pub const BLUE: Self = Self {
        r: 0.11,
        g: 0.37,
        b: 0.84,
    };
    pub const RED: Self = Self {
        r: 0.85,
        g: 0.17,
        b: 0.17,
    };
    pub const GREEN: Self = Self {
        r: 0.12,
        g: 0.55,
        b: 0.27,
    };
    pub const ORANGE: Self = Self {
        r: 0.91,
        g: 0.48,
        b: 0.08,
    };
    pub const PURPLE: Self = Self {
        r: 0.49,
        g: 0.23,
        b: 0.93,
    };

    pub const fn new(r: f32, g: f32, b: f32) -> Self {
        Self { r, g, b }
    }
}

impl Default for StrokeColor {
    fn default() -> Self {
        Self::BLACK
    }
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Stroke {
    pub id: u64,
    pub points: Vec<StrokePoint>,
    pub base_width: f64,
    pub color: StrokeColor,
    pub bounds: Option<BBox>,
}

impl Stroke {
    pub fn new(base_width: f64) -> Self {
        Self::with_color(base_width, StrokeColor::default())
    }

    pub fn with_color(base_width: f64, color: StrokeColor) -> Self {
        Self {
            id: 0,
            points: Vec::new(),
            base_width,
            color,
            bounds: None,
        }
    }

    pub fn push_point(&mut self, pos: WorldPoint, pressure: f32) {
        let pt = StrokePoint::new(pos, pressure);
        self.points.push(pt);
        if let Some(b) = &mut self.bounds {
            b.expand_point(pos);
        } else {
            self.bounds = Some(BBox::from_point(pos));
        }
    }

    pub fn hit_test(&self, pos: WorldPoint, eraser_radius: f64) -> bool {
        let Some(bounds) = self.bounds else {
            return false;
        };
        let max_stroke_r = 0.75 * self.base_width;
        let reach = eraser_radius + max_stroke_r;
        if pos.x < bounds.min_x - reach
            || pos.x > bounds.max_x + reach
            || pos.y < bounds.min_y - reach
            || pos.y > bounds.max_y + reach
        {
            return false;
        }

        if self.points.len() == 1 {
            let pt = self.points[0];
            let stroke_r = 0.5 * self.base_width * (0.2 + 1.3 * pt.pressure as f64);
            let dist = (pos.x - pt.pos.x).hypot(pos.y - pt.pos.y);
            return dist <= eraser_radius + stroke_r;
        }

        for seg in self.points.windows(2) {
            let p0 = seg[0];
            let p1 = seg[1];
            let dx = p1.pos.x - p0.pos.x;
            let dy = p1.pos.y - p0.pos.y;
            let len_sq = dx * dx + dy * dy;
            let t = if len_sq <= f64::EPSILON {
                0.0
            } else {
                (((pos.x - p0.pos.x) * dx + (pos.y - p0.pos.y) * dy) / len_sq).clamp(0.0, 1.0)
            };
            let proj_x = p0.pos.x + t * dx;
            let proj_y = p0.pos.y + t * dy;
            let dist = (pos.x - proj_x).hypot(pos.y - proj_y);
            let pressure = p0.pressure as f64 + t * (p1.pressure as f64 - p0.pressure as f64);
            let stroke_r = 0.5 * self.base_width * (0.2 + 1.3 * pressure);
            if dist <= eraser_radius + stroke_r {
                return true;
            }
        }

        false
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Camera {
    pub center: WorldPoint,
    pub zoom: f64,
}

impl Default for Camera {
    fn default() -> Self {
        Self {
            center: WorldPoint { x: 0.0, y: 0.0 },
            zoom: 1.0,
        }
    }
}

impl Camera {
    pub const MIN_ZOOM: f64 = 1e-5;
    pub const MAX_ZOOM: f64 = 1e7;

    pub fn new(center: WorldPoint, zoom: f64) -> Self {
        Self {
            center,
            zoom: zoom.clamp(Self::MIN_ZOOM, Self::MAX_ZOOM),
        }
    }

    pub fn reset(&mut self) {
        self.center = WorldPoint { x: 0.0, y: 0.0 };
        self.zoom = 1.0;
    }

    pub fn pan_screen_delta(&mut self, dx_screen: f64, dy_screen: f64) {
        self.center.x -= dx_screen / self.zoom;
        self.center.y -= dy_screen / self.zoom;
    }

    pub fn zoom_at_screen_point(&mut self, factor: f64, sx: f64, sy: f64, vw: f64, vh: f64) {
        let world_before = self.screen_to_world(sx, sy, vw, vh);
        self.zoom = (self.zoom * factor).clamp(Self::MIN_ZOOM, Self::MAX_ZOOM);
        self.center.x = world_before.x - (sx - vw * 0.5) / self.zoom;
        self.center.y = world_before.y - (sy - vh * 0.5) / self.zoom;
    }

    pub fn visible_world_bounds(&self, vw: f64, vh: f64) -> BBox {
        let top_left = self.screen_to_world(0.0, 0.0, vw, vh);
        let bottom_right = self.screen_to_world(vw, vh, vw, vh);
        BBox {
            min_x: top_left.x.min(bottom_right.x),
            min_y: top_left.y.min(bottom_right.y),
            max_x: top_left.x.max(bottom_right.x),
            max_y: top_left.y.max(bottom_right.y),
        }
    }

    pub fn screen_to_world(
        &self,
        screen_x: f64,
        screen_y: f64,
        viewport_w: f64,
        viewport_h: f64,
    ) -> WorldPoint {
        let half_w = viewport_w * 0.5;
        let half_h = viewport_h * 0.5;

        // Screen offset from center
        let dx = screen_x - half_w;
        let dy = screen_y - half_h;

        // Convert to world coordinates relative to camera center
        let wx = self.center.x + dx / self.zoom;
        let wy = self.center.y + dy / self.zoom;

        WorldPoint { x: wx, y: wy }
    }

    pub fn world_to_screen(
        &self,
        world: WorldPoint,
        viewport_w: f64,
        viewport_h: f64,
    ) -> (f64, f64) {
        let half_w = viewport_w * 0.5;
        let half_h = viewport_h * 0.5;

        let dx = (world.x - self.center.x) * self.zoom;
        let dy = (world.y - self.center.y) * self.zoom;

        let sx = half_w + dx;
        let sy = half_h + dy;

        (sx, sy)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum MediaKind {
    Image,
    PdfPage { page_index: u32 }, // 1-based page index
}

#[derive(Debug, Clone, PartialEq)]
pub struct MediaAsset {
    pub id: u64,
    pub mime: String,
    pub data: Vec<u8>,
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct MediaItem {
    pub id: u64,
    pub asset_id: u64,
    pub kind: MediaKind,
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
    pub rotation: f64,
}

impl MediaItem {
    pub fn center(&self) -> WorldPoint {
        WorldPoint::new(self.x + self.width * 0.5, self.y + self.height * 0.5)
    }

    pub fn corners_world(&self) -> [WorldPoint; 4] {
        if self.rotation == 0.0 {
            return [
                WorldPoint::new(self.x, self.y),
                WorldPoint::new(self.x + self.width, self.y),
                WorldPoint::new(self.x + self.width, self.y + self.height),
                WorldPoint::new(self.x, self.y + self.height),
            ];
        }
        let center = self.center();
        let hw = self.width * 0.5;
        let hh = self.height * 0.5;
        let (sin_r, cos_r) = self.rotation.sin_cos();
        let rotate = |lx: f64, ly: f64| {
            WorldPoint::new(
                center.x + lx * cos_r - ly * sin_r,
                center.y + lx * sin_r + ly * cos_r,
            )
        };
        [
            rotate(-hw, -hh),
            rotate(hw, -hh),
            rotate(hw, hh),
            rotate(-hw, hh),
        ]
    }

    pub fn bounds(&self) -> BBox {
        if self.rotation == 0.0 {
            return BBox {
                min_x: self.x,
                min_y: self.y,
                max_x: self.x + self.width,
                max_y: self.y + self.height,
            };
        }
        let corners = self.corners_world();
        let mut bbox = BBox::from_point(corners[0]);
        for &corner in &corners[1..] {
            bbox.expand_point(corner);
        }
        bbox
    }

    pub fn contains_world_point(&self, p: WorldPoint) -> bool {
        let hw = self.width * 0.5;
        let hh = self.height * 0.5;
        if hw < 0.0 || hh < 0.0 {
            return false;
        }
        let center = self.center();
        let dx = p.x - center.x;
        let dy = p.y - center.y;
        let (lx, ly) = if self.rotation == 0.0 {
            (dx, dy)
        } else {
            let (sin_r, cos_r) = self.rotation.sin_cos();
            (dx * cos_r + dy * sin_r, -dx * sin_r + dy * cos_r)
        };
        lx >= -hw && lx <= hw && ly >= -hh && ly <= hh
    }
}

#[derive(Debug, Clone)]
pub enum HistoryDelta {
    AddStrokes(Vec<Stroke>),
    RemoveStrokes(Vec<u64>),
    AddMediaItems(Vec<MediaItem>),
    RemoveMediaItems(Vec<u64>),
    TransformMedia(MediaItem),
    ClearAll,
    RestoreAll,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub(crate) enum UndoAction {
    AddStroke(Stroke),
    EraseStrokes(Vec<Stroke>),
    AddMediaItems(Vec<MediaItem>),
    TransformMedia {
        before: MediaItem,
        after: MediaItem,
    },
    RemoveMediaItem(MediaItem),
    Clear {
        strokes: Vec<Stroke>,
        media_items: Vec<MediaItem>,
    },
}

#[derive(Debug, Clone)]
pub struct CanvasState {
    pub strokes: Vec<Option<Stroke>>,
    pub rtree: rstar::RTree<StrokeRTreeEntry>,
    pub active_count: usize,
    pub next_id: u64,
    id_prefix: u64,
    pub active_stroke: Option<Stroke>,
    pub camera: Camera,
    media_assets: Vec<MediaAsset>,
    media_items: Vec<MediaItem>,
    next_media_asset_id: u64,
    next_media_item_id: u64,
    undo_stack: Vec<UndoAction>,
    redo_stack: Vec<UndoAction>,
    pending_erase: Option<Vec<Stroke>>,
}

impl Default for CanvasState {
    fn default() -> Self {
        Self {
            strokes: Vec::new(),
            rtree: rstar::RTree::new(),
            active_count: 0,
            next_id: 0,
            id_prefix: 0,
            active_stroke: None,
            camera: Camera::default(),
            media_assets: Vec::new(),
            media_items: Vec::new(),
            next_media_asset_id: 1,
            next_media_item_id: 1,
            undo_stack: Vec::new(),
            redo_stack: Vec::new(),
            pending_erase: None,
        }
    }
}

impl CanvasState {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn stroke_count(&self) -> usize {
        self.active_count
    }

    pub fn from_loaded(strokes: Vec<Stroke>, camera: Camera) -> Self {
        Self::from_loaded_with_media(strokes, Vec::new(), Vec::new(), camera)
    }

    pub fn from_loaded_with_media(
        strokes: Vec<Stroke>,
        media_assets: Vec<MediaAsset>,
        media_items: Vec<MediaItem>,
        camera: Camera,
    ) -> Self {
        let mut max_id = 0_u64;
        let mut slots = Vec::with_capacity(strokes.len());
        let mut entries = Vec::with_capacity(strokes.len());

        for (slot, stroke) in strokes.into_iter().enumerate() {
            max_id = max_id.max(stroke.id);
            entries.push(Self::rtree_entry_for_stroke(&stroke, slot));
            slots.push(Some(stroke));
        }

        let max_asset_id = media_assets.iter().map(|a| a.id).max().unwrap_or(0);
        let max_item_id = media_items.iter().map(|m| m.id).max().unwrap_or(0);

        let active_count = slots.len();
        let next_id = max_id.saturating_add(1);
        let next_media_asset_id = max_asset_id.saturating_add(1).max(1);
        let next_media_item_id = max_item_id.saturating_add(1).max(1);
        let rtree = rstar::RTree::bulk_load(entries);

        Self {
            strokes: slots,
            rtree,
            active_count,
            next_id,
            id_prefix: 0,
            active_stroke: None,
            camera,
            media_assets,
            media_items,
            next_media_asset_id,
            next_media_item_id,
            undo_stack: Vec::new(),
            redo_stack: Vec::new(),
            pending_erase: None,
        }
    }

    pub fn set_peer_id_prefix(&mut self, peer_id: u32) {
        self.id_prefix = (peer_id as u64) << 32;
    }

    fn allocate_seq(counter: &mut u64, prefix: u64) -> u64 {
        if prefix == 0 {
            if *counter == 0 {
                *counter = 1;
            }
            let id = *counter;
            *counter += 1;
            return id;
        }
        let mut seq = *counter & 0xFFFF_FFFF;
        if seq == 0 {
            seq = 1;
        }
        let next_seq = seq.wrapping_add(1) & 0xFFFF_FFFF;
        *counter = if next_seq == 0 { 1 } else { next_seq };
        prefix | seq
    }

    fn bump_counter_for_id(counter: &mut u64, id: u64, prefix: u64) {
        if (id & 0xFFFF_FFFF_0000_0000) != prefix {
            return;
        }
        if prefix == 0 {
            *counter = (*counter).max(id.saturating_add(1));
        } else {
            let next_seq = (id & 0xFFFF_FFFF).saturating_add(1) & 0xFFFF_FFFF;
            *counter = (*counter & 0xFFFF_FFFF).max(next_seq);
        }
    }

    pub fn media_items(&self) -> &[MediaItem] {
        &self.media_items
    }

    pub fn media_item(&self, id: u64) -> Option<&MediaItem> {
        self.media_items.iter().find(|m| m.id == id)
    }

    pub fn media_item_mut(&mut self, id: u64) -> Option<&mut MediaItem> {
        self.media_items.iter_mut().find(|m| m.id == id)
    }

    pub fn hit_test_media(&self, world_pt: WorldPoint) -> Option<u64> {
        self.media_items
            .iter()
            .rev()
            .find(|item| item.contains_world_point(world_pt))
            .map(|item| item.id)
    }

    pub fn media_assets(&self) -> &[MediaAsset] {
        &self.media_assets
    }

    pub fn media_asset(&self, id: u64) -> Option<&MediaAsset> {
        self.media_assets.iter().find(|a| a.id == id)
    }

    pub fn add_media_asset(&mut self, mime: String, data: Vec<u8>) -> u64 {
        let id = Self::allocate_seq(&mut self.next_media_asset_id, self.id_prefix);
        self.media_assets.push(MediaAsset { id, mime, data });
        id
    }

    pub fn add_media_items_with_undo(
        &mut self,
        items: Vec<(u64, MediaKind, f64, f64, f64, f64)>,
    ) -> Vec<u64> {
        if items.is_empty() {
            return Vec::new();
        }
        let mut created_items = Vec::with_capacity(items.len());
        let mut created_ids = Vec::with_capacity(items.len());
        for (asset_id, kind, x, y, width, height) in items {
            let id = Self::allocate_seq(&mut self.next_media_item_id, self.id_prefix);
            created_ids.push(id);
            created_items.push(MediaItem {
                id,
                asset_id,
                kind,
                x,
                y,
                width,
                height,
                rotation: 0.0,
            });
        }
        self.media_items.extend(created_items.iter().cloned());
        self.undo_stack
            .push(UndoAction::AddMediaItems(created_items));
        self.redo_stack.clear();
        created_ids
    }

    pub fn record_media_transform_undo(&mut self, before: MediaItem, after: MediaItem) {
        self.undo_stack
            .push(UndoAction::TransformMedia { before, after });
        self.redo_stack.clear();
    }

    pub fn remove_media_item_with_undo(&mut self, id: u64) -> bool {
        let Some(pos) = self.media_items.iter().position(|m| m.id == id) else {
            return false;
        };
        let item = self.media_items.remove(pos);
        self.undo_stack.push(UndoAction::RemoveMediaItem(item));
        self.redo_stack.clear();
        true
    }

    fn rtree_entry_for_stroke(stroke: &Stroke, slot: usize) -> StrokeRTreeEntry {
        let bounds = stroke.bounds.unwrap_or(BBox {
            min_x: 0.0,
            min_y: 0.0,
            max_x: 0.0,
            max_y: 0.0,
        });
        let margin = stroke.base_width * 2.0;
        let min = [bounds.min_x - margin, bounds.min_y - margin];
        let max = [bounds.max_x + margin, bounds.max_y + margin];
        StrokeRTreeEntry {
            id: stroke.id,
            slot,
            min,
            max,
        }
    }

    pub fn strokes_iter(&self) -> impl Iterator<Item = &Stroke> {
        self.strokes.iter().flatten()
    }

    fn allocate_id(&mut self) -> u64 {
        Self::allocate_seq(&mut self.next_id, self.id_prefix)
    }

    fn insert_stroke_with_id(&mut self, stroke: Stroke) {
        let id = stroke.id;
        Self::bump_counter_for_id(&mut self.next_id, id, self.id_prefix);

        // Find empty slot or push
        let slot = if let Some(idx) = self.strokes.iter().position(|s| s.is_none()) {
            let entry = Self::rtree_entry_for_stroke(&stroke, idx);
            self.strokes[idx] = Some(stroke);
            self.rtree.insert(entry);
            idx
        } else {
            let idx = self.strokes.len();
            let entry = Self::rtree_entry_for_stroke(&stroke, idx);
            self.strokes.push(Some(stroke));
            self.rtree.insert(entry);
            idx
        };

        let _ = slot;
        self.active_count += 1;
    }

    pub fn add_completed_stroke(&mut self, mut stroke: Stroke) -> u64 {
        if stroke.points.is_empty() {
            return 0;
        }
        let id = self.allocate_id();
        stroke.id = id;
        let saved = stroke.clone();
        self.insert_stroke_with_id(stroke);
        self.undo_stack.push(UndoAction::AddStroke(saved));
        self.redo_stack.clear();
        id
    }

    pub fn begin_stroke(&mut self, base_width: f64, pos: WorldPoint, pressure: f32) {
        self.begin_stroke_colored(base_width, StrokeColor::default(), pos, pressure);
    }

    pub fn begin_stroke_colored(
        &mut self,
        base_width: f64,
        color: StrokeColor,
        pos: WorldPoint,
        pressure: f32,
    ) {
        let mut stroke = Stroke::with_color(base_width, color);
        stroke.push_point(pos, pressure);
        self.active_stroke = Some(stroke);
    }

    pub fn append_point(&mut self, pos: WorldPoint, pressure: f32) {
        if let Some(stroke) = &mut self.active_stroke {
            stroke.push_point(pos, pressure);
        }
    }

    pub fn end_stroke(&mut self) {
        let _ = self.end_stroke_returning();
    }

    pub fn end_stroke_returning(&mut self) -> Option<Stroke> {
        let stroke = self.active_stroke.take()?;
        let id = self.add_completed_stroke(stroke);
        if id == 0 {
            return None;
        }
        self.stroke_by_id(id).cloned()
    }

    pub fn begin_erase(&mut self) {
        self.pending_erase = Some(Vec::new());
    }

    pub fn erase_at(&mut self, pos: WorldPoint, radius_world: f64) -> usize {
        let env = rstar::AABB::from_corners(
            [pos.x - radius_world, pos.y - radius_world],
            [pos.x + radius_world, pos.y + radius_world],
        );

        let hit_ids: Vec<u64> = self
            .rtree
            .locate_in_envelope_intersecting(&env)
            .filter_map(|entry| {
                let stroke = self.strokes.get(entry.slot).and_then(|s| s.as_ref())?;
                if stroke.hit_test(pos, radius_world) {
                    Some(entry.id)
                } else {
                    None
                }
            })
            .collect();

        let mut erased_count = 0;
        for id in hit_ids {
            if let Some(removed) = self.remove_stroke(id) {
                erased_count += 1;
                if let Some(batch) = &mut self.pending_erase {
                    batch.push(removed);
                } else {
                    self.undo_stack
                        .push(UndoAction::EraseStrokes(vec![removed]));
                    self.redo_stack.clear();
                }
            }
        }
        erased_count
    }

    pub fn end_erase(&mut self) {
        let _ = self.end_erase_returning();
    }

    pub fn end_erase_returning(&mut self) -> Vec<u64> {
        let Some(batch) = self.pending_erase.take() else {
            return Vec::new();
        };
        if batch.is_empty() {
            return Vec::new();
        }
        let ids: Vec<u64> = batch.iter().map(|s| s.id).collect();
        self.undo_stack.push(UndoAction::EraseStrokes(batch));
        self.redo_stack.clear();
        ids
    }

    pub fn stroke_by_id(&self, id: u64) -> Option<&Stroke> {
        self.strokes.iter().flatten().find(|s| s.id == id)
    }

    pub fn apply_remote_stroke(&mut self, stroke: Stroke) {
        if stroke.points.is_empty() || self.stroke_by_id(stroke.id).is_some() {
            return;
        }
        self.insert_stroke_with_id(stroke);
    }

    pub fn apply_remote_remove_strokes(&mut self, ids: &[u64]) {
        for &id in ids {
            self.remove_stroke(id);
        }
    }

    pub fn apply_remote_media_asset(&mut self, asset: MediaAsset) {
        if self.media_asset(asset.id).is_some() {
            return;
        }
        Self::bump_counter_for_id(&mut self.next_media_asset_id, asset.id, self.id_prefix);
        self.media_assets.push(asset);
    }

    pub fn apply_remote_media_items(&mut self, items: Vec<MediaItem>) {
        for item in items {
            if self.media_item(item.id).is_none() {
                Self::bump_counter_for_id(&mut self.next_media_item_id, item.id, self.id_prefix);
                self.media_items.push(item);
            }
        }
    }

    pub fn apply_remote_transform_media(&mut self, updated: MediaItem) {
        if let Some(item) = self.media_item_mut(updated.id) {
            item.x = updated.x;
            item.y = updated.y;
            item.width = updated.width;
            item.height = updated.height;
            item.rotation = updated.rotation;
        }
    }

    pub fn apply_remote_remove_media(&mut self, id: u64) {
        self.media_items.retain(|m| m.id != id);
    }

    pub fn apply_remote_clear(&mut self) {
        self.strokes.clear();
        self.rtree = rstar::RTree::new();
        self.active_count = 0;
        self.media_items.clear();
        self.active_stroke = None;
        self.pending_erase = None;
    }

    pub fn remove_stroke(&mut self, id: u64) -> Option<Stroke> {
        // Find entry in rtree matching id
        let entry = self.rtree.iter().find(|e| e.id == id).copied();

        if let Some(entry) = entry {
            self.rtree.remove(&entry);
            if entry.slot < self.strokes.len() {
                let stroke = self.strokes[entry.slot].take();
                if stroke.is_some() {
                    self.active_count = self.active_count.saturating_sub(1);
                }
                return stroke;
            }
        }
        None
    }

    pub fn clear(&mut self) {
        let cleared_strokes: Vec<Stroke> =
            self.strokes.iter_mut().filter_map(Option::take).collect();
        let cleared_media = std::mem::take(&mut self.media_items);
        self.rtree = rstar::RTree::new();
        self.active_count = 0;
        self.active_stroke = None;
        self.pending_erase = None;
        if !cleared_strokes.is_empty() || !cleared_media.is_empty() {
            self.undo_stack.push(UndoAction::Clear {
                strokes: cleared_strokes,
                media_items: cleared_media,
            });
            self.redo_stack.clear();
        }
    }

    pub fn can_undo(&self) -> bool {
        !self.undo_stack.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo_stack.is_empty()
    }

    pub(crate) fn undo_stack(&self) -> &[UndoAction] {
        &self.undo_stack
    }

    pub(crate) fn redo_stack(&self) -> &[UndoAction] {
        &self.redo_stack
    }

    pub(crate) fn referenced_media_asset_ids(&self) -> std::collections::HashSet<u64> {
        let mut ids: std::collections::HashSet<u64> =
            self.media_items.iter().map(|m| m.asset_id).collect();
        for action in self.undo_stack.iter().chain(self.redo_stack.iter()) {
            match action {
                UndoAction::AddStroke(_) | UndoAction::EraseStrokes(_) => {}
                UndoAction::AddMediaItems(items) => {
                    ids.extend(items.iter().map(|m| m.asset_id));
                }
                UndoAction::TransformMedia { before, after } => {
                    ids.insert(before.asset_id);
                    ids.insert(after.asset_id);
                }
                UndoAction::RemoveMediaItem(item) => {
                    ids.insert(item.asset_id);
                }
                UndoAction::Clear { media_items, .. } => {
                    ids.extend(media_items.iter().map(|m| m.asset_id));
                }
            }
        }
        ids
    }

    pub(crate) fn set_history_stacks(&mut self, undo: Vec<UndoAction>, redo: Vec<UndoAction>) {
        for action in undo.iter().chain(redo.iter()) {
            match action {
                UndoAction::AddStroke(s) => {
                    Self::bump_counter_for_id(&mut self.next_id, s.id, self.id_prefix);
                }
                UndoAction::EraseStrokes(strokes) => {
                    for s in strokes {
                        Self::bump_counter_for_id(&mut self.next_id, s.id, self.id_prefix);
                    }
                }
                UndoAction::AddMediaItems(items) => {
                    for item in items {
                        Self::bump_counter_for_id(
                            &mut self.next_media_item_id,
                            item.id,
                            self.id_prefix,
                        );
                        Self::bump_counter_for_id(
                            &mut self.next_media_asset_id,
                            item.asset_id,
                            self.id_prefix,
                        );
                    }
                }
                UndoAction::TransformMedia { before, after } => {
                    for item in [before, after] {
                        Self::bump_counter_for_id(
                            &mut self.next_media_item_id,
                            item.id,
                            self.id_prefix,
                        );
                        Self::bump_counter_for_id(
                            &mut self.next_media_asset_id,
                            item.asset_id,
                            self.id_prefix,
                        );
                    }
                }
                UndoAction::RemoveMediaItem(item) => {
                    Self::bump_counter_for_id(
                        &mut self.next_media_item_id,
                        item.id,
                        self.id_prefix,
                    );
                    Self::bump_counter_for_id(
                        &mut self.next_media_asset_id,
                        item.asset_id,
                        self.id_prefix,
                    );
                }
                UndoAction::Clear {
                    strokes,
                    media_items,
                } => {
                    for s in strokes {
                        Self::bump_counter_for_id(&mut self.next_id, s.id, self.id_prefix);
                    }
                    for item in media_items {
                        Self::bump_counter_for_id(
                            &mut self.next_media_item_id,
                            item.id,
                            self.id_prefix,
                        );
                        Self::bump_counter_for_id(
                            &mut self.next_media_asset_id,
                            item.asset_id,
                            self.id_prefix,
                        );
                    }
                }
            }
        }
        self.undo_stack = undo;
        self.redo_stack = redo;
    }

    fn remove_media_items(&mut self, items: &[MediaItem]) {
        self.media_items
            .retain(|existing| !items.iter().any(|target| target.id == existing.id));
    }

    fn restore_media_items(&mut self, items: &[MediaItem]) {
        for item in items {
            Self::bump_counter_for_id(&mut self.next_media_item_id, item.id, self.id_prefix);
        }
        self.media_items.extend(items.iter().cloned());
    }

    pub fn undo(&mut self) -> bool {
        self.undo_with_delta().is_some()
    }

    pub fn undo_with_delta(&mut self) -> Option<HistoryDelta> {
        let action = self.undo_stack.pop()?;
        let delta = match action {
            UndoAction::AddStroke(stroke) => {
                let id = stroke.id;
                self.remove_stroke(id);
                self.redo_stack.push(UndoAction::AddStroke(stroke));
                HistoryDelta::RemoveStrokes(vec![id])
            }
            UndoAction::EraseStrokes(strokes) => {
                for s in &strokes {
                    self.insert_stroke_with_id(s.clone());
                }
                let delta = HistoryDelta::AddStrokes(strokes.clone());
                self.redo_stack.push(UndoAction::EraseStrokes(strokes));
                delta
            }
            UndoAction::AddMediaItems(items) => {
                let ids: Vec<u64> = items.iter().map(|i| i.id).collect();
                self.remove_media_items(&items);
                self.redo_stack.push(UndoAction::AddMediaItems(items));
                HistoryDelta::RemoveMediaItems(ids)
            }
            UndoAction::TransformMedia { before, after } => {
                if let Some(item) = self.media_item_mut(after.id) {
                    *item = before.clone();
                }
                let delta = HistoryDelta::TransformMedia(before.clone());
                self.redo_stack
                    .push(UndoAction::TransformMedia { before, after });
                delta
            }
            UndoAction::RemoveMediaItem(item) => {
                self.restore_media_items(std::slice::from_ref(&item));
                let delta = HistoryDelta::AddMediaItems(vec![item.clone()]);
                self.redo_stack.push(UndoAction::RemoveMediaItem(item));
                delta
            }
            UndoAction::Clear {
                strokes,
                media_items,
            } => {
                for s in &strokes {
                    self.insert_stroke_with_id(s.clone());
                }
                self.restore_media_items(&media_items);
                self.redo_stack.push(UndoAction::Clear {
                    strokes,
                    media_items,
                });
                HistoryDelta::RestoreAll
            }
        };
        Some(delta)
    }

    pub fn redo(&mut self) -> bool {
        self.redo_with_delta().is_some()
    }

    pub fn redo_with_delta(&mut self) -> Option<HistoryDelta> {
        let action = self.redo_stack.pop()?;
        let delta = match action {
            UndoAction::AddStroke(stroke) => {
                self.insert_stroke_with_id(stroke.clone());
                let delta = HistoryDelta::AddStrokes(vec![stroke.clone()]);
                self.undo_stack.push(UndoAction::AddStroke(stroke));
                delta
            }
            UndoAction::EraseStrokes(strokes) => {
                let ids: Vec<u64> = strokes.iter().map(|s| s.id).collect();
                for s in &strokes {
                    self.remove_stroke(s.id);
                }
                self.undo_stack.push(UndoAction::EraseStrokes(strokes));
                HistoryDelta::RemoveStrokes(ids)
            }
            UndoAction::AddMediaItems(items) => {
                self.restore_media_items(&items);
                let delta = HistoryDelta::AddMediaItems(items.clone());
                self.undo_stack.push(UndoAction::AddMediaItems(items));
                delta
            }
            UndoAction::TransformMedia { before, after } => {
                if let Some(item) = self.media_item_mut(before.id) {
                    *item = after.clone();
                }
                let delta = HistoryDelta::TransformMedia(after.clone());
                self.undo_stack
                    .push(UndoAction::TransformMedia { before, after });
                delta
            }
            UndoAction::RemoveMediaItem(item) => {
                let id = item.id;
                self.remove_media_items(std::slice::from_ref(&item));
                self.undo_stack.push(UndoAction::RemoveMediaItem(item));
                HistoryDelta::RemoveMediaItems(vec![id])
            }
            UndoAction::Clear {
                strokes,
                media_items,
            } => {
                for s in &strokes {
                    self.remove_stroke(s.id);
                }
                self.remove_media_items(&media_items);
                self.undo_stack.push(UndoAction::Clear {
                    strokes,
                    media_items,
                });
                HistoryDelta::ClearAll
            }
        };
        Some(delta)
    }

    pub fn query_viewport(&self, viewport: BBox) -> impl Iterator<Item = &Stroke> {
        let env = rstar::AABB::from_corners(
            [viewport.min_x, viewport.min_y],
            [viewport.max_x, viewport.max_y],
        );
        self.rtree
            .locate_in_envelope_intersecting(&env)
            .filter_map(move |entry| self.strokes.get(entry.slot).and_then(|s| s.as_ref()))
    }

    /// Queries all strokes intersecting `viewport` and fills `out` with `(stroke_id, slot)`
    /// sorted strictly ascending by `stroke_id` (chronological draw order, newest on top).
    /// Reuses `out`'s capacity for zero heap allocations per frame.
    pub fn query_viewport_sorted_slots(&self, viewport: BBox, out: &mut Vec<(u64, usize)>) {
        out.clear();
        let env = rstar::AABB::from_corners(
            [viewport.min_x, viewport.min_y],
            [viewport.max_x, viewport.max_y],
        );
        for entry in self.rtree.locate_in_envelope_intersecting(&env) {
            out.push((entry.id, entry.slot));
        }
        out.sort_unstable_by_key(|&(id, _)| id);
    }

    pub fn stroke_by_slot(&self, slot: usize) -> Option<&Stroke> {
        self.strokes.get(slot).and_then(|s| s.as_ref())
    }

    pub fn generate_stress_test_strokes(&mut self, count: usize) {
        if count == 0 {
            return;
        }

        // Simple xorshift64 PRNG
        let mut rng_state: u64 = 0x853c49e6748fea9b;
        let mut next_u64 = || {
            rng_state ^= rng_state << 13;
            rng_state ^= rng_state >> 7;
            rng_state ^= rng_state << 17;
            rng_state
        };
        let mut next_f64 = || (next_u64() as f64) / (u64::MAX as f64);

        let scales = [1.0, 0.1, 0.01, 0.001, 0.0001];
        let mut new_strokes = Vec::with_capacity(count);
        let mut entries = Vec::with_capacity(count);

        for i in 0..count {
            let scale = scales[i % scales.len()];
            let cx = (next_f64() - 0.5) * 4000.0 * scale;
            let cy = (next_f64() - 0.5) * 4000.0 * scale;
            let base_width = (2.0 + next_f64() * 8.0) * scale.max(0.0001);

            let mut stroke = Stroke::new(base_width);

            for pt_idx in 0..16 {
                let angle = (pt_idx as f64) * 0.3 + next_f64() * 0.1;
                let radius = (5.0 + (pt_idx as f64) * 2.0) * scale;
                let x = cx + radius * angle.cos();
                let y = cy + radius * angle.sin();
                let pressure = (0.3 + next_f64() * 0.6) as f32;
                stroke.push_point(WorldPoint::new(x, y), pressure);
            }

            stroke.id = self.allocate_id();
            new_strokes.push(stroke);
        }

        // Insert into strokes slot vector & prepare entries
        let start_slot = self.strokes.len();
        // Ensure capacity
        self.strokes.reserve(count);

        for (idx, stroke) in new_strokes.into_iter().enumerate() {
            let slot = start_slot + idx;
            let bounds = stroke.bounds.unwrap_or(BBox {
                min_x: 0.0,
                min_y: 0.0,
                max_x: 0.0,
                max_y: 0.0,
            });
            let margin = stroke.base_width * 2.0;
            let min = [bounds.min_x - margin, bounds.min_y - margin];
            let max = [bounds.max_x + margin, bounds.max_y + margin];
            let id = stroke.id;

            self.strokes.push(Some(stroke));
            entries.push(StrokeRTreeEntry { id, slot, min, max });
            self.active_count += 1;
        }

        if self.rtree.size() == 0 && count >= 1000 {
            self.rtree = rstar::RTree::bulk_load(entries);
        } else {
            for entry in entries {
                self.rtree.insert(entry);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_screen_world_roundtrip() {
        let camera = Camera {
            center: WorldPoint {
                x: 123.45,
                y: -67.89,
            },
            zoom: 2.5,
        };

        let vw = 800.0;
        let vh = 600.0;

        let screen_x = 320.0;
        let screen_y = 150.0;

        let world = camera.screen_to_world(screen_x, screen_y, vw, vh);
        let (s_x, s_y) = camera.world_to_screen(world, vw, vh);

        assert!((screen_x - s_x).abs() < 1e-9);
        assert!((screen_y - s_y).abs() < 1e-9);
    }

    #[test]
    fn test_extreme_zoom_roundtrip() {
        let zooms = [1e6, 1e-4, 1.0, 1000.0, 0.001];

        let vw = 1024.0;
        let vh = 768.0;

        for &zoom in &zooms {
            let camera = Camera {
                center: WorldPoint {
                    x: -99999.9,
                    y: 88888.8,
                },
                zoom,
            };

            let test_points = [(512.0, 384.0), (0.0, 0.0), (1024.0, 768.0), (123.45, 678.9)];

            for &(sx, sy) in &test_points {
                let world = camera.screen_to_world(sx, sy, vw, vh);
                let (rx, ry) = camera.world_to_screen(world, vw, vh);
                assert!(
                    (sx - rx).abs() < 1e-3 && (sy - ry).abs() < 1e-3,
                    "Failed at zoom {zoom}: sx={sx}, sy={sy}, rx={rx}, ry={ry}"
                );
            }
        }
    }

    #[test]
    fn test_bbox_operations() {
        let p1 = WorldPoint::new(10.0, 20.0);
        let p2 = WorldPoint::new(30.0, 5.0);
        let mut bbox = BBox::from_point(p1);
        assert_eq!(bbox.min_x, 10.0);
        assert_eq!(bbox.max_x, 10.0);

        bbox.expand_point(p2);
        assert_eq!(bbox.min_x, 10.0);
        assert_eq!(bbox.max_x, 30.0);
        assert_eq!(bbox.min_y, 5.0);
        assert_eq!(bbox.max_y, 20.0);
        assert_eq!(bbox.width(), 20.0);
        assert_eq!(bbox.height(), 15.0);
        assert_eq!(bbox.center(), WorldPoint::new(20.0, 12.5));

        let b2 = BBox {
            min_x: 25.0,
            min_y: 10.0,
            max_x: 35.0,
            max_y: 25.0,
        };
        assert!(bbox.intersects(&b2));

        let b3 = BBox {
            min_x: 100.0,
            min_y: 100.0,
            max_x: 110.0,
            max_y: 110.0,
        };
        assert!(!bbox.intersects(&b3));
    }

    #[test]
    fn test_stroke_bounds() {
        let mut stroke = Stroke::new(2.0);
        assert_eq!(stroke.bounds, None);

        stroke.push_point(WorldPoint::new(0.0, 0.0), 1.0);
        assert_eq!(
            stroke.bounds,
            Some(BBox {
                min_x: 0.0,
                min_y: 0.0,
                max_x: 0.0,
                max_y: 0.0
            })
        );

        stroke.push_point(WorldPoint::new(10.0, -5.0), 0.5);
        assert_eq!(
            stroke.bounds,
            Some(BBox {
                min_x: 0.0,
                min_y: -5.0,
                max_x: 10.0,
                max_y: 0.0
            })
        );
    }

    #[test]
    fn test_camera_pan_and_zoom() {
        let mut cam = Camera::default();
        cam.pan_screen_delta(100.0, 50.0);
        // dx_screen = 100, zoom = 1.0 => center.x -= 100
        assert_eq!(cam.center.x, -100.0);
        assert_eq!(cam.center.y, -50.0);

        cam.reset();
        let vw = 800.0;
        let vh = 600.0;
        let sx = 400.0;
        let sy = 300.0; // center of screen is world (0,0)

        // Zoom in by factor 2.0 at center of screen
        cam.zoom_at_screen_point(2.0, sx, sy, vw, vh);
        assert_eq!(cam.zoom, 2.0);
        assert_eq!(cam.center, WorldPoint::new(0.0, 0.0));

        // Test zoom invariance at off-center cursor
        let mut cam2 = Camera::default();
        let cursor_sx = 600.0;
        let cursor_sy = 450.0;
        let world_at_cursor_before = cam2.screen_to_world(cursor_sx, cursor_sy, vw, vh);

        cam2.zoom_at_screen_point(4.0, cursor_sx, cursor_sy, vw, vh);
        let world_at_cursor_after = cam2.screen_to_world(cursor_sx, cursor_sy, vw, vh);

        assert!((world_at_cursor_before.x - world_at_cursor_after.x).abs() < 1e-11);
        assert!((world_at_cursor_before.y - world_at_cursor_after.y).abs() < 1e-11);
    }

    #[test]
    fn test_visible_world_bounds() {
        let cam = Camera::new(WorldPoint::new(100.0, 200.0), 2.0);
        let vw = 800.0;
        let vh = 600.0;
        let bounds = cam.visible_world_bounds(vw, vh);
        // Top-left screen (0,0) -> world: 100 + (0 - 400)/2 = 100 - 200 = -100
        // Bottom-right screen (800,600) -> world: 100 + (800 - 400)/2 = 100 + 200 = 300
        assert_eq!(bounds.min_x, -100.0);
        assert_eq!(bounds.max_x, 300.0);
    }

    #[test]
    fn test_rtree_viewport_query() {
        let mut state = CanvasState::new();
        // Add 2 strokes in viewport near origin
        state.begin_stroke(1.0, WorldPoint::new(0.0, 0.0), 0.5);
        state.append_point(WorldPoint::new(10.0, 10.0), 0.5);
        state.end_stroke();

        state.begin_stroke(1.0, WorldPoint::new(5.0, 5.0), 0.5);
        state.append_point(WorldPoint::new(15.0, 15.0), 0.5);
        state.end_stroke();

        // Add 500 strokes far outside viewport
        for i in 0..500 {
            let offset = 10000.0 + (i as f64) * 10.0;
            state.begin_stroke(1.0, WorldPoint::new(offset, offset), 0.5);
            state.append_point(WorldPoint::new(offset + 5.0, offset + 5.0), 0.5);
            state.end_stroke();
        }

        assert_eq!(state.stroke_count(), 502);

        let viewport = BBox {
            min_x: -50.0,
            min_y: -50.0,
            max_x: 50.0,
            max_y: 50.0,
        };

        let found: Vec<&Stroke> = state.query_viewport(viewport).collect();
        assert_eq!(found.len(), 2);
    }

    #[test]
    fn test_remove_stroke() {
        let mut state = CanvasState::new();
        state.begin_stroke(1.0, WorldPoint::new(0.0, 0.0), 0.5);
        state.append_point(WorldPoint::new(10.0, 10.0), 0.5);
        state.end_stroke();

        assert_eq!(state.stroke_count(), 1);
        let stroke = state.strokes_iter().next().unwrap();
        let id = stroke.id;

        let viewport = BBox {
            min_x: -50.0,
            min_y: -50.0,
            max_x: 50.0,
            max_y: 50.0,
        };
        assert_eq!(state.query_viewport(viewport).count(), 1);

        let removed = state.remove_stroke(id);
        assert!(removed.is_some());
        assert_eq!(state.stroke_count(), 0);
        assert_eq!(state.query_viewport(viewport).count(), 0);
    }

    #[test]
    fn test_stress_test_generator() {
        let mut state = CanvasState::new();
        state.generate_stress_test_strokes(10_000);
        assert_eq!(state.stroke_count(), 10_000);

        let viewport = BBox {
            min_x: -10.0,
            min_y: -10.0,
            max_x: 10.0,
            max_y: 10.0,
        };
        let query_count = state.query_viewport(viewport).count();
        assert!(
            query_count < 10_000,
            "Query should return subset, got {query_count}"
        );
    }

    #[test]
    fn test_stroke_color() {
        assert_eq!(StrokeColor::default(), StrokeColor::BLACK);

        let mut state = CanvasState::new();
        state.begin_stroke_colored(4.0, StrokeColor::RED, WorldPoint::new(1.0, 2.0), 0.5);
        state.append_point(WorldPoint::new(10.0, 20.0), 0.8);
        state.end_stroke();

        let stroke = state.strokes_iter().next().unwrap();
        assert_eq!(stroke.color, StrokeColor::RED);

        let default_stroke = Stroke::new(2.0);
        assert_eq!(default_stroke.color, StrokeColor::BLACK);
    }

    #[test]
    fn test_eraser_hit_test_u_shape() {
        let mut u_stroke = Stroke::new(4.0);
        // U-shape: (0,0) -> (0,100) -> (100,100) -> (100,0)
        u_stroke.push_point(WorldPoint::new(0.0, 0.0), 0.5);
        u_stroke.push_point(WorldPoint::new(0.0, 100.0), 0.5);
        u_stroke.push_point(WorldPoint::new(100.0, 100.0), 0.5);
        u_stroke.push_point(WorldPoint::new(100.0, 0.0), 0.5);

        // Center of U concavity is inside BBox, but far from every segment
        assert!(!u_stroke.hit_test(WorldPoint::new(50.0, 30.0), 10.0));

        // Near bottom segment of U
        assert!(u_stroke.hit_test(WorldPoint::new(50.0, 95.0), 10.0));
        // Near left vertical segment of U
        assert!(u_stroke.hit_test(WorldPoint::new(5.0, 50.0), 10.0));
    }

    #[test]
    fn test_eraser_and_undo_redo() {
        let mut state = CanvasState::new();
        assert!(!state.can_undo());
        assert!(!state.can_redo());

        // Draw stroke 1 (Blue)
        state.begin_stroke_colored(4.0, StrokeColor::BLUE, WorldPoint::new(0.0, 0.0), 0.5);
        state.append_point(WorldPoint::new(20.0, 0.0), 0.5);
        state.end_stroke();

        // Draw stroke 2 (Green)
        state.begin_stroke_colored(4.0, StrokeColor::GREEN, WorldPoint::new(0.0, 50.0), 0.5);
        state.append_point(WorldPoint::new(20.0, 50.0), 0.5);
        state.end_stroke();

        assert_eq!(state.stroke_count(), 2);
        assert!(state.can_undo());
        let ids: Vec<u64> = state.strokes_iter().map(|s| s.id).collect();
        assert_eq!(ids.len(), 2);
        assert_ne!(ids[0], ids[1]);

        // Undo stroke 2
        assert!(state.undo());
        assert_eq!(state.stroke_count(), 1);
        assert!(state.can_redo());

        // Redo stroke 2 -> restores original ID and color
        assert!(state.redo());
        assert_eq!(state.stroke_count(), 2);
        assert!(!state.can_redo());
        let restored = state.strokes_iter().find(|s| s.id == ids[1]).unwrap();
        assert_eq!(restored.color, StrokeColor::GREEN);

        // Erase batch removing both strokes
        state.begin_erase();
        assert_eq!(state.erase_at(WorldPoint::new(10.0, 0.0), 5.0), 1);
        assert_eq!(state.erase_at(WorldPoint::new(10.0, 50.0), 5.0), 1);
        state.end_erase();
        assert_eq!(state.stroke_count(), 0);

        // Undo erase batch restores both with original IDs
        assert!(state.undo());
        assert_eq!(state.stroke_count(), 2);
        assert!(state.strokes_iter().any(|s| s.id == ids[0]));
        assert!(state.strokes_iter().any(|s| s.id == ids[1]));

        // Clear and undo/redo clear
        state.clear();
        assert_eq!(state.stroke_count(), 0);
        assert!(state.undo());
        assert_eq!(state.stroke_count(), 2);
        assert!(state.strokes_iter().any(|s| s.id == ids[0]));
        assert!(state.strokes_iter().any(|s| s.id == ids[1]));
        assert!(state.redo());
        assert_eq!(state.stroke_count(), 0);
    }

    #[test]
    fn test_media_items_undo_redo_and_clear() {
        let mut state = CanvasState::new();
        let img_asset_id = state.add_media_asset("image/png".to_string(), vec![1, 2, 3, 4]);
        let pdf_asset_id =
            state.add_media_asset("application/pdf".to_string(), b"%PDF-1.4".to_vec());
        assert_eq!(img_asset_id, 1);
        assert_eq!(pdf_asset_id, 2);
        assert_eq!(state.media_assets().len(), 2);
        assert_eq!(state.media_asset(img_asset_id).unwrap().mime, "image/png");
        assert!(state.media_asset(999).is_none());

        // Insert a single image
        let img_ids = state.add_media_items_with_undo(vec![(
            img_asset_id,
            MediaKind::Image,
            10.0,
            20.0,
            100.0,
            80.0,
        )]);
        assert_eq!(img_ids, vec![1]);
        assert_eq!(state.media_items().len(), 1);
        assert_eq!(
            state.media_items()[0].bounds(),
            BBox {
                min_x: 10.0,
                min_y: 20.0,
                max_x: 110.0,
                max_y: 100.0,
            }
        );

        // Insert a 2-page PDF as one undoable batch
        let pdf_ids = state.add_media_items_with_undo(vec![
            (
                pdf_asset_id,
                MediaKind::PdfPage { page_index: 1 },
                200.0,
                0.0,
                595.0,
                842.0,
            ),
            (
                pdf_asset_id,
                MediaKind::PdfPage { page_index: 2 },
                200.0,
                862.0,
                595.0,
                842.0,
            ),
        ]);
        assert_eq!(pdf_ids, vec![2, 3]);
        assert_eq!(state.media_items().len(), 3);

        // Single undo removes both PDF pages at once
        assert!(state.undo());
        assert_eq!(state.media_items().len(), 1);
        assert_eq!(state.media_items()[0].id, 1);

        // Redo restores both PDF pages
        assert!(state.redo());
        assert_eq!(state.media_items().len(), 3);
        assert_eq!(
            state.media_items()[1].kind,
            MediaKind::PdfPage { page_index: 1 }
        );
        assert_eq!(
            state.media_items()[2].kind,
            MediaKind::PdfPage { page_index: 2 }
        );

        // Clear removes all media items (and strokes), undo restores them, redo clears again
        state.clear();
        assert!(state.media_items().is_empty());
        assert!(state.undo());
        assert_eq!(state.media_items().len(), 3);
        assert!(state.redo());
        assert!(state.media_items().is_empty());
    }

    #[test]
    fn test_media_item_rotation_bounds_and_contains_world_point() {
        let item = MediaItem {
            id: 1,
            asset_id: 1,
            kind: MediaKind::Image,
            x: 0.0,
            y: 0.0,
            width: 200.0,
            height: 100.0,
            rotation: std::f64::consts::FRAC_PI_2, // 90 deg around center (100, 50)
        };

        assert_eq!(item.center(), WorldPoint::new(100.0, 50.0));

        // After 90 deg rotation around (100, 50), a 200x100 rect becomes 100x200:
        // x in [50, 150], y in [-50, 150]
        let bounds = item.bounds();
        assert!((bounds.min_x - 50.0).abs() < 1e-9);
        assert!((bounds.max_x - 150.0).abs() < 1e-9);
        assert!((bounds.min_y - (-50.0)).abs() < 1e-9);
        assert!((bounds.max_y - 150.0).abs() < 1e-9);

        let corners = item.corners_world();
        // TL (-100, -50) rotated +90 deg -> (+50, -100) + (100, 50) = (150, -50)
        assert!((corners[0].x - 150.0).abs() < 1e-9);
        assert!((corners[0].y - (-50.0)).abs() < 1e-9);

        // Center is inside
        assert!(item.contains_world_point(WorldPoint::new(100.0, 50.0)));
        // Points along the rotated vertical axis (now height=200) are inside
        assert!(item.contains_world_point(WorldPoint::new(100.0, -40.0)));
        assert!(item.contains_world_point(WorldPoint::new(100.0, 140.0)));
        // Points that were inside the unrotated 200x100 rect (e.g. (10, 50)) are now outside
        assert!(!item.contains_world_point(WorldPoint::new(10.0, 50.0)));
        assert!(!item.contains_world_point(WorldPoint::new(190.0, 50.0)));

        // Test 45 deg rotation: corner outside axis-aligned square of rotated rect must be rejected
        let item45 = MediaItem {
            id: 2,
            asset_id: 1,
            kind: MediaKind::Image,
            x: -50.0,
            y: -50.0,
            width: 100.0,
            height: 100.0,
            rotation: std::f64::consts::FRAC_PI_4,
        };
        let b45 = item45.bounds();
        let half_diag = 50.0 * std::f64::consts::SQRT_2;
        assert!((b45.max_x - half_diag).abs() < 1e-9);
        assert!((b45.min_x + half_diag).abs() < 1e-9);
        // (65, 65) is inside b45 (half_diag ~ 70.71), but outside rotated 100x100 diamond (|x|+|y| <= 70.71)
        assert!(!item45.contains_world_point(WorldPoint::new(65.0, 65.0)));
        assert!(item45.contains_world_point(WorldPoint::new(60.0, 0.0)));
    }

    #[test]
    fn test_media_hit_test_transform_and_remove_undo_redo() {
        let mut state = CanvasState::new();
        let asset_id = state.add_media_asset("image/png".to_string(), vec![1, 2, 3]);
        let ids = state.add_media_items_with_undo(vec![
            (asset_id, MediaKind::Image, 0.0, 0.0, 100.0, 100.0),
            (asset_id, MediaKind::Image, 50.0, 50.0, 100.0, 100.0),
        ]);
        assert_eq!(ids, vec![1, 2]);

        // Overlapping point (75, 75) hits topmost item (id=2)
        assert_eq!(state.hit_test_media(WorldPoint::new(75.0, 75.0)), Some(2));
        // Point only in first item hits id=1
        assert_eq!(state.hit_test_media(WorldPoint::new(10.0, 10.0)), Some(1));
        assert_eq!(state.hit_test_media(WorldPoint::new(-10.0, -10.0)), None);

        // Transform item 1 and record undo
        let before = state.media_item(1).unwrap().clone();
        {
            let m = state.media_item_mut(1).unwrap();
            m.x = 300.0;
            m.y = 400.0;
            m.width = 200.0;
            m.height = 150.0;
            m.rotation = 0.5;
        }
        let after = state.media_item(1).unwrap().clone();
        state.record_media_transform_undo(before.clone(), after.clone());

        assert_eq!(state.media_item(1).unwrap(), &after);
        assert!(state.undo());
        assert_eq!(state.media_item(1).unwrap(), &before);
        assert!(state.redo());
        assert_eq!(state.media_item(1).unwrap(), &after);

        // Remove item 2 with undo/redo
        assert!(!state.remove_media_item_with_undo(999));
        assert!(state.remove_media_item_with_undo(2));
        assert!(state.media_item(2).is_none());
        assert_eq!(state.media_items().len(), 1);

        assert!(state.undo());
        assert!(state.media_item(2).is_some());
        assert_eq!(state.media_items().len(), 2);

        assert!(state.redo());
        assert!(state.media_item(2).is_none());
        assert_eq!(state.media_items().len(), 1);
    }

    #[test]
    fn test_peer_id_prefix_and_remote_sync() {
        let mut alice = CanvasState::new();
        alice.set_peer_id_prefix(0x1234_5678);

        let mut bob = CanvasState::new();
        bob.set_peer_id_prefix(0xABCD_EF01);

        alice.begin_stroke(3.0, WorldPoint::new(0.0, 0.0), 0.5);
        alice.append_point(WorldPoint::new(10.0, 10.0), 0.7);
        let alice_stroke = alice.end_stroke_returning().unwrap();
        assert_eq!(alice_stroke.id, (0x1234_5678_u64 << 32) | 1);
        assert_eq!(
            alice.stroke_by_id(alice_stroke.id).unwrap().id,
            alice_stroke.id
        );

        let alice_asset_id = alice.add_media_asset("image/png".to_string(), vec![1, 2, 3]);
        assert_eq!(alice_asset_id, (0x1234_5678_u64 << 32) | 1);
        let alice_item_ids = alice.add_media_items_with_undo(vec![(
            alice_asset_id,
            MediaKind::Image,
            10.0,
            20.0,
            100.0,
            80.0,
        )]);
        assert_eq!(alice_item_ids, vec![(0x1234_5678_u64 << 32) | 1]);

        // Bob applies Alice's stroke and media without polluting Bob's undo stack or Bob's ID sequence
        bob.apply_remote_stroke(alice_stroke.clone());
        // Duplicate stroke ID is skipped
        bob.apply_remote_stroke(alice_stroke.clone());
        assert_eq!(bob.stroke_count(), 1);
        assert!(!bob.can_undo());

        // Bob's next local IDs still use Bob's prefix and start at seq 1
        bob.begin_stroke(2.0, WorldPoint::new(50.0, 50.0), 0.5);
        bob.append_point(WorldPoint::new(60.0, 60.0), 0.5);
        let bob_stroke = bob.end_stroke_returning().unwrap();
        assert_eq!(bob_stroke.id, (0xABCD_EF01_u64 << 32) | 1);
        assert_ne!(bob_stroke.id, alice_stroke.id);

        // Remote media asset + item + transform + remove
        let asset = alice.media_asset(alice_asset_id).unwrap().clone();
        bob.apply_remote_media_asset(asset.clone());
        bob.apply_remote_media_asset(asset);
        assert_eq!(bob.media_assets().len(), 1);

        let item = alice.media_item(alice_item_ids[0]).unwrap().clone();
        bob.apply_remote_media_items(vec![item.clone()]);
        bob.apply_remote_media_items(vec![item.clone()]);
        assert_eq!(bob.media_items().len(), 1);

        let mut updated_item = item;
        updated_item.x = 300.0;
        updated_item.rotation = 0.5;
        bob.apply_remote_transform_media(updated_item.clone());
        assert_eq!(bob.media_item(updated_item.id).unwrap().x, 300.0);
        assert_eq!(bob.media_item(updated_item.id).unwrap().rotation, 0.5);

        bob.apply_remote_remove_media(updated_item.id);
        assert!(bob.media_items().is_empty());

        // Erase returning + remote remove strokes
        bob.begin_erase();
        assert_eq!(bob.erase_at(WorldPoint::new(5.0, 5.0), 5.0), 1);
        let erased_ids = bob.end_erase_returning();
        assert_eq!(erased_ids, vec![alice_stroke.id]);

        alice.apply_remote_remove_strokes(&erased_ids);
        assert_eq!(alice.stroke_count(), 0);
        assert!(alice.can_undo()); // Alice's local undo stack still intact

        // Remote clear does not touch undo stack
        alice.apply_remote_clear();
        assert_eq!(alice.stroke_count(), 0);
        assert!(alice.media_items().is_empty());
        assert!(alice.can_undo());
    }

    #[test]
    fn test_undo_redo_with_delta_variants() {
        let mut state = CanvasState::new();
        assert!(state.undo_with_delta().is_none());
        assert!(state.redo_with_delta().is_none());

        // Add stroke
        state.begin_stroke(3.0, WorldPoint::new(0.0, 0.0), 0.5);
        state.append_point(WorldPoint::new(10.0, 10.0), 0.6);
        let s1 = state.end_stroke_returning().unwrap();

        match state.undo_with_delta() {
            Some(HistoryDelta::RemoveStrokes(ids)) => assert_eq!(ids, vec![s1.id]),
            other => panic!("unexpected undo delta: {other:?}"),
        }
        match state.redo_with_delta() {
            Some(HistoryDelta::AddStrokes(strokes)) => {
                assert_eq!(strokes.len(), 1);
                assert_eq!(strokes[0].id, s1.id);
            }
            other => panic!("unexpected redo delta: {other:?}"),
        }

        // Erase stroke
        state.begin_erase();
        assert_eq!(state.erase_at(WorldPoint::new(5.0, 5.0), 5.0), 1);
        state.end_erase();

        match state.undo_with_delta() {
            Some(HistoryDelta::AddStrokes(strokes)) => {
                assert_eq!(strokes.len(), 1);
                assert_eq!(strokes[0].id, s1.id);
            }
            other => panic!("unexpected undo delta: {other:?}"),
        }
        match state.redo_with_delta() {
            Some(HistoryDelta::RemoveStrokes(ids)) => assert_eq!(ids, vec![s1.id]),
            other => panic!("unexpected redo delta: {other:?}"),
        }
        // Bring stroke back for clear test
        assert!(state.undo());

        // Media add, transform, remove
        let asset_id = state.add_media_asset("image/png".to_string(), vec![1, 2, 3]);
        let item_ids = state.add_media_items_with_undo(vec![(
            asset_id,
            MediaKind::Image,
            0.0,
            0.0,
            100.0,
            80.0,
        )]);
        let item_id = item_ids[0];

        match state.undo_with_delta() {
            Some(HistoryDelta::RemoveMediaItems(ids)) => assert_eq!(ids, vec![item_id]),
            other => panic!("unexpected undo delta: {other:?}"),
        }
        match state.redo_with_delta() {
            Some(HistoryDelta::AddMediaItems(items)) => {
                assert_eq!(items.len(), 1);
                assert_eq!(items[0].id, item_id);
            }
            other => panic!("unexpected redo delta: {other:?}"),
        }

        let before = state.media_item(item_id).unwrap().clone();
        if let Some(m) = state.media_item_mut(item_id) {
            m.x = 50.0;
        }
        let after = state.media_item(item_id).unwrap().clone();
        state.record_media_transform_undo(before.clone(), after.clone());

        match state.undo_with_delta() {
            Some(HistoryDelta::TransformMedia(item)) => assert_eq!(item, before),
            other => panic!("unexpected undo delta: {other:?}"),
        }
        match state.redo_with_delta() {
            Some(HistoryDelta::TransformMedia(item)) => assert_eq!(item, after),
            other => panic!("unexpected redo delta: {other:?}"),
        }

        assert!(state.remove_media_item_with_undo(item_id));
        match state.undo_with_delta() {
            Some(HistoryDelta::AddMediaItems(items)) => {
                assert_eq!(items.len(), 1);
                assert_eq!(items[0].id, item_id);
            }
            other => panic!("unexpected undo delta: {other:?}"),
        }
        match state.redo_with_delta() {
            Some(HistoryDelta::RemoveMediaItems(ids)) => assert_eq!(ids, vec![item_id]),
            other => panic!("unexpected redo delta: {other:?}"),
        }
        assert!(state.undo());

        // Clear
        state.clear();
        assert!(matches!(
            state.undo_with_delta(),
            Some(HistoryDelta::RestoreAll)
        ));
        assert!(matches!(
            state.redo_with_delta(),
            Some(HistoryDelta::ClearAll)
        ));
    }
}
