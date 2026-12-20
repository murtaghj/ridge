use super::*;
use pulldown_cmark::{CodeBlockKind, Event, Options, Parser, Tag, TagEnd};
use serde_json::Value;

pub(super) fn detect(title: &str, source: &str) -> Kind {
    match title
        .rsplit_once('.')
        .map(|(_, s)| s.to_ascii_lowercase())
        .as_deref()
    {
        Some("md" | "mdown" | "markdown") => return Kind::Markdown,
        Some("json") => return Kind::Json,
        Some("diff" | "patch") => return Kind::Diff,
        Some("mmd" | "mermaid") => return Kind::Mermaid,
        Some("tap") => return Kind::Tests,
        Some("csv" | "tsv") => return Kind::Chart,
        _ => {}
    }
    let text = source.trim_start();
    if text.starts_with("diff --git ") || text.starts_with("--- ") && text.contains("\n+++ ") {
        Kind::Diff
    } else if text.starts_with(['{', '[']) && serde_json::from_str::<Value>(text).is_ok() {
        Kind::Json
    } else if text.starts_with("flowchart ") || text.starts_with("graph ") {
        Kind::Mermaid
    } else if text.lines().take(200).any(|l| test_state(l).is_some()) {
        Kind::Tests
    } else if text.starts_with('#')
        || text.contains("~~~")
        || text.contains("```")
        || text.contains("**")
    {
        Kind::Markdown
    } else {
        Kind::Text
    }
}

