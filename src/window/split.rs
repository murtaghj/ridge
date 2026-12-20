//! Geometry shared by rendering, pointer routing and PTY resizing.
use super::*;
use crate::chrome::strip::Rect;
use crate::splits::{Axis, Direction, Divider, Group, HEADER, Layout, MAX, PAD};

fn arrow_direction(key: &Key) -> Option<Direction> {
    match key {
        Key::Named(NamedKey::ArrowLeft) => Some(Direction::Left),
        Key::Named(NamedKey::ArrowRight) => Some(Direction::Right),
        Key::Named(NamedKey::ArrowDown) => Some(Direction::Down),
        Key::Named(NamedKey::ArrowUp) => Some(Direction::Up),
        _ => None,
    }
}

#[derive(Debug, PartialEq, Eq)]
enum ResizeKey {
    Forward,
    Consume,
    Move(Direction),
}

#[derive(Default)]
pub(super) struct Splits {
    pub groups: Vec<Group>,
    pub visible: Layout,
    pub drag: Option<Divider>,
    pub back: Option<(PaneId, bool)>,
    pub pressed: Option<(PaneId, Control)>,
    pub header_drag: Option<(PaneId, (f32, f32))>,
    pub popup_y: Option<f32>,
    pub wheel: Option<PaneId>,
    // Several arrows may overlap. Each release belongs to the original
    // shortcut, even if Shift was lifted first or focus has since moved.
    resize_keys: HashMap<winit::keyboard::PhysicalKey, PaneId>,
}
impl Splits {
    fn resize_direction(&self, key: &Key, mods: ModifiersState) -> Option<Direction> {
        if self.visible.dividers.is_empty() || mods != (ModifiersState::ALT | ModifiersState::SHIFT)
        {
            return None;
        }
        arrow_direction(key)
    }

    fn resize_input(
        &mut self,
        id: PaneId,
        key: winit::keyboard::PhysicalKey,
        state: ElementState,
        repeat: bool,
        direction: Option<Direction>,
    ) -> ResizeKey {
        if repeat {
            let Some(&owner) = self.resize_keys.get(&key) else {
                return ResizeKey::Forward;
            };
            return match direction {
                Some(dir) if owner == id => ResizeKey::Move(dir),
                _ => ResizeKey::Consume,
            };
        }
        // A fresh press also clears a release that went to a modal or another window.
        let held = self.resize_keys.remove(&key).is_some();
        match (state, direction) {
            (ElementState::Released, _) if held => ResizeKey::Consume,
            (ElementState::Pressed, Some(dir)) => {
                self.resize_keys.insert(key, id);
                ResizeKey::Move(dir)
            }
            _ => ResizeKey::Forward,
        }
    }

    pub fn group(&self, id: PaneId) -> Option<&Group> {
        self.groups.iter().find(|g| g.contains(id))
    }
    pub fn group_mut(&mut self, id: PaneId) -> Option<&mut Group> {
        self.groups.iter_mut().find(|g| g.contains(id))
    }
    pub fn remove(&mut self, id: PaneId) -> Option<PaneId> {
        let idx = self.groups.iter().position(|g| g.contains(id))?;
        let next = self.groups[idx].remove(id);
        if self.groups[idx].ids().len() < 2 {
            self.groups.remove(idx);
        }
        next
    }
    pub fn title(
        &self,
        id: PaneId,
        names: &HashMap<PaneId, String>,
        titles: &HashMap<PaneId, TabTitle>,
        name: String,
    ) -> String {
        let Some(g) = self.group(id) else { return name };
        let prefix = names
            .get(&g.first())
            .or_else(|| titles.get(&g.first()).map(|t| &t.folder))
            .filter(|s| !s.is_empty());
        match prefix {
            Some(s) if !name.starts_with(s) => format!("{s} › {name}"),
            _ => format!("{} panes › {name}", g.ids().len()),
        }
    }
}
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Control {
    Menu,
    Zoom,
    Close,
}
const BUTTON: f32 = 26.;
fn controls(r: Rect) -> [(Control, Rect); 3] {
    let button = |i: f32| Rect {
        x: r.right() - 6. - BUTTON * i,
        y: r.y,
        w: BUTTON,
        h: HEADER,
    };
    [
        (Control::Close, button(1.)),
        (Control::Zoom, button(2.)),
        (Control::Menu, button(3.)),
    ]
}

