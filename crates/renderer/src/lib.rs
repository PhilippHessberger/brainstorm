use brainstorm_core::{BBox, Camera, Stroke, WorldPoint};

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ScreenPoint {
    pub x: f32,
    pub y: f32,
}

impl ScreenPoint {
    pub fn new(x: f32, y: f32) -> Self {
        Self { x, y }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StrokeLod {
    /// Outside viewport or too small to draw.
    Culled,
    /// Tiny on screen (e.g. 0.5..2.5 px): render as a subtle dot hint so the user sees there is detail inside.
    DotHint,
    /// Visible in full detail; `step` >= 1 can skip intermediate points when zoomed out.
    Full { step: usize },
}

pub fn classify_stroke_lod(stroke: &Stroke, camera: &Camera, viewport_world: &BBox) -> StrokeLod {
    let bbox = match stroke.bounds {
        Some(b) => b,
        None => return StrokeLod::Culled,
    };

    let margin = stroke.base_width * 2.0;
    let expanded = BBox {
        min_x: bbox.min_x - margin,
        min_y: bbox.min_y - margin,
        max_x: bbox.max_x + margin,
        max_y: bbox.max_y + margin,
    };

    if !expanded.intersects(viewport_world) {
        return StrokeLod::Culled;
    }

    let screen_extent = (bbox.width().max(bbox.height()) + stroke.base_width) * camera.zoom;

    if screen_extent < 0.5 {
        return StrokeLod::Culled;
    }

    if screen_extent < 2.5 {
        return StrokeLod::DotHint;
    }

    let pt_count = stroke.points.len();
    let step = if pt_count <= 64 {
        1
    } else {
        ((pt_count as f64) / (screen_extent * 0.5).max(32.0)).floor() as usize
    };
    let step = step.max(1);

    StrokeLod::Full { step }
}

pub fn adaptive_grid_spacing(zoom: f64, target_min_px: f64) -> f64 {
    if zoom <= 0.0 || target_min_px <= 0.0 {
        return 100.0;
    }
    // We want spacing * zoom >= target_min_px, and spacing * zoom < target_min_px * 10.0
    // spacing >= target_min_px / zoom
    let min_spacing = target_min_px / zoom;
    let log10 = min_spacing.log10();
    let pow = log10.ceil();
    10f64.powf(pow)
}

pub fn world_to_camera_relative(world: WorldPoint, camera: &Camera) -> ScreenPoint {
    // Floating origin / camera relative calculation in f64, cast to f32 at the end
    let dx = (world.x - camera.center.x) * camera.zoom;
    let dy = (world.y - camera.center.y) * camera.zoom;
    ScreenPoint {
        x: dx as f32,
        y: dy as f32,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_world_to_camera_relative() {
        let camera = Camera {
            center: WorldPoint {
                x: 1000.0,
                y: 2000.0,
            },
            zoom: 2.0,
        };

        let world = WorldPoint {
            x: 1500.0,
            y: 1800.0,
        };
        let screen_pt = world_to_camera_relative(world, &camera);

        // (1500 - 1000) * 2.0 = 1000.0
        // (1800 - 2000) * 2.0 = -400.0
        assert_eq!(screen_pt.x, 1000.0f32);
        assert_eq!(screen_pt.y, -400.0f32);
    }

    #[test]
    fn test_large_coordinates_floating_origin() {
        let camera = Camera {
            center: WorldPoint { x: 1e9, y: -1e9 },
            zoom: 0.5,
        };

        let world = WorldPoint {
            x: 1e9 + 200.0,
            y: -1e9 - 400.0,
        };
        let screen_pt = world_to_camera_relative(world, &camera);

        assert_eq!(screen_pt.x, 100.0f32);
        assert_eq!(screen_pt.y, -200.0f32);
    }

    #[test]
    fn test_classify_stroke_lod() {
        let camera = Camera::default(); // center (0,0), zoom 1.0
        let viewport_world = camera.visible_world_bounds(800.0, 600.0); // (-400, -300) to (400, 300)

        // 1. No bounds -> Culled
        let stroke_empty = Stroke::new(2.0);
        assert_eq!(
            classify_stroke_lod(&stroke_empty, &camera, &viewport_world),
            StrokeLod::Culled
        );

        // 2. Outside viewport -> Culled
        let mut stroke_outside = Stroke::new(2.0);
        stroke_outside.push_point(WorldPoint::new(1000.0, 1000.0), 1.0);
        stroke_outside.push_point(WorldPoint::new(1010.0, 1010.0), 1.0);
        assert_eq!(
            classify_stroke_lod(&stroke_outside, &camera, &viewport_world),
            StrokeLod::Culled
        );

        // 3. Tiny on screen -> Culled (< 0.5 px extent)
        let mut stroke_tiny = Stroke::new(0.1);
        stroke_tiny.push_point(WorldPoint::new(0.0, 0.0), 1.0);
        stroke_tiny.push_point(WorldPoint::new(0.2, 0.2), 1.0);
        assert_eq!(
            classify_stroke_lod(&stroke_tiny, &camera, &viewport_world),
            StrokeLod::Culled
        );

        // 4. DotHint (0.5..2.5 px extent)
        let mut stroke_dothint = Stroke::new(1.0);
        stroke_dothint.push_point(WorldPoint::new(0.0, 0.0), 1.0);
        stroke_dothint.push_point(WorldPoint::new(1.0, 0.0), 1.0);
        // screen_extent = (width(1.0) + base_width(1.0)) * 1.0 = 2.0 -> falls in [0.5, 2.5)
        assert_eq!(
            classify_stroke_lod(&stroke_dothint, &camera, &viewport_world),
            StrokeLod::DotHint
        );

        // 5. Full detail
        let mut stroke_full = Stroke::new(5.0);
        stroke_full.push_point(WorldPoint::new(0.0, 0.0), 1.0);
        stroke_full.push_point(WorldPoint::new(50.0, 50.0), 1.0);
        // screen_extent = (50 + 5) * 1.0 = 55.0 -> Full { step: 1 } (since <= 64 points)
        assert_eq!(
            classify_stroke_lod(&stroke_full, &camera, &viewport_world),
            StrokeLod::Full { step: 1 }
        );
    }

    #[test]
    fn test_adaptive_grid_spacing() {
        // target_min_px = 24.0
        // zoom = 1.0 -> min_spacing = 24.0 -> log10(24) ~ 1.38 -> ceil = 2 -> 10^2 = 100.0
        let s1 = adaptive_grid_spacing(1.0, 24.0);
        assert!(s1 * 1.0 >= 24.0 && s1 * 1.0 < 240.0);
        assert_eq!(s1, 100.0);

        // zoom = 1e-4 -> min_spacing = 24 / 1e-4 = 240,000 -> 10^6 = 1,000,000
        let s2 = adaptive_grid_spacing(1e-4, 24.0);
        assert!(s2 * 1e-4 >= 24.0 && s2 * 1e-4 < 240.0);

        // zoom = 1e5 -> min_spacing = 24 / 1e5 = 0.00024 -> 10^-3 = 0.001
        let s3 = adaptive_grid_spacing(1e-5, 24.0);
        assert!(s3 * 1e-5 >= 24.0 && s3 * 1e-5 < 240.0);
    }
}
