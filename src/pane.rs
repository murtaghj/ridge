//! A pane: one terminal (alacritty_terminal `Term`) driven by one child process.
//!
//! The PTY is read on alacritty_terminal's own I/O thread (`EventLoop`), which
//! feeds the parser under the `Term` lock, honours synchronized output, and
//! wakes the main thread through our [`EventProxy`].

use std::borrow::Cow;
use std::io;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use alacritty_terminal::Term;
use alacritty_terminal::event::WindowSize;
use alacritty_terminal::event_loop::{EventLoop, EventLoopSender, Msg};
use alacritty_terminal::grid::{Dimensions, Scroll};
use alacritty_terminal::index::{Point, Side};
use alacritty_terminal::selection::{Selection, SelectionType};
use alacritty_terminal::sync::FairMutex;
use alacritty_terminal::term::Config;
use alacritty_terminal::tty::{self, Options, Shell};

use crate::events::EventProxy;
use crate::shell::{child_env, default_shell};

pub const SCROLLBACK_LINES: usize = 10_000;

/// Size of a pane's grid in cells, plus the cell size in physical pixels
/// (the child can query the pixel size).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GridSize {
    pub cols: u16,
    pub rows: u16,
    pub cell_w: u16,
    pub cell_h: u16,
}

impl GridSize {
    fn window_size(self) -> WindowSize {
        WindowSize {
            num_lines: self.rows,
            num_cols: self.cols,
            cell_width: self.cell_w,
            cell_height: self.cell_h,
        }
    }
}

impl Dimensions for GridSize {
    fn total_lines(&self) -> usize {
        self.rows as usize
    }

    fn screen_lines(&self) -> usize {
        self.rows as usize
    }

    fn columns(&self) -> usize {
        self.cols as usize
    }
}

/// Identifies a pane for its whole life, across tabs and windows.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, serde::Serialize, serde::Deserialize)]
pub struct PaneId(pub u64);

impl PaneId {
    /// A new id, never handed out before in this process.
    pub fn next() -> PaneId {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        PaneId(NEXT.fetch_add(1, Ordering::Relaxed))
    }
}

pub struct Pane {
    size: GridSize,
    id: PaneId,
    term: Arc<FairMutex<Term<EventProxy>>>,
    sender: EventLoopSender,
    shell_pid: u32,
    /// A duplicate of the PTY master, for asking which process is in the
    /// foreground. Kept open for the pane's lifetime.
    #[cfg(unix)]
    pty: Arc<std::fs::File>,
    /// The title the program last set (OSC 0/2), kept for agent detection.
    osc_title: Option<String>,
    /// Bytes read from the PTY so far (counted by the I/O thread).
    output: Arc<std::sync::atomic::AtomicU64>,
    pub(crate) images: crate::images::Store,
    pub(crate) progress: Option<crate::output::Progress>,
    pub(crate) blocks: std::collections::VecDeque<crate::output::Block>,
    /// What its agent is doing. Lives on the pane so it travels with the
    /// tab between windows.
    status: crate::agent::status::PaneStatus,
    /// The name the person gave it, while it is between windows.
    carried_name: Option<String>,
    /// Window visits and direct input, including answers from Needs You.
    /// Kept on the pane so it follows a tab across windows. Never persisted.
    pub(crate) last_interaction: Option<std::time::Instant>,
    pub(crate) memory_lookup: Option<crate::agent::memory::Lookup>,
    /// Canonical Git working tree of a foreground agent, from title polling.
    pub(crate) checkout: Option<Arc<Path>>,
}

/// What a pane's child sees: the terminal's identity, and (when Ridge is
/// listening) how its agent's hooks reach Ridge.
fn pane_env(id: PaneId) -> std::collections::HashMap<String, String> {
    let mut env = child_env(env!("CARGO_PKG_VERSION"));
    #[cfg(unix)]
    if let Some(socket) = crate::hook_server::active() {
        env.extend(crate::hook_server::pane_env(socket, id));
        // `ridge notify` and friends, by name.
        if let Some(dir) = crate::procinfo::ridge_path().and_then(std::path::Path::parent).and_then(std::path::Path::to_str) {
            let path = std::env::var("PATH").ok();
            let path = crate::agent::command::path_with(path.as_deref(), dir);
            env.insert("PATH".to_string(), path);
        }
    }
    #[cfg(not(unix))]
    let _ = id;
    env
}

