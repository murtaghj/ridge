//! Version 1 of the read-only pane API. Requests have no target parameter.
//! The only projection of a peer is a team-local number, role, agent and state.

use super::status::{CodexLink, Mark, PaneStatus, Status};
use crate::pane::PaneId;
use serde::{Deserialize, Serialize};
use std::{
    collections::HashMap,
    time::{Duration, Instant},
};

pub const VERSION: u8 = 1;
pub const MAX_TEAM: usize = 32;
pub const PREFIX: &str = "awareness-v1 ";

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Query {
    Whoami,
    TeamStatus,
    CheckoutStatus,
    Capabilities,
    Doctor,
}

impl Query {
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "whoami" => Some(Self::Whoami),
            "team_status" => Some(Self::TeamStatus),
            "checkout_status" => Some(Self::CheckoutStatus),
            "capabilities" => Some(Self::Capabilities),
            "doctor" => Some(Self::Doctor),
            _ => None,
        }
    }

    pub fn key(self) -> &'static str {
        match self {
            Self::Whoami => "whoami",
            Self::TeamStatus => "team_status",
            Self::CheckoutStatus => "checkout_status",
            Self::Capabilities => "capabilities",
            Self::Doctor => "doctor",
        }
    }
}

#[derive(Debug, Clone, Copy, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Problem {
    OutsideRidge,
    Unavailable,
    Rejected,
    RateLimited,
    TeamPrivate,
    NoTeam,
    InvalidRequest,
}