impl Document {
    pub(super) fn text(kind: Kind, title: String, source: String) -> Result<Self, &'static str> {
        if source.len() > TEXT_LIMIT || source.lines().count() > MAX_ROWS {
            return Err("preview exceeds 512 KiB or 12,000 lines");
        }
        let mut doc = Self::plain(kind, title, String::new());
        match kind {
            Kind::Json => {
                let json: Value = serde_json::from_str(&source).map_err(|_| "invalid JSON")?;
                doc.json(&json, String::new(), 0)?;
            }
            Kind::Markdown => doc.markdown(&source)?,
            Kind::Mermaid => doc.diagram(&source)?,
            Kind::Diff => doc.diff(&source),
            Kind::Tests => doc.tests(&source),
            Kind::Chart => doc.chart(&source)?,
            _ => doc
                .rows
                .extend(source.lines().map(|l| Row::new(Style::Code, l))),
        }
        if doc.rows.len() > MAX_ROWS {
            return Err("too many rows for a preview");
        }
        doc.source = source;
        Ok(doc)
    }
    fn json(&mut self, value: &Value, name: String, depth: usize) -> Result<(), &'static str> {
        if self.rows.len() >= MAX_ROWS {
            return Err("JSON exceeds 12,000 values");
        }
        match value {
            Value::Object(map) => {
                self.rows.push(
                    Row::new(Style::Key, format!("{name}{{ }}   {} keys", map.len()))
                        .nested(depth)
                        .group(depth >= 2),
                );
                for (key, v) in map {
                    self.json(v, format!("{}: ", Value::String(key.clone())), depth + 1)?
                }
            }
            Value::Array(arr) => {
                self.rows.push(
                    Row::new(Style::Key, format!("{name}[ ]   {} items", arr.len()))
                        .nested(depth)
                        .group(depth >= 2),
                );
                for (i, v) in arr.iter().enumerate() {
                    self.json(v, format!("[{i}]   "), depth + 1)?
                }
            }
            _ => self
                .rows
                .push(Row::new(Style::Code, format!("{name}{value}")).nested(depth)),
        }
        Ok(())
    }
    fn diff(&mut self, text: &str) {
        let (mut add, mut del, mut files, mut depth) = (0, 0, 0, 0);
        let git = text.lines().any(|l| l.starts_with("diff --git "));
        let mut hunk = false;
        let mut lines = text.lines().peekable();
        while let Some(line) = lines.next() {
            if line.starts_with("diff --git ")
                || (!git
                    && line.starts_with("--- ")
                    && lines.peek().is_some_and(|s| s.starts_with("+++ ")))
            {
                self.rows.push(
                    Row::new(Style::Subhead, line.trim_start_matches("diff --git ")).group(false),
                );
                depth = 1;
                files += 1;
                hunk = false;
                continue;
            }
            let style = if line.starts_with("@@") {
                hunk = true;
                Style::Hunk
            } else if hunk && line.starts_with('+') {
                add += 1;
                Style::Add
            } else if hunk && line.starts_with('-') {
                del += 1;
                Style::Remove
            } else if !hunk {
                Style::Muted
            } else {
                Style::Code
            };
            self.rows.push(Row::new(style, line).nested(depth))
        }
        let noun = if files == 1 { "file" } else { "files" };
        self.summary = format!("{files} {noun}    +{add}    −{del}");
    }
    fn tests(&mut self, text: &str) {
        let (mut passed, mut failed, mut skipped) = (0, 0, 0);
        let mut details = false;
        for line in text.lines() {
            let state = test_state(line);
            let style = match state {
                Some(Style::Pass) => {
                    passed += 1;
                    Style::Pass
                }
                Some(Style::Fail) => {
                    failed += 1;
                    Style::Fail
                }
                Some(_) => {
                    skipped += 1;
                    Style::Muted
                }
                _ if line.starts_with("test result:") => Style::Subhead,
                _ if line.starts_with("---- ") && line.ends_with(" stdout ----") => Style::Fail,
                _ => Style::Code,
            };
            if state.is_some() || style == Style::Subhead {
                details = false;
            }
            let mut row = Row::new(style, line);
            if style == Style::Fail {
                row = row.group(false);
                details = true;
            } else if details {
                row.depth = 1;
            }
            self.rows.push(row)
        }
        self.summary = if passed + failed + skipped == 0 {
            "No recognised test cases".into()
        } else {
            format!("{passed} passed    {failed} failed    {skipped} skipped")
        };
    }
    fn chart(&mut self, text: &str) -> Result<(), &'static str> {
        let mut pairs = Vec::new();
        let err = "expected label,value rows or a JSON object with numeric values";
        if text.trim_start().starts_with('{') {
            let map: serde_json::Map<String, Value> =
                serde_json::from_str(text).map_err(|_| err)?;
            for (k, v) in map {
                pairs.push((clean(&k), v.as_f64().ok_or(err)?));
            }
        } else {
            for (i, line) in text.lines().filter(|l| !l.trim().is_empty()).enumerate() {
                let (label, n) = line.rsplit_once([',', '\t']).ok_or(err)?;
                let Ok(value) = n.trim().parse::<f64>() else {
                    if i == 0
                        && matches!(
                            n.trim().to_ascii_lowercase().as_str(),
                            "value" | "count" | "ms" | "duration" | "time" | "cost"
                        )
                    {
                        continue;
                    }
                    return Err(err);
                };
                if label.trim().is_empty() || !value.is_finite() {
                    return Err(err);
                }
                pairs.push((label.trim().to_owned(), value));
            }
        }
        if pairs.is_empty() || pairs.len() > 500 {
            return Err("expected 1 to 500 values");
        }
        let max = pairs.iter().map(|p| p.1.abs()).fold(0., f64::max);
        for (k, v) in pairs {
            let mut row = Row::new(Style::Bar, format!("{k}    {v}"));
            row.bar = if max == 0. { 0. } else { (v / max) as f32 };
            self.rows.push(row)
        }
        self.summary = format!("{} values", self.rows.len());
        Ok(())
    }
    fn markdown(&mut self, text: &str) -> Result<(), &'static str> {
        let flags =
            Options::ENABLE_TABLES | Options::ENABLE_TASKLISTS | Options::ENABLE_STRIKETHROUGH;
        let mut buf = String::new();
        let mut style = Style::Body;
        let mut lists: Vec<Option<u64>> = vec![];
        let mut code = None;
        let mut in_table = false;
        let mut emphasis = Vec::new();
        let mut strong = 0_usize;
        let flush = |rows: &mut Vec<Row>,
                     buf: &mut String,
                     style: Style,
                     depth: usize,
                     marks: &mut Vec<std::ops::Range<usize>>| {
            if !buf.is_empty() {
                let mut row = Row::new(style, std::mem::take(buf)).nested(depth.saturating_sub(1));
                if !row.text.contains('\t') {
                    row.emphasis = std::mem::take(marks);
                }
                rows.push(row);
            }
            marks.clear();
        };
        for e in Parser::new_ext(text, flags) {
            if self.rows.len() > MAX_ROWS {
                return Err("too many Markdown blocks");
            }
            match e {
                Event::Start(Tag::Heading { level, .. }) => {
                    style = if level as u8 == 1 {
                        Style::Heading
                    } else {
                        Style::Subhead
                    }
                }
                Event::Start(Tag::CodeBlock(k)) => {
                    flush(&mut self.rows, &mut buf, style, lists.len(), &mut emphasis);
                    code = Some(match k {
                        CodeBlockKind::Fenced(lang) => lang.to_string(),
                        _ => String::new(),
                    });
                }
                Event::End(TagEnd::CodeBlock) => {
                    let lang = code.take().unwrap_or_default();
                    if lang.trim() != "mermaid" || self.diagram(&buf).is_err() {
                        if !lang.is_empty() {
                            self.rows.push(Row::new(Style::Hunk, lang));
                        }
                        for line in buf.lines() {
                            self.rows.push(Row::new(Style::Code, line));
                        }
                    }
                    buf.clear();
                    emphasis.clear();
                }
                Event::Start(Tag::List(start)) => {
                    flush(&mut self.rows, &mut buf, style, lists.len(), &mut emphasis);
                    lists.push(start);
                }
                Event::End(TagEnd::List(_)) => {
                    lists.pop();
                }
                Event::Start(Tag::Item) => match lists.last_mut() {
                    Some(Some(n)) => {
                        buf.push_str(&format!("{n}.   "));
                        *n = n.saturating_add(1)
                    }
                    _ => buf.push_str("•   "),
                },
                Event::TaskListMarker(yes) => {
                    buf.clear();
                    emphasis.clear();
                    buf.push_str(if yes { "✓   " } else { "□   " })
                }
                Event::Start(Tag::Table(_)) => {
                    in_table = true;
                    style = Style::Hunk;
                }
                Event::End(TagEnd::TableCell) => buf.push('\t'),
                Event::End(TagEnd::TableHead | TagEnd::TableRow) => {
                    flush(&mut self.rows, &mut buf, style, 0, &mut emphasis);
                    style = Style::Table;
                }
                Event::End(TagEnd::Table) => {
                    in_table = false;
                    style = Style::Body;
                }
                Event::Start(Tag::BlockQuote(_)) => buf.push_str("│   "),
                Event::Start(Tag::Strong | Tag::Emphasis) => strong += 1,
                Event::End(TagEnd::Strong | TagEnd::Emphasis) => strong = strong.saturating_sub(1),
                Event::Code(t) => {
                    emphasis.push(buf.len()..buf.len() + t.len());
                    buf.push_str(&t);
                }
                Event::Text(t) | Event::Html(t) | Event::InlineHtml(t) => {
                    if strong > 0 {
                        emphasis.push(buf.len()..buf.len() + t.len());
                    }
                    buf.push_str(&t)
                }
                Event::SoftBreak => buf.push(' '),
                Event::HardBreak
                | Event::End(TagEnd::Heading(_) | TagEnd::Item | TagEnd::Paragraph)
                    if !in_table =>
                {
                    flush(&mut self.rows, &mut buf, style, lists.len(), &mut emphasis);
                    style = Style::Body;
                }
                Event::Rule => self
                    .rows
                    .push(Row::new(Style::Muted, "────────────────────────")),
                _ => {}
            }
        }
        flush(&mut self.rows, &mut buf, style, 0, &mut emphasis);
        Ok(())
    }
}

fn test_state(line: &str) -> Option<Style> {
    let l = line.trim();
    let rust = l.starts_with("test ") && l.contains(" ... ");
    let py = l.contains("::");
    if (rust && l.ends_with(" ... ok"))
        || (py && l.contains(" PASSED"))
        || l.starts_with("ok ") && !l.contains("# SKIP")
    {
        Some(Style::Pass)
    } else if (rust && l.ends_with(" ... FAILED"))
        || (py && (l.contains(" FAILED") || l.contains(" ERROR")))
        || l.starts_with("not ok ")
        || l.starts_with("--- FAIL: ")
    {
        Some(Style::Fail)
    } else if (rust && l.contains(" ... ignored"))
        || (py && l.contains(" SKIPPED"))
        || l.starts_with("ok ") && l.contains("# SKIP")
    {
        Some(Style::Muted)
    } else if l.starts_with("--- PASS: ") {
        Some(Style::Pass)
    } else {
        None
    }
}