impl Pane {
    /// Start a child process in a new terminal. `cmd` of `None` runs the
    /// user's default shell. It starts in `cwd`, or in the home folder when
    /// `cwd` is `None` or no longer exists.
    pub fn spawn(
        size: GridSize,
        proxy: EventProxy,
        cmd: Option<(String, Vec<String>)>,
        cwd: Option<&Path>,
    ) -> io::Result<Pane> {
        let id = PaneId::next();
        let proxy = proxy.for_pane(id);
        let config = Config {
            scrolling_history: SCROLLBACK_LINES,
            kitty_keyboard: true,
            ..Config::default()
        };
        let term = Arc::new(FairMutex::new(Term::new(config, &size, proxy.clone())));

        let interactive = cmd.is_none();
        let (program, args) =
            cmd.unwrap_or_else(|| default_shell(std::env::var("SHELL").ok().as_deref()));
        let mut env = pane_env(id);
        #[cfg(unix)]
        if env.contains_key("RIDGE_SOCKET") {
            crate::agent::codex::configure_shell(interactive.then_some(&program), &mut env);
        }
        #[allow(clippy::needless_update)] // Windows has an extra field
        let options = Options {
            shell: Some(Shell::new(program, args)),
            working_directory: cwd
                .filter(|dir| dir.is_dir())
                .map(Path::to_path_buf)
                .or_else(std::env::home_dir),
            drain_on_exit: true,
            env,
            ..Options::default()
        };
        let pty = tty::new(&options, size.window_size(), 0)?;
        #[cfg(unix)]
        let (shell_pid, pty_file) = (pty.child().id(), Arc::new(pty.file().try_clone()?));
        #[cfg(unix)]
        proxy.sources.register(id, &pty_file);
        // Windows (stage 6) has no child handle here; 0 means "unknown".
        #[cfg(not(unix))]
        let shell_pid = 0;

        let output = Arc::new(std::sync::atomic::AtomicU64::new(0));
        let images = crate::images::Store::default();
        #[cfg(unix)]
        let pty = crate::agent::tap::TappedPty::new(pty, proxy.clone(), output.clone(),
            crate::images::Stream::new(size.window_size(), images.clone()))?;
        let event_loop = EventLoop::new(term.clone(), proxy, pty, options.drain_on_exit, false)?;
        let sender = event_loop.channel();
        // The I/O thread runs until the child exits or we send Shutdown.
        event_loop.spawn();

        Ok(Pane {
            size,
            id,
            term,
            sender,
            shell_pid,
            #[cfg(unix)]
            pty: pty_file,
            osc_title: None,
            output,
            images,
            progress: None,
            blocks: Default::default(),
            status: Default::default(),
            carried_name: None,
            last_interaction: None,
            memory_lookup: None,
            checkout: None,
        })
    }

    pub fn id(&self) -> PaneId {
        self.id
    }

    /// The process the pane started (normally the shell).
    pub fn shell_pid(&self) -> u32 {
        self.shell_pid
    }

    #[cfg(unix)]
    pub fn pty_fd(&self) -> std::os::fd::RawFd {
        use std::os::fd::AsRawFd;
        self.pty.as_raw_fd()
    }

    /// The program in the foreground and its folder, or `None` where the
    /// platform can't tell.
    pub fn foreground(&self) -> Option<crate::procinfo::ForegroundInfo> {
        #[cfg(unix)]
        return crate::procinfo::foreground(self.pty_fd());
        #[cfg(not(unix))]
        None
    }

    /// True when only the shell is running (nothing would be lost by
    /// closing). Unknown counts as true, so Ridge never asks needlessly.
    pub fn runs_only_shell(&self) -> bool {
        self.foreground().is_none_or(|fg| fg.pid as u32 == self.shell_pid)
    }

    /// Bytes read from the PTY so far.
    pub fn output_bytes(&self) -> u64 {
        self.output.load(std::sync::atomic::Ordering::Relaxed)
    }

    pub fn status(&self) -> &crate::agent::status::PaneStatus {
        &self.status
    }

    pub fn status_mut(&mut self) -> &mut crate::agent::status::PaneStatus {
        &mut self.status
    }

    /// Hold `name` while the tab moves to another window.
    pub fn carry_name(&mut self, name: Option<String>) {
        self.carried_name = name;
    }

