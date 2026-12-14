//! Fitting a tab's title to the room it has, so crowded tabs stay apart.
//! A tab you are not in drops the words it shares with other titles at
//! its start and at its end (`Agent ` and ` — ridge` among `Agent NN —
//! ridge`) and shows what is left, its end if even that is too long. The
//! tab you are in keeps its start and its end. Pure: the caller measures
//! each grapheme.

use std::ops::Range;

/// What stands for what was cut out.
pub const ELLIPSIS: &str = "…";

/// Part of a fitted title: graphemes kept (by index), or an ellipsis.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Piece {
    Keep(Range<usize>),
    Ellipsis,
}

/// A title fitted to its room. No pieces: no title at all.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Fit {
    pub pieces: Vec<Piece>,
    /// Its width, by the widths it was given.
    pub w: f32,
    /// How many graphemes it keeps.
    pub kept: usize,
}

/// A tab's title, measured: each grapheme and its width, the first
/// `name_n` its name, the next `sep_n` the separator, the rest its folder.
pub struct Title<'a> {
    pub graphemes: &'a [(&'a str, f32)],
    pub name_n: usize,
    pub sep_n: usize,
}

/// Graphemes `range` of `graphemes`, whole if they fit in `max_w`, else cut
/// in the middle: graphemes from the start and the end in turn, the start
/// first, an ellipsis (`ellipsis_w` wide) between. Empty when not even the
/// ellipsis fits. A grapheme is never split.
pub fn fit_middle(graphemes: &[(&str, f32)], range: Range<usize>, ellipsis_w: f32, max_w: f32) -> Fit {
    let whole = width(graphemes, range.clone());
    if whole <= max_w {
        return Fit { kept: range.len(), pieces: vec![Piece::Keep(range)], w: whole };
    }
    if ellipsis_w > max_w {
        return Fit::default();
    }
    // Take from the start, then the end, in turn, until the next will not fit.
    let (mut start, mut end, mut w) = (range.start, range.end, ellipsis_w);
    while start < end {
        let next = if (start - range.start + range.end - end).is_multiple_of(2) { start } else { end - 1 };
        if w + graphemes[next].1 > max_w {
            break;
        }
        w += graphemes[next].1;
        if next == start { start += 1 } else { end -= 1 }
    }
    // No blank straight after the ellipsis; the start has its room.
    while end < range.end && blank(graphemes[end].0) {
        w -= graphemes[end].1;
        end += 1;
    }
    while start < end && w + graphemes[start].1 <= max_w {
        w += graphemes[start].1;
        start += 1;
    }
    let mut pieces = Vec::new();
    if start > range.start {
        pieces.push(Piece::Keep(range.start..start));
    }
    pieces.push(Piece::Ellipsis);
    if end < range.end {
        pieces.push(Piece::Keep(end..range.end));
    }
    Fit { pieces, w, kept: start - range.start + range.end - end }
}

/// The widths of graphemes `range`, summed.
fn width(graphemes: &[(&str, f32)], range: Range<usize>) -> f32 {
    graphemes[range].iter().map(|g| g.1).sum()
}

/// Whether a grapheme (or a word) is blank.
fn blank(text: &str) -> bool {
    text.chars().all(char::is_whitespace)
}

/// Graphemes `range`, whole if they fit, else an ellipsis and as many of
/// their last graphemes as fit (`…12`).
pub fn fit_end(graphemes: &[(&str, f32)], range: Range<usize>, ellipsis_w: f32, max_w: f32) -> Fit {
    let whole = width(graphemes, range.clone());
    if whole <= max_w {
        return Fit { kept: range.len(), pieces: vec![Piece::Keep(range)], w: whole };
    }
    if ellipsis_w > max_w {
        return Fit::default();
    }
    let (mut start, mut w) = (range.end, ellipsis_w);
    while start > range.start && w + graphemes[start - 1].1 <= max_w {
        start -= 1;
        w += graphemes[start].1;
    }
    // No blank straight after the ellipsis.
    while start < range.end && blank(graphemes[start].0) {
        w -= graphemes[start].1;
        start += 1;
    }
    let mut pieces = vec![Piece::Ellipsis];
    if start < range.end {
        pieces.push(Piece::Keep(start..range.end));
    }
    Fit { pieces, w, kept: range.end - start }
}

