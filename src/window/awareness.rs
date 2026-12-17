//! Read the live pane at delivery time. A saved team layout never carries
//! the user's permission to share a later run's state.
use super::*;
use crate::agent::{
    awareness::{self, Participant, Problem, Query, Report, Role, State},
    memory_peer::Peer,
};

impl TermWindow {
    fn team_lead(&self, id: PaneId) -> Option<PaneId> {
        self.teams
            .lead_of(id)
            .or_else(|| (!self.teams.members(id).is_empty()).then_some(id))
    }

    fn live_team(&self, lead: PaneId, caller: Option<(PaneId, &Peer)>) -> Option<Vec<Participant>> {
        let members = self.teams.members(lead);
        if members.is_empty() || members.len() >= awareness::MAX_TEAM {
            return None;
        }
        std::iter::once(lead)
            .chain(members)
            .map(|id| {
                let pane = self.tabs.iter().find(|p| p.id() == id)?;
                let fg = pane.foreground()?;
                let agent = agent_name(&fg.args, DEFAULT_AGENTS);
                // In an interactive shell, the CLI itself temporarily owns
                // the terminal. Never substitute the shell for an agent.
                let direct = agent.is_none()
                    && caller.is_some_and(|(from, peer)| from == id && peer.is_leader(fg.pid));
                let pid = if direct {
                    pane.shell_pid() as i32
                } else {
                    fg.pid
                };
                let process = Peer::process_key(pid)?;
                let generation = pane.status().session_generation();
                Some(Participant {
                    pane: id,
                    process,
                    generation,
                    agent,
                })
            })
            .collect()
    }

    pub(super) fn stop_team_sharing(&mut self, id: PaneId) {
        let lead = self.teams.lead_of(id).unwrap_or(id);
        self.sharing.revoke(lead);
    }

    pub(super) fn sharing_enabled(&mut self, lead: PaneId) -> bool {
        if !self.sharing.enabled(lead) {
            return false;
        }
        let current = self.live_team(lead, None).unwrap_or_default();
        self.sharing.permits(lead, lead, &current)
    }

    pub(super) fn offer_sharing(&mut self, lead: PaneId) {
        let Some(team) = self.live_team(lead, None) else {
            self.open_card(ConfirmCard {
                scope: CloseScope::SessionNotice { history: false },
                programs: vec![
                    "Team status unavailable".into(),
                    format!(
                        "Check that all tabs are running.\nSharing supports up to {} tabs.",
                        awareness::MAX_TEAM
                    ),
                ],
            });
            return;
        };
        let card = crate::chrome::confirm::share_card(lead, team.len());
        self.sharing.offer(team);
        self.open_card(card);
    }

    pub(super) fn confirm_sharing(&mut self, lead: PaneId) {
        let current = self.live_team(lead, None).unwrap_or_default();
        if !self.sharing.confirm(lead, &current) {
            self.open_card(ConfirmCard {
                scope: CloseScope::SessionNotice { history: false },
                programs: vec![
                    "Team changed".into(),
                    "Status is still private. Review the team again.".into(),
                ],
            });
        }
    }

    fn team_read(&mut self, id: PaneId, peer: &Peer) -> Result<Report, Problem> {
        let lead = self.team_lead(id).ok_or(Problem::NoTeam)?;
        if !self.sharing.enabled(lead) {
            return Err(Problem::TeamPrivate);
        }
        let roster = self.live_team(lead, Some((id, peer))).unwrap_or_default();
        let now = Instant::now();
        self.sharing.report(lead, id, &roster, |pane| {
            let tab = self
                .tabs
                .iter()
                .find(|p| p.id() == pane)
                .expect("live team");
            State::from_pane(tab.status(), now)
        })
    }

    fn read_status(
        &mut self,
        id: PaneId,
        peer: &Peer,
        query: Query,
        app: &AppCtx,
    ) -> Result<Report, Problem> {
        let tab = self
            .tabs
            .iter()
            .find(|p| p.id() == id)
            .ok_or(Problem::Unavailable)?;
        let fg = tab.foreground().ok_or(Problem::Unavailable)?;
        let pid = fg.pid;
        if !peer.belongs_to(pid) || !peer.is_ridge() {
            return Err(Problem::Rejected);
        }
        // A quiet provider can ask before the first output-driven title poll.
        let agent = agent_name(&fg.args, DEFAULT_AGENTS);
        if tab.status().agent() != agent.as_deref() {
            self.poll_title(id, &app.home);
        }
        let status = self
            .tabs
            .iter()
            .find(|p| p.id() == id)
            .ok_or(Problem::Unavailable)?
            .status();
        let report = match query {
            Query::Whoami => {
                let role = match self.team_lead(id) {
                    None => Role::Solo,
                    Some(lead) if lead == id => Role::Lead,
                    Some(_) => Role::Member,
                };
                Report::Whoami {
                    pane: id.0,
                    role,
                    agent,
                    state: State::from_pane(status, Instant::now()),
                }
            }
            Query::Doctor => Report::Doctor {
                codex_session: status.codex_link().into(),
            },
            Query::Capabilities => Report::Capabilities {
                team_status: self.team_read(id, peer).is_ok(),
            },
            Query::TeamStatus => self.team_read(id, peer)?,
            Query::CheckoutStatus => {
                // Use the pane's own foreground cwd. No target path is accepted.
                let cwd = if status.codex_connected() && agent.as_deref() == Some("codex") {
                    status.session_cwd().map(Path::new).or(fg.cwd.as_deref())
                } else {
                    fg.cwd.as_deref()
                }
                .ok_or(Problem::Unavailable)?;
                let checkout = crate::git::checkout(cwd);
                Report::CheckoutStatus {
                    in_checkout: checkout.is_some(),
                    other_agents: checkout
                        .map_or(0, |(root, _)| app.checkouts.others_in(id, &root)),
                }
            }
        };
        let pane = self
            .tabs
            .iter()
            .find(|p| p.id() == id)
            .ok_or(Problem::Unavailable)?;
        if crate::procinfo::foreground_pid(pane.pty_fd()) != Some(pid) || !peer.belongs_to(pid) {
            return Err(Problem::Rejected);
        }
        Ok(report)
    }

    pub(super) fn answer_status(
        &mut self,
        id: PaneId,
        peer: Peer,
        query: Query,
        reply: crate::events::Reply,
        app: &AppCtx,
    ) {
        let report = self
            .read_status(id, &peer, query, app)
            .unwrap_or_else(|error| Report::Error { error });
        reply.send(&report.json());
    }
}
