//! View output without routing keys, drops, or approvals to a hidden pane.
use super::*;
use crate::output::{Action as Hit, Delivery, Document, Progress, Viewer};
use crate::render::cells::{Frame, RectInstance, RectShape};
pub(super) struct Inspection {
    pub view: Viewer,
    pane: Option<PaneId>,
    back: Option<Viewer>,
}
impl TermWindow {
    fn inspect(&mut self, pane: Option<PaneId>, pages: Vec<Arc<Document>>) {
        if pages.is_empty() {
            return;
        }
        if let Some(menu) = self.needs_you.as_mut() {
            menu.covered();
        }
        self.mouse = MouseState {
            pos: self.mouse.pos,
            ..Default::default()
        };
        self.link = None;
        self.set_hover(None);
        self.viewer = Some(Inspection {
            view: Viewer::new(pages),
            pane,
            back: None,
        });
        self.window.request_redraw();
    }
    fn can_inspect(&self) -> bool {
        self.confirm.is_none()
            && self.viewer.is_none()
            && self.drag.is_idle()
            && self.popup.is_none()
            && self.tab_search.is_none()
            && self.history.is_none()
            && self.find.is_none()
            && !self.mouse.selecting
            && self.mouse.reported_button.is_none()
            && self.mouse.strip_press.is_none()
    }
    pub(super) fn receive_output(&mut self, id: PaneId, d: Delivery, app: &mut AppCtx) {
        let command = d.doc.is_none();
        if let Some(doc) = d.doc {
            app.outputs.entry(id).or_default().push(doc);
        }
        #[cfg(unix)]
        d.reply.send("ok");
        if d.open
            && self.active_id() == Some(id)
            && self.focused
            && self.needs_you.is_none()
            && self.tabs.active_item().status().agent().is_none()
            && self.can_inspect()
        {
            self.view_recent(app, command);
        }
        self.window.request_redraw();
    }
    pub(super) fn view_recent(&mut self, app: &AppCtx, command: bool) {
        if !self.can_inspect() {
            return;
        }
        let (id, text) = if let Some(menu) = &self.needs_you {
            if menu.editor.is_some()
                || menu.review.is_some()
                || menu.typing().is_some()
                || !menu.presented()
                || command
            {
                return;
            }
            let text = match menu.selected.and_then(|i| menu.items.get(i)) {
                Some(ListItem::Entry(entry)) => Some(entry.message.clone()),
                Some(ListItem::Row(row)) => {
                    row.source.update.as_ref().map(|u| u.summary.text.clone())
                }
                _ => return,
            };
            (menu.selected_pane(), text)
        } else {
            let p = self.tabs.active_item();
            (
                Some(p.id()),
                p.status().source().update.map(|u| u.summary.text.clone()),
            )
        };
        if command {
            self.inspect(
                id,
                vec![crate::output::history(&self.tabs.active_item().blocks)],
            );
            return;
        }
        let mut pages = id
            .and_then(|id| app.outputs.get(&id))
            .map(|v| v.pages())
            .unwrap_or_default();
        if let Some(t) = text.filter(|t| !t.is_empty()) {
            pages.push(Document::message(&t));
        }
        if pages.is_empty() {
            if let Some(card) = self.image_hits.last().filter(|_| self.needs_you.is_none()) {
                pages.push(Arc::new(Document::image(
                    "Inline image".into(),
                    vec![card.bitmap.clone()],
                )));
            } else {
                pages.push(Document::empty());
            }
        }
        self.inspect(id, pages);
    }
    pub(super) fn open_image_under_pointer(&mut self) -> bool {
        if !self.can_inspect() || self.needs_you.is_some() {
            return false;
        }
        let (x, y) = (self.mouse.pos.0 as f32, self.mouse.pos.1 as f32);
        let Some(row) = self.image_hits.iter().rev().find(|row| {
            let q = &row.quad;
            x >= q.pos[0] && x < q.pos[0] + q.size[0] && y >= q.pos[1] && y < q.pos[1] + q.size[1]
        }) else {
            return false;
        };
        let image = Document::image("Inline image".into(), vec![row.bitmap.clone()]);
        self.inspect(self.active_id(), vec![Arc::new(image)]);
        true
    }
    fn apply_view(&mut self, action: Hit, app: &mut AppCtx) {
        let Some(inspect) = self.viewer.as_mut() else {
            return;
        };
        match action {
            Hit::Close => {
                if let Some(back) = inspect.back.take() {
                    inspect.view = back;
                } else {
                    self.viewer = None;
                }
            }
            Hit::Copy => {
                if !inspect.view.is_image() {
                    let text = inspect.view.copy();
                    inspect.view.notice = Some(
                        if app.clipboard().is_some_and(|c| c.set_text(text).is_ok()) {
                            "Copied"
                        } else {
                            "Clipboard unavailable"
                        }
                        .into(),
                    );
                }
            }
            Hit::Location(i) => {
                let source = inspect
                    .pane
                    .and_then(|id| self.cwds.get(&id))
                    .and_then(|base| crate::output::source_page(base, inspect.view.location(i)?));
                if let Some(page) = source {
                    inspect.back = Some(std::mem::replace(
                        &mut inspect.view,
                        Viewer::new(vec![page]),
                    ));
                } else {
                    inspect.view.notice = Some("Source unavailable in this tab’s folder".into());
                }
            }
            other => inspect.view.act(other),
        }
        self.window.request_redraw();
    }
    pub(super) fn viewer_shortcut(&mut self, a: Action, app: &mut AppCtx) {
        let action = match a {
            Action::ViewOutput | Action::ViewCommands | Action::CloseTab => Hit::Close,
            Action::Copy => Hit::Copy,
            Action::FontBigger => Hit::Zoom(1.25),
            Action::FontSmaller => Hit::Zoom(0.8),
            Action::FontReset => Hit::Zoom(0.),
            _ => return,
        };
        self.apply_view(action, app)
    }
    pub(super) fn viewer_input(&mut self, event: &WindowEvent, app: &mut AppCtx) -> bool {
        let pos = self.pointer();
        let Some(inspect) = self.viewer.as_mut() else {
            return false;
        };
        let view = &mut inspect.view;
        let hit = match event {
            WindowEvent::CursorMoved { position, .. } => {
                self.mouse.pos = (position.x, position.y);
                let point = (
                    position.x as f32 / self.scale,
                    position.y as f32 / self.scale,
                );
                if view.motion(point) {
                    self.window.request_redraw();
                }
                let cursor = if matches!(view.hit(point), Hit::None | Hit::Select(_)) {
                    CursorIcon::Default
                } else {
                    CursorIcon::Pointer
                };
                if cursor != self.cursor {
                    self.cursor = cursor;
                    self.window.set_cursor(cursor);
                }
                return true;
            }
            WindowEvent::MouseInput {
                button: MouseButton::Left,
                state: ElementState::Pressed,
                ..
            } => {
                if pos.1 < StripMetrics::HEIGHT {
                    self.viewer = None;
                    self.close_needs_you(None);
                    self.window.request_redraw();
                    return false;
                }
                view.start_drag(pos);
                view.hit(pos)
            }
            WindowEvent::MouseInput {
                state: ElementState::Released,
                ..
            } => {
                view.end_drag();
                return true;
            }
            WindowEvent::MouseWheel { delta, .. } => {
                let px = crate::chrome::wheel_px(delta, self.scale);
                if view.is_image() {
                    Hit::Zoom((-px / 300.).clamp(-0.5, 0.5).exp())
                } else {
                    Hit::Scroll(px)
                }
            }
            WindowEvent::KeyboardInput { event, .. } if event.state == ElementState::Pressed => {
                self.swallow_release = Some(event.physical_key);
                if let Some(key) = match_shortcut(
                    &event.key_without_modifiers(),
                    self.mods,
                    cfg!(target_os = "macos"),
                ) {
                    if !event.repeat {
                        self.viewer_shortcut(key, app);
                    }
                    return true;
                }
                match &event.logical_key {
                    Key::Named(NamedKey::Escape) if !event.repeat => Hit::Close,
                    Key::Named(NamedKey::ArrowDown | NamedKey::Tab) => {
                        Hit::Next(if self.mods.shift_key() { -1 } else { 1 })
                    }
                    Key::Named(NamedKey::ArrowUp) => Hit::Next(-1),
                    Key::Named(NamedKey::PageDown | NamedKey::Space) => {
                        Hit::Scroll(self.window.inner_size().height as f32 / self.scale - 160.)
                    }
                    Key::Named(NamedKey::PageUp) => {
                        Hit::Scroll(160. - self.window.inner_size().height as f32 / self.scale)
                    }
                    Key::Named(NamedKey::Home) => Hit::Scroll(-f32::MAX),
                    Key::Named(NamedKey::End) => Hit::Scroll(f32::MAX),
                    Key::Named(NamedKey::ArrowRight) => Hit::Page(1),
                    Key::Named(NamedKey::ArrowLeft) => Hit::Page(-1),
                    Key::Named(NamedKey::Enter) if !event.repeat => view.toggle(),
                    Key::Character(c) if !event.repeat => match c.as_str() {
                        "s" => Hit::Source,
                        "+" | "=" => Hit::Zoom(1.25),
                        "-" => Hit::Zoom(0.8),
                        "0" => Hit::Zoom(0.),
                        _ => return true,
                    },
                    _ => return true,
                }
            }
            WindowEvent::Focused(false) => {
                view.end_drag();
                return false;
            }
            WindowEvent::KeyboardInput { .. }
            | WindowEvent::MouseInput { .. }
            | WindowEvent::DroppedFile(_)
            | WindowEvent::Ime(_) => return true,
            _ => return false,
        };
        self.apply_view(hit, app);
        true
    }
    // Context and team markers already use the bottom edge of the tab.
    pub(super) fn draw_progress(&self, layout: &StripLayout, order: &[usize], frame: &mut Frame) {
        use crate::chrome::draw::palette as p;
        for (slot, &i) in layout.tabs.iter().zip(order) {
            let Some(progress) = self.tabs.get(i).and_then(|p| p.progress) else {
                continue;
            };
            let r = slot.rect;
            if r.w < 32. {
                continue;
            }
            let (fraction, colour) = match progress {
                Progress::Value(n) => (f32::from(n) / 100., p::working()),
                Progress::Error(n) => (if n == 0 { 1. } else { f32::from(n) / 100. }, p::failed()),
                Progress::Paused(n) => {
                    (if n == 0 { 1. } else { f32::from(n) / 100. }, p::waiting())
                }
                Progress::Busy => (1., p::team(1)),
            };
            let s = self.scale;
            if progress == Progress::Busy {
                let mut x = r.x + 12.;
                while x < r.right() - 16. {
                    frame.rects.push(RectInstance::shaped(
                        x * s,
                        (r.y + 1.) * s,
                        4. * s,
                        2. * s,
                        colour,
                        RectShape::RoundedAll,
                        s,
                    ));
                    x += 8.;
                }
                continue;
            }
            for (part, c) in [(1., p::row_selected()), (fraction, colour)] {
                if part > 0. {
                    frame.rects.push(RectInstance::shaped(
                        (r.x + 12.) * s,
                        (r.y + 1.) * s,
                        (r.w - 24.) * s * part,
                        2. * s,
                        c,
                        RectShape::RoundedAll,
                        s,
                    ));
                }
            }
        }
    }
}
