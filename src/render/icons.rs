//! Small stroked icons (tab ×, +, prompt, window buttons), rasterised on the
//! CPU into coverage masks. Shapes are the mockup's SVG strokes.

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Icon {
    Close,
    Plus,
    ChevronDown,
    Filter,
    Search,
    Prompt,
    Minimise,
    Maximise,
    /// The working spinner, frame 0..SPINNER_FRAMES.
    Spinner(u8),
    /// An agent Ridge has no glyph for, at rest.
    Ring,
    /// The keep-awake button's cup.
    Awake,
    /// The Needs You inbox.
    Inbox,
    Claude,
    Codex,
    Opencode,
    Gemini,
}

/// Shared by the rasterised and Core Animation rings, in logical pixels.
/// The inside diameter is 14 px, leaving air around a 12 px agent mask.
pub const SPINNER_SIZE: f32 = 18.0;
pub const SPINNER_RADIUS: f32 = 7.75;
pub const SPINNER_STROKE: f32 = 1.5;

pub const SPINNER_FRAMES: u8 = 12;
pub const SPINNER_FPS: u32 = 6;

type Segment = ((f32, f32), (f32, f32));

/// One icon in its SVG viewBox units: round-capped line segments and/or a
/// stroked rounded square.
struct Shape {
    view_box: f32,
    stroke: f32,
    segments: &'static [Segment],
    /// (x, y, size, corner radius) of a stroked rounded square.
    square: Option<(f32, f32, f32, f32)>,
    /// Stroked arcs: (cx, cy, r, start, sweep), degrees clockwise from
    /// 12 o'clock.
    arcs: Vec<(f32, f32, f32, f32, f32)>,
}

