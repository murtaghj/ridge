//! The application: the windows, and routing events to them.

use crate::agent::board::{self, AgentRow, AwakeMode};
use crate::agent::claude_addon;
use crate::agent::sessions;
use crate::platform::macos_notify::notification_text;
use crate::platform::{PowerAssertion, set_dock_badge};
use crate::agent::persistence::{self, SaveTimer};
use crate::chrome::needs_you::{ListItem, with_plan};
use std::collections::HashMap;
use std::sync::OnceLock;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use cosmic_text::FontSystem;
use winit::application::ApplicationHandler;
use winit::dpi::{PhysicalPosition, PhysicalSize};
use winit::event::WindowEvent;
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoopProxy};
use winit::window::WindowId;

use crate::chrome::drag::drop_target;
use crate::chrome::strip::StripMetrics;
use crate::events::{EventProxy, UserEvent};
use crate::pane::{GridSize, PaneId};
use crate::render::glyphs::CellMetrics;
use crate::window::{AppCtx, FirstTab, TermWindow, WindowOutcome};

fn inbox_items(rows: &[AgentRow], ctx: &AppCtx) -> Vec<ListItem> {
    let mut items = crate::chrome::inbox::items(rows, &ctx.inbox);
    if let Some(ListItem::Nav(nav)) = items.first_mut() {
        nav.shared = ctx.checkouts.shared.clone();
    }
    items
}

// At 13.5 pt JetBrains Mono still rounds to the same Mac cell width
// at both 1x and 2x. Other platforms convert points at 96 dpi.
pub const DEFAULT_FONT_PT: f32 = if cfg!(target_os = "macos") { 13.5 } else { 13.0 };

/// Set at the top of `main`, for the launch-time log line.
pub static LAUNCHED_AT: OnceLock<Instant> = OnceLock::new();

/// Space between the window edge and the text, in logical pixels
/// (horizontal, vertical).
pub const PADDING: [f32; 2] = [20.0, 16.0];

/// How many cells fit in a window of `inner` physical pixels whose top
/// `top` logical px are taken by the tab strip.
pub fn grid_size(inner: PhysicalSize<u32>, m: &CellMetrics, scale: f32, top: f32) -> GridSize {
    let pad_x = (PADDING[0] * scale).round() as i64;
    let pad_y = (PADDING[1] * scale).round() as i64;
    let top = (top * scale).round() as i64;
    let usable_w = (inner.width as i64 - 2 * pad_x).max(0) as f32;
    let usable_h = (inner.height as i64 - top - 2 * pad_y).max(0) as f32;
    GridSize {
        cols: ((usable_w / m.width).floor() as u16).max(2),
        rows: ((usable_h / m.height).floor() as u16).max(1),
        cell_w: m.width as u16,
        cell_h: m.height as u16,
    }
}

/// Where the first cell is drawn, in physical pixels (below the strip).
pub fn origin(scale: f32) -> [f32; 2] {
    [(PADDING[0] * scale).round(), ((StripMetrics::HEIGHT + PADDING[1]) * scale).round()]
}

/// The window holding pane `id`, given each window and its panes. `None`
/// for a pane that has closed (its last events can arrive after).
pub fn route<P>(windows: impl IntoIterator<Item = (WindowId, P)>, id: PaneId) -> Option<WindowId>
where
    P: IntoIterator<Item = PaneId>,
{
    windows.into_iter().find_map(|(w, panes)| panes.into_iter().any(|p| p == id).then_some(w))
}

