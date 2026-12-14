//! Find in scrollback: the query, where it matches, and which match is
//! current. Pure but for reading the terminal's grid.

use alacritty_terminal::Term;
use alacritty_terminal::grid::Dimensions;
use alacritty_terminal::index::{Column, Direction, Point};
use alacritty_terminal::term::search::{Match, RegexIter, RegexSearch};

/// No more matches than this are kept (the count then says "1000+").
pub const MATCH_MAX: usize = 1000;
/// The query is no longer than this.
pub const QUERY_MAX: usize = 200;

/// The open find bar.
#[derive(Clone, Debug, Default)]
pub struct Find {
    query: String,
    /// Every match, oldest first.
    matches: Vec<Match>,
    /// The one stepped to.
    current: Option<usize>,
    /// There were more than `MATCH_MAX`.
    more: bool,
    /// How much scrollback there was at the last search.
    history: usize,
}

/// `query` as a pattern that matches just that text. Without capitals it
/// matches whatever the case; with one, exactly.
pub fn pattern(query: &str) -> String {
    let mut out = String::with_capacity(query.len() + 8);
    for c in query.chars() {
        if r"\.+*?()|[]{}^$#&-~".contains(c) {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

/// Every match of `query` in `term`, scrollback included, oldest first,
/// and whether there were more than `MATCH_MAX` (the newest are kept).
pub fn matches_in<T>(term: &Term<T>, query: &str) -> (Vec<Match>, bool) {
    if query.is_empty() {
        return (Vec::new(), false);
    }
    let Ok(mut regex) = RegexSearch::new(&pattern(query)) else { return (Vec::new(), false) };
    let start = Point::new(term.topmost_line(), Column(0));
    let end = Point::new(term.bottommost_line(), term.last_column());
    // From the newest back, so that those are the ones a cap keeps.
    let mut matches: Vec<Match> = RegexIter::new(end, start, Direction::Left, term, &mut regex).take(MATCH_MAX + 1).collect();
    let more = matches.len() > MATCH_MAX;
    matches.truncate(MATCH_MAX);
    matches.reverse();
    (matches, more)
}

impl Find {
    pub fn query(&self) -> &str {
        &self.query
    }

    pub fn matches(&self) -> &[Match] {
        &self.matches
    }

    pub fn current(&self) -> Option<&Match> {
        self.matches.get(self.current?)
    }

    /// Add typed text to the query. True if it changed.
    pub fn type_text(&mut self, text: &str) -> bool {
        let room = QUERY_MAX.saturating_sub(self.query.chars().count());
        let before = self.query.len();
        self.query.extend(text.chars().filter(|c| !c.is_control()).take(room));
        self.query.len() != before
    }

    /// Take the last character off. True if it changed.
    pub fn backspace(&mut self) -> bool {
        self.query.pop().is_some()
    }

    /// Look again (the query changed, or the terminal's text did). The
    /// current match stays where it was if it is still one; otherwise it
    /// is the newest.
    pub fn search<T>(&mut self, term: &Term<T>) {
        // Lines move up as scrollback grows: follow the current match.
        let history = term.grid().history_size();
        let moved = history as i32 - self.history as i32;
        let was = self.current().map(|m| (Point::new(m.start().line - moved, m.start().column), Point::new(m.end().line - moved, m.end().column)));
        (self.matches, self.more) = matches_in(term, &self.query);
        self.history = history;
        let same = was.and_then(|(start, end)| self.matches.iter().position(|m| (*m.start(), *m.end()) == (start, end)));
        self.current = same.or(self.matches.len().checked_sub(1));
    }

    /// Step to the match before (`older`) or after the current one, going
    /// round at the ends.
    pub fn step(&mut self, older: bool) {
        let (Some(at), n) = (self.current, self.matches.len()) else { return };
        self.current = Some(if older { (at + n - 1) % n } else { (at + 1) % n });
    }

    /// What the bar says beside the query: `3 of 12`, `No results`.
    pub fn label(&self) -> String {
        match self.current {
            _ if self.query.is_empty() => String::new(),
            None => "No results".to_string(),
            Some(at) => format!("{} of {}{}", at + 1, self.matches.len(), if self.more { "+" } else { "" }),
        }
    }
}

/// Where the matches on screen are, as (viewport row, first column, last
/// column, is the current one), one per row a match covers.
pub fn visible(find: &Find, display_offset: usize, rows: usize, cols: usize) -> Vec<(usize, usize, usize, bool)> {
    let current = find.current();
    let mut out = Vec::new();
    for m in find.matches() {
        let (start, end) = (m.start(), m.end());
        for line in start.line.0..=end.line.0 {
            let row = line + display_offset as i32;
            if row < 0 || row >= rows as i32 {
                continue;
            }
            let first = if line == start.line.0 { start.column.0 } else { 0 };
            let last = if line == end.line.0 { end.column.0 } else { cols.saturating_sub(1) };
            out.push((row as usize, first, last, current == Some(m)));
        }
    }
    out
}

/// Where the find bar goes in a window `width` wide (logical px), under
/// a strip `strip` tall: (x, y, w, h), at the top right of the terminal.
pub fn bar_rect(width: f32, strip: f32) -> (f32, f32, f32, f32) {
    let w = BAR_W.min((width - 2.0 * BAR_MARGIN).max(1.0));
    ((width - BAR_MARGIN - w).max(0.0), strip + BAR_MARGIN, w, BAR_H)
}

pub const BAR_W: f32 = 340.0;
pub const BAR_H: f32 = 34.0;
pub const BAR_MARGIN: f32 = 10.0;

#[cfg(test)]
mod tests {
    use super::*;
    use alacritty_terminal::event::VoidListener;
    use alacritty_terminal::term::Config;
    use alacritty_terminal::term::test::TermSize;
    use alacritty_terminal::vte::ansi::{Processor, StdSyncHandler};

    /// 20 columns by 4 rows, fed `text`.
    fn term(text: &str) -> Term<VoidListener> {
        let mut t = Term::new(Config::default(), &TermSize::new(20, 4), VoidListener);
        let mut p: Processor<StdSyncHandler> = Processor::new();
        p.advance(&mut t, text.replace('\n', "\r\n").as_bytes());
        t
    }

    fn found(text: &str, query: &str) -> Find {
        let mut find = Find::default();
        find.type_text(query);
        find.search(&term(text));
        find
    }

    fn at(m: &Match) -> (i32, usize, usize) {
        (m.start().line.0, m.start().column.0, m.end().column.0)
    }

    #[test]
    fn the_query_is_matched_as_plain_text() {
        assert_eq!(pattern("a.b*(c)"), r"a\.b\*\(c\)");
        // Scrolled-off lines are found too: line 0 is the top of the screen.
        let find = found("one error\ntwo\nthree\nfour\nError: five\nsix err.r", "error");
        assert_eq!(find.matches().iter().map(at).collect::<Vec<_>>(), vec![(-2, 4, 8), (2, 0, 4)]);
        assert_eq!(found("an Error\nerror", "Error").matches().len(), 1, "a capital asks for that case");
        assert_eq!(found("err.r error", "err.r").matches().len(), 1, "a dot is a dot");
        assert!(found("anything", "").matches().is_empty());
        assert!(found("anything", "(").matches().is_empty(), "never a broken pattern");
    }

    #[test]
    fn stepping_starts_at_the_newest_and_goes_round() {
        let mut find = found("x1\nx2\nx3", "x");
        assert_eq!((find.current().map(at), find.label()), (Some((2, 0, 0)), "3 of 3".to_string()));
        find.step(true);
        assert_eq!((find.current().map(at), find.label()), (Some((1, 0, 0)), "2 of 3".to_string()));
        find.step(true);
        find.step(true);
        assert_eq!(find.label(), "3 of 3", "round to the newest");
        find.step(false);
        assert_eq!(find.label(), "1 of 3");
        let mut none = found("abc", "z");
        none.step(true);
        assert_eq!((none.current(), none.label()), (None, "No results".to_string()));
        assert_eq!(Find::default().label(), "");
    }

    #[test]
    fn the_bar_sits_at_the_top_right_and_fits_a_narrow_window() {
        assert_eq!(bar_rect(1000.0, 46.0), (1000.0 - BAR_MARGIN - BAR_W, 46.0 + BAR_MARGIN, BAR_W, BAR_H));
        let (x, _, w, _) = bar_rect(200.0, 46.0);
        assert!(x >= 0.0 && x + w <= 200.0 && w > 0.0, "{x} {w}");
    }

    #[test]
    fn typing_edits_the_query() {
        let mut find = Find::default();
        assert!(find.type_text("ab") && find.type_text("c"));
        assert!(!find.type_text("") && !find.type_text("\r"), "nothing to add");
        assert_eq!(find.query(), "abc");
        assert!(find.backspace());
        assert_eq!(find.query(), "ab");
        find.type_text("é");
        find.backspace();
        assert_eq!(find.query(), "ab", "a whole character at a time");
        find.backspace();
        find.backspace();
        assert!(!find.backspace());
        find.type_text(&"x".repeat(QUERY_MAX + 50));
        assert_eq!(find.query().chars().count(), QUERY_MAX);
    }

    #[test]
    fn new_output_keeps_the_current_match() {
        let mut find = Find::default();
        find.type_text("x");
        let t = term("x1\nx2\nx3");
        find.search(&t);
        find.step(true);
        assert_eq!(find.current().map(at), Some((1, 0, 0)));
        // More arrives below: still on the same one.
        let t = term("x1\nx2\nx3\nx4");
        find.search(&t);
        assert_eq!((find.current().map(at), find.label()), (Some((1, 0, 0)), "2 of 4".to_string()));
        // Enough arrives to push it up the screen: still the same one.
        find.search(&term("x1\nx2\nx3\nx4\nx5\nx6"));
        assert_eq!((find.current().map(at), find.label()), (Some((-1, 0, 0)), "2 of 6".to_string()));
        // It is gone: back to the newest.
        find.search(&term("x9"));
        assert_eq!(find.label(), "1 of 1");
    }

    #[test]
    fn a_flood_of_matches_is_capped() {
        let text = "a".repeat(20 * 60);
        let (matches, more) = matches_in(&term(&text), "a");
        assert_eq!((matches.len(), more), (MATCH_MAX, true));
        let mut find = Find::default();
        find.type_text("a");
        find.search(&term(&text));
        assert_eq!(find.label(), "1000 of 1000+");
        // The newest are the ones kept.
        assert_eq!(at(find.current().unwrap()), (3, 19, 19));
    }

    #[test]
    fn matches_on_screen_are_placed_by_row() {
        let text = "one error\ntwo\nthree\nfour\nError: five\nsix";
        let find = found(text, "error");
        // At the bottom: only the second is on screen (rows 0-3 are lines 0-3).
        assert_eq!(visible(&find, 0, 4, 20), vec![(2, 0, 4, true)]);
        // Scrolled up two lines: the first is at the top, the second off the bottom.
        assert_eq!(visible(&find, 2, 4, 20), vec![(0, 4, 8, false)]);
        // One that wraps covers the end of a row and the start of the next.
        let wrapped = found("0123456789abcdefghijKLMN", "ijkl");
        assert_eq!(visible(&wrapped, 0, 4, 20), vec![(0, 18, 19, true), (1, 0, 1, true)]);
    }
}
