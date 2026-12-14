//! Colours: the theme palette, and turning a cell's colour into RGBA.
//!
//! `Rgba` values are sRGB-encoded (0..1 per channel, straight from hex); the
//! renderer converts to linear for the sRGB surface.

use alacritty_terminal::term::cell::Flags;
use alacritty_terminal::term::color::Colors;
use alacritty_terminal::vte::ansi::{Color, NamedColor, Rgb};

/// How much DIM (SGR 2) and the `Dim*` named colours darken a colour.
const DIM_FACTOR: f32 = 2.0 / 3.0;

#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Rgba(pub [f32; 4]);

impl Rgba {
    pub fn from_hex(hex: u32) -> Rgba {
        let ch = |shift: u32| ((hex >> shift) & 0xff) as f32 / 255.0;
        Rgba([ch(16), ch(8), ch(0), 1.0])
    }

    fn from_rgb(c: Rgb) -> Rgba {
        Rgba::from_hex(((c.r as u32) << 16) | ((c.g as u32) << 8) | c.b as u32)
    }

    fn dimmed(self) -> Rgba {
        let [r, g, b, a] = self.0;
        Rgba([r * DIM_FACTOR, g * DIM_FACTOR, b * DIM_FACTOR, a])
    }
}

pub struct Theme {
    pub background: Rgba,
    pub foreground: Rgba,
    pub cursor: Rgba,
    pub selection: Rgba,
    pub ansi: [Rgba; 16],
}

impl Theme {
    /// The dark theme. Background, foreground and accents come from the
    /// design; the ANSI palette is chosen to sit with them.
    pub fn dark() -> Theme {
        let h = Rgba::from_hex;
        Theme {
            background: h(0x1a1b1f),
            foreground: h(0xd4d6db),
            cursor: h(0xd4d6db),
            selection: h(0x364260),
            ansi: [
                h(0x2a2c31), // black
                h(0xf28b82), // red
                h(0x8fd19e), // green
                h(0xf0b46a), // yellow
                h(0x82aaff), // blue
                h(0xc792ea), // magenta
                h(0x7fd4d4), // cyan
                h(0xd4d6db), // white
                h(0x6b7079), // bright black
                h(0xffa59e), // bright red
                h(0xa8e6b5), // bright green
                h(0xffcb8b), // bright yellow
                h(0xa3c0ff), // bright blue
                h(0xdab0f5), // bright magenta
                h(0x9ee6e6), // bright cyan
                h(0xffffff), // bright white
            ],
        }
    }
}

/// The colour to draw for `color`. Colours the running program set with
/// OSC 4/10/11/12 (`overrides`) win over the theme. `Flags::DIM` darkens;
/// bold does not brighten. Callers pass `Flags::empty()` for backgrounds.
pub fn resolve(theme: &Theme, overrides: &Colors, color: Color, flags: Flags) -> Rgba {
    let rgba = match color {
        Color::Spec(rgb) => Rgba::from_rgb(rgb),
        Color::Indexed(i) => indexed(theme, overrides, i as usize),
        Color::Named(n) => named(theme, overrides, n),
    };
    if flags.contains(Flags::DIM) { rgba.dimmed() } else { rgba }
}

fn indexed(theme: &Theme, overrides: &Colors, i: usize) -> Rgba {
    if let Some(rgb) = overrides[i] {
        return Rgba::from_rgb(rgb);
    }
    match i {
        0..16 => theme.ansi[i],
        16..232 => {
            // 6×6×6 colour cube.
            const LEVELS: [u32; 6] = [0x00, 0x5f, 0x87, 0xaf, 0xd7, 0xff];
            let n = i - 16;
            let (r, g, b) = (LEVELS[n / 36], LEVELS[(n / 6) % 6], LEVELS[n % 6]);
            Rgba::from_hex((r << 16) | (g << 8) | b)
        },
        _ => {
            // 24-step grey ramp.
            let v = 8 + 10 * (i as u32 - 232);
            Rgba::from_hex((v << 16) | (v << 8) | v)
        },
    }
}

fn named(theme: &Theme, overrides: &Colors, n: NamedColor) -> Rgba {
    if let Some(rgb) = overrides[n] {
        return Rgba::from_rgb(rgb);
    }
    let idx = n as usize;
    match n {
        NamedColor::Foreground | NamedColor::BrightForeground => theme.foreground,
        NamedColor::Background => theme.background,
        NamedColor::Cursor => theme.cursor,
        NamedColor::DimForeground => theme.foreground.dimmed(),
        _ if idx < 16 => indexed(theme, overrides, idx),
        // DimBlack..DimWhite: the matching normal colour, darkened.
        _ => {
            let base = idx - NamedColor::DimBlack as usize;
            indexed(theme, overrides, base.min(7)).dimmed()
        },
    }
}