impl TermWindow {
    pub(super) fn canvas(&self) -> Rect {
        let size = self
            .window
            .inner_size()
            .to_logical::<f32>(self.scale as f64);
        Rect {
            x: 0.,
            y: StripMetrics::HEIGHT,
            w: size.width,
            h: (size.height - StripMetrics::HEIGHT).max(0.),
        }
    }
    fn limits(&self) -> [f32; 2] {
        let m = self.cache.metrics();
        // Aim for 80 columns when possible. Allow narrower side-by-side
        // agents on laptop displays; avoid spawning an unusably small PTY.
        [
            2. * PAD[0] + 40. * m.width / self.scale,
            HEADER + 2. * PAD[1] + 7. * m.height / self.scale,
        ]
    }
    fn split_grid(&self, r: Rect) -> GridSize {
        let m = self.cache.metrics();
        GridSize {
            cols: (((r.w - 2. * PAD[0]) * self.scale / m.width).floor() as u16).max(2),
            rows: (((r.h - HEADER - 2. * PAD[1]) * self.scale / m.height).floor() as u16).max(1),
            cell_w: m.width as u16,
            cell_h: m.height as u16,
        }
    }
    pub(super) fn pane_origin(&self, id: PaneId) -> [f32; 2] {
        match self.splits.visible.rect(id) {
            Some(r) => [
                ((r.x + PAD[0]) * self.scale).round(),
                ((r.y + HEADER + PAD[1]) * self.scale).round(),
            ],
            None => origin(self.scale),
        }
    }
    pub(super) fn terminal_origin(&self) -> [f32; 2] {
        self.pane_origin(self.tabs.active_item().id())
    }
    pub(super) fn layout_panes(&mut self) {
        self.splits.drag = None;
        self.splits.header_drag = None;
        self.splits.pressed = None;
        self.link = None;
        self.image_hits.clear();
        self.splits.visible = Layout::default();
        let full = self.grid();
        if self.splits.groups.is_empty() {
            resize_all(&mut self.tabs, full);
            self.window.request_redraw();
            return;
        }
        let area = self.canvas();
        let min = self.limits();
        let mut sizes = HashMap::new();
        let active = self.active_id();
        for group in &self.splits.groups {
            let mut layout = group.layout(area, min);
            if group.zoom || !group.fits(area, min) {
                // Hidden panes keep their last size and their live processes.
                for (p, _) in &layout.panes {
                    sizes.insert(*p, None);
                }
                layout.panes = vec![(group.focus, area)];
                layout.dividers.clear();
            }
            for &(id, r) in &layout.panes {
                sizes.insert(id, Some(self.split_grid(r)));
            }
            if active.is_some_and(|id| group.contains(id)) {
                self.splits.visible = layout
            }
        }
        for pane in self.tabs.iter_mut() {
            if let Some(size) = sizes.get(&pane.id()).copied().unwrap_or(Some(full)) {
                pane.resize(size)
            }
        }
        self.window.request_redraw();
    }
    pub(super) fn pane_at(&self, (x, y): (f32, f32)) -> Option<PaneId> {
        if self.splits.visible.panes.is_empty() {
            return self.active_id();
        }
        self.splits
            .visible
            .panes
            .iter()
            .find(|(_, r)| r.contains(x, y) && y >= r.y + HEADER)
            .map(|v| v.0)
    }
    pub(super) fn split_tab(&self, id: PaneId) -> PaneId {
        self.splits.group(id).map_or(id, Group::first)
    }
    pub(super) fn strip_active(&self) -> usize {
        let i = self.tabs.active();
        let Some(id) = self.active_id() else { return i };
        let lead = self.split_tab(id);
        if lead == id {
            i
        } else {
            self.tabs.position(|p| p.id() == lead).unwrap_or(i)
        }
    }
    pub(super) fn strip_target(&self, i: usize) -> usize {
        self.tabs
            .get(i)
            .and_then(|p| self.splits.group(p.id()))
            .and_then(|g| self.tabs.position(|p| p.id() == g.focus))
            .unwrap_or(i)
    }
    pub(super) fn tab_positions(&self) -> Vec<usize> {
        self.tabs
            .iter()
            .enumerate()
            .filter(|(_, p)| self.split_tab(p.id()) == p.id())
            .map(|(i, _)| i)
            .collect()
    }
    pub(super) fn tab_step(&self, action: Action) -> usize {
        let list = self.tab_positions();
        let active = self.strip_active();
        let current = list.iter().position(|i| *i == active).unwrap_or(0);
        let next = match action {
            Action::NextTab => (current + 1) % list.len(),
            Action::PrevTab => (current + list.len() - 1) % list.len(),
            Action::SelectTab(8) => list.len() - 1,
            Action::SelectTab(i) => i,
            _ => current,
        };
        self.strip_target(list.get(next).copied().unwrap_or(active))
    }
    fn install_group(&mut self, g: Group, app: &AppCtx) {
        let id = g.focus;
        self.splits.groups.retain(|old| !old.contains(g.first()));
        self.splits.groups.push(g);
        self.select_pane(id, app);
        self.layout_panes();
    }
    fn split_error(&mut self, text: &str) {
        self.session_notice("Can't split this tab", text, false);
    }
    fn split_at(&mut self, id: PaneId, axis: Axis, other: Option<PaneId>, app: &AppCtx) {
        let Some(i) = self.tabs.position(|p| p.id() == id) else {
            return;
        };
        let mut g = self
            .splits
            .group(id)
            .cloned()
            .unwrap_or_else(|| Group::single(id));
        let mut trial = g.clone();
        let pending = PaneId(0);
        if !trial.add(id, pending, axis) {
            self.split_error("This tab already has four panes.\nMove a pane to a new tab first.");
            return;
        }
        if !trial.fits(self.canvas(), self.limits()) {
            self.split_error(if axis == Axis::Right {
                "Widen the window, split below or use a new tab."
            } else {
                "Make the window taller, split right or use a new tab."
            });
            return;
        }
        let next = if let Some(other) = other {
            if other == id || self.splits.group(other).is_some() || !self.contains(other) {
                return;
            }
            other
        } else {
            let size = self.split_grid(
                trial
                    .layout(self.canvas(), self.limits())
                    .rect(pending)
                    .unwrap(),
            );
            let p = self.tabs.get(i).unwrap();
            let cwd = p
                .status()
                .session_cwd()
                .map(PathBuf::from)
                .or_else(|| p.foreground().and_then(|fg| fg.cwd))
                .or_else(|| self.cwds.get(&id).cloned());
            let new = match Pane::spawn(size, app.proxy.clone(), None, cwd.as_deref()) {
                Ok(p) => p,
                Err(e) => {
                    log::error!("split: {e}");
                    self.split_error("The new shell could not start.");
                    return;
                }
            };
            let next = new.id();
            // Register the group before selecting the new shell. Otherwise
            // switching to it transiently resizes the PTY to the full window.
            g.add(id, next, axis);
            self.splits.groups.retain(|old| !old.contains(id));
            self.splits.groups.push(g);
            self.change_tabs(app, |t| t.insert(i + 1, new));
            return;
        };
        g.add(id, next, axis);
        self.install_group(g, app);
    }
    fn split_team(&mut self, id: PaneId, app: &AppCtx) {
        let lead = self.teams.lead_of(id).unwrap_or(id);
        let members = self.teams.members(lead);
        if members.is_empty() {
            return;
        }
        let mut ids = vec![lead];
        ids.extend(
            members
                .into_iter()
                .filter(|p| self.contains(*p))
                .take(MAX - 1),
        );
        if ids.iter().any(|id| self.splits.group(*id).is_some()) {
            self.split_error("Return the team to separate tabs first.");
            return;
        }
        for count in (2..=ids.len()).rev() {
            for axis in [Axis::Right, Axis::Below] {
                let g = Group::team(&ids[..count], axis);
                if g.fits(self.canvas(), self.limits()) {
                    if self.teams.is_folded(lead) {
                        self.teams.toggle_fold(lead);
                    }
                    self.install_group(g, app);
                    return;
                }
            }
        }
        self.split_error("Enlarge the window or reduce the font size.");
    }
    pub(super) fn pane_action(
        &mut self,
        id: PaneId,
        action: Action,
        app: &AppCtx,
    ) -> WindowOutcome {
        let Some(i) = self.tabs.position(|p| p.id() == id) else {
            return WindowOutcome::Nothing;
        };
        match action {
            Action::Split(axis) => self.split_at(id, axis, None, app),
            Action::SplitTeam => self.split_team(id, app),
            Action::JoinNext => {
                let p = self.split_tab(id);
                if let Some(other) = self
                    .tabs
                    .iter()
                    .skip_while(|t| t.id() != p)
                    .skip(1)
                    .find(|t| self.splits.group(t.id()).is_none() && !self.teams.is_hidden(t.id()))
                    .map(Pane::id)
                {
                    self.split_at(id, Axis::Right, Some(other), app);
                }
            }
            Action::PaneFocus(d) => {
                if let Some(g) = self.splits.group(id)
                    && let Some(next) = g.layout(self.canvas(), self.limits()).neighbour(id, d)
                {
                    self.select_pane(next, app);
                }
            }
            Action::ZoomPane | Action::BalancePanes => {
                if self.splits.group(id).is_some() {
                    self.select_pane(id, app);
                    let g = self.splits.group_mut(id).unwrap();
                    if action == Action::ZoomPane {
                        g.zoom = !g.zoom
                    } else {
                        g.resize(None);
                        g.zoom = false
                    }
                    self.layout_panes();
                }
            }
            Action::DetachPane | Action::Unsplit => {
                if action == Action::DetachPane {
                    self.splits.remove(id);
                } else {
                    self.splits.groups.retain(|g| !g.contains(id));
                }
                self.select_pane(id, app);
                self.layout_panes();
            }
            Action::CloseGroup => {
                if let Some(g) = self.splits.group(id) {
                    let scope = CloseScope::Split(g.first(), g.ids().len());
                    self.select_pane(g.focus, app);
                    self.open_card(ConfirmCard {
                        scope,
                        programs: vec![],
                    });
                } else {
                    return self.request_close_tab(i, app);
                }
            }
            Action::CloseTab => return self.request_close_tab(i, app),
            _ => {}
        }
        WindowOutcome::Nothing
    }
    pub(super) fn split_lines(&self, id: PaneId, lines: &mut Vec<crate::chrome::popup::Line>) {
        use crate::chrome::popup::{Act, Line};
        let group = self.splits.group(id);
        let is_team = self.teams.lead_of(id).is_some() || !self.teams.members(id).is_empty();
        let pick = |label: &str, hint: &str, action| Line::Pick {
            label: label.into(),
            hint: hint.into(),
            dot: None,
            act: Act::Pane(id, action),
        };
        let mac = cfg!(target_os = "macos");
        let mut choices = if group.is_some_and(|g| g.ids().len() == MAX) {
            vec![]
        } else {
            vec![
                pick(
                    "Split right",
                    if mac { "⌘D" } else { "Ctrl Shift D" },
                    Action::Split(Axis::Right),
                ),
                pick(
                    "Split below",
                    if mac { "⇧⌘D" } else { "Ctrl Shift E" },
                    Action::Split(Axis::Below),
                ),
            ]
        };
        if let Some(g) = group {
            choices.push(pick(
                if g.zoom { "Restore panes" } else { "Zoom pane" },
                if mac { "⌘↩" } else { "Ctrl Shift Enter" },
                Action::ZoomPane,
            ));
            choices.push(pick("Balance panes", "", Action::BalancePanes));
            choices.push(pick("Move pane to new tab", "", Action::DetachPane));
            if is_team || g.ids().len() > 2 {
                choices.push(pick("Return to separate tabs", "", Action::Unsplit));
            }
            lines.retain(|line| {
                !matches!(
                    line,
                    Line::Pick {
                        act: Act::CloseTab(_) | Act::Fold(_),
                        ..
                    }
                )
            });
            lines.push(pick(
                "Close pane",
                if mac { "⌘W" } else { "Ctrl Shift W" },
                Action::CloseTab,
            ));
            lines.push(pick("Close split tab…", "", Action::CloseGroup));
        } else if is_team {
            choices.push(pick("Show team side by side", "", Action::SplitTeam));
        }
        if self
            .tabs
            .iter()
            .skip_while(|t| t.id() != self.split_tab(id))
            .skip(1)
            .any(|p| self.splits.group(p.id()).is_none() && !self.teams.is_hidden(p.id()))
            && group.is_none_or(|g| g.ids().len() < MAX)
        {
            choices.push(pick("Join next tab on right", "", Action::JoinNext));
        }
        choices.push(Line::Rule);
        lines.splice(..0, choices);
    }
    pub(super) fn resize_split_key(&mut self, event: &winit::event::KeyEvent) -> bool {
        if self.splits.visible.dividers.is_empty() && self.splits.resize_keys.is_empty() {
            return false;
        }
        let id = self.tabs.active_item().id();
        let direction = self.splits.resize_direction(&event.logical_key, self.mods);
        let dir = match self.splits.resize_input(
            id,
            event.physical_key,
            event.state,
            event.repeat,
            direction,
        ) {
            ResizeKey::Forward => return false,
            ResizeKey::Consume => return true,
            ResizeKey::Move(dir) => dir,
        };
        let m = self.cache.metrics();
        let cell = [m.width / self.scale, m.height / self.scale];
        if let Some(change) = self.splits.visible.nudge(id, dir, cell)
            && let Some(group) = self.splits.group_mut(id)
        {
            group.resize(Some(change));
            self.layout_panes();
        }
        // Even at the limit the shortcut belongs to Ridge, including its release.
        true
    }

