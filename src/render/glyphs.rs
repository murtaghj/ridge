//! Fonts, cell metrics, and rasterising glyphs into the atlases.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use cosmic_text::fontdb;
use cosmic_text::{
    Attrs, Buffer, Family, FontSystem, Metrics, Shaping, Style, SwashCache, SwashContent, Weight,
};

use super::atlas::{Atlas, AtlasRect};
use super::icons::{Icon, rasterise_icon};

/// The font database, loaded once (slow) and shared by every window's
/// glyph cache.
pub type SharedFonts = Arc<Mutex<FontSystem>>;

/// The bundled terminal font (the no-ligature build of JetBrains Mono).
pub(super) const FAMILY: &str = "JetBrains Mono NL";
const FONT_FILES: [&[u8]; 4] = [
    include_bytes!("../../assets/fonts/JetBrainsMonoNL-Regular.ttf"),
    include_bytes!("../../assets/fonts/JetBrainsMonoNL-Bold.ttf"),
    include_bytes!("../../assets/fonts/JetBrainsMonoNL-Italic.ttf"),
    include_bytes!("../../assets/fonts/JetBrainsMonoNL-BoldItalic.ttf"),
];

/// Points to logical pixels. macOS treats 1 pt as 1 logical px (Terminal.app,
/// iTerm2); elsewhere the usual 96 dpi convention applies.
#[cfg(target_os = "macos")]
const PT_TO_PX: f32 = 1.0;
#[cfg(not(target_os = "macos"))]
const PT_TO_PX: f32 = 96.0 / 72.0;

pub const ATLAS_SIZE: u32 = 2048;

/// Cell size and baseline, in physical pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CellMetrics {
    pub width: f32,
    pub height: f32,
    pub baseline: f32,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct GlyphKey {
    pub ch: char,
    pub bold: bool,
    pub italic: bool,
    /// Combining characters attached to `ch`.
    pub zerowidth: Vec<char>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GlyphKind {
    /// Coverage only (R8); tinted by the cell's foreground colour.
    Mask,
    /// Full colour (RGBA), e.g. emoji.
    Colour,
}

/// A rasterised glyph's place in its atlas. `left`/`top` are the bitmap's
/// offset from the cell's left edge and from the baseline (up is positive).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Glyph {
    pub rect: AtlasRect,
    pub kind: GlyphKind,
    pub left: f32,
    pub top: f32,
}

/// Pixels to copy into an atlas texture before the next draw.
pub struct Upload {
    pub kind: GlyphKind,
    pub rect: AtlasRect,
    pub pixels: Vec<u8>,
}

/// Rasterises glyphs on demand into two atlases (coverage masks and colour
/// glyphs) and queues the pixels for the renderer to upload.
pub struct GlyphCache {
    fonts: SharedFonts,
    emoji_family: Option<&'static str>,
    rasteriser: SwashCache,
    mask_atlas: Atlas,
    colour_atlas: Atlas,
    /// `None` = looked up, nothing to draw (spaces, missing glyphs).
    glyphs: HashMap<GlyphKey, Option<Glyph>>,
    /// Chrome icons, keyed by icon and size in physical px.
    icons: HashMap<(Icon, u32), Option<Glyph>>,
    /// UI-font glyphs (tab titles), keyed by cosmic-text's own key.
    ui_glyphs: HashMap<cosmic_text::CacheKey, Option<Glyph>>,
    uploads: Vec<Upload>,
    font_size_pt: f32,
    scale: f32,
    metrics: CellMetrics,
}

/// Load the bundled font and the system fonts (for fallback). This is the
/// slow part of start-up, so the app runs it on a thread while the window
/// is being created.
pub fn load_fonts() -> FontSystem {
    let mut fonts = FontSystem::new();
    for data in FONT_FILES {
        fonts.db_mut().load_font_data(data.to_vec());
    }
    fonts
}

