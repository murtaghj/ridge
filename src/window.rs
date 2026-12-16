//! One terminal window: its tabs, its strip, its renderer and its input.
//! [`crate::app::App`] owns the windows and routes events to them.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use alacritty_terminal::grid::{Dimensions, Scroll};
use alacritty_terminal::index::{Column, Line, Point, Side};
use alacritty_terminal::selection::SelectionType;
use alacritty_terminal::term::TermMode;
use cosmic_text::FontSystem;
use winit::dpi::{LogicalSize, PhysicalPosition, PhysicalSize};
use winit::event::{ElementState, Ime, MouseButton, MouseScrollDelta, WindowEvent};
use winit::event_loop::ActiveEventLoop;
use winit::keyboard::{Key, ModifiersState, NamedKey};
use winit::platform::modifier_supplement::KeyEventExtModifierSupplement;
use winit::window::{CursorIcon, ResizeDirection, Window, WindowId};

use crate::app::{DEFAULT_FONT_PT, LAUNCHED_AT, grid_size, origin};
use crate::chrome::confirm::{CARD_SETTLE, CardLayout, CardInput, CardResponse, CloseScope, ConfirmCard, card_layout, card_response, running_programs};
use crate::chrome::drag::{DetachPlan, DragEffect, DragMachine, DragState, detach_plan, display_order, reorder_index};
use crate::agent::board::AgentRow;
use crate::agent::memory::{Lookup, Project};
use crate::chrome::draw::{AwakeIcon, StripView, draw_card, draw_history, draw_needs_you, draw_strip_layers};
use crate::chrome::history_list::{self, HistoryMenu};
use crate::chrome::slide::Slides;
use crate::chrome::tab_search::{SearchAction, TabRow, TabSearch};
use crate::agent::answers::{Response, Submission};
use crate::chrome::needs_you::{DropdownLayout, ListHit, ListItem, NeedsYouMenu, list_hit};
use crate::chrome::strip::{Dot, TeamMark, Platform, StripExtras, StripHit, StripLayout, StripMetrics, WindowButton, drop_index, hit_test, layout_strip, layout_strip_from};
use crate::events::{EventProxy, PaneEvent};
use crate::input::keys::{KeyInput, effective_mods, encode_key};
use crate::input::mouse::{MouseButtonKind, encode_mouse, pixel_to_cell};
use crate::input::paste::{chunks, encode_paste};
use crate::input::shortcuts::{Action, FONT_MAX_PT, FONT_MIN_PT, FONT_STEP_PT, match_shortcut};
use crate::pane::{GridSize, Pane, PaneId};
use crate::agent::DEFAULT_AGENTS;
use crate::agent::detect::agent_name;
use crate::agent::status::{Status, should_notify};
use crate::chrome::draw::{TabIcon, pane_icon};
use crate::render::icons::{SPINNER_FPS, SPINNER_FRAMES};
use crate::platform::TabSpinners;
use crate::agent::sessions::{SavedSession, TabSnap, WindowFrame, WindowSnap, frame_reachable, restore_input};
use crate::procinfo::{TabTitle, display_title, tab_title};
use crate::render::cells::{Frame, build_frame};
use crate::render::glyphs::{GlyphCache, SharedFonts, load_fonts};
use crate::render::gpu::{GpuContext, Renderer};
use crate::tabs::Tabs;
use crate::theme::Theme;

/// Clicks closer together than this (on the same cell) count as a
/// double or triple click.
const MULTI_CLICK: Duration = Duration::from_millis(400);

/// Lines scrolled per wheel notch.
const WHEEL_LINES: f64 = 3.0;

/// A pane's foreground process is re-read at most this often while it
/// produces output.
const TITLE_POLL: Duration = Duration::from_millis(500);

/// After Enter, re-read the foreground process this much later, once the
/// command has had time to start (or `cd` to finish).
const AFTER_ENTER: Duration = Duration::from_millis(150);

/// What every window shares: the event proxy for new panes, the GPU, the
/// font database, the clipboard and the theme.
/// A link the pointer is on: where it is drawn, and what opening it opens.
#[derive(Clone, Debug, PartialEq)]
struct LinkHover {
    /// Viewport row and columns (`end` is one past the last).
    row: usize,
    start: usize,
    end: usize,
    /// A web address, or the full path of something that exists.
    target: String,
}

/// Hand `target` to the system to open (macOS `open`, elsewhere
/// `xdg-open`), as an argument and never through a shell.
fn open_target(target: &str) {
    let program = if cfg!(target_os = "macos") { "open" } else { "xdg-open" };
    match std::process::Command::new(program).arg(target).stdin(std::process::Stdio::null()).spawn() {
        Ok(mut child) => {
            // Reap it without holding the window up.
            std::thread::spawn(move || {
                let _ = child.wait();
            });
        },
        Err(err) => log::warn!("couldn't open {target}: {err}"),
    }
}

pub struct AppCtx {
    pub proxy: EventProxy,
    pub(crate) updates: crate::updates::Updates,
    pub theme: Theme,
    pub inbox: crate::agent::inbox::Inbox,
    pub last_look: crate::chrome::needs_you::LastLook,
    pub inbox_sessions: crate::chrome::inbox::source::Sessions,
    pub home: PathBuf,
    gpu: Option<Rc<GpuContext>>,
    fonts: Option<SharedFonts>,
    fonts_loading: Option<JoinHandle<FontSystem>>,
    clipboard: Option<arboard::Clipboard>,
    /// The first window has shown its first frame.
    launched: bool,
}

impl AppCtx {
    /// `fonts_loading` is the thread `main` started at launch.
    pub fn new(proxy: EventProxy, fonts_loading: JoinHandle<FontSystem>, inbox: crate::agent::inbox::Inbox) -> AppCtx {
        AppCtx {
            proxy,
            updates: Default::default(),
            theme: Theme::dark(),
            inbox,
            last_look: Default::default(),
            inbox_sessions: Default::default(),
            home: std::env::home_dir().unwrap_or_default(),
            gpu: None,
            fonts: None,
            fonts_loading: Some(fonts_loading),
            clipboard: None,
            launched: false,
        }
    }

    fn fonts(&mut self) -> SharedFonts {
        if self.fonts.is_none() {
            let fonts = self
                .fonts_loading
                .take()
                .and_then(|handle| handle.join().ok())
                .unwrap_or_else(load_fonts);
            self.fonts = Some(Arc::new(Mutex::new(fonts)));
        }
        self.fonts.clone().expect("fonts loaded")
    }

    fn clipboard(&mut self) -> Option<&mut arboard::Clipboard> {
        if self.clipboard.is_none() {
            match arboard::Clipboard::new() {
                Ok(c) => self.clipboard = Some(c),
                Err(err) => log::warn!("clipboard unavailable: {err}"),
            }
        }
        self.clipboard.as_mut()
    }
}

/// Take the name a moved tab carried into `names`, the one place that
/// happens (into an existing window or a new one).
fn adopt_carried_name(names: &mut HashMap<PaneId, String>, pane: &mut Pane) {
    if let Some(name) = pane.take_carried_name() {
        names.insert(pane.id(), name);
    }
}

/// What a new window starts with.
#[allow(clippy::large_enum_variant)] // built once per window; boxing a Pane would touch every caller
pub enum FirstTab {
    /// A new shell, in this folder (home if `None`).
    Spawn(Option<PathBuf>),
    /// A tab moved from another window.
    Move(Pane),
}

/// What a window asks [`crate::app::App`] to do after an event.
pub enum WindowOutcome {
    Nothing,
    /// The window has no tabs left, or was asked to close.
    Close,
    NewWindow { cwd: Option<PathBuf> },
    /// A tab dragged out into a new window at `at` (the system places it
    /// if `None`). `follow`: the new window follows the drag until release.
    TearOff { pane: Pane, at: Option<PhysicalPosition<i32>>, follow: bool },
    /// A tab dropped onto another window's strip.
    MoveTab { pane: Pane, to: WindowId, index: usize },
    /// Move the window following the drag (outer position, screen px).
    MoveDragged { to: PhysicalPosition<i32> },
    /// The drag ended at `global` (screen px) with the moving window's tab
    /// detached: merge it into the window whose strip is there, if any.
    DropDragged { global: PhysicalPosition<f64> },
    /// The torn-off tab comes back to this window at `index`.
    ReturnDragged { index: usize },
    /// Open (or close) the needs-you list.
    OpenNeedsYou,
    FilterNeedsYou(bool),
    Followup { pane: PaneId, ticket: u64, text: String },
    /// Go to the agent that has waited longest.
    JumpNext,
    /// Go to this pane, whichever window it's in.
    JumpTo(PaneId),
    /// The keep-awake button was clicked.
    ToggleKeepAwake,
    /// A response bound to the specific question shown in the list.
    Answer(Submission),
    /// Take back the grant a pane's row shows: its whole rule.
    TakeBack { pane: PaneId, rule: String },
    /// Take back every grant, in every window.
    TakeBackAll,
    /// The add-on offer was answered.
    InstallClaudeAddon,
    DeclineClaudeAddon,
    /// The offer to reopen last time's sessions was answered.
    RestoreSessions,
    DeclineRestore,
    /// Cmd+Shift+R: show the snapshots of earlier runs.
    OpenHistory,
    /// Reopen what was chosen in the earlier-runs table.
    HistoryPick(history_list::Pick),
    /// The history card: reopen the one shown, or show an older one.
    HistoryReopen,
    HistoryOlder,
    /// A pane began waiting where the user can't see it.
    Notify { pane: PaneId, title: String, body: String },
    /// The quit card was answered: quit.
    Quit,
    /// The quit card was cancelled.
    QuitCancelled,
}

/// What a detached tab drag is doing, beyond the state machine.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Detaching {
    No,
    /// The tab went into a new window that follows the pointer; it was at
    /// `home` here. `grab`: where it was held (logical, in the strip).
    Following { home: usize, grab: (f32, f32) },
    /// The only tab: this window follows the pointer. `origin` is restored
    /// on Escape. Keep the last screen point across window moves so a
    /// release with no further motion doesn't count the same delta twice.
    MovingSelf { origin: PhysicalPosition<i32>, grab: (f32, f32), global: PhysicalPosition<f64> },
    /// Wayland: a new window at release.
    OnRelease,
    /// Wayland, only tab: nothing happens.
    Inert,
}

/// `active` was just gone to: if it is a member folded away, its whole
/// team unfolds, as a click on the lead's chip would.
fn unfold_for(teams: &mut crate::agent::teams::Teams, active: Option<PaneId>) {
    if let Some(id) = active.filter(|&id| teams.is_hidden(id)) {
        teams.show(id);
    }
}

// Claude can show its own picker only after we let the hook return.
// Needs You covers even the selected tab while it is open.
fn claude_picker_visible(focused: bool, active: bool, needs_you_open: bool) -> bool {
    focused && active && !needs_you_open
}

/// Whether a drag carries on when a tab of its window closes. Tab
/// indices shift under it, so only a drag whose tab is already in
/// another window (or is this window's only tab) can.
fn drag_survives_tab_close(detach: Detaching) -> bool {
    matches!(detach, Detaching::Following { .. } | Detaching::MovingSelf { .. })
}

#[derive(Default)]
struct MouseState {
    /// Last pointer position, physical px.
    pos: (f64, f64),
    /// Left button is down and selecting (not reporting to the program).
    selecting: bool,
    /// Moved to another cell since the press.
    dragged: bool,
    /// A button reported to the program is held (for drag reports).
    reported_button: Option<MouseButtonKind>,
    last_click: Option<(Instant, (usize, usize))>,
    click_count: u8,
    /// Fractional lines from trackpad scrolling, carried between events.
    scroll_rest: f64,
    /// A button pressed on the strip, acted on at release.
    strip_press: Option<(StripHit, MouseButton)>,
    /// Last press on empty strip space, for double-clicks.
    last_strip_click: Option<Instant>,
}

pub struct TermWindow {
    window: Arc<Window>,
    renderer: Renderer,
    cache: GlyphCache,
    tabs: Tabs<Pane>,
    titles: HashMap<PaneId, TabTitle>,
    last_poll: HashMap<PaneId, Instant>,
    title_due: HashMap<PaneId, Instant>,
    mouse: MouseState,
    mods: ModifiersState,
    focused: bool,
    scale: f32,
    hover: Option<StripHit>,
    /// The cursor icon set on the window (resize arrows on Linux edges).
    cursor: CursorIcon,
    /// "Close while running?" card, when open. It takes all input.
    confirm: Option<ConfirmCard>,
    card_opened: Option<Instant>,
    requested_tabs: std::collections::VecDeque<(PaneId, crate::agent::command::NewTab)>,
    command_shown: Option<(Instant, CardLayout)>,
    /// The link under the pointer while the link key is held.
    link: Option<LinkHover>,
    /// A press opened a link: its release is not the terminal's.
    link_pressed: bool,
    /// Each tab's folder as last seen, for reopening it later.
    cwds: HashMap<PaneId, PathBuf>,
    /// Each tab's foreground program, when it isn't the shell.
    commands: HashMap<PaneId, Vec<String>>,
    /// Closed tabs' places, folders and Claude conversations, for Reopen.
    closed: crate::tabs::Closed<TabSnap>,
    drag: DragMachine,
    detach: Detaching,
    /// Latest position requested by a drag in this event batch.
    drag_position: Option<PhysicalPosition<i32>>,
    drop_slot: Option<usize>,
    over_target: bool,
    /// The key that answered the card: its release isn't sent to the shell.
    swallow_release: Option<winit::keyboard::PhysicalKey>,
    shown: bool,
    /// Hidden behind other windows or minimised: no spinner frames.
    occluded: bool,
    /// The spinner's frames count from here.
    spin_epoch: Instant,
    /// The tab icons last drawn, to redraw only when they change.
    drawn_icons: Vec<TabIcon>,
    /// System-animated spinners (macOS), made on the first draw. `None`
    /// means Ridge draws its own spinner frames.
    spinners: Option<TabSpinners>,
    spinners_tried: bool,
    /// The open needs-you list, which takes all input while it's up.
    needs_you: Option<NeedsYouMenu>,
    /// The find bar, while it is open, and whether new output means
    /// looking again.
    find: Option<crate::input::find::Find>,
    find_stale: bool,
    /// What tabs are allowed for the next while.
    grants: crate::agent::grants::Grants,
    /// Wheel movement over the earlier-runs table not yet a whole row.
    list_wheel: f32,
    /// The names tabs were given with `ridge tab name`.
    names: HashMap<PaneId, String>,
    /// Which tabs were opened to work with which.
    teams: crate::agent::teams::Teams,
    /// The earlier-runs table, while it is open.
    history: Option<HistoryMenu>,
    tab_search: Option<TabSearch>,
    last_viewed: Option<PaneId>,
    strip_first: usize,
    /// A tab's menu: a folded team's members, or what a right-click offers.
    popup: Option<crate::chrome::popup::Popup>,
    /// Where each tab is drawn while it slides to its place.
    slide: Slides<PaneId>,
    /// App-wide: how many panes wait, and the keep-awake button's look.
    board_waiting: usize,
    board_awake: AwakeIcon,
    /// The pointer resting on the strip, for its tooltip.
    tip: crate::chrome::tip::Rest,
    /// Tab titles measured lately.
    title_widths: crate::chrome::draw::TitleWidths,
}

/// Resize every pane, so background tabs are right when they're shown.
pub fn resize_all(tabs: &mut Tabs<Pane>, size: GridSize) {
    for pane in tabs.iter_mut() {
        pane.resize(size);
    }
}

/// Put the macOS window buttons in the strip (AppKit moves them back on
/// resize, focus and full-screen changes, so this runs after each).
fn place_traffic_lights(_window: &Window) {
    // In full screen the system keeps its buttons in the bar it slides
    // down from the top: moving them there breaks it.
    #[cfg(target_os = "macos")]
    if _window.fullscreen().is_none() {
        crate::platform::macos::place_traffic_lights(_window, StripMetrics::HEIGHT);
    }
}

/// Shown until a tab's foreground process has been read.
fn placeholder_title() -> TabTitle {
    TabTitle { program: "shell".into(), folder: "~".into() }
}

/// An open list owns Paste, even with no field or an empty clipboard.
/// Falling through would send the clipboard to the foreground program.
fn list_handles_paste(list: Option<&mut NeedsYouMenu>, action: Action, read: impl FnOnce() -> Option<String>) -> bool {
    let (Some(menu), Action::Paste) = (list, action) else { return false };
    if let Some(editor) = menu.editor.as_mut() {
        if let Some(text) = read() { editor.insert(&text); }
    } else if menu.search_enabled() && menu.search.focused {
        if let Some(text) = read() { menu.search_text(&text); }
    } else if menu.typing().is_some() && let Some(text) = read() {
        menu.type_text(&text.lines().collect::<Vec<_>>().join(" "));
    }
    true
}

impl TermWindow {
    /// Open a window holding one tab. `at` places it (screen px), else the
    /// system picks.
    pub fn open(
        event_loop: &ActiveEventLoop,
        app: &mut AppCtx,
        first: FirstTab,
        at: Option<PhysicalPosition<i32>>,
    ) -> Result<TermWindow, String> {
        let mut attrs = crate::platform::window_attributes(Platform::current())
            .with_title("Ridge")
            .with_inner_size(LogicalSize::new(1280.0, 800.0))
            .with_visible(false);
        if let Some(at) = at {
            attrs = attrs.with_position(at);
        }
        let window = Arc::new(event_loop.create_window(attrs).map_err(|e| format!("create window: {e}"))?);
        let focused = window.has_focus();
        window.set_ime_allowed(true);
        place_traffic_lights(&window);
        #[cfg(target_os = "macos")]
        crate::platform::macos::own_window_dragging(&window);
        let scale = window.scale_factor() as f32;
        let cache = GlyphCache::with_fonts(app.fonts(), DEFAULT_FONT_PT, scale);
        let px = window.inner_size();
        let renderer = match &app.gpu {
            Some(gpu) => Renderer::new(gpu.clone(), window.clone()),
            None => {
                let (gpu, surface) = pollster::block_on(GpuContext::new(window.clone()));
                app.gpu = Some(gpu.clone());
                Renderer::with_surface(gpu, surface, px.width, px.height)
            },
        };
        let size = grid_size(px, &cache.metrics(), scale, StripMetrics::HEIGHT);
        let mut pane = match first {
            FirstTab::Spawn(cwd) => Pane::spawn(size, app.proxy.clone(), None, cwd.as_deref())
                .map_err(|e| format!("could not start the shell: {e}"))?,
            FirstTab::Move(mut pane) => {
                pane.resize(size);
                pane
            },
        };
        let id = pane.id();
        let mut names = HashMap::new();
        adopt_carried_name(&mut names, &mut pane);
        let mut w = TermWindow {
            window,
            renderer,
            cache,
            tabs: Tabs::new(pane),
            titles: HashMap::new(),
            last_poll: HashMap::new(),
            title_due: HashMap::new(),
            mouse: MouseState::default(),
            mods: ModifiersState::empty(),
            // Not assumed: a window opened in the background never hears
            // that it lacks focus, and would never notify.
            focused,
            scale,
            hover: None,
            cursor: CursorIcon::Default,
            confirm: None,
            card_opened: None,
            requested_tabs: Default::default(),
            command_shown: None,
            link: None,
            link_pressed: false,
            cwds: HashMap::new(),
            commands: HashMap::new(),
            closed: Default::default(),
            drag: DragMachine::default(),
            detach: Detaching::No,
            drag_position: at,
            drop_slot: None,
            over_target: false,
            swallow_release: None,
            shown: false,
            occluded: false,
            spin_epoch: Instant::now(),
            drawn_icons: Vec::new(),
            spinners: None,
            spinners_tried: false,
            needs_you: None,
            history: None,
            tab_search: None,
            last_viewed: None,
            strip_first: 0,
            popup: None,
            find: None,
            find_stale: false,
            teams: Default::default(),
            names,
            list_wheel: 0.0,
            grants: Default::default(),
            slide: Slides::default(),
            board_waiting: 0,
            board_awake: AwakeIcon::Off,
            tip: Default::default(),
            title_widths: Default::default(),
        };
        w.poll_title(id, &app.home);
        w.sync_window_title();
        w.window.request_redraw();
        Ok(w)
    }

    pub fn id(&self) -> WindowId {
        self.window.id()
    }

    pub fn contains(&self, id: PaneId) -> bool {
        self.tabs.iter().any(|p| p.id() == id)
    }