/// The tab you are in: its name first, cut in the middle if it must be,
/// then as much of its folder, after the separator, as there is room for,
/// cut the same way. The folder goes when less than two of its graphemes
/// would show (unless that is all of it, as `~` is); the whole title goes
/// rather than show less than two graphemes.
pub fn fit_title(title: &Title, ellipsis_w: f32, max_w: f32) -> Fit {
    let g = title.graphemes;
    let all = fit_middle(g, 0..g.len(), ellipsis_w, max_w);
    if all.kept == g.len() {
        return all;
    }
    let mut fit = fit_middle(g, 0..title.name_n, ellipsis_w, max_w);
    if visible(g, &fit) < 2 && fit.kept < title.name_n {
        return Fit::default();
    }
    let sep = title.name_n..(title.name_n + title.sep_n).min(g.len());
    let folder_n = g.len() - sep.end;
    if folder_n > 0 {
        let folder = fit_middle(g, sep.end..g.len(), ellipsis_w, max_w - fit.w - width(g, sep.clone()));
        if visible(g, &folder) >= 2 || (folder.kept > 0 && folder.kept == folder_n) {
            fit.w += width(g, sep.clone()) + folder.w;
            fit.kept += sep.len() + folder.kept;
            fit.pieces.push(Piece::Keep(sep));
            fit.pieces.extend(folder.pieces);
        }
    }
    fit
}

/// A tab you are not in, whose telling part is graphemes `part` (see
/// [`telling_parts`]): whole if it all fits; else that part alone, or its
/// end (`…12`) if even that is too long. Nothing rather than less than two
/// graphemes that are not blank, cut from more.
pub fn fit_other(title: &Title, part: Range<usize>, ellipsis_w: f32, max_w: f32) -> Fit {
    let g = title.graphemes;
    let all = width(g, 0..g.len());
    if all <= max_w {
        return Fit { pieces: vec![Piece::Keep(0..g.len())], w: all, kept: g.len() };
    }
    worth_showing(g, fit_end(g, part.clone(), ellipsis_w, max_w), part.len())
}

/// `fit` of a part `len` graphemes long, or nothing if it shows less than
/// two that are not blank, cut from more.
fn worth_showing(graphemes: &[(&str, f32)], fit: Fit, len: usize) -> Fit {
    let seen = visible(graphemes, &fit);
    if seen >= 2 || (seen >= 1 && fit.kept == len) { fit } else { Fit::default() }
}

/// What tells each of `titles` from the others, as a byte range of it in
/// whole words: all of it but the most it shares at its start with any
/// other title, and the most it shares at its end with any other. A title
/// that shares nothing with it asks nothing of it, and one just like it
/// cannot be told from it at all.
pub fn telling_parts(titles: &[&str]) -> Vec<Range<usize>> {
    use unicode_segmentation::UnicodeSegmentation;
    let words: Vec<Vec<&str>> = titles.iter().map(|t| t.split_word_bounds().collect()).collect();
    let part = |k: usize| {
        let (w, n) = (&words[k], words[k].len());
        // Past the most it shares at its start with any other, short of the
        // most it shares at its end: so that it keeps, from each other
        // title, a word where the two differ.
        let (mut start, mut end) = (0, n);
        for (j, o) in words.iter().enumerate() {
            let p = w.iter().zip(o).take_while(|(a, b)| a == b).count();
            let s = w.iter().rev().zip(o.iter().rev()).take_while(|(a, b)| a == b).count();
            // Itself, one just like it, or one it lies within at both ends.
            if j == k || titles[j] == titles[k] || p >= n - s {
                continue;
            }
            start = start.max(p);
            end = end.min(n - s);
        }
        let (mut a, mut b) = (start.min(end.saturating_sub(1)), end.max(start + 1).min(n));
        while a < b && blank(w[a]) {
            a += 1;
        }
        while b > a && blank(w[b - 1]) {
            b -= 1;
        }
        let byte = |i: usize| w[..i].iter().map(|x| x.len()).sum::<usize>();
        if a < b { byte(a)..byte(b) } else { 0..titles[k].len() }
    };
    (0..titles.len()).map(part).collect()
}