pub struct App {
    ctx: AppCtx,
    windows: HashMap<WindowId, TermWindow>,
    /// Most recently focused first; drops prefer the window on top.
    focus_order: Vec<WindowId>,
    /// A tab drag whose torn-off window follows the pointer.
    drag: Option<DragSession>,
    /// macOS is waiting to hear whether to quit; this window is asking.
    quit_asker: Option<WindowId>,
    /// Keep-awake: while agents work, or pinned on by the strip's button.
    awake_mode: AwakeMode,
    power: PowerAssertion,
    /// When an agent was last seen working, for the keep-awake grace period.
    last_working: Option<Instant>,
    /// The count last put on the Dock icon.
    badge: usize,
    /// The add-on offer has been considered this run (shown or not).
    addon_offer_done: bool,
    /// Last time's agent sessions, and what the sessions file holds.
    profile: crate::agent::profile::Profile,
    sessions: sessions::Keeper,
    restore_offered: bool,
    /// Output seen per tab when its text was last kept, and when that was.
    scroll_seen: HashMap<crate::pane::PaneId, u64>,
    scroll_timer: SaveTimer,
    session_timer: SaveTimer,
    history_timer: SaveTimer,
    history_pending: Option<sessions::HistoryEntry>,
    /// No writes when the original session could not be protected.
    storage_blocked: bool,
    storage_notices: std::collections::VecDeque<(&'static str, &'static str, bool)>,
    /// Snapshots of earlier runs, newest first, and the one being shown.
    history: Vec<sessions::HistoryEntry>,
    history_at: usize,
    /// Cached while Needs You is open, invalidated by status-line updates.
    #[cfg(unix)]
    local_budget: crate::agent::budget::Snapshot,
    /// Where agents' hooks report; kept so the socket lives as long as Ridge.
    #[cfg(unix)]
    _hooks: Option<crate::hook_server::HookServer>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct DragSession {
    /// The window the drag started in (it gets the pointer events).
    source: WindowId,
    /// The new window holding the dragged tab.
    moving: WindowId,
    /// The dragged tab: other tabs can open in `moving` meanwhile.
    pane: PaneId,
}

/// Keyboard input, as opposed to pointer and window events.
fn is_keyboard(event: &WindowEvent) -> bool {
    matches!(event, WindowEvent::KeyboardInput { .. } | WindowEvent::Ime(_) | WindowEvent::ModifiersChanged(_))
}

fn left_release(event: &WindowEvent) -> bool {
    matches!(event, WindowEvent::MouseInput {
        state: winit::event::ElementState::Released, button: winit::event::MouseButton::Left, ..
    })
}

/// The follower can become key, but the source still owns the drag.
/// Route Escape and the end of the gesture back there.
fn input_window(drag: Option<DragSession>, id: WindowId, drag_input: bool) -> WindowId {
    match drag {
        Some(d) if drag_input && d.moving == id => d.source,
        _ => id,
    }
}

/// The drag session after window `closed` closes, and the source window
/// whose drag must be reset (its torn-off tab is gone).
fn session_after_close(drag: Option<DragSession>, closed: WindowId) -> (Option<DragSession>, Option<WindowId>) {
    match drag {
        Some(d) if d.moving == closed => (None, Some(d.source)),
        Some(d) if d.source == closed => (None, None),
        other => (other, None),
    }
}

#[derive(Debug, PartialEq)]
enum QuitPlan {
    /// Nothing is running: quit.
    Now,
    /// Ask in `window`, naming every running program.
    Ask { window: WindowId, programs: Vec<String> },
}

/// What quitting does, given each window's running programs and the
/// windows front to back.
fn quit_plan(windows: &[(WindowId, Vec<String>)], front_to_back: &[WindowId]) -> QuitPlan {
    let ordered = front_to_back.iter().filter_map(|id| windows.iter().find(|(w, _)| w == id));
    let rest = windows.iter().filter(|(w, _)| !front_to_back.contains(w));
    let mut order = ordered.chain(rest).peekable();
    let Some(&&(front, _)) = order.peek() else { return QuitPlan::Now };
    let programs: Vec<String> = order.flat_map(|(_, p)| p.iter().cloned()).collect();
    if programs.is_empty() { QuitPlan::Now } else { QuitPlan::Ask { window: front, programs } }
}

/// Answer macOS's pending quit request (other platforms have none).
fn reply_to_quit(quit: bool) {
    #[cfg(target_os = "macos")]
    crate::platform::macos::reply_to_quit(quit);
    #[cfg(not(target_os = "macos"))]
    let _ = quit;
}

impl App {
    /// `fonts` is the thread started by [`crate::render::glyphs::load_fonts`]
    /// at the top of `main`.
    pub fn new(proxy: EventLoopProxy<UserEvent>, fonts: JoinHandle<FontSystem>, launch: crate::agent::profile::Launch, shell_tabs_in: Option<std::path::PathBuf>) -> App {
        let events = EventProxy::new(proxy);
        // Listen for agents' hooks before any pane starts, so every pane
        // is told where to report.
        #[cfg(unix)]
        let hooks = match crate::hook_server::HookServer::start_default(events.clone()) {
            Ok(mut server) => {
                server.enable_codex();
                crate::hook_server::announce(server.path());
                Some(server)
            },
            Err(err) => {
                log::warn!("agent hooks unavailable: {err}");
                None
            },
        };
        // What was open last time joins the history before anything can
        // replace it, so "Not now" loses nothing.
        let home = std::env::home_dir();
        let crate::agent::profile::Launch { profile, inbox, startup, history, offer } = launch;
        let mut storage_notice = None;
        let mut storage_blocked = profile.private();
        let last_time = match startup {
            Ok(loaded) => {
                if let Some(backup) = loaded.backup {
                    log::warn!("saved a damaged session in {}", backup.display());
                    storage_notice = Some(("Couldn’t read the last session", "Ridge saved a recovery folder in\n~/.config/ridge with the original files.", !history.is_empty()));
                }
                loaded.snapshot
            },
            Err(err) => {
                log::warn!("couldn't protect the last session: {err}");
                storage_blocked = true;
                storage_notice = Some(("Session saving paused", "Couldn’t read the previous session.\nCheck ~/.config/ridge and restart Ridge.", !history.is_empty()));
                sessions::Snapshot::default()
            },
        };
        let history_pending = last_time.worth_offering().then(|| sessions::HistoryEntry {
            saved_at: std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs()),
            snapshot: last_time.clone(),
        });
        // Reopening is offered only when the last run ended badly (and
        // that isn't just another Ridge, still running). Otherwise last
        // time's windows wait in the history, a shortcut away.
        let offer = offer && (!profile.local() || !crate::hook_server::another_ridge_is_running());
        let mut keeper = sessions::Keeper::new(last_time);
        if !profile.local() { keeper.require_initial_save(); }
        if !offer {
            keeper.answer();
        }
        if profile.local() && let Some(home) = home.as_deref()
            && let Err(err) = sessions::mark_running(home) {
                log::warn!("couldn't note that Ridge is running: {err}");
            }
        let mut ctx = AppCtx::new(events, fonts, inbox);
        ctx.shell_tabs_in = shell_tabs_in;
        if !profile.private() && std::env::var("RIDGE_UPDATE_CHECKS").as_deref() != Ok("0") {
            ctx.updates = crate::updates::Updates::open(home.as_deref());
        }
        ctx.inbox_sessions.refresh(&history);
        App {
            ctx,
            profile,
            windows: HashMap::new(),
            focus_order: Vec::new(),
            drag: None,
            quit_asker: None,
            awake_mode: AwakeMode::Auto,
            power: Default::default(),
            last_working: None,
            badge: 0,
            addon_offer_done: false,
            sessions: keeper,
            history,
            history_at: 0,
            #[cfg(unix)]
            local_budget: Default::default(),
            restore_offered: !offer,
            scroll_seen: HashMap::new(),
            scroll_timer: SaveTimer::default(),
            session_timer: SaveTimer::default(),
            history_pending,
            history_timer: SaveTimer::default(),
            storage_blocked,
            storage_notices: storage_notice.into_iter().collect(),
            #[cfg(unix)]
            _hooks: hooks,
        }
    }