    pub fn pane_ids(&self) -> impl Iterator<Item = PaneId> + '_ {
        self.tabs.iter().map(Pane::id)
    }

    /// Remove tab `i` to move it elsewhere. The window may be left empty.
    pub fn take_tab(&mut self, i: usize, app: &AppCtx) -> Option<Pane> {
        let mut pane = self.change_tabs(app, |t| t.remove(i))?;
        pane.carry_name(self.names.get(&pane.id()).cloned());
        self.forget(pane.id());
        Some(pane)
    }

    /// Add a tab moved from another window at `i`, sized to this window.
    pub fn insert_tab(&mut self, i: usize, mut pane: Pane, app: &AppCtx) {
        pane.resize(self.grid());
        let id = pane.id();
        adopt_carried_name(&mut self.names, &mut pane);
        self.change_tabs(app, |t| t.insert(i, pane));
        self.poll_title(id, &app.home);
    }

    pub fn is_empty(&self) -> bool {
        self.tabs.is_empty()
    }

    /// Remove the tab holding pane `id`, to move it to another window.
    pub fn take_pane(&mut self, id: PaneId, app: &AppCtx) -> Option<Pane> {
        let i = self.tabs.position(|p| p.id() == id)?;
        self.take_tab(i, app)
    }

    /// The programs other than a shell running in this window's tabs.
    pub fn running_programs(&self, app: &AppCtx) -> Vec<String> {
        Self::programs(self.tabs.iter(), &app.home)
    }

    /// Show the quit card, naming `programs` (from every window).
    pub fn ask_quit(&mut self, programs: Vec<String>) {
        self.open_card(ConfirmCard { scope: CloseScope::App, programs });
    }

    /// The window holding this window's torn-off tab closed mid-drag
    /// (the tab's program exited): the drag is over.
    pub fn drag_lost(&mut self) {
        self.drag.escape();
        self.detach = Detaching::No;
        self.window.request_redraw();
    }

    /// Only a single-tab window moves itself. A tab opened mid-gesture
    /// must never be carried along in place of the one we grabbed.
    pub fn take_only_tab(&mut self, app: &AppCtx) -> Option<Pane> {
        if self.tabs.len() != 1 { return None; }
        self.take_tab(0, app)
    }

    pub fn move_dragged(&mut self, to: PhysicalPosition<i32>) {
        self.drag_position = Some(to);
    }

    // Queued pointer events share the old window origin. Move just once
    // after the batch, and after AppKit positions a new window on show.
    fn apply_drag_position(&mut self) {
        if self.shown && let Some(to) = self.drag_position.take() {
            self.window.set_outer_position(to);
        }
    }

    pub fn focus(&self) {
        // A minimised window ignores a focus request: bring it out first.
        if self.window.is_minimized() == Some(true) {
            self.window.set_minimized(false);
        }
        self.window.focus_window();
    }

    /// For [`crate::chrome::drag::drop_target`]: the window, where its
    /// content starts on screen, its size and scale. `None` on Wayland.
    pub fn strip_geometry(&self) -> Option<(WindowId, PhysicalPosition<i32>, PhysicalSize<u32>, f32)> {
        if self.window.is_minimized() == Some(true) || self.tabs.is_empty() { return None; }
        let origin = self.window.inner_position().ok()?;
        Some((self.id(), origin, self.window.inner_size(), self.scale))
    }

    pub fn detached_pointer(&self) -> Option<PhysicalPosition<f64>> {
        match self.detach {
            Detaching::MovingSelf { global, .. } => Some(global),
            Detaching::Following { .. } => self.global_pointer(),
            _ => None,
        }
    }

    pub fn preview_drop(&mut self, slot: Option<usize>, over_target: bool) {
        if self.drop_slot != slot {
            self.drop_slot = slot;
            self.window.request_redraw();
        }
        if self.over_target != over_target {
            self.over_target = over_target;
            #[cfg(target_os = "macos")]
            crate::platform::macos::show_drop_target(&self.window, over_target);
        }
    }

    /// Where a tab dropped with its pointer at `x` (logical) goes.
    pub fn drop_index_at(&self, x: f32) -> usize {
        drop_index(&self.strip_layout(), x)
    }

    /// Use the same clock sample as run_due so a deadline crossed while
    /// syncing the board still wakes the window for the final frame.
    pub fn next_wake(&self, now: Instant) -> Option<Instant> {
        let status = self.tabs.iter().filter_map(|p| {
            if !self.occluded && p.status().finished() && (self.active_id() == Some(p.id()) || !self.teams.is_hidden(p.id())) {
                pane_icon(p.status(), now, 0).1
            } else {
                p.status().next_change(now)
            }
        });
        // (Hidden, it would never be drawn: no waking for it.)
        let tip = self.tip.due().filter(|_| !self.occluded);
        let settled = self.needs_you.as_ref().and_then(NeedsYouMenu::settle_deadline).filter(|_| !self.occluded);
        let age = self.tab_search.as_ref().and_then(|menu| menu.age_wake).filter(|_| !self.occluded);
        let refresh = self.needs_you.as_ref().filter(|_|!self.occluded).map(|m|m.age_wake);
        let deadline = self.needs_you.as_ref().and_then(|m| m.editor.as_ref())
            .filter(|e|e.pending).map(|e|e.opened+crate::agent::inbox::ACK_TIMEOUT);
        let connecting = self.tabs.iter().filter_map(|p| p.status().codex_check_due());
        self.title_due.values().copied().chain(connecting).chain(status).chain(self.next_spin(now)).chain(tip).chain(settled).chain(age).chain(deadline).chain(refresh).min()
    }

    /// Each pane's status and agent, in tab order.
    pub fn statuses(&self, now: Instant) -> Vec<(PaneId, Status, Option<String>)> {
        self.tabs.iter().map(|p| (p.id(), p.status().status(now), p.status().agent().map(str::to_string))).collect()
    }

    /// Put the window buttons back if the system has moved them.
    pub fn keep_buttons_placed(&self) {
        place_traffic_lights(&self.window);
    }

    /// Run title re-checks that are due.
    pub fn run_due(&mut self, now: Instant, app: &AppCtx) {
        self.apply_drag_position();
        let memory = app.inbox.memory().filter(|_| app.inbox.memory_error.is_none());
        for pane in self.tabs.iter_mut() {
            pane.memory_lookup.take_if(|l| !l.current(memory, now));
        }
        if !self.occluded
            && let Some(m) = self.needs_you.as_mut()
            && now >= m.age_wake
        {
            m.age_wake = now + std::time::Duration::from_secs(30);
            if m.view == crate::chrome::inbox::View::Memory
                && let Some(id) = self.active_id()
                && self.tabs.active_item().memory_lookup.is_some()
            {
                let project = self.pane_project(id);
                self.tabs.active_item_mut().memory_lookup.take_if(|l| !l.belongs_to(project.as_ref()));
            }
            self.window.request_redraw();
        }
        if let Some(menu) = self.needs_you.as_mut()
            && let Some(edit) = menu.editor.as_mut().filter(|e| e.pending)
            && let Some(id) = edit.card.update
        {
            let result = app.inbox.deliveries.get(&id).and_then(|d| d.result);
            if app.inbox.deliveries.get(&id).is_some_and(|d| d.recording_failed()) {
                edit.pending = false;
                edit.action = crate::chrome::inbox::Action::Record;
                edit.warning = Some("Codex accepted your reply. Save the answer here to retry recording only.");
                self.window.request_redraw();
            } else if result == Some(true) {
                menu.editor = None;
                menu.invalidate_frame();
                self.window.request_redraw();
            } else if result.is_some() || edit.opened.elapsed() >= crate::agent::inbox::ACK_TIMEOUT {
                edit.pending = false;
                edit.warning = Some(if result.is_none() {
                    "Delivery unknown. Check the tab before sending again."
                } else {
                    "Codex did not accept this reply. Your draft is still here."
                });
                self.window.request_redraw();
            }
        }
        self.offer_requested_tab();
        let due: Vec<PaneId> = self.title_due.iter().filter(|&(_, &t)| t <= now).map(|(&id, _)| id).collect();
        for id in due {
            self.poll_title(id, &app.home);
        }
        for pane in self.tabs.iter_mut() {
            if pane.status_mut().finish_codex_check(now) {
                self.window.request_redraw();
            }
        }
        // Redraw for status changes, spinner frames and the completion fade.
        if !self.occluded && self.tab_icons(now) != self.drawn_icons {
            self.window.request_redraw();
        }
        if !self.occluded && self.tab_search.as_mut().is_some_and(|menu| menu.take_age_wake(now)) {
            self.window.request_redraw();
        }
        if !self.occluded && self.needs_you.as_mut().is_some_and(|menu| menu.take_settle_wake(now)) {
            self.window.request_redraw();
        }
        // The pointer has rested long enough for a tooltip.
        if !self.occluded && self.tip.due().is_some_and(|due| due <= now) {
            self.window.request_redraw();
        }
    }

    /// The spinner frame at `now`.
    fn spin_frame(&self, now: Instant) -> u8 {
        if self.spinners.is_some() {
            // The system turns the spinner: the icon itself never changes.
            return 0;
        }
        let ticks = now.saturating_duration_since(self.spin_epoch).as_millis() * u128::from(SPINNER_FPS) / 1000;
        (ticks % u128::from(SPINNER_FRAMES)) as u8
    }

    /// When the next spinner frame is due, if any tab is spinning and the
    /// window can be seen.
    fn next_spin(&self, now: Instant) -> Option<Instant> {
        if self.spinners.is_some() || self.occluded || !self.tab_icons(now).iter().any(|i| matches!(i, TabIcon::Working { .. })) {
            return None;
        }
        let tick = Duration::from_millis(1000 / u64::from(SPINNER_FPS));
        let elapsed = now.saturating_duration_since(self.spin_epoch);
        let next = (elapsed.as_millis() / tick.as_millis() + 1) as u32;
        Some(self.spin_epoch + tick * next)
    }

    /// What the strip shows besides tabs: the app-wide waiting count.
    fn extras(&self) -> StripExtras {
        let order: Vec<usize> = (0..self.tabs.len()).collect();
        self.extras_for(&order)
    }

    /// The strip's extras with the tabs shown in `order`.
    fn extras_for(&self, order: &[usize]) -> StripExtras {
        let mut pills = crate::chrome::strip::Pills::default();
        for (k, mark) in self.team_marks(order, &self.drawn_icons).iter().enumerate() {
            pills.push(k, crate::chrome::strip::chip_width(mark));
        }
        StripExtras {
            fullscreen: self.window.fullscreen().is_some(),
            waiting: self.board_waiting,
            hidden: self.hidden_mask(order),
            pills,
        }
    }

    /// Which of the tabs, shown in `order`, are folded into their lead.
    fn hidden_mask(&self, order: &[usize]) -> u128 {
        let active = self.tabs.active();
        order.iter().enumerate().take(128).fold(0, |mask, (k, &i)| {
            let hidden = i != active && self.tabs.get(i).is_some_and(|p| self.teams.is_hidden(p.id()));
            mask | u128::from(hidden) << k
        })
    }

    /// Each tab's place in a team, for the tabs shown in `order`.
    fn team_marks(&self, order: &[usize], icons: &[TabIcon]) -> Vec<TeamMark> {
        use crate::agent::status::Mark;
        let dot = |id: PaneId| {
            let icon = self.tabs.position(|p| p.id() == id).and_then(|i| icons.get(i));
            match icon {
                Some(TabIcon::Working { .. }) => Dot::Working,
                Some(TabIcon::Marked { mark: Mark::Asking, .. }) => Dot::Waiting,
                Some(TabIcon::Marked { mark: Mark::Done, .. }) => Dot::Done,
                Some(TabIcon::Marked { mark: Mark::Failed, .. }) => Dot::Failed,
                _ => Dot::Idle,
            }
        };
        order
            .iter()
            .map(|&i| {
                let Some(id) = self.tabs.get(i).map(Pane::id) else { return TeamMark::None };
                let members = self.teams.members(id);
                if !members.is_empty() {
                    TeamMark::Lead { members: members.into_iter().map(dot).collect(), folded: self.teams.is_folded(id), hue: self.teams.hue(id) }
                } else if self.teams.lead_of(id).is_some() {
                    TeamMark::Member
                } else {
                    TeamMark::None
                }
            })
            .collect()
    }

    /// Where tab `i`'s team chip is, if it leads a team.
    fn chip_of(&self, i: usize) -> Option<crate::chrome::strip::Rect> {
        let marks = self.team_marks(&[i], &self.drawn_icons);
        let layout = self.strip_layout();
        layout.tabs.get(i).zip(marks.first()).and_then(|(slot, mark)| crate::chrome::strip::chip_rect(slot, mark))
    }

    /// The lead whose chip is at (`x`, `y`).
    fn pill_at(&self, x: f32, y: f32) -> Option<usize> {
        // Only leads with room for a chip need testing, even with hundreds of tabs.
        let layout = self.strip_layout();
        layout.tabs.iter().enumerate().find_map(|(i, slot)| {
            if !slot.has_chip { return None; }
            let marks = self.team_marks(&[i], &self.drawn_icons);
            crate::chrome::strip::chip_rect(slot, marks.first()?).filter(|r| r.contains(x, y)).map(|_| i)
        })
    }

    /// Fold the team tab `i` leads, or unfold it.
    fn toggle_fold(&mut self, i: usize, app: &AppCtx) {
        let Some(lead) = self.tabs.get(i).map(Pane::id) else { return };
        if !self.teams.toggle_fold(lead) {
            return;
        }
        // Folding from one of its members: that one is going out of sight.
        if self.active_id().is_some_and(|id| self.teams.is_hidden(id)) {
            self.change_tabs(app, |t| t.select(i));
        }
        self.window.request_redraw();
    }

    /// A row per pane for the board, in tab order.
    pub fn agent_rows(&self, now: Instant) -> Vec<AgentRow> {
        let window = self.window.id();
        self.tabs
            .iter()
            .map(|pane| {
                let status = pane.status();
                let title = self.titles.get(&pane.id()).cloned().unwrap_or_else(placeholder_title).to_string();
                AgentRow {
                    task: status.agent().zip(status.session_title().or_else(|| pane.osc_title())).and_then(|(agent, osc)| crate::procinfo::task_text(agent, osc)),
                    granted: self.grants.held(pane.id(), now).into_iter().next(),
                    team: {
                        let id = pane.id();
                        let lead = self.teams.lead_of(id).unwrap_or(id);
                        let size = self.teams.members(lead).len();
                        (size > 0).then(|| crate::agent::board::Team { lead, name: self.titles.get(&lead).cloned().unwrap_or_else(placeholder_title).to_string(), size, hue: self.teams.hue(lead) })
                    },
                    ..AgentRow::from_status(pane.id(), window, title, status, now)
                }
            })
            .collect()
    }

    pub fn pane_project(&self, id: PaneId) -> Option<crate::agent::memory::Project> {
        let pane = self.tabs.iter().find(|p| p.id() == id)?;
        let cwd = pane.foreground()?.cwd?;
        Self::project_at(pane, &cwd)
    }

    fn project_at(pane: &Pane, cwd: &Path) -> Option<Project> {
        let project = Project::at(cwd)?;
        if let Some(session) = pane.status().session_cwd()
            && Project::at(Path::new(session))? != project {
            return None;
        }
        Some(project)
    }

    pub fn followup(&mut self, id: PaneId, ticket: u64, text: &str) -> bool {
        self.tabs.iter_mut().find(|p| p.id() == id)
            .and_then(|p| p.status_mut().take_followup(ticket))
            .is_some_and(|reply| reply.send(&serde_json::json!([ticket,text]).to_string()))
    }

    pub fn active_pane(&self) -> Option<PaneId> {
        self.active_id()
    }

    /// Make `id`'s tab the active one. False if it isn't in this window.
    pub fn select_pane(&mut self, id: PaneId, app: &AppCtx) -> bool {
        let Some(i) = self.tabs.position(|p| p.id() == id) else { return false };
        self.change_tabs(app, |t| t.select(i));
        true
    }

    /// The app-wide numbers the strip shows. Redraws only on a change.
    pub fn set_board(&mut self, waiting: usize, awake: AwakeIcon) {
        if (self.board_waiting, self.board_awake) != (waiting, awake) {
            self.board_waiting = waiting;
            self.board_awake = awake;
            self.window.request_redraw();
        }
    }

    /// Open the needs-you list, or close it if it's open.
    pub fn open_needs_you(&mut self, mut items: Vec<ListItem>, last_look: &crate::chrome::needs_you::LastLook) {
        let strip = self.strip_layout();
        let anchor = strip.count.right();
        let size: LogicalSize<f32> = self.window.inner_size().to_logical(self.scale as f64);
        self.tab_search = None;
        if self.needs_you_open() {
            self.close_needs_you(None);
            return;
        }
        // The scrollback find bar would otherwise consume keys intended for this overlay.
        self.find = None;
        // Its first row selected only if it can be seen.
        let mut menu = NeedsYouMenu::opened(Vec::new(), size, anchor);
        menu.last_look = last_look.clone();
        items = menu.filtered(items);
        crate::chrome::card_text::prepare(&mut items, &[], size.width, self.scale, &self.cache);
        menu.set_items(items);
        menu.clamp_to_view(size, anchor);
        self.needs_you = Some(menu);
        self.window.request_redraw();
    }

    pub fn filter_needs_you(&mut self, changes: bool, items: Vec<ListItem>, inbox: &crate::agent::inbox::Inbox, sessions: &crate::chrome::inbox::source::Sessions) {
        let Some(menu) = self.needs_you.as_mut() else { return };
        if menu.related.is_some()
            || menu.view == crate::chrome::inbox::View::Memory
            || menu.search.active()
            || menu.changes_only == changes
            || menu.typing().is_some()
        {
            return;
        }
        menu.show_changes(changes);
        self.update_needs_you(items, inbox, sessions);
        self.window.request_redraw();
    }

    /// Keep an open list current.
    pub fn update_needs_you(&mut self, items: Vec<ListItem>, inbox: &crate::agent::inbox::Inbox, sessions: &crate::chrome::inbox::source::Sessions) {
        let Some(menu) = self.needs_you.as_mut() else { return };
        let count = menu.change_count;
        let mut items = menu.contents(items, inbox);
        if menu.view == crate::chrome::inbox::View::Memory && !menu.manage_saved
            && menu.related.is_none() && !menu.search.active()
            && let Some(pane) = self.tabs.get_mut(self.tabs.active())
        {
            let memory = inbox.memory().filter(|_| inbox.memory_error.is_none());
            let now = Instant::now();
            pane.memory_lookup.take_if(|l| !l.current(memory, now) || !l.belongs_to(menu.project.as_ref()));
            if let Some(lookup) = &pane.memory_lookup {
                for item in &mut items {
                    if let ListItem::Entry(card) = item
                        && let Some((_, crate::agent::memory::Edit::Project(p, _))) = &card.memory
                        && lookup.belongs_to(Some(p))
                    {
                        card.background = lookup.label(now);
                        break;
                    }
                }
            }
        }
        if matches!(menu.view, crate::chrome::inbox::View::History | crate::chrome::inbox::View::Memory)
            && menu.related.is_none() && !menu.manage_saved {
            sessions.attach(&mut items);
        }
        let size: LogicalSize<f32> = self.window.inner_size().to_logical(self.scale as f64);
        crate::chrome::card_text::prepare(&mut items, &menu.items, size.width, self.scale, &self.cache);
        if menu.items == items && count == menu.change_count { return; }
        let strip = self.strip_layout();
        let anchor = strip.count.right();
        if let Some(menu) = self.needs_you.as_mut() {
            menu.set_items(items);
            menu.clamp_to_view(size, anchor);
            self.window.request_redraw();
        }
    }

    /// Keep the open list's selection and draft, and the earlier-runs
    /// table's selection, to what is on screen.
    fn clamp_needs_you(&mut self) {
        let strip = self.strip_layout();
        let anchor = strip.count.right();
        let size: LogicalSize<f32> = self.window.inner_size().to_logical(self.scale as f64);
        if let Some(menu) = self.needs_you.as_mut() {
            crate::chrome::card_text::prepare(&mut menu.items, &[], size.width, self.scale, &self.cache);
            menu.review = None;
            menu.invalidate_frame();
            menu.clamp_to_view(size, anchor);
        }
        if let Some(menu) = self.history.as_mut() {
            menu.clamp_to_view(size);
        }
    }

    pub fn needs_you_open(&self) -> bool {
        self.needs_you.is_some()
    }

    pub fn next_grant_change(&self, now: Instant) -> Option<Instant> {
        self.grants.next_change(now)
    }

    fn close_needs_you(&mut self, jumping_to: Option<PaneId>) {
        if self.needs_you.take().is_none() { return; }
        // Jumping elsewhere never exposes this tab. Keep its reply open.
        if jumping_to.is_none() || jumping_to == self.active_id() {
            self.release_question();
        }
        self.window.request_redraw();
    }

    /// The panel fills the terminal below the existing tab strip.
    fn needs_you_layout(&self, menu: &NeedsYouMenu) -> DropdownLayout {
        let strip = self.strip_layout();
        let anchor = strip.count.right();
        menu.layout(self.window.inner_size().to_logical(self.scale as f64), anchor)
    }

    /// Open the find bar (or leave it open).
    fn open_find(&mut self) {
        if self.confirm.is_some() || self.tabs.is_empty() {
            return;
        }
        self.needs_you = None;
        self.tab_search = None;
        self.find.get_or_insert_with(Default::default);
        self.window.request_redraw();
    }

    fn close_find(&mut self) {
        self.find = None;
        self.window.request_redraw();
    }

    /// Look again for the find bar's query, and bring the current match
    /// into view when `show`.
    fn find_search(&mut self, show: bool) {
        self.find_stale = false;
        let Some(find) = self.find.as_mut() else { return };
        let mut term = self.tabs.active_item().term().lock();
        find.search(&term);
        if let (true, Some(found)) = (show, find.current()) {
            term.scroll_to_point(*found.start());
        }
        drop(term);
        self.window.request_redraw();
    }

    /// Step to the match before (`older`) or after the current one.
    fn find_step(&mut self, older: bool) {
        let Some(find) = self.find.as_mut() else { return self.open_find() };
        find.step(older);
        if let Some(found) = find.current() {
            self.tabs.active_item().term().lock().scroll_to_point(*found.start());
        }
        self.window.request_redraw();
    }

    /// Keys while the find bar is open: typing goes to the query. Shortcuts
    /// and the mouse are the window's as usual (`None`).
    fn find_input(&mut self, event: &WindowEvent) -> Option<WindowOutcome> {
        self.find.as_ref()?;
        let WindowEvent::KeyboardInput { event, .. } = event else { return None };
        if event.state != ElementState::Pressed || self.mods.super_key() || self.mods.control_key() {
            return None;
        }
        // Nothing typed here reaches the shell, releases included.
        self.swallow_release = Some(event.physical_key);
        match event.logical_key {
            Key::Named(NamedKey::Escape) => self.close_find(),
            Key::Named(NamedKey::Enter) => self.find_step(!self.mods.shift_key()),
            Key::Named(NamedKey::Backspace) => {
                if self.find.as_mut().is_some_and(|f| f.backspace()) {
                    self.find_search(true);
                }
            },
            _ => {
                let typed = event.text.as_ref().map(|t| t.to_string()).unwrap_or_default();
                if self.find.as_mut().is_some_and(|f| f.type_text(&typed)) {
                    self.find_search(true);
                }
            },
        }
        Some(WindowOutcome::Nothing)
    }

    /// Open the earlier-runs table over this window.
    pub fn open_history(&mut self, items: Vec<history_list::Item>) {
        if self.confirm.is_some() || !self.drag.is_idle() {
            return;
        }
        self.needs_you = None;
        self.tab_search = None;
        self.history = Some(HistoryMenu::new(items));
        self.list_wheel = 0.0;
        self.window.request_redraw();
    }

    fn history_layout(&self, menu: &HistoryMenu) -> history_list::HistoryLayout {
        menu.layout(self.window.inner_size().to_logical(self.scale as f64))
    }

    /// Input while the earlier-runs table is open: all of it is the
    /// table's, except what the window itself must still see.
    fn popup_layout(&self, popup: &crate::chrome::popup::Popup) -> crate::chrome::popup::PopupLayout {
        crate::chrome::popup::layout(self.window.inner_size().to_logical(self.scale as f64), popup)
    }

    /// The menu for the folded team tab `i` leads.
    fn open_team_popup(&mut self, i: usize) {
        use crate::chrome::popup::{Kind, Popup, team_lines};
        let Some(lead) = self.tabs.get(i).map(Pane::id) else { return };
        let ids = self.teams.members(lead);
        let order: Vec<usize> = ids.iter().filter_map(|id| self.tabs.position(|p| p.id() == *id)).collect();
        let TeamMark::Lead { members: dots, .. } = self.team_marks(&[i], &self.drawn_icons).remove(0) else { return };
        let members: Vec<(PaneId, String, Dot)> = order
            .iter()
            .zip(dots)
            .map(|(&k, dot)| {
                let id = self.tabs.get(k).expect("found above").id();
                (id, self.titles.get(&id).cloned().unwrap_or_else(placeholder_title).to_string(), dot)
            })
            .collect();
        // Under the pill it hangs from.
        let x = self.chip_of(i).map_or(self.strip_layout().tabs[i].rect.x, |chip| chip.x);
        self.popup = Some(Popup { kind: Kind::Hover(i), lines: team_lines(lead, &members), x, hovered: None });
        self.window.request_redraw();
    }

    /// What a right-click on tab `i` offers.
    fn open_tab_popup(&mut self, i: usize) {
        use crate::chrome::popup::{Kind, Popup, tab_lines};
        let Some(id) = self.tabs.get(i).map(Pane::id) else { return };
        let leads = (!self.teams.members(id).is_empty()).then(|| self.teams.is_folded(id));
        let lines = tab_lines(id, self.teams.lead_of(id), leads);
        self.popup = Some(Popup { kind: Kind::Context, lines, x: self.pointer().0, hovered: None });
        self.window.request_redraw();
    }

    fn popup_act(&mut self, act: crate::chrome::popup::Act, app: &AppCtx) -> WindowOutcome {
        use crate::chrome::popup::Act;
        let at = |id: PaneId, tabs: &Tabs<Pane>| tabs.position(|p| p.id() == id);
        match act {
            Act::GoTo(id) => {
                if let Some(i) = at(id, &self.tabs) {
                    self.change_tabs(app, |t| t.select(i));
                }
            },
            Act::Fold(lead) => {
                if let Some(i) = at(lead, &self.tabs) {
                    self.toggle_fold(i, app);
                }
            },
            Act::Leave(id) => self.teams.leave(id),
            Act::CloseTab(id) => {
                if let Some(i) = at(id, &self.tabs) {
                    return self.request_close_tab(i, app);
                }
            },
        }
        WindowOutcome::Nothing
    }

    /// Input while a tab's menu is up. `None`: not the menu's, carry on.
    fn popup_input(&mut self, event: &WindowEvent, app: &AppCtx) -> Option<WindowOutcome> {
        use crate::chrome::popup::{Kind, Line, hit};
        let popup = self.popup.as_ref()?;
        let kind = popup.kind;
        match event {
            WindowEvent::KeyboardInput { event, .. } if event.state == ElementState::Pressed => {
                self.popup = None;
                self.window.request_redraw();
                if event.logical_key != Key::Named(NamedKey::Escape) {
                    // Typing is for the terminal; the menu just goes.
                    return None;
                }
                self.swallow_release = Some(event.physical_key);
                Some(WindowOutcome::Nothing)
            },
            WindowEvent::CursorMoved { position, .. } => {
                self.mouse.pos = (position.x, position.y);
                let (x, y) = self.pointer();
                let layout = self.popup_layout(popup);
                let over = hit(&layout, popup, x, y);
                // A hover menu lasts while the pointer is on its tab or on it
                // (the few px between them included).
                let on_menu = layout.panel.contains(x, y) || (y < layout.panel.y && y >= StripMetrics::HEIGHT - 2.0 && x >= layout.panel.x && x < layout.panel.right());
                let stays = match kind {
                    Kind::Context => true,
                    // From the pill down onto the menu, without a gap to fall into.
                    Kind::Hover(i) => on_menu || self.chip_of(i).is_some_and(|chip| crate::chrome::popup::hover_stays(layout.panel, chip, x, y)),
                };
                if !stays {
                    self.popup = None;
                } else if let Some(popup) = self.popup.as_mut() {
                    popup.hovered = over;
                }
                self.window.request_redraw();
                // On the menu the pointer is the menu's; elsewhere the strip
                // still shows what it is over.
                on_menu.then_some(WindowOutcome::Nothing)
            },
            WindowEvent::MouseInput { state: ElementState::Pressed, button, .. } => {
                let (x, y) = self.pointer();
                let layout = self.popup_layout(popup);
                let inside = layout.panel.contains(x, y);
                let act = (*button == MouseButton::Left).then(|| hit(&layout, popup, x, y)).flatten().and_then(|i| match popup.lines.get(i) {
                    Some(Line::Pick { act, .. }) => Some(*act),
                    _ => None,
                });
                if act.is_some() || !inside {
                    self.popup = None;
                    self.window.request_redraw();
                }
                match act {
                    Some(act) => Some(self.popup_act(act, app)),
                    // On the menu but on nothing: stays up. Elsewhere: the
                    // click is for whatever is there.
                    None => inside.then_some(WindowOutcome::Nothing),
                }
            },
            WindowEvent::MouseInput { .. } => {
                let (x, y) = self.pointer();
                self.popup_layout(popup).panel.contains(x, y).then_some(WindowOutcome::Nothing)
            },
            WindowEvent::Focused(false) => {
                self.popup = None;
                None
            },
            _ => None,
        }
    }

    pub(crate) fn refresh_updates(&self) {
        self.window.request_redraw();
    }

    fn refresh_tab_search(&mut self, home: &Path) {
        let Some(menu) = self.tab_search.as_mut() else { return };
        let tabs = self.tabs.iter().map(|pane| {
            let id = pane.id();
            let title = self.titles.get(&id).cloned().unwrap_or_else(placeholder_title);
            let status = pane.status();
            let agent = match status.agent() {
                Some("claude") => "Claude Code",
                Some("codex") => status.codex_link().map_or("Codex", |link| link.label()),
                other => other.unwrap_or_default(),
            };
            let folder = status.session_cwd().map(Path::new).or_else(|| self.cwds.get(&id).map(PathBuf::as_path))
                .map(|cwd| crate::chrome::tip::home_relative(cwd, home)).unwrap_or(title.folder);
            TabRow { id, title: title.program, agent: agent.into(), folder, last_interaction: pane.last_interaction }
        }).collect();
        menu.refresh(tabs, self.tabs.active_item().id(), self.window.inner_size().height as f32 / self.scale);
    }

    fn toggle_tab_search(&mut self, app: &AppCtx) {
        if self.tab_search.take().is_none() && !self.tabs.is_empty() {
            self.popup = None;
            self.history = None;
            self.find = None;
            self.needs_you = None;
            self.set_hover(None);
            self.list_wheel = 0.0;
            // The first click can open search before the window receives focus.
            self.note_visit();
            self.tab_search = Some(TabSearch::default());
            self.refresh_link();
            self.refresh_tab_search(&app.home);
        }
        self.window.request_redraw();
    }

    fn paste_tab_search(&mut self, app: &mut AppCtx) {
        if let Some(menu) = self.tab_search.as_mut()
            && menu.update_page.is_none()
            && let Some(text) = app.clipboard().and_then(|c| c.get_text().ok()) {
            menu.type_text(text.lines().next().unwrap_or_default());
            self.window.request_redraw();
        }
    }

    /// The query and navigation belong to the menu, including IME input.
    fn tab_search_input(&mut self, event: &WindowEvent, app: &mut AppCtx) -> Option<WindowOutcome> {
        self.tab_search.as_ref()?;
        let size: LogicalSize<f32> = self.window.inner_size().to_logical(self.scale as f64);
        if self.tab_search.as_ref()?.update_page.is_some() {
            return self.update_page_input(event, size, app);
        }
        let mut pick = None;
        match event {
            WindowEvent::KeyboardInput { event, .. } => {
                if event.state == ElementState::Released {
                    if self.swallow_release == Some(event.physical_key) { self.swallow_release = None; }
                    return Some(WindowOutcome::Nothing);
                }
                self.swallow_release = Some(event.physical_key);
                let shortcut = match_shortcut(&event.key_without_modifiers(), self.mods, cfg!(target_os = "macos"));
                let menu = self.tab_search.as_mut()?;
                match event.logical_key {
                    Key::Named(NamedKey::Escape) => self.tab_search = None,
                    Key::Named(NamedKey::Enter) => pick = menu.picked(),
                    Key::Named(NamedKey::F1) => menu.update_page = Some(Default::default()),
                    Key::Named(NamedKey::Tab) if !event.repeat => {
                        menu.set_scope(menu.scope.other(), size.height);
                        self.list_wheel = 0.0;
                    },
                    Key::Named(NamedKey::ArrowUp) => menu.step(-1, size.height),
                    Key::Named(NamedKey::ArrowDown) => menu.step(1, size.height),
                    Key::Named(NamedKey::Home) => menu.step(isize::MIN, size.height),
                    Key::Named(NamedKey::End) => menu.step(isize::MAX, size.height),
                    Key::Named(NamedKey::Backspace) if self.mods.super_key() || self.mods.control_key() => menu.clear(),
                    Key::Named(NamedKey::Backspace) => menu.backspace(),
                    _ if shortcut == Some(Action::Paste) => self.paste_tab_search(app),
                    _ if shortcut == Some(Action::SearchTabs) => self.tab_search = None,
                    _ if !self.mods.super_key() && !self.mods.control_key() => {
                        if let Some(text) = &event.text { menu.type_text(text); }
                    },
                    _ => {},
                }
            },
            WindowEvent::Ime(Ime::Commit(text)) => self.tab_search.as_mut()?.type_text(text),
            WindowEvent::CursorMoved { position, .. } => {
                self.mouse.pos = (position.x, position.y);
                let (x, y) = self.pointer();
                let anchor = self.strip_layout().search.right();
                let menu = self.tab_search.as_mut()?;
                if let Some(i) = menu.layout(size, anchor).hit(x, y) {
                    menu.selected = i;
                }
            },
            WindowEvent::MouseInput { state, button: MouseButton::Left, .. } => {
                let point = self.pointer();
                let anchor = self.strip_layout().search.right();
                let menu = self.tab_search.as_mut()?;
                let layout = menu.layout(size, anchor);
                match menu.click(&layout, point, *state == ElementState::Pressed) {
                    Some(SearchAction::Updates) => menu.update_page = Some(Default::default()),
                    Some(SearchAction::Clear) => menu.clear(),
                    Some(SearchAction::Filter(scope)) => {
                        menu.set_scope(scope, size.height);
                        self.list_wheel = 0.0;
                    },
                    Some(SearchAction::Dismiss) => self.tab_search = None,
                    Some(SearchAction::Select(id)) => pick = Some(id),
                    None => {},
                }
            },
            WindowEvent::MouseWheel { delta, .. } => {
                self.list_wheel += crate::chrome::wheel_px(delta, self.scale) / crate::chrome::tab_search::ROW_H;
                let rows = self.list_wheel.trunc();
                self.list_wheel -= rows;
                self.tab_search.as_mut()?.scroll(rows as isize, size.height);
            },
            WindowEvent::MouseInput { .. } | WindowEvent::Ime(_) | WindowEvent::DroppedFile(_) => {},
            _ => return None,
        }
        if let Some(id) = pick {
            self.tab_search = None;
            self.select_pane(id, app);
        }
        self.window.request_redraw();
        Some(WindowOutcome::Nothing)
    }

    fn update_page_input(&mut self, event: &WindowEvent, size: LogicalSize<f32>, app: &mut AppCtx) -> Option<WindowOutcome> {
        use crate::chrome::updates::{Action as Update, Layout};
        let action = match event {
            WindowEvent::KeyboardInput { event, .. } => {
                if event.state == ElementState::Released {
                    if self.swallow_release == Some(event.physical_key) { self.swallow_release = None; }
                    return Some(WindowOutcome::Nothing);
                }
                self.swallow_release = Some(event.physical_key);
                if event.repeat { return Some(WindowOutcome::Nothing); }
                let page = self.tab_search.as_mut()?.update_page.as_mut()?;
                page.key(&event.logical_key, self.mods.shift_key(), app.updates.can_schedule())
            }
            WindowEvent::CursorMoved {position,..} => {
                self.mouse.pos = (position.x, position.y);
                return Some(WindowOutcome::Nothing);
            }
            WindowEvent::MouseInput {state, button:MouseButton::Left,..} => {
                let point = self.pointer();
                let anchor = self.strip_layout().search.right();
                let menu = self.tab_search.as_mut()?;
                let layout = Layout::new(menu.layout(size,anchor).panel);
                menu.update_page.as_mut()?.click(&layout, point, *state == ElementState::Pressed)
            }
            WindowEvent::MouseInput { .. } | WindowEvent::Ime(_) | WindowEvent::DroppedFile(_) | WindowEvent::MouseWheel { .. } => None,
            _ => return None,
        };
        match action {
            Some(Update::Close) => self.tab_search = None,
            Some(Update::Back) => self.tab_search.as_mut()?.update_page = None,
            Some(Update::Check) => app.updates.check(app.proxy.clone(), true),
            Some(Update::Toggle) => app.updates.toggle(),
            Some(Update::Notes) => open_target(&app.updates.notes_url()),
            None => {}
        }
        self.window.request_redraw();
        Some(WindowOutcome::Nothing)
    }

    fn history_input(&mut self, event: &WindowEvent) -> Option<WindowOutcome> {
        let size: winit::dpi::LogicalSize<f32> = self.window.inner_size().to_logical(self.scale as f64);
        let menu = self.history.as_mut()?;
        let picked = match event {
            WindowEvent::KeyboardInput { event, .. } => {
                if event.state != ElementState::Pressed {
                    return None;
                }
                // Nothing typed here reaches the shell, releases included.
                self.swallow_release = Some(event.physical_key);
                match event.logical_key {
                    Key::Named(NamedKey::ArrowUp) => {
                        menu.move_selection(-1);
                        menu.reveal(size);
                    },
                    Key::Named(NamedKey::ArrowDown) => {
                        menu.move_selection(1);
                        menu.reveal(size);
                    },
                    Key::Named(NamedKey::Enter) => {
                        let pick = menu.picked();
                        self.history = None;
                        self.window.request_redraw();
                        return Some(pick.map_or(WindowOutcome::Nothing, WindowOutcome::HistoryPick));
                    },
                    Key::Named(NamedKey::Escape) => self.history = None,
                    _ => {},
                }
                None
            },
            WindowEvent::CursorMoved { position, .. } => {
                // The row under the pointer is the one selected.
                self.mouse.pos = (position.x, position.y);
                let (x, y) = self.pointer();
                let menu = self.history.as_ref()?;
                let over = history_list::hit(&self.history_layout(menu), x, y);
                if let (Some(row), Some(menu)) = (over, self.history.as_mut()) {
                    menu.selected = Some(row);
                }
                None
            },
            WindowEvent::MouseInput { state: ElementState::Pressed, button: MouseButton::Left, .. } => {
                let (x, y) = self.pointer();
                let menu = self.history.as_ref()?;
                let layout = self.history_layout(menu);
                let pick = history_list::hit(&layout, x, y).and_then(|row| menu.items.get(row)).map(history_list::Item::pick);
                if pick.is_some() || !layout.panel.contains(x, y) {
                    // A row, or anywhere outside: either way the table goes.
                    self.history = None;
                }
                pick
            },
            WindowEvent::MouseWheel { delta, .. } => {
                // A row at a time, a trackpad's pixels gathered up.
                self.list_wheel += crate::chrome::wheel_px(delta, self.scale) / history_list::HistoryMetrics::TAB_H;
                let rows = self.list_wheel.trunc();
                self.list_wheel -= rows;
                menu.scroll(rows as i32, size);
                None
            },
            WindowEvent::MouseInput { .. } | WindowEvent::Ime(_) => None,
            // Resizes, redraws, focus: the window's as usual.
            _ => return None,
        };
        self.window.request_redraw();
        Some(picked.map_or(WindowOutcome::Nothing, WindowOutcome::HistoryPick))
    }

    /// Input while the needs-you list is open. `None`: not the list's
    /// business, handle it as usual.
    fn inbox_input(&mut self, event: &WindowEvent, app: &mut AppCtx) -> Option<WindowOutcome> {
        use crate::agent::inbox::{Change, Delivery};
        use crate::chrome::inbox::Action as Act;
        let menu = self.needs_you.as_ref()?;
        let layout = self.needs_you_layout(menu);
        let (x, y) = self.pointer();
        let menu = self.needs_you.as_mut()?;
        let edit = menu.editor.as_mut()?;
        let mut submit = false;
        let mut cancel = false;
        match event {
            WindowEvent::KeyboardInput { event, .. } if event.state == ElementState::Pressed => {
                self.swallow_release = Some(event.physical_key);
                if !edit.pending {
                    if match_shortcut(&event.key_without_modifiers(), self.mods, cfg!(target_os = "macos"))
                        == Some(Action::Paste)
                    {
                        if let Some(text) = app.clipboard().and_then(|c| c.get_text().ok()) {
                            edit.insert(&text);
                        }
                    } else {
                        match event.logical_key {
                            Key::Named(NamedKey::Escape) => cancel = true,
                            Key::Named(NamedKey::Enter) => submit = !event.repeat && self.mods.is_empty(),
                            Key::Named(NamedKey::Backspace) => {
                                edit.over_limit = false;
                                if edit.sharing() && (self.mods.super_key() || self.mods.control_key()) {
                                    edit.draft.clear();
                                } else {
                                    edit.draft.pop();
                                }
                            }
                            Key::Named(NamedKey::ArrowUp) => edit.offset = edit.offset.saturating_sub(1),
                            Key::Named(NamedKey::ArrowDown) => edit.offset += 1,
                            _ if !self.mods.super_key() && !self.mods.control_key() => {
                                edit.insert(event.text.as_deref().unwrap_or_default())
                            }
                            _ => {}
                        }
                    }
                }
            }
            WindowEvent::Ime(Ime::Commit(text)) => edit.insert(text),
            WindowEvent::MouseWheel { delta, .. } => {
                let dy = crate::chrome::wheel_px(delta, self.scale);
                edit.offset = edit.offset.saturating_add_signed((dy / 21.0).round() as isize);
            }
            WindowEvent::MouseInput { state: ElementState::Pressed, button: MouseButton::Left, .. } => {
                let dialog = edit.layout(layout.panel, &self.cache, self.scale);
                submit = dialog.submit.contains(x, y);
                cancel = dialog.cancel.contains(x, y) && edit.action != Act::Inspect;
            }
            WindowEvent::DroppedFile(_) | WindowEvent::Ime(_) | WindowEvent::MouseInput { .. } => {}
            _ => return None,
        }
        self.window.request_redraw();
        if edit.pending {
            return Some(WindowOutcome::Nothing);
        }
        if submit && edit.opened.elapsed() >= crate::chrome::needs_you::ANSWER_SETTLE && menu.presented() {
            let edit = menu.editor.as_mut()?;
            if edit.action == Act::Inspect {
                cancel = true;
            } else if edit.action == Act::Resume {
                let session = edit.card.session.clone();
                if let Some(tab) = edit.card.resume_tab(&menu.items) {
                    if let Ok(pane) = Pane::spawn(self.grid(), app.proxy.clone(), None, tab.cwd.as_deref()) {
                        self.close_needs_you(None);
                        app.inbox_sessions.started(session, pane.id());
                        self.restore_pane(&pane, &tab, None);
                        self.change_tabs(app, |t| t.insert_after_active(pane));
                    } else if let Some(edit) = self.needs_you.as_mut()?.editor.as_mut() {
                        edit.warning = Some("Could not open a tab for the saved session.");
                    }
                } else {
                    edit.warning = Some("The project or session changed. Check the original tab.");
                }
                return Some(WindowOutcome::Nothing);
            } else if edit.confirming() || edit.sharing() {
                if let Some((revision, op)) = &edit.card.memory
                    && edit.limit_warning().is_none() && (edit.confirming() || !edit.draft.trim().is_empty()) {
                    match app.inbox.edit_memory(*revision, op, &edit.draft) {
                        Ok(()) => cancel = true,
                        Err(e) => edit.warning = Some(e),
                    }
                }
            } else if !edit.over_limit && !edit.draft.trim().is_empty() {
                if edit.action == Act::Draft || (edit.action == Act::Reply && edit.warning.is_some()) {
                    if app.clipboard().is_none_or(|c| c.set_text(edit.draft.clone()).is_err()) {
                        edit.warning = Some("Clipboard unavailable. Your draft is still here.");
                        return Some(WindowOutcome::Nothing);
                    }
                    if edit.action == Act::Draft && edit.warning.is_none() {
                        let card = &edit.card;
                        if let Some(pane) = card.pane && menu.items.iter().any(|item| matches!(item,
                            ListItem::Entry(current) if current.pane == Some(pane) && current.session == card.session && current.stamp()==card.stamp())) {
                            self.close_needs_you(Some(pane));
                            return Some(WindowOutcome::JumpTo(pane));
                        }
                        edit.warning = Some("The session changed. Draft copied. Check the tab before pasting.");
                    }
                    return Some(WindowOutcome::Nothing);
                }
                if edit.action == Act::Reply {
                    let (Some(ticket), Some(pane)) = (edit.card.update, edit.card.pane) else {
                        return Some(WindowOutcome::Nothing);
                    };
                    let current = edit.card.record.as_ref().is_none_or(|r| app.inbox.records().contains(r));
                    if !current || app.inbox.deliveries.contains_key(&ticket) {
                        edit.warning = Some("This decision or session changed. Check the tab before replying.");
                        return Some(WindowOutcome::Nothing);
                    }
                    edit.opened = Instant::now();
                    edit.pending = true;
                    let answer = edit.card.record.as_ref().map(|r| (r.id, r.version, edit.draft.clone()));
                    app.inbox.deliveries.insert(
                        ticket,
                        Delivery { pane, session: edit.card.session.clone(), since: edit.opened, result: None, answer },
                    );
                    return Some(WindowOutcome::Followup { pane, ticket, text: edit.draft.clone() });
                }
                if let Some(r) = &edit.card.record {
                    if app.inbox.edit(r.id, r.version, Change::Close, &edit.draft) {
                        cancel = true;
                    } else {
                        edit.warning = Some(if app.inbox.unsaved {
                            "Answer not saved. Try saving again. Your draft is still here."
                        } else {
                            "The log changed. Close this draft and check the latest entry."
                        });
                    }
                }
            }
        }
        if cancel {
            menu.editor = None;
            menu.invalidate_frame();
        }
        Some(WindowOutcome::Nothing)
    }

    fn find_in_inbox(&mut self, app: &mut AppCtx) {
        use crate::chrome::inbox::{View, search::Hit};
        let Some(menu) = self.needs_you.as_ref() else { return };
        if menu.editor.is_some() || menu.review.is_some() || menu.typing().is_some() {
            return;
        }
        let history = !matches!(menu.view, View::Memory | View::History);
        let project = if history {
            app.inbox.refresh();
            self.active_pane().and_then(|id| self.pane_project(id))
        } else { None };
        let Some(menu) = self.needs_you.as_mut() else { return };
        menu.leave_related();
        if history {
            menu.project = project;
            menu.view = View::History;
            menu.manage_saved = false;
        }
        menu.search_click(Hit::Field);
        self.window.request_redraw();
    }

    fn needs_you_input(&mut self, event: &WindowEvent, app: &mut AppCtx) -> Option<WindowOutcome> {
        if self.needs_you.as_ref()?.editor.is_some() {
            return self.inbox_input(event,app);
        }
        self.needs_you.as_ref()?;
        // Where the list is, to keep what is selected in view.
        let size: winit::dpi::LogicalSize<f32> = self.window.inner_size().to_logical(self.scale as f64);
        let strip = self.strip_layout();
        let anchor = strip.count.right();
        let pointer = self.pointer();
        let menu = self.needs_you.as_mut()?;
        if let Some(review) = menu.review.as_mut() {
            use crate::chrome::choice_review::Action as Review;
            let action = match event {
                WindowEvent::MouseWheel { delta, .. } => {
                    review.scroll(crate::chrome::wheel_px(delta, self.scale));
                    None
                },
                WindowEvent::MouseInput { state: ElementState::Pressed, button: MouseButton::Left, .. } => review.hit(pointer.0, pointer.1),
                WindowEvent::KeyboardInput { event, .. } if event.state == ElementState::Pressed => {
                    self.swallow_release = Some(event.physical_key);
                    match event.logical_key {
                        Key::Named(NamedKey::Escape) => Some(Review::Back),
                        Key::Named(NamedKey::ArrowDown | NamedKey::ArrowRight | NamedKey::PageDown) => Some(Review::Next),
                        Key::Named(NamedKey::ArrowUp | NamedKey::ArrowLeft | NamedKey::PageUp) => Some(Review::Previous),
                        Key::Named(NamedKey::Enter) if !event.repeat && self.mods.is_empty() => Some(Review::Choose),
                        _ => None,
                    }
                },
                WindowEvent::DroppedFile(_) | WindowEvent::Ime(_) | WindowEvent::MouseInput { .. } => None,
                _ => return None,
            };
            self.window.request_redraw();
            return Some(action.and_then(|a| menu.review_action(a)).map_or(WindowOutcome::Nothing, WindowOutcome::Answer));
        }
        // The overlay owns text and drops. No paths or IME commits
        // should reach the shell behind it.
        if let WindowEvent::Ime(Ime::Commit(text)) = event {
            if menu.search_enabled() && menu.search.focused {
                menu.search_text(text);
                self.window.request_redraw();
            } else if menu.typing().is_some() {
                menu.reveal_editor(size, anchor);
                menu.type_text(&text.lines().collect::<Vec<_>>().join(" "));
                self.window.request_redraw();
            }
            return Some(WindowOutcome::Nothing);
        }
        if matches!(event, WindowEvent::DroppedFile(_) | WindowEvent::Ime(_)) {
            return Some(WindowOutcome::Nothing);
        }
        if let WindowEvent::MouseWheel { delta, .. } = event {
            // By the point: a card taller than the list can be read through.
            menu.scroll(crate::chrome::wheel_px(delta, self.scale), size, anchor);
            self.window.request_redraw();
            return Some(WindowOutcome::Nothing);
        }
        match event {
            WindowEvent::KeyboardInput { event, .. } => {
                if event.state != ElementState::Pressed {
                    return None;
                }
                // Nothing typed here reaches the shell, releases included.
                self.swallow_release = Some(event.physical_key);
                if let Some(action @ (Action::Paste | Action::Find)) =
                    match_shortcut(&event.key_without_modifiers(), self.mods, cfg!(target_os = "macos"))
                {
                    return Some(self.menu_action(action, app));
                }
                if menu.search_enabled() && menu.search.focused {
                    use crate::chrome::inbox::{Action as Act, Editor, search::Hit};
                    match &event.logical_key {
                        Key::Named(NamedKey::Escape) if event.repeat => {}
                        Key::Named(NamedKey::Escape) if menu.search.open.is_some() => menu.search_click(Hit::Field),
                        Key::Named(NamedKey::Escape) if menu.search.active() => menu.search_click(Hit::Reset),
                        Key::Named(NamedKey::Escape | NamedKey::Tab) => {
                            menu.search.focused = false;
                            menu.search.open = None;
                        }
                        Key::Named(NamedKey::Backspace) => {
                            menu.search.backspace(self.mods.super_key() || self.mods.control_key());
                            menu.search_changed();
                        }
                        Key::Named(NamedKey::ArrowLeft) => menu.horizontal(-1, size, anchor),
                        Key::Named(NamedKey::ArrowRight) => menu.horizontal(1, size, anchor),
                        Key::Named(NamedKey::ArrowUp) => menu.step(-1, size, anchor),
                        Key::Named(NamedKey::ArrowDown) => menu.step(1, size, anchor),
                        Key::Named(NamedKey::Enter) => {
                            if !event.repeat && menu.presented() && let Some(c) = menu.selected_entry() {
                                menu.editor = Some(Editor::new(c.clone(), Act::Inspect));
                                menu.invalidate_frame();
                            }
                        }
                        Key::Character(_) | Key::Named(NamedKey::Space)
                            if !self.mods.super_key() && !self.mods.control_key() => {
                                menu.search_text(event.text.as_deref().unwrap_or_default());
                            }
                        _ => {}
                    }
                    self.window.request_redraw();
                    return Some(WindowOutcome::Nothing);
                }
                if menu.typing().is_some() {
                    menu.reveal_editor(size, anchor);
                    // An answer is being typed: the keys are its text.
                    match event.logical_key {
                        Key::Named(NamedKey::Escape) => menu.stop_typing(),
                        Key::Named(NamedKey::Backspace) => menu.backspace(),
                        Key::Named(NamedKey::Enter) => {
                            if !event.repeat && let Some((pane, text)) = menu.typed()
                                && let Some(submission) = menu.submission(pane, Response::Text(text))
                            {
                                menu.stop_typing();
                                return Some(WindowOutcome::Answer(submission));
                            }
                        },
                        _ if self.mods.super_key() || self.mods.control_key() => {},
                        _ => menu.type_text(event.text.as_deref().unwrap_or_default()),
                    }
                    self.window.request_redraw();
                    return Some(WindowOutcome::Nothing);
                }
                match event.logical_key {
                    Key::Named(NamedKey::Tab) if !event.repeat && self.mods.is_empty() => {
                        return Some(WindowOutcome::FilterNeedsYou(!menu.changes_only));
                    },
                    Key::Named(NamedKey::ArrowLeft) => menu.horizontal(-1, size, anchor),
                    Key::Named(NamedKey::ArrowRight) => menu.horizontal(1, size, anchor),
                    Key::Named(NamedKey::ArrowUp) => menu.step(-1, size, anchor),
                    Key::Named(NamedKey::ArrowDown) => menu.step(1, size, anchor),
                    Key::Named(NamedKey::Enter) if event.repeat || !menu.presented() => {},
                    Key::Named(NamedKey::Enter) if menu.selected_entry().is_some() && menu.selected_pane().is_none() => {
                        menu.editor = Some(crate::chrome::inbox::Editor::new(menu.selected_entry()?.clone(),crate::chrome::inbox::Action::Inspect));
                        menu.invalidate_frame();
                    }
                    Key::Named(NamedKey::Enter) => {
                        let pane = menu.selected_pane();
                        self.close_needs_you(pane);
                        return Some(pane.map_or(WindowOutcome::Nothing, WindowOutcome::JumpTo));
                    },
                    Key::Named(NamedKey::Escape) if menu.related.is_some() => menu.leave_related(),
                    Key::Named(NamedKey::Escape) if menu.search.active() => {
                        menu.search = Default::default();
                        menu.search_changed();
                    }
                    Key::Named(NamedKey::Escape) => self.close_needs_you(None),
                    Key::Character(ref c) if menu.presented() && !event.repeat && !self.mods.intersects(ModifiersState::SUPER | ModifiersState::CONTROL | ModifiersState::ALT) => {
                        if c.eq_ignore_ascii_case("r") && let Some(card) = menu.selected_entry() {
                            use crate::chrome::inbox::{Action as Act, Editor};
                            let action = if card.direct { Act::Reply }
                                else if card.pane.is_some() && card.memory.is_none() && card.record.as_ref().is_none_or(|r|r.kind==crate::agent::inbox::Kind::Decision && r.outcome.is_none()) { Act::Draft }
                                else { Act::Inspect };
                            menu.editor = Some(Editor::new(card.clone(),action));
                            menu.invalidate_frame();
                            self.window.request_redraw();
                            return Some(WindowOutcome::Nothing);
                        }
                        match menu.key_answer(c, size, anchor) {
                            Some(ListHit::Answer(pane, answer)) => {
                                return Some(menu.submission(pane, Response::Button(answer)).map_or(WindowOutcome::Nothing, WindowOutcome::Answer));
                            },
                            Some(ListHit::Review(pane, index)) => menu.inspect(pane, index, menu.layout(size, anchor).panel, self.scale, &self.cache),
                            Some(ListHit::Type(pane)) => menu.start_typing(pane),
                            Some(ListHit::TakeBack(pane, rule)) => return Some(WindowOutcome::TakeBack { pane, rule }),
                            _ => {},
                        }
                    },
                    _ => {},
                }
                self.window.request_redraw();
                Some(WindowOutcome::Nothing)
            },
            WindowEvent::MouseInput { state: ElementState::Pressed, button: MouseButton::Left, .. } => {
                let (x, y) = self.pointer();
                let menu = self.needs_you.as_ref()?;
                if !menu.presented() {
                    return Some(WindowOutcome::Nothing);
                }
                let layout = self.needs_you_layout(menu);
                if let Some(only) = layout.filter_hit(&menu.items, x, y) {
                    let next = if matches!(menu.items.first(), Some(ListItem::Nav(_))) { !menu.changes_only } else { only };
                    return Some(WindowOutcome::FilterNeedsYou(next));
                }
                if layout.viewport.contains(x, y)
                    && menu.typing().is_none()
                    && let Some((k, rect)) = layout.items.iter().enumerate().find(|(_, r)| r.contains(x, y))
                {
                    use crate::agent::inbox::Change;
                    use crate::chrome::inbox::{Action as Act, Editor};
                    match &menu.items[layout.first + k] {
                        ListItem::Nav(nav) => {
                            if let Some(bar) = nav.search
                                && let Some(hit) = bar.layout(&menu.search, *rect).hit(x, y)
                            {
                                self.needs_you.as_mut()?.search_click(hit);
                                self.window.request_redraw();
                                return Some(WindowOutcome::Nothing);
                            }
                            if let Some((view, _, _)) = nav.tabs(*rect).into_iter().find(|(_, _, r)| r.contains(x, y)) {
                                let project = if matches!(view, crate::chrome::inbox::View::Memory | crate::chrome::inbox::View::History) {
                                    app.inbox.refresh();
                                    self.active_pane().and_then(|id| self.pane_project(id))
                                } else { None };
                                let menu = self.needs_you.as_mut()?;
                                menu.project = project;
                                menu.related = None;
                                menu.manage_saved = false;
                                menu.search = Default::default();
                                menu.view = view;
                                menu.show_changes(false);
                                menu.offset = 0.0;
                                menu.invalidate_frame();
                                self.window.request_redraw();
                            }
                            return Some(WindowOutcome::Nothing);
                        }
                        ListItem::Entry(card) => {
                            let action = card
                                .actions(*rect)
                                .into_iter()
                                .find(|(_, r)| r.contains(x, y) && layout.shows(*r))
                                .map_or(Act::Inspect, |(a, _)| a);
                            let card = card.clone();
                            if let Some(menu) = self.needs_you.as_mut() {
                                menu.search.open = None;
                            }
                            self.window.request_redraw();
                            match action {
                                Act::Related => {
                                    app.inbox.refresh();
                                    let menu = self.needs_you.as_mut()?;
                                    menu.related = crate::chrome::inbox::related::Panel::open(
                                        &card,
                                        menu.offset,
                                    );
                                    menu.offset = 0.0;
                                    menu.invalidate_frame();
                                }
                                Act::Back => self.needs_you.as_mut()?.leave_related(),
                                Act::Browse | Act::Hide => {
                                    let menu = self.needs_you.as_mut()?;
                                    if let Some(panel) = &mut menu.related {
                                        if action == Act::Browse {
                                            panel.browse = true;
                                        } else {
                                            panel.hide(&card);
                                        }
                                    }
                                    menu.invalidate_frame();
                                }
                                Act::UseDraft
                                | Act::Link
                                | Act::Conflict
                                | Act::Supersede
                                | Act::Unlink => {
                                    app.inbox.refresh();
                                    let menu = self.needs_you.as_mut()?;
                                    if let Some(panel) = &menu.related
                                        && let Some(memory) = app.inbox.memory()
                                        && app.inbox.memory_error.is_none()
                                        && let Some(editor) =
                                            panel.editor(&menu.items, &card, action, memory)
                                    {
                                        if action == Act::UseDraft {
                                            menu.leave_related();
                                        }
                                        menu.editor = Some(editor);
                                    }
                                    menu.invalidate_frame();
                                }
                                Act::Open => {
                                    if let Some(pane) = card.pane {
                                        self.close_needs_you(Some(pane));
                                        return Some(WindowOutcome::JumpTo(pane));
                                    }
                                }
                                Act::Manage => {
                                    let menu = self.needs_you.as_mut()?;
                                    menu.manage_saved = !menu.manage_saved;
                                    menu.search = Default::default();
                                    menu.offset = 0.0;
                                    menu.invalidate_frame();
                                }
                                Act::Disable => {
                                    if let Some((rev, edit)) = &card.memory {
                                        // If saving failed, reveal the error on the settings cards.
                                        if app.inbox.edit_memory(*rev, edit, "").is_err() {
                                            self.needs_you.as_mut()?.offset = 0.0;
                                        }
                                    }
                                    self.needs_you.as_mut()?.invalidate_frame();
                                }
                                Act::Pin => app.inbox.pin_from(&card.session, &card.title, &card.message, card.pane.zip(card.update)),
                                Act::Dismiss => {
                                    if let Some((pane, update)) = card.pane.zip(card.update) {
                                        app.inbox.dismiss_suggestion(pane, update);
                                        self.needs_you.as_mut()?.invalidate_frame();
                                    }
                                }
                                Act::Acknowledge | Act::Reopen => {
                                    if let Some(r) = card.record {
                                        app.inbox.edit(
                                            r.id,
                                            r.version,
                                            if action == Act::Reopen { Change::Reopen } else { Change::Acknowledge },
                                            "",
                                        );
                                    }
                                }
                                _ => {
                                    let menu = self.needs_you.as_mut()?;
                                    menu.editor = Some(Editor::new(card, action));
                                    menu.invalidate_frame();
                                }
                            }
                            return Some(WindowOutcome::Nothing);
                        }
                        _ => {}
                    }
                }
                let hit = list_hit(&layout, &menu.items, x, y);
                if let Some(ListHit::Answer(pane, answer)) = hit {
                    let submission = menu.submission(pane, Response::Button(answer));
                    // The list stays: there may be more to answer. A
                    // half-typed answer was for the question before.
                    if submission.is_some() && let Some(menu) = self.needs_you.as_mut() {
                        menu.stop_typing();
                    }
                    return Some(submission.map_or(WindowOutcome::Nothing, WindowOutcome::Answer));
                }
                if let Some(ListHit::Review(pane, index)) = hit {
                    self.needs_you.as_mut()?.inspect(pane, index, layout.panel, self.scale, &self.cache);
                    self.window.request_redraw();
                    return Some(WindowOutcome::Nothing);
                }
                if let Some(ListHit::Type(pane)) = hit {
                    // The list stays, to be typed in.
                    if let Some(menu) = self.needs_you.as_mut() {
                        menu.start_typing(pane);
                    }
                    self.window.request_redraw();
                    return Some(WindowOutcome::Nothing);
                }
                if hit.is_some() || !layout.panel.contains(x, y) {
                    // A row, or anywhere outside: either way the list goes.
                    self.close_needs_you(match hit {
                        Some(ListHit::Jump(pane)) => Some(pane),
                        _ => None,
                    });
                }
                Some(match hit {
                    Some(ListHit::Jump(pane)) => WindowOutcome::JumpTo(pane),
                    _ => WindowOutcome::Nothing,
                })
            },
            WindowEvent::MouseInput { .. } | WindowEvent::MouseWheel { .. } | WindowEvent::Ime(_) => {
                Some(WindowOutcome::Nothing)
            },
            _ => None,
        }
    }

    /// Each tab's icon at `now`, in tab order.
    fn tab_icons(&self, now: Instant) -> Vec<TabIcon> {
        let frame = self.spin_frame(now);
        self.tabs.iter().map(|p| pane_icon(p.status(), now, frame).0).collect()
    }

    pub fn handle(&mut self, event: WindowEvent, app: &mut AppCtx) -> WindowOutcome {
        // A click or a key puts a tooltip away; so does leaving the window.
        let tip_gone = match &event {
            WindowEvent::KeyboardInput { event, .. } => event.state == ElementState::Pressed && self.tip.dismiss(),
            WindowEvent::MouseInput { state: ElementState::Pressed, .. } => self.tip.dismiss(),
            WindowEvent::Focused(false) => self.tip.moved(None, Instant::now()),
            _ => false,
        };
        if tip_gone {
            self.window.request_redraw();
        }
        if self.confirm.is_none() {
            if let Some(outcome) = self.tab_search_input(&event, app) {
                return outcome;
            }
            if let Some(outcome) = self.history_input(&event) {
                return outcome;
            }
            if let Some(outcome) = self.popup_input(&event, app) {
                return outcome;
            }
            if let Some(outcome) = self.find_input(&event) {
                return outcome;
            }
            if let Some(outcome) = self.needs_you_input(&event, app) {
                return outcome;
            }
        }
        if let WindowEvent::Focused(false) = event {
            if self.tab_search.is_some() { self.window.request_redraw(); }
            // The list belongs to the moment: it goes when the window does.
            self.tab_search = None;
            if self.needs_you.as_ref().is_none_or(|m|m.editor.is_none()) { self.needs_you = None; }
            self.history = None;
        }
        if self.confirm.is_some() {
            if matches!(event, WindowEvent::Resized(_) | WindowEvent::ScaleFactorChanged { .. } | WindowEvent::Focused(_) | WindowEvent::Occluded(_)) {
                self.command_shown = None;
                self.window.request_redraw();
            }
            match event {
                WindowEvent::KeyboardInput { event, .. } => {
                    if event.state == ElementState::Pressed {
                        let input = match event.logical_key {
                            Key::Named(NamedKey::Enter) => Some(CardInput::Enter),
                            Key::Named(NamedKey::Escape) => Some(CardInput::Escape),
                            _ => None,
                        };
                        if let Some(input) = input {
                            self.swallow_release = Some(event.physical_key);
                            return self.answer_card(input, app);
                        }
                    }
                    return WindowOutcome::Nothing;
                },
                WindowEvent::MouseInput { state: ElementState::Pressed, button: MouseButton::Left, .. } => {
                    let fallback = card_layout(self.window.inner_size().to_logical(self.scale as f64));
                    let command = self.confirm.as_ref().is_some_and(|c| matches!(c.scope, CloseScope::RunTab(_)));
                    let layout = if command { self.command_shown.as_ref().map_or(&fallback, |(_, l)| l) } else { &fallback };
                    let (lx, ly) = self.pointer();
                    let input = if command && self.command_shown.is_none() && layout.close.contains(lx, ly) {
                        CardInput::CancelButton
                    } else if layout.close.contains(lx, ly) {
                        CardInput::ConfirmButton
                    } else if layout.cancel.contains(lx, ly) {
                        CardInput::CancelButton
                    } else if !layout.card.contains(lx, ly) {
                        CardInput::ClickOutside
                    } else {
                        return WindowOutcome::Nothing;
                    };
                    return self.answer_card(input, app);
                },
                WindowEvent::CursorMoved { position, .. } => {
                    self.mouse.pos = (position.x, position.y);
                    return WindowOutcome::Nothing;
                },
                WindowEvent::MouseInput { .. }
                | WindowEvent::MouseWheel { .. }
                | WindowEvent::Ime(_)
                | WindowEvent::DroppedFile(_)
                | WindowEvent::CloseRequested => return WindowOutcome::Nothing,
                _ => {},
            }
        }
        match event {
            WindowEvent::CloseRequested => return self.request_close_window(app),
            WindowEvent::RedrawRequested => self.redraw(app),
            WindowEvent::Resized(size) => {
                self.renderer.resize(size.width, size.height);
                place_traffic_lights(&self.window);
                self.relayout();
                self.clamp_needs_you();
            },
            WindowEvent::ScaleFactorChanged { scale_factor, .. } => {
                self.scale = scale_factor as f32;
                self.cache.set_scale(self.scale);
                place_traffic_lights(&self.window);
                self.relayout();
                self.clamp_needs_you();
            },
            WindowEvent::ModifiersChanged(m) => {
                use winit::keyboard::ModifiersKeyState::Pressed;
                // Right Option composes characters on macOS; only left Option is Alt.
                self.mods = effective_mods(
                    m.state(),
                    m.lalt_state() == Pressed,
                    m.ralt_state() == Pressed,
                    cfg!(target_os = "macos"),
                );
                // Pressing or letting go of the link key, pointer still.
                self.refresh_link();
            },
            WindowEvent::KeyboardInput { event, .. } => {
                if self.swallow_release == Some(event.physical_key) {
                    // Holding Enter after selecting a result must not submit
                    // another Enter to the program in the newly focused tab.
                    if event.state == ElementState::Released {
                        self.swallow_release = None;
                        return WindowOutcome::Nothing;
                    }
                    if event.repeat { return WindowOutcome::Nothing; }
                }
                if !self.drag.is_idle() {
                    // Keys don't reach the shell mid-drag; Escape cancels it.
                    if event.state == ElementState::Pressed && event.logical_key == Key::Named(NamedKey::Escape) {
                        self.swallow_release = Some(event.physical_key);
                        return self.cancel_drag();
                    }
                    return WindowOutcome::Nothing;
                }
                if event.state == ElementState::Pressed {
                    let shortcut =
                        match_shortcut(&event.key_without_modifiers(), self.mods, cfg!(target_os = "macos"));
                    if let Some(action) = shortcut {
                        return self.run(action, app);
                    }
                    if event.logical_key == Key::Named(NamedKey::Enter) {
                        let id = self.tabs.active_item().id();
                        self.schedule_title(id, Instant::now() + AFTER_ENTER);
                    }
                }
                let input = KeyInput {
                    key: &event.logical_key,
                    text: event.text.as_deref(),
                    mods: self.mods,
                    state: event.state,
                    repeat: event.repeat,
                };
                if let Some(bytes) = encode_key(&input, self.term_mode()) {
                    self.send_input(bytes);
                }
            },
            WindowEvent::Ime(Ime::Commit(text)) => self.send_input(text.into_bytes()),
            WindowEvent::CursorMoved { position, .. } => return self.on_cursor_moved(position.x, position.y),
            WindowEvent::CursorLeft { .. } => self.set_hover(None),
            WindowEvent::MouseInput { state, button, .. } => return self.on_mouse_input(state, button, app),
            WindowEvent::MouseWheel { delta, .. } => {
                if !self.pointer_in_strip() {
                    self.on_wheel(delta);
                }
            },
            WindowEvent::Occluded(occluded) => {
                self.occluded = occluded;
                if !occluded {
                    self.window.request_redraw();
                }
            },
            WindowEvent::DroppedFile(path) => {
                // Its path, typed at the cursor (as a paste: nothing runs).
                let text = crate::input::paste::dropped_path(&path);
                let bytes = encode_paste(&text, self.term_mode());
                for piece in chunks(&bytes) {
                    self.send_input(piece.to_vec());
                }
                self.window.focus_window();
            },
            WindowEvent::Focused(focused) => {
                self.focused = focused;
                if !focused { self.last_viewed = None; }
                place_traffic_lights(&self.window);
                self.tabs.active_item_mut().report_focus(focused);
                self.window.request_redraw();
            },
            _ => {},
        }
        WindowOutcome::Nothing
    }

    pub fn pane_event(&mut self, id: PaneId, event: PaneEvent, app: &mut AppCtx) -> WindowOutcome {
        let Some(i) = self.tabs.position(|p| p.id() == id) else { return WindowOutcome::Nothing };
        let active = i == self.tabs.active();
        // A quiet agent can start after the last output-driven title poll.
        // Use its first hook as a cue to check the foreground process.
        let context = match &event {
            PaneEvent::Hook(_, context) | PaneEvent::HookUsage(_, context) | PaneEvent::HookAsk { context, .. } => Some(context),
            _ => None,
        };
        if (matches!(&event, PaneEvent::Program(_) | PaneEvent::HookUsage(..)) || context.is_some_and(|c| c.id.is_some()))
            && self.tabs.get(i).is_some_and(|p| p.status().agent().is_none())
        {
            self.poll_title(id, &app.home);
        }
        if let Some(context) = context && let Some(pane) = self.tabs.get_mut(i) {
            pane.status_mut().observe_claude(context);
        }
        match event {
            #[cfg(unix)]
            PaneEvent::Decisions(peer, term, reply) => {
                let project = || {
                    let p = peer.project(self.tabs.get(i)?.foreground()?.pid)?;
                    (self.pane_project(id)? == p).then_some(p)
                };
                let response = project().and_then(|p| {
                    let answer = app.inbox.memory_answer(&p, term.as_deref())?;
                    (project()? == p).then_some((p, answer))
                });
                let sent = reply.send(response.as_ref().map_or("[]", |(_, a)| a.json.as_str()));
                if let Some(pane) = self.tabs.get_mut(i) {
                    Lookup::observe(&mut pane.memory_lookup, response, sent, Instant::now());
                }
            }
            PaneEvent::Wakeup => {
                if active {
                    self.window.request_redraw();
                }
                if let Some(pane) = self.tabs.get_mut(i) {
                    let before = pane.status().status(Instant::now());
                    let total = pane.output_bytes();
                    pane.status_mut().on_output(Instant::now(), total);
                    if pane.status().status(Instant::now()) != before {
                        self.window.request_redraw();
                    }
                }
                if self.find.is_some() && self.active_id() == Some(id) {
                    self.find_stale = true;
                    self.window.request_redraw();
                }
                self.on_output(id, &app.home);
            },
            // The title a program sets is kept for later (agent detection);
            // a change is also a hint that the foreground may have changed.
            PaneEvent::Title(title) => {
                if let Some(pane) = self.tabs.get_mut(i) {
                    pane.set_osc_title(Some(title));
                }
                self.on_output(id, &app.home);
            },
            PaneEvent::ResetTitle => {
                if let Some(pane) = self.tabs.get_mut(i) {
                    pane.set_osc_title(None);
                }
            },
            PaneEvent::PtyWrite(text) => self.pane_write(i, text.into_bytes()),
            // The shell exiting closes its tab without asking.
            PaneEvent::ChildExit => {
                if self.confirm.as_ref().is_some_and(|c| c.scope == CloseScope::RunTab(id)) {
                    self.cancel_close(app);
                }
                if self.confirm.as_ref().is_some_and(|c| matches!(c.scope, CloseScope::Tab(t) | CloseScope::Team(t) if t == id)) {
                    self.confirm = None;
                }
                return self.close_tab(i, app);
            },
            // OSC 52: a program putting text on the clipboard, or asking for it.
            PaneEvent::ClipboardStore(text) => {
                if let Some(clipboard) = app.clipboard() {
                    let _ = clipboard.set_text(text);
                }
            },
            PaneEvent::ClipboardLoad(format) => {
                let text = app.clipboard().and_then(|c| c.get_text().ok()).unwrap_or_default();
                self.pane_write(i, format(&text).into_bytes());
            },
            PaneEvent::ColorRequest(index, format) => {
                if let Some(pane) = self.tabs.get(i) {
                    let rgb = {
                        let term = pane.term().lock();
                        crate::theme::query_colour(&app.theme, term.colors(), index)
                    };
                    pane.write(format(rgb).into_bytes());
                }
            },
            // Bell: used by agent status in stage 4.
            PaneEvent::Bell => {
                let started = self.tabs.get_mut(i).is_some_and(|p| p.status_mut().on_bell(Instant::now()));
                return self.began_waiting(i, started);
            },
            #[cfg(unix)]
            PaneEvent::Codex(report, reply) => {
                if let crate::agent::codex::Event::Delivery { ticket, accepted } = report.event {
                    app.inbox.received(ticket, id, &format!("codex-{}", report.thread), accepted);
                    return WindowOutcome::Nothing;
                }
                // An inherited socket in a detached shell is not proof
                // that this pane is actually running the Codex launcher.
                if matches!(report.event, crate::agent::codex::Event::Started { .. } | crate::agent::codex::Event::Ready) {
                    self.poll_title(id, &app.home);
                    if self.tabs.get(i).and_then(|p| p.status().agent()) != Some("codex") {
                        return WindowOutcome::Nothing;
                    }
                }
                let Some(pane) = self.tabs.get_mut(i) else { return WindowOutcome::Nothing };
                let started = report.apply(Instant::now(), pane.status_mut(), &self.grants, id, reply);
                self.window.request_redraw();
                return self.began_waiting(i, started);
            },
            PaneEvent::HookUsage(usage, _) => {
                if let Some(pane) = self.tabs.get_mut(i).filter(|p| p.status().agent() == Some("claude")) {
                    pane.status_mut().set_usage(*usage);
                    self.window.request_redraw();
                }
            },
            PaneEvent::HookTool(tool) => {
                if let Some(pane) = self.tabs.get_mut(i) {
                    pane.status_mut().set_tool(tool);
                }
            },
            PaneEvent::HookAsk { message, detail, always, choices, context, keep, reply } => {
                let session = context.id;
                let in_view = claude_picker_visible(self.focused, self.tabs.active() == i, self.needs_you_open());
                log::info!("ask: pane {i} questions {} in_view {in_view} focused {} active {}", choices.len(), self.focused, self.tabs.active());
                let now = Instant::now();
                let Some(pane) = self.tabs.get_mut(i) else { return WindowOutcome::Nothing };
                let status = pane.status_mut();
                // (A report from another session is dropped, and with it
                // the reply: that hook's own prompt decides.)
                let ours = status.session().is_none_or(|mine| session.as_deref().is_none_or(|theirs| theirs == mine));
                if !ours {
                    return WindowOutcome::Nothing;
                }
                // Allowed for now, in this tab: answered without asking.
                let id = pane.id();
                if choices.is_empty() && detail.is_some() && always.as_ref().is_some_and(|l| self.grants.allows(id, l, now)) {
                    log::info!("ask: pane {i} allowed by a grant");
                    let _ = reply.send("allow");
                    self.window.request_redraw();
                    return WindowOutcome::Nothing;
                }
                let status = pane.status_mut();
                let started = if choices.is_empty() {
                    status.on_claude_permission(now, message, detail, always)
                } else if keep {
                    // From a script: only the list can answer it, in view or not.
                    let started = status.on_question(now, choices);
                    status.keep_question();
                    started
                } else if in_view {
                    // The user is looking at this tab: Claude's own picker
                    // takes the question (the reply is dropped).
                    let started = status.on_hook(now, crate::agent::hooks::HookSignal::Waiting(message));
                    return self.began_waiting(i, started);
                } else {
                    status.on_question(now, choices)
                };
                status.attach_reply(reply);
                return self.began_waiting(i, started);
            },
            PaneEvent::Hook(signal, context) => {
                let session = context.id;
                log::debug!("hook: pane {i} {:?}", std::mem::discriminant(&signal));
                let now = Instant::now();
                let started = self.tabs.get_mut(i).is_some_and(|p| p.status_mut().on_hook_from(now, session.as_deref(), signal));
                return self.began_waiting(i, started);
            },
            PaneEvent::Name(name) => {
                match name {
                    Some(name) => self.names.insert(id, name),
                    None => self.names.remove(&id),
                };
                self.poll_title(id, &app.home);
                self.window.request_redraw();
            },
            PaneEvent::OpenTab(tab) => {
                if tab.command.is_none() {
                    self.open_requested_tab(id, tab, app);
                } else if self.requested_tabs.len() < 32 {
                    // A local client is not authority to run shell commands.
                    self.requested_tabs.push_back((id, tab));
                    self.offer_requested_tab();
                }
            },
            PaneEvent::Program(report) => {
                let started = self.tabs.get_mut(i).is_some_and(|p| p.status_mut().on_program(Instant::now(), report));
                return self.began_waiting(i, started);
            },
            PaneEvent::Notify(text) => {
                let started = self.tabs.get_mut(i).is_some_and(|p| p.status_mut().on_terminal_notice(Instant::now(), text));
                return self.began_waiting(i, started);
            },
        }
        WindowOutcome::Nothing
    }

    fn pane_write(&self, i: usize, bytes: Vec<u8>) {
        if let Some(pane) = self.tabs.get(i) {
            pane.write(bytes);
        }
    }

    // ---- tabs ----

    fn run(&mut self, action: Action, app: &mut AppCtx) -> WindowOutcome {
        match action {
            Action::NewTab => self.new_tab(app, None),
            Action::NewAgent(provider) => self.new_tab(app, Some(provider)),
            Action::ReopenTab => self.reopen_tab(app),
            Action::ReopenEarlier => return WindowOutcome::OpenHistory,
            Action::CloseTab => return self.request_close_tab(self.tabs.active(), app),
            Action::NewWindow => return WindowOutcome::NewWindow { cwd: self.active_cwd() },
            Action::NeedsYou => return WindowOutcome::OpenNeedsYou,
            Action::JumpToWaiting => return WindowOutcome::JumpNext,
            Action::TakeBackApprovals => return WindowOutcome::TakeBackAll,
            Action::SearchTabs => self.toggle_tab_search(app),
            Action::CheckUpdates => {
                self.toggle_tab_search(app);
                if let Some(menu) = &mut self.tab_search {
                    menu.update_page = Some(Default::default());
                    app.updates.check(app.proxy.clone(), true);
                }
            }
            Action::NextTab => self.change_tabs(app, Tabs::next),
            Action::PrevTab => self.change_tabs(app, Tabs::prev),
            Action::SelectTab(8) => self.change_tabs(app, Tabs::select_last),
            Action::SelectTab(i) => self.change_tabs(app, |t| t.select(i)),
            Action::Copy => self.copy_selection(app),
            Action::Paste if self.find.is_some() => {
                // Into the find bar, while it is open.
                let text = app.clipboard().and_then(|c| c.get_text().ok()).unwrap_or_default();
                if self.find.as_mut().is_some_and(|f| f.type_text(text.lines().next().unwrap_or_default())) {
                    self.find_search(true);
                }
            },
            Action::Paste => self.paste_clipboard(app),
            Action::Find => self.open_find(),
            Action::FindNext => self.find_step(true),
            Action::FindPrevious => self.find_step(false),
            Action::FontBigger | Action::FontSmaller | Action::FontReset => {
                let size = match action {
                    Action::FontBigger => self.cache.font_size() + FONT_STEP_PT,
                    Action::FontSmaller => self.cache.font_size() - FONT_STEP_PT,
                    _ => DEFAULT_FONT_PT,
                };
                self.cache.set_font_size(size.clamp(FONT_MIN_PT, FONT_MAX_PT));
                self.relayout();
            },
        }
        WindowOutcome::Nothing
    }

    /// The active pane's working folder, for new tabs and windows.
    fn active_cwd(&self) -> Option<PathBuf> {
        let pane = self.tabs.active_item();
        pane.status().session_cwd().map(PathBuf::from).or_else(|| pane.foreground().and_then(|fg| fg.cwd))
    }

    /// Bring back the last closed tab in its original place.
    fn reopen_tab(&mut self, app: &mut AppCtx) {
        let Some((i, tab)) = self.closed.pop(self.tabs.len()) else { return };
        match Pane::spawn(self.grid(), app.proxy.clone(), None, tab.cwd.as_deref()) {
            Ok(pane) => {
                self.restore_pane(&pane, &tab, None);
                self.change_tabs(app, |t| t.insert(i, pane));
                if let Some(id) = self.tabs.get(i).map(Pane::id) {
                    self.poll_title(id, &app.home);
                }
            },
            Err(err) => log::error!("could not start the shell: {err}"),
        }
    }

    /// Open a tab at the end of the strip, in the active tab's folder.
    fn new_tab(&mut self, app: &mut AppCtx, agent: Option<crate::agent::Provider>) {
        let cwd = self.active_cwd();
        match Pane::spawn(self.grid(), app.proxy.clone(), None, cwd.as_deref()) {
            Ok(pane) => {
                if let Some(provider) = agent {
                    Self::launch_agent(&pane, provider);
                }
                self.change_tabs(app, |t| t.insert(t.len(), pane));
            },
            Err(err) => log::error!("could not start the shell: {err}"),
        }
    }

    pub fn start_first_agent(&self, provider: crate::agent::Provider) {
        Self::launch_agent(self.tabs.active_item(), provider);
    }

    fn launch_agent(pane: &Pane, provider: crate::agent::Provider) {
        let command = match provider {
            crate::agent::Provider::Claude => "claude".to_owned(),
            crate::agent::Provider::Codex => format!("{}codex", Self::codex_launcher()),
        };
        pane.write(format!("{command}\r").into_bytes());
    }

    // A login shell can put another Codex ahead of the pane launcher.
    fn codex_launcher() -> &'static str {
        #[cfg(unix)]
        if crate::hook_server::active().is_some() {
            return "\"$RIDGE_BIN\" ";
        }
        ""
    }

    /// The non-shell programs running in `panes`, by name.
    fn programs<'a>(panes: impl Iterator<Item = &'a Pane>, home: &Path) -> Vec<String> {
        running_programs(panes.map(|p| {
            let name = p.foreground().map(|fg| tab_title(&fg, home).program).unwrap_or_default();
            (p.runs_only_shell(), name)
        }))
    }

    /// Close tab `i`, asking first if a program is running in it.
    fn request_close_tab(&mut self, i: usize, app: &AppCtx) -> WindowOutcome {
        let Some(pane) = self.tabs.get(i) else { return WindowOutcome::Nothing };
        // A lead: the whole team, or it alone?
        let members = self.teams.members(pane.id());
        if !members.is_empty() {
            let lead = pane.id();
            let team = self.tabs.iter().filter(|p| p.id() == lead || members.contains(&p.id()));
            let running = team.filter(|p| !Self::programs(std::iter::once(*p), &app.home).is_empty()).count();
            self.change_tabs(app, |t| t.select(i));
            self.open_card(crate::chrome::confirm::team_card(lead, members.len(), running));
            return WindowOutcome::Nothing;
        }
        let programs = Self::programs(std::iter::once(pane), &app.home);
        if programs.is_empty() {
            return self.close_tab(i, app);
        }
        // Show the tab being asked about.
        let scope = CloseScope::Tab(pane.id());
        self.change_tabs(app, |t| t.select(i));
        self.open_card(ConfirmCard { scope, programs });
        WindowOutcome::Nothing
    }

    /// Close the window, asking first if a program is running in any tab.
    fn request_close_window(&mut self, app: &AppCtx) -> WindowOutcome {
        let programs = Self::programs(self.tabs.iter(), &app.home);
        if programs.is_empty() {
            return WindowOutcome::Close;
        }
        self.open_card(ConfirmCard { scope: CloseScope::Window, programs });
        WindowOutcome::Nothing
    }

    /// Offer the Claude Code add-on, unless a card is already up. True if
    /// the offer is now showing.
    pub fn offer_claude_addon(&mut self, update: bool) -> bool {
        if self.confirm.is_some() || !self.drag.is_idle() {
            return false;
        }
        self.needs_you = None;
        let programs = if update { vec![crate::chrome::confirm::ADDON_UPDATE.to_string()] } else { Vec::new() };
        self.open_card(ConfirmCard { scope: CloseScope::ClaudeAddon, programs });
        true
    }

    /// What each of this window's agents says it has used.
    pub fn claude_usages(&self) -> impl Iterator<Item = (Instant, &crate::agent::usage::Usage)> {
        self.tabs.iter().filter_map(|p| p.status().claude_usage())
    }

    pub fn codex_usages(&self) -> impl Iterator<Item = &crate::agent::usage::Usage> {
        self.tabs.iter().filter(|p| p.status().codex_connected()).filter_map(|p| p.status().usage())
    }

    /// A menu item was chosen. A card is a question that must be answered
    /// first. The list handles Paste and gives way to other menu actions.
    pub fn menu_action(&mut self, action: Action, app: &mut AppCtx) -> WindowOutcome {
        if self.confirm.is_some() || !self.drag.is_idle() {
            return WindowOutcome::Nothing;
        }
        if action == Action::CheckUpdates && self.needs_you.as_ref().is_some_and(|menu|
            menu.editor.is_some() || menu.review.is_some() || menu.typing().is_some()) {
            return WindowOutcome::Nothing;
        }
        if action == Action::Find && self.needs_you.is_some() {
            self.find_in_inbox(app);
            return WindowOutcome::Nothing;
        }
        if self.tab_search.is_some() && action != Action::SearchTabs {
            if action == Action::Paste {
                self.paste_tab_search(app);
                return WindowOutcome::Nothing;
            }
            self.tab_search = None;
            self.window.request_redraw();
        }
        if list_handles_paste(self.needs_you.as_mut(), action, || app.clipboard().and_then(|c| c.get_text().ok())) {
            let strip = self.strip_layout();
            let anchor = strip.count.right();
            let size = self.window.inner_size().to_logical(self.scale as f64);
            if let Some(menu) = self.needs_you.as_mut() { menu.reveal_editor(size, anchor); }
            self.window.request_redraw();
            return WindowOutcome::Nothing;
        }
        self.close_needs_you(None);
        self.run(action, app)
    }

    /// Show an earlier snapshot to reopen (replacing one already shown).
    pub fn offer_history(&mut self, heading: String, body: String) {
        if self.confirm.as_ref().is_some_and(|c| c.scope != CloseScope::History) {
            return;
        }
        self.needs_you = None;
        self.open_card(ConfirmCard { scope: CloseScope::History, programs: vec![heading, body] });
        // Stepping through is deliberate: no settling pause between cards.
        self.card_opened = None;
    }

    /// Take back pane `id`'s grant of `rule`, if the pane is in this
    /// window. True if it is.
    pub fn take_back(&mut self, id: PaneId, rule: &str) -> bool {
        if !self.tabs.iter().any(|p| p.id() == id) {
            return false;
        }
        self.grants.revoke(id, rule);
        self.window.request_redraw();
        true
    }

    /// Take back every grant in this window.
    pub fn take_back_all(&mut self) {
        self.grants.revoke_all();
        self.window.request_redraw();
    }

    /// Route an answer to the window that now owns the pane.
    pub fn answer(&mut self, submission: &Submission) -> bool {
        let Some(pane) = self.tabs.iter_mut().find(|p| p.id() == submission.pane) else { return false };
        let now = Instant::now();
        if pane.status().request_id() == Some(submission.request) {
            pane.last_interaction = Some(now);
        }
        submission.apply(pane.status_mut(), &mut self.grants, now);
        self.window.request_redraw();
        true
    }

    /// Wait for an unobstructed window before showing a storage warning.
    pub fn session_notice(&mut self, heading: &str, body: &str, history: bool) -> bool {
        if self.confirm.is_some() || self.needs_you.is_some() || self.history.is_some() || self.tab_search.is_some()
            || self.popup.is_some() || self.find.is_some() || !self.drag.is_idle() {
            return false;
        }
        self.open_card(ConfirmCard { scope: CloseScope::SessionNotice { history }, programs: vec![heading.into(), body.into()] });
        true
    }

    /// Offer to reopen last time's sessions. True if the offer is showing.
    pub fn offer_restore(&mut self, heading: String, body: String) -> bool {
        if self.confirm.is_some() || !self.drag.is_idle() {
            return false;
        }
        self.needs_you = None;
        self.open_card(ConfirmCard { scope: CloseScope::RestoreSessions, programs: vec![heading, body] });
        true
    }

    fn tab_snapshot(&self, pane: &Pane) -> TabSnap {
        let status = pane.status();
        let cwd = status.session_cwd().map(PathBuf::from).or_else(|| self.cwds.get(&pane.id()).cloned());
        let agent = status.agent().zip(cwd.clone()).map(|(agent, cwd)| {
            let argv = self.commands.get(&pane.id()).map(Vec::as_slice).unwrap_or_default();
            let (session, mode) = status.restore_session();
            let mut saved = SavedSession::capture(agent, session, cwd, argv);
            saved.claude = saved.claude.with_reported_mode(mode);
            saved
        });
        // Never save raw agent arguments, even if its folder was unavailable.
        let command = if status.agent().is_none() { self.commands.get(&pane.id()).cloned() } else { None };
        // An agent's own title is what it says it is doing.
        let title = status.agent().and(status.session_title().or_else(|| pane.osc_title())).map(str::trim).filter(|t| !t.is_empty()).map(str::to_string);
        TabSnap { cwd, agent, command, id: Some(pane.id().0), title, name: self.names.get(&pane.id()).cloned() }
    }

    /// This window's tabs as they are now.
    pub fn snapshot(&self) -> WindowSnap {
        let tabs = self.tabs.iter().map(|pane| self.tab_snapshot(pane)).collect();
        let size = self.window.inner_size();
        let frame = self.window.outer_position().ok().map(|at| WindowFrame { x: at.x, y: at.y, w: size.width, h: size.height });
        WindowSnap { tabs, active: self.tabs.active(), frame }
    }

    /// The text of each tab whose output has changed since `seen` last
    /// recorded it, for keeping. Agent tabs are left out: a resumed agent
    /// shows its own conversation again.
    pub fn changed_text(&self, seen: &HashMap<PaneId, u64>) -> Vec<(PaneId, u64, String)> {
        let mut out = Vec::new();
        for pane in self.tabs.iter() {
            let bytes = pane.output_bytes();
            if pane.status().agent().is_some() || seen.get(&pane.id()) == Some(&bytes) {
                continue;
            }
            if let Some(text) = pane.text_dump(crate::agent::sessions::SCROLLBACK_KEEP_LINES) {
                out.push((pane.id(), bytes, text));
            }
        }
        out
    }

    /// A window as a launch leaves it: one tab, nothing running in it.
    pub fn is_fresh(&self) -> bool {
        self.tabs.len() == 1 && self.tabs.active_item().runs_only_shell()
    }

    fn restore_pane(&mut self, pane: &Pane, tab: &TabSnap, scrollback: Option<&str>) {
        if let Some(name) = tab.name.clone() {
            self.names.insert(pane.id(), name);
        }
        let input = restore_input(tab);
        // A resumed agent prints its conversation itself.
        if !input.as_ref().is_some_and(|i| i.run)
            && let Some(text) = scrollback {
                pane.show_restored(text);
            }
        if let Some(message) = tab.agent.as_ref().and_then(|a| a.restore_notice(input.as_ref())) {
            pane.show_restored(message);
        }
        if let Some(input) = input {
            // Typed for the shell once it's up; an agent's resume
            // is run, anything else waits for the user's Enter.
            let end = if input.run { "\r" } else { "" };
            let launcher = if input.run && input.text.starts_with("codex resume") {
                Self::codex_launcher()
            } else { "" };
            pane.write(format!("{launcher}{}{end}", input.text).into_bytes());
        }
    }

    /// Bring `snap`'s tabs back: each in its folder, with its earlier
    /// text (`texts`, one per tab) above the new prompt, agents picked up
    /// where they were. The single fresh tab a window starts with makes
    /// way for them.
    pub fn restore(&mut self, snap: &WindowSnap, texts: &[Option<String>], app: &mut AppCtx) {
        // Back where it was, if that place still exists.
        if let Some(frame) = snap.frame {
            let screens: Vec<_> = self
                .window
                .available_monitors()
                .map(|m| (m.position().x, m.position().y, m.size().width, m.size().height))
                .collect();
            if frame_reachable(frame, &screens) {
                self.window.set_outer_position(winit::dpi::PhysicalPosition::new(frame.x, frame.y));
                let _ = self.window.request_inner_size(winit::dpi::PhysicalSize::new(frame.w, frame.h));
            }
        }
        let fresh = self.is_fresh().then(|| self.tabs.active_item().id());
        let mut opened = 0;
        for (n, tab) in snap.tabs.iter().enumerate() {
            match Pane::spawn(self.grid(), app.proxy.clone(), None, tab.cwd.as_deref()) {
                Ok(pane) => {
                    self.restore_pane(&pane, tab, texts.get(n).and_then(Option::as_deref));
                    self.change_tabs(app, |t| t.insert(t.len(), pane));
                    opened += 1;
                },
                Err(err) => log::error!("could not start the shell: {err}"),
            }
        }
        if opened == 0 {
            return;
        }
        if let Some(i) = fresh.and_then(|id| self.tabs.position(|p| p.id() == id))
            && let Some(pane) = self.change_tabs(app, |t| t.remove(i)) {
                self.forget(pane.id());
            }
        let active = snap.active.min(self.tabs.len().saturating_sub(1));
        self.change_tabs(app, |t| t.select(active));
        self.window.request_redraw();
    }

    /// Say how installing the add-on went (replacing the offer).
    pub fn show_addon_result(&mut self, result: Result<(), String>) {
        let card = match result {
            Ok(()) => ConfirmCard { scope: CloseScope::AddonInstalled, programs: Vec::new() },
            Err(why) => ConfirmCard { scope: CloseScope::AddonFailed, programs: vec![why] },
        };
        self.open_card(card);
    }

    /// A command runs in a fresh shell, outside any agent sandbox.
    /// Keep requests in arrival order without covering another prompt.
    fn offer_requested_tab(&mut self) {
        if self.requested_tabs.is_empty() || self.occluded || self.confirm.is_some()
            || self.needs_you.is_some() || self.history.is_some() || self.tab_search.is_some() || self.popup.is_some()
            || self.find.is_some() || !self.drag.is_idle() { return; }
        while let Some((id, tab)) = self.requested_tabs.front() {
            if self.tabs.position(|p| p.id() == *id).is_some() && let Some(command) = &tab.command {
                self.open_card(ConfirmCard {
                    scope: CloseScope::RunTab(*id),
                    programs: vec![format!("Folder     {}", tab.cwd.display()), format!("Command     {command}")],
                });
                return;
            }
            self.requested_tabs.pop_front();
        }
    }

    fn open_requested_tab(&mut self, id: PaneId, tab: crate::agent::command::NewTab, app: &AppCtx) {
        if !tab.cwd.is_dir() || self.tabs.position(|p| p.id() == id).is_none() { return; }
        // Beside the others, without taking the user from the tab
        // they are in.
        let stay = self.tabs.active();
        match Pane::spawn(self.grid(), app.proxy.clone(), None, Some(&tab.cwd)) {
            Ok(pane) => {
                if let Some(command) = &tab.command {
                    // Typed for the shell once it's up, and run.
                    pane.write(format!("{command}\r").into_bytes());
                }
                // A team's tab goes beside its team; another at the end.
                let ids: Vec<PaneId> = self.tabs.iter().map(Pane::id).collect();
                let at = if tab.team { self.teams.place(&ids, id) } else { ids.len() };
                if tab.team {
                    self.teams.join(pane.id(), id);
                }
                if let Some(name) = tab.name {
                    // A background tab may ask for input before its first output.
                    self.titles.insert(pane.id(), crate::procinfo::named(&name));
                    self.names.insert(pane.id(), name);
                }
                let stay = ids.get(stay).copied();
                self.change_tabs(app, |t| {
                    t.insert(at, pane);
                    if let Some(i) = stay.and_then(|stay| t.position(|p| p.id() == stay)) {
                        t.select(i);
                    }
                });
            },
            Err(err) => log::error!("could not start the shell: {err}"),
        }
        self.window.request_redraw();
    }

    fn open_card(&mut self, card: ConfirmCard) {
        // A press in progress doesn't carry on under the card.
        self.mouse = MouseState { pos: self.mouse.pos, ..MouseState::default() };
        self.set_hover(None);
        self.command_shown = None;
        self.tab_search = None;
        self.confirm = Some(card);
        self.card_opened = Some(Instant::now());
        self.window.request_redraw();
    }

    /// Act on `input` to the card that is up.
    fn answer_card(&mut self, input: CardInput, app: &AppCtx) -> WindowOutcome {
        let Some(scope) = self.confirm.as_ref().map(|c| c.scope) else { return WindowOutcome::Nothing };
        if matches!(scope, CloseScope::RunTab(_)) && input == CardInput::ConfirmButton
            && self.command_shown.as_ref().is_none_or(|(t, _)| t.elapsed() < crate::chrome::needs_you::ANSWER_SETTLE) {
            return WindowOutcome::Nothing;
        }
        // Too soon after it opened: meant for what was there before.
        if self.card_opened.is_some_and(|t| t.elapsed() < CARD_SETTLE) {
            return WindowOutcome::Nothing;
        }
        match card_response(scope, input) {
            CardResponse::Confirm => self.confirm_close(app),
            CardResponse::Cancel => self.cancel_close(app),
            CardResponse::Dismiss => {
                self.confirm = None;
                self.window.request_redraw();
                WindowOutcome::Nothing
            },
            CardResponse::Ignore => WindowOutcome::Nothing,
        }
    }

    fn cancel_close(&mut self, app: &AppCtx) -> WindowOutcome {
        let card = self.confirm.take();
        self.window.request_redraw();
        match card {
            Some(ConfirmCard { scope: CloseScope::RunTab(_), .. }) => {
                self.requested_tabs.pop_front();
                WindowOutcome::Nothing
            },
            Some(ConfirmCard { scope: CloseScope::App, .. }) => WindowOutcome::QuitCancelled,
            Some(ConfirmCard { scope: CloseScope::ClaudeAddon, .. }) => WindowOutcome::DeclineClaudeAddon,
            Some(ConfirmCard { scope: CloseScope::RestoreSessions, .. }) => WindowOutcome::DeclineRestore,
            Some(ConfirmCard { scope: CloseScope::History, .. }) => WindowOutcome::HistoryOlder,
            // "Lead only": its members carry on alone.
            Some(ConfirmCard { scope: CloseScope::Team(lead), .. }) => match self.tabs.position(|p| p.id() == lead) {
                Some(i) => self.close_tab(i, app),
                None => WindowOutcome::Nothing,
            },
            _ => WindowOutcome::Nothing,
        }
    }

    fn confirm_close(&mut self, app: &AppCtx) -> WindowOutcome {
        let Some(card) = self.confirm.take() else { return WindowOutcome::Nothing };
        self.window.request_redraw();
        match card.scope {
            CloseScope::RunTab(id) => {
                if let Some((source, tab)) = self.requested_tabs.pop_front() && source == id {
                    self.open_requested_tab(id, tab, app);
                }
                WindowOutcome::Nothing
            },
            CloseScope::Window => WindowOutcome::Close,
            CloseScope::App => WindowOutcome::Quit,
            CloseScope::ClaudeAddon => WindowOutcome::InstallClaudeAddon,
            CloseScope::SessionNotice { history: true } => WindowOutcome::OpenHistory,
            CloseScope::SessionNotice { history: false } => WindowOutcome::Nothing,
            CloseScope::RestoreSessions => WindowOutcome::RestoreSessions,
            CloseScope::History => WindowOutcome::HistoryReopen,
            CloseScope::AddonInstalled | CloseScope::AddonFailed => WindowOutcome::Nothing,
            CloseScope::Team(lead) => {
                // The members, then the lead.
                let mut outcome = WindowOutcome::Nothing;
                for id in self.teams.members(lead).into_iter().chain([lead]) {
                    if let Some(i) = self.tabs.position(|p| p.id() == id) {
                        outcome = self.close_tab(i, app);
                    }
                }
                outcome
            },
            CloseScope::Tab(id) => match self.tabs.position(|p| p.id() == id) {
                Some(i) => self.close_tab(i, app),
                None => WindowOutcome::Nothing,
            },
        }
    }

    /// Close tab `i` (its shell gets SIGHUP when the pane drops).
    fn close_tab(&mut self, i: usize, app: &AppCtx) -> WindowOutcome {
        // Tab indices are about to shift under any drag in progress.
        if !self.drag.is_idle() && !drag_survives_tab_close(self.detach) {
            self.drag.escape();
            self.detach = Detaching::No;
        }
        // Only Claude resumes on Undo Close. Keep the existing fresh
        // shell for other programs and never replay their command lines.
        if let Some(pane) = self.tabs.get(i) {
            let mut tab = self.tab_snapshot(pane);
            tab.command = None;
            if pane.status().agent() != Some("claude") {
                tab.agent = None;
                tab.cwd = pane.foreground().and_then(|fg| fg.cwd).or(tab.cwd);
            }
            self.closed.push(i, tab);
        }
        if let Some(pane) = self.change_tabs(app, |t| t.remove(i)) {
            self.forget(pane.id());
        }
        if self.tabs.is_empty() { WindowOutcome::Close } else { WindowOutcome::Nothing }
    }

    /// After a waiting signal in tab `i`: redraw, and notify if it started
    /// a wait the user can't see.
    fn began_waiting(&mut self, i: usize, started: bool) -> WindowOutcome {
        self.window.request_redraw();
        let Some(pane) = self.tabs.get(i).filter(|_| started) else { return WindowOutcome::Nothing };
        if !should_notify(self.focused, i == self.tabs.active()) {
            return WindowOutcome::Nothing;
        }
        let title = self.titles.get(&pane.id()).cloned().unwrap_or_else(placeholder_title).to_string();
        let body = pane.status().ask().unwrap_or("Needs you").to_string();
        WindowOutcome::Notify { pane: pane.id(), title, body }
    }

    fn forget(&mut self, id: PaneId) {
        self.cwds.remove(&id);
        self.commands.remove(&id);
        self.titles.remove(&id);
        self.last_poll.remove(&id);
        self.title_due.remove(&id);
        self.teams.forget(id);
        self.names.remove(&id);
        self.grants.forget(id);
    }

    fn active_id(&self) -> Option<PaneId> {
        (!self.tabs.is_empty()).then(|| self.tabs.active_item().id())
    }

    /// Change the tabs, then do what a change of active tab needs: focus
    /// reports, a fresh title, the OS window title and a redraw.
    /// The tab in view takes its question back from the needs-you list:
    /// the agent's own picker shows, where anything can be typed.
    fn release_question(&mut self) {
        if self.focused && !self.needs_you_open() && !self.tabs.is_empty() {
            let i = self.tabs.active();
            if let Some(pane) = self.tabs.get_mut(i) {
                if !pane.status().choices().is_empty() {
                    log::info!("ask: pane {i}'s question goes back to its tab");
                }
                pane.status_mut().release_question();
            }
        }
    }

    fn change_tabs<R>(&mut self, app: &AppCtx, f: impl FnOnce(&mut Tabs<Pane>) -> R) -> R {
        // A tab's menu was about the tabs as they were; so was what the
        // pointer is over, and its tooltip. The next move finds them again.
        self.popup = None;
        self.hover = None;
        self.tip.moved(None, Instant::now());
        let before = self.active_id();
        let result = f(&mut self.tabs);
        let after = self.active_id();
        // However a tab was gone to, a folded-away member opens its team.
        unfold_for(&mut self.teams, after);
        if before != after {
            self.release_question();
            if self.focused {
                for (id, focused) in [(before, false), (after, true)] {
                    let Some(pane) = id.and_then(|id| self.tabs.iter_mut().find(|p| p.id() == id)) else { continue };
                    pane.report_focus(focused);
                }
            }
            // Nor does a search: it was of that tab's text.
            self.find = None;
            // A drag or selection doesn't carry over to another tab.
            self.mouse = MouseState { pos: self.mouse.pos, ..MouseState::default() };
            if let Some(id) = after {
                self.poll_title(id, &app.home);
            }
            self.sync_window_title();
        }
        self.window.request_redraw();
        result
    }

    // ---- titles ----

    /// A pane produced output: re-read its foreground process now, or once
    /// the throttle allows.
    fn on_output(&mut self, id: PaneId, home: &Path) {
        let now = Instant::now();
        match self.last_poll.get(&id) {
            Some(&last) if now - last < TITLE_POLL => self.schedule_title(id, last + TITLE_POLL),
            _ => self.poll_title(id, home),
        }
    }

    fn schedule_title(&mut self, id: PaneId, at: Instant) {
        let due = self.title_due.entry(id).or_insert(at);
        *due = (*due).min(at);
    }

    fn poll_title(&mut self, id: PaneId, home: &Path) {
        self.title_due.remove(&id);
        self.last_poll.insert(id, Instant::now());
        let Some(pane) = self.tabs.iter_mut().find(|p| p.id() == id) else { return };
        let Some(mut fg) = pane.foreground() else {
            pane.memory_lookup = None;
            return;
        };
        if pane.memory_lookup.is_some() {
            let project = fg.cwd.as_deref().and_then(|cwd| Self::project_at(pane, cwd));
            pane.memory_lookup.take_if(|l| !l.belongs_to(project.as_ref()));
        }
        let agent = agent_name(&fg.args, DEFAULT_AGENTS);
        let only_shell = fg.pid as u32 == pane.shell_pid();
        if agent.as_deref() == Some("codex") && let Some(cwd) = pane.status().session_cwd() {
            fg.cwd = Some(PathBuf::from(cwd));
        }
        let label = pane.status().session_title().or_else(|| pane.osc_title());
        let mut title = display_title(&tab_title(&fg, home), agent.as_deref(), only_shell, label);
        // A name it was given stands in for the one worked out.
        if let Some(name) = self.names.get(&id) {
            title = crate::procinfo::named(name);
        }
        if let Some(cwd) = fg.cwd.clone() {
            self.cwds.insert(id, cwd);
        }
        if (only_shell && agent.is_none()) || fg.args.is_empty() {
            self.commands.remove(&id);
        } else {
            self.commands.insert(id, fg.args.clone());
        }
        if pane.status().agent() != agent.as_deref() {
            pane.status_mut().set_agent(agent);
            self.window.request_redraw();
        }
        if self.titles.get(&id) != Some(&title) {
            self.titles.insert(id, title);
            self.window.request_redraw();
            if self.active_id() == Some(id) {
                self.sync_window_title();
            }
        }
    }

    fn sync_window_title(&self) {
        if let Some(id) = self.active_id() {
            let title = self.titles.get(&id).cloned().unwrap_or_else(placeholder_title);
            self.window.set_title(&title.to_string());
        }
    }

    // ---- layout and drawing ----

    fn grid(&self) -> GridSize {
        grid_size(self.window.inner_size(), &self.cache.metrics(), self.scale, StripMetrics::HEIGHT)
    }

    /// Resize every pane to the window and font.
    fn relayout(&mut self) {
        // A resize moves every tab at once: no trailing behind the edge.
        self.slide.settle();
        let size = self.grid();
        resize_all(&mut self.tabs, size);
        self.window.request_redraw();
    }

    fn strip_layout(&self) -> StripLayout {
        let width = self.window.inner_size().width as f32 / self.scale;
        let hovered = match self.hover {
            Some(StripHit::Tab(i) | StripHit::Close(i)) => Some(i),
            _ => None,
        };
        layout_strip_from(width, self.tabs.len(), self.tabs.active(), hovered, Platform::current(), self.extras(), self.strip_first)
    }

    // A restore briefly selects every tab. Count only the pane shown to
    // the user, once per visit, even when agent output keeps redrawing.
    fn note_visit(&mut self) {
        let pane = self.tabs.active_item_mut();
        if self.last_viewed != Some(pane.id()) {
            self.last_viewed = Some(pane.id());
            pane.last_interaction = Some(Instant::now());
        }
    }

    fn redraw(&mut self, app: &mut AppCtx) {
        if self.tabs.is_empty() {
            return;
        }
        if self.focused && !self.occluded {
            self.note_visit();
        }
        if self.find_stale {
            self.find_search(false);
        }
        let (terminal, view) = {
            let term = self.tabs.active_item().term().lock();
            let view = (term.grid().display_offset(), term.screen_lines(), term.columns());
            (build_frame(term.renderable_content(), &app.theme, &mut self.cache, origin(self.scale), self.focused), view)
        };
        let mut terminal = terminal;
        if let Some(find) = &self.find {
            // Behind the text that matched (cell backgrounds are drawn
            // first, glyphs after every rect).
            use crate::chrome::draw::palette;
            use crate::render::cells::{RectInstance, RectShape};
            let (m, at) = (self.cache.metrics(), origin(self.scale));
            for (row, first, last, current) in crate::input::find::visible(find, view.0, view.1, view.2) {
                let colour = if current { palette::found_current() } else { palette::found() };
                let (x, y) = (at[0] + first as f32 * m.width, at[1] + row as f32 * m.height);
                terminal.rects.push(RectInstance::shaped(x, y, (last + 1 - first) as f32 * m.width, m.height, colour, RectShape::Plain, 0.0));
            }
        }
        if let Some(link) = &self.link {
            let m = self.cache.metrics();
            let (x, y, w, h) = crate::input::links::underline(link.start, link.end, link.row, (m.width, m.height), origin(self.scale));
            terminal.rects.push(crate::render::cells::RectInstance::shaped(x, y, w, h, crate::chrome::draw::palette::close_button(), crate::render::cells::RectShape::Plain, 0.0));
        }
        // By now the renderer has made its layer, so ours go above it.
        if !self.spinners_tried {
            self.spinners_tried = true;
            self.spinners = TabSpinners::new(&self.window, crate::chrome::draw::palette::working());
        }
        let n = self.tabs.len();
        // While reordering, the other tabs make room where the dragged one
        // would land, and it's drawn at the pointer.
        let (order, dragging) = match self.drag.state() {
            DragState::Reordering { tab, x, grab: (grab_dx, _) } if tab < n => {
                let to = reorder_index(&self.strip_layout(), tab, x - grab_dx);
                (display_order(n, tab, to), Some((to, x - grab_dx)))
            },
            _ => ((0..n).collect(), None),
        };
        let titles: Vec<TabTitle> = order
            .iter()
            .map(|&i| self.titles.get(&self.tabs.get(i).expect("tab").id()).cloned().unwrap_or_else(placeholder_title))
            .collect();
        let active = order.iter().position(|&i| i == self.tabs.active()).unwrap_or(0);
        let layout = if dragging.is_some() {
            let width = self.window.inner_size().width as f32 / self.scale;
            let extras = self.extras_for(&order);
            layout_strip_from(width, n, active, None, Platform::current(), extras, self.strip_first)
        } else {
            self.strip_layout()
        };
        // Tabs slide to their places: each is drawn where its slide has
        // reached, and the one held by the pointer slides home on release.
        // Going to another tab changes tab widths: then all go straight there.
        let now = Instant::now();
        let mut layout = layout;
        let ids: Vec<PaneId> = order.iter().map(|&i| self.tabs.get(i).expect("tab").id()).collect();
        let targets: Vec<(PaneId, f32)> = ids.iter().zip(&layout.tabs).map(|(&id, slot)| (id, slot.rect.x)).collect();
        let held = dragging.and_then(|(to, x)| {
            let slot = layout.tabs.get(to)?;
            Some((*ids.get(to)?, x.clamp(0.0, (layout.drag_area.w - slot.rect.w).max(0.0))))
        });
        let xs = self.slide.place(&targets, held, self.active_id(), now);
        for (slot, x) in layout.tabs.iter_mut().zip(xs) {
            *slot = slot.shifted(x - slot.rect.x);
        }
        let sliding = self.slide.active(now);
        if sliding {
            // Separators belong to resting tabs; keep drawing until they rest.
            layout.separators.clear();
            self.window.request_redraw();
        }
        let all_icons = self.tab_icons(now);
        let icons: Vec<TabIcon> = order.iter().map(|&i| all_icons[i]).collect();
        self.drawn_icons = all_icons;
        let marks = self.team_marks(&order, &self.drawn_icons);
        let all_context: Vec<Option<u8>> = self.tabs.iter().map(|p| p.status().usage().and_then(|u| u.context_pct)).collect();
        let context: Vec<Option<u8>> = order.iter().map(|&i| all_context[i]).collect();
        let standalone: Vec<_> = order.iter().map(|&i| {
            self.tabs.get(i).and_then(|p| p.status().codex_link()) == Some(crate::agent::status::CodexLink::Standalone)
        }).collect();
        let view = StripView { standalone: &standalone, titles: &titles, active, hovered: self.hover, dragging, icons: &icons, awake: self.board_awake, native_spinners: self.spinners.is_some(), needs_you_open: self.needs_you_open(), context: &context, teams: &marks };
        let mut chrome = Frame::default();
        let mut lifted = Frame::default();
        let spinner_slots = draw_strip_layers(&view, &layout, self.scale, &mut self.cache, &mut self.title_widths, &mut chrome, &mut lifted);
        if app.updates.available() {
            crate::chrome::draw::update_dot(layout.search, self.scale, &mut chrome);
        }
        if let Some(x) = self.drop_slot.and_then(|i| crate::chrome::strip::drop_marker(&layout, i)) {
            use crate::render::cells::{RectInstance, RectShape};
            let s = self.scale;
            lifted.rects.push(RectInstance::shaped(
                (x - 1.5) * s, 11.0 * s, 3.0 * s, 31.0 * s,
                crate::chrome::draw::palette::working(), RectShape::RoundedAll, 1.5 * s,
            ));
        }
        // The strip first, a dragged tab over it, the terminal, then the card over all.
        // The needs-you list's panel, then its cards cut to the list.
        let (mut list, mut cards) = (Frame::default(), Frame::default());
        let mut drawn_menu = None;
        if let Some(menu) = &self.needs_you {
            let layout = self.needs_you_layout(menu);
            draw_needs_you(menu, &layout, now, self.scale, &mut self.cache, &mut list, &mut cards);
            if let Some(fraction) = menu.opening(now) {
                let p = layout.panel;
                let edge = (p.y + p.h * fraction) * self.scale;
                list.clip = Some([p.x * self.scale, p.y * self.scale, p.w * self.scale, p.h * fraction * self.scale]);
                if let Some(c) = cards.clip.as_mut() {
                    c[3] = c[3].min((edge - c[1]).max(0.0));
                }
                self.window.request_redraw();
            } else {
                drawn_menu = Some(layout);
            }
        }
        let mut card = Frame::default();
        self.refresh_tab_search(&app.home);
        if let Some(menu) = &mut self.tab_search {
            let size = self.window.inner_size().to_logical(self.scale as f64);
            let search = menu.layout(size, layout.search.right());
            menu.update_available = app.updates.available();
            if let Some(page) = &menu.update_page {
                menu.age_wake = None;
                crate::chrome::draw::draw_updates(page, search.panel, &app.updates, self.scale, &mut self.cache, &mut card);
            } else {
                menu.age_wake = crate::chrome::draw::draw_tab_search(menu, &search, now, &icons, self.scale, &mut self.cache, &mut card);
            }
        }
        if let Some(find) = &self.find {
            let width = self.window.inner_size().width as f32 / self.scale;
            let (x, y, w, h) = crate::input::find::bar_rect(width, StripMetrics::HEIGHT);
            crate::chrome::draw::draw_find(find.query(), &find.label(), crate::chrome::strip::Rect { x, y, w, h }, self.scale, &mut self.cache, &mut card);
        }
        if let Some(menu) = &self.history {
            let layout = self.history_layout(menu);
            draw_history(menu, &layout, self.scale, &mut self.cache, &mut card);
        }
        if let Some(popup) = &self.popup {
            let layout = self.popup_layout(popup);
            crate::chrome::draw::draw_popup(popup, &layout, self.scale, &mut self.cache, &mut card);
        }
        let mut drawn_command = None;
        if let Some(confirm) = &self.confirm {
            let size = self.window.inner_size().to_logical(self.scale as f64);
            if matches!(confirm.scope, CloseScope::RunTab(_)) {
                if let Some((wrapped, layout)) = crate::chrome::confirm::command_view(confirm, size, &self.cache, self.scale) {
                    draw_card(&wrapped, &layout, self.scale, &mut self.cache, &mut card);
                    drawn_command = Some(layout);
                } else {
                    self.command_shown = None;
                    let notice = ConfirmCard {
                        scope: CloseScope::SessionNotice { history: false },
                        programs: vec!["Command too large to review".into(),
                            "Enlarge the window to see the full command\nor press Escape to decline.".into()],
                    };
                    draw_card(&notice, &card_layout(size), self.scale, &mut self.cache, &mut card);
                }
            } else {
                draw_card(confirm, &card_layout(size), self.scale, &mut self.cache, &mut card);
            }
        }
        let mut tip = Frame::default();
        self.draw_tip(&layout, dragging.is_some(), now, app, &mut tip);
        let presented =
            self.renderer.render(&[&chrome, &lifted, &terminal, &list, &cards, &card, &tip], self.cache.take_uploads(), app.theme.background);
        // If Metal skipped a frame, the old tab strip is still on screen.
        // Keep the native rings with the glyphs they surround.
        if presented && dragging.is_none() {
            self.strip_first = layout.visible.start;
        }
        if presented && let Some(spinners) = self.spinners.as_mut() {
            let height = self.window.inner_size().height as f32 / self.scale;
            spinners.set(&spinner_slots, height, self.scale);
        }
        if presented && self.focused && !self.occluded && let Some(layout) = drawn_command {
            self.command_shown.get_or_insert_with(|| (Instant::now(), layout));
        }
        if presented && let (Some(menu), Some(layout)) = (self.needs_you.as_mut(), drawn_menu) {
            menu.frame_presented(&layout, now, Instant::now());
            if self.focused && !self.occluded {
                app.last_look.record(menu, &layout);
            }
        }
        if presented && !self.shown {
            // Windows start hidden so they never flash white.
            self.window.set_visible(true);
            self.shown = true;
            self.apply_drag_position();
            if !app.launched {
                app.launched = true;
                if let Some(t) = LAUNCHED_AT.get() {
                    log::info!("first frame {} ms after launch", t.elapsed().as_millis());
                }
            }
        }
    }

    /// The strip's tooltip, into `frame`, once the pointer has rested on
    /// something it explains, and while nothing else is up over the strip.
    fn draw_tip(&mut self, layout: &StripLayout, dragging: bool, now: Instant, app: &AppCtx, frame: &mut Frame) {
        use crate::chrome::tip::{TabTip, anchor, home_relative, tip_text};
        let Some(hit) = self.tip.showing(now) else {
            self.tip.drew(now, false);
            return;
        };
        let covered = self.popup.is_some() || self.needs_you.is_some() || self.history.is_some() || self.tab_search.is_some() || self.confirm.is_some();
        if covered || dragging || !self.drag.is_idle() {
            // Not now, nor when what covers it goes.
            self.tip.drew(now, false);
            return;
        }
        let tabs: Vec<TabTip> = match hit {
            StripHit::Tab(_) => self
                .tabs
                .iter()
                .map(|p| TabTip {
                    title: {
                        let mut title = self.titles.get(&p.id()).cloned().unwrap_or_else(placeholder_title).to_string();
                        if let Some(link) = p.status().codex_link() {
                            title.push('\n');
                            title.push_str(link.tip());
                        }
                        title
                    },
                    folder: self.cwds.get(&p.id()).map(|cwd| home_relative(cwd, &app.home)),
                })
                .collect(),
            _ => Vec::new(),
        };
        let drawn = match (tip_text(hit, &tabs, self.board_waiting, self.board_awake, Platform::current()), anchor(layout, hit)) {
            (Some(text), Some(at)) => {
                let window = self.window.inner_size().to_logical(self.scale as f64);
                crate::chrome::draw::draw_tip(&text, at, window, self.scale, &mut self.cache, frame);
                true
            },
            // Its tab is gone: put away, not due again and again.
            _ => false,
        };
        self.tip.drew(now, drawn);
    }

    // ---- mouse ----

    /// The pointer in logical px.
    fn pointer(&self) -> (f32, f32) {
        (self.mouse.pos.0 as f32 / self.scale, self.mouse.pos.1 as f32 / self.scale)
    }

    fn pointer_in_strip(&self) -> bool {
        self.pointer().1 < StripMetrics::HEIGHT
    }

    /// A press in the terminal keeps the mouse until it's released.
    fn terminal_has_mouse(&self) -> bool {
        self.mouse.selecting || self.mouse.reported_button.is_some()
    }

    fn set_hover(&mut self, hover: Option<StripHit>) {
        // Off what a tooltip explains: it goes, and the wait starts again.
        if self.tip.moved(hover, Instant::now()) {
            self.window.request_redraw();
        }
        if hover != self.hover {
            self.hover = hover;
            self.window.request_redraw();
        }
    }

    /// The resize edge under the pointer: Linux only, where Ridge draws
    /// its own decorations.
    fn resize_edge(&self, x: f64, y: f64) -> Option<ResizeDirection> {
        if Platform::current() != Platform::Linux || self.terminal_has_mouse() {
            return None;
        }
        let size = self.window.inner_size().to_logical::<f32>(self.scale as f64);
        let (lx, ly) = (x as f32 / self.scale, y as f32 / self.scale);
        crate::platform::linux::resize_edge(size, lx, ly, self.window.is_maximized())
    }

    fn set_cursor(&mut self, icon: CursorIcon) {
        if icon != self.cursor {
            self.cursor = icon;
            self.window.set_cursor(icon);
        }
    }

    fn on_cursor_moved(&mut self, x: f64, y: f64) -> WindowOutcome {
        if !self.drag.is_idle() {
            return self.drag_motion(x, y);
        }
        let edge = self.resize_edge(x, y);
        let resting = if self.link.is_some() { CursorIcon::Pointer } else { CursorIcon::Default };
        self.set_cursor(edge.map_or(resting, CursorIcon::from));
        if edge.is_some() {
            self.mouse.pos = (x, y);
            self.set_hover(None);
            self.refresh_link();
            return WindowOutcome::Nothing;
        }
        if self.terminal_has_mouse() {
            self.set_hover(None);
            self.on_mouse_move(x, y);
            self.refresh_link();
            return WindowOutcome::Nothing;
        }
        if (y as f32 / self.scale) < StripMetrics::HEIGHT {
            self.mouse.pos = (x, y);
            let (lx, ly) = self.pointer();
            let hit = hit_test(&self.strip_layout(), lx, ly);
            self.set_hover(Some(hit));
            // Pointing at a folded team's chip shows who is in it.
            if let Some(i) = self.pill_at(lx, ly) {
                let folded = self.tabs.get(i).is_some_and(|p| self.teams.is_folded(p.id()));
                if folded && self.popup.is_none() && self.drag.is_idle() {
                    self.open_team_popup(i);
                }
            }
        } else {
            self.set_hover(None);
            // on_mouse_move stores the position itself, after comparing cells.
            self.on_mouse_move(x, y);
        }
        self.refresh_link();
        WindowOutcome::Nothing
    }

    /// The key that makes links live: Cmd on macOS, Ctrl elsewhere.
    fn link_key_held(&self) -> bool {
        if cfg!(target_os = "macos") { self.mods.super_key() } else { self.mods.control_key() && !self.mods.shift_key() }
    }

    /// Work out again which link, if any, the pointer is on.
    fn refresh_link(&mut self) {
        let found = self.link_under_pointer();
        if found != self.link {
            self.link = found;
            self.window.request_redraw();
        }
        let (x, y) = self.mouse.pos;
        if self.resize_edge(x, y).is_none() {
            self.set_cursor(if self.link.is_some() { CursorIcon::Pointer } else { CursorIcon::Default });
        }
    }

    fn link_under_pointer(&self) -> Option<LinkHover> {
        use crate::input::links::{Link, link_at, openable, resolve};
        if !self.link_key_held() || !self.drag.is_idle() || self.confirm.is_some() || self.needs_you.is_some() || self.tab_search.is_some() || self.tabs.is_empty() {
            return None;
        }
        let (x, y) = self.mouse.pos;
        let [ox, oy] = origin(self.scale);
        if (x as f32) < ox || (y as f32) < oy {
            return None;
        }
        let (col, row, _) = self.cell_under_pointer();
        let pane = self.tabs.active_item();
        let (text, hyperlink) = {
            let term = pane.term().lock();
            let line = Line(row as i32 - term.grid().display_offset() as i32);
            if row >= term.screen_lines() || col >= term.columns() {
                return None;
            }
            let cells = &term.grid()[line];
            // One character per column: the second half of a wide one is a space.
            let text: String = (0..term.columns())
                .map(|c| {
                    let cell = &cells[Column(c)];
                    if cell.flags.contains(alacritty_terminal::term::cell::Flags::WIDE_CHAR_SPACER) { ' ' } else { cell.c }
                })
                .collect();
            // A link the program marked itself (OSC 8): every cell that carries it.
            let marked = cells[Column(col)].hyperlink().map(|link| {
                let same = |c: usize| cells[Column(c)].hyperlink().as_ref() == Some(&link);
                let start = (0..col).rev().take_while(|&c| same(c)).last().unwrap_or(col);
                let end = (col..term.columns()).take_while(|&c| same(c)).last().map_or(col + 1, |c| c + 1);
                (start, end, link.uri().to_string())
            });
            (text, marked)
        };
        if let Some((start, end, uri)) = hyperlink {
            return openable(&uri).then_some(LinkHover { row, start, end, target: uri });
        }
        let found = link_at(&text, col)?;
        let target = match found.link {
            Link::Url(url) => url,
            Link::Path { path, .. } => {
                let home = std::env::home_dir()?;
                resolve(&path, self.cwds.get(&pane.id()).map(PathBuf::as_path), &home)?.to_string_lossy().into_owned()
            },
        };
        Some(LinkHover { row, start: found.start, end: found.end, target })
    }

    fn on_mouse_input(&mut self, state: ElementState, button: MouseButton, app: &mut AppCtx) -> WindowOutcome {
        if button == MouseButton::Left && state == ElementState::Released && std::mem::take(&mut self.link_pressed) {
            return WindowOutcome::Nothing;
        }
        if let (MouseButton::Left, ElementState::Pressed, Some(link)) = (button, state, self.link.as_ref()) {
            // Opening a link is all this click does.
            open_target(&link.target);
            self.link_pressed = true;
            return WindowOutcome::Nothing;
        }
        if state == ElementState::Pressed && !self.pointer_in_strip() {
            // A click in the terminal: the question there is wanted there.
            self.release_question();
        }
        if state == ElementState::Pressed {
            let (x, y) = self.mouse.pos;
            if let (MouseButton::Left, Some(dir)) = (button, self.resize_edge(x, y)) {
                if let Err(err) = self.window.drag_resize_window(dir) {
                    log::debug!("resize drag refused: {err}");
                }
                return WindowOutcome::Nothing;
            }
            if self.pointer_in_strip() && !self.terminal_has_mouse() {
                self.strip_press(button, app);
                return WindowOutcome::Nothing;
            }
        } else if button == MouseButton::Left && !self.drag.is_idle() {
            return self.drag_release(app);
        } else if let Some((hit, pressed_with)) = self.mouse.strip_press.take() {
            if pressed_with == button {
                return self.strip_release(hit, button, app);
            }
            return WindowOutcome::Nothing;
        }
        self.on_mouse_button(state, button);
        WindowOutcome::Nothing
    }

    /// Chrome selects a tab on press; closing, `+` and the window buttons
    /// happen on release. Empty strip space moves the window.
    fn strip_press(&mut self, button: MouseButton, app: &AppCtx) {
        let (lx, ly) = self.pointer();
        let hit = hit_test(&self.strip_layout(), lx, ly);
        match (button, hit) {
            (MouseButton::Right, StripHit::Tab(i) | StripHit::Close(i)) => {
                self.open_tab_popup(i);
                return;
            },
            (MouseButton::Left, StripHit::Tab(i)) => {
                // Chrome selects on press; moving the pointer then drags.
                self.change_tabs(app, |t| t.select(i));
                let tab_x = self.strip_layout().tabs[i].rect.x;
                self.drag.press(i, lx, ly, tab_x);
                self.set_hover(None);
                return;
            },
            (MouseButton::Left, StripHit::Empty) => {
                if let Some(i) = self.pill_at(lx, ly) {
                    self.popup = None;
                    self.toggle_fold(i, app);
                    return;
                }
                let now = Instant::now();
                let double = self.mouse.last_strip_click.is_some_and(|t| now - t < MULTI_CLICK);
                self.mouse.last_strip_click = (!double).then_some(now);
                if double {
                    self.title_bar_double_click();
                } else if let Err(err) = self.window.drag_window() {
                    log::debug!("window drag refused: {err}");
                }
                return;
            },
            _ => {},
        }
        self.mouse.strip_press = Some((hit, button));
    }

    /// Double-click on the title bar: the macOS setting, or maximise.
    fn title_bar_double_click(&self) {
        #[cfg(target_os = "macos")]
        {
            use crate::platform::macos::{DoubleClick, double_click_action};
            match double_click_action() {
                DoubleClick::Zoom => self.window.set_maximized(!self.window.is_maximized()),
                DoubleClick::Minimise => self.window.set_minimized(true),
                DoubleClick::Nothing => {},
            }
        }
        #[cfg(not(target_os = "macos"))]
        self.window.set_maximized(!self.window.is_maximized());
    }

    fn strip_release(&mut self, pressed: StripHit, button: MouseButton, app: &mut AppCtx) -> WindowOutcome {
        let (lx, ly) = self.pointer();
        let hit = hit_test(&self.strip_layout(), lx, ly);
        if hit != pressed {
            return WindowOutcome::Nothing;
        }
        match (button, hit) {
            (MouseButton::Left, StripHit::Close(i)) => self.request_close_tab(i, app),
            (MouseButton::Middle, StripHit::Tab(i) | StripHit::Close(i)) => self.request_close_tab(i, app),
            (MouseButton::Left, StripHit::KeepAwake) => WindowOutcome::ToggleKeepAwake,
            (MouseButton::Left, StripHit::NeedsYou) => WindowOutcome::OpenNeedsYou,
            (MouseButton::Left, StripHit::SearchTabs) => {
                self.toggle_tab_search(app);
                WindowOutcome::Nothing
            },
            (MouseButton::Left, StripHit::Plus) => {
                self.new_tab(app, None);
                WindowOutcome::Nothing
            },
            (MouseButton::Left, StripHit::WindowButton(kind)) => match kind {
                WindowButton::Minimise => {
                    self.window.set_minimized(true);
                    WindowOutcome::Nothing
                },
                WindowButton::Maximise => {
                    self.window.set_maximized(!self.window.is_maximized());
                    WindowOutcome::Nothing
                },
                WindowButton::Close => self.request_close_window(app),
            },
            _ => WindowOutcome::Nothing,
        }
    }

    // ---- dragging tabs ----

    /// The pointer on screen (physical px). `None` on Wayland.
    fn global_pointer(&self) -> Option<PhysicalPosition<f64>> {
        let origin = self.window.inner_position().ok()?;
        Some(PhysicalPosition::new(origin.x as f64 + self.mouse.pos.0, origin.y as f64 + self.mouse.pos.1))
    }

    /// Where a window holding only the dragged tab goes so the pointer
    /// holds it at the same place: tab 0's left edge plus `grab`.
    fn follower_position(&self, grab: (f32, f32)) -> Option<PhysicalPosition<i32>> {
        let global = self.global_pointer()?;
        let tab_x = layout_strip(1000.0, 1, 0, None, Platform::current(), Default::default()).tabs[0].rect.x;
        let s = self.scale as f64;
        Some(PhysicalPosition::new(
            (global.x - (tab_x + grab.0) as f64 * s).round() as i32,
            (global.y - grab.1 as f64 * s).round() as i32,
        ))
    }

    #[cfg(target_os = "macos")]
    pub fn final_drag_motion(&mut self) -> Option<WindowOutcome> {
        if self.drag.is_idle() { return None; }
        let pos = crate::platform::macos::drag_release_point(&self.window)?;
        (pos != self.mouse.pos).then(|| self.drag_motion(pos.0, pos.1))
    }

    fn drag_motion(&mut self, x: f64, y: f64) -> WindowOutcome {
        self.mouse.pos = (x, y);
        if let Detaching::MovingSelf { origin, grab, .. } = self.detach {
            self.follow_pointer(origin, grab);
            return WindowOutcome::Nothing;
        }
        let (lx, ly) = self.pointer();
        let layout = self.strip_layout();
        match self.drag.motion(lx, ly, &layout) {
            DragEffect::Detach { tab } => return self.detach_tab(tab),
            DragEffect::Reattach { tab } => {
                let was = std::mem::replace(&mut self.detach, Detaching::No);
                self.window.request_redraw();
                if let Detaching::Following { .. } = was {
                    return WindowOutcome::ReturnDragged { index: tab };
                }
            },
            _ => {
                if let Detaching::Following { grab, .. } = self.detach
                    && let Some(to) = self.follower_position(grab) {
                        return WindowOutcome::MoveDragged { to };
                    }
                self.window.request_redraw();
            },
        }
        WindowOutcome::Nothing
    }

    fn follow_pointer(&mut self, origin: PhysicalPosition<i32>, grab: (f32, f32)) {
        if let Some(global) = self.global_pointer() {
            self.detach = Detaching::MovingSelf { origin, grab, global };
            let s = self.scale as f64;
            self.move_dragged(PhysicalPosition::new(
                (global.x - grab.0 as f64 * s).round() as i32,
                (global.y - grab.1 as f64 * s).round() as i32,
            ));
        }
    }

    fn detach_tab(&mut self, tab: usize) -> WindowOutcome {
        let DragState::Detached { grab, .. } = self.drag.state() else { return WindowOutcome::Nothing };
        let can_position = self.window.inner_position().is_ok();
        self.window.request_redraw();
        match detach_plan(self.tabs.len(), can_position) {
            DetachPlan::NewWindow => {
                let at = self.follower_position(grab);
                let Some(mut pane) = self.tabs.remove(tab) else { return WindowOutcome::Nothing };
                pane.carry_name(self.names.get(&pane.id()).cloned());
                self.forget(pane.id());
                // The source keeps the drag (the OS sends it the pointer
                // until release); the new window just follows.
                let active = self.active_id();
                if let Some(id) = active {
                    self.after_external_change(id);
                }
                self.detach = Detaching::Following { home: tab, grab };
                WindowOutcome::TearOff { pane, at, follow: true }
            },
            DetachPlan::MoveWindow => {
                self.drag.pin();
                let origin = self.window.outer_position().unwrap_or_default();
                let left = self.strip_layout().tabs[tab].rect.x;
                self.follow_pointer(origin, (left + grab.0, grab.1));
                WindowOutcome::Nothing
            },
            DetachPlan::OnRelease => {
                self.detach = Detaching::OnRelease;
                WindowOutcome::Nothing
            },
            DetachPlan::Nothing => {
                self.drag.pin();
                self.detach = Detaching::Inert;
                WindowOutcome::Nothing
            },
        }
    }

    /// After tabs changed without change_tabs (a tab torn off mid-drag,
    /// keeping the drag state): titles and focus for the new active tab.
    fn after_external_change(&mut self, active: PaneId) {
        if self.focused
            && let Some(pane) = self.tabs.iter_mut().find(|p| p.id() == active) {
                pane.report_focus(true);
            }
        // A hidden member may have become active on its own.
        unfold_for(&mut self.teams, Some(active));
        self.sync_window_title();
    }

    fn drag_release(&mut self, app: &AppCtx) -> WindowOutcome {
        let (lx, ly) = self.pointer();
        let layout = self.strip_layout();
        let detach = std::mem::replace(&mut self.detach, Detaching::No);
        let effect = self.drag.release(lx, ly, &layout);
        self.window.request_redraw();
        match (detach, effect) {
            (Detaching::MovingSelf { global, .. }, _) => WindowOutcome::DropDragged { global },
            (Detaching::Following { .. }, DragEffect::Drop { .. }) => {
                self.global_pointer().map_or(WindowOutcome::Nothing, |global| WindowOutcome::DropDragged { global })
            },
            // Released over its own strip without a motion bringing it home.
            (Detaching::Following { home, .. }, _) => WindowOutcome::ReturnDragged { index: home },
            (Detaching::OnRelease, DragEffect::Drop { tab, .. }) => match self.take_tab(tab, app) {
                Some(pane) => WindowOutcome::TearOff { pane, at: None, follow: false },
                None => WindowOutcome::Nothing,
            },
            (_, DragEffect::Reorder { from, to }) => {
                self.change_tabs(app, |t| t.move_tab(from, to));
                WindowOutcome::Nothing
            },
            _ => WindowOutcome::Nothing,
        }
    }

    /// Escape mid-drag: everything goes back where it was.
    fn cancel_drag(&mut self) -> WindowOutcome {
        self.drag.escape();
        self.window.request_redraw();
        match std::mem::replace(&mut self.detach, Detaching::No) {
            Detaching::Following { home, .. } => WindowOutcome::ReturnDragged { index: home },
            Detaching::MovingSelf { origin, .. } => {
                self.move_dragged(origin);
                WindowOutcome::Nothing
            },
            _ => WindowOutcome::Nothing,
        }
    }

    // ---- the terminal (stage 1 behaviour, on the active tab) ----

    fn term_mode(&self) -> TermMode {
        *self.tabs.active_item().term().lock().mode()
    }

    /// Send input to the child and jump back to the live screen if the view
    /// was scrolled into history.
    fn send_input(&mut self, bytes: Vec<u8>) {
        let pane = self.tabs.active_item_mut();
        pane.last_interaction = Some(Instant::now());
        // Arrow keys navigate the native Codex picker. Wait for Codex
        // itself to confirm an answer or an interruption.
        if !pane.status().codex_connected() || pane.status().finished() || pane.status().failed() {
            pane.status_mut().on_key();
            if matches!(bytes.as_slice(), [0x1b] | [0x03]) {
                pane.status_mut().on_interrupt();
            }
        }
        let pane = self.tabs.active_item();
        {
            let mut term = pane.term().lock();
            if term.grid().display_offset() != 0 {
                term.scroll_display(Scroll::Bottom);
                self.window.request_redraw();
            }
        }
        pane.write(bytes);
    }

    /// Copy the selection to the clipboard.
    fn copy_selection(&self, app: &mut AppCtx) {
        let Some(text) = self.tabs.active_item().selection_text() else { return };
        if let Some(clipboard) = app.clipboard()
            && let Err(err) = clipboard.set_text(text) {
                log::warn!("copy failed: {err}");
            }
    }

    /// Paste the clipboard into the child, in chunks.
    fn paste_clipboard(&mut self, app: &mut AppCtx) {
        let Some(text) = app.clipboard().and_then(|c| c.get_text().ok()) else { return };
        let bytes = encode_paste(&text, self.term_mode());
        for piece in chunks(&bytes) {
            self.send_input(piece.to_vec());
        }
    }

    /// The grid cell under the pointer: (column, viewport row, side).
    fn cell_under_pointer(&self) -> (usize, usize, Side) {
        let grid = {
            let term = self.tabs.active_item().term().lock();
            GridSize { cols: term.columns() as u16, rows: term.screen_lines() as u16, cell_w: 0, cell_h: 0 }
        };
        let (x, y) = self.mouse.pos;
        pixel_to_cell(x, y, &self.cache.metrics(), origin(self.scale), grid)
    }

    /// A viewport cell as a grid point (accounts for scrollback position).
    fn grid_point(&self, col: usize, row: usize) -> Point {
        let offset = self.tabs.active_item().term().lock().grid().display_offset();
        Point::new(Line(row as i32 - offset as i32), Column(col))
    }

    /// Whether mouse events go to the program (it asked, and Shift isn't held).
    fn reporting_mouse(&self) -> bool {
        self.term_mode().intersects(TermMode::MOUSE_MODE) && !self.mods.shift_key()
    }

    fn on_mouse_button(&mut self, state: ElementState, button: MouseButton) {
        let (col, row, side) = self.cell_under_pointer();
        let pressed = state == ElementState::Pressed;
        let kind = match button {
            MouseButton::Left => MouseButtonKind::Left,
            MouseButton::Middle => MouseButtonKind::Middle,
            MouseButton::Right => MouseButtonKind::Right,
            _ => return,
        };

        if pressed {
            self.tabs.active_item_mut().last_interaction = Some(Instant::now());
        }
        if self.reporting_mouse() {
            self.mouse.reported_button = pressed.then_some(kind);
            if let Some(bytes) = encode_mouse(kind, pressed, false, col, row, self.mods, self.term_mode()) {
                self.tabs.active_item().write(bytes);
            }
            return;
        }
        if kind != MouseButtonKind::Left {
            return;
        }
        if pressed {
            let now = Instant::now();
            let repeat = self
                .mouse
                .last_click
                .is_some_and(|(t, cell)| now - t < MULTI_CLICK && cell == (col, row));
            self.mouse.click_count = if repeat { self.mouse.click_count % 3 + 1 } else { 1 };
            self.mouse.last_click = Some((now, (col, row)));
            let ty = match self.mouse.click_count {
                2 => SelectionType::Semantic,
                3 => SelectionType::Lines,
                _ => SelectionType::Simple,
            };
            let point = self.grid_point(col, row);
            self.tabs.active_item().start_selection(ty, point, side);
            self.mouse.selecting = true;
            self.mouse.dragged = false;
        } else {
            // A single click without a drag selects nothing.
            if self.mouse.selecting && !self.mouse.dragged && self.mouse.click_count == 1 {
                self.tabs.active_item().clear_selection();
            }
            self.mouse.selecting = false;
        }
        self.window.request_redraw();
    }

    fn on_mouse_move(&mut self, x: f64, y: f64) {
        let before = self.cell_under_pointer();
        self.mouse.pos = (x, y);
        let (col, row, side) = self.cell_under_pointer();
        let moved_cell = (before.0, before.1) != (col, row);

        if self.reporting_mouse() {
            if moved_cell {
                let button = self.mouse.reported_button.unwrap_or(MouseButtonKind::NoButton);
                let pressed = self.mouse.reported_button.is_some();
                if let Some(bytes) = encode_mouse(button, pressed, true, col, row, self.mods, self.term_mode()) {
                    self.tabs.active_item().write(bytes);
                }
            }
            return;
        }
        if self.mouse.selecting {
            if moved_cell {
                self.mouse.dragged = true;
            }
            let point = self.grid_point(col, row);
            self.tabs.active_item().update_selection(point, side);
            self.window.request_redraw();
        }
    }

    fn on_wheel(&mut self, delta: MouseScrollDelta) {
        let cell_h = self.cache.metrics().height as f64;
        let lines = match delta {
            MouseScrollDelta::LineDelta(_, y) => y as f64 * WHEEL_LINES,
            MouseScrollDelta::PixelDelta(p) => p.y / cell_h,
        } + self.mouse.scroll_rest;
        let whole = lines.trunc() as i32;
        self.mouse.scroll_rest = lines.fract();
        if whole == 0 {
            return;
        }
        self.tabs.active_item_mut().last_interaction = Some(Instant::now());
        let mode = self.term_mode();
        let pane = self.tabs.active_item();
        if self.reporting_mouse() {
            let (col, row, _) = self.cell_under_pointer();
            let kind = if whole > 0 { MouseButtonKind::WheelUp } else { MouseButtonKind::WheelDown };
            for _ in 0..whole.unsigned_abs() {
                if let Some(bytes) = encode_mouse(kind, true, false, col, row, self.mods, mode) {
                    pane.write(bytes);
                }
            }
        } else if mode.contains(TermMode::ALT_SCREEN | TermMode::ALTERNATE_SCROLL) {
            // Full-screen programs without mouse support (less, man): arrows.
            let key = Key::Named(if whole > 0 { NamedKey::ArrowUp } else { NamedKey::ArrowDown });
            let input = KeyInput {
                key: &key,
                text: None,
                mods: ModifiersState::empty(),
                state: ElementState::Pressed,
                repeat: false,
            };
            if let Some(bytes) = encode_key(&input, mode) {
                pane.write(bytes.repeat(whole.unsigned_abs() as usize));
            }
        } else {
            pane.scroll(whole);
            self.window.request_redraw();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::events::EventProxy;
    use crate::pane::{GridSize, Pane};
    use crate::tabs::Tabs;
    use alacritty_terminal::grid::Dimensions;

    #[test]
    fn claudes_picker_only_takes_the_question_when_the_terminal_is_visible() {
        assert!(!claude_picker_visible(true, true, true));
        assert!(!claude_picker_visible(false, true, false));
        assert!(!claude_picker_visible(true, false, false));
        assert!(claude_picker_visible(true, true, false));
    }

    #[test]
    fn list_paste_goes_only_to_the_answer_draft() {
        let mut list = NeedsYouMenu::new(vec![]);
        list.start_typing(PaneId(7));
        list.type_text("Use ");
        assert!(list_handles_paste(Some(&mut list), Action::Paste, || Some("日本語\r\n😀".into())));
        assert!(list_handles_paste(Some(&mut list), Action::Paste, || None));
        assert_eq!(list.typed(), Some((PaneId(7), "Use 日本語 😀".into())));
    }

    #[test]
    fn list_paste_never_falls_through_to_the_terminal() {
        let mut list = NeedsYouMenu::new(vec![]);
        let no_read = || panic!("no active answer field");
        assert!(list_handles_paste(Some(&mut list), Action::Paste, no_read));
        assert!(!list_handles_paste(Some(&mut list), Action::Copy, no_read));
        assert!(!list_handles_paste(None, Action::Paste, no_read));
    }

    fn sleeper(proxy: &EventProxy) -> Pane {
        let size = GridSize { cols: 80, rows: 24, cell_w: 8, cell_h: 16 };
        Pane::spawn(size, proxy.clone(), Some(("/bin/sh".into(), vec!["-c".into(), "sleep 2".into()])), None)
            .expect("spawn")
    }

    #[test]
    fn going_to_a_folded_away_member_opens_its_whole_team() {
        let (lead, a, b, other) = (PaneId(1), PaneId(2), PaneId(3), PaneId(9));
        let mut teams = crate::agent::teams::Teams::default();
        teams.join(a, lead);
        teams.join(b, lead);
        teams.toggle_fold(lead);
        // Going to the lead or elsewhere leaves it folded.
        unfold_for(&mut teams, Some(lead));
        unfold_for(&mut teams, Some(other));
        unfold_for(&mut teams, None);
        assert!(teams.is_folded(lead));
        // Going to a member shows every member, and the fold is gone.
        unfold_for(&mut teams, Some(a));
        assert!(!teams.is_folded(lead) && !teams.is_hidden(a) && !teams.is_hidden(b));
        // Going elsewhere afterwards does not hide anyone again.
        unfold_for(&mut teams, Some(other));
        assert!(!teams.is_hidden(a) && !teams.is_hidden(b));
    }

    #[test]
    fn closing_a_tab_mid_drag_cancels_unless_already_torn_off() {
        assert!(!drag_survives_tab_close(Detaching::No));
        assert!(!drag_survives_tab_close(Detaching::OnRelease));
        assert!(!drag_survives_tab_close(Detaching::Inert));
        assert!(drag_survives_tab_close(Detaching::Following { home: 0, grab: (0.0, 0.0) }));
    }

    #[test]
    fn resize_reaches_background_tabs() {
        let (proxy, _rx) = EventProxy::channel();
        let mut tabs = Tabs::new(sleeper(&proxy));
        tabs.insert_after_active(sleeper(&proxy));
        tabs.select(0);
        resize_all(&mut tabs, GridSize { cols: 100, rows: 30, cell_w: 8, cell_h: 16 });
        for pane in tabs.iter() {
            let term = pane.term().lock();
            assert_eq!((term.columns(), term.screen_lines()), (100, 30));
        }
    }
}