impl Problem {
    pub fn message(self) -> &'static str {
        match self {
            Self::OutsideRidge => "Run this from a Ridge tab.",
            Self::Unavailable => {
                "The Ridge API is unavailable. Check the app version and reopen the tab."
            }
            Self::Rejected => "Run this from the foreground of the original Ridge tab.",
            Self::RateLimited => "Too many status checks. Try again in a second.",
            Self::TeamPrivate => {
                "Team status is private. Only the user can share it from the lead tab's menu."
            }
            Self::NoTeam => "This tab is not on a team.",
            Self::InvalidRequest => "Unknown status query or extra arguments.",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Role {
    Solo,
    Lead,
    Member,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum State {
    Shell,
    Working,
    Idle,
    NeedsInput,
    Failed,
}

impl State {
    pub(crate) fn from_pane(status: &PaneStatus, now: Instant) -> Self {
        match (status.status(now), status.mark()) {
            (Status::Working, _) => Self::Working,
            (Status::Shell, _) => Self::Shell,
            (Status::Idle, _) | (Status::Waiting, Mark::Done) => Self::Idle,
            (Status::Waiting, Mark::Failed) => Self::Failed,
            (Status::Waiting, Mark::Asking) => Self::NeedsInput,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Link {
    Checking,
    Connected,
    Standalone,
    Inactive,
}

impl From<Option<CodexLink>> for Link {
    fn from(link: Option<CodexLink>) -> Self {
        match link {
            None => Self::Inactive,
            Some(CodexLink::Checking(_)) => Self::Checking,
            Some(CodexLink::Connected | CodexLink::Ready) => Self::Connected,
            Some(CodexLink::Standalone) => Self::Standalone,
        }
    }
}

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Member {
    pub number: usize,
    pub you: bool,
    pub role: Role,
    pub agent: Option<String>,
    pub state: State,
}

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "operation", rename_all = "snake_case")]
pub enum Report {
    Whoami {
        pane: u64,
        role: Role,
        agent: Option<String>,
        state: State,
    },
    TeamStatus {
        members: Vec<Member>,
    },
    CheckoutStatus {
        in_checkout: bool,
        other_agents: usize,
    },
    Capabilities {
        team_status: bool,
    },
    Doctor {
        codex_session: Link,
    },
    Error {
        error: Problem,
    },
}

impl Report {
    pub fn json(&self) -> String {
        let mut value = serde_json::to_value(self).expect("serializable status");
        value["version"] = VERSION.into();
        if let Self::Capabilities { team_status } = self {
            let mut reads = vec![
                Query::Whoami,
                Query::CheckoutStatus,
                Query::Capabilities,
                Query::Doctor,
            ];
            if *team_status {
                reads.push(Query::TeamStatus);
            }
            value["reads"] = serde_json::json!(reads);
        }
        value.to_string()
    }

    #[cfg(unix)]
    pub(crate) fn decode(reply: &str, query: Query) -> Result<Self, Problem> {
        let value: serde_json::Value =
            serde_json::from_str(reply).map_err(|_| Problem::Unavailable)?;
        if value["version"] != VERSION
            || (value["operation"] != query.key() && value["operation"] != "error")
        {
            return Err(Problem::Unavailable);
        }
        match serde_json::from_value(value).map_err(|_| Problem::Unavailable)? {
            Self::Error { error } => Err(error),
            report => Ok(report),
        }
    }
}

// Keep live authorization separate from Teams and its serialized layout.
// Process birth time also distinguishes a process from a later reuse of its PID.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Participant {
    pub pane: PaneId,
    pub process: (i32, (u64, u64)),
    pub generation: u64,
    pub agent: Option<String>,
}

#[derive(Default)]
pub(crate) struct Sharing {
    active: HashMap<PaneId, Vec<Participant>>,
    pending: Option<Vec<Participant>>,
}

impl Sharing {
    pub fn enabled(&self, lead: PaneId) -> bool {
        self.active.contains_key(&lead)
    }

    pub fn offer(&mut self, team: Vec<Participant>) {
        self.pending = Some(team);
    }

    pub fn cancel(&mut self) {
        self.pending = None;
    }

    pub fn confirm(&mut self, lead: PaneId, current: &[Participant]) -> bool {
        let pending = self.pending.take();
        if !(2..=MAX_TEAM).contains(&current.len())
            || current[0].pane != lead
            || pending.as_deref() != Some(current)
        {
            return false;
        }
        self.active.insert(lead, current.to_vec());
        log::info!("team status shared for {} live tabs", current.len());
        true
    }

    pub fn revoke(&mut self, lead: PaneId) {
        if self.active.remove(&lead).is_some() {
            log::info!("team status sharing stopped");
        }
        if self
            .pending
            .as_ref()
            .and_then(|r| r.first())
            .is_some_and(|p| p.pane == lead)
        {
            self.cancel();
        }
    }

    pub fn permits(&mut self, lead: PaneId, caller: PaneId, current: &[Participant]) -> bool {
        let Some(saved) = self.active.get(&lead) else {
            return false;
        };
        if saved != current {
            self.revoke(lead);
            return false;
        }
        saved.iter().any(|p| p.pane == caller)
    }

    pub fn report(
        &mut self,
        lead: PaneId,
        caller: PaneId,
        current: &[Participant],
        state: impl Fn(PaneId) -> State,
    ) -> Result<Report, Problem> {
        if !self.permits(lead, caller, current) {
            return Err(Problem::TeamPrivate);
        }
        let members = current
            .iter()
            .enumerate()
            .map(|(i, participant)| Member {
                number: i + 1,
                you: participant.pane == caller,
                role: if i == 0 { Role::Lead } else { Role::Member },
                agent: participant.agent.clone(),
                state: state(participant.pane),
            })
            .collect();
        Ok(Report::TeamStatus { members })
    }
}

/// Limit only these new reads. Over-budget clients never enqueue a GUI
/// event and cannot consume an approval or hook's allowance.
#[derive(Default)]
pub(crate) struct ReadBudget {
    counts: HashMap<PaneId, (Instant, u8)>,
}

impl ReadBudget {
    pub fn allow(&mut self, pane: PaneId, now: Instant) -> bool {
        self.counts
            .retain(|_, (start, _)| now.saturating_duration_since(*start) < Duration::from_secs(1));
        let (_, used) = self.counts.entry(pane).or_insert((now, 0));
        if *used >= 8 {
            return false;
        }
        *used += 1;
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn participant(id: u64) -> Participant {
        Participant {
            pane: PaneId(id),
            process: (id as i32, (13, 9)),
            generation: 2345,
            agent: Some("codex".to_owned()),
        }
    }

    #[test]
    fn sharing_requires_the_exact_live_roster_and_never_survives_replacement() {
        let roster = vec![participant(93), participant(44)];
        let (lead, member) = (roster[0].pane, roster[1].pane);
        let mut gate = Sharing::default();
        assert!(!gate.permits(lead, member, &roster));
        assert!(!gate.confirm(lead, &roster));
        for change in 0..4 {
            let mut changed = roster.clone();
            match change {
                0 => changed[0].process.1.1 += 1,
                1 => changed[1].generation += 1,
                2 => changed.push(participant(61)),
                _ => changed[0].agent = None,
            }
            gate.offer(roster.clone());
            assert!(!gate.confirm(lead, &changed));
            gate.offer(roster.clone());
            assert!(gate.confirm(lead, &roster));
            assert!(gate.permits(lead, member, &roster));
            assert!(!gate.permits(lead, PaneId(23), &roster));
            assert!(!gate.permits(lead, member, &changed));
            assert!(!gate.permits(lead, member, &roster));
        }
        gate.offer(roster.clone());
        assert!(gate.confirm(lead, &roster));
        let report = gate
            .report(lead, member, &roster, |_| State::Working)
            .unwrap()
            .json();
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&report).unwrap(),
            serde_json::json!({
                "operation":"team_status", "version":1, "members":[
                    {"number":1,"you":false,"role":"lead","agent":"codex","state":"working"},
                    {"number":2,"you":true,"role":"member","agent":"codex","state":"working"}
                ]
            })
        );
        gate.revoke(lead);
        assert_eq!(
            gate.report(lead, member, &roster, |_| panic!()),
            Err(Problem::TeamPrivate)
        );
    }

    #[test]
    fn rate_limit_is_per_pane_and_recovers() {
        let mut budget = ReadBudget::default();
        let now = Instant::now();
        for _ in 0..8 {
            assert!(budget.allow(PaneId(1), now));
        }
        assert!(!budget.allow(PaneId(1), now));
        assert!(budget.allow(PaneId(2), now));
        assert!(budget.allow(PaneId(1), now + Duration::from_secs(1)));
    }
}
