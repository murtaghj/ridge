//! Tab titles and other chrome text: one line in the system UI font.

use cosmic_text::{Attrs, Buffer, Family, FontSystem, Metrics, Shaping, Weight};

use super::cells::GlyphInstance;
use super::glyphs::GlyphCache;
use crate::theme::Rgba;

/// The system UI font family to use, the first one installed.
pub fn ui_family(fonts: &FontSystem) -> &'static str {
    #[cfg(target_os = "macos")]
    const CANDIDATES: &[&str] = &["SF Pro Text", "SF Pro", "System Font", ".AppleSystemUIFont", "Helvetica Neue"];
    #[cfg(not(target_os = "macos"))]
    const CANDIDATES: &[&str] = &["Inter", "Cantarell", "Noto Sans", "DejaVu Sans"];
    CANDIDATES
        .iter()
        .copied()
        .find(|name| fonts.db().faces().any(|f| f.families.iter().any(|(n, _)| n == name)))
        .unwrap_or("sans-serif")
}

/// Attributes for UI text in `family` at `weight` (400 regular, 500 medium).
pub fn ui_attrs(family: &'static str, weight: u16) -> Attrs<'static> {
    Attrs::new().family(Family::Name(family)).weight(Weight(weight))
}

/// Use the same face to measure and draw each line, including wrapped
/// commands in approval cards.
#[derive(Clone, Copy)]
pub(crate) enum Face {
    Interface,
    Command,
}

impl Face {
    fn family(self, fonts: &FontSystem) -> &'static str {
        match self {
            Self::Interface => ui_family(fonts),
            Self::Command => super::glyphs::FAMILY,
        }
    }
}

/// A stretch of text in one colour and weight.
pub struct UiRun {
    pub text: String,
    pub colour: Rgba,
    pub weight: u16,
}

/// Shape `runs` as one line at `px` (physical) with the line box's top-left
/// at `origin`, appending glyphs to `out`. Glyphs that would cross
/// `origin.x + max_w` are dropped: a plain clip. Returns the width drawn.
pub fn layout_ui_text(
    cache: &mut GlyphCache,
    runs: &[UiRun],
    px: f32,
    origin: [f32; 2],
    max_w: f32,
    out: &mut Vec<GlyphInstance>,
) -> f32 {
    layout_text(Face::Interface, cache, runs, px, origin, max_w, out)
}

pub(crate) fn layout_text(
    face: Face,
    cache: &mut GlyphCache,
    runs: &[UiRun],
    px: f32,
    origin: [f32; 2],
    max_w: f32,
    out: &mut Vec<GlyphInstance>,
) -> f32 {
    // Shape under the font lock, then rasterise (which takes it again).
    let placed: Vec<(cosmic_text::CacheKey, f32, f32, f32, usize)> = {
        let fonts = cache.fonts().clone();
        let mut fonts = fonts.lock().unwrap_or_else(|p| p.into_inner());
        let family = face.family(&fonts);
        let mut buffer = Buffer::new(&mut fonts, Metrics::new(px, line_height(px)));
        let spans = runs.iter().enumerate().map(|(i, r)| (r.text.as_str(), ui_attrs(family, r.weight).metadata(i)));
        buffer.set_rich_text(spans, &ui_attrs(family, 400), Shaping::Advanced, None);
        buffer.shape_until_scroll(&mut fonts, false);
        buffer
            .layout_runs()
            .take(1)
            .flat_map(|run| {
                let line_y = run.line_y;
                run.glyphs.iter().map(move |g| {
                    let p = g.physical((origin[0], origin[1] + line_y), 1.0);
                    (p.cache_key, p.x as f32, p.y as f32, g.x + g.w, g.metadata)
                })
            })
            .collect()
    };
    let mut drawn = 0.0f32;
    for (key, x, y, right, run) in placed {
        if right > max_w {
            break;
        }
        drawn = right;
        let Some(g) = cache.ui_glyph(key) else { continue };
        let colour = runs.get(run).map_or(Rgba::from_hex(0xffffff), |r| r.colour);
        out.push(GlyphInstance::at(g, x + g.left, y - g.top, colour));
    }
    drawn
}

/// Each grapheme of `text` set as one line at `px` (physical) and
/// `weight`: its byte range in `text` and its width.
pub fn grapheme_widths(cache: &GlyphCache, text: &str, px: f32, weight: u16) -> Vec<(std::ops::Range<usize>, f32)> {
    text_widths(Face::Interface, cache, text, px, weight)
}

pub(crate) fn text_widths(face: Face, cache: &GlyphCache, text: &str, px: f32, weight: u16) -> Vec<(std::ops::Range<usize>, f32)> {
    use unicode_segmentation::UnicodeSegmentation;
    let mut widths: Vec<(std::ops::Range<usize>, f32)> = text.grapheme_indices(true).map(|(i, g)| (i..i + g.len(), 0.0)).collect();
    let fonts = cache.fonts().clone();
    let mut fonts = fonts.lock().unwrap_or_else(|p| p.into_inner());
    let family = face.family(&fonts);
    let mut buffer = Buffer::new(&mut fonts, Metrics::new(px, line_height(px)));
    buffer.set_text(text, &ui_attrs(family, weight), Shaping::Advanced, None);
    buffer.shape_until_scroll(&mut fonts, false);
    // Each glyph's advance goes to the grapheme it starts in.
    for run in buffer.layout_runs().take(1) {
        for g in run.glyphs {
            let k = widths.partition_point(|(r, _)| r.start <= g.start).saturating_sub(1);
            if let Some(w) = widths.get_mut(k) {
                w.1 += g.w;
            }
        }
    }
    widths
}