    fn open_window(
        &mut self,
        event_loop: &ActiveEventLoop,
        first: FirstTab,
        at: Option<PhysicalPosition<i32>>,
    ) -> Option<WindowId> {
        let opened = match TermWindow::open(event_loop, &mut self.ctx, first, at) {
            Ok(window) => {
                let id = window.id();
                self.windows.insert(id, window);
                self.focus_order.insert(0, id);
                Some(id)
            },
            Err(err) => {
                log::error!("{err}");
                None
            },
        };
        if self.windows.is_empty() {
            event_loop.exit();
        }
        opened
    }

    fn close_window(&mut self, event_loop: &ActiveEventLoop, id: WindowId) {
        // The last window closing is Ridge quitting.
        if self.windows.len() == 1 {
            self.quitting();
        }
        self.windows.remove(&id);
        self.focus_order.retain(|&w| w != id);
        let (drag, reset) = session_after_close(self.drag, id);
        self.drag = drag;
        if let Some(source) = reset.and_then(|s| self.windows.get_mut(&s)) {
            source.drag_lost();
        }
        if self.quit_asker == Some(id) {
            // Closed without an answer: ask again over what is left.
            self.quit_asker = None;
            self.request_quit();
        } else if self.windows.is_empty() {
            event_loop.exit();
        }
    }

    /// macOS asked to quit: quit if nothing is running, else ask once,
    /// in the front window, naming every running program.
    fn request_quit(&mut self) {
        let running: Vec<_> = self.windows.iter().map(|(id, w)| (*id, w.running_programs(&self.ctx))).collect();
        match quit_plan(&running, &self.focus_order) {
            QuitPlan::Now => {
                self.quitting();
                reply_to_quit(true);
            },
            QuitPlan::Ask { window, programs } => {
                if let Some(w) = self.windows.get_mut(&window) {
                    w.ask_quit(programs);
                    w.focus();
                    self.quit_asker = Some(window);
                }
            },
        }
    }

    /// Close `id` if dragging its last tab away left it empty.
    fn close_if_empty(&mut self, event_loop: &ActiveEventLoop, id: WindowId) {
        if self.windows.get(&id).is_some_and(TermWindow::is_empty) {
            self.close_window(event_loop, id);
        }
    }

    /// The preview and the final drop use the same window order and slot.
    fn dock_slot(&self, moving: WindowId, global: PhysicalPosition<f64>) -> Option<(WindowId, usize)> {
        let strips: Vec<_> = self
            .focus_order
            .iter()
            .filter(|&&id| id != moving)
            .filter_map(|id| self.windows.get(id))
            .filter_map(TermWindow::strip_geometry)
            .collect();
        let (target, x) = drop_target(global, &strips)?;
        Some((target, self.windows.get(&target)?.drop_index_at(x)))
    }

    fn preview_drop(&mut self) {
        let preview = self.windows.iter().find_map(|(&id, window)| {
            let global = window.detached_pointer()?;
            let moving = self.drag.map_or(id, |d| d.moving);
            let (target, index) = self.dock_slot(moving, global)?;
            Some((moving, target, index))
        });
        for (&id, window) in &mut self.windows {
            let slot = preview.and_then(|(_, target, index)| (target == id).then_some(index));
            window.preview_drop(slot, preview.is_some_and(|(moving, _, _)| moving == id));
        }
    }

    /// A dragged tab was released at `global`: merge the moving window's
    /// tab into the top-most other window whose strip is there.
    /// `pane`: the dragged tab (`None`: the window's only tab, moving itself).
    fn drop_dragged(
        &mut self,
        event_loop: &ActiveEventLoop,
        moving: WindowId,
        pane: Option<PaneId>,
        global: PhysicalPosition<f64>,
    ) {
        let Some((target, index)) = self.dock_slot(moving, global) else { return };
        let Some(window) = self.windows.get_mut(&moving) else { return };
        let taken = match pane {
            Some(id) => window.take_pane(id, &self.ctx),
            None => window.take_only_tab(&self.ctx),
        };
        let Some(pane) = taken else { return };
        if let Some(window) = self.windows.get_mut(&target) {
            window.insert_tab(index, pane, &self.ctx);
            window.focus();
        }
        self.close_if_empty(event_loop, moving);
    }

    /// Every pane's agent state, windows in the order they were last used.
    fn agent_rows(&self) -> Vec<AgentRow> {
        let now = Instant::now();
        let mut ids: Vec<WindowId> = self.focus_order.iter().copied().filter(|w| self.windows.contains_key(w)).collect();
        ids.extend(self.windows.keys().filter(|w| !self.focus_order.contains(w)));
        board::rebuild(ids.iter().filter_map(|w| self.windows.get(w)).map(|w| w.agent_rows(now)))
    }

    /// Bring `pane`'s window forward with its tab selected.
    fn jump_to(&mut self, pane: PaneId) {
        let Some(wid) = route(self.windows.iter().map(|(w, win)| (*w, win.pane_ids())), pane) else { return };
        if let Some(window) = self.windows.get_mut(&wid) {
            window.jump_to_pane(pane, &self.ctx);
            window.focus();
        }
    }

    /// The first time Claude Code is seen this run, offer its add-on in
    /// the window it's running in (unless installed or declined before).
    fn offer_claude_addon(&mut self) {
        if self.addon_offer_done {
            return;
        }
        let now = Instant::now();
        let seen_in = self
            .windows
            .iter()
            .find(|(_, w)| w.statuses(now).iter().any(|(_, _, agent)| agent.as_deref() == Some("claude")))
            .map(|(id, _)| *id);
        let Some(wid) = seen_in else { return };
        if !std::env::home_dir().is_some_and(|home| claude_addon::should_offer(&home)) {
            self.addon_offer_done = true;
            return;
        }
        // If another card is up, try again next turn.
        let update = std::env::home_dir().is_some_and(|home| claude_addon::outdated_in_file(&claude_addon::user_settings_path(&home)));
        if self.windows.get_mut(&wid).is_some_and(|w| w.offer_claude_addon(update)) {
            self.addon_offer_done = true;
        }
    }

