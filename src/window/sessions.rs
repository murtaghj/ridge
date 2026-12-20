//! Capture and restore a window and its panes.

use super::*;

impl TermWindow {
    pub(super) fn tab_snapshot(&self, pane: &Pane) -> TabSnap {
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
        let teams = self.teams.snapshot(self.pane_ids());
        WindowSnap { tabs, active: self.tabs.active(), frame, teams, splits: self.splits.groups.clone() }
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

    pub(super) fn restore_pane(&mut self, pane: &Pane, tab: &TabSnap, scrollback: Option<&str>) {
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
        let mut opened = vec![None; snap.tabs.len()];
        for (n, tab) in snap.tabs.iter().enumerate() {
            match Pane::spawn(self.grid(), app.proxy.clone(), None, tab.cwd.as_deref()) {
                Ok(pane) => {
                    self.restore_pane(&pane, tab, texts.get(n).and_then(Option::as_deref));
                    opened[n] = Some(pane.id());
                    self.change_tabs(app, |t| t.insert(t.len(), pane));
                },
                Err(err) => log::error!("could not start the shell: {err}"),
            }
        }
        let Some(active) = opened.get(snap.active).copied().flatten()
            .or_else(|| opened.iter().flatten().next().copied()) else { return };
        if let Some(i) = fresh.and_then(|id| self.tabs.position(|p| p.id() == id))
            && let Some(pane) = self.change_tabs(app, |t| t.remove(i)) {
                self.forget(pane.id());
            }
        self.teams.restore(&snap.teams, &opened);
        let ids = snap.tabs.iter().zip(&opened).filter_map(|(tab, p)| Some((PaneId(tab.id?), (*p)?))).collect();
        self.splits.groups.extend(snap.splits.iter().filter_map(|g| g.restored(&ids)));
        if let Some(g) = self.splits.group_mut(active) { g.focus = active; }
        self.layout_panes();
        if let Some(i) = self.tabs.position(|p| p.id() == active) {
            self.change_tabs(app, |t| t.select(i));
        }
        self.window.request_redraw();
    }
}
