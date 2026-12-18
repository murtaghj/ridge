//! The window chrome Ridge draws itself: tab strip, buttons, cards.

pub mod card_text;
pub mod choice_review;
pub mod confirm;
pub mod drag;
pub mod draw;
pub mod fit;
pub mod history_list;
pub mod inbox;
pub mod needs_you;
pub mod popup;
pub mod slide;
pub mod strip;
pub mod tab_search;
pub(crate) mod updates;
pub mod tip;

use winit::event::MouseScrollDelta;

/// How far a mouse wheel's notch scrolls a list, in points.
pub const WHEEL_LINE_PX: f32 = 40.0;

/// How far a wheel or trackpad event scrolls a list, in points, down
/// positive: a trackpad says physical px (`scale` to a point), a mouse
/// says notches.
pub fn wheel_px(delta: &MouseScrollDelta, scale: f32) -> f32 {
    match delta {
        MouseScrollDelta::LineDelta(_, y) => -y * WHEEL_LINE_PX,
        MouseScrollDelta::PixelDelta(p) => -(p.y as f32) / scale.max(f32::EPSILON),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use winit::dpi::PhysicalPosition;
    use winit::event::MouseScrollDelta;

    #[test]
    fn a_trackpad_scrolls_a_list_by_its_pixels_and_a_mouse_by_lines() {
        // A trackpad says physical px; a list scrolls in points. Down is positive.
        assert_eq!(wheel_px(&MouseScrollDelta::PixelDelta(PhysicalPosition::new(0.0, -30.0)), 2.0), 15.0);
        assert_eq!(wheel_px(&MouseScrollDelta::PixelDelta(PhysicalPosition::new(5.0, 12.0)), 1.0), -12.0);
        // A mouse says notches.
        assert_eq!(wheel_px(&MouseScrollDelta::LineDelta(0.0, -1.0), 2.0), WHEEL_LINE_PX);
        assert_eq!(wheel_px(&MouseScrollDelta::LineDelta(0.0, 3.0), 1.0), -3.0 * WHEEL_LINE_PX);
    }
}