    /// Consider only reports still attached to an open Claude pane.
    fn plan_text(&mut self) -> Option<crate::agent::usage::PlanView> {
        use crate::agent::usage;
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
        let reports = || self.windows.values().flat_map(TermWindow::claude_usages);
        let has_budget = |u: &usage::Usage| u.spend_limit.is_some_and(|b| b.resets_at > now);
        let claude = reports().filter(|(_, u)| usage::has_limits(u) || has_budget(u))
            .max_by_key(|(when, u)| (has_budget(u), *when)).map(|(_, u)| u);
        let sessions: Vec<_> = reports().map(|(_, u)| u.clone()).collect();
        let codex = usage::shared_limits(self.windows.values().flat_map(TermWindow::codex_usages));
        #[cfg(unix)]
        let local = self.local_budget.get(&self.ctx.home, &sessions);
        #[cfg(not(unix))]
        let local = None;
        usage::account_view_with_budget(claude, codex, &sessions, local, now)
    }

    /// A menu item: the front window runs it. With no window left, the
    /// ones that open something still do.
    fn menu_action(&mut self, event_loop: &ActiveEventLoop, action: crate::input::shortcuts::Action) {
        use crate::input::shortcuts::Action;
        if action == Action::TakeBackApprovals {
            // Every window's, card or no card.
            for window in self.windows.values_mut() {
                window.take_back_all();
            }
            return;
        }
        let front = self.focus_order.iter().copied().find(|id| self.windows.contains_key(id));
        let Some(wid) = front.or_else(|| self.windows.keys().next().copied()) else {
            if matches!(action, Action::NewWindow | Action::NewTab | Action::NewAgent(_) | Action::CheckUpdates) {
                let opened = self.open_window(event_loop, FirstTab::Spawn(None), None);
                if action == Action::CheckUpdates && let Some(window) = opened.and_then(|id| self.windows.get_mut(&id)) {
                    window.menu_action(action, &mut self.ctx);
                }
                if let (Action::NewAgent(provider), Some(window)) = (action, opened.and_then(|id| self.windows.get(&id))) {
                    window.start_first_agent(provider);
                }
            }
            return;
        };
        let Some(window) = self.windows.get_mut(&wid) else { return };
        let outcome = window.menu_action(action, &mut self.ctx);
        self.apply(event_loop, wid, outcome);
    }

    /// Bring `snapshot` back. Its front window's tabs go into `from` when
    /// that is still a fresh window; every other window gets its own.
    fn restore_snapshot(&mut self, event_loop: &ActiveEventLoop, from: WindowId, snapshot: &sessions::Snapshot, with_text: bool) {
        let mut reuse = self.windows.get(&from).is_some_and(TermWindow::is_fresh);
        for snap in &snapshot.windows {
            let texts: Vec<Option<String>> = snap
                .tabs
                .iter()
                .map(|t| t.id.filter(|_| with_text).and_then(|id| self.profile.load_text(&self.ctx.home, id)))
                .collect();
            let target = if std::mem::take(&mut reuse) { Some(from) } else { self.open_window(event_loop, FirstTab::Spawn(None), None) };
            if let Some(window) = target.and_then(|id| self.windows.get_mut(&id)) {
                window.restore(snap, &texts, &mut self.ctx);
            }
        }
        if let Some(window) = self.windows.get_mut(&from) {
            window.focus();
        }
    }

    /// Show the earlier snapshot at `history_at` in window `from`.
    fn show_history(&mut self, from: WindowId) {
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
        let Some(entry) = self.history.get(self.history_at) else {
            log::info!("no earlier snapshots yet");
            return;
        };
        let (heading, body) = sessions::history_offer_text(entry, now, self.history_at, self.history.len());
        if let Some(window) = self.windows.get_mut(&from) {
            window.offer_history(heading, body);
        }
    }

