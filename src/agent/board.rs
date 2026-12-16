//! Every pane's agent state across all windows, rebuilt from the live
//! windows whenever it's needed: nothing here can go stale.

use std::time::Instant;

use winit::window::WindowId;

use super::status::Status;
use crate::chrome::draw::AwakeIcon;
use crate::pane::PaneId;

#[derive(Clone, Debug, PartialEq)]
pub struct AgentRow {
    pub source: super::inbox::Source,
    pub pane: PaneId,
    pub window: WindowId,
    /// The tab's title (`claude — api`).
    pub title: String,
    /// Taken from the foreground program, even if the tab shows a task or an alias.
    pub provider: Option<super::Provider>,
    /// What the agent says it's doing (the title it set), if anything.
    pub task: Option<String>,
    pub status: Status,
    pub waiting_since: Option<Instant>,
    pub request: Option<super::status::RequestId>,
    /// The open list caches the line breaks for its own width and scale.
    pub lines: Option<std::sync::Arc<crate::chrome::card_text::CardText>>,
    /// Why it waits: asking, finished, or failed.
    pub mark: crate::agent::status::Mark,
    pub ask: Option<String>,
    /// The ask is a permission request: Allow / Deny can be sent to it.
    pub answerable: bool,
    /// What the permission is for: `Bash: cargo test`.
    pub detail: Option<String>,
    /// What "always allow" would cover, when that can be offered.
    pub always: Option<String>,
    /// Yes for an hour can be offered too: there is a whole rule to match.
    pub hour: bool,
    /// A question's options, when one can be picked from the list.
    pub choices: Vec<String>,
    /// Which are ticked, when several can be (and then "Done" is offered).
    pub ticked: Option<Vec<bool>>,
    pub policy: super::status::AnswerPolicy,
    /// What it has used, in a few words: `ctx 42%`.
    pub usage: Option<String>,
    /// Its context window is nearly full.
    pub usage_high: bool,
    /// What it is allowed for now (the grant to end soonest).
    pub granted: Option<crate::agent::grants::Held>,
    /// The team it is on, its lead included.
    pub team: Option<Team>,
}

impl AgentRow {
    /// Snapshot the question and its identity together for the list.
    pub fn from_status(pane: PaneId, window: WindowId, title: String, status: &super::status::PaneStatus, now: Instant) -> Self {
        Self {
            pane, window, title,
            provider: status.agent().and_then(super::Provider::named),
            task: None,
            status: status.status(now),
            waiting_since: status.waiting_since(),
            request: status.request_id(),
            lines: None,
            source: status.source(),
            mark: status.mark(),
            ask: status.ask().map(str::to_string),
            answerable: status.answerable(),
            always: status.always().map(|l| l.label.clone()),
            hour: status.always().is_some_and(|l| l.rule.is_some()),
            choices: status.choices().iter().map(|value| super::hooks::cleaned(value, value.len())).collect(),
            policy: status.answer_policy(),
            ticked: status.ticked().map(<[bool]>::to_vec),
            usage: status.usage().and_then(super::usage::usage_line),
            usage_high: status.usage().and_then(|u| u.context_pct).is_some_and(super::usage::context_is_high),
            detail: status.asking_for().map(str::to_string),
            granted: None,
            team: None,
        }
    }
}

/// A team, as its rows carry it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Team {
    pub lead: PaneId,
    /// The lead's title.
    pub name: String,
    /// How many members the lead has.
    pub size: usize,
    /// The team's colour, as in the strip.
    pub hue: u8,
}

/// One list from each window's rows.
pub fn rebuild(windows: impl IntoIterator<Item = Vec<AgentRow>>) -> Vec<AgentRow> {
    windows.into_iter().flatten().collect()
}

pub fn waiting_count(rows: &[AgentRow]) -> usize {
    rows.iter().filter(|r| needs_answer(r)).count()
}

/// Waiting and still wanting an answer; a finished row waits only to be seen.
pub(super) fn needs_answer(row: &AgentRow) -> bool {
    row.status == Status::Waiting && row.mark != crate::agent::status::Mark::Done
}

