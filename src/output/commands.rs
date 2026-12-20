use super::*;
use alacritty_terminal::vte::{Parser, Perform};
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Progress {
    Value(u8),
    Busy,
    Paused(u8),
    Error(u8),
}
impl Progress {
    pub fn parse(s: &str) -> Option<Option<Self>> {
        let mut p = s.strip_prefix("4;")?.split(';');
        let mode = p.next()?;
        let raw = p.next().unwrap_or("");
        if p.next().is_some() {
            return None;
        }
        let pct = if raw.is_empty() && mode != "1" {
            0
        } else {
            raw.parse::<u8>().ok()?
        };
        if pct > 100 {
            return None;
        }
        Some(match mode {
            "0" => None,
            "1" => Some(Self::Value(pct)),
            "2" => Some(Self::Error(pct)),
            "3" => Some(Self::Busy),
            "4" => Some(Self::Paused(pct)),
            _ => return None,
        })
    }
}
pub(super) fn emit(value: &str) -> io::Result<()> {
    let state = match value {
        "busy" => "3".to_owned(),
        "clear" => "0".to_owned(),
        "pause" => "4".to_owned(),
        "error" => "2".to_owned(),
        _ => format!(
            "1;{}",
            value
                .parse::<u8>()
                .ok()
                .filter(|p| *p <= 100)
                .ok_or_else(|| io::Error::other(USAGE))?
        ),
    };
    print!("\x1b]9;4;{state}\x07");
    Ok(())
}