    /// Offer last time's sessions once, and keep the sessions file in step
    /// with the tabs.
    fn keep_sessions(&mut self, quitting: bool) {
        if let Some(&(heading, body, history)) = self.storage_notices.front() {
            let front = self.focus_order.first().copied().or_else(|| self.windows.keys().next().copied());
            if front.and_then(|id| self.windows.get_mut(&id)).is_some_and(|w| w.session_notice(heading, body, history)) {
                self.storage_notices.pop_front();
            }
        }
        if self.storage_blocked { return; }
        if !self.restore_offered && self.sessions.awaiting_answer() {
            let (heading, body) = sessions::offer_text(self.sessions.pending());
            // In the frontmost window; if a card is up, try again next turn.
            let front = self.focus_order.first().copied().or_else(|| self.windows.keys().next().copied());
            if front.and_then(|id| self.windows.get_mut(&id)).is_some_and(|w| w.offer_restore(heading, body)) {
                self.restore_offered = true;
            }
        }
        if let Some(entry) = &self.history_pending {
            if !quitting && !self.history_timer.due(Instant::now()) { return; }
            match self.profile.remember(&self.ctx.home, entry, &mut self.history) {
                Ok(backup) => {
                    self.ctx.inbox_sessions.refresh(&self.history);
                    self.history_pending = None;
                    self.history_timer = SaveTimer::default();
                    if backup.is_some() {
                        self.storage_notices.push_back(("Damaged history saved", "The original is in a recovery folder\nin ~/.config/ridge.", true));
                    }
                }
                Err(err) => {
                    if !self.history_timer.retrying() {
                        log::warn!("couldn't keep the snapshot history: {err}");
                        self.storage_notices.push_back(("Session saving delayed", "Ridge will retry saving earlier tabs.\nCheck free space and storage permissions.", !self.history.is_empty()));
                    }
                    self.history_timer.failed(Instant::now());
                    if !self.profile.local() || (!quitting && !self.history_timer.persistently_failing()) { return; }
                    match persistence::preserve_previous(&self.ctx.home) {
                        Ok(path) => {
                            log::warn!("previous session protected in {}", path.display());
                            self.history_pending = None;
                            self.history_timer = SaveTimer::default();
                            self.storage_notices.push_back(("Earlier tabs saved separately", "History is unavailable. The previous session is\nin a recovery folder in ~/.config/ridge.", !self.history.is_empty()));
                        }
                        Err(err) => {
                            log::warn!("couldn't preserve earlier tabs: {err}");
                            return;
                        }
                    }
                }
            }
        }
        // A window being dragged changes every moment: once a second is plenty.
        if !self.session_timer.due(Instant::now()) {
            return;
        }
        let windows = self.focus_order.iter().filter_map(|id| self.windows.get(id)).map(TermWindow::snapshot).collect();
        let current = sessions::Snapshot { windows };
        if !quitting && !self.profile.local() && !self.session_timer.retrying()
            && self.sessions.only_presentation_changed(&current) {
            return;
        }
        if let Some(to_write) = self.sessions.to_save(current, !self.windows.is_empty()) {
            // In an encrypted profile the snapshot and its changed text
            // become visible together, even when pane IDs are reused.
            let text: Vec<_> = if self.profile.local() { vec![] } else {
                self.windows.values().flat_map(|w| w.changed_text(&self.scroll_seen)).collect()
            };
            match self.profile.save(&self.ctx.home, to_write, &text) {
                Ok(()) => {
                    self.scroll_seen.extend(text.into_iter().map(|(id,n,_)|(id,n)));
                    self.sessions.saved();
                    self.session_timer.written(Instant::now(), Duration::from_secs(1));
                },
                Err(err) => {
                    self.session_timer.failed(Instant::now());
                    if self.sessions.failed(&err.to_string()) {
                        log::warn!("couldn't save the open sessions: {err}");
                        self.storage_notices.push_back(("Session saving delayed", "Ridge will retry automatically.\nCheck free space and storage permissions.", false));
                    }
                }
            }
        } else if self.session_timer.retrying() {
            // The user may have returned to the snapshot already on disk.
            self.session_timer = SaveTimer::default();
        }
    }

    /// Keep the latest data before marking the run clean.
    fn quitting(&mut self) {
        self.ctx.inbox.flush(true);
        self.keep_scrollback(true);
        if !self.storage_blocked && self.history_pending.is_none() && !self.session_timer.retrying() && !self.scroll_timer.retrying()
            && (!self.profile.local() || !crate::hook_server::another_ridge_is_running()) {
            self.profile.clean(&self.ctx.home);
        }
    }

    fn keep_scrollback(&mut self, now: bool) {
        const EVERY: Duration = Duration::from_secs(10);
        // Last time's text is still wanted until the offer is answered.
        if self.storage_blocked || self.sessions.awaiting_answer() || self.windows.is_empty() {
            return;
        }
        if now {
            // Quitting: the snapshot as it is this moment, too.
            self.session_timer = SaveTimer::default();
            self.keep_sessions(true);
        }
        // Keep scrollback for the last good snapshot if its replacement failed.
        if self.history_pending.is_some() || self.session_timer.retrying() {
            self.scroll_timer = SaveTimer::default();
            return;
        }
        if !now && !self.scroll_timer.due(Instant::now()) {
            return;
        }
        let mut changed = Vec::new();
        for window in self.windows.values() {
            changed.extend(window.changed_text(&self.scroll_seen));
        }
        if changed.is_empty() && !self.scroll_timer.retrying() {
            return;
        }
        let open: Vec<u64> = self.windows.values().flat_map(TermWindow::pane_ids).map(|id| id.0).collect();
        if let Err(err) = self.profile.write_text(&self.ctx.home, &mut self.scroll_seen, changed, &open) {
            if !self.scroll_timer.retrying() {
                log::warn!("couldn't keep a tab's text: {err}");
                self.storage_notices.push_back(("Scrollback saving delayed", "Ridge will retry automatically.\nCheck free space and storage permissions.", false));
            }
            self.scroll_timer.failed(Instant::now());
            return;
        }
        self.scroll_timer.written(Instant::now(), EVERY);
        self.scroll_seen.retain(|id, _| open.contains(&id.0));
    }

    /// Push the app-wide numbers to every strip and refresh open lists.
    fn sync_board(&mut self) {
        self.keep_sessions(false);
        self.keep_scrollback(false);
        self.offer_claude_addon();
        let sharing_changed = self.ctx.checkouts.refresh(self.windows.values().flat_map(TermWindow::agent_checkouts));
        let rows = self.agent_rows();
        self.ctx.outputs.retain(|id, _| self.windows.values().any(|w| w.contains(*id)));
        self.ctx.last_look.retain_current(&rows);
        self.ctx.inbox.sync(&rows);
        let waiting = self.ctx.inbox.waiting_count(&rows);
        let now = Instant::now();
        if board::any_working(&rows) {
            self.last_working = Some(now);
        }
        // Still "working" for a while after the output stops.
        let working = board::keep_awake_lingers(self.last_working.map(|t| now.saturating_duration_since(t)));
        let awake = board::awake_icon(self.awake_mode, working);
        // Both are idempotent, but the badge is an AppKit call: only on change.
        self.power.set(board::keep_awake_wanted(self.awake_mode, working));
        if waiting != self.badge {
            self.badge = waiting;
            set_dock_badge(waiting);
        }
        let any_open = self.windows.values().any(TermWindow::needs_you_open);
        let plan = if any_open {
            self.ctx.inbox_sessions.sync(&rows, self.windows.values().flat_map(TermWindow::pane_ids));
            self.plan_text()
        } else { None };
        let mut items = None;
        for window in self.windows.values_mut() {
            window.keep_buttons_placed();
            window.set_board(waiting, awake);
            if sharing_changed { window.refresh_checkouts(); }
            if window.needs_you_changed(&rows, &plan, &self.ctx) {
                let list = items.get_or_insert_with(|| with_plan(inbox_items(&rows, &self.ctx), plan.clone()));
                window.update_needs_you(list.clone(), &self.ctx.inbox, &self.ctx.inbox_sessions);
            }
        }
    }

