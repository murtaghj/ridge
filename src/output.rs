//! Read-only previews. The sender supplies bytes. No webview, external
//! renderers, automatic URL loads or approval capabilities.
mod commands;
pub(crate) use commands::history;
mod flow;
mod parse;
#[cfg(test)]
mod tests;
mod view;
#[cfg(unix)]
mod wire;
pub(crate) use commands::Capture;
pub use commands::{Block, Progress};
pub(crate) use view::{Action, Viewer};
#[cfg(unix)]
pub(crate) use wire::receive;

use crate::images::{self, Bitmap};
use serde::{Deserialize, Serialize};
use std::{
    collections::VecDeque,
    io::{self, IsTerminal, Read},
    path::Path,
    sync::Arc,
};

const TEXT_LIMIT: usize = 512 * 1024;
const MAX_ROWS: usize = 12000;
const USAGE: &str = "ridge show [--attach] [--markdown|--diff|--json|--mermaid|--tests|--chart|--image|--text] <file|->
ridge show [--attach] --compare <before> <after>
Use --attach to save a preview in this tab without opening it. Press Cmd+Shift+O (Ctrl+Shift+O on Linux) to view recent output.
ridge commands
ridge progress <0..100|busy|pause|error|clear>
ridge shell-integration <zsh|bash>";

#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Kind {
    Auto,
    Markdown,
    Diff,
    Json,
    Mermaid,
    Tests,
    Chart,
    Image,
    Text,
    Commands,
}
impl Kind {
    fn label(self) -> &'static str {
        match self {
            Self::Auto | Self::Text => "Text",
            Self::Markdown => "Markdown",
            Self::Diff => "Changes",
            Self::Json => "JSON",
            Self::Mermaid => "Flowchart",
            Self::Tests => "Tests",
            Self::Chart => "Chart",
            Self::Image => "Image",
            Self::Commands => "Commands",
        }
    }
    fn flag(arg: &str) -> Option<Self> {
        Some(match arg {
            "--markdown" | "--md" => Self::Markdown,
            "--diff" => Self::Diff,
            "--json" => Self::Json,
            "--mermaid" => Self::Mermaid,
            "--tests" => Self::Tests,
            "--chart" => Self::Chart,
            "--image" => Self::Image,
            "--text" => Self::Text,
            _ => return None,
        })
    }
}
#[derive(Serialize, Deserialize)]
struct Header {
    kind: Kind,
    title: String,
    open: bool,
    bytes: usize,
    second: usize,
}

pub struct Delivery {
    pub(crate) doc: Option<Arc<Document>>,
    pub(crate) open: bool,
    #[cfg(unix)]
    pub(crate) reply: crate::events::Reply,
    #[cfg(unix)]
    _slot: wire::Slot,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Style {
    Body,
    Heading,
    Subhead,
    Muted,
    Code,
    Add,
    Remove,
    Hunk,
    Pass,
    Fail,
    Key,
    Table,
    Node,
    Bar,
    Command,
}
#[derive(Debug)]
struct Row {
    text: String,
    style: Style,
    depth: usize,
    group: bool,
    folded: bool,
    bar: f32,
    flow: Option<Box<flow::Flow>>,
    emphasis: Vec<std::ops::Range<usize>>,
    copy: Option<std::ops::Range<usize>>,
}
impl Row {
    fn new(style: Style, text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            style,
            depth: 0,
            group: false,
            folded: false,
            bar: 0.,
            flow: None,
            emphasis: vec![],
            copy: None,
        }
    }
    fn nested(mut self, depth: usize) -> Self {
        self.depth = depth;
        self
    }
    fn group(mut self, folded: bool) -> Self {
        self.group = true;
        self.folded = folded;
        self
    }
}

