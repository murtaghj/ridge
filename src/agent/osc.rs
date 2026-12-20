//! Scans program status (OSC 7501) and desktop notifications from OSC 9
//! (iTerm2), OSC 99 (kitty) and OSC 777 `notify` (rxvt, Ghostty). Agents
//! send these when they need you. `alacritty_terminal` ignores them, so the
//! PTY reader passes every byte through this scanner first.

/// A notification longer than this is dropped (and so is any other OSC
/// this long: nothing here buffers without limit).
pub const MAX_OSC_BYTES: usize = 4096;

use std::collections::HashMap;

const ESC: u8 = 0x1b;
const BEL: u8 = 0x07;

#[derive(Clone, Copy, Default, PartialEq)]
enum State {
    #[default]
    Ground,
    /// After ESC.
    Esc,
    /// Inside `ESC ]`, collecting into `buf`.
    Osc,
    /// ESC inside an OSC: `\` ends it (ST).
    OscEsc,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Signal {
    Progress(Option<crate::output::Progress>),
    Block(crate::output::Block),
    Notify(String),
    Program(super::program_status::Report),
    StatusQuery,
}

#[derive(Default)]
pub struct NotifyScanner {
    capture: crate::output::Capture,
    state: State,
    buf: Vec<u8>,
    /// The OSC outgrew MAX_OSC_BYTES: drop it at its end.
    overflow: bool,
    /// OSC 99 notifications still arriving in parts (`d=0`), by id:
    /// (title, body).
    pending: HashMap<String, (String, String)>,
}

impl NotifyScanner {
    /// Scan `bytes`, appending each complete notification's text to `out`.
    /// Sequences may be split across calls.
    pub fn feed(&mut self, bytes: &[u8], out: &mut Vec<Signal>) {
        let mut i = 0;
        while i < bytes.len() {
            match self.state {
                State::Ground => match memchr(ESC, &bytes[i..]) {
                    Some(p) => {
                        self.capture.feed(&bytes[i..i+p]);
                        i += p + 1;
                        self.state = State::Esc;
                    },
                    None => { self.capture.feed(&bytes[i..]); return; },
                },
                State::Esc => {
                    if bytes[i] != b']' && bytes[i] != ESC { self.capture.feed(&[ESC, bytes[i]]); }
                    self.state = match bytes[i] {
                        b']' => {
                            self.buf.clear();
                            self.overflow = false;
                            State::Osc
                        },
                        ESC => State::Esc,
                        _ => State::Ground,
                    };
                    i += 1;
                },
                State::Osc => {
                    let rest = &bytes[i..];
                    match rest.iter().position(|&b| b == BEL || b == ESC) {
                        None => {
                            self.push(rest);
                            i = bytes.len();
                        },
                        Some(p) => {
                            self.push(&rest[..p]);
                            if rest[p] == BEL {
                                self.finish(out);
                                self.state = State::Ground;
                            } else {
                                self.state = State::OscEsc;
                            }
                            i += p + 1;
                        },
                    }
                },
                State::OscEsc => {
                    if bytes[i] == b'\\' {
                        self.finish(out);
                        self.state = State::Ground;
                        i += 1;
                    } else {
                        // Not ST: the OSC was cut off; this ESC starts
                        // something new. Look at this byte again as after ESC.
                        self.state = State::Esc;
                    }
                },
            }
        }
    }

    fn push(&mut self, bytes: &[u8]) {
        if self.overflow || self.buf.len() + bytes.len() > MAX_OSC_BYTES {
            self.overflow = true;
            self.buf.clear();
        } else {
            self.buf.extend_from_slice(bytes);
        }
    }

    fn finish(&mut self, out: &mut Vec<Signal>) {
        if self.overflow {
            return;
        }
        let osc = String::from_utf8_lossy(&self.buf).into_owned();
        let Some((code, payload)) = osc.split_once(';') else { return };
        if code == "133" {
            if let Some(block) = self.capture.mark(payload) { out.push(Signal::Block(block)); }
            if payload.split(';').next()==Some("D") { out.push(Signal::Progress(None)); }
            return;
        }
        if code == "9" && let Some(progress) = crate::output::Progress::parse(payload) {
            out.push(Signal::Progress(progress));
            return;
        }
        if code == "7501" {
            if payload == "?" {
                out.push(Signal::StatusQuery);
            } else if let Some(report) = super::program_status::Report::parse(payload) {
                out.push(Signal::Program(report));
            }
            return;
        }
        let text = match code {
            "9" if !is_conemu(payload) => Some(payload.to_string()),
            "777" => notify_777(payload),
            "99" => self.kitty(payload),
            _ => None,
        };
        if let Some(text) = text.map(|t| t.trim().to_string()).filter(|t| !t.is_empty()) {
            out.push(Signal::Notify(text));
        }
    }