fn shape(icon: Icon) -> Shape {
    match icon {
        Icon::Close => Shape {
            view_box: 10.0,
            stroke: 1.5,
            segments: &[((2.0, 2.0), (8.0, 8.0)), ((8.0, 2.0), (2.0, 8.0))],
            square: None,
            arcs: vec![],
        },
        Icon::ChevronDown => Shape {
            view_box: 16.0,
            stroke: 1.7,
            segments: &[((3.5, 6.0), (8.0, 10.5)), ((8.0, 10.5), (12.5, 6.0))],
            square: None,
            arcs: vec![],
        },
        Icon::Filter => Shape {
            view_box: 16.0,
            stroke: 1.6,
            segments: &[((1.5, 4.0), (14.5, 4.0)), ((4.0, 8.0), (12.0, 8.0)), ((6.5, 12.0), (9.5, 12.0))],
            square: None,
            arcs: vec![],
        },
        Icon::Search => Shape {
            view_box: 16.0,
            stroke: 1.5,
            segments: &[((10.5, 10.5), (14.0, 14.0))],
            square: None,
            arcs: vec![(6.75, 6.75, 5.0, 0.0, 360.0)],
        },
        Icon::Plus => Shape {
            view_box: 12.0,
            stroke: 1.5,
            segments: &[((6.0, 2.0), (6.0, 10.0)), ((2.0, 6.0), (10.0, 6.0))],
            square: None,
            arcs: vec![],
        },
        // M3 4.5 l3 2.5 -3 2.5 M7.5 10 h3.5
        Icon::Prompt => Shape {
            view_box: 14.0,
            stroke: 1.5,
            segments: &[((3.0, 4.5), (6.0, 7.0)), ((6.0, 7.0), (3.0, 9.5)), ((7.5, 10.0), (11.0, 10.0))],
            square: None,
            arcs: vec![],
        },
        Icon::Minimise => Shape {
            view_box: 10.0,
            stroke: 1.4,
            segments: &[((1.5, 5.0), (8.5, 5.0))],
            square: None,
            arcs: vec![],
        },
        Icon::Maximise => Shape {
            view_box: 10.0,
            stroke: 1.3,
            segments: &[],
            square: Some((1.5, 1.5, 7.0, 1.0)),
            arcs: vec![],
        },
        Icon::Spinner(frame) => Shape {
            view_box: SPINNER_SIZE,
            stroke: SPINNER_STROKE,
            segments: &[],
            square: None,
            arcs: vec![(SPINNER_SIZE / 2.0, SPINNER_SIZE / 2.0, SPINNER_RADIUS, f32::from(frame % SPINNER_FRAMES) * 360.0 / f32::from(SPINNER_FRAMES), 270.0)],
        },
        Icon::Ring => Shape { view_box: 14.0, stroke: 1.5, segments: &[], square: None, arcs: vec![(7.0, 7.0, 5.0, 0.0, 360.0)] },
        // Eight rays: four strokes through the centre.
        Icon::Claude => Shape {
            view_box: 14.0,
            stroke: 1.5,
            segments: &[
                ((7.0, 2.0), (7.0, 12.0)),
                ((2.0, 7.0), (12.0, 7.0)),
                ((10.54, 3.46), (3.46, 10.54)),
                ((3.46, 3.46), (10.54, 10.54)),
            ],
            square: None,
            arcs: vec![],
        },
        Icon::Codex => Shape {
            view_box: 14.0,
            stroke: 1.5,
            segments: &[
                ((7.0, 1.75), (11.55, 4.38)),
                ((11.55, 4.38), (11.55, 9.62)),
                ((11.55, 9.62), (7.0, 12.25)),
                ((7.0, 12.25), (2.45, 9.62)),
                ((2.45, 9.62), (2.45, 4.38)),
                ((2.45, 4.38), (7.0, 1.75)),
            ],
            square: None,
            arcs: vec![],
        },
        Icon::Opencode => Shape {
            view_box: 14.0,
            stroke: 1.5,
            segments: &[((5.5, 4.75), (5.5, 9.25))],
            square: Some((2.0, 2.0, 10.0, 2.0)),
            arcs: vec![],
        },
        // A four-point star.
        Icon::Gemini => Shape {
            view_box: 14.0,
            stroke: 1.4,
            segments: &[
                ((7.0, 1.5), (8.2, 5.8)),
                ((8.2, 5.8), (12.5, 7.0)),
                ((12.5, 7.0), (8.2, 8.2)),
                ((8.2, 8.2), (7.0, 12.5)),
                ((7.0, 12.5), (5.8, 8.2)),
                ((5.8, 8.2), (1.5, 7.0)),
                ((1.5, 7.0), (5.8, 5.8)),
                ((5.8, 5.8), (7.0, 1.5)),
            ],
            square: None,
            arcs: vec![],
        },
        // A steaming mug with a curved base and a half-round handle.
        Icon::Awake => Shape {
            view_box: 16.0,
            stroke: 1.5,
            segments: &[
                ((4.5, 1.5), (4.5, 3.0)), ((8.0, 1.5), (8.0, 3.0)),
                ((1.5, 5.5), (11.0, 5.5)), ((1.5, 5.5), (1.5, 10.5)),
                ((11.0, 5.5), (11.0, 10.5)), ((4.5, 13.5), (8.0, 13.5)),
                ((11.0, 6.5), (12.0, 6.5)), ((11.0, 11.5), (12.0, 11.5)),
            ],
            square: None,
            arcs: vec![(4.5, 10.5, 3.0, 180.0, 90.0), (8.0, 10.5, 3.0, 90.0, 90.0), (12.0, 9.0, 2.5, 0.0, 180.0)],
        },
        Icon::Inbox => Shape {
            view_box: 16.0,
            stroke: 1.5,
            segments: &[
                ((1.5, 8.5), (4.0, 2.5)), ((4.0, 2.5), (12.0, 2.5)), ((12.0, 2.5), (14.5, 8.5)),
                ((1.5, 8.5), (5.0, 8.5)), ((5.0, 8.5), (6.5, 10.5)), ((6.5, 10.5), (9.5, 10.5)),
                ((9.5, 10.5), (11.0, 8.5)), ((11.0, 8.5), (14.5, 8.5)),
                ((1.5, 8.5), (1.5, 12.0)), ((14.5, 8.5), (14.5, 12.0)), ((3.0, 13.5), (13.0, 13.5)),
            ],
            square: None,
            arcs: vec![(3.0, 12.0, 1.5, 180.0, 90.0), (13.0, 12.0, 1.5, 90.0, 90.0)],
        },
    }
}

/// Distance from `p` to the segment `a`–`b`.
fn segment_distance(p: (f32, f32), a: (f32, f32), b: (f32, f32)) -> f32 {
    let (abx, aby) = (b.0 - a.0, b.1 - a.1);
    let (apx, apy) = (p.0 - a.0, p.1 - a.1);
    let len2 = abx * abx + aby * aby;
    let t = if len2 == 0.0 { 0.0 } else { ((apx * abx + apy * aby) / len2).clamp(0.0, 1.0) };
    let (dx, dy) = (apx - t * abx, apy - t * aby);
    (dx * dx + dy * dy).sqrt()
}

/// Distance from `p` to an arc (see [`Shape::arcs`]).
fn arc_distance(p: (f32, f32), (cx, cy, r, start, sweep): (f32, f32, f32, f32, f32)) -> f32 {
    let (dx, dy) = (p.0 - cx, p.1 - cy);
    let angle = dx.atan2(-dy).to_degrees().rem_euclid(360.0);
    if sweep >= 360.0 || (angle - start).rem_euclid(360.0) <= sweep {
        return ((dx * dx + dy * dy).sqrt() - r).abs();
    }
    let end = |deg: f32| {
        let rad = deg.to_radians();
        (cx + r * rad.sin(), cy - r * rad.cos())
    };
    let (a, b) = (end(start), end(start + sweep));
    let dist = |q: (f32, f32)| ((p.0 - q.0).powi(2) + (p.1 - q.1).powi(2)).sqrt();
    dist(a).min(dist(b))
}