/// The colour to report for an OSC 4/10/11/12 query: palette index 0–255,
/// 256 foreground, 257 background, 258 cursor. A colour the program set
/// itself wins over the theme.
pub fn query_colour(theme: &Theme, overrides: &Colors, index: usize) -> Rgb {
    let c = match index {
        0..256 => indexed(theme, overrides, index),
        256 => named(theme, overrides, NamedColor::Foreground),
        257 => named(theme, overrides, NamedColor::Background),
        _ => named(theme, overrides, NamedColor::Cursor),
    };
    let byte = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
    Rgb { r: byte(c.0[0]), g: byte(c.0[1]), b: byte(c.0[2]) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alacritty_terminal::vte::ansi::{NamedColor, Rgb};

    fn close(a: Rgba, b: Rgba) -> bool {
        a.0.iter().zip(b.0.iter()).all(|(x, y)| (x - y).abs() < 0.002)
    }

    #[test]
    fn from_hex_is_srgb_unit_floats() {
        assert_eq!(Rgba::from_hex(0xff0080), Rgba([1.0, 0.0, 128.0 / 255.0, 1.0]));
    }

    #[test]
    fn dark_theme_uses_spec_colours() {
        let t = Theme::dark();
        assert_eq!(t.background, Rgba::from_hex(0x1a1b1f));
        assert_eq!(t.foreground, Rgba::from_hex(0xd4d6db));
    }

    #[test]
    fn named_foreground_is_theme_fg() {
        let t = Theme::dark();
        let c = resolve(&t, &Colors::default(), Color::Named(NamedColor::Foreground), Flags::empty());
        assert_eq!(c, t.foreground);
    }

    #[test]
    fn named_ansi_red_is_palette_entry() {
        let t = Theme::dark();
        let c = resolve(&t, &Colors::default(), Color::Named(NamedColor::Red), Flags::empty());
        assert_eq!(c, t.ansi[1]);
    }

    #[test]
    fn indexed_low_16_use_palette() {
        let t = Theme::dark();
        assert_eq!(resolve(&t, &Colors::default(), Color::Indexed(12), Flags::empty()), t.ansi[12]);
    }

    #[test]
    fn indexed_256_cube_and_greys() {
        let t = Theme::dark();
        let o = Colors::default();
        assert_eq!(resolve(&t, &o, Color::Indexed(196), Flags::empty()), Rgba::from_hex(0xff0000));
        assert_eq!(resolve(&t, &o, Color::Indexed(16), Flags::empty()), Rgba::from_hex(0x000000));
        assert_eq!(resolve(&t, &o, Color::Indexed(110), Flags::empty()), Rgba::from_hex(0x87afd7));
        assert_eq!(resolve(&t, &o, Color::Indexed(232), Flags::empty()), Rgba::from_hex(0x080808));
        assert_eq!(resolve(&t, &o, Color::Indexed(255), Flags::empty()), Rgba::from_hex(0xeeeeee));
    }

    #[test]
    fn truecolor_passes_through() {
        let t = Theme::dark();
        let c = resolve(&t, &Colors::default(), Color::Spec(Rgb { r: 1, g: 2, b: 3 }), Flags::empty());
        assert_eq!(c, Rgba::from_hex(0x010203));
    }

    #[test]
    fn dim_flag_darkens() {
        let t = Theme::dark();
        let c = resolve(&t, &Colors::default(), Color::Named(NamedColor::Foreground), Flags::DIM);
        let f = t.foreground.0;
        assert!(close(c, Rgba([f[0] * 2.0 / 3.0, f[1] * 2.0 / 3.0, f[2] * 2.0 / 3.0, 1.0])), "{c:?}");
    }

    #[test]
    fn named_dim_colour_is_darker_palette_entry() {
        let t = Theme::dark();
        let c = resolve(&t, &Colors::default(), Color::Named(NamedColor::DimRed), Flags::empty());
        let r = t.ansi[1].0;
        assert!(close(c, Rgba([r[0] * 2.0 / 3.0, r[1] * 2.0 / 3.0, r[2] * 2.0 / 3.0, 1.0])), "{c:?}");
    }

    #[test]
    fn bold_does_not_brighten() {
        let t = Theme::dark();
        let c = resolve(&t, &Colors::default(), Color::Named(NamedColor::Red), Flags::BOLD);
        assert_eq!(c, t.ansi[1]);
    }

    #[test]
    fn program_set_palette_overrides_theme() {
        let t = Theme::dark();
        let mut o = Colors::default();
        o[1] = Some(Rgb { r: 0x12, g: 0x34, b: 0x56 });
        assert_eq!(resolve(&t, &o, Color::Indexed(1), Flags::empty()), Rgba::from_hex(0x123456));
        assert_eq!(resolve(&t, &o, Color::Named(NamedColor::Red), Flags::empty()), Rgba::from_hex(0x123456));
    }

    #[test]
    fn program_set_foreground_overrides_theme() {
        let t = Theme::dark();
        let mut o = Colors::default();
        o[NamedColor::Foreground] = Some(Rgb { r: 0xaa, g: 0xbb, b: 0xcc });
        let c = resolve(&t, &o, Color::Named(NamedColor::Foreground), Flags::empty());
        assert_eq!(c, Rgba::from_hex(0xaabbcc));
    }

    fn rgb(hex: u32) -> Rgb {
        Rgb { r: (hex >> 16) as u8, g: (hex >> 8) as u8, b: hex as u8 }
    }

    #[test]
    fn query_background_and_foreground_report_theme() {
        let t = Theme::dark();
        assert_eq!(query_colour(&t, &Colors::default(), 257), rgb(0x1a1b1f));
        assert_eq!(query_colour(&t, &Colors::default(), 256), rgb(0xd4d6db));
        assert_eq!(query_colour(&t, &Colors::default(), 258), rgb(0xd4d6db));
    }

    #[test]
    fn query_palette_entries() {
        let t = Theme::dark();
        let red = t.ansi[1].0;
        let want = Rgb { r: (red[0] * 255.0).round() as u8, g: (red[1] * 255.0).round() as u8, b: (red[2] * 255.0).round() as u8 };
        assert_eq!(query_colour(&t, &Colors::default(), 1), want);
        assert_eq!(query_colour(&t, &Colors::default(), 16), rgb(0x000000));
        assert_eq!(query_colour(&t, &Colors::default(), 231), rgb(0xffffff));
    }

    #[test]
    fn query_prefers_program_override() {
        let mut c = Colors::default();
        c[NamedColor::Background] = Some(rgb(0x123456));
        assert_eq!(query_colour(&Theme::dark(), &c, 257), rgb(0x123456));
    }
}
