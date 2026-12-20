//! Events from the terminal threads to the main (winit) thread.

use std::sync::Arc;

use alacritty_terminal::event::Event;
use alacritty_terminal::vte::ansi::Rgb;

use crate::pane::PaneId;

/// Everything that wakes the main thread.
pub enum UserEvent {
    /// Completion of the single background release check shared by all windows.
    ReleaseChecked(Result<semver::Version, &'static str>),
    /// Something happened in one pane's terminal.
    Pane { id: PaneId, event: PaneEvent },
    /// macOS asked Ridge to quit (Cmd+Q, the Dock, logging out); it
    /// waits for [`crate::platform::macos::reply_to_quit`].
    QuitRequested,
    /// An item of the menu bar was chosen: run it in the front window.
    Menu(crate::input::shortcuts::Action),
    /// The user clicked a notification about this pane.
    NotificationClicked(PaneId),
}

/// The way back to a hook that is waiting for an answer. Dropping it
/// tells the hook there is none, and the agent's own prompt stands.
pub struct Reply(#[cfg(unix)] std::os::unix::net::UnixStream);

impl Reply {
    #[cfg(unix)]
    pub fn new(stream: std::os::unix::net::UnixStream) -> Reply {
        Reply(stream)
    }

    /// Give the answer. False if the hook has gone.
    pub fn send(self, word: &str) -> bool {
        #[cfg(unix)]
        {
            use std::io::Write;
            let mut stream = self.0;
            let _ = stream.set_write_timeout(Some(std::time::Duration::from_millis(500)));
            stream.write_all(format!("{word}\n").as_bytes()).is_ok()
        }
        #[cfg(not(unix))]
        {
            let _ = word;
            false
        }
    }
}

/// What a pane's terminal reports. The pane is named by the
/// [`UserEvent::Pane`] wrapper, so an event reaches its tab wherever that
/// tab lives now.
pub enum PaneEvent {
    Output(Box<crate::output::Delivery>),
    Progress(Option<crate::output::Progress>),
    CommandBlock(crate::output::Block),
    /// New terminal content is ready to draw.
    Wakeup,
    Title(String),
    ResetTitle,
    Bell,
    /// A desktop notification (OSC 9/99/777): an agent needs you. The text
    /// is what it said.
    Notify(String),
    /// Read-only terminal status. Cannot carry answers or grants.
    Program(crate::agent::program_status::Report),
    /// The agent's own hooks reported (see `agent::hooks`): what, and for
    /// which of its sessions.
    Hook(crate::agent::hooks::HookSignal, crate::agent::hooks::HookContext),
    /// The agent asks permission and its hook waits on `reply` for the
    /// answer: what it said, what "always" would cover, its session.
    /// A program in the pane named its tab, or took the name away.
    Name(Option<String>),
    /// A program in the pane asked for a new tab (`ridge tab new`).
    OpenTab(crate::agent::command::NewTab),
    HookAsk {
        message: String,
        /// Exact permission detail from this request. Missing means review in the tab.
        detail: Option<String>,
        always: Option<crate::agent::hooks::Lasting>,
        choices: Vec<crate::agent::hooks::Question>,
        context: crate::agent::hooks::HookContext,
        /// Only the list can answer it (`ridge ask`): never handed back.
        keep: bool,
        reply: Reply,
    },
    /// The agent said what it has used (context, cost, plan limits).
    HookUsage(Box<crate::agent::usage::Usage>, crate::agent::hooks::HookContext),
    #[cfg(unix)]
    Decisions(crate::agent::memory_peer::Peer, Option<String>, Reply),
    #[cfg(unix)]
    Awareness(crate::agent::memory_peer::Peer, crate::agent::awareness::Query, Reply),
    #[cfg(unix)]
    Codex(Box<crate::agent::codex::Report>, Option<Reply>),
    /// The agent's hooks said which tool it is about to use.
    HookTool(String),
    /// The child process exited (or the I/O thread shut down).
    ChildExit,
    /// Bytes the terminal wants written back to the child (e.g. replies to queries).
    PtyWrite(String),
    /// OSC 52: put text on the clipboard.
    ClipboardStore(String),
    /// OSC 4/10/11/12: a program asks for a colour (palette index, or 256
    /// foreground, 257 background, 258 cursor); the formatter builds the reply.
    ColorRequest(usize, Arc<dyn Fn(Rgb) -> String + Send + Sync>),
    /// OSC 52: read the clipboard; the formatter turns clipboard text into the reply.
    ClipboardLoad(Arc<dyn Fn(&str) -> String + Send + Sync>),
}

/// Where terminal events go: the winit event loop in the app, or a plain
/// channel in tests (a winit event loop can't be created off the main thread).
#[derive(Clone)]
enum Sink {
    Winit(winit::event_loop::EventLoopProxy<UserEvent>),
    Channel(std::sync::mpsc::Sender<UserEvent>),
}

/// Forwards `alacritty_terminal` events to the main thread as [`UserEvent`]s.
#[derive(Clone)]
pub struct EventProxy {
    sink: Sink,
    #[cfg(unix)]
    pub(crate) sources: crate::hook_server::PaneSources,
    /// Set by [`EventProxy::for_pane`]; events from a proxy without a pane
    /// are dropped.
    pane: Option<PaneId>,
}

impl EventProxy {
    pub fn new(proxy: winit::event_loop::EventLoopProxy<UserEvent>) -> EventProxy {
        EventProxy { sink: Sink::Winit(proxy), pane: None, #[cfg(unix)] sources: Default::default() }
    }

    pub fn channel() -> (EventProxy, std::sync::mpsc::Receiver<UserEvent>) {
        let (tx, rx) = std::sync::mpsc::channel();
        (EventProxy { sink: Sink::Channel(tx), pane: None, #[cfg(unix)] sources: Default::default() }, rx)
    }

    /// A proxy whose events are tagged with `id`.
    pub fn for_pane(&self, id: PaneId) -> EventProxy {
        EventProxy { pane: Some(id), ..self.clone() }
    }

    /// Send `event` for pane `id`, whatever pane this proxy is for.
    pub fn send_to(&self, id: PaneId, event: PaneEvent) {
        self.for_pane(id).send(event);
    }

    pub fn send(&self, event: PaneEvent) {
        let Some(id) = self.pane else { return };
        self.send_user(UserEvent::Pane { id, event });
    }

    pub(crate) fn send_user(&self, event: UserEvent) {
        // A closed receiver means the app is shutting down; nothing to do.
        match &self.sink {
            Sink::Winit(p) => {
                let _ = p.send_event(event);
            },
            Sink::Channel(tx) => {
                let _ = tx.send(event);
            },
        }
    }
}

impl alacritty_terminal::event::EventListener for EventProxy {
    fn send_event(&self, event: Event) {
        let mapped = match event {
            Event::Wakeup => PaneEvent::Wakeup,
            Event::Title(t) => PaneEvent::Title(t),
            Event::ResetTitle => PaneEvent::ResetTitle,
            Event::Bell => PaneEvent::Bell,
            Event::Exit | Event::ChildExit(_) => PaneEvent::ChildExit,
            Event::PtyWrite(s) => PaneEvent::PtyWrite(s),
            Event::ClipboardStore(_, text) => PaneEvent::ClipboardStore(text),
            Event::ClipboardLoad(_, f) => PaneEvent::ClipboardLoad(f),
            Event::ColorRequest(index, f) => PaneEvent::ColorRequest(index, f),
            // Not needed yet: text-area size queries, cursor blink changes
            // and mouse-cursor hints.
            Event::TextAreaSizeRequest(_)
            | Event::CursorBlinkingChange
            | Event::MouseCursorDirty => return,
        };
        self.send(mapped);
    }
}