    fn apply(&mut self, event_loop: &ActiveEventLoop, from: WindowId, outcome: WindowOutcome) {
        match outcome {
            WindowOutcome::Nothing => {},
            WindowOutcome::Close => self.close_window(event_loop, from),
            WindowOutcome::NewWindow { cwd } => {
                self.open_window(event_loop, FirstTab::Spawn(cwd), None);
            },
            WindowOutcome::TearOff { pane, at, follow } => {
                let dragged = pane.id();
                let opened = self.open_window(event_loop, FirstTab::Move(pane), at);
                if let (true, Some(moving)) = (follow, opened) {
                    self.drag = Some(DragSession { source: from, moving, pane: dragged });
                }
                self.close_if_empty(event_loop, from);
            },
            WindowOutcome::MoveTab { pane, to, index } => match self.windows.get_mut(&to) {
                Some(window) => window.insert_tab(index, pane, &self.ctx),
                None => {
                    self.open_window(event_loop, FirstTab::Move(pane), None);
                },
            },
            WindowOutcome::MoveDragged { to } => {
                if let Some(window) = self.drag.and_then(|d| self.windows.get_mut(&d.moving)) {
                    window.move_dragged(to);
                }
            },
            WindowOutcome::DropDragged { global } => {
                // A single-tab window moves itself, with no session.
                let (moving, pane) = self.drag.take().map_or((from, None), |d| (d.moving, Some(d.pane)));
                self.drop_dragged(event_loop, moving, pane, global);
            },
            WindowOutcome::OpenNeedsYou => {
                self.ctx.inbox.refresh();
                #[cfg(unix)]
                { self.local_budget = Default::default(); }
                let items = with_plan(inbox_items(&self.agent_rows(), &self.ctx), self.plan_text());
                if let Some(window) = self.windows.get_mut(&from) {
                    window.open_needs_you(items, &self.ctx.last_look);
                }
            },
            WindowOutcome::FilterNeedsYou(changes) => {
                let items = with_plan(inbox_items(&self.agent_rows(), &self.ctx), self.plan_text());
                if let Some(window) = self.windows.get_mut(&from) {
                    window.filter_needs_you(changes, items, &self.ctx.inbox, &self.ctx.inbox_sessions);
                }
            },
            WindowOutcome::Followup { pane, ticket, text } => {
                let sent = self.windows.values_mut().any(|win| win.followup(pane,ticket,&text));
                if !sent && let Some(d) = self.ctx.inbox.deliveries.get_mut(&ticket) { d.result = Some(false); }
            }
            WindowOutcome::JumpNext => {
                let current = self.windows.get(&from).and_then(TermWindow::active_pane);
                if let Some(pane) = board::next_jump(&self.agent_rows(), current) {
                    self.jump_to(pane);
                }
            },
            WindowOutcome::JumpTo(pane) => self.jump_to(pane),
            WindowOutcome::InstallClaudeAddon => {
                let result = match std::env::home_dir() {
                    Some(home) => claude_addon::install_file(&claude_addon::user_settings_path(&home)).and_then(|()| claude_addon::record_version(&home)),
                    None => Err("Can't find your home folder.".to_string()),
                };
                match &result {
                    Ok(()) => log::info!("Claude Code add-on installed"),
                    Err(why) => log::warn!("Claude Code add-on not installed: {why}"),
                }
                if let Some(window) = self.windows.get_mut(&from) {
                    window.show_addon_result(result);
                }
            },
            WindowOutcome::RestoreSessions => {
                let snapshot = self.sessions.answer();
                self.restore_snapshot(event_loop, from, &snapshot, true);
            },
            WindowOutcome::OpenHistory => {
                let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
                let items = crate::chrome::history_list::items(&self.history, now, sessions::local_offset());
                if let Some(window) = self.windows.get_mut(&from) {
                    window.open_history(items);
                }
            },
            WindowOutcome::HistoryPick(pick) => {
                use crate::chrome::history_list::Pick;
                match pick {
                    Pick::Run(run) => {
                        if let Some(entry) = self.history.get(run).cloned() {
                            // Its tabs' text is long gone (and their ids reused).
                            self.restore_snapshot(event_loop, from, &entry.snapshot, false);
                        }
                    },
                    Pick::Tab { run, window, tab } => {
                        // One tab alone, into the window the table was in.
                        let saved = self.history.get(run).and_then(|e| e.snapshot.windows.get(window)).and_then(|w| w.tabs.get(tab)).cloned();
                        if let (Some(saved), Some(target)) = (saved, self.windows.get_mut(&from)) {
                            let alone = sessions::WindowSnap { tabs: vec![saved], active: 0, ..Default::default() };
                            target.restore(&alone, &[None], &mut self.ctx);
                        }
                    },
                }
            },
            WindowOutcome::HistoryOlder => {
                self.history_at = (self.history_at + 1) % self.history.len().max(1);
                self.show_history(from);
            },
            WindowOutcome::HistoryReopen => {
                if let Some(entry) = self.history.get(self.history_at).cloned() {
                    // Its tabs' text is long gone (and their ids reused).
                    self.restore_snapshot(event_loop, from, &entry.snapshot, false);
                }
            },
            WindowOutcome::DeclineRestore => {
                self.sessions.answer();
            },
            WindowOutcome::DeclineClaudeAddon => {
                if let Some(Err(why)) = std::env::home_dir().map(|home| claude_addon::decline(&home)) {
                    log::warn!("couldn't remember the declined add-on offer: {why}");
                }
            },
            WindowOutcome::Answer(submission) => {
                // The pane may be in any window.
                for window in self.windows.values_mut() {
                    if window.answer(&submission) {
                        break;
                    }
                }
            },
            WindowOutcome::TakeBack { pane, rule } => {
                for window in self.windows.values_mut() {
                    if window.take_back(pane, &rule) {
                        break;
                    }
                }
            },
            WindowOutcome::TakeBackAll => {
                for window in self.windows.values_mut() {
                    window.take_back_all();
                }
            },
            WindowOutcome::ToggleKeepAwake => {
                self.awake_mode = match self.awake_mode {
                    AwakeMode::Auto => AwakeMode::Pinned,
                    AwakeMode::Pinned => AwakeMode::Auto,
                };
            },
            WindowOutcome::Notify { pane, title, body } => {
                let (title, body) = if self.profile.local() {
                    notification_text(&title, Some(&body))
                } else {
                    notification_text("Ridge", None)
                };
                log::info!("needs you: {title}");
                crate::platform::macos_notify::post(pane, &title, &body);
            },
            WindowOutcome::Quit => {
                self.quitting();
                self.quit_asker = None;
                reply_to_quit(true);
            },
            WindowOutcome::QuitCancelled => {
                self.quit_asker = None;
                reply_to_quit(false);
            },
            WindowOutcome::ReturnDragged { index } => {
                let Some(drag) = self.drag.take() else { return };
                let pane = self.windows.get_mut(&drag.moving).and_then(|w| w.take_pane(drag.pane, &self.ctx));
                if let (Some(pane), Some(source)) = (pane, self.windows.get_mut(&drag.source)) {
                    source.insert_tab(index, pane, &self.ctx);
                }
                self.close_if_empty(event_loop, drag.moving);
            },
        }
    }
}