#[derive(Debug)]
pub(crate) struct Document {
    kind: Kind,
    pub(crate) title: String,
    summary: String,
    rows: Vec<Row>,
    source: String,
    images: Vec<Arc<Bitmap>>,
}
impl Document {
    pub(crate) fn empty() -> Arc<Self> {
        let mut d = Self::plain(Kind::Text, "View Output".into(), String::new());
        d.rows.push(Row::new(Style::Heading, "No recent output"));
        d.rows.push(Row::new(
            Style::Body,
            "Use ridge show with a file or piped input to preview it here.",
        ));
        d.rows.push(Row::new(Style::Code, "ridge show README.md"));
        d.rows
            .push(Row::new(Style::Code, "git diff | ridge show --diff"));
        Arc::new(d)
    }
    pub(crate) fn image(title: String, images: Vec<Arc<Bitmap>>) -> Self {
        let summary = images
            .iter()
            .map(|im| format!("{} × {}", im.width, im.height))
            .collect::<Vec<_>>()
            .join("    /    ");
        Self {
            title,
            kind: Kind::Image,
            summary,
            images,
            rows: vec![],
            source: String::new(),
        }
    }
    pub(crate) fn message(text: &str) -> Arc<Self> {
        let text = clean(text);
        let kind = parse::detect("", &text);
        Arc::new(
            Self::text(
                if kind == Kind::Text {
                    Kind::Markdown
                } else {
                    kind
                },
                "Agent message".into(),
                text.clone(),
            )
            .unwrap_or_else(|_| Self::plain(Kind::Text, "Agent message".into(), text)),
        )
    }
    fn plain(kind: Kind, title: String, source: String) -> Self {
        Self {
            kind,
            title,
            summary: String::new(),
            source,
            rows: Vec::new(),
            images: Vec::new(),
        }
    }
    fn bytes(&self) -> usize {
        self.source.len()
            + self
                .rows
                .iter()
                .map(|r| {
                    r.text.len()
                        + std::mem::size_of::<Row>()
                        + std::mem::size_of_val(r.emphasis.as_slice())
                })
                .sum::<usize>()
            + self.images.iter().map(|i| i.rgba.len()).sum::<usize>()
    }
}

// Keep a bounded set of previews per live pane. A viewer holds its own
// snapshot, so a new attachment cannot replace the page under a click.
#[derive(Default)]
pub(crate) struct History(VecDeque<Arc<Document>>);
impl History {
    pub(crate) fn push(&mut self, doc: Arc<Document>) {
        self.0.push_front(doc);
        while self.0.len() > 8
            || (self.0.len() > 1
                && self.0.iter().map(|d| d.bytes()).sum::<usize>() > 32 * 1024 * 1024)
        {
            self.0.pop_back();
        }
    }
    pub(crate) fn pages(&self) -> Vec<Arc<Document>> {
        self.0.iter().cloned().collect()
    }
}

fn clean(s: &str) -> String {
    s.chars()
        .filter(|&c| {
            matches!(c, '\n' | '\t')
                || (!c.is_control() && !matches!(c,'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}'))
        })
        .collect()
}
fn read(path: &str) -> io::Result<Vec<u8>> {
    let mut data = Vec::new();
    let r: Box<dyn Read> = if path == "-" {
        Box::new(io::stdin().lock())
    } else {
        Box::new(std::fs::File::open(path)?)
    };
    r.take(images::MAX_FILE as u64 + 1).read_to_end(&mut data)?;
    if data.len() > images::MAX_FILE {
        return Err(io::Error::other("input exceeds 8 MiB"));
    }
    if data.is_empty() {
        return Err(io::Error::other("empty input"));
    }
    Ok(data)
}
fn name(path: &str) -> String {
    if path == "-" {
        return "Standard input".into();
    }
    clean(
        Path::new(path)
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("Output"),
    )
    .chars()
    .take(130)
    .collect()
}