/// The graphemes that lie in bytes `bytes` of their text.
fn graphemes_in(graphemes: &[(&str, f32)], bytes: Range<usize>) -> Range<usize> {
    let starts: Vec<usize> = graphemes.iter().scan(0, |at, g| Some(std::mem::replace(at, *at + g.0.len()))).collect();
    let first = starts.iter().position(|&b| b >= bytes.start).unwrap_or(graphemes.len());
    let end = starts.iter().position(|&b| b >= bytes.end).unwrap_or(graphemes.len());
    first..end.max(first)
}

/// A fit's text, as it reads.
fn text_of(graphemes: &[(&str, f32)], fit: &Fit) -> String {
    runs(graphemes, fit, 0).into_iter().map(|r| r.0).collect()
}

/// The labels of tabs you are not in, one a title. `texts` and `titles`
/// are every title the strip shows (the tab you are in's too, so no label
/// depends on which that is), as text and measured, each fitted to `room`
/// by [`fit_other`] with its [`telling_parts`]. Labels still alike for
/// titles that are not show their part's start and end instead, then its
/// start, then their whole title's end, then its start and end; if they
/// are alike still, each in strip order takes the first of those unlike
/// the labels before it, or none. `slack` comes off the room when a
/// label is cut (kerning across a cut is not in the sums).
pub fn label_others(texts: &[&str], titles: &[Title], ellipsis_w: f32, room: f32, slack: f32) -> Vec<Fit> {
    const LAST: usize = 4;
    let parts: Vec<Range<usize>> = titles.iter().zip(telling_parts(texts)).map(|(t, p)| graphemes_in(t.graphemes, p)).collect();
    let fit_at = |k: usize, step: usize| {
        let g = titles[k].graphemes;
        let (part, all) = (parts[k].clone(), 0..g.len());
        let whole = width(g, all.clone());
        if whole <= room {
            return Fit { pieces: vec![Piece::Keep(all)], w: whole, kept: g.len() };
        }
        let fit = |room: f32| match step {
            0 => fit_end(g, part.clone(), ellipsis_w, room),
            1 => fit_middle(g, part.clone(), ellipsis_w, room),
            2 => fit_start(g, part.clone(), ellipsis_w, room),
            3 => fit_end(g, all.clone(), ellipsis_w, room),
            _ => fit_middle(g, all.clone(), ellipsis_w, room),
        };
        let mut fitted = fit(room);
        if fitted.pieces.contains(&Piece::Ellipsis) {
            fitted = fit(room - slack);
        }
        worth_showing(g, fitted, if step >= 3 { g.len() } else { part.len() })
    };
    let n = titles.len();
    let mut steps = vec![0; n];
    let mut fits: Vec<Fit> = (0..n).map(|k| fit_at(k, 0)).collect();
    // Labels alike for titles that are not: each shows something else.
    for _ in 0..LAST {
        let labels: Vec<String> = (0..n).map(|k| text_of(titles[k].graphemes, &fits[k])).collect();
        let alike: Vec<usize> = (0..n).filter(|&k| steps[k] < LAST && !labels[k].is_empty() && (0..n).any(|j| texts[j] != texts[k] && labels[j] == labels[k])).collect();
        if alike.is_empty() {
            break;
        }
        for k in alike {
            steps[k] += 1;
            fits[k] = fit_at(k, steps[k]);
        }
    }
    let clash = |k: usize, fit: &Fit, fits: &[Fit], before: usize| {
        let label = text_of(titles[k].graphemes, fit);
        !label.is_empty() && (0..before).any(|j| j != k && texts[j] != texts[k] && text_of(titles[j].graphemes, &fits[j]) == label)
    };
    if (0..n).any(|k| clash(k, &fits[k], &fits, n)) {
        // Still alike, however they all change together: in strip order,
        // each takes the first way of showing it unlike those before it.
        fits = (0..n).map(|k| fit_at(k, 0)).collect();
        for k in 0..n {
            if clash(k, &fits[k], &fits, k) {
                // None will do: no label rather than one that misleads.
                fits[k] = (0..=LAST).map(|step| fit_at(k, step)).find(|fit| !clash(k, fit, &fits, k)).unwrap_or_default();
            }
        }
    }
    fits
}