impl ApplicationHandler<UserEvent> for App {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.windows.is_empty() {
            self.open_window(event_loop, FirstTab::Spawn(None), None);
        }
        // After winit's own launch, which puts up a bare default menu.
        #[cfg(target_os = "macos")]
        crate::platform::macos::install_menu();
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, id: WindowId, event: WindowEvent) {
        if let WindowEvent::Focused(true) = event {
            self.focus_order.retain(|&w| w != id);
            self.focus_order.insert(0, id);
        }
        let id = input_window(self.drag, id, is_keyboard(&event) || left_release(&event));
        #[cfg(target_os = "macos")]
        if left_release(&event)
            && let Some(outcome) = self.windows.get_mut(&id).and_then(|w| w.final_drag_motion(&self.ctx)) {
                self.apply(event_loop, id, outcome);
            }
        let Some(window) = self.windows.get_mut(&id) else { return };
        let outcome = window.handle(event, &mut self.ctx);
        self.apply(event_loop, id, outcome);
    }

    fn user_event(&mut self, event_loop: &ActiveEventLoop, event: UserEvent) {
        let (id, event) = match event {
            UserEvent::ReleaseChecked(result) => {
                self.ctx.updates.finish(result);
                for window in self.windows.values() { window.refresh_updates(); }
                return;
            }
            UserEvent::Pane { id, event } => {
                #[cfg(unix)]
                if matches!(event, crate::events::PaneEvent::HookUsage(..)) {
                    self.local_budget = Default::default();
                }
                (id, event)
            },
            UserEvent::QuitRequested => return self.request_quit(),
            UserEvent::NotificationClicked(pane) => return self.jump_to(pane),
            UserEvent::Menu(action) => return self.menu_action(event_loop, action),
        };
        let Some(wid) = route(self.windows.iter().map(|(w, win)| (*w, win.pane_ids())), id) else {
            log::debug!("event for closed pane {id:?} dropped");
            return;
        };
        let Some(window) = self.windows.get_mut(&wid) else { return };
        let observe = matches!(&event, crate::events::PaneEvent::Hook(crate::agent::hooks::HookSignal::Summary(_) | crate::agent::hooks::HookSignal::Failed(_), _));
        #[cfg(unix)]
        let observe = observe || matches!(&event, crate::events::PaneEvent::Codex(report, _) if matches!(report.event, crate::agent::codex::Event::Summary{..} | crate::agent::codex::Event::Failed(_)));
        let outcome = window.pane_event(id, event, &mut self.ctx);
        // A subsequent turn can arrive in this same event loop batch.
        if observe && let Some(row) = window.agent_rows(Instant::now()).iter().find(|r|r.pane==id) {
            self.ctx.inbox.observe_in(row, window.pane_project(id));
        }
        self.apply(event_loop, wid, outcome);
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        self.preview_drop();
        let now = Instant::now();
        if self.ctx.updates.due(now) {
            self.ctx.updates.check(self.ctx.proxy.clone(), false);
            for window in self.windows.values() { window.refresh_updates(); }
        }
        for window in self.windows.values_mut() {
            window.run_due(now, &self.ctx);
        }
        self.sync_board();
        // Sleep until the next title re-check, or until an event.
        // Wake to let go of keep-awake when its grace period ends.
        let linger = self.last_working.map(|t| t + board::AWAKE_LINGER).filter(|&t| t > Instant::now());
        // An open list can show grants held by tabs in any window.
        let grant = self.windows.values().any(TermWindow::needs_you_open)
            .then(|| self.windows.values().filter_map(|w| w.next_grant_change(now)).min()).flatten();
        let next = self.windows.values().filter_map(|w| w.next_wake(now))
            .chain(linger).chain(grant).chain(self.ctx.inbox.deadline())
            .chain(self.ctx.inbox.refresh_deadline())
            .chain(self.ctx.updates.deadline())
            .chain(self.history_timer.deadline()).chain(self.session_timer.deadline()).chain(self.scroll_timer.deadline()).min();
        event_loop.set_control_flow(next.map_or(ControlFlow::Wait, ControlFlow::WaitUntil));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::render::glyphs::CellMetrics;
    use winit::dpi::PhysicalSize;

    const M: CellMetrics = CellMetrics { width: 16.0, height: 32.0, baseline: 25.0 };

    #[test]
    fn grid_size_subtracts_padding_and_floors() {
        // At scale 2 the padding is 40×32 physical px on each side.
        let g = grid_size(PhysicalSize::new(1280, 800), &M, 2.0, 0.0);
        assert_eq!((g.cols, g.rows), (((1280 - 80) / 16) as u16, ((800 - 64) / 32) as u16));
        assert_eq!((g.cell_w, g.cell_h), (16, 32));
    }

    #[test]
    fn grid_size_subtracts_strip() {
        let without = grid_size(PhysicalSize::new(1280, 800), &M, 2.0, 0.0);
        let with = grid_size(PhysicalSize::new(1280, 800), &M, 2.0, 46.0);
        assert_eq!(with.cols, without.cols);
        assert_eq!(with.rows, ((800 - 64 - 92) / 32) as u16);
    }

    fn wid(n: u64) -> WindowId {
        WindowId::from(n)
    }

    /// `route` over plain lists, as the tests describe windows.
    fn route_in(windows: &[(WindowId, Vec<PaneId>)], id: PaneId) -> Option<WindowId> {
        route(windows.iter().map(|(w, panes)| (*w, panes.iter().copied())), id)
    }

    #[test]
    fn child_exit_routes_to_owning_tab() {
        let windows = [(wid(1), vec![PaneId(1), PaneId(2)]), (wid(2), vec![PaneId(3)])];
        assert_eq!(route_in(&windows, PaneId(2)), Some(wid(1)));
        assert_eq!(route_in(&windows, PaneId(3)), Some(wid(2)));
    }

    #[test]
    fn stale_pane_events_are_ignored() {
        let windows = [(wid(1), vec![PaneId(1)])];
        assert_eq!(route_in(&windows, PaneId(9)), None);
    }

    #[test]
    fn routing_follows_a_moved_pane() {
        let mut windows = vec![(wid(1), vec![PaneId(1), PaneId(2)]), (wid(2), vec![PaneId(3)])];
        assert_eq!(route_in(&windows, PaneId(2)), Some(wid(1)));
        windows[0].1.retain(|&p| p != PaneId(2));
        windows[1].1.push(PaneId(2));
        assert_eq!(route_in(&windows, PaneId(2)), Some(wid(2)));
    }

    fn session() -> Option<DragSession> {
        Some(DragSession { source: wid(1), moving: wid(2), pane: PaneId(7) })
    }

    #[test]
    fn keys_in_follower_go_to_drag_source() {
        assert_eq!(input_window(session(), wid(2), true), wid(1));
        assert_eq!(input_window(session(), wid(2), false), wid(2));
        assert_eq!(input_window(session(), wid(3), true), wid(3));
        assert_eq!(input_window(None, wid(2), true), wid(2));
    }

    #[test]
    fn a_follower_returns_only_the_left_release_to_the_drag_source() {
        use winit::event::{DeviceId, ElementState, MouseButton};
        let route = |state, button| {
            let event = WindowEvent::MouseInput { device_id: DeviceId::dummy(), state, button };
            input_window(session(), wid(2), is_keyboard(&event) || left_release(&event))
        };
        assert_eq!(route(ElementState::Released, MouseButton::Left), wid(1));
        assert_eq!(route(ElementState::Pressed, MouseButton::Left), wid(2));
        assert_eq!(route(ElementState::Released, MouseButton::Right), wid(2));
    }

    #[test]
    fn keyboard_events_are_recognised() {
        use winit::event::{Ime, Modifiers};
        assert!(is_keyboard(&WindowEvent::Ime(Ime::Enabled)));
        assert!(is_keyboard(&WindowEvent::ModifiersChanged(Modifiers::default())));
        assert!(!is_keyboard(&WindowEvent::Focused(true)));
    }

    #[test]
    fn closing_the_follower_ends_the_session_and_resets_the_source() {
        assert_eq!(session_after_close(session(), wid(2)), (None, Some(wid(1))));
        assert_eq!(session_after_close(session(), wid(1)), (None, None));
        assert_eq!(session_after_close(session(), wid(3)), (session(), None));
    }

    #[test]
    fn quit_with_only_shells_is_immediate() {
        assert_eq!(quit_plan(&[(wid(1), vec![]), (wid(2), vec![])], &[wid(2), wid(1)]), QuitPlan::Now);
    }

    #[test]
    fn quit_asks_in_front_window_listing_every_program() {
        let windows =
            [(wid(1), vec!["claude".to_string()]), (wid(2), vec![]), (wid(3), vec!["codex".to_string(), "vim".to_string()])];
        assert_eq!(
            quit_plan(&windows, &[wid(2), wid(3), wid(1)]),
            QuitPlan::Ask { window: wid(2), programs: vec!["codex".into(), "vim".into(), "claude".into()] }
        );
    }

    #[test]
    fn grid_size_never_zero() {
        let g = grid_size(PhysicalSize::new(10, 10), &M, 2.0, 0.0);
        assert_eq!((g.cols, g.rows), (2, 1));
    }
}
