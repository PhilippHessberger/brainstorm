use brainstorm_core::{Camera, WorldPoint};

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
}
