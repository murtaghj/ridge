//! iTerm2's OSC 1337 inline File sequence. Leave the short OSC prefix and
//! terminator for the terminal parser so unrelated escape handling is unchanged.
//! Replace the payload with one non-openable OSC 8 space per image row. The
//! terminal grid then takes care of scrolling, clearing and alternate screens.
use super::{EventProxy, MAX_FILE, SCHEME, STANDARD, Store, dimensions};
use alacritty_terminal::event::WindowSize;
use base64::Engine;
use std::io::Write;

const PREFIX: &[u8] = b"\x1b]1337;File=";
const MAX_HEADER: usize = 1024;
const MAX_PACKET: usize = MAX_HEADER + 1 + MAX_FILE.div_ceil(3) * 4;
const UNAVAILABLE: &[u8] = b"[image unavailable]";

pub(super) fn valid_size(s: &str) -> bool {
    length(s, 1, 100).is_some()
}

fn length(s: &str, cell: u32, screen: u32) -> Option<Option<f64>> {
    if s == "auto" {
        return Some(None);
    }
    let (n, unit) = if let Some(n) = s.strip_suffix("px") {
        (n, 1.)
    } else if let Some(n) = s.strip_suffix('%') {
        (n, screen as f64 / 100.)
    } else {
        (s, cell as f64)
    };
    let n = n.parse::<u32>().ok()?;
    (n > 0).then_some(Some(n as f64 * unit))
}

#[derive(Default)]
struct Options {
    width: Option<f64>,
    height: Option<f64>,
    stretch: bool,
}

impl Options {
    fn parse(header: &[u8], grid: WindowSize) -> Option<Option<Self>> {
        let mut inline = false;
        let mut opts = Self::default();
        let cw = u32::from(grid.cell_width.max(1));
        let ch = u32::from(grid.cell_height.max(1));
        for arg in std::str::from_utf8(header).ok()?.split(';') {
            let Some((key, val)) = arg.split_once('=') else {
                continue;
            };
            match key {
                "inline" => inline = val == "1",
                "width" => opts.width = length(val, cw, cw * u32::from(grid.num_cols))?,
                "height" => opts.height = length(val, ch, ch * u32::from(grid.num_lines))?,
                "preserveAspectRatio" => opts.stretch = val == "0",
                _ => {}
            }
        }
        Some(inline.then_some(opts))
    }

    fn fit(&self, (w, h): (u32, u32), grid: WindowSize) -> [u32; 2] {
        let (w, h) = (w as f64, h as f64);
        let (x, y) = match (self.width, self.height) {
            (Some(x), Some(y)) if self.stretch => (x, y),
            (width, height) => {
                let k = match (width, height) {
                    (Some(x), Some(y)) => (x / w).min(y / h),
                    (Some(x), None) => x / w,
                    (None, Some(y)) => y / h,
                    _ => 1.,
                };
                (w * k, h * k)
            }
        };
        let max_width = f64::from(grid.num_cols.max(1)) * f64::from(grid.cell_width.max(1));
        let max_height = f64::from(grid.num_lines.saturating_sub(1).clamp(1, 128))
            * f64::from(grid.cell_height.max(1));
        let k = 1f64.min(max_width / x).min(max_height / y);
        [x, y].map(|d| (d * k).round().max(1.) as u32)
    }
}

pub(crate) struct Stream {
    pub size: WindowSize,
    store: Store,
    prefix: usize,
    st: bool,
    overflow: bool,
    packet: Vec<u8>,
    out: Vec<u8>,
}

impl Stream {
    pub fn new(size: WindowSize, store: Store) -> Self {
        Self {
            size,
            store,
            prefix: 0,
            st: false,
            overflow: false,
            packet: Vec::new(),
            out: Vec::new(),
        }
    }