pub fn any_working(rows: &[AgentRow]) -> bool {
    rows.iter().any(|r| r.status == Status::Working)
}

/// Waiting rows, longest wait first.
pub fn waiting(rows: &[AgentRow]) -> Vec<&AgentRow> {
    let mut waiting: Vec<&AgentRow> = rows.iter().filter(|r| r.status == Status::Waiting).collect();
    // Stable: equal waits keep window and tab order.
    waiting.sort_by_key(|r| r.waiting_since);
    waiting
}

/// Where Cmd+J goes: the next agent that needs an answer, in longest-wait
/// order, after the one the user is on and wrapping round. From a tab that
/// isn't waiting it goes to the longest waiter.
pub fn next_jump(rows: &[AgentRow], current: Option<PaneId>) -> Option<PaneId> {
    let queue: Vec<&AgentRow> = waiting(rows).into_iter().filter(|r| needs_answer(r)).collect();
    let after = queue.iter().position(|r| Some(r.pane) == current).map_or(0, |i| i + 1);
    queue.get(after % queue.len().max(1)).map(|r| r.pane)
}

/// Whether the machine is kept awake only while agents work, or always.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AwakeMode {
    Auto,
    /// The user clicked the keep-awake button.
    Pinned,
}

/// Whether to hold the machine awake. A waiting or idle agent doesn't
/// count: nothing is running that sleep would interrupt.
pub fn keep_awake_wanted(mode: AwakeMode, any_working: bool) -> bool {
    mode == AwakeMode::Pinned || any_working
}

/// How long the machine is still held awake after agents go quiet: a
/// silent build or test run mustn't let it sleep.
pub const AWAKE_LINGER: std::time::Duration = std::time::Duration::from_secs(120);

/// Whether the hold outlasts the work: `since_working` is how long ago an
/// agent last worked, if one ever did.
pub fn keep_awake_lingers(since_working: Option<std::time::Duration>) -> bool {
    since_working.is_some_and(|d| d < AWAKE_LINGER)
}

