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

#[derive(Debug, Clone, PartialEq)]
pub struct Stroke {
    pub points: Vec<StrokePoint>,
    pub base_width: f64,
    pub bounds: Option<BBox>,
}

impl Stroke {
    pub fn new(base_width: f64) -> Self {
        Self {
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
    pub strokes: Vec<Stroke>,
    pub active_stroke: Option<Stroke>,
    pub camera: Camera,
}

impl CanvasState {
    pub fn new() -> Self {
        Self::default()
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
            if !stroke.points.is_empty() {
                self.strokes.push(stroke);
            }
        }
    }

    pub fn clear(&mut self) {
        self.strokes.clear();
        self.active_stroke = None;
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
}
