//! Return to the conversation behind a recorded item without guessing a target.
use super::{Card, ListItem, Origin, Project};
use crate::agent::sessions::{HistoryEntry, TabSnap, restore_input};
use std::collections::HashMap;
use std::sync::Arc;

/// Earlier runs are newest first. Cache only the resume information
/// needed by the inbox. Never look up a conversation by title or folder.
#[derive(Default)]
pub struct Sessions {
    pub(crate) revision: u64,
    tabs: HashMap<String, Arc<TabSnap>>,
    opening: HashMap<String, crate::pane::PaneId>,
    live: std::collections::HashSet<String>,
}

impl Sessions {
    pub fn refresh(&mut self, history: &[HistoryEntry]) {
        self.revision += 1;
        self.tabs.clear();
        let mut seen = std::collections::HashSet::new();
        for run in history {
            let mut this_run = std::collections::HashSet::new();
            for tab in run.snapshot.windows.iter().flat_map(|w| &w.tabs) {
                let Some(agent) = &tab.agent else { continue };
                let Some(id) = agent
                    .session
                    .as_deref()
                    .filter(|id| crate::agent::valid_session_id(id))
                else {
                    continue;
                };
                if crate::agent::Provider::named(&agent.agent).is_none() {
                    continue;
                }
                let key = format!("{}-{id}", agent.agent);
                if seen.contains(&key) {
                    continue;
                }
                // If two tabs claimed the same session in this run there is
                // no unique source. Don't fall back to older launch settings.
                if !this_run.insert(key.clone()) {
                    self.tabs.remove(&key);
                    continue;
                }
                if tab.cwd.as_ref() == Some(&agent.cwd) && agent.cwd.is_absolute() {
                    self.tabs.insert(
                        key,
                        Arc::new(TabSnap {
                            cwd: tab.cwd.clone(),
                            agent: Some(agent.clone()),
                            name: tab.name.clone(),
                            ..Default::default()
                        }),
                    );
                }
            }
            seen.extend(this_run);
        }
    }

    pub fn sync(
        &mut self,
        rows: &[crate::agent::board::AgentRow],
        panes: impl Iterator<Item = crate::pane::PaneId>,
    ) {
        self.live.clear();
        if self.tabs.is_empty() && self.opening.is_empty() {
            return;
        }
        self.live.extend(
            rows.iter()
                .filter(|row| row.source.session.is_some())
                .map(crate::agent::inbox::key),
        );
        if !self.opening.is_empty() {
            let before = self.opening.len();
            let present: std::collections::HashSet<_> = panes.collect();
            self.opening.retain(|key, id| {
                present.contains(id)
                    && !self.live.contains(key)
                    && !rows
                        .iter()
                        .any(|r| r.pane == *id && r.source.session.is_some())
            });
            if self.opening.len() != before { self.revision += 1; }
        }
    }

    pub fn started(&mut self, key: String, pane: crate::pane::PaneId) {
        self.revision += 1;
        self.opening.insert(key, pane);
    }

    pub fn attach(&self, items: &mut [ListItem]) {
        for item in items {
            if let ListItem::Entry(c) = item
                && c.pane.is_none()
                && c.project().is_some()
                && c.via != Origin::Ridge
                && !self.live.contains(&c.session)
                && !self.opening.contains_key(&c.session)
                && let Some(tab) = self.tabs.get(&c.session)
            {
                c.resume = Some(tab.clone());
            }
        }
    }
}

impl Card {
    /// Recheck the saved directory and displayed tab at the point of use.
    pub fn resume_tab(&self, items: &[ListItem]) -> Option<Arc<TabSnap>> {
        let tab = self.resume.as_ref()?;
        let cwd = tab.cwd.as_deref()?;
        if !cwd.is_dir() || &Project::at(cwd)? != self.project()? || restore_input(tab).is_none() {
            return None;
        }
        items
            .iter()
            .any(|i| {
                matches!(i,ListItem::Entry(c) if c.pane.is_none()
            && c.stamp()==self.stamp() && c.session==self.session && c.project()==self.project()
            && c.resume.as_ref()==Some(tab))
            })
            .then(|| tab.clone())
    }
}