    pub(super) fn split_key(&mut self, key: &Key, app: &AppCtx) -> bool {
        if *key == Key::Named(NamedKey::Escape)
            && let Some((p, zoom)) = self.splits.back.take()
        {
            if let Some(g) = self.splits.group_mut(p) {
                g.zoom = zoom;
            }
            if self.select_pane(p, app) {
                self.layout_panes();
            }
            return true;
        }
        if self.splits.visible.panes.is_empty() || self.mods != ModifiersState::ALT {
            return false;
        }
        let Some(dir) = arrow_direction(key) else {
            return false;
        };
        self.pane_action(self.tabs.active_item().id(), Action::PaneFocus(dir), app);
        true
    }
}

use crate::{
    agent::status::Mark,
    chrome::draw::{agent_glyph, draw_icon, line, palette as p},
    render::{
        cells::{RectInstance, RectShape},
        icons::Icon,
        ui_text::UiRun,
    },
    theme::Rgba,
};
fn rect(x: f32, y: f32, w: f32, h: f32) -> Rect {
    Rect { x, y, w, h }
}
fn fill(f: &mut Frame, r: Rect, s: f32, c: Rgba, radius: f32) {
    if r.w <= 0. || r.h <= 0. {
        return;
    }
    f.rects.push(RectInstance::shaped(
        (r.x * s).round(),
        (r.y * s).round(),
        (r.w * s).round(),
        (r.h * s).round(),
        c,
        if radius > 0. {
            RectShape::RoundedAll
        } else {
            RectShape::Plain
        },
        radius * s,
    ));
}
fn priority(icon: TabIcon) -> u8 {
    match icon {
        TabIcon::Marked {
            mark: Mark::Asking, ..
        } => 5,
        TabIcon::Marked {
            mark: Mark::Failed, ..
        } => 4,
        TabIcon::Working { .. } => 3,
        TabIcon::Marked { .. } => 2,
        TabIcon::Agent(_) => 1,
        _ => 0,
    }
}
impl TermWindow {
    pub(super) fn split_titles(
        &self,
        order: &[usize],
        titles: &mut [TabTitle],
        icons: &mut [TabIcon],
        context: &mut [Option<u8>],
    ) {
        for g in &self.splits.groups {
            let Some(k) = order
                .iter()
                .position(|&i| self.tabs.get(i).unwrap().id() == g.first())
            else {
                continue;
            };
            let mut best = icons[k];
            for (j, &i) in order.iter().enumerate() {
                if g.contains(self.tabs.get(i).unwrap().id()) && priority(icons[j]) > priority(best)
                {
                    best = icons[j];
                }
            }
            icons[k] = best;
            context[k] = None;
            let t = &mut titles[k];
            t.program = self
                .names
                .get(&g.first())
                .cloned()
                .or_else(|| (!t.folder.is_empty()).then(|| t.folder.clone()))
                .unwrap_or_else(|| t.program.clone());
            t.folder = format!("{} panes", g.ids().len());
        }
    }

