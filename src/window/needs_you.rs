//! Needs You panel, answer editor and navigation.

use super::*;

impl TermWindow {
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
        menu.invalidate_sources();
        self.update_needs_you(items, inbox, sessions);
        self.window.request_redraw();
    }

    pub fn needs_you_changed(&mut self, rows: &[AgentRow], plan: &Option<crate::agent::usage::PlanView>, app: &AppCtx) -> bool {
        let active = self.active_id();
        self.needs_you.as_mut().is_some_and(|menu|
            menu.sources_changed(rows, plan, &app.inbox, app.inbox_sessions.revision, active))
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
    pub(super) fn clamp_needs_you(&mut self) {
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

    pub(super) fn close_needs_you(&mut self, jumping_to: Option<PaneId>) {
        if self.needs_you.take().is_none() { return; }
        // Jumping elsewhere never exposes this tab. Keep its reply open.
        if jumping_to.is_none() || jumping_to == self.active_id() {
            self.release_question();
        }
        self.window.request_redraw();
    }

    /// The panel fills the terminal below the existing tab strip.
    pub(super) fn needs_you_layout(&self, menu: &NeedsYouMenu) -> DropdownLayout {
        let strip = self.strip_layout();
        let anchor = strip.count.right();
        menu.layout(self.window.inner_size().to_logical(self.scale as f64), anchor)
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

    pub(super) fn find_in_inbox(&mut self, app: &mut AppCtx) {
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

    pub(super) fn needs_you_input(&mut self, event: &WindowEvent, app: &mut AppCtx) -> Option<WindowOutcome> {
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
                        if c.eq_ignore_ascii_case("o") {
                            self.view_recent(app, false);
                            return Some(WindowOutcome::Nothing);
                        }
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
                if layout.output_button(menu).is_some_and(|button|button.contains(x,y)) {
                    self.view_recent(app, false);
                    return Some(WindowOutcome::Nothing);
                }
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
                                    if let Some(r) = card.record {
                                        app.inbox.edit(r.id, r.version, Change::Dismiss, "");
                                        self.needs_you.as_mut()?.invalidate_frame();
                                    } else if let Some((pane, update)) = card.pane.zip(card.update) {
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
                                    let mut editor = Editor::new(card, action);
                                    if action == Act::Record
                                        && let Some(text) = editor.card.record.as_ref().and_then(|r| app.inbox.unrecorded(r)) {
                                        editor.draft = text.into();
                                        editor.warning = Some("Already sent to Codex. Record saves this answer locally.");
                                    }
                                    menu.editor = Some(editor);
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
}
