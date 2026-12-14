//! Linux: Ridge draws its own title bar, so it also finds resize edges.
//! Pure, so it's compiled and tested everywhere.

use winit::dpi::LogicalSize;
use winit::window::ResizeDirection;

/// Width of the resize border along an edge, logical px.
pub const BORDER: f32 = 6.0;
/// How far a corner reaches along each edge, logical px.
pub const CORNER: f32 = 12.0;

/// The resize direction for a pointer at (`x`, `y`) in a window of `size`
/// (logical px), or `None` away from the edges or when maximised.
pub fn resize_edge(size: LogicalSize<f32>, x: f32, y: f32, maximised: bool) -> Option<ResizeDirection> {
    if maximised {
        return None;
    }
    let (left, right) = (x < BORDER, x >= size.width - BORDER);
    let (top, bottom) = (y < BORDER, y >= size.height - BORDER);
    if !(left || right || top || bottom) {
        return None;
    }
    // Within CORNER of a corner along either edge counts as the corner.
    let (near_left, near_right) = (x < CORNER, x >= size.width - CORNER);
    let (near_top, near_bottom) = (y < CORNER, y >= size.height - CORNER);
    let west = left || ((top || bottom) && near_left);
    let east = right || ((top || bottom) && near_right);
    let north = top || ((left || right) && near_top);
    let south = bottom || ((left || right) && near_bottom);
    use ResizeDirection::*;
    Some(match (north, south, west, east) {
        (true, _, true, _) => NorthWest,
        (true, _, _, true) => NorthEast,
        (_, true, true, _) => SouthWest,
        (_, true, _, true) => SouthEast,
        (true, ..) => North,
        (_, true, ..) => South,
        (_, _, true, _) => West,
        _ => East,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const SIZE: LogicalSize<f32> = LogicalSize::new(800.0, 600.0);

    #[test]
    fn edges_and_corners() {
        assert_eq!(resize_edge(SIZE, 0.0, 300.0, false), Some(ResizeDirection::West));
        assert_eq!(resize_edge(SIZE, 3.0, 3.0, false), Some(ResizeDirection::NorthWest));
        assert_eq!(resize_edge(SIZE, 799.0, 599.0, false), Some(ResizeDirection::SouthEast));
        assert_eq!(resize_edge(SIZE, 400.0, 300.0, false), None);
        assert_eq!(resize_edge(SIZE, 400.0, 1.0, false), Some(ResizeDirection::North));
        assert_eq!(resize_edge(SIZE, 799.0, 300.0, false), Some(ResizeDirection::East));
        assert_eq!(resize_edge(SIZE, 400.0, 599.0, false), Some(ResizeDirection::South));
        // Corners reach CORNER px along each edge.
        assert_eq!(resize_edge(SIZE, 10.0, 1.0, false), Some(ResizeDirection::NorthWest));
        assert_eq!(resize_edge(SIZE, 799.0, 10.0, false), Some(ResizeDirection::NorthEast));
        assert_eq!(resize_edge(SIZE, 1.0, 590.0, false), Some(ResizeDirection::SouthWest));
    }

    #[test]
    fn no_resize_when_maximised() {
        assert_eq!(resize_edge(SIZE, 0.0, 300.0, true), None);
        assert_eq!(resize_edge(SIZE, 3.0, 3.0, true), None);
    }
}