    pub(super) fn draw_siblings(&mut self, app: &AppCtx, active: &mut Frame) -> Vec<Frame> {
        let mut layers = vec![];
        if self.splits.visible.panes.is_empty() {
            return layers;
        }
        let s = self.scale;
        let mut bars = Frame::default();
        let pos = self.pointer();
        let now = Instant::now();
        let Some(group) = self.splits.group(self.tabs.active_item().id()) else {
            return layers;
        };
        let ids = group.ids();
        let single = self.splits.visible.panes.len() == 1;
        for &(id, r) in &self.splits.visible.panes {
            let Some(pane) = self.tabs.iter().find(|p| p.id() == id) else {
                continue;
            };
            let selected = self.active_id() == Some(id);
            let clip = Some([
                r.x * s,
                (r.y + HEADER) * s,
                r.w * s,
                (r.h - HEADER).max(0.) * s,
            ]);
            if selected {
                active.clip = clip;
            } else {
                let term = pane.term().lock();
                let mut frame = build_frame_with_images(
                    term.renderable_content(),
                    &app.theme,
                    &mut self.cache,
                    [
                        (s * (r.x + PAD[0])).round(),
                        (s * (r.y + HEADER + PAD[1])).round(),
                    ],
                    false,
                    Some((&pane.images, term.columns())),
                );
                frame.clip = clip;
                layers.push(frame);
            }
            let header = Rect { h: HEADER, ..r };
            fill(
                &mut bars,
                header,
                s,
                if selected { p::row() } else { p::card() },
                0.,
            );
            let status = pane.status();
            let icon = status.agent().map(agent_glyph).unwrap_or(Icon::Prompt);
            let colour = if selected {
                p::active_title()
            } else {
                p::title()
            };
            let (word, tint) = match status.status(now) {
                Status::Waiting => match status.mark() {
                    Mark::Asking => ("Needs you", p::waiting()),
                    Mark::Failed => ("Failed", p::failed()),
                    Mark::Done => ("Idle", p::done()),
                },
                Status::Working => ("Working", p::working()),
                Status::Idle => ("Idle", p::title()),
                Status::Shell => ("", p::title()),
            };
            let edge = if selected {
                p::working()
            } else {
                p::separator()
            };
            fill(
                &mut bars,
                rect(r.x, r.y + HEADER - 1., r.w, 1.),
                s,
                edge,
                0.,
            );
            if r.w < 126. {
                continue;
            }
            draw_icon(
                icon,
                rect(r.x + 11., r.y + 8., 14., 14.),
                if word.is_empty() { colour } else { tint },
                s,
                &mut self.cache,
                &mut bars,
            );
            let title = self
                .titles
                .get(&id)
                .cloned()
                .unwrap_or_else(placeholder_title);
            let mut runs = vec![UiRun {
                text: title.program,
                colour,
                weight: if selected { 650 } else { 550 },
            }];
            if !title.folder.is_empty() {
                runs.push(UiRun {
                    text: format!("   {}", title.folder),
                    colour: p::folder(),
                    weight: 450,
                })
            }
            let mut tag = word.to_string();
            if let Some(pct) = status.usage().and_then(|v| v.context_pct) {
                tag.push_str(&format!("  {pct}%"))
            }
            if single {
                let position = ids.iter().position(|p| *p == id).unwrap_or(0) + 1;
                tag.push_str(&format!("  {position} of {}", ids.len()))
            }
            let cy = r.y + HEADER * 0.5;
            let mut right = r.right() - 90.;
            if !tag.is_empty() && r.w > 260. {
                let width = tag.chars().count() as f32 * 6.7 + 12.;
                right -= width;
                line(
                    &mut self.cache,
                    s,
                    &[UiRun {
                        text: tag,
                        colour: tint,
                        weight: 550,
                    }],
                    11.5 * s,
                    right,
                    cy,
                    right + width,
                    &mut bars.glyphs,
                );
            }
            if right > r.x + 34. {
                line(
                    &mut self.cache,
                    s,
                    &runs,
                    12. * s,
                    r.x + 32.,
                    cy,
                    right - 4.,
                    &mut bars.glyphs,
                );
            }
            for (ctrl, area) in controls(r) {
                let hover = area.contains(pos.0, pos.1) && self.popup.is_none();
                if hover {
                    fill(
                        &mut bars,
                        rect(area.x + 2., area.y + 4., 22., 22.),
                        s,
                        p::pill_edge(),
                        5.,
                    )
                }
                let icon = match ctrl {
                    Control::Menu => Icon::ChevronDown,
                    Control::Zoom if single => Icon::Minimise,
                    Control::Zoom => Icon::Maximise,
                    Control::Close => Icon::Close,
                };
                draw_icon(
                    icon,
                    rect(area.x + 7., area.y + 9., 12., 12.),
                    if hover {
                        p::active_title()
                    } else {
                        p::active_control()
                    },
                    s,
                    &mut self.cache,
                    &mut bars,
                );
            }
        }
        for d in &self.splits.visible.dividers {
            let mut r = d.bar;
            if d.axis.horizontal() {
                r.x += 2.;
                r.w = 2.
            } else {
                r.y += 2.;
                r.h = 2.
            }
            fill(
                &mut bars,
                r,
                s,
                if d.bar.contains(pos.0, pos.1) {
                    p::working()
                } else {
                    p::pill_edge()
                },
                0.,
            );
        }
        if let Some(d) = self.splits.drag {
            fill(&mut bars, d.guide(pos), s, p::working(), 2.)
        }
        if let Some((id, start)) = self.splits.header_drag
            && distance(start, pos) > 6.
        {
            let target = self
                .splits
                .visible
                .panes
                .iter()
                .find(|(key, r)| *key != id && r.contains(pos.0, pos.1));
            if let Some((_, r)) = target {
                fill(&mut bars, rect(r.x, r.y, r.w, 3.), s, p::working(), 0.);
            }
        }
        layers.push(bars);
        layers
    }
}
fn distance(a: (f32, f32), b: (f32, f32)) -> f32 {
    (a.0 - b.0).hypot(a.1 - b.1)
}
impl TermWindow {
    pub(super) fn split_hover(&self, pos: (f32, f32)) -> Option<CursorIcon> {
        for d in &self.splits.visible.dividers {
            if d.bar.contains(pos.0, pos.1) {
                return Some(if d.axis.horizontal() {
                    CursorIcon::ColResize
                } else {
                    CursorIcon::RowResize
                });
            }
        }
        for (_, r) in &self.splits.visible.panes {
            if r.contains(pos.0, pos.1) && pos.1 < r.y + HEADER {
                return Some(if pos.0 > r.right() - 86. {
                    CursorIcon::Pointer
                } else {
                    CursorIcon::Grab
                });
            }
        }
        None
    }
    pub(super) fn split_press(&mut self, button: MouseButton, app: &AppCtx) -> bool {
        let pos = self.pointer();
        if self.splits.visible.panes.is_empty() {
            return false;
        }
        if let Some(d) = self
            .splits
            .visible
            .dividers
            .iter()
            .find(|d| d.bar.contains(pos.0, pos.1))
        {
            if button == MouseButton::Left {
                self.splits.drag = Some(*d);
            }
            return true;
        }
        let Some((id, r)) = self
            .splits
            .visible
            .panes
            .iter()
            .find(|(_, r)| r.contains(pos.0, pos.1))
            .copied()
        else {
            return false;
        };
        if pos.1 < r.y + HEADER {
            if button == MouseButton::Right {
                if let Some(i) = self.tabs.position(|p| p.id() == id) {
                    self.open_tab_popup(i)
                }
            } else if button == MouseButton::Left {
                if let Some((control, _)) = controls(r)
                    .into_iter()
                    .find(|(_, a)| a.contains(pos.0, pos.1))
                {
                    self.splits.pressed = Some((id, control))
                } else {
                    self.splits.header_drag = Some((id, pos));
                }
            }
            return true;
        }
        if self.active_id() != Some(id) {
            self.select_pane(id, app);
            // A focus click must never also select an option in a TUI.
            if self.term_mode().intersects(TermMode::MOUSE_MODE) && !self.mods.shift_key() {
                self.link_pressed = button == MouseButton::Left;
                return true;
            }
        }
        false
    }
    pub(super) fn split_capture(&mut self, event: &WindowEvent, app: &AppCtx) -> bool {
        if self.splits.drag.is_none()
            && self.splits.pressed.is_none()
            && self.splits.header_drag.is_none()
        {
            return false;
        }
        match event {
            WindowEvent::CursorMoved { position, .. } => {
                self.mouse.pos = (position.x, position.y);
                self.window.request_redraw();
                true
            }
            WindowEvent::MouseInput {
                state: ElementState::Released,
                button: MouseButton::Left,
                ..
            } => {
                let pos = self.pointer();
                if let Some(d) = self.splits.drag.take() {
                    if let Some(g) = self.splits.group_mut(self.tabs.active_item().id()) {
                        g.resize(Some((d.path, d.ratio(pos))));
                    }
                    self.layout_panes();
                } else if let Some((id, ctrl)) = self.splits.pressed.take() {
                    if let Some(r) = self.splits.visible.rect(id)
                        && controls(r)
                            .iter()
                            .any(|(c, r)| *c == ctrl && r.contains(pos.0, pos.1))
                    {
                        match ctrl {
                            Control::Menu => {
                                if let Some(i) = self.tabs.position(|p| p.id() == id) {
                                    self.open_tab_popup(i)
                                }
                            }
                            Control::Zoom => {
                                self.pane_action(id, Action::ZoomPane, app);
                            }
                            Control::Close => {
                                self.pane_action(id, Action::CloseTab, app);
                            }
                        }
                    }
                } else if let Some((id, start)) = self.splits.header_drag.take() {
                    if distance(pos, start) < 6. {
                        self.select_pane(id, app);
                    } else if pos.1 < StripMetrics::HEIGHT {
                        self.pane_action(id, Action::DetachPane, app);
                    } else if let Some((other, _)) = self
                        .splits
                        .visible
                        .panes
                        .iter()
                        .find(|(key, r)| *key != id && r.contains(pos.0, pos.1))
                        .copied()
                    {
                        if let Some(g) = self.splits.group_mut(id) {
                            g.swap(id, other)
                        }
                        self.select_pane(id, app);
                        self.layout_panes()
                    }
                }
                self.window.request_redraw();
                true
            }
            WindowEvent::KeyboardInput { event, .. }
                if event.logical_key == Key::Named(NamedKey::Escape) =>
            {
                self.swallow_release = Some(event.physical_key);
                self.cancel_split_capture();
                true
            }
            WindowEvent::Focused(false)
            | WindowEvent::Resized(_)
            | WindowEvent::ScaleFactorChanged { .. } => {
                self.cancel_split_capture();
                false
            }
            WindowEvent::MouseInput { .. }
            | WindowEvent::MouseWheel { .. }
            | WindowEvent::KeyboardInput { .. }
            | WindowEvent::DroppedFile(_)
            | WindowEvent::Ime(_) => true,
            _ => false,
        }
    }
    pub(super) fn cancel_split_capture(&mut self) {
        self.splits.pressed = None;
        self.splits.drag = None;
        self.splits.header_drag = None;
        self.window.request_redraw();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_held_resize_arrows_repeat_and_each_release_is_consumed() {
        use ElementState::{Pressed, Released};
        use ResizeKey::{Consume, Forward, Move};
        use winit::keyboard::{KeyCode, PhysicalKey};
        let mut s = Splits::default();
        let a = PaneId(1);
        let b = PaneId(2);
        let left = PhysicalKey::Code(KeyCode::ArrowLeft);
        let up = PhysicalKey::Code(KeyCode::ArrowUp);
        let dir = Some(Direction::Left);
        assert_eq!(
            s.resize_input(a, left, Pressed, false, dir),
            Move(Direction::Left)
        );
        assert_eq!(
            s.resize_input(a, left, Pressed, true, dir),
            Move(Direction::Left)
        );
        assert_eq!(
            s.resize_input(a, up, Pressed, false, Some(Direction::Up)),
            Move(Direction::Up)
        );
        assert_eq!(s.resize_input(b, left, Pressed, true, dir), Consume);
        assert_eq!(s.resize_input(a, left, Pressed, true, None), Consume);
        assert_eq!(s.resize_input(a, up, Released, false, None), Consume);
        assert_eq!(s.resize_input(a, left, Released, false, None), Consume);
        assert_eq!(s.resize_input(a, left, Pressed, false, None), Forward);
        assert_eq!(s.resize_input(a, left, Pressed, true, dir), Forward);
        assert_eq!(s.resize_input(a, left, Released, false, None), Forward);
    }

    #[test]
    fn resize_shortcuts_only_claim_exact_modified_arrows_with_visible_dividers() {
        let mut state = Splits::default();
        let mods = ModifiersState::ALT | ModifiersState::SHIFT;
        let left = Key::Named(NamedKey::ArrowLeft);
        assert_eq!(state.resize_direction(&left, mods), None);
        let group = Group::team(&[PaneId(1), PaneId(2)], Axis::Right);
        state.visible = group.layout(rect(0., 46., 1200., 700.), [340., 170.]);
        assert_eq!(state.resize_direction(&left, mods), Some(Direction::Left));
        for other in [
            ModifiersState::empty(),
            ModifiersState::SHIFT,
            ModifiersState::ALT,
            mods | ModifiersState::SUPER,
            mods | ModifiersState::CONTROL,
        ] {
            assert_eq!(state.resize_direction(&left, other), None);
        }
        assert_eq!(
            state.resize_direction(&Key::Named(NamedKey::Enter), mods),
            None
        );
        state.visible.dividers.clear();
        state.visible.panes.truncate(1);
        assert_eq!(state.resize_direction(&left, mods), None);
    }

    #[test]
    fn removal_dissolves_the_last_pair_without_affecting_other_groups() {
        let [a, b, c, d] = [PaneId(1), PaneId(2), PaneId(3), PaneId(4)];
        let mut state = Splits::default();
        state.groups.push(Group::team(&[a, b], Axis::Right));
        state.groups.push(Group::team(&[c, d], Axis::Below));
        assert_eq!(state.remove(a), Some(b));
        assert!(state.group(b).is_none());
        assert_eq!(state.group(c).unwrap().ids(), [c, d]);
        assert_eq!(state.remove(a), None);
    }

    #[test]
    fn the_group_icon_surfaces_the_most_urgent_sibling() {
        use crate::chrome::draw::tab_icon;
        let states = [
            (Status::Waiting, Mark::Asking),
            (Status::Waiting, Mark::Failed),
            (Status::Working, Mark::Done),
            (Status::Waiting, Mark::Done),
            (Status::Idle, Mark::Done),
            (Status::Shell, Mark::Done),
        ];
        let ranks = states.map(|(status, mark)| priority(tab_icon(status, mark, Some("codex"), 0)));
        assert!(ranks.windows(2).all(|pair| pair[0] > pair[1]));
    }
}
