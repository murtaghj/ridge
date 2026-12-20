//! Pointer input, links, tab dragging and terminal selection.

use super::*;

impl TermWindow {
    // ---- mouse ----

    /// The pointer in logical px.
    pub(super) fn pointer(&self) -> (f32, f32) {
        (self.mouse.pos.0 as f32 / self.scale, self.mouse.pos.1 as f32 / self.scale)
    }

    pub(super) fn pointer_in_strip(&self) -> bool {
        self.pointer().1 < StripMetrics::HEIGHT
    }

    /// A press in the terminal keeps the mouse until it's released.
    fn terminal_has_mouse(&self) -> bool {
        self.mouse.selecting || self.mouse.reported_button.is_some()
    }

    pub(super) fn set_hover(&mut self, hover: Option<StripHit>) {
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

    pub(super) fn on_cursor_moved(&mut self, x: f64, y: f64, app: &AppCtx) -> WindowOutcome {
        if !self.drag.is_idle() {
            return self.drag_motion(x, y, app);
        }
        let edge = self.resize_edge(x, y);
        if !self.splits.visible.panes.is_empty() && !self.terminal_has_mouse() {
            let p = (x as f32 / self.scale, y as f32 / self.scale);
            if self.split_hover(p).is_some() || self.split_hover(self.pointer()).is_some() { self.window.request_redraw(); }
            if p.1 >= StripMetrics::HEIGHT && self.pane_at(p) != self.active_id() {
                self.mouse.pos = (x, y);
                self.set_hover(None);
                self.link = None;
                self.set_cursor(edge.map(CursorIcon::from).or_else(|| self.split_hover(p)).unwrap_or_default());
                return WindowOutcome::Nothing;
            }
        }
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
    pub(super) fn refresh_link(&mut self) {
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
        if self.pane_at(self.pointer()) != self.active_id() { return None; }
        let [ox, oy] = self.terminal_origin();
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

    pub(super) fn on_mouse_input(&mut self, state: ElementState, button: MouseButton, app: &mut AppCtx) -> WindowOutcome {
        if state == ElementState::Pressed && !self.pointer_in_strip() && !self.terminal_has_mouse()
            && self.resize_edge(self.mouse.pos.0, self.mouse.pos.1).is_none() && self.split_press(button, app) {
            return WindowOutcome::Nothing;
        }
        if button == MouseButton::Left && state == ElementState::Pressed && !self.reporting_mouse()
            && !self.pointer_in_strip() && self.open_image_under_pointer() {
            return WindowOutcome::Nothing;
        }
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
                self.open_tab_popup(self.strip_target(i));
                return;
            },
            (MouseButton::Left, StripHit::Tab(i)) => {
                // Chrome selects on press; moving the pointer then drags.
                let target = self.strip_target(i);
                self.change_tabs(app, |t| t.select(target));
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
            (MouseButton::Left, StripHit::Close(i)) => self.pane_action(self.tabs.get(i).expect("hit tab").id(), Action::CloseGroup, app),
            (MouseButton::Middle, StripHit::Tab(i) | StripHit::Close(i)) => self.pane_action(self.tabs.get(i).expect("hit tab").id(), Action::CloseGroup, app),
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
    pub(super) fn global_pointer(&self) -> Option<PhysicalPosition<f64>> {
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
    pub fn final_drag_motion(&mut self, app: &AppCtx) -> Option<WindowOutcome> {
        if self.drag.is_idle() { return None; }
        let pos = crate::platform::macos::drag_release_point(&self.window)?;
        (pos != self.mouse.pos).then(|| self.drag_motion(pos.0, pos.1, app))
    }

    fn drag_motion(&mut self, x: f64, y: f64, app: &AppCtx) -> WindowOutcome {
        self.mouse.pos = (x, y);
        if let Detaching::MovingSelf { origin, grab, .. } = self.detach {
            self.follow_pointer(origin, grab);
            return WindowOutcome::Nothing;
        }
        let (lx, ly) = self.pointer();
        let layout = self.strip_layout();
        match self.drag.motion(lx, ly, &layout) {
            DragEffect::Detach { tab } => return self.detach_tab(tab, app),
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

    fn detach_tab(&mut self, tab: usize, app: &AppCtx) -> WindowOutcome {
        let DragState::Detached { grab, .. } = self.drag.state() else { return WindowOutcome::Nothing };
        let can_position = self.window.inner_position().is_ok();
        self.window.request_redraw();
        match detach_plan(self.tab_positions().len(), can_position) {
            DetachPlan::NewWindow => {
                let at = self.follower_position(grab);
                let Some(pane) = self.take_tab(tab, app) else { return WindowOutcome::Nothing };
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
    pub(super) fn cancel_drag(&mut self) -> WindowOutcome {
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

    pub(super) fn term_mode(&self) -> TermMode {
        *self.tabs.active_item().term().lock().mode()
    }

    /// Send input to the child and jump back to the live screen if the view
    /// was scrolled into history.
    pub(super) fn send_input(&mut self, bytes: Vec<u8>) {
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
    pub(super) fn copy_selection(&self, app: &mut AppCtx) {
        let Some(text) = self.tabs.active_item().selection_text() else { return };
        if let Some(clipboard) = app.clipboard()
            && let Err(err) = clipboard.set_text(text) {
                log::warn!("copy failed: {err}");
            }
    }

    /// Paste the clipboard into the child, in chunks.
    pub(super) fn paste_clipboard(&mut self, app: &mut AppCtx) {
        let Some(text) = app.clipboard().and_then(|c| c.get_text().ok()) else { return };
        let bytes = encode_paste(&text, self.term_mode());
        for piece in chunks(&bytes) {
            self.send_input(piece.to_vec());
        }
    }

    /// The grid cell under the pointer: (column, viewport row, side).
    fn cell_under_pointer(&self) -> (usize, usize, Side) {
        self.cell_for(self.tabs.active_item())
    }

    fn cell_for(&self, pane: &Pane) -> (usize, usize, Side) {
        let grid = {
            let term = pane.term().lock();
            GridSize { cols: term.columns() as u16, rows: term.screen_lines() as u16, cell_w: 0, cell_h: 0 }
        };
        let (x, y) = self.mouse.pos;
        pixel_to_cell(x, y, &self.cache.metrics(), self.pane_origin(pane.id()), grid)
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
            // A focus change or chrome action can consume a press. Never
            // deliver its unmatched release to a different terminal.
            if !pressed && self.mouse.reported_button != Some(kind) { return; }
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

    pub(super) fn on_wheel(&mut self, delta: MouseScrollDelta) {
        let Some(id) = self.pane_at(self.pointer()) else { return };
        if self.splits.wheel != Some(id) {
            self.mouse.scroll_rest = 0.;
            self.splits.wheel = Some(id);
        }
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
        let Some(i) = self.tabs.position(|p| p.id() == id) else { return };
        self.tabs.get_mut(i).unwrap().last_interaction = Some(Instant::now());
        let pane = self.tabs.get(i).unwrap();
        let mode = *pane.term().lock().mode();
        if mode.intersects(TermMode::MOUSE_MODE) && !self.mods.shift_key() {
            let (col, row, _) = self.cell_for(pane);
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
