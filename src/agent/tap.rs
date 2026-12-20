//! The PTY as alacritty_terminal's I/O thread sees it, with every byte read
//! passed through the notification scanner and counted on the way.

use std::fs::File;
use std::io::{self, Read};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use alacritty_terminal::event::{OnResize, WindowSize};
use alacritty_terminal::tty::{ChildEvent, EventedPty, EventedReadWrite, Pty};
use polling::{Event, PollMode, Poller};

use super::osc::{NotifyScanner, Signal};
use crate::events::{EventProxy, PaneEvent};

pub struct TappedPty {
    pty: Pty,
    reader: TapReader,
}

impl TappedPty {
    /// Wrap `pty`. Notifications go to `proxy` (tagged with the pane);
    /// `count` receives the running total of bytes read.
    pub(crate) fn new(pty: Pty, proxy: EventProxy, count: Arc<AtomicU64>, images: crate::images::Stream) -> io::Result<TappedPty> {
        // A second handle on the same open file: same non-blocking flag,
        // same data. alacritty_terminal polls `pty`'s handle and reads ours.
        let file = pty.file().try_clone()?;
        Ok(TappedPty { pty, reader: TapReader { file, scanner: NotifyScanner::default(), count, proxy, found: Vec::new(), images } })
    }
}

pub struct TapReader {
    file: File,
    scanner: NotifyScanner,
    count: Arc<AtomicU64>,
    proxy: EventProxy,
    found: Vec<Signal>,
    images: crate::images::Stream,
}

impl Read for TapReader {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let n = self.file.read(buf)?;
        self.count.fetch_add(n as u64, Ordering::Relaxed);
        self.scanner.feed(&buf[..n], &mut self.found);
        let mut progress = None;
        for signal in self.found.drain(..) {
            // The terminal parser queues the device-attributes reply next.
            // The status reply must precede it and contain no user input.
            self.proxy.send(match signal {
                Signal::Progress(p) => { progress = Some(p); continue; },
                Signal::Block(b) => PaneEvent::CommandBlock(b),
                Signal::StatusQuery => PaneEvent::PtyWrite("\x1b]7501;?\x1b\\".into()),
                Signal::Program(report) => PaneEvent::Program(report),
                Signal::Notify(text) => PaneEvent::Notify(text),
            });
        }
        if let Some(p) = progress { self.proxy.send(PaneEvent::Progress(p)); }
        let shown = self.images.filter(buf, n, &self.proxy);
        if n > 0 && shown == 0 {
            // The whole chunk was image data. Yield the terminal lock to
            // the UI. The level-triggered poller resumes us on more data.
            return Err(io::ErrorKind::WouldBlock.into());
        }
        Ok(shown)
    }
}

impl EventedReadWrite for TappedPty {
    type Reader = TapReader;
    type Writer = File;

    unsafe fn register(&mut self, poll: &Arc<Poller>, interest: Event, mode: PollMode) -> io::Result<()> {
        // SAFETY: forwarded unchanged; the caller upholds register's contract.
        unsafe { self.pty.register(poll, interest, mode) }
    }

    fn reregister(&mut self, poll: &Arc<Poller>, interest: Event, mode: PollMode) -> io::Result<()> {
        self.pty.reregister(poll, interest, mode)
    }

    fn deregister(&mut self, poll: &Arc<Poller>) -> io::Result<()> {
        self.pty.deregister(poll)
    }

    fn reader(&mut self) -> &mut TapReader {
        &mut self.reader
    }

    fn writer(&mut self) -> &mut File {
        self.pty.writer()
    }
}

impl EventedPty for TappedPty {
    fn next_child_event(&mut self) -> Option<ChildEvent> {
        self.pty.next_child_event()
    }
}

impl OnResize for TappedPty {
    fn on_resize(&mut self, size: WindowSize) {
        self.reader.images.size = size;
        self.pty.on_resize(size);
    }
}
