//! A limited Mermaid flowchart grammar. Reject unknown syntax instead
//! of inventing edges. Layout is deterministic and needs no browser.
use super::*;
#[derive(Debug)]
pub(super) struct Node {
    id: String,
    pub label: String,
    pub rank: usize,
    pub lane: usize,
    pub decision: bool,
}
#[derive(Debug, Default)]
pub(super) struct Flow {
    pub horizontal: bool,
    pub nodes: Vec<Node>,
    pub edges: Vec<(usize, usize, String)>,
    pub widths: Vec<usize>,
}
const INVALID: &str = "expected a TD, TB or LR Mermaid flowchart with named nodes and --> arrows";
impl Flow {
    fn node(&mut self, token: &str) -> Result<usize, &'static str> {
        let token = token.trim();
        let n = token.find(['[', '(', '{']).unwrap_or(token.len());
        let id = token[..n].trim();
        if id.is_empty()
            || id.len() > 60
            || !id
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-'))
        {
            return Err(INVALID);
        }
        let shape = &token[n..];
        let label = if shape.is_empty() {
            id
        } else {
            let end = match shape.as_bytes()[0] {
                b'[' => ']',
                b'(' => ')',
                _ => '}',
            };
            shape[1..]
                .strip_suffix(end)
                .ok_or(INVALID)?
                .trim()
                .trim_matches('"')
        };
        if label.len() > 180 {
            return Err(INVALID);
        }
        if let Some(i) = self.nodes.iter().position(|n| n.id == id) {
            if !shape.is_empty() {
                self.nodes[i].label = label.into();
                self.nodes[i].decision = shape.starts_with('{');
            }
            return Ok(i);
        }
        if self.nodes.len() >= 60 {
            return Err(INVALID);
        }
        self.nodes.push(Node {
            id: id.into(),
            label: label.into(),
            decision: shape.starts_with('{'),
            rank: 0,
            lane: 0,
        });
        Ok(self.nodes.len() - 1)
    }
    fn parse(text: &str) -> Result<Self, &'static str> {
        let mut lines = text
            .split([';', '\n'])
            .map(str::trim)
            .filter(|l| !l.is_empty() && !l.starts_with("%%"));
        let first = lines.next().ok_or(INVALID)?;
        let (head, dir) = first.split_once(' ').ok_or(INVALID)?;
        if !matches!(head, "flowchart" | "graph") || !matches!(dir.trim(), "TD" | "TB" | "LR") {
            return Err(INVALID);
        }
        let mut f = Self {
            horizontal: dir.trim() == "LR",
            ..Self::default()
        };
        for line in lines {
            let mut parts = line.split("-->");
            let mut last = f.node(parts.next().ok_or(INVALID)?)?;
            for part in parts {
                let (label, token) = if let Some(s) = part.trim().strip_prefix('|') {
                    s.split_once('|').ok_or(INVALID)?
                } else {
                    ("", part)
                };
                let i = f.node(token)?;
                if f.edges.len() >= 100 || label.len() > 80 {
                    return Err(INVALID);
                }
                f.edges.push((last, i, label.into()));
                last = i;
            }
        }
        if f.nodes.is_empty() {
            return Err(INVALID);
        }
        // Longest path through a DAG. A continuing change on pass N means
        // a cycle, for which this small layout can't show a faithful flow.
        for pass in 0..f.nodes.len() {
            let mut change = false;
            for &(i, j, _) in &f.edges {
                let r = f.nodes[i].rank + 1;
                if f.nodes[j].rank < r {
                    f.nodes[j].rank = r;
                    change = true
                }
            }
            if !change {
                break;
            }
            if pass + 1 == f.nodes.len() {
                return Err("cyclic flowcharts require source view");
            }
        }
        f.widths = vec![0; f.nodes.iter().map(|n| n.rank).max().unwrap() + 1];
        for node in &mut f.nodes {
            node.lane = f.widths[node.rank];
            f.widths[node.rank] += 1;
        }
        Ok(f)
    }
}
impl Document {
    pub(super) fn diagram(&mut self, text: &str) -> Result<(), &'static str> {
        match Flow::parse(text) {
            Ok(flow) => {
                let mut row = Row::new(Style::Node, "");
                row.flow = Some(Box::new(flow));
                self.rows.push(row);
            }
            Err(reason) if self.kind == Kind::Mermaid => {
                self.summary = "Source view".into();
                self.rows.push(Row::new(Style::Hunk, reason));
                self.rows
                    .extend(text.lines().map(|l| Row::new(Style::Code, l)));
            }
            Err(e) => return Err(e),
        }
        Ok(())
    }
}