    /// OSC 99 `metadata;payload`. Parts with `d=0` wait for the rest.
    fn kitty(&mut self, rest: &str) -> Option<String> {
        let (meta, payload) = rest.split_once(';')?;
        let (mut id, mut done, mut part, mut base64) = ("0", true, "title", false);
        for kv in meta.split(':') {
            match kv.split_once('=') {
                Some(("i", v)) => id = v,
                Some(("d", v)) => done = v != "0",
                Some(("p", v)) => part = v,
                Some(("e", v)) => base64 = v == "1",
                _ => {},
            }
        }
        if !matches!(part, "title" | "body") {
            return None; // `?` queries, icons, buttons, close requests
        }
        let text = if base64 { String::from_utf8_lossy(&decode_base64(payload)?).into_owned() } else { payload.to_string() };
        if self.pending.len() > 16 {
            self.pending.clear();
        }
        let entry = self.pending.entry(id.to_string()).or_default();
        if part == "title" { entry.0.push_str(&text) } else { entry.1.push_str(&text) }
        if !done {
            return None;
        }
        let (title, body) = self.pending.remove(id)?;
        Some(if body.trim().is_empty() { title } else { body })
    }
}

fn memchr(needle: u8, hay: &[u8]) -> Option<usize> {
    hay.iter().position(|&b| b == needle)
}

/// ConEmu's OSC 9 subcommands (`9;4;…` progress and others) start with a
/// number: they aren't notifications.
fn is_conemu(payload: &str) -> bool {
    let digits = payload.bytes().take_while(u8::is_ascii_digit).count();
    digits > 0 && matches!(payload.as_bytes().get(digits), None | Some(b';'))
}

/// OSC 777 `notify;title;body`: the body, else the title.
fn notify_777(payload: &str) -> Option<String> {
    let mut parts = payload.splitn(3, ';');
    if parts.next()? != "notify" {
        return None;
    }
    let title = parts.next().unwrap_or("");
    let body = parts.next().unwrap_or("");
    Some(if body.trim().is_empty() { title } else { body }.to_string())
}

fn decode_base64(s: &str) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(s.len() * 3 / 4);
    let (mut acc, mut bits) = (0u32, 0u32);
    for c in s.bytes().filter(|&c| c != b'=' && !c.is_ascii_whitespace()) {
        let v = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' | b'-' => 62,
            b'/' | b'_' => 63,
            _ => return None,
        } as u32;
        acc = (acc << 6) | v;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scan(chunks: &[&[u8]]) -> Vec<String> {
        let mut s = NotifyScanner::default();
        let mut out = vec![];
        for c in chunks {
            s.feed(c, &mut out);
        }
        out.into_iter().map(|s| match s { Signal::Notify(text) => text, _ => panic!("unexpected status") }).collect()
    }

    #[test]
    fn status_sequences_can_span_reads_and_keep_their_order() {
        let mut scanner = NotifyScanner::default();
        let mut signals = vec![];
        for byte in b"\x1b]7501;?\x07\x1b]7501;state=working:app=claude-code\x07\x1b]7501;state=clear\x1b\\" {
            scanner.feed(&[*byte], &mut signals);
        }
        assert!(matches!(signals.as_slice(), [Signal::StatusQuery, Signal::Program(_), Signal::Program(_)]));
    }

    #[test]
    fn osc9_with_bel() {
        assert_eq!(scan(&[b"\x1b]9;Claude needs your permission\x07"]), ["Claude needs your permission"]);
    }

    #[test]
    fn osc9_with_st() {
        assert_eq!(scan(&[b"\x1b]9;Done\x1b\\"]), ["Done"]);
    }

    #[test]
    fn conemu_progress_is_not_a_notification() {
        let mut events = Vec::new();
        NotifyScanner::default().feed(b"\x1b]9;4;1;50\x07\x1b]9;4;0\x07",&mut events);
        assert_eq!(events, [Signal::Progress(Some(crate::output::Progress::Value(50))),Signal::Progress(None)]);
    }

    #[test]
    fn osc777_uses_body_else_title() {
        assert_eq!(scan(&[b"\x1b]777;notify;Codex;Turn complete\x07"]), ["Turn complete"]);
        assert_eq!(scan(&[b"\x1b]777;notify;Codex;\x07"]), ["Codex"]);
    }

    #[test]
    fn osc99_title_then_body_chunks() {
        assert_eq!(
            scan(&[b"\x1b]99;i=1:d=0;Codex\x1b\\", b"\x1b]99;i=1:p=body;Wants to run: npm test\x1b\\"]),
            ["Wants to run: npm test"]
        );
    }

    #[test]
    fn osc99_base64() {
        assert_eq!(scan(&[b"\x1b]99;e=1;SGVsbG8=\x1b\\"]), ["Hello"]);
    }

    #[test]
    fn osc99_long_base64() {
        // "Claude needs your permission to run: cargo test"
        let msg = b"\x1b]99;e=1;Q2xhdWRlIG5lZWRzIHlvdXIgcGVybWlzc2lvbiB0byBydW46IGNhcmdvIHRlc3Q=\x1b\\";
        assert_eq!(scan(&[msg]), ["Claude needs your permission to run: cargo test"]);
    }

    #[test]
    fn osc99_query_is_ignored() {
        assert!(scan(&[b"\x1b]99;i=1:p=?;\x1b\\"]).is_empty());
    }

    #[test]
    fn split_one_byte_at_a_time() {
        let seq = b"ab\x1b]9;Needs you\x07cd";
        let chunks: Vec<&[u8]> = seq.chunks(1).collect();
        assert_eq!(scan(&chunks), ["Needs you"]);
    }

    #[test]
    fn notification_inside_bulk_output() {
        let mut big = vec![b'x'; 1 << 20];
        big.extend_from_slice(b"\x1b]9;Finished\x07");
        big.extend(vec![b'y'; 1 << 20]);
        assert_eq!(scan(&[&big]), ["Finished"]);
    }

    #[test]
    fn other_oscs_and_overlong_are_ignored() {
        assert!(scan(&[b"\x1b]0;my title\x07", b"\x1b]8;;https://x\x07"]).is_empty());
        let mut long = b"\x1b]9;".to_vec();
        long.extend(vec![b'a'; MAX_OSC_BYTES + 1]);
        long.push(7);
        assert!(scan(&[&long]).is_empty());
    }
}