// DejaVu Sans covers some emoji in monochrome and comes before Noto
// in the default Linux fallback order. Keep digits, plain symbols and
// explicit text variants in the terminal font.
fn emoji_presentation(key: &GlyphKey) -> bool {
    use swash::text::Codepoint;
    use unicode_width::UnicodeWidthChar;
    key.ch.is_emoji() && match key.zerowidth.first() {
        Some('\u{fe0e}') => false,
        Some('\u{fe0f}') => true,
        _ => key.ch.width() == Some(2),
    }
}

impl GlyphCache {
    pub fn with_fonts(fonts: SharedFonts, font_size_pt: f32, scale: f32) -> GlyphCache {
        let emoji_family = {
            let fonts = fonts.lock().unwrap_or_else(|p| p.into_inner());
            ["Apple Color Emoji", "Noto Color Emoji"].into_iter().find(|name| {
                fonts.db().faces().any(|f| f.families.iter().any(|(n, _)| n == name))
            })
        };
        let mut cache = GlyphCache {
            fonts,
            emoji_family,
            rasteriser: SwashCache::new(),
            mask_atlas: Atlas::new(ATLAS_SIZE),
            colour_atlas: Atlas::new(ATLAS_SIZE),
            glyphs: HashMap::new(),
            icons: HashMap::new(),
            ui_glyphs: HashMap::new(),
            uploads: Vec::new(),
            font_size_pt,
            scale,
            metrics: CellMetrics { width: 0.0, height: 0.0, baseline: 0.0 },
        };
        cache.reset();
        cache
    }

    pub fn new(font_size_pt: f32, scale: f32) -> GlyphCache {
        GlyphCache::with_fonts(Arc::new(Mutex::new(load_fonts())), font_size_pt, scale)
    }

    pub fn metrics(&self) -> CellMetrics {
        self.metrics
    }

    pub fn font_size(&self) -> f32 {
        self.font_size_pt
    }

    pub fn set_scale(&mut self, scale: f32) {
        if scale != self.scale {
            self.scale = scale;
            self.reset();
        }
    }

    pub fn set_font_size(&mut self, pt: f32) {
        if pt != self.font_size_pt {
            self.font_size_pt = pt;
            self.reset();
        }
    }

    /// The glyph for `key`, rasterising it on first use. `None` when there
    /// is nothing to draw.
    pub fn get(&mut self, key: &GlyphKey) -> Option<&Glyph> {
        if !self.glyphs.contains_key(key) {
            let glyph = match self.rasterise(key) {
                Rasterised::Glyph(g) => Some(g),
                Rasterised::Nothing => None,
                Rasterised::AtlasFull => {
                    // Start over with empty atlases. Glyphs already placed in
                    // the frame being built may be overwritten; the next
                    // frame redraws them correctly.
                    log::warn!("glyph atlas full; clearing");
                    self.clear_atlases();
                    match self.rasterise(key) {
                        Rasterised::Glyph(g) => Some(g),
                        _ => None,
                    }
                },
            };
            self.glyphs.insert(key.clone(), glyph);
        }
        self.glyphs.get(key).and_then(Option::as_ref)
    }

    /// Pixels rasterised since the last call, for the renderer to upload.
    pub fn fonts(&self) -> &SharedFonts {
        &self.fonts
    }

    pub fn scale(&self) -> f32 {
        self.scale
    }

    /// A chrome icon `logical_px` square at the current scale.
    pub fn icon(&mut self, icon: Icon, logical_px: f32) -> Option<&Glyph> {
        let px = (logical_px * self.scale).round().max(1.0) as u32;
        let key = (icon, px);
        if !self.icons.contains_key(&key) {
            let mut glyph = self.place_mask(px, px, rasterise_icon(icon, px));
            if glyph.is_none() && self.mask_atlas_full(px, px) {
                self.clear_atlases();
                glyph = self.place_mask(px, px, rasterise_icon(icon, px));
            }
            self.icons.insert(key, glyph);
        }
        self.icons.get(&key).and_then(Option::as_ref)
    }