    /// Transform only completed inline transfers. Ordinary output stays in
    /// the caller's buffer without an extra allocation or copy.
    pub fn filter(&mut self, buf: &mut [u8], n: usize, proxy: &EventProxy) -> usize {
        let mut i = 0;
        let mut start = 0;
        self.out.clear();
        while i < n {
            if self.prefix < PREFIX.len() {
                if self.prefix == 0 {
                    let Some(next) = memchr::memchr(0x1b, &buf[i..n]) else {
                        break;
                    };
                    i += next;
                }
                self.prefix = if buf[i] == PREFIX[self.prefix] {
                    self.prefix + 1
                } else {
                    usize::from(buf[i] == 0x1b)
                };
                i += 1;
                continue;
            }
            self.out.extend_from_slice(&buf[start..i]);
            if !self.st {
                let end = i + buf[i..n]
                    .iter()
                    .position(|c| matches!(c, 0x07 | 0x1b | 0x18 | 0x1a))
                    .unwrap_or(n - i);
                if !self.overflow && self.packet.len() + (end - i) <= MAX_PACKET {
                    self.packet.extend_from_slice(&buf[i..end]);
                } else {
                    self.overflow = true;
                    self.packet = Vec::new();
                }
                i = end;
                start = i;
                if i == n {
                    break;
                }
                if buf[i] == 0x1b {
                    self.st = true;
                    self.out.push(buf[i]);
                    i += 1;
                    start = i;
                    if i == n {
                        break;
                    }
                }
            }
            if (!self.st && buf[i] == 7) || (self.st && buf[i] == b'\\') {
                self.out.push(buf[i]);
                i += 1;
                // Always leave room for the rest of this PTY read, even if
                // many tiny images expand into more rows than their payload.
                let limit = buf.len() - (n - i);
                if self.finish(proxy, limit).is_none()
                    && self.out.len() + UNAVAILABLE.len() <= limit
                {
                    self.out.extend_from_slice(UNAVAILABLE);
                }
            }
            self.prefix = 0;
            self.st = false;
            self.overflow = false;
            self.packet = Vec::new();
            start = i;
        }
        if start == 0 {
            return n;
        }
        self.out.extend_from_slice(&buf[start..n]);
        let len = self.out.len();
        buf[..len].copy_from_slice(&self.out);
        len
    }

    fn finish(&mut self, proxy: &EventProxy, limit: usize) -> Option<()> {
        if self.overflow {
            return None;
        }
        let sep = memchr::memchr(b':', &self.packet)?;
        if sep > MAX_HEADER {
            return None;
        }
        let Some(opts) = Options::parse(&self.packet[..sep], self.size)? else {
            return Some(());
        };
        let data = STANDARD.decode(&self.packet[sep + 1..]).ok()?;
        if data.len() > MAX_FILE {
            return None;
        }
        let dims = dimensions(&data)?;
        let size = opts.fit(dims, self.size);
        let ch = u32::from(self.size.cell_height.max(1));
        if self.out.len() + size[1].div_ceil(ch) as usize * 56 + 12 > limit {
            return None;
        }
        let p = self.store.insert(size, ch, dims, data, proxy)?;
        for row in 0..p.rows {
            // LF without CR retains the starting column for inline output.
            if row != 0 {
                self.out.extend_from_slice(b"\x08\n");
            }
            write!(
                self.out,
                "\x1b]8;;{SCHEME}{:x}/{row}\x07 \x1b]8;;\x07",
                p.id
            )
            .ok()?;
        }
        let cols = size[0].div_ceil(u32::from(self.size.cell_width.max(1)));
        if cols > 1 {
            write!(self.out, "\x1b[{}C", cols - 1).ok()?;
        }
        Some(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes_respect_aspect_ratio_and_leave_space_for_a_prompt() {
        let grid = WindowSize {
            num_cols: 80,
            num_lines: 25,
            cell_width: 8,
            cell_height: 16,
        };
        let fit = |args: &str| {
            let header = format!("inline=1;{args}");
            Options::parse(header.as_bytes(), grid)
                .unwrap()
                .unwrap()
                .fit((400, 200), grid)
        };
        assert_eq!(fit("width=auto"), [400, 200]);
        assert_eq!(fit("width=50%"), [320, 160]);
        assert_eq!(fit("width=80px"), [80, 40]);
        assert_eq!(fit("width=32;height=4"), [128, 64]);
        assert_eq!(fit("width=32;height=4;preserveAspectRatio=0"), [256, 64]);
        assert_eq!(fit("width=4294967295"), [640, 320]);
        assert_eq!(
            fit("width=20;height=100%;preserveAspectRatio=0"),
            [154, 384]
        );
        for invalid in ["0", "0px", "-2", "20;inline=0", "54%\x07", "4294967296"] {
            assert!(!valid_size(invalid));
        }
    }
}
