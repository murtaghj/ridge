//! Finding what can be opened in a line of terminal text: web links and
//! file paths. Pure; the window asks about the cell under the pointer.

use std::path::{Path, PathBuf};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Link {
    Url(String),
    /// A file or folder as written, with the line number that followed it
    /// (`src/main.rs:42`), if any.
    Path { path: String, line: Option<u32> },
}

/// A link and the columns it covers (`end` is one past the last).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Found {
    pub start: usize,
    pub end: usize,
    pub link: Link,
}

/// The link under column `col` of `line` (one character per column).
pub fn link_at(line: &str, col: usize) -> Option<Found> {
    let chars: Vec<char> = line.chars().collect();
    let boundary = |c: char| c.is_whitespace() || "\"'<>()[]{}|`".contains(c);
    if chars.get(col).is_none_or(|&c| boundary(c)) {
        return None;
    }
    let start = chars[..col].iter().rposition(|&c| boundary(c)).map_or(0, |i| i + 1);
    let mut end = chars[col..].iter().position(|&c| boundary(c)).map_or(chars.len(), |i| col + i);
    // Punctuation that ends a sentence is not the end of a link.
    while end > start && ".,;:!?".contains(chars[end - 1]) {
        end -= 1;
    }
    if col >= end {
        return None;
    }
    let word: String = chars[start..end].iter().collect();
    let link = if openable(&word) { Link::Url(word) } else { path_link(&word)? };
    Some(Found { start, end, link })
}

/// `word` as a path, if it looks like one: rooted (`/`, `~/`, `./`,
/// `../`), or with a file extension. Trailing `:line` and `:line:column`
/// are taken off.
fn path_link(word: &str) -> Option<Link> {
    if word.contains("://") {
        return None;
    }
    let mut path = word;
    let mut numbers = Vec::new();
    while numbers.len() < 2 {
        let Some((before, after)) = path.rsplit_once(':') else { break };
        let Ok(n) = after.parse::<u32>() else { break };
        if before.is_empty() {
            break;
        }
        numbers.push(n);
        path = before;
    }
    // (`file:12:5` leaves [5, 12]: the line is the first number written.)
    let line = numbers.last().copied();
    let name = path.rsplit('/').next().unwrap_or(path);
    let rooted = ["/", "~/", "./", "../"].iter().any(|root| path.starts_with(root) && path.len() > root.len());
    let extension = name.rsplit_once('.').filter(|(stem, _)| stem.chars().any(char::is_alphabetic)).map(|(_, ext)| ext);
    let wordy = |ext: &str, least: usize| ext.len() >= least && ext.len() <= 8 && ext.chars().all(char::is_alphanumeric) && ext.chars().any(char::is_alphabetic);
    let looks_like_a_file = match extension {
        Some(ext) if path.contains('/') => wordy(ext, 1),
        Some(ext) => wordy(ext, 2),
        None => false,
    };
    (rooted || looks_like_a_file).then(|| Link::Path { path: path.to_string(), line })
}

/// Where a path as written points: `~` is `home`, and a relative path is
/// under `cwd`. `None` unless something is there.
pub fn resolve(path: &str, cwd: Option<&Path>, home: &Path) -> Option<PathBuf> {
    let full = if path == "~" {
        home.to_path_buf()
    } else if let Some(rest) = path.strip_prefix("~/") {
        home.join(rest)
    } else if Path::new(path).is_absolute() {
        PathBuf::from(path)
    } else {
        cwd?.join(path)
    };
    full.exists().then_some(full)
}

/// The underline for columns `start..end` of viewport row `row`, as
/// (x, y, width, height) in pixels: along the bottom of the cells.
pub fn underline(start: usize, end: usize, row: usize, cell: (f32, f32), origin: [f32; 2]) -> (f32, f32, f32, f32) {
    let (w, h) = cell;
    let thick = (h / 14.0).round().max(1.0);
    (origin[0] + start as f32 * w, origin[1] + (row + 1) as f32 * h - thick - 1.0, end.saturating_sub(start) as f32 * w, thick)
}