/// The keep-awake button's look.
pub fn awake_icon(mode: AwakeMode, any_working: bool) -> AwakeIcon {
    match (mode, any_working) {
        (AwakeMode::Pinned, _) => AwakeIcon::Pinned,
        (AwakeMode::Auto, true) => AwakeIcon::Holding,
        (AwakeMode::Auto, false) => AwakeIcon::Off,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn waiting_and_idle_agents_dont_keep_awake() {
        assert!(!keep_awake_wanted(AwakeMode::Auto, false));
        assert!(keep_awake_wanted(AwakeMode::Auto, true));
        assert!(!any_working(&[row(1, 1, Status::Waiting, 1), row(2, 1, Status::Idle, 0)]));
    }

    #[test]
    fn a_quiet_spell_does_not_let_go_at_once() {
        // An agent running a silent build stops printing: hold on a while.
        assert!(keep_awake_lingers(Some(Duration::from_secs(30))));
        assert!(keep_awake_lingers(Some(AWAKE_LINGER - Duration::from_secs(1))));
        assert!(!keep_awake_lingers(Some(AWAKE_LINGER)));
        assert!(!keep_awake_lingers(None), "nothing has worked yet");
    }

    #[test]
    fn pinned_keeps_awake_without_agents() {
        assert!(keep_awake_wanted(AwakeMode::Pinned, false));
    }

    #[test]
    fn awake_icon_states() {
        assert_eq!(awake_icon(AwakeMode::Auto, false), AwakeIcon::Off);
        assert_eq!(awake_icon(AwakeMode::Auto, true), AwakeIcon::Holding);
        assert_eq!(awake_icon(AwakeMode::Pinned, false), AwakeIcon::Pinned);
        assert_eq!(awake_icon(AwakeMode::Pinned, true), AwakeIcon::Pinned);
    }
    use std::time::Duration;

    fn wid(n: u64) -> WindowId {
        WindowId::from(n)
    }

    /// A row; a waiting one has waited `mins` minutes.
    fn row(pane: u64, window: u64, status: Status, mins: u64) -> AgentRow {
        AgentRow {
            pane: PaneId(pane),
            window: wid(window),
            title: format!("claude — p{pane}"),
            task: None,
            status,
            provider: None,
            request: None,
            lines: None,
            source: Default::default(),
            waiting_since: (status == Status::Waiting).then(|| Instant::now() - Duration::from_secs(mins * 60)),
            ask: None,
            answerable: false,
            detail: None,
            always: None,
            hour: false,
            choices: Vec::new(),
            policy: Default::default(), ticked: None,
            mark: Default::default(),
            usage: None,
            usage_high: false,
            granted: None,
            team: None,
        }
    }

    #[test]
    fn board_is_rebuilt_from_live_windows() {
        let w1 = vec![row(1, 1, Status::Waiting, 1), row(2, 1, Status::Waiting, 2)];
        let w2 = vec![row(3, 2, Status::Working, 0)];
        let rows = rebuild([w1.clone(), w2.clone()]);
        assert_eq!(rows.iter().map(|r| r.pane.0).collect::<Vec<_>>(), [1, 2, 3]);
        assert_eq!(waiting_count(&rows), 2);
        assert!(any_working(&rows));
        // Pane 2 closed: the next rebuild has no trace of it.
        let rows = rebuild([w1[..1].to_vec(), w2]);
        assert!(rows.iter().all(|r| r.pane != PaneId(2)));
        assert_eq!(waiting_count(&rows), 1);
    }

    #[test]
    fn jump_goes_to_longest_waiting() {
        let rows = [row(1, 1, Status::Working, 0), row(3, 1, Status::Waiting, 2), row(2, 1, Status::Waiting, 6)];
        assert_eq!(next_jump(&rows, None), Some(PaneId(2)));
    }

    #[test]
    fn jump_skips_the_pane_you_are_on() {
        let rows = [row(2, 1, Status::Waiting, 6), row(3, 1, Status::Waiting, 2)];
        assert_eq!(next_jump(&rows, Some(PaneId(2))), Some(PaneId(3)));
        assert_eq!(next_jump(&rows[..1], Some(PaneId(2))), Some(PaneId(2)));
    }

    #[test]
    fn jump_with_nothing_waiting_is_none() {
        assert_eq!(next_jump(&[row(1, 1, Status::Working, 0), row(2, 1, Status::Idle, 0)], None), None);
        assert!(!any_working(&[row(2, 1, Status::Idle, 0)]));
    }

    #[test]
    fn jump_target_routes_across_windows() {
        let rows = [row(1, 1, Status::Idle, 0), row(5, 2, Status::Waiting, 3)];
        let target = next_jump(&rows, Some(PaneId(1))).unwrap();
        assert_eq!(rows.iter().find(|r| r.pane == target).unwrap().window, wid(2));
    }

    #[test]
    fn jump_steps_through_every_waiter_and_wraps() {
        let rows = [row(1, 1, Status::Waiting, 9), row(2, 1, Status::Waiting, 6), row(3, 1, Status::Waiting, 2)];
        assert_eq!(next_jump(&rows, Some(PaneId(1))), Some(PaneId(2)));
        assert_eq!(next_jump(&rows, Some(PaneId(2))), Some(PaneId(3)));
        assert_eq!(next_jump(&rows, Some(PaneId(3))), Some(PaneId(1)));
        let mut at = None;
        let seen: Vec<u64> = (0..3).map(|_| { at = next_jump(&rows, at); at.unwrap().0 }).collect();
        assert_eq!(seen, [1, 2, 3]);
        assert_eq!(next_jump(&rows, Some(PaneId(9))), Some(PaneId(1)));
    }

    #[test]
    fn finished_rows_are_not_counted_or_jumped_to() {
        let mut done = row(1, 1, Status::Waiting, 9);
        done.mark = crate::agent::status::Mark::Done;
        let rows = [done, row(2, 1, Status::Waiting, 2)];
        assert_eq!(waiting_count(&rows), 1);
        assert_eq!(next_jump(&rows, None), Some(PaneId(2)));
        assert_eq!(waiting_count(&rows[..1]), 0);
        assert_eq!(next_jump(&rows[..1], None), None);
    }
}