/// Graphemes `range`, whole if they fit, else as many of their first
/// graphemes as fit and an ellipsis (`01…`).
pub fn fit_start(graphemes: &[(&str, f32)], range: Range<usize>, ellipsis_w: f32, max_w: f32) -> Fit {
    let whole = width(graphemes, range.clone());
    if whole <= max_w {
        return Fit { kept: range.len(), pieces: vec![Piece::Keep(range)], w: whole };
    }
    if ellipsis_w > max_w {
        return Fit::default();
    }
    let (mut end, mut w) = (range.start, ellipsis_w);
    while end < range.end && w + graphemes[end].1 <= max_w {
        w += graphemes[end].1;
        end += 1;
    }
    // No blank straight before the ellipsis.
    while end > range.start && blank(graphemes[end - 1].0) {
        end -= 1;
        w -= graphemes[end].1;
    }
    let mut pieces = Vec::new();
    if end > range.start {
        pieces.push(Piece::Keep(range.start..end));
    }
    pieces.push(Piece::Ellipsis);
    Fit { pieces, w, kept: end - range.start }
}

/// How many of a fit's graphemes are not blank.
pub fn visible(graphemes: &[(&str, f32)], fit: &Fit) -> usize {
    fit.pieces
        .iter()
        .map(|p| match p {
            Piece::Keep(r) => graphemes[r.clone()].iter().filter(|g| !blank(g.0)).count(),
            Piece::Ellipsis => 0,
        })
        .sum()
}

