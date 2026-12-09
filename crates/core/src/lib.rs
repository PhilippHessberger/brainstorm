#[derive(Debug, Clone, Copy, PartialEq)]
pub struct WorldPoint {
    pub x: f64,
    pub y: f64,
}

impl WorldPoint {
    pub fn new(x: f64, y: f64) -> Self {
        Self { x, y }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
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

#[derive(Debug, Clone, Copy, PartialEq)]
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

#[derive(Debug, Clone, PartialEq)]
pub struct Stroke {
    pub id: u64,
    pub points: Vec<StrokePoint>,
    pub base_width: f64,
    pub bounds: Option<BBox>,
}

impl Stroke {
    pub fn new(base_width: f64) -> Self {
        Self {
            id: 0,
            points: Vec::new(),
            base_width,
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

#[derive(Debug, Clone, Default)]
pub struct CanvasState {
    pub strokes: Vec<Option<Stroke>>,
    pub rtree: rstar::RTree<StrokeRTreeEntry>,
    pub active_count: usize,
    pub next_id: u64,
    pub active_stroke: Option<Stroke>,
    pub camera: Camera,
}

impl CanvasState {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn stroke_count(&self) -> usize {
        self.active_count
    }

    pub fn strokes_iter(&self) -> impl Iterator<Item = &Stroke> {
        self.strokes.iter().flatten()
    }

    pub fn add_completed_stroke(&mut self, mut stroke: Stroke) -> u64 {
        if stroke.points.is_empty() {
            return 0;
        }
        let id = if self.next_id == 0 {
            self.next_id = 1;
            self.next_id
        } else {
            let id = self.next_id;
            self.next_id += 1;
            id
        };
        stroke.id = id;

        let bounds = stroke.bounds.unwrap_or(BBox {
            min_x: 0.0,
            min_y: 0.0,
            max_x: 0.0,
            max_y: 0.0,
        });
        let margin = stroke.base_width * 2.0;
        let min = [bounds.min_x - margin, bounds.min_y - margin];
        let max = [bounds.max_x + margin, bounds.max_y + margin];

        // Find empty slot or push
        let slot = if let Some(idx) = self.strokes.iter().position(|s| s.is_none()) {
            self.strokes[idx] = Some(stroke);
            idx
        } else {
            let idx = self.strokes.len();
            self.strokes.push(Some(stroke));
            idx
        };

        let entry = StrokeRTreeEntry { id, slot, min, max };
        self.rtree.insert(entry);
        self.active_count += 1;
        id
    }

    pub fn begin_stroke(&mut self, base_width: f64, pos: WorldPoint, pressure: f32) {
        let mut stroke = Stroke::new(base_width);
        stroke.push_point(pos, pressure);
        self.active_stroke = Some(stroke);
    }

    pub fn append_point(&mut self, pos: WorldPoint, pressure: f32) {
        if let Some(stroke) = &mut self.active_stroke {
            stroke.push_point(pos, pressure);
        }
    }

    pub fn end_stroke(&mut self) {
        if let Some(stroke) = self.active_stroke.take() {
            self.add_completed_stroke(stroke);
        }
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
        self.strokes.clear();
        self.rtree = rstar::RTree::new();
        self.active_count = 0;
        self.next_id = 0;
        self.active_stroke = None;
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

            let id = if self.next_id == 0 {
                self.next_id = 1;
                let id = self.next_id;
                self.next_id += 1;
                id
            } else {
                let id = self.next_id;
                self.next_id += 1;
                id
            };
            stroke.id = id;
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
}