    /// A glyph shaped by cosmic-text (UI text), rasterised on first use.
    pub fn ui_glyph(&mut self, key: cosmic_text::CacheKey) -> Option<&Glyph> {
        if !self.ui_glyphs.contains_key(&key) {
            let glyph = match self.rasterise_key(key) {
                Rasterised::Glyph(g) => Some(g),
                Rasterised::Nothing => None,
                Rasterised::AtlasFull => {
                    self.clear_atlases();
                    match self.rasterise_key(key) {
                        Rasterised::Glyph(g) => Some(g),
                        _ => None,
                    }
                },
            };
            self.ui_glyphs.insert(key, glyph);
        }
        self.ui_glyphs.get(&key).and_then(Option::as_ref)
    }

    fn place_mask(&mut self, w: u32, h: u32, pixels: Vec<u8>) -> Option<Glyph> {
        let rect = self.mask_atlas.insert(w, h)?;
        self.uploads.push(Upload { kind: GlyphKind::Mask, rect, pixels });
        Some(Glyph { rect, kind: GlyphKind::Mask, left: 0.0, top: 0.0 })
    }

    fn mask_atlas_full(&self, w: u32, h: u32) -> bool {
        w <= self.mask_atlas.size() && h <= self.mask_atlas.size()
    }

    pub fn take_uploads(&mut self) -> Vec<Upload> {
        std::mem::take(&mut self.uploads)
    }

    fn px_size(&self) -> f32 {
        self.font_size_pt * PT_TO_PX * self.scale
    }

    /// Recompute metrics and drop every rasterised glyph (size changed).
    fn reset(&mut self) {
        self.metrics = self.compute_metrics();
        self.clear_atlases();
    }

    fn clear_atlases(&mut self) {
        self.glyphs.clear();
        self.icons.clear();
        self.ui_glyphs.clear();
        self.uploads.clear();
        self.mask_atlas.clear();
        self.colour_atlas.clear();
    }

    fn compute_metrics(&mut self) -> CellMetrics {
        let px = self.px_size();
        let mut fonts = self.fonts.lock().unwrap_or_else(|p| p.into_inner());
        let id = fonts
            .db()
            .query(&fontdb::Query { families: &[fontdb::Family::Name(FAMILY)], ..Default::default() })
            .expect("bundled font is loaded");
        let font = fonts.get_font(id, Weight::NORMAL).expect("bundled font parses");
        let swash = font.as_swash();
        let m = swash.metrics(&[]).scale(px);
        let advance = swash.glyph_metrics(&[]).scale(px).advance_width(swash.charmap().map('M'));
        CellMetrics {
            width: advance.round().max(1.0),
            height: (m.ascent + m.descent + m.leading).round().max(1.0),
            baseline: (m.ascent + m.leading / 2.0).round(),
        }
    }

    fn rasterise(&mut self, key: &GlyphKey) -> Rasterised {
        let px = self.px_size();
        let text: String = std::iter::once(key.ch).chain(key.zerowidth.iter().copied()).collect();
        let family = self.emoji_family.filter(|_| emoji_presentation(key)).unwrap_or(FAMILY);
        let attrs = Attrs::new()
            .family(Family::Name(family))
            .weight(if key.bold { Weight::BOLD } else { Weight::NORMAL })
            .style(if key.italic { Style::Italic } else { Style::Normal });

        let cache_key = {
            let mut fonts = self.fonts.lock().unwrap_or_else(|p| p.into_inner());
            let mut buffer = Buffer::new(&mut fonts, Metrics::new(px, px * 2.0));
            buffer.set_text(&text, &attrs, Shaping::Advanced, None);
            buffer.shape_until_scroll(&mut fonts, false);
            // Combining sequences usually shape to one glyph; if not, only
            // the base glyph is drawn.
            buffer
                .layout_runs()
                .next()
                .and_then(|run| run.glyphs.first().map(|g| g.physical((0.0, 0.0), 1.0).cache_key))
        };
        match cache_key {
            Some(key) => self.rasterise_key(key),
            None => Rasterised::Nothing,
        }
    }