// No command lines or variables are interpolated into terminal escapes.
// We only capture what the shell itself echoed.
pub(super) fn integration(shell: &str) -> io::Result<()> {
    let hooks = match shell {
        "zsh" => {
            r#"if [[ -o interactive && -n ${RIDGE_PANE-} ]]; then
    _ridge_prompt_mark() { local rc=$?; printf '\033]133;D;%d\007\033]133;A\007' "$rc"; return 0; }
    _ridge_command_mark() { printf '\033]133;C\007'; }
    typeset -ga precmd_functions preexec_functions
    precmd_functions=(_ridge_prompt_mark ${precmd_functions:#_ridge_prompt_mark})
    preexec_functions=(${preexec_functions:#_ridge_command_mark} _ridge_command_mark)
fi"#
        }
        "bash" => {
            r#"if [[ $- == *i* && -n ${RIDGE_PANE-} ]]; then
    _ridge_prompt_mark() { local rc=$?; printf '\033]133;D;%d\007\033]133;A\007' "$rc"; return "$rc"; }
    if [[ ${PROMPT_COMMAND-} != *"_ridge_prompt_mark"* ]]; then
        if [[ $(declare -p PROMPT_COMMAND 2>/dev/null) == "declare -a "* ]]; then
            PROMPT_COMMAND=(_ridge_prompt_mark "${PROMPT_COMMAND[@]}")
        else
            PROMPT_COMMAND="_ridge_prompt_mark${PROMPT_COMMAND:+; $PROMPT_COMMAND}"
        fi
    fi
fi"#
        }
        _ => return Err(io::Error::other(USAGE)),
    };
    println!("{hooks}");
    Ok(())
}
struct Printable(String);
impl Perform for Printable {
    fn print(&mut self, c: char) {
        self.0.push(c)
    }
    fn execute(&mut self, c: u8) {
        match c {
            b'\n' | b'\t' => self.0.push(c as char),
            8 if !self.0.ends_with('\n') => {
                self.0.pop();
            }
            _ => {}
        }
    }
}
pub(super) fn plain(data: &[u8]) -> String {
    let mut out = Printable(String::new());
    let mut parser: Parser = Parser::new();
    parser.advance(&mut out, data);
    clean(&out.0)
}

#[derive(Debug, PartialEq, Eq)]
pub struct Block {
    pub(crate) title: String,
    pub(crate) output: String,
    pub(crate) code: Option<i32>,
}
#[derive(Default)]
pub(crate) struct Capture {
    active: bool,
    data: Vec<u8>,
    start: Option<usize>,
    cut: bool,
}
const MAX_CAPTURE: usize = 32 * 1024;
impl Capture {
    pub(crate) fn feed(&mut self, bytes: &[u8]) {
        if !self.active {
            return;
        }
        let take = (MAX_CAPTURE - self.data.len()).min(bytes.len());
        self.cut |= take < bytes.len();
        self.data.extend_from_slice(&bytes[..take]);
    }
    pub(crate) fn mark(&mut self, value: &str) -> Option<Block> {
        let mut fields = value.split(';');
        let tag = fields.next()?;
        match tag {
            "A" => {
                self.data.clear();
                self.active = true;
                self.cut = false;
                self.start = None;
            }
            "B" if self.active => self.data.clear(),
            "C" => {
                if !self.active {
                    self.data.clear();
                    self.cut = false;
                }
                self.start = Some(self.data.len());
                self.active = true;
            }
            "D" if self.active => {
                self.active = false;
                let data = std::mem::take(&mut self.data);
                let (before, after) = if let Some(n) = self.start.take() {
                    data.split_at(n.min(data.len()))
                } else {
                    data.split_at(data.iter().position(|&b| b == b'\n').unwrap_or(data.len()))
                };
                let command = plain(before);
                let title = command
                    .lines()
                    .rev()
                    .find(|l| !l.trim().is_empty())
                    .unwrap_or("Command")
                    .trim()
                    .chars()
                    .take(220)
                    .collect();
                let mut output = if after.windows(6).any(|s| s == b"?1049h" || s == b"?1047h") {
                    "Full-screen output omitted".to_owned()
                } else {
                    plain(after).trim_matches('\n').to_owned()
                };
                if self.cut {
                    output.push_str("\n… output truncated at 32 KiB");
                }
                if command.trim().is_empty() && output.is_empty() {
                    return None;
                }
                return Some(Block {
                    title,
                    output,
                    code: fields.next().and_then(|n| n.parse().ok()),
                });
            }
            _ => {}
        }
        None
    }
}
pub(crate) fn history(blocks: &VecDeque<Block>) -> Arc<Document> {
    let mut doc = Document::plain(Kind::Commands, "Command output".into(), String::new());
    doc.summary = format!("{} recent", blocks.len());
    if blocks.is_empty() {
        doc.rows
            .push(Row::new(Style::Heading, "Command history is empty"));
        doc.rows.push(Row::new(
            Style::Body,
            "Enable shell markers in an interactive shell for future commands.",
        ));
        doc.rows.push(Row::new(
            Style::Code,
            "source <(ridge shell-integration zsh)",
        ));
        doc.rows.push(Row::new(
            Style::Code,
            "source <(ridge shell-integration bash)",
        ));
    }
    for (idx, b) in blocks.iter().enumerate() {
        let status = b.code.map_or_else(
            || "•".to_owned(),
            |code| {
                if code == 0 {
                    "✓".to_owned()
                } else {
                    format!("Exit {code}")
                }
            },
        );
        let mut heading =
            Row::new(Style::Command, format!("{status}    {}", b.title)).group(idx != 0);
        doc.source.push_str(&b.title);
        doc.source.push('\n');
        let start = doc.source.len();
        doc.source.push_str(&b.output);
        heading.copy = Some(start..doc.source.len());
        doc.source.push('\n');
        doc.rows.push(heading);
        if b.output.is_empty() {
            doc.rows.push(Row::new(Style::Muted, "No output").nested(1));
        }
        for line in b.output.lines().take(450) {
            doc.rows.push(Row::new(Style::Code, line).nested(1));
        }
        if b.output.lines().nth(450).is_some() {
            doc.rows
                .push(Row::new(Style::Muted, "… More lines in Source").nested(1));
        }
    }
    Arc::new(doc)
}
