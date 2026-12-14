//! Mouse position → cell, and mouse reports for programs that ask for them.

use alacritty_terminal::index::Side;
use alacritty_terminal::term::TermMode;
use winit::keyboard::ModifiersState;

use crate::pane::GridSize;
use crate::render::glyphs::CellMetrics;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MouseButtonKind {
    Left,
    Middle,
    Right,
    /// Motion with no button held.
    NoButton,
    WheelUp,
    WheelDown,
}

/// The cell under a pixel position (physical px), clamped to the grid, and
/// which half of the cell it is in.
pub fn pixel_to_cell(
    x: f64,
    y: f64,
    m: &CellMetrics,
    padding_px: [f32; 2],
    grid: GridSize,
) -> (usize, usize, Side) {
    let fx = ((x as f32 - padding_px[0]) / m.width).max(0.0);
    let fy = ((y as f32 - padding_px[1]) / m.height).max(0.0);
    let max_col = grid.cols.saturating_sub(1) as usize;
    let max_row = grid.rows.saturating_sub(1) as usize;
    let col = (fx.floor() as usize).min(max_col);
    let row = (fy.floor() as usize).min(max_row);
    let past_end = fx.floor() as usize > max_col;
    let side = if past_end || fx.fract() >= 0.5 { Side::Right } else { Side::Left };
    (col, row, side)
}

/// A mouse report, or `None` when the program hasn't asked for this event.
pub fn encode_mouse(
    button: MouseButtonKind,
    pressed: bool,
    motion: bool,
    col: usize,
    row: usize,
    mods: ModifiersState,
    mode: TermMode,
) -> Option<Vec<u8>> {
    if !mode.intersects(TermMode::MOUSE_MODE) {
        return None;
    }
    if motion {
        let with_button = button != MouseButtonKind::NoButton;
        let wanted = mode.contains(TermMode::MOUSE_MOTION)
            || (with_button && mode.contains(TermMode::MOUSE_DRAG));
        if !wanted {
            return None;
        }
    }
    let base = match button {
        MouseButtonKind::Left => 0,
        MouseButtonKind::Middle => 1,
        MouseButtonKind::Right => 2,
        MouseButtonKind::NoButton => 3,
        MouseButtonKind::WheelUp => 64,
        MouseButtonKind::WheelDown => 65,
    };
    let mut code: u32 = base
        + if motion { 32 } else { 0 }
        + if mods.shift_key() { 4 } else { 0 }
        + if mods.alt_key() { 8 } else { 0 }
        + if mods.control_key() { 16 } else { 0 };

    if mode.contains(TermMode::SGR_MOUSE) {
        let end = if pressed || motion { 'M' } else { 'm' };
        return Some(format!("\x1b[<{code};{};{}{end}", col + 1, row + 1).into_bytes());
    }
    // X10 encoding: one byte each, offset by 32; releases are button 3.
    if !pressed && !motion {
        code = (code & !0b11) | 3;
    }
    let (cx, cy) = (col + 1 + 32, row + 1 + 32);
    if cx > 255 || cy > 255 {
        return None;
    }
    Some(vec![0x1b, b'[', b'M', (code + 32) as u8, cx as u8, cy as u8])
}

#[cfg(test)]
mod tests {
    use super::*;
    use MouseButtonKind::*;

    const M: CellMetrics = CellMetrics { width: 10.0, height: 20.0, baseline: 15.0 };
    const GRID: GridSize = GridSize { cols: 80, rows: 24, cell_w: 10, cell_h: 20 };
    const PAD: [f32; 2] = [40.0, 32.0];
    const NONE: ModifiersState = ModifiersState::empty();

    fn sgr_click() -> TermMode {
        TermMode::MOUSE_REPORT_CLICK | TermMode::SGR_MOUSE
    }

    #[test]
    fn pixel_to_cell_accounts_for_padding() {
        assert_eq!(pixel_to_cell(40.0 + 23.0, 32.0 + 45.0, &M, PAD, GRID), (2, 2, Side::Left));
        assert_eq!(pixel_to_cell(40.0 + 27.0, 32.0 + 45.0, &M, PAD, GRID), (2, 2, Side::Right));
    }

    #[test]
    fn pixel_to_cell_clamps_outside_grid() {
        assert_eq!(pixel_to_cell(0.0, 0.0, &M, PAD, GRID), (0, 0, Side::Left));
        assert_eq!(pixel_to_cell(5000.0, 5000.0, &M, PAD, GRID), (79, 23, Side::Right));
    }

    #[test]
    fn sgr_left_press_and_release() {
        assert_eq!(encode_mouse(Left, true, false, 0, 0, NONE, sgr_click()), Some(b"\x1b[<0;1;1M".to_vec()));
        assert_eq!(encode_mouse(Left, false, false, 4, 2, NONE, sgr_click()), Some(b"\x1b[<0;5;3m".to_vec()));
    }

    #[test]
    fn sgr_modifiers_add_to_button() {
        let mods = ModifiersState::CONTROL | ModifiersState::ALT;
        assert_eq!(encode_mouse(Right, true, false, 0, 0, mods, sgr_click()), Some(b"\x1b[<26;1;1M".to_vec()));
    }

    #[test]
    fn wheel_up_sgr() {
        assert_eq!(encode_mouse(WheelUp, true, false, 1, 1, NONE, sgr_click()), Some(b"\x1b[<64;2;2M".to_vec()));
        assert_eq!(encode_mouse(WheelDown, true, false, 1, 1, NONE, sgr_click()), Some(b"\x1b[<65;2;2M".to_vec()));
    }

    #[test]
    fn legacy_x10_encoding() {
        let mode = TermMode::MOUSE_REPORT_CLICK;
        assert_eq!(encode_mouse(Left, true, false, 0, 0, NONE, mode), Some(b"\x1b[M\x20\x21\x21".to_vec()));
        assert_eq!(encode_mouse(Left, false, false, 0, 0, NONE, mode), Some(b"\x1b[M\x23\x21\x21".to_vec()));
    }

    #[test]
    fn legacy_x10_gives_up_beyond_column_223() {
        assert_eq!(encode_mouse(Left, true, false, 223, 0, NONE, TermMode::MOUSE_REPORT_CLICK), None);
    }

    #[test]
    fn no_report_without_mouse_mode() {
        assert_eq!(encode_mouse(Left, true, false, 3, 3, NONE, TermMode::empty()), None);
    }

    #[test]
    fn motion_only_reported_in_motion_or_drag_mode() {
        assert_eq!(encode_mouse(Left, true, true, 1, 1, NONE, sgr_click()), None);
        let drag = TermMode::MOUSE_DRAG | TermMode::SGR_MOUSE;
        assert_eq!(encode_mouse(Left, true, true, 1, 1, NONE, drag), Some(b"\x1b[<32;2;2M".to_vec()));
        assert_eq!(encode_mouse(NoButton, false, true, 1, 1, NONE, drag), None);
        let any = TermMode::MOUSE_MOTION | TermMode::SGR_MOUSE;
        assert_eq!(encode_mouse(NoButton, false, true, 1, 1, NONE, any), Some(b"\x1b[<35;2;2M".to_vec()));
    }
}