    fn rasterise_key(&mut self, cache_key: cosmic_text::CacheKey) -> Rasterised {
        let image = {
            let mut fonts = self.fonts.lock().unwrap_or_else(|p| p.into_inner());
            self.rasteriser.get_image_uncached(&mut fonts, cache_key)
        };
        let Some(image) = image else {
            return Rasterised::Nothing;
        };
        let (w, h) = (image.placement.width, image.placement.height);
        if w == 0 || h == 0 {
            return Rasterised::Nothing;
        }
        let (kind, atlas) = match image.content {
            SwashContent::Color => (GlyphKind::Colour, &mut self.colour_atlas),
            SwashContent::Mask | SwashContent::SubpixelMask => (GlyphKind::Mask, &mut self.mask_atlas),
        };
        let Some(rect) = atlas.insert(w, h) else {
            return Rasterised::AtlasFull;
        };
        let pixels = match image.content {
            // We never ask for subpixel masks; keep one channel if one appears.
            SwashContent::SubpixelMask => image.data.chunks(4).map(|p| p[1]).collect(),
            _ => image.data,
        };
        self.uploads.push(Upload { kind, rect, pixels });
        Rasterised::Glyph(Glyph {
            rect,
            kind,
            left: image.placement.left as f32,
            top: image.placement.top as f32,
        })
    }
}