/// Whether a URL is one Ridge will hand to the system: the web, or a file.
pub fn openable(url: &str) -> bool {
    ["http://", "https://", "file:///"].iter().any(|scheme| url.strip_prefix(scheme).is_some_and(|rest| !rest.is_empty()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(line: &str, needle: &str) -> Option<Found> {
        // The column in the middle of `needle`.
        let byte = line.find(needle).expect("needle is in the line") + needle.len() / 2;
        link_at(line, line[..byte].chars().count())
    }

    fn url(u: &str) -> Link {
        Link::Url(u.to_string())
    }

    fn path(p: &str, line: Option<u32>) -> Link {
        Link::Path { path: p.to_string(), line }
    }

    #[test]
    fn web_links_are_found_whole() {
        let line = "see https://example.com/docs/page?x=1#top for more";
        let found = at(line, "example").unwrap();
        assert_eq!(found.link, url("https://example.com/docs/page?x=1#top"));
        assert_eq!(&line[found.start..found.end], "https://example.com/docs/page?x=1#top");
        assert_eq!(at(line, "more"), None);
        assert_eq!(at(line, "see"), None);
        assert_eq!(at("http://localhost:3000/", "local").unwrap().link, url("http://localhost:3000/"));
    }

    #[test]
    fn what_surrounds_a_link_is_not_part_of_it() {
        assert_eq!(at("(https://example.com/a).", "example").unwrap().link, url("https://example.com/a"));
        assert_eq!(at("Docs: <https://example.com>,", "example").unwrap().link, url("https://example.com"));
        assert_eq!(at("\"https://example.com/x\"", "example").unwrap().link, url("https://example.com/x"));
        assert_eq!(at("`src/main.rs`", "main").unwrap().link, path("src/main.rs", None));
        assert_eq!(at("error in src/app.rs.", "app").unwrap().link, path("src/app.rs", None));
    }

    #[test]
    fn paths_are_found_with_their_line_numbers() {
        assert_eq!(at("  --> src/window.rs:788:15", "window").unwrap().link, path("src/window.rs", Some(788)));
        assert_eq!(at("at ./scripts/demo.sh:12", "demo").unwrap().link, path("./scripts/demo.sh", Some(12)));
        assert_eq!(at("open ~/ridge/README.md now", "ridge").unwrap().link, path("~/ridge/README.md", None));
        assert_eq!(at("cat /etc/hosts", "hosts").unwrap().link, path("/etc/hosts", None));
        // A bare file name counts when it has an extension.
        assert_eq!(at("edit Cargo.toml please", "Cargo").unwrap().link, path("Cargo.toml", None));
        let found = at("  --> src/window.rs:788:15", "window").unwrap();
        assert_eq!((found.start, found.end), (6, 26), "the line number is part of what is underlined");
    }

    #[test]
    fn ordinary_words_are_not_links() {
        for (line, needle) in [("hello world", "world"), ("version 1.2.3 released", "1.2.3"), ("and/or", "and"), ("e.g. this", "e.g"), ("10:30", "10"), ("a / b", "/")] {
            assert_eq!(at(line, needle), None, "{line}");
        }
        assert_eq!(link_at("short", 99), None);
        assert_eq!(link_at("", 0), None);
    }

    #[test]
    fn columns_count_characters_not_bytes() {
        let line = "żółć → src/main.rs";
        let col = line.chars().position(|c| c == 'm').unwrap();
        let found = link_at(line, col).unwrap();
        assert_eq!(found.link, path("src/main.rs", None));
        assert_eq!((found.start, found.end), (7, 18));
    }

    #[test]
    fn paths_resolve_against_home_and_the_tabs_folder() {
        let dir = std::env::temp_dir().join(format!("ridge-links-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("proj/src")).unwrap();
        std::fs::write(dir.join("proj/src/main.rs"), "").unwrap();
        let cwd = dir.join("proj");
        assert_eq!(resolve("src/main.rs", Some(&cwd), &dir), Some(cwd.join("src/main.rs")));
        assert_eq!(resolve("./src/main.rs", Some(&cwd), &dir), Some(cwd.join("./src/main.rs")));
        assert_eq!(resolve("~/proj/src", None, &dir), Some(dir.join("proj/src")));
        assert_eq!(resolve(cwd.join("src/main.rs").to_str().unwrap(), None, &dir), Some(cwd.join("src/main.rs")));
        // Nothing there: nothing to open.
        assert_eq!(resolve("src/nope.rs", Some(&cwd), &dir), None);
        assert_eq!(resolve("src/main.rs", None, &dir), None, "relative to nowhere");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_underline_runs_under_the_links_cells() {
        // Cells 10 wide and 20 tall, the grid starting at (8, 50).
        let (x, y, w, h) = underline(6, 26, 3, (10.0, 20.0), [8.0, 50.0]);
        assert_eq!((x, w), (68.0, 200.0));
        assert!(h >= 1.0 && y + h <= 50.0 + 4.0 * 20.0 && y >= 50.0 + 3.0 * 20.0 + 15.0, "at the foot of row 3: {y} {h}");
    }

    #[test]
    fn only_web_and_file_urls_are_handed_to_the_system() {
        assert!(openable("https://example.com") && openable("http://localhost:3000") && openable("file:///tmp/x"));
        for other in ["javascript:alert(1)", "ssh://host", "x-apple.systempreferences:", "mailto:a@b.c", "https://", "-flag"] {
            assert!(!openable(other), "{other}");
        }
    }
}