/// Height of a UI text line box at `px`.
pub fn line_height(px: f32) -> f32 {
    (px * 1.3).ceil()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::render::glyphs::{SharedFonts, load_fonts};
    use std::sync::{Arc, Mutex, OnceLock};

    fn fonts() -> SharedFonts {
        static FONTS: OnceLock<SharedFonts> = OnceLock::new();
        FONTS.get_or_init(|| Arc::new(Mutex::new(load_fonts()))).clone()
    }

    fn run(text: &str) -> UiRun {
        UiRun { text: text.into(), colour: Rgba::from_hex(0xecedf0), weight: 400 }
    }

    #[test]
    fn ui_family_is_installed() {
        let fonts = fonts();
        let fonts = fonts.lock().unwrap();
        let family = ui_family(&fonts);
        let query = cosmic_text::fontdb::Query {
            families: &[cosmic_text::fontdb::Family::Name(family)],
            ..Default::default()
        };
        eprintln!("note: UI family is {family}");
        if family != "sans-serif" {
            assert!(fonts.db().query(&query).is_some(), "{family}");
        }
    }

    #[test]
    fn longer_text_is_wider() {
        let mut cache = GlyphCache::with_fonts(fonts(), 13.0, 2.0);
        let mut out = Vec::new();
        let short = layout_ui_text(&mut cache, &[run("zsh")], 25.0, [0.0, 0.0], 10_000.0, &mut out);
        let n_short = out.len();
        let long = layout_ui_text(&mut cache, &[run("claude — api")], 25.0, [0.0, 0.0], 10_000.0, &mut out);
        assert!(long > short && short > 0.0, "{short} {long}");
        assert!(out.len() > n_short);
    }

    #[test]
    fn clipping_respects_max_width() {
        let mut cache = GlyphCache::with_fonts(fonts(), 13.0, 2.0);
        let mut out = Vec::new();
        let w = layout_ui_text(&mut cache, &[run("a fairly long tab title here")], 25.0, [100.0, 0.0], 80.0, &mut out);
        assert!(w <= 80.0, "{w}");
        assert!(out.iter().all(|g| g.pos[0] + g.size[0] <= 100.0 + 80.0 + 1.0));
        assert!(!out.is_empty());
    }

    #[test]
    fn graphemes_are_measured_whole_and_add_up_to_the_line() {
        let mut cache = GlyphCache::with_fonts(fonts(), 13.0, 2.0);
        let text = "Agent 07 — re\u{301}sume\u{301} 🇬🇧";
        let widths = grapheme_widths(&cache, text, 25.0, 600);
        let pieces: Vec<&str> = widths.iter().map(|(r, _)| &text[r.clone()]).collect();
        assert_eq!(pieces.concat(), text);
        assert!(pieces.contains(&"e\u{301}") && pieces.contains(&"🇬🇧"), "{pieces:?}");
        assert!(widths.iter().filter(|(r, _)| &text[r.clone()] != " ").all(|(_, w)| *w > 0.0), "{widths:?}");
        let sum: f32 = widths.iter().map(|w| w.1).sum();
        let mut out = Vec::new();
        let line = layout_ui_text(&mut cache, &[UiRun { text: text.into(), colour: Rgba::from_hex(0xffffff), weight: 600 }], 25.0, [0.0, 0.0], 10_000.0, &mut out);
        assert!((sum - line).abs() < 0.5, "{sum} {line}");
    }

    #[test]
    fn runs_keep_their_colours() {
        let mut cache = GlyphCache::with_fonts(fonts(), 13.0, 2.0);
        let mut out = Vec::new();
        let dim = Rgba::from_hex(0x8b8f98);
        let runs = [run("claude"), UiRun { text: " — api".into(), colour: dim, weight: 400 }];
        layout_ui_text(&mut cache, &runs, 25.0, [0.0, 0.0], 10_000.0, &mut out);
        assert_eq!(out.first().unwrap().colour, runs[0].colour.0);
        assert_eq!(out.last().unwrap().colour, dim.0);
    }

    #[test]
    fn weight_500_is_used_when_the_family_has_it() {
        let fonts = fonts();
        let mut fonts = fonts.lock().unwrap();
        let family = ui_family(&fonts);
        let has_500 = fonts.db().faces().any(|f| {
            f.families.iter().any(|(n, _)| n == family) && f.weight.0 >= 500 && f.weight.0 < 700
        });
        if !has_500 {
            eprintln!("note: {family} has no medium weight; skipping");
            return;
        }
        let mut buffer = cosmic_text::Buffer::new(&mut fonts, cosmic_text::Metrics::new(25.0, 32.0));
        buffer.set_text("claude", &ui_attrs(family, 500), cosmic_text::Shaping::Advanced, None);
        buffer.shape_until_scroll(&mut fonts, false);
        let id = buffer.layout_runs().next().unwrap().glyphs[0].font_id;
        assert!(fonts.db().face(id).unwrap().weight.0 >= 500);
    }
}