enum Rasterised {
    Glyph(Glyph),
    Nothing,
    AtlasFull,
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Mutex, OnceLock};

    // Loading system fonts is slow; share one cache per scale across tests.
    fn cache(scale: f32) -> std::sync::MutexGuard<'static, GlyphCache> {
        static ONE: OnceLock<Mutex<GlyphCache>> = OnceLock::new();
        static TWO: OnceLock<Mutex<GlyphCache>> = OnceLock::new();
        let cell = if scale == 1.0 { &ONE } else { &TWO };
        // A failed test must not poison the shared cache for every other test.
        cell.get_or_init(|| Mutex::new(GlyphCache::new(13.0, scale)))
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn key(ch: char) -> GlyphKey {
        GlyphKey { ch, bold: false, italic: false, zerowidth: vec![] }
    }

    fn pixels_of(c: &mut GlyphCache, k: &GlyphKey) -> Vec<u8> {
        c.take_uploads();
        c.get(k).expect("glyph");
        let ups = c.take_uploads();
        ups.into_iter().next().map(|u| u.pixels).unwrap_or_default()
    }

    #[test]
    fn cell_size_scales_with_scale_factor() {
        let a = cache(1.0).metrics();
        let b = cache(2.0).metrics();
        assert!((b.width - 2.0 * a.width).abs() <= 1.0, "{a:?} vs {b:?}");
        assert!((b.height - 2.0 * a.height).abs() <= 1.0, "{a:?} vs {b:?}");
    }

    #[test]
    fn monospace_cell_is_integral_and_sane() {
        let m = cache(2.0).metrics();
        assert_eq!(m.width, m.width.round());
        assert_eq!(m.height, m.height.round());
        assert_eq!(m.baseline, m.baseline.round());
        assert!(m.width > 10.0 && m.height > m.width && m.baseline < m.height, "{m:?}");
    }

    #[test]
    fn ascii_rasterises_as_mask() {
        let mut c = cache(2.0);
        let g = *c.get(&key('A')).unwrap();
        assert_eq!(g.kind, GlyphKind::Mask);
        assert!(g.rect.w > 0 && g.rect.h > 0);
        assert!(g.top > 0.0, "capital A sits above the baseline: {g:?}");
    }

    #[test]
    fn upload_matches_rect_size() {
        let mut c = cache(2.0);
        c.take_uploads();
        let g = *c.get(&key('Q')).unwrap();
        let ups = c.take_uploads();
        assert_eq!(ups.len(), 1);
        assert_eq!(ups[0].rect, g.rect);
        assert_eq!(ups[0].pixels.len(), (g.rect.w * g.rect.h) as usize);
    }

    #[test]
    fn second_lookup_uploads_nothing() {
        let mut c = cache(2.0);
        c.get(&key('Z'));
        c.take_uploads();
        c.get(&key('Z'));
        assert!(c.take_uploads().is_empty());
    }

    #[test]
    fn space_has_no_glyph() {
        assert!(cache(2.0).get(&key(' ')).is_none());
    }

    #[test]
    fn bold_and_regular_differ() {
        let mut c = cache(2.0);
        let regular = pixels_of(&mut c, &key('B'));
        let bold = pixels_of(&mut c, &GlyphKey { bold: true, ..key('B') });
        assert_ne!(regular, bold);
    }

    #[test]
    fn cjk_falls_back_to_a_system_font() {
        assert!(cache(2.0).get(&key('你')).is_some());
    }

    #[test]
    fn icon_glyph_is_cached() {
        let mut c = GlyphCache::with_fonts(shared(), 13.0, 2.0);
        c.take_uploads();
        assert!(c.icon(crate::render::icons::Icon::Close, 9.0).is_some());
        assert_eq!(c.take_uploads().len(), 1);
        let g = *c.icon(crate::render::icons::Icon::Close, 9.0).unwrap();
        assert_eq!((g.rect.w, g.rect.h), (18, 18), "9 logical px at scale 2");
        assert!(c.take_uploads().is_empty());
    }

    fn shared() -> SharedFonts {
        static FONTS: OnceLock<SharedFonts> = OnceLock::new();
        FONTS.get_or_init(|| std::sync::Arc::new(Mutex::new(load_fonts()))).clone()
    }

    #[test]
    fn only_emoji_presentation_prefers_the_colour_font() {
        assert!(emoji_presentation(&key('😀')));
        for plain in ['A', '7', '#', '漢', '❤'] {
            assert!(!emoji_presentation(&key(plain)), "{plain}");
        }
        let mut heart = key('❤');
        heart.zerowidth.push('\u{fe0f}');
        assert!(emoji_presentation(&heart));
        let mut text = key('😀');
        text.zerowidth.push('\u{fe0e}');
        assert!(!emoji_presentation(&text));
    }

    #[test]
    fn emoji_rasterises_as_colour() {
        let mut c = cache(2.0);
        // Without a colour emoji font (e.g. a bare Fedora container) the
        // fallback may be a black-and-white glyph from another font.
        let colour_font = c.fonts.lock().unwrap().db().faces().any(|f| {
            f.families.iter().any(|(name, _)| name.contains("Color Emoji") || name.contains("Colour Emoji"))
        });
        match c.get(&key('😀')) {
            Some(g) if colour_font => assert_eq!(g.kind, GlyphKind::Colour),
            _ => eprintln!("note: no colour emoji font installed; skipping"),
        }
    }

    #[test]
    fn prebuilt_fonts_give_the_same_cache() {
        let a = GlyphCache::with_fonts(shared(), 13.0, 2.0).metrics();
        assert_eq!(a, cache(2.0).metrics());
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn mac_default_increases_type_size_without_losing_columns() {
        for scale in [1.0, 2.0] {
            let mut c = GlyphCache::with_fonts(shared(), 13.0, scale);
            let before = c.metrics();
            c.set_font_size(crate::app::DEFAULT_FONT_PT);
            assert!(c.font_size() > 13.0);
            assert_eq!(c.metrics().width, before.width);
            assert!(c.metrics().height >= before.height);
        }
    }

    #[test]
    fn set_font_size_changes_metrics() {
        let mut c = GlyphCache::new(13.0, 1.0);
        let before = c.metrics();
        c.set_font_size(26.0);
        assert_eq!(c.font_size(), 26.0);
        assert!(c.metrics().width > before.width * 1.8);
    }
}