fn run(args: &[String]) -> io::Result<()> {
    let fail = || io::Error::other(USAGE);
    let words: Vec<_> = args.iter().map(String::as_str).collect();
    let (attach, args) = match words.as_slice() {
        ["show", "--attach", args @ ..] => (true, args),
        ["show", args @ ..] => (false, args),
        ["commands"] => {
            return publish(
                Header {
                    kind: Kind::Commands,
                    title: "Commands".into(),
                    open: true,
                    bytes: 0,
                    second: 0,
                },
                &[],
                &[],
            );
        }
        ["progress", value] => return commands::emit(value),
        ["shell-integration", shell] => return commands::integration(shell),
        _ => return Err(fail()),
    };
    let (mut kind, path, other) = match args {
        ["--compare", a, b] if !(*a == "-" && *b == "-") => (Kind::Image, *a, Some(*b)),
        [arg, path] if Kind::flag(arg).is_some() => (Kind::flag(arg).unwrap(), *path, None),
        [arg] if !arg.starts_with("--") => (Kind::Auto, *arg, None),
        [arg] if Kind::flag(arg).is_some() && !io::stdin().is_terminal() => {
            (Kind::flag(arg).unwrap(), "-", None)
        }
        [] if !io::stdin().is_terminal() => (Kind::Auto, "-", None),
        _ => return Err(fail()),
    };
    let bytes = read(path)?;
    let second = other.map(read).transpose()?.unwrap_or_default();
    let title = if let Some(p) = other {
        format!("{}  /  {}", name(path), name(p))
    } else {
        name(path)
    };
    if kind == Kind::Auto && images::dimensions(&bytes).is_some() {
        kind = Kind::Image;
    }
    if kind != Kind::Image && bytes.len() > TEXT_LIMIT {
        return Err(io::Error::other("text exceeds 512 KiB"));
    }
    let open = !attach && io::stdout().is_terminal();
    publish(
        Header {
            kind,
            title,
            open,
            bytes: bytes.len(),
            second: second.len(),
        },
        &bytes,
        &second,
    )
}
fn publish(header: Header, data: &[u8], second: &[u8]) -> io::Result<()> {
    #[cfg(unix)]
    if let (Some(socket), Ok(pane)) = (
        std::env::var_os("RIDGE_SOCKET"),
        std::env::var("RIDGE_PANE"),
    ) {
        wire::send(Path::new(&socket), &pane, &header, data, second)?;
        if !header.open {
            println!("Attached to this Ridge tab. Open View Output to review.")
        }
        return Ok(());
    }
    Err(io::Error::other("run in a Ridge tab with preview support"))
}
pub(crate) fn command(args: &[String]) -> i32 {
    if args.get(1).is_some_and(|arg| arg == "--help") {
        println!("{USAGE}");
        return 0;
    }
    match run(args) {
        Ok(()) => 0,
        Err(e) => {
            eprintln!("ridge: {e}");
            1
        }
    }
}

// Only explicit file:line locations can open a source preview. The
// window checks the path against the originating pane's directory.
pub(crate) fn location(line: &str) -> Option<(&str, usize)> {
    for word in line.split_whitespace() {
        let word = word.trim_matches(['(', ')', '\'', '"', ',', ':']);
        let Some((before, number)) = word.rsplit_once(':') else {
            continue;
        };
        let Ok(n) = number.parse::<usize>() else {
            continue;
        };
        let (path, row) = before
            .rsplit_once(':')
            .and_then(|(path, line)| Some((path, line.parse().ok()?)))
            .unwrap_or((before, n));
        if row > 0 && path.contains('.') && !path.contains("://") {
            return Some((path, row));
        }
    }
    None
}
pub(crate) fn source_page(base: &Path, line: &str) -> Option<Arc<Document>> {
    let (file, n) = location(line)?;
    let base = base.canonicalize().ok()?;
    let path = base.join(file).canonicalize().ok()?;
    if !path.starts_with(&base)
        || !path.is_file()
        || path.metadata().ok()?.len() > TEXT_LIMIT as u64
    {
        return None;
    }
    let mut text = String::new();
    std::fs::File::open(&path)
        .ok()?
        .take(TEXT_LIMIT as u64 + 1)
        .read_to_string(&mut text)
        .ok()?;
    if text.len() > TEXT_LIMIT {
        return None;
    }
    if text.contains('\0') {
        return None;
    }
    let mut doc = Document::plain(
        Kind::Text,
        format!("{}  ·  line {n}", name(file)),
        String::new(),
    );
    let mut found = false;
    for (i, text) in text.lines().enumerate().skip(n.saturating_sub(7)).take(16) {
        found |= i + 1 == n;
        let line = format!("{:>5}    {}", i + 1, clean(text));
        doc.source.push_str(&line);
        doc.source.push('\n');
        doc.rows.push(Row::new(
            if i + 1 == n { Style::Hunk } else { Style::Code },
            line,
        ));
    }
    found.then(|| Arc::new(doc))
}