/// A fit's text, each run marked whether it is the folder's (from
/// grapheme `name_n` on); an ellipsis goes with what comes before it.
pub fn runs(graphemes: &[(&str, f32)], fit: &Fit, name_n: usize) -> Vec<(String, bool)> {
    let mut out: Vec<(String, bool)> = Vec::new();
    let mut push = |text: &str, folder: bool| match out.last_mut() {
        Some(last) if last.1 == folder => last.0.push_str(text),
        _ => out.push((text.to_string(), folder)),
    };
    for (k, piece) in fit.pieces.iter().enumerate() {
        match piece {
            Piece::Keep(range) => {
                for i in range.clone() {
                    push(graphemes[i].0, i >= name_n);
                }
            },
            Piece::Ellipsis => {
                // With what comes before it; first, with what follows.
                let keep = |p: &Piece| match p {
                    Piece::Keep(r) => Some(r.clone()),
                    Piece::Ellipsis => None,
                };
                let before = fit.pieces[..k].iter().rev().find_map(keep).and_then(|r| r.last());
                let near = before.or_else(|| fit.pieces[k + 1..].iter().find_map(keep).map(|r| r.start));
                push(ELLIPSIS, near.is_some_and(|i| i >= name_n));
            },
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every character one unit wide, as graphemes of `text`.
    fn units(text: &str) -> Vec<(&str, f32)> {
        text.char_indices().map(|(i, c)| (&text[i..i + c.len_utf8()], 1.0)).collect()
    }

    fn text(graphemes: &[(&str, f32)], fit: &Fit) -> String {
        runs(graphemes, fit, graphemes.len()).into_iter().map(|r| r.0).collect()
    }

    fn middle(s: &str, room: f32) -> (String, Fit) {
        let g = units(s);
        let fit = fit_middle(&g, 0..g.len(), 1.0, room);
        (text(&g, &fit), fit)
    }

    /// A `name — folder` title, as a tab shows it.
    fn title(full: &str) -> (Vec<(&str, f32)>, usize, usize) {
        let g = units(full);
        let name_n = full.find(" — ").map_or(g.len(), |b| full[..b].chars().count());
        let sep_n = if name_n < g.len() { 3 } else { 0 };
        (g, name_n, sep_n)
    }

    fn here(full: &str, room: f32) -> String {
        let (g, name_n, sep_n) = title(full);
        text(&g, &fit_title(&Title { graphemes: &g, name_n, sep_n }, 1.0, room))
    }

    /// How tabs you are not in show `all`, in `room`.
    fn labels(all: &[&str], room: f32) -> Vec<String> {
        let measured: Vec<_> = all.iter().map(|t| title(t)).collect();
        let titles: Vec<Title> = measured.iter().map(|(g, name_n, sep_n)| Title { graphemes: g, name_n: *name_n, sep_n: *sep_n }).collect();
        let fits = label_others(all, &titles, 1.0, room, 0.0);
        measured.iter().zip(&fits).map(|((g, ..), fit)| text(g, fit)).collect()
    }

    /// How a tab you are not in shows `full` among `all`, in `room`.
    fn other(full: &str, all: &[&str], room: f32) -> String {
        let k = all.iter().position(|t| *t == full).expect("among them");
        labels(all, room).swap_remove(k)
    }

    /// The part of each of `all` that tells it apart.
    fn parts<'a>(all: &[&'a str]) -> Vec<&'a str> {
        all.iter().zip(telling_parts(all)).map(|(t, r)| &t[r]).collect()
    }

    fn agents(n: usize, folder: &str) -> Vec<String> {
        (1..=n).map(|k| format!("Agent {k:02} — {folder}")).collect()
    }

    /// Scenes a crowded strip can show.
    fn scenes() -> Vec<Vec<String>> {
        let own = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let mut with_shell = agents(8, "ridge");
        with_shell.insert(3, "zsh — ~/x".into());
        let mut two_folders = agents(4, "ridge");
        two_folders.extend(agents(4, "web"));
        let mut numbered_apart = agents(4, "ridge");
        numbered_apart.extend((5..=8).map(|k| format!("Agent {k:02} — web")));
        vec![
            agents(12, "ridge"),
            with_shell,
            two_folders,
            numbered_apart,
            own(&["Agent 01 — ridge", "Agent 01 — web"]),
            own(&["Agent 01 — ridge", "Agent 01 — web", "Agent 02 — ridge", "Agent 02 — web"]),
            (1..=6).map(|k| format!("Agent {k:02} — long project title with repeated prefix")).collect(),
            own(&["Fix the login redirect — web", "Fix the signup page — web", "Fix the login page — web", "claude — api"]),
            own(&["claude — ridge", "codex — api", "zsh — ~", "nvim — dotfiles", "claude — login", "claude — ridge · main"]),
        ]
    }

    #[test]
    fn a_title_that_fits_is_left_whole() {
        let (t, f) = middle("Agent 07", 8.0);
        assert_eq!((t.as_str(), f.w, f.kept), ("Agent 07", 8.0, 8));
        assert_eq!(f.pieces, [Piece::Keep(0..8)]);
    }

    #[test]
    fn the_tab_you_are_in_keeps_its_start_and_its_end() {
        let (t, f) = middle("Agent 07", 6.0);
        assert_eq!(t, "Age…07");
        assert_eq!((f.w, f.kept), (6.0, 5));
        assert_eq!(middle("Agent 012", 8.0).0, "Agen…012");
        assert_eq!(middle("Agent 07", 1.5).0, "…");
        assert_eq!(middle("Agent 07", 0.5).1, Fit::default());
        // Room 2 and up: the start and end never meet in the middle.
        for room in 2..9 {
            let (t, f) = middle("Agent 07", room as f32);
            assert!(f.w <= room as f32 && t.chars().count() <= room, "room {room}: {t}");
        }
    }

    #[test]
    fn graphemes_are_never_split() {
        // é as e + a combining accent; a flag; a family joined by ZWJs.
        let parts = ["e\u{301}", "🇬🇧", "a", "b", "👨\u{200d}👩\u{200d}👧", "c", "o\u{308}"];
        let graphemes: Vec<(&str, f32)> = parts.iter().map(|p| (*p, 2.0)).collect();
        for room in 0..16 {
            for fit in [fit_middle(&graphemes, 0..7, 1.0, room as f32), fit_end(&graphemes, 0..7, 1.0, room as f32)] {
                assert!(fit.w <= room as f32, "room {room}: {}", fit.w);
                let t = text(&graphemes, &fit);
                let (start, end) = t.split_once(ELLIPSIS).unwrap_or((&t, ""));
                // What is kept is whole graphemes from each end.
                let from_start: String = parts.iter().scan(String::new(), |s, p| { s.push_str(p); Some(s.clone()) }).find(|s| s == start).unwrap_or_default();
                assert_eq!(from_start, start, "room {room}");
                let from_end: String = parts.iter().rev().scan(String::new(), |s, p| { s.insert_str(0, p); Some(s.clone()) }).find(|s| s == end).unwrap_or_default();
                assert_eq!(from_end, end, "room {room}");
            }
        }
    }

    #[test]
    fn the_end_is_kept_when_the_start_will_not_do() {
        let g = units("login-redirect");
        let t = |room: f32| text(&g, &fit_end(&g, 0..g.len(), 1.0, room));
        assert_eq!(t(14.0), "login-redirect");
        assert_eq!(t(5.0), "…rect");
        assert_eq!(t(1.0), "…");
        assert_eq!(t(0.5), "");
        // Only within the range asked for.
        assert_eq!(text(&g, &fit_end(&g, 0..5, 1.0, 3.0)), "…in");
    }

    #[test]
    fn the_tab_you_are_in_puts_its_name_before_its_folder() {
        assert_eq!(here("Agent 07 — ridge", 16.0), "Agent 07 — ridge", "all of it fits");
        assert_eq!(here("Agent 07 — ridge", 14.0), "Agent 07 — r…e");
        // Less than two of the folder's graphemes would show: it goes.
        assert_eq!(here("Agent 07 — ridge", 12.0), "Agent 07");
        assert_eq!(here("Agent 07 — ridge", 6.0), "Age…07", "the name keeps its end");
        assert_eq!(here("Agent 07 — long project title", 12.0), "Agent 07");
        assert_eq!(middle("Agent 07 — long project title", 12.0).0, "Agent …title", "a name with no folder");
        assert_eq!(here("claude — api · login-fix", 15.0), "claude — api…ix");
        assert_eq!(here("zsh — ~", 7.0), "zsh — ~", "a folder one grapheme long, whole");
        assert_eq!(here("zsh — ~", 6.0), "zsh");
        // Never a lone letter and an ellipsis, nor an ellipsis alone.
        assert_eq!(here("Agent 07 — ridge", 2.0), "");
        assert_eq!(here("Agent 07 — ridge", 1.0), "");
        assert_eq!(here("Agent 07 — ridge", 3.0), "A…7");
    }

    #[test]
    fn what_tells_a_title_apart_is_the_whole_words_it_does_not_share() {
        assert_eq!(parts(&["Agent 07 — ridge", "Agent 17 — ridge", "Agent 01 — ridge"]), ["07", "17", "01"]);
        assert_eq!(parts(&["Agent 07", "Agent 01"]), ["07", "01"], "not `7` and `1`");
        assert_eq!(parts(&["claude — api", "codex — web"]), ["claude — api", "codex — web"]);
        assert_eq!(parts(&["claude — api", "claude — web"]), ["api", "web"]);
        assert_eq!(parts(&["Agent 07 — ridge"]), ["Agent 07 — ridge"], "alone, all of it");
        assert!(telling_parts(&[]).is_empty());
        // One title unlike the rest asks nothing of them.
        let mut shell: Vec<&str> = vec!["Agent 01 — ridge", "Agent 02 — ridge", "zsh — ~/x", "Agent 03 — ridge"];
        assert_eq!(parts(&shell), ["01", "02", "zsh — ~/x", "03"]);
        shell.swap(0, 2);
        assert_eq!(parts(&shell), ["zsh — ~/x", "02", "01", "03"], "nor does the order");
        // The same number in two folders: what tells them apart is the folder.
        assert_eq!(parts(&["Agent 01 — ridge", "Agent 01 — web"]), ["ridge", "web"]);
        assert_eq!(parts(&["Agent 01 — ridge", "Agent 01 — web", "Agent 02 — ridge"]), ["01 — ridge", "web", "02"]);
        // Titles just alike cannot be told apart: all of each.
        assert_eq!(parts(&["a b", "a b"]), ["a b", "a b"]);
        // One within another, at both ends.
        let p = telling_parts(&["ab ab", "ab ab ab"]);
        assert!(p.iter().zip([5, 8]).all(|(r, len)| r.start <= r.end && r.end <= len), "{p:?}");
        // Never starting or ending in a blank.
        for scene in scenes() {
            let all: Vec<&str> = scene.iter().map(String::as_str).collect();
            for part in parts(&all) {
                assert!(!part.is_empty() && part.trim() == part, "{part:?}");
            }
        }
    }

    #[test]
    fn crowded_labels_tell_titles_apart_and_drop_only_what_they_share() {
        for scene in scenes() {
            let all: Vec<&str> = scene.iter().map(String::as_str).collect();
            // (iii) What a label drops, it shares with some other title.
            for (t, part) in all.iter().zip(telling_parts(&all)) {
                let (start, end) = (t[..part.start].trim_end(), t[part.end..].trim_start());
                assert!(start.is_empty() || all.iter().any(|o| o != t && o.starts_with(start)), "{t:?} drops {start:?}");
                assert!(end.is_empty() || all.iter().any(|o| o != t && o.ends_with(end)), "{t:?} drops {end:?}");
            }
            for room in 2..30 {
                let shown = labels(&all, room as f32);
                for (k, label) in shown.iter().enumerate() {
                    // A label is its title's own text.
                    let pieces: Vec<&str> = label.split(ELLIPSIS).collect();
                    assert!(pieces.iter().all(|p| all[k].contains(p)), "{label:?} of {:?}", all[k]);
                    // (i) Titles that differ, labels that differ, when each
                    // shows two graphemes or more.
                    let seen = |l: &str| l.chars().filter(|c| !c.is_whitespace() && *c != '…').count();
                    for (j, other) in shown.iter().enumerate().skip(k + 1) {
                        if all[j] != all[k] && seen(label) >= 2 && seen(other) >= 2 {
                            assert_ne!(label, other, "room {room}: {:?} and {:?}", all[k], all[j]);
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn a_label_never_shows_one_letter_or_a_blank_after_its_ellipsis() {
        let all = ["zsh — ~/x", "Agent 01 — ridge"];
        assert_eq!(other("zsh — ~/x", &all, 5.0), "…~/x", "not `… ~/x`");
        assert_eq!(other("zsh — ~/x", &all, 3.0), "…/x");
        assert_eq!(other("zsh — ~/x", &all, 2.0), "", "one letter: none");
        let g = units("a  b");
        assert_eq!(visible(&g, &fit_end(&g, 0..4, 1.0, 4.0)), 2);
        assert_eq!(text(&g, &fit_end(&g, 0..4, 1.0, 3.0)), "…b", "blanks after the ellipsis go");
        assert_eq!(text(&g, &fit_start(&g, 0..4, 1.0, 3.0)), "a…", "and before it");
        let g = units("Agent 01");
        assert_eq!(text(&g, &fit_start(&g, 0..8, 1.0, 4.0)), "Age…");
        assert_eq!(text(&g, &fit_start(&g, 6..8, 1.0, 2.0)), "01");
    }

    #[test]
    fn tabs_you_are_not_in_show_what_tells_them_apart() {
        let agents = ["Agent 07 — ridge", "Agent 17 — ridge", "Agent 12 — ridge"];
        // Room for it all: all of it.
        assert_eq!(other("Agent 07 — ridge", &agents, 16.0), "Agent 07 — ridge");
        // Not: what differs, alone.
        for room in [2.0, 3.0, 9.0] {
            assert_eq!(other("Agent 07 — ridge", &agents, room), "07", "room {room}");
            assert_eq!(other("Agent 17 — ridge", &agents, room), "17", "room {room}");
        }
        // The names from R1-13: their number.
        let named = ["Agent 01 — long project title with repeated prefix", "Agent 02 — long project title with repeated prefix", "Agent 03 — long project title with repeated prefix"];
        for (k, name) in named.iter().enumerate() {
            assert_eq!(other(name, &named, 6.0), format!("0{}", k + 1));
        }
        // What differs is too long itself: its end.
        let tasks = ["Fix the login redirect — web", "Fix the signup page — web"];
        assert_eq!(other(tasks[0], &tasks, 6.0), "…irect");
        assert_eq!(other(tasks[1], &tasks, 5.0), "…page");
        // Nothing shared: the end of the whole title.
        let mixed = ["claude — api", "codex — web"];
        assert_eq!(other("codex — web", &mixed, 4.0), "…web");
        // Never a letter and an ellipsis, nor an ellipsis alone: no title.
        assert_eq!(other("codex — web", &mixed, 2.0), "");
        assert_eq!(other("codex — web", &mixed, 1.0), "");
        assert_eq!(other(tasks[0], &tasks, 2.0), "");
        // A part one grapheme long, whole, is all there is to tell: shown.
        assert_eq!(other("Agent 7", &["Agent 7", "Agent 8"], 2.0), "7");
        // Agents and a shell: every agent still by its number.
        let scene = scenes().swap_remove(1);
        let all: Vec<&str> = scene.iter().map(String::as_str).collect();
        for room in [2.0, 3.0, 6.0] {
            let shown = labels(&all, room);
            let numbers: Vec<&str> = shown.iter().enumerate().filter(|&(k, _)| k != 3).map(|(_, l)| l.as_str()).collect();
            assert_eq!(numbers, ["01", "02", "03", "04", "05", "06", "07", "08"], "room {room}");
        }
        // Agents in two folders, numbered apart: by number.
        let scene = scenes().swap_remove(3);
        let all: Vec<&str> = scene.iter().map(String::as_str).collect();
        assert_eq!(labels(&all, 2.0), ["01", "02", "03", "04", "05", "06", "07", "08"]);
        // The same number in two folders: told apart by the folder.
        let both = ["Agent 01 — ridge", "Agent 01 — web"];
        assert_eq!(labels(&both, 5.0), ["ridge", "web"]);
        assert_eq!(labels(&both, 3.0), ["…ge", "web"]);
        // Each number in both folders: whatever the room, apart.
        let four = ["Agent 01 — ridge", "Agent 01 — web", "Agent 02 — ridge", "Agent 02 — web"];
        assert_eq!(labels(&four, 4.0), ["01…e", "01…b", "02…e", "02…b"], "the start and end of what differs");
    }

    #[test]
    fn a_fit_keeps_the_name_and_folder_colours_apart() {
        let (g, name_n, sep_n) = title("Agent 07 — ridge");
        let t = Title { graphemes: &g, name_n, sep_n };
        let fit = fit_title(&t, 1.0, 14.0);
        let own = |a: &str, f: bool| (a.to_string(), f);
        assert_eq!(runs(&g, &fit, name_n), [own("Agent 07", false), own(" — r…e", true)]);
        let fit = fit_title(&t, 1.0, 6.0);
        assert_eq!(runs(&g, &fit, name_n), [own("Age…07", false)]);
        let all = fit_middle(&g, 0..g.len(), 1.0, 100.0);
        assert_eq!(runs(&g, &all, name_n), [own("Agent 07", false), own(" — ridge", true)]);
        let end = fit_end(&g, 0..g.len(), 1.0, 4.0);
        assert_eq!(runs(&g, &end, name_n), [own("…dge", true)], "an ellipsis first goes with what follows");
        assert!(runs(&g, &Fit::default(), name_n).is_empty());
    }
}
