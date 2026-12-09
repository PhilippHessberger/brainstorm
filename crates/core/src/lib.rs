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
}

impl Stroke {
    pub fn new(base_width: f64) -> Self {
        Self {
            points: Vec::new(),
            base_width,
        }
    }

    pub fn push_point(&mut self, pos: WorldPoint, pressure: f32) {
        self.points.push(StrokePoint::new(pos, pressure));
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
    pub fn new(center: WorldPoint, zoom: f64) -> Self {
        Self {
            center,
            zoom: if zoom <= 0.0 { 1.0 } else { zoom },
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
                // At |center| ~ 1e5 and zoom = 1e6, f64 ULP (~1.45e-11) scales to ~1.5e-5 px.
                assert!(
                    (sx - rx).abs() < 1e-4,
                    "Failed at zoom {zoom}: sx={sx}, rx={rx}"
                );
                assert!(
                    (sy - ry).abs() < 1e-4,
                    "Failed at zoom {zoom}: sy={sy}, ry={ry}"
                );
            }
        }
    }

    #[test]
    fn test_pressure_clamping() {
        let p1 = StrokePoint::new(WorldPoint::new(0.0, 0.0), -0.5);
        assert_eq!(p1.pressure, 0.0);

        let p2 = StrokePoint::new(WorldPoint::new(0.0, 0.0), 1.5);
        assert_eq!(p2.pressure, 1.0);

        let p3 = StrokePoint::new(WorldPoint::new(0.0, 0.0), 0.7);
        assert_eq!(p3.pressure, 0.7);
    }

    #[test]
    fn test_canvas_lifecycle() {
        let mut canvas = CanvasState::new();
        assert!(canvas.strokes.is_empty());
        assert!(canvas.active_stroke.is_none());

        canvas.begin_stroke(5.0, WorldPoint::new(10.0, 20.0), 0.5);
        assert!(canvas.active_stroke.is_some());
        assert_eq!(canvas.active_stroke.as_ref().unwrap().points.len(), 1);

        canvas.append_point(WorldPoint::new(15.0, 25.0), 0.8);
        assert_eq!(canvas.active_stroke.as_ref().unwrap().points.len(), 2);

        canvas.end_stroke();
        assert!(canvas.active_stroke.is_none());
        assert_eq!(canvas.strokes.len(), 1);
        assert_eq!(canvas.strokes[0].points.len(), 2);

        canvas.clear();
        assert!(canvas.strokes.is_empty());
    }
}