    /// The name held for the move, handing it over.
    pub fn take_carried_name(&mut self) -> Option<String> {
        self.carried_name.take()
    }

    pub fn osc_title(&self) -> Option<&str> {
        self.osc_title.as_deref()
    }

    pub fn set_osc_title(&mut self, title: Option<String>) {
        self.osc_title = title;
    }

    /// The last `max_lines` lines of this pane's text, scrollback
    /// included. `None` while a full-screen program (vim, less) has the
    /// screen: that isn't the tab's history.
    pub fn text_dump(&self, max_lines: usize) -> Option<String> {
        use alacritty_terminal::grid::Dimensions;
        use alacritty_terminal::index::{Column, Line, Point};
        let term = self.term.lock();
        if term.mode().contains(alacritty_terminal::term::TermMode::ALT_SCREEN) {
            return None;
        }
        let grid = term.grid();
        let bottom = grid.screen_lines() as i32 - 1;
        let top = (bottom + 1 - max_lines as i32).max(-(grid.history_size() as i32));
        let text = term.bounds_to_string(Point::new(Line(top), Column(0)), Point::new(Line(bottom), Column(grid.columns() - 1)));
        // The screen below the last output is blank lines.
        Some(format!("{}\n", text.trim_end()))
    }

    /// Show `text` (a dump from an earlier pane) as this pane's history,
    /// dimmed, above whatever its own shell prints.
    pub fn show_restored(&self, text: &str) {
        let text = text.trim_end();
        if text.is_empty() {
            return;
        }
        // Text only: nothing in a saved file may act as a control code.
        let clean: String = text.chars().filter(|&c| c == '\n' || c == '\t' || !c.is_control()).collect();
        let bytes = format!("\x1b[2m{}\x1b[0m\r\n", clean.replace('\n', "\r\n"));
        let mut parser: alacritty_terminal::vte::ansi::Processor = alacritty_terminal::vte::ansi::Processor::new();
        parser.advance(&mut *self.term.lock(), bytes.as_bytes());
    }

    /// Send bytes to the child (keyboard input, paste, query replies).
    pub fn write(&self, bytes: impl Into<Cow<'static, [u8]>>) {
        let _ = self.sender.send(Msg::Input(bytes.into()));
    }

    /// Tell the program its tab gained or lost focus, if it asked to know.
    pub fn report_focus(&mut self, focused: bool) {
        let mode = *self.term.lock().mode();
        if let Some(bytes) = crate::input::keys::encode_focus(focused, mode) {
            // It repaints in answer: that isn't new work.
            self.status.on_focus_report(std::time::Instant::now());
            self.write(bytes);
        }
    }

    /// Resize the grid and tell the child (TIOCSWINSZ / SIGWINCH).
    pub fn resize(&mut self, size: GridSize) {
        if self.size == size { return; }
        self.size = size;
        // The program repaints for a new size (also when its tab moves to
        // a window of another size): that isn't an answer or new work.
        let changed = {
            let term = self.term.lock();
            (term.columns(), term.screen_lines()) != (usize::from(size.cols), usize::from(size.rows))
        };
        if changed {
            self.status.on_resize(std::time::Instant::now());
        }
        self.term.lock().resize(size);
        let _ = self.sender.send(Msg::Resize(size.window_size()));
    }

    pub fn term(&self) -> &Arc<FairMutex<Term<EventProxy>>> {
        &self.term
    }

    /// Begin a selection at a grid point (word for `Semantic`, whole lines
    /// for `Lines`).
    pub fn start_selection(&self, ty: SelectionType, point: Point, side: Side) {
        self.term.lock().selection = Some(Selection::new(ty, point, side));
    }

    /// Extend the current selection to `point`.
    pub fn update_selection(&self, point: Point, side: Side) {
        if let Some(selection) = self.term.lock().selection.as_mut() {
            selection.update(point, side);
        }
    }

    pub fn clear_selection(&self) {
        self.term.lock().selection = None;
    }

    pub fn selection_text(&self) -> Option<String> {
        self.term.lock().selection_to_string().filter(|s| !s.is_empty())
    }

    /// Scroll the view through scrollback; positive is up (into history).
    pub fn scroll(&self, delta_lines: i32) {
        self.term.lock().scroll_display(Scroll::Delta(delta_lines));
    }
}

impl Drop for Pane {
    fn drop(&mut self) {
        let _ = self.sender.send(Msg::Shutdown);
    }
}
