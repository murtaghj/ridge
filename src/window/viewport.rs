//! Window geometry, terminal layout, drawing and tooltips.

use super::*;

impl TermWindow {
    // ---- layout and drawing ----

    pub(super) fn grid(&self) -> GridSize {
        grid_size(self.window.inner_size(), &self.cache.metrics(), self.scale, StripMetrics::HEIGHT)
    }

    /// Resize every pane to the window and font.
    pub(super) fn relayout(&mut self) {
        // A resize moves every tab at once: no trailing behind the edge.
        self.slide.settle();
        self.layout_panes();
        self.window.request_redraw();
    }

    pub(super) fn strip_layout(&self) -> StripLayout {
        let width = self.window.inner_size().width as f32 / self.scale;
        let hovered = match self.hover {
            Some(StripHit::Tab(i) | StripHit::Close(i)) => Some(i),
            _ => None,
        };
        layout_strip_from(width, self.tabs.len(), self.strip_active(), hovered, Platform::current(), self.extras(), self.strip_first)
    }

    // A restore briefly selects every tab. Count only the pane shown to
    // the user, once per visit, even when agent output keeps redrawing.
    pub(super) fn note_visit(&mut self) {
        let pane = self.tabs.active_item_mut();
        if self.last_viewed != Some(pane.id()) {
            self.last_viewed = Some(pane.id());
            pane.last_interaction = Some(Instant::now());
        }
    }

    pub(super) fn redraw(&mut self, app: &mut AppCtx) {
        if self.tabs.is_empty() {
            return;
        }
        if self.focused && self.terminal_uncovered() {
            self.note_visit();
        }
        if self.find_stale {
            self.find_search(false);
        }
        let at = self.terminal_origin();
        let (terminal, view) = {
            let pane = self.tabs.active_item();
            let term = pane.term().lock();
            let view = (term.grid().display_offset(), term.screen_lines(), term.columns());
            (build_frame_with_images(term.renderable_content(), &app.theme, &mut self.cache,
                at, self.focused, Some((&pane.images, view.2))), view)
        };
        let mut terminal = terminal;
        let siblings = self.draw_siblings(app, &mut terminal);
        if let Some(find) = &self.find {
            // Behind the text that matched (cell backgrounds are drawn
            // first, glyphs after every rect).
            use crate::chrome::draw::palette;
            use crate::render::cells::{RectInstance, RectShape};
            let m = self.cache.metrics();
            for (row, first, last, current) in crate::input::find::visible(find, view.0, view.1, view.2) {
                let colour = if current { palette::found_current() } else { palette::found() };
                let (x, y) = (at[0] + first as f32 * m.width, at[1] + row as f32 * m.height);
                terminal.rects.push(RectInstance::shaped(x, y, (last + 1 - first) as f32 * m.width, m.height, colour, RectShape::Plain, 0.0));
            }
        }
        if let Some(link) = &self.link {
            let m = self.cache.metrics();
            let (x, y, w, h) = crate::input::links::underline(link.start, link.end, link.row, (m.width, m.height), at);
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
        let mut titles: Vec<TabTitle> = order
            .iter()
            .map(|&i| self.titles.get(&self.tabs.get(i).expect("tab").id()).cloned().unwrap_or_else(placeholder_title))
            .collect();
        let representative = self.strip_active();
        let active = order.iter().position(|&i| i == representative).unwrap_or(0);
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
        let mut icons: Vec<TabIcon> = order.iter().map(|&i| all_icons[i]).collect();
        self.drawn_icons = all_icons;
        let marks = self.team_marks(&order, &self.drawn_icons);
        let all_context: Vec<Option<u8>> = self.tabs.iter().map(|p| p.status().usage().and_then(|u| u.context_pct)).collect();
        let mut context: Vec<Option<u8>> = order.iter().map(|&i| all_context[i]).collect();
        let standalone: Vec<_> = order.iter().map(|&i| {
            self.tabs.get(i).and_then(|p| p.status().codex_link()) == Some(crate::agent::status::CodexLink::Standalone)
        }).collect();
        self.split_titles(&order, &mut titles, &mut icons, &mut context);
        let view = StripView { standalone: &standalone, titles: &titles, active, hovered: self.hover, dragging, icons: &icons, awake: self.board_awake, native_spinners: self.spinners.is_some(), needs_you_open: self.needs_you_open(), context: &context, teams: &marks };
        let mut chrome = Frame::default();
        let mut lifted = Frame::default();
        let spinner_slots = draw_strip_layers(&view, &layout, self.scale, &mut self.cache, &mut self.title_widths, &mut chrome, &mut lifted);
        self.draw_progress(&layout, &order, &mut chrome);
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
        if let Some(menu) = &self.needs_you && self.viewer.is_none() {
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
        if let Some(inspect) = &mut self.viewer {
            let size = self.window.inner_size().to_logical(self.scale as f64);
            inspect.view.draw(size, self.scale, &mut self.cache, &mut list, &mut cards);
        }
        let mut card = Frame::default();
        self.refresh_tab_search(app);
        if let Some(menu) = &mut self.tab_search {
            let size = self.window.inner_size().to_logical(self.scale as f64);
            let search = menu.layout(size, layout.search.right());
            menu.update_available = app.updates.available();
            if let Some(page) = &menu.update_page {
                menu.age_wake = None;
                crate::chrome::draw::draw_updates(page, search.panel, &app.updates, self.scale, &mut self.cache, &mut card);
            } else {
                menu.age_wake = crate::chrome::draw::draw_tab_search(menu, &search, now, &self.drawn_icons, self.scale, &mut self.cache, &mut card);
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
            if confirm.scope.needs_full_review() {
                if let Some((wrapped, layout)) = crate::chrome::confirm::command_view(confirm, size, &self.cache, self.scale) {
                    draw_card(&wrapped, &layout, self.scale, &mut self.cache, &mut card);
                    drawn_command = Some(layout);
                } else {
                    self.command_shown = None;
                    let notice = ConfirmCard {
                        scope: CloseScope::SessionNotice { history: false },
                        programs: vec!["Request too large to review".into(),
                            "Enlarge the window to see the full request\nor press Escape to decline.".into()],
                    };
                    draw_card(&notice, &card_layout(size), self.scale, &mut self.cache, &mut card);
                }
            } else {
                draw_card(confirm, &card_layout(size), self.scale, &mut self.cache, &mut card);
            }
        }
        let mut tip = Frame::default();
        if self.viewer.is_none() { self.draw_tip(&layout, dragging.is_some(), now, app, &mut tip); }
        let mut layers = vec![&chrome, &lifted, &terminal];
        layers.extend(siblings.iter());
        layers.extend([&list, &cards, &card, &tip]);
        let presented = self.renderer.render(&layers, self.cache.take_uploads(), app.theme.background);
        // If Metal skipped a frame, the old tab strip is still on screen.
        // Keep the native rings with the glyphs they surround.
        if presented && dragging.is_none() {
            self.image_hits = std::mem::take(&mut terminal.images);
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
                        if let Some(n) = app.checkouts.shared.as_ref().and_then(|s| s.count(p.id())) {
                            title.push_str(&format!("\nShared checkout · {n} agents"));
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
}