/// Distance from `p` to the outline of a rounded square.
fn square_outline_distance(p: (f32, f32), (x, y, size, r): (f32, f32, f32, f32)) -> f32 {
    let half = size / 2.0;
    let (cx, cy) = (x + half, y + half);
    let (qx, qy) = ((p.0 - cx).abs() - (half - r), (p.1 - cy).abs() - (half - r));
    let outside = (qx.max(0.0).powi(2) + qy.max(0.0).powi(2)).sqrt();
    let signed = outside + qx.max(qy).min(0.0) - r;
    signed.abs()
}

/// An R8 coverage mask `px × px`, 0 = empty, 255 = fully covered. Each
/// pixel's coverage is how far its centre lies inside the stroke, with a
/// one-pixel soft edge.
pub fn rasterise_icon(icon: Icon, px: u32) -> Vec<u8> {
    let s = shape(icon);
    let scale = px as f32 / s.view_box;
    let half_stroke_px = s.stroke * scale / 2.0;
    let mut mask = vec![0u8; (px * px) as usize];
    for y in 0..px {
        for x in 0..px {
            let p = ((x as f32 + 0.5) / scale, (y as f32 + 0.5) / scale);
            let mut d = f32::INFINITY;
            for &(a, b) in s.segments {
                d = d.min(segment_distance(p, a, b));
            }
            if let Some(sq) = s.square {
                d = d.min(square_outline_distance(p, sq));
            }
            for &arc in &s.arcs {
                d = d.min(arc_distance(p, arc));
            }
            let coverage = (half_stroke_px - d * scale + 0.5).clamp(0.0, 1.0);
            mask[(y * px + x) as usize] = (coverage * 255.0).round() as u8;
        }
    }
    mask
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(mask: &[u8], px: u32, x: u32, y: u32) -> u8 {
        mask[(y * px + x) as usize]
    }

    fn area(mask: &[u8]) -> f32 {
        mask.iter().map(|&v| v as f32 / 255.0).sum()
    }

    #[test]
    fn spinner_frames_differ() {
        let (a, b) = (rasterise_icon(Icon::Spinner(0), 28), rasterise_icon(Icon::Spinner(3), 28));
        assert!(area(&a) > 1.0 && area(&b) > 1.0);
        assert_ne!(a, b);
    }

    #[test]
    fn agent_glyphs_differ_from_each_other_and_the_prompt() {
        let icons = [Icon::Prompt, Icon::Ring, Icon::Claude, Icon::Codex, Icon::Opencode, Icon::Gemini, Icon::Awake];
        let masks: Vec<_> = icons.iter().map(|&i| rasterise_icon(i, 28)).collect();
        for (i, a) in masks.iter().enumerate() {
            assert!(area(a) > 1.0, "{:?} is empty", icons[i]);
            for (j, b) in masks.iter().enumerate().skip(i + 1) {
                assert_ne!(a, b, "{:?} and {:?} look the same", icons[i], icons[j]);
            }
        }
    }

    #[test]
    fn close_icon_is_symmetric() {
        let px = 18;
        let m = rasterise_icon(Icon::Close, px);
        for y in 0..px {
            for x in 0..px {
                let (a, b) = (at(&m, px, x, y), at(&m, px, px - 1 - x, y));
                assert!(a.abs_diff(b) <= 1, "({x},{y}) {a} vs {b}");
            }
        }
    }

    #[test]
    fn close_icon_covers_its_centre_and_not_its_corners() {
        let m = rasterise_icon(Icon::Close, 18);
        assert!(at(&m, 18, 9, 9) >= 200);
        assert_eq!(at(&m, 18, 0, 0), 0);
    }

    #[test]
    fn plus_icon_is_a_cross() {
        let px = 24;
        let m = rasterise_icon(Icon::Plus, px);
        let mid = px / 2;
        let row = (4..px - 4).filter(|&x| at(&m, px, x, mid) > 128 || at(&m, px, x, mid - 1) > 128).count();
        let col = (4..px - 4).filter(|&y| at(&m, px, mid, y) > 128 || at(&m, px, mid - 1, y) > 128).count();
        assert!(row as u32 >= px - 10 && col as u32 >= px - 10, "row {row} col {col}");
        assert_eq!(at(&m, px, 0, 0), 0);
        assert_eq!(at(&m, px, px - 1, px - 1), 0);
    }

    #[test]
    fn every_icon_has_coverage() {
        for icon in [Icon::Close, Icon::Plus, Icon::Prompt, Icon::Minimise, Icon::Maximise, Icon::Search, Icon::ChevronDown] {
            assert!(area(&rasterise_icon(icon, 28)) > 10.0, "{icon:?}");
        }
    }

    #[test]
    fn icons_scale() {
        for icon in [Icon::Close, Icon::Prompt, Icon::Maximise, Icon::Awake, Icon::Inbox] {
            let small = area(&rasterise_icon(icon, 14));
            let big = area(&rasterise_icon(icon, 28));
            let ratio = big / small;
            assert!((3.0..=5.0).contains(&ratio), "{icon:?} ratio {ratio}");
        }
    }
}
