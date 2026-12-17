//! What a pane's agent is doing: the spec's `Shell | Working | Waiting |
//! Idle`. Pure: the window feeds it events and the time.
//!
//! The thresholds are guesses to tune against real agents (the spec asks
//! for named constants, not config).

use std::time::{Duration, Instant};

use super::hooks::HookSignal;

/// An agent that produced output this recently is working.
pub const WORKING_WINDOW: Duration = Duration::from_millis(1500);
/// Output after a waiting signal clears it only past this many bytes: a
/// prompt redraw is smaller.
pub const SUBSTANTIAL_OUTPUT: u64 = 8 * 1024;
/// Output this soon after a resize is the program repainting, not news.
pub const RESIZE_QUIET: Duration = Duration::from_millis(1000);

/// Output this soon after a waiting signal belongs to it (the dialog an
/// agent draws around its bell, read in the same batch), not to new work.
pub const SIGNAL_QUIET: Duration = Duration::from_millis(1000);
/// `SUBSTANTIAL_OUTPUT` must arrive within this long to count: a waiting
/// agent's slow animation adds up to any amount, given time.
/// A hooked turn with no hook report and no output for this long isn't
/// working any more, whatever was last reported.
pub const HOOK_QUIET: Duration = Duration::from_secs(120);
/// Give quiet Codex tools time to finish, but recover if a server no
/// longer reports turn completion. Unlike a plain hook the relay stays bound.
const CODEX_QUIET: Duration = Duration::from_secs(600);
pub const BURST_WINDOW: Duration = Duration::from_millis(1000);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    Shell,
    Working,
    Waiting,
    Idle,
}

/// Why a pane is waiting, as it is coloured: asking something, done with
/// its turn, or stopped by an error.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Mark {
    #[default]
    Asking,
    Done,
    Failed,
}

/// Identifies a single question even if the next one repeats it verbatim.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RequestId {
    serial: u64,
    question: usize,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum AnswerPolicy {
    #[default]
    Standard,
    ChoicesOnly,
    ReviewInTab,
}

/// A permission request whose hook is waiting for the answer.
struct Offer {
    serial: u64,
    review_in_tab: bool,
    // Keep the command and the reply together even if another hook
    // reports a new tool before this request has been answered.
    tool: Option<String>,
    /// What a lasting yes would cover.
    always: Option<super::hooks::Lasting>,
    /// The questions being answered, when it is that and not a yes or no.
    asking: Option<Asking>,
    /// The way back to the hook. Dropped with the wait, which tells the
    /// hook to leave the decision in the terminal.
    reply: Option<crate::events::Reply>,
}

impl Offer {
    fn new(always: Option<super::hooks::Lasting>, asking: Option<Asking>) -> Self {
        use std::sync::atomic::{AtomicU64, Ordering};
        static NEXT: AtomicU64 = AtomicU64::new(1);
        Self { serial: NEXT.fetch_add(1, Ordering::Relaxed), review_in_tab: false, tool: None, always, asking, reply: None }
    }
}

/// Questions from the agent, answered one at a time.
struct Asking {
    questions: Vec<super::hooks::Question>,
    /// The answers so far: the question being asked is the next one.
    answers: Vec<String>,
    /// What is ticked, for a question where several options can be.
    ticked: Vec<bool>,
    /// Only the list can answer it (`ridge ask`).
    kept: bool,
}

impl Asking {
    fn current(&self) -> Option<&super::hooks::Question> {
        self.questions.get(self.answers.len())
    }

    /// The question being asked, counted when there are several.
    fn label(&self) -> String {
        let text = self.current().map_or("", |q| q.text.as_str());
        match self.questions.len() {
            0 | 1 => text.to_string(),
            n => format!("{} of {n}: {text}", self.answers.len() + 1),
        }
    }
}

struct Wait {
    since: Instant,
    ask: String,
    /// A yes-or-no permission request (from the agent's hooks).
    permission: bool,
    /// The turn may finish long after the original wait began.
    finished_at: Option<Instant>,
    /// Nothing is asked: an error stopped the agent.
    failed: bool,
    /// The agent's hook is waiting for the answer; inside, what a lasting
    /// yes would cover.
    offer: Option<Offer>,
    /// The current burst of output: when it began and its size.
    burst_start: Instant,
    burst_bytes: u64,
}

/// The foreground command name alone says nothing about the relay.
/// A verified server may be ready before the user picks a conversation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CodexLink {
    Checking(Instant),
    Ready,
    Connected,
    Standalone,
}

impl CodexLink {
    pub fn label(self) -> &'static str {
        match self {
            Self::Checking(_) => "Codex · Connecting",
            Self::Ready | Self::Connected => "Codex · Connected",
            Self::Standalone => "Codex · Standalone",
        }
    }

    pub fn tip(self) -> &'static str {
        match self {
            Self::Standalone => "Codex · Standalone\nNo Ridge approvals. Start with ridge codex to connect.",
            Self::Checking(_) => "Codex · Checking connection…",
            Self::Ready | Self::Connected => "Codex · Connected to Needs You",
        }
    }
}

#[derive(Default)]
pub struct PaneStatus {
    latest: Option<std::sync::Arc<super::inbox::Update>>,
    // Separate from permission offers. Never interpreted as an answer.
    followup: Option<crate::events::Reply>,
    agent: Option<String>,
    codex_link: Option<CodexLink>,
    wait: Option<Wait>,
    last_output: Option<Instant>,
    /// The last `total_bytes` seen, to turn totals into amounts.
    bytes_seen: u64,
    last_resize: Option<Instant>,
    /// The agent reports by hook: its word replaces guessing from output.
    hooked: bool,
    program: super::program_status::Records,
    /// Hooked: a turn is in progress.
    turn_active: bool,
    /// The agent's id for its conversation, from its hooks.
    session: Option<String>,
    /// Never restore an old sharing grant, even if the same conversation
    /// is reopened in the same process between status reads.
    session_generation: u64,
    /// Also available on a first question or status line, before a turn.
    claude_context: super::hooks::HookContext,
    session_cwd: Option<String>,
    session_title: Option<String>,
    usage: Option<(Instant, super::usage::Usage)>,
    /// The tool the agent last said it was about to use.
    last_tool: Option<String>,
    /// Hooked: the last hook report or output.
    last_alive: Option<Instant>,
}

impl PaneStatus {
    pub fn source(&self) -> super::inbox::Source {
        super::inbox::Source {
            session: self.session.clone(), update: self.latest.clone(),
            can_reply: self.codex_connected() && self.finished() && self.followup.is_some() && !self.turn_active,
        }
    }

    pub fn take_followup(&mut self, update: u64) -> Option<crate::events::Reply> {
        if !self.source().can_reply || self.latest.as_ref()?.id != update { return None; }
        self.followup.take()
    }

    #[cfg(unix)]
    pub(super) fn offer_followup(&mut self, reply: Option<crate::events::Reply>) {
        self.followup = reply;
    }

    fn incident(&mut self, message: &str) {
        let info = super::inbox::Summary { text: super::hooks::cleaned(message, 400), ..Default::default() };
        self.latest = Some(super::inbox::Update::new(info, true));
        self.followup = None;
    }

    pub fn set_agent(&mut self, agent: Option<String>) {
        if self.agent.is_none() && agent.is_some() && self.failed() {
            // It was only out of sight: nothing failed.
            self.wait = None;
        }
        if self.agent.is_some() && self.agent != agent {
            self.latest = None;
            self.followup = None;
            // The agent exited: what it was waiting for is gone too.
            self.wait = None;
            if agent.is_none() && self.hooked && self.turn_active {
                // In the middle of a turn, without a word: it died.
                self.incident("Exited mid-turn");
                let now = Instant::now();
                self.wait = Some(Wait {
                    since: now,
                    ask: "Exited mid-turn".to_string(),
                    permission: false,
                    finished_at: None,
                    failed: true,
                    offer: None,
                    burst_start: now,
                    burst_bytes: 0,
                });
            }
            self.hooked = false;
            self.program.reset();
            self.turn_active = false;
            self.session = None;
            self.claude_context = Default::default();
            self.usage = None;
            self.session_cwd = None;
            self.session_title = None;
            self.last_tool = None;
            self.last_output = None;
        }
        if self.agent != agent {
            self.session_generation += 1;
            self.codex_link = (agent.as_deref() == Some("codex"))
                .then(|| CodexLink::Checking(Instant::now() + Duration::from_secs(3)));
        }
        self.agent = agent;
    }

    pub fn codex_link(&self) -> Option<CodexLink> {
        self.codex_link
    }

    pub fn codex_check_due(&self) -> Option<Instant> {
        match self.codex_link {
            Some(CodexLink::Checking(due)) => Some(due),
            _ => None,
        }
    }

    pub fn finish_codex_check(&mut self, now: Instant) -> bool {
        if self.codex_check_due().is_some_and(|due| due <= now) {
            self.codex_link = Some(CodexLink::Standalone);
            return true;
        }
        false
    }

    #[cfg(unix)]
    pub(super) fn codex_ready(&mut self, ready: bool) {
        if self.agent.as_deref() == Some("codex") && !self.codex_connected() {
            self.codex_link = Some(if ready { CodexLink::Ready } else { CodexLink::Standalone });
        }
    }

    pub fn codex_connected(&self) -> bool {
        self.codex_link == Some(CodexLink::Connected)
    }

    #[cfg(unix)]
    pub(super) fn begin_codex(&mut self, now: Instant, id: String, cwd: Option<String>) {
        self.set_agent(Some("codex".into()));
        self.on_hook(now, HookSignal::Ended);
        self.on_hook(now, HookSignal::Working);
        self.turn_active = false;
        self.set_session(id);
        self.codex_link = Some(CodexLink::Connected);
        self.session_cwd = cwd.filter(|s| std::path::Path::new(s).is_absolute());
    }

    #[cfg(unix)]
    pub(super) fn set_session_title(&mut self, title: Option<String>) {
        self.session_title = title;
    }

    pub fn session_title(&self) -> Option<&str> {
        self.session_title.as_deref()
    }

    pub fn session_cwd(&self) -> Option<&str> {
        self.session_cwd.as_deref()
    }

    pub fn agent(&self) -> Option<&str> {
        self.agent.as_deref()
    }

    /// Output arrived; `total_bytes` is [`crate::pane::Pane::output_bytes`].
    pub fn on_output(&mut self, now: Instant, total_bytes: u64) {
        let new = total_bytes.saturating_sub(self.bytes_seen);
        self.bytes_seen = total_bytes;
        if new == 0 {
            return;
        }
        if self.program.active() { return; }
        if self.last_resize.is_some_and(|r| now.saturating_duration_since(r) < RESIZE_QUIET) {
            // A repaint for the new size: neither work nor an answer.
            return;
        }
        if self.hooked {
            // Not a status signal, but proof the agent is still there:
            // unless it had already gone quiet, which only a hook undoes.
            if self.codex_connected() || self.last_alive.is_some_and(|t| now.saturating_duration_since(t) < HOOK_QUIET) {
                self.last_alive = Some(now);
            }
            return;
        }
        self.last_output = Some(now);
        let Some(wait) = self.wait.as_mut() else { return };
        if now.saturating_duration_since(wait.since) < SIGNAL_QUIET {
            return;
        }
        if now.saturating_duration_since(wait.burst_start) >= BURST_WINDOW {
            wait.burst_start = now;
            wait.burst_bytes = 0;
        }
        wait.burst_bytes += new;
        if wait.burst_bytes > SUBSTANTIAL_OUTPUT {
            self.wait = None;
        }
    }

    /// A notification: true when it starts a new wait.
    pub fn on_notify(&mut self, now: Instant, text: String) -> bool {
        match self.wait.as_mut() {
            Some(wait) => {
                // A new notification must never retain an older reply.
                wait.offer = None;
                wait.ask = text;
                wait.permission = false;
                wait.finished_at = None;
                wait.failed = false;
                false
            },
            None => {
                self.wait = Some(Wait { since: now, ask: text, permission: false, finished_at: None, failed: false, offer: None, burst_start: now, burst_bytes: 0 });
                true
            },
        }
    }

    /// The terminal may describe a wait, but only a structured request
    /// can create an offer. Never let an OSC withdraw an existing reply.
    pub fn on_terminal_notice(&mut self, now: Instant, text: String) -> bool {
        if self.hooked || self.program.active() { return false; }
        self.on_notify(now, text)
    }

    pub fn on_program(&mut self, now: Instant, report: super::program_status::Report) -> bool {
        use super::program_status::State;
        if self.hooked { return false; }
        let Some(agent) = self.agent.as_deref() else { return false };
        let Some(state) = self.program.update(agent, report) else { return false };
        self.last_output = None;
        self.turn_active = state == State::Working;
        match state {
            State::Working | State::Idle | State::Clear => {
                self.wait = None;
                false
            }
            State::Blocked(reason) => self.on_notify(now, reason.into()),
            State::Done => {
                let finished = self.finished_at().unwrap_or(now);
                let started = self.on_notify(now, super::hooks::FINISHED.into());
                if let Some(wait) = self.wait.as_mut() { wait.finished_at = Some(finished); }
                started
            }
            State::Error => {
                let started = self.on_notify(now, "Check the error in the tab".into());
                if let Some(wait) = self.wait.as_mut() { wait.failed = true; }
                started
            }
        }
    }

    /// BEL: counts only while an agent runs. True when it starts a new wait.
    pub fn on_bell(&mut self, now: Instant) -> bool {
        if self.agent.is_none() || self.wait.is_some() || self.hooked || self.program.active() {
            return false;
        }
        self.on_notify(now, "Needs you".to_string())
    }

    /// A hook report from the agent session `session`. Reports from any
    /// session but the one that first reported for this pane are dropped.
    pub fn on_hook_from(&mut self, now: Instant, session: Option<&str>, signal: HookSignal) -> bool {
        // A script's `ridge status clear` must not detach the Codex relay.
        if self.codex_connected() { return false; }
        if let (true, Some(mine), Some(theirs)) = (self.hooked, self.session.as_deref(), session)
            && mine != theirs {
                return false;
            }
        let started = self.on_hook(now, signal);
        // (`Ended` has just cleared it.)
        if let (true, Some(id)) = (self.hooked, session) && self.session() != Some(id) {
            self.set_session(id.to_string());
        }
        started
    }

    /// The wait is no longer the permission request a hook is waiting on.
    fn withdraw_offer(&mut self) {
        if let Some(wait) = self.wait.as_mut() {
            wait.offer = None;
        }
    }

    /// The user sent Escape or Ctrl+C: a hooked agent's turn is over (it
    /// reports no stop when interrupted).
    pub fn on_interrupt(&mut self) {
        self.turn_active = false;
    }

    /// A report from the agent's own hooks: true when it starts a new
    /// wait. From the first report on, output and bells stop counting.
    pub fn on_hook(&mut self, now: Instant, signal: HookSignal) -> bool {
        self.program.reset();
        self.hooked = true;
        self.last_alive = Some(now);
        self.followup = None;
        match signal {
            HookSignal::Working => {
                self.turn_active = true;
                self.wait = None;
                false
            },
            // The hook still owns the answer. A notification about that
            // question must not disconnect it or reset a partial selection.
            HookSignal::Notice(_) | HookSignal::IdleReminder(_) if self.asking().is_some() => false,
            HookSignal::Notice(message) | HookSignal::Waiting(message) => {
                let started = self.on_notify(now, message);
                self.withdraw_offer();
                started
            },
            HookSignal::Permission(message) => {
                // A reminder cannot relabel a pending, actionable offer.
                if self.request_id().is_some() { return false; }
                // Claude's notice that its question picker is up: the
                // question already says it better.
                if self.wait.is_some() && self.last_tool.as_deref().is_some_and(|t| t.starts_with("AskUserQuestion")) {
                    return false;
                }
                let started = self.on_notify(now, message);
                if let Some(wait) = self.wait.as_mut() {
                    wait.permission = true;
                }
                started
            },
            HookSignal::IdleReminder(message) => {
                self.turn_active = false;
                self.withdraw_offer();
                // A reminder about a finished turn: finished still.
                let (finished_at, failed) = (self.finished_at(), self.failed());
                let started = self.on_notify(now, message);
                if let Some(wait) = self.wait.as_mut() {
                    (wait.finished_at, wait.failed) = (finished_at, failed);
                }
                started
            },
            HookSignal::Failed(reason) => {
                self.incident(&reason);
                self.turn_active = false;
                self.withdraw_offer();
                let started = self.on_notify(now, reason);
                if let Some(wait) = self.wait.as_mut() {
                    wait.failed = true;
                }
                started
            },
            HookSignal::Summary(info) => {
                let started = self.on_hook(now, HookSignal::Finished);
                self.latest = Some(super::inbox::Update::new(info, false));
                started
            },
            HookSignal::Finished => {
                self.latest = None;
                self.turn_active = false;
                self.withdraw_offer();
                // Duplicate stop reports belong to the same completion.
                let finished_at = self.finished_at().unwrap_or(now);
                let started = self.on_notify(now, super::hooks::FINISHED.to_string());
                if let Some(wait) = self.wait.as_mut() {
                    wait.finished_at = Some(finished_at);
                }
                started
            },
            HookSignal::Ended => {
                self.session_generation += 1;
                self.latest = None;
                if self.codex_connected() {
                    self.codex_link = Some(CodexLink::Standalone);
                }
                self.session = None;
                self.claude_context = Default::default();
                self.session_cwd = None;
                self.session_title = None;
                self.usage = None;
                self.last_tool = None;
                self.hooked = false;
                self.turn_active = false;
                self.wait = None;
                self.last_output = None;
                false
            },
        }
    }

    /// Keep restore metadata independent of who owns a pending request.
    /// A status line must never take over another conversation's reply.
    pub fn observe_claude(&mut self, context: &super::hooks::HookContext) {
        if self.agent() != Some("claude") || context.id.is_none() { return; }
        if self.session.is_some() && self.session != context.id { return; }
        if self.session.is_none() && self.claude_context.id != context.id {
            self.session_generation += 1;
        }
        if self.claude_context.id != context.id || context.permission_mode.is_some() {
            self.claude_context = context.clone();
        }
    }

    pub fn restore_session(&self) -> (Option<&str>, Option<&str>) {
        if self.agent() == Some("claude") && (self.session.is_none() || self.session == self.claude_context.id) {
            return (self.claude_context.id.as_deref(), self.claude_context.permission_mode);
        }
        (self.session(), None)
    }

    /// The agent's hooks named the conversation they report for.
    pub fn set_session(&mut self, id: String) {
        if self.restore_session().0 != Some(id.as_str()) {
            self.session_generation += 1;
        }
        self.session = Some(id);
    }

    pub(crate) fn session_generation(&self) -> u64 {
        self.session_generation
    }

    /// The agent's id for its conversation, if its hooks have said.
    pub fn session(&self) -> Option<&str> {
        self.session.as_deref()
    }

    /// The command belongs to this reply, never to a preceding activity preview.
    pub fn on_claude_permission(&mut self, now: Instant, message: String, detail: Option<String>, always: Option<super::hooks::Lasting>) -> bool {
        if let Some(detail) = detail {
            self.set_tool(detail);
            return self.on_permission_request(now, message, always);
        }
        self.set_tool("Review the full request in the Claude tab.".into());
        let started = self.on_permission_request(now, message, None);
        self.require_tab_review();
        started
    }

    /// The agent is asking permission and its hook is waiting for the
    /// answer: `always` is what a lasting yes would cover, if anything.
    /// True when it starts a new wait.
    pub fn on_permission_request(&mut self, now: Instant, message: String, always: Option<super::hooks::Lasting>) -> bool {
        self.program.reset();
        self.hooked = true;
        self.last_alive = Some(now);
        let started = self.on_notify(now, message);
        if let Some(wait) = self.wait.as_mut() {
            wait.permission = true;
            let mut offer = Offer::new(always, None);
            offer.tool = self.last_tool.clone();
            wait.offer = Some(offer);
        }
        started
    }

    /// The agent asks questions its hook is waiting to have answered.
    /// True when it starts a new wait.
    pub fn on_question(&mut self, now: Instant, questions: Vec<super::hooks::Question>) -> bool {
        self.program.reset();
        self.hooked = true;
        self.last_alive = Some(now);
        self.wait = None;
        let asking = Asking { ticked: vec![false; questions.first().map_or(0, |q| q.options.len())], questions, answers: Vec::new(), kept: false };
        let started = self.on_notify(now, asking.label());
        if let Some(wait) = self.wait.as_mut() {
            wait.permission = false;
            wait.offer = Some(Offer::new(None, Some(asking)));
        }
        started
    }

    pub fn request_id(&self) -> Option<RequestId> {
        let offer = self.wait.as_ref()?.offer.as_ref()?;
        Some(RequestId { serial: offer.serial, question: offer.asking.as_ref().map_or(0, |a| a.answers.len()) })
    }

    pub(super) fn require_tab_review(&mut self) {
        if let Some(offer) = self.wait.as_mut().and_then(|w| w.offer.as_mut()) {
            offer.review_in_tab = true;
        }
    }

    pub fn answer_policy(&self) -> AnswerPolicy {
        if self.wait.as_ref().and_then(|w| w.offer.as_ref()).is_some_and(|o| o.review_in_tab) {
            AnswerPolicy::ReviewInTab
        } else if self.asking().and_then(Asking::current).is_some_and(|q| q.choices_only) {
            AnswerPolicy::ChoicesOnly
        } else {
            AnswerPolicy::Standard
        }
    }

    fn asking(&self) -> Option<&Asking> {
        self.wait.as_ref()?.offer.as_ref()?.asking.as_ref()
    }

    /// The options of the question being asked, if the list can answer it.
    pub fn choices(&self) -> &[String] {
        self.asking().and_then(Asking::current).map_or(&[], |q| &q.options)
    }

    /// Which options are ticked, when several can be.
    pub fn ticked(&self) -> Option<&[bool]> {
        let asking = self.asking()?;
        asking.current().filter(|q| q.multi).map(|_| asking.ticked.as_slice())
    }

    /// Pick (or tick) an option of the question being asked, or say the
    /// ticked ones are the answer. Returns every answer, in order, once
    /// the last question has one.
    pub fn pick(&mut self, answer: super::hooks::Answer) -> Option<Vec<String>> {
        use super::hooks::Answer;
        let wait = self.wait.as_mut()?;
        let asking = wait.offer.as_mut()?.asking.as_mut()?;
        let question = asking.current()?.clone();
        let answered = match answer {
            Answer::Choice(n) if question.multi => {
                let tick = asking.ticked.get_mut(usize::from(n))?;
                *tick = !*tick;
                return None;
            },
            Answer::Choice(n) => question.options.get(usize::from(n))?.clone(),
            Answer::Done if question.multi => {
                let ticked: Vec<&str> = question.options.iter().zip(&asking.ticked).filter(|(_, t)| **t).map(|(o, _)| o.as_str()).collect();
                if ticked.is_empty() {
                    return None;
                }
                ticked.join(", ")
            },
            _ => return None,
        };
        asking.answers.push(answered);
        match asking.current() {
            Some(next) => {
                asking.ticked = vec![false; next.options.len()];
                wait.ask = asking.label();
                None
            },
            None => Some(asking.answers.clone()),
        }
    }

    /// The question can only be answered from the list (`ridge ask`).
    pub fn keep_question(&mut self) {
        if let Some(asking) = self.wait.as_mut().and_then(|w| w.offer.as_mut()).and_then(|o| o.asking.as_mut()) {
            asking.kept = true;
        }
    }

    pub fn question_is_kept(&self) -> bool {
        self.asking().is_some_and(|a| a.kept)
    }

    /// A kept question got its answer: the wait is over, and nothing
    /// else about the tab changes.
    pub fn question_answered(&mut self) {
        self.wait = None;
        if self.agent.is_none() && !self.turn_active {
            // It was only ever a question: a plain tab again.
            self.hooked = false;
        }
    }

    /// Answer the question being asked with `text`, typed by the user
    /// (with whatever is ticked, where several can be). Returns every
    /// answer, in order, once the last question has one.
    pub fn pick_text(&mut self, text: &str) -> Option<Vec<String>> {
        if self.answer_policy() == AnswerPolicy::ChoicesOnly { return None; }
        let typed = super::hooks::cleaned(text.trim(), super::hooks::QUESTION_MAX);
        if typed.is_empty() {
            return None;
        }
        let wait = self.wait.as_mut()?;
        let asking = wait.offer.as_mut()?.asking.as_mut()?;
        let question = asking.current()?.clone();
        let mut parts: Vec<&str> = Vec::new();
        if question.multi {
            parts.extend(question.options.iter().zip(&asking.ticked).filter(|(_, t)| **t).map(|(o, _)| o.as_str()));
        }
        parts.push(&typed);
        asking.answers.push(parts.join(", "));
        match asking.current() {
            Some(next) => {
                asking.ticked = vec![false; next.options.len()];
                wait.ask = asking.label();
                None
            },
            None => Some(asking.answers.clone()),
        }
    }

    /// Let a question go to the agent's own picker in the terminal (its
    /// hook stops waiting). The wait goes on.
    pub fn release_question(&mut self) {
        if !self.codex_connected() && self.asking().is_some_and(|a| !a.kept) {
            self.withdraw_offer();
        }
    }

    /// The way back to the hook waiting on this request.
    pub fn attach_reply(&mut self, reply: crate::events::Reply) {
        if let Some(offer) = self.wait.as_mut().and_then(|w| w.offer.as_mut()) {
            offer.reply = Some(reply);
        }
    }

    /// Take the way back, to give the answer.
    pub fn take_reply(&mut self) -> Option<crate::events::Reply> {
        self.wait.as_mut()?.offer.as_mut()?.reply.take()
    }

    /// What "always allow" would cover for the request being answered.
    pub fn always(&self) -> Option<&super::hooks::Lasting> {
        self.wait.as_ref()?.offer.as_ref()?.always.as_ref()
    }

    /// What the agent last said it has used.
    pub fn set_usage(&mut self, usage: super::usage::Usage) {
        if self.agent.is_some() {
            self.usage = Some((Instant::now(), usage));
        }
    }

    pub fn usage(&self) -> Option<&super::usage::Usage> {
        self.usage.as_ref().map(|(_, usage)| usage)
    }

    pub fn claude_usage(&self) -> Option<(Instant, &super::usage::Usage)> {
        if self.agent() != Some("claude") { return None; }
        self.usage.as_ref().map(|(when, usage)| (*when, usage))
    }

    /// The agent's hooks said which tool it is about to use.
    pub fn set_tool(&mut self, tool: String) {
        self.last_tool = Some(tool);
    }

    /// What a permission request is for, if the hooks said.
    pub fn asking_for(&self) -> Option<&str> {
        let wait = self.wait.as_ref().filter(|w| w.permission)?;
        match &wait.offer {
            Some(offer) => offer.tool.as_deref(),
            None => self.last_tool.as_deref(),
        }
    }

    /// The wait is a yes-or-no permission request that can be answered
    /// from outside the pane.
    pub fn answerable(&self) -> bool {
        self.wait.as_ref().is_some_and(|w| w.offer.as_ref().is_some_and(|o| o.asking.is_none()))
    }

    /// The user typed into this pane.
    pub fn on_key(&mut self) {
        self.followup = None;
        self.wait = None;
    }

    /// The program was told its tab gained or lost focus.
    pub fn on_focus_report(&mut self, now: Instant) {
        // It repaints, as for a new size.
        self.last_resize = Some(now);
    }

    pub fn on_resize(&mut self, now: Instant) {
        self.last_resize = Some(now);
    }

    pub fn status(&self, now: Instant) -> Status {
        if self.wait.is_some() {
            return Status::Waiting;
        }
        if self.program.active() {
            return if self.turn_active { Status::Working } else { Status::Idle };
        }
        if self.hooked {
            // (A plain tab told to show a status has no agent to idle.)
            let timeout = if self.codex_connected() { CODEX_QUIET } else { HOOK_QUIET };
            let alive = self.last_alive.is_some_and(|t| now.saturating_duration_since(t) < timeout);
            return match (self.turn_active && alive, self.agent.is_some()) {
                (true, _) => Status::Working,
                (false, true) => Status::Idle,
                (false, false) => Status::Shell,
            };
        }
        if self.agent.is_none() {
            return Status::Shell;
        }
        match self.last_output {
            Some(t) if now.saturating_duration_since(t) < WORKING_WINDOW => Status::Working,
            _ => Status::Idle,
        }
    }

    pub fn waiting_since(&self) -> Option<Instant> {
        self.wait.as_ref().map(|w| w.since)
    }

    /// How the wait is coloured.
    pub fn mark(&self) -> Mark {
        if self.failed() {
            Mark::Failed
        } else if self.finished() {
            Mark::Done
        } else {
            Mark::Asking
        }
    }

    /// Stopped by an error, not by finishing or asking.
    pub fn failed(&self) -> bool {
        self.wait.as_ref().is_some_and(|w| w.failed)
    }

    /// Waiting only because the agent has finished its turn.
    pub fn finished(&self) -> bool {
        self.finished_at().is_some()
    }

    pub(crate) fn finished_at(&self) -> Option<Instant> {
        self.wait.as_ref()?.finished_at
    }

    pub fn ask(&self) -> Option<&str> {
        self.wait.as_ref().map(|w| w.ask.as_str())
    }

    /// When `status` will change by itself (Working turning Idle).
    pub fn next_change(&self, now: Instant) -> Option<Instant> {
        if self.status(now) != Status::Working {
            return None;
        }
        if self.hooked {
            let timeout = if self.codex_connected() { CODEX_QUIET } else { HOOK_QUIET };
            return self.last_alive.map(|t| t + timeout);
        }
        self.last_output.map(|t| t + WORKING_WINDOW)
    }
}

/// Whether a pane turning `Waiting` deserves a system notification: only
/// when the user can't see it (window unfocused, or its tab not active).
pub fn should_notify(window_focused: bool, tab_active: bool) -> bool {
    !(window_focused && tab_active)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn t0() -> Instant {
        Instant::now()
    }
    fn ms(n: u64) -> Duration {
        Duration::from_millis(n)
    }
    fn agent() -> PaneStatus {
        let mut s = PaneStatus::default();
        s.set_agent(Some("claude".into()));
        s
    }

    #[test]
    fn notify_only_when_not_visible() {
        assert!(should_notify(false, true));
        assert!(should_notify(true, false));
        assert!(!should_notify(true, true));
    }

    #[test]
    fn a_program_name_and_script_status_do_not_establish_a_codex_connection() {
        let mut s = PaneStatus::default();
        s.set_agent(Some("codex".into()));
        s.on_hook_from(t0(), Some("other"), HookSignal::Working);
        assert!(!s.codex_connected());
    }

    #[cfg(unix)]
    #[test]
    fn standalone_warning_tracks_the_relay_even_when_the_shell_bypasses_the_launcher() {
        let mut s = PaneStatus::default();
        s.set_agent(Some("codex".into()));
        let due = s.codex_check_due().unwrap();
        assert!(!s.finish_codex_check(due - ms(1)));
        s.set_agent(Some("codex".into()));
        assert!(s.finish_codex_check(due));
        assert!(!s.finish_codex_check(due));
        assert_eq!(s.codex_link(), Some(CodexLink::Standalone));
        assert!(s.codex_link().unwrap().tip().contains("ridge codex"));
        s.codex_ready(true);
        assert_eq!(s.codex_link(), Some(CodexLink::Ready));
        assert!(!s.codex_connected());
        s.begin_codex(due, "thread".into(), None);
        assert!(s.codex_connected());
        s.codex_ready(false);
        assert!(s.codex_connected());
        s.on_hook(due, HookSignal::Ended);
        assert_eq!(s.codex_link(), Some(CodexLink::Standalone));
        s.set_agent(None);
        assert_eq!(s.codex_link(), None);
        s.set_agent(Some("claude".into()));
        assert_eq!(s.codex_link(), None);
    }

    #[test]
    fn no_agent_is_shell() {
        assert_eq!(PaneStatus::default().status(t0()), Status::Shell);
    }

    #[test]
    fn agent_output_is_working_then_idle() {
        let (mut s, t) = (agent(), t0());
        s.on_output(t, 100);
        assert_eq!(s.status(t + ms(1000)), Status::Working);
        assert_eq!(s.next_change(t + ms(1000)), Some(t + WORKING_WINDOW));
        assert_eq!(s.status(t + ms(1600)), Status::Idle);
        assert_eq!(s.next_change(t + ms(1600)), None);
    }

    #[test]
    fn bell_without_agent_is_ignored() {
        let mut s = PaneStatus::default();
        assert!(!s.on_bell(t0()));
        assert_eq!(s.status(t0()), Status::Shell);
    }

    #[test]
    fn bell_with_agent_waits_and_asks_needs_you() {
        let mut s = agent();
        assert!(s.on_bell(t0()));
        assert_eq!(s.status(t0()), Status::Waiting);
        assert_eq!(s.ask(), Some("Needs you"));
    }

    #[test]
    fn notify_without_agent_waits() {
        let mut s = PaneStatus::default();
        assert!(s.on_notify(t0(), "Finished".into()));
        assert_eq!(s.status(t0()), Status::Waiting);
    }

    #[test]
    fn repeated_signal_is_not_a_new_transition() {
        let (mut s, t) = (agent(), t0());
        assert!(s.on_notify(t, "a".into()));
        assert!(!s.on_notify(t + ms(500), "b".into()));
        assert_eq!(s.waiting_since(), Some(t));
        assert_eq!(s.ask(), Some("b"));
    }

    #[test]
    fn key_clears_waiting() {
        let mut s = agent();
        s.on_bell(t0());
        s.on_key();
        assert_ne!(s.status(t0()), Status::Waiting);
    }

    #[test]
    fn waiting_wins_over_output() {
        let (mut s, t) = (agent(), t0());
        s.on_output(t, 100);
        s.on_bell(t);
        s.on_output(t + ms(10), 600);
        assert_eq!(s.status(t + ms(20)), Status::Waiting);
    }

    #[test]
    fn small_redraw_keeps_waiting() {
        let (mut s, t) = (agent(), t0());
        s.on_output(t, 1000);
        s.on_bell(t);
        s.on_output(t + ms(50), 1000 + 2000);
        assert_eq!(s.status(t + ms(60)), Status::Waiting);
    }

    #[test]
    fn substantial_output_clears_waiting() {
        let (mut s, t) = (agent(), t0());
        s.on_output(t, 1000);
        s.on_bell(t);
        // Well after the signal, in one burst: the agent is working again.
        s.on_output(t + ms(2000), 1000 + SUBSTANTIAL_OUTPUT + 1);
        assert_eq!(s.status(t + ms(2010)), Status::Working);
    }

    #[test]
    fn hooks_give_exact_working_and_finished() {
        let (mut s, t) = (agent(), t0());
        assert!(!s.on_hook(t, HookSignal::Working));
        // Five minutes of a long build: Claude's own screen keeps ticking,
        // and that keeps it working without any hook.
        for sec in 1..300u64 {
            s.on_output(t + ms(sec * 1000), sec * 40);
        }
        assert_eq!(s.status(t + ms(300_000)), Status::Working);
        assert!(s.on_hook(t + ms(300_000), HookSignal::Finished));
        assert_eq!(s.status(t + ms(300_001)), Status::Waiting);
        assert_eq!(s.ask(), Some("Turn ended"));
        s.on_key();
        assert_eq!(s.status(t + ms(300_002)), Status::Idle, "the turn is over");
    }

    #[test]
    fn a_hook_ask_shows_claudes_words_and_answering_resumes_work() {
        let (mut s, t) = (agent(), t0());
        s.on_hook(t, HookSignal::Working);
        assert!(s.on_hook(t + ms(10), HookSignal::Waiting("Claude needs your permission to use Bash".into())));
        assert_eq!(s.ask(), Some("Claude needs your permission to use Bash"));
        assert!(!s.on_hook(t + ms(20), HookSignal::Waiting("Still waiting".into())), "not a new wait");
        // Approving is a key press, mid-turn: back to work.
        s.on_key();
        assert_eq!(s.status(t + ms(30)), Status::Working);
        // The tool finishing confirms it.
        s.on_hook(t + ms(40), HookSignal::Waiting("again".into()));
        s.on_hook(t + ms(50), HookSignal::Working);
        assert_eq!(s.status(t + ms(60)), Status::Working, "a tool event ends the wait");
    }

    #[test]
    fn interrupting_ends_the_turn() {
        // Claude reports no Stop when the user presses Esc mid-turn.
        let (mut s, t) = (agent(), t0());
        s.on_hook(t, HookSignal::Working);
        s.on_interrupt();
        assert_eq!(s.status(t + ms(10)), Status::Idle);
        // The next prompt starts a turn as usual.
        s.on_hook(t + ms(20), HookSignal::Working);
        assert_eq!(s.status(t + ms(30)), Status::Working);
        // Unhooked panes are untouched by it.
        let mut plain = agent();
        plain.on_output(t, 100);
        plain.on_interrupt();
        assert_eq!(plain.status(t + ms(10)), Status::Working);
    }

    #[test]
    fn a_hooked_turn_gone_silent_goes_idle() {
        // No Stop, no screen updates, no hooks: whatever happened, it
        // isn't working (and mustn't hold the Mac awake).
        let (mut s, t) = (agent(), t0());
        s.on_hook(t, HookSignal::Working);
        assert_eq!(s.status(t + HOOK_QUIET - ms(1)), Status::Working);
        assert_eq!(s.next_change(t), Some(t + HOOK_QUIET));
        assert_eq!(s.status(t + HOOK_QUIET), Status::Idle);
        // Any sign of life brings it back.
        s.on_hook(t + HOOK_QUIET + ms(5), HookSignal::Working);
        assert_eq!(s.status(t + HOOK_QUIET + ms(6)), Status::Working);
    }

    #[test]
    fn a_request_whose_hook_is_waiting_can_be_answered_from_outside() {
        let (mut s, t) = (agent(), t0());
        s.on_hook(t, HookSignal::Working);
        assert!(!s.answerable());
        let always = crate::agent::hooks::Lasting { label: "Bash(npm test *)".into(), rule: Some("the whole rule".into()) };
        assert!(s.on_permission_request(t + ms(10), "Needs your permission to use Bash".into(), Some(always.clone())));
        assert!(s.answerable());
        assert_eq!(s.status(t + ms(11)), Status::Waiting);
        assert_eq!((s.ask(), s.always()), (Some("Needs your permission to use Bash"), Some(&always)));
        // Claude's own reminder, seconds later, is the same request.
        assert!(!s.on_hook(t + ms(6000), HookSignal::Permission("Claude needs your permission to use Bash".into())));
        assert!(s.answerable());
        assert_eq!(s.always(), Some(&always));
        assert_eq!(s.ask(), Some("Needs your permission to use Bash"));
        s.on_key();
        assert!(!s.answerable(), "answered in the tab");
        assert_eq!(s.always(), None);
        // A reminder alone is not answerable: no hook is waiting on us,
        // and keystrokes could land on the wrong option.
        s.on_hook(t + ms(7000), HookSignal::Permission("Claude needs your permission to use Bash".into()));
        assert!(!s.answerable());
        // Work carrying on means it was answered somewhere.
        s.on_permission_request(t + ms(8000), "x".into(), None);
        assert!(s.answerable());
        s.on_hook(t + ms(8100), HookSignal::Working);
        assert!(!s.answerable());
        // A different ask replaces it.
        s.on_permission_request(t + ms(9000), "x".into(), None);
        s.on_hook(t + ms(9100), HookSignal::Waiting("A question".into()));
        assert!(!s.answerable());
    }

    fn asked() -> Vec<crate::agent::hooks::Question> {
        use crate::agent::hooks::Question;
        vec![
            Question { text: "Which one?".into(), options: vec!["Red".into(), "Blue".into()], choices_only: false, multi: false },
            Question { text: "Toppings?".into(), options: vec!["Ham".into(), "Cheese".into(), "Olives".into()], choices_only: false, multi: true },
        ]
    }

    #[test]
    fn a_question_can_be_answered_in_the_users_own_words() {
        use crate::agent::hooks::Answer;
        let (mut s, t) = (agent(), t0());
        s.on_hook(t, HookSignal::Working);
        s.on_question(t + ms(10), asked());
        // Nothing typed is no answer.
        assert_eq!(s.pick_text("  \n "), None);
        assert_eq!(s.ask(), Some("1 of 2: Which one?"));
        assert_eq!(s.pick_text("  Green,\nplease "), None, "on to the next question");
        assert_eq!(s.ask(), Some("2 of 2: Toppings?"));
        // Where several can be ticked, what is typed joins them.
        s.pick(Answer::Choice(0));
        assert_eq!(s.pick_text("Anchovies"), Some(vec!["Green, please".to_string(), "Ham, Anchovies".to_string()]));
        // No question: nothing to answer.
        assert_eq!(agent().pick_text("hello"), None);
    }

    #[test]
    fn a_plain_tab_can_be_given_a_status() {
        // A script in a shell tab says what it is doing (`ridge status`).
        let (mut s, t) = (PaneStatus::default(), t0());
        assert_eq!(s.status(t), Status::Shell);
        s.on_hook(t, HookSignal::Working);
        assert_eq!(s.status(t + ms(10)), Status::Working);
        s.on_hook(t + ms(20), HookSignal::Finished);
        assert_eq!((s.status(t + ms(30)), s.mark()), (Status::Waiting, Mark::Done));
        s.on_hook(t + ms(40), HookSignal::Ended);
        assert_eq!(s.status(t + ms(50)), Status::Shell);
    }

    #[test]
    fn a_scripts_question_stays_in_the_list_and_leaves_no_turn_behind() {
        use crate::agent::hooks::Answer;
        let (mut s, t) = (PaneStatus::default(), t0());
        s.on_question(t, asked()[..1].to_vec());
        s.keep_question();
        assert!(s.question_is_kept());
        // Looking at its tab doesn't hand it back: nothing there could take it.
        s.release_question();
        assert_eq!(s.choices().len(), 2);
        assert_eq!(s.pick(Answer::Choice(0)), Some(vec!["Red".to_string()]));
        // Answered: the tab is as it was, not "working".
        s.question_answered();
        assert_eq!(s.status(t + ms(10)), Status::Shell);
        // An agent's own question is not kept.
        let mut claude = agent();
        claude.on_question(t, asked());
        assert!(!claude.question_is_kept());
        claude.release_question();
        assert!(claude.choices().is_empty());
    }

    #[test]
    fn questions_are_answered_one_at_a_time() {
        use crate::agent::hooks::Answer;
        let (mut s, t) = (agent(), t0());
        s.on_hook(t, HookSignal::Working);
        assert!(s.choices().is_empty());
        assert!(s.on_question(t + ms(10), asked()));
        assert_eq!(s.status(t + ms(11)), Status::Waiting);
        assert_eq!((s.ask(), s.choices(), s.ticked()), (Some("1 of 2: Which one?"), &["Red".to_string(), "Blue".to_string()][..], None));
        assert!(!s.answerable(), "not a yes or no");
        // Nothing to tick on a pick-one question, and no such option.
        assert_eq!((s.pick(Answer::Done), s.pick(Answer::Choice(9)), s.pick(Answer::Allow)), (None, None, None));
        // Picking moves on to the next question.
        assert_eq!(s.pick(Answer::Choice(1)), None);
        assert_eq!((s.ask(), s.choices().len(), s.ticked()), (Some("2 of 2: Toppings?"), 3, Some(&[false, false, false][..])));
        // Ticking and unticking; done needs something ticked.
        assert_eq!(s.pick(Answer::Done), None);
        for n in [0, 2, 1, 1] {
            assert_eq!(s.pick(Answer::Choice(n)), None);
        }
        assert_eq!(s.ticked(), Some(&[true, false, true][..]));
        assert_eq!(s.pick(Answer::Done), Some(vec!["Blue".to_string(), "Ham, Olives".to_string()]));
        assert_eq!(s.status(t + ms(20)), Status::Waiting, "until the answers are sent");
    }

    #[test]
    fn a_question_goes_back_to_the_tab_when_it_is_looked_at() {
        let (mut s, t) = (agent(), t0());
        s.on_question(t, asked()[..1].to_vec());
        assert_eq!(s.ask(), Some("Which one?"), "one question: no count");
        // Looking at the tab hands the question to Claude's own picker: still waiting.
        s.release_question();
        assert!(s.choices().is_empty());
        assert_eq!((s.status(t + ms(20)), s.ask()), (Status::Waiting, Some("Which one?")));
        // A permission request is not let go by looking.
        s.on_permission_request(t + ms(30), "x".into(), None);
        s.release_question();
        assert!(s.answerable());
        // Answered somewhere: working, nothing offered.
        s.on_question(t + ms(40), asked());
        s.on_hook(t + ms(50), HookSignal::Working);
        assert!(s.choices().is_empty());
    }

    #[test]
    fn claude_question_buttons_survive_notifications_until_a_real_answer_or_replacement() {
        for kind in ["elicitation_dialog", "idle_prompt", "permission_prompt", ""] {
            let (mut s, t) = (agent(), t0());
            s.on_question(t, asked()[..1].to_vec());
            let request = s.request_id().unwrap();
            let mut msg = serde_json::json!({"session_id":"abc","hook_event_name":"Notification","message":"Waiting"});
            if !kind.is_empty() { msg["notification_type"] = kind.into(); }
            let hook = crate::agent::hooks::compact(&msg.to_string()).unwrap();
            s.on_hook(t + ms(50), crate::agent::hooks::signal_from_hook(&hook).unwrap());
            assert_eq!(s.request_id(), Some(request), "{kind}");
            assert_eq!(s.choices(), ["Red", "Blue"]);
            s.on_hook(t + ms(60), HookSignal::Waiting("Review plan".into()));
            assert!(s.request_id().is_none());
            assert_eq!(s.ask(), Some("Review plan"));
        }
    }

    #[test]
    fn claudes_own_notice_about_a_question_does_not_replace_it() {
        let (mut s, t) = (agent(), t0());
        s.set_tool("AskUserQuestion".into());
        s.on_question(t, asked()[..1].to_vec());
        s.release_question();
        // Claude's picker is up, and it says so in its own words.
        assert!(!s.on_hook(t + ms(500), HookSignal::Permission("Claude needs your permission".into())));
        assert_eq!((s.ask(), s.asking_for(), s.answerable()), (Some("Which one?"), None, false));
        // A notice while the list still holds the question does not take it away.
        s.on_question(t + ms(600), asked()[..1].to_vec());
        s.on_hook(t + ms(700), HookSignal::Permission("Claude needs your permission".into()));
        assert_eq!(s.choices().len(), 2);
    }

    #[test]
    fn finished_is_told_apart_from_asking() {
        let (mut s, t) = (agent(), t0());
        s.on_hook(t, HookSignal::Working);
        assert!(!s.finished());
        s.on_hook(t + ms(10), HookSignal::Finished);
        assert!(s.finished() && s.status(t + ms(11)) == Status::Waiting);
        // Claude's idle reminder later is the same finished turn.
        s.on_hook(t + ms(60_000), HookSignal::IdleReminder("Claude is waiting for your input".into()));
        assert!(s.finished());
        // A new turn, then a question: not finished.
        s.on_hook(t + ms(70_000), HookSignal::Working);
        assert!(!s.finished());
        s.on_hook(t + ms(70_010), HookSignal::Waiting("Which one?".into()));
        assert!(!s.finished());
        // Finished, then asked something after all.
        s.on_hook(t + ms(70_020), HookSignal::Finished);
        s.on_hook(t + ms(70_030), HookSignal::Permission("Needs your permission".into()));
        assert!(!s.finished());
    }

    #[test]
    fn a_failed_turn_is_told_apart() {
        let (mut s, t) = (agent(), t0());
        s.on_hook(t, HookSignal::Working);
        assert!(s.on_hook(t + ms(10), HookSignal::Failed("Rate limit reached".into())), "a new wait");
        assert_eq!((s.status(t + ms(11)), s.ask(), s.failed(), s.finished()), (Status::Waiting, Some("Rate limit reached"), true, false));
        // Claude's idle reminder later is the same failure.
        s.on_hook(t + ms(60_000), HookSignal::IdleReminder("Claude is waiting for your input".into()));
        assert!(s.failed());
        // Trying again clears it; finishing is not failing.
        s.on_hook(t + ms(70_000), HookSignal::Working);
        assert!(!s.failed());
        s.on_hook(t + ms(70_010), HookSignal::Finished);
        assert!(!s.failed() && s.finished());
    }

    #[test]
    fn an_agent_that_dies_mid_turn_has_failed() {
        let (mut s, t) = (agent(), t0());
        s.on_hook(t, HookSignal::Working);
        s.set_agent(None);
        assert_eq!((s.status(t + ms(10)), s.ask(), s.failed()), (Status::Waiting, Some("Exited mid-turn"), true));
        // Typing at the shell that is left clears it.
        s.on_key();
        assert_eq!((s.status(t + ms(20)), s.failed()), (Status::Shell, false));
        // Leaving between turns, or after saying goodbye, is not a failure.
        let mut s = agent();
        s.on_hook(t, HookSignal::Working);
        s.on_hook(t + ms(10), HookSignal::Finished);
        s.set_agent(None);
        assert_eq!((s.status(t + ms(20)), s.failed()), (Status::Shell, false));
        let mut s = agent();
        s.on_hook(t, HookSignal::Working);
        s.on_hook(t + ms(10), HookSignal::Ended);
        s.set_agent(None);
        assert!(!s.failed());
        // Interrupted by the user, then quit: not a failure either.
        let mut s = agent();
        s.on_hook(t, HookSignal::Working);
        s.on_interrupt();
        s.set_agent(None);
        assert!(!s.failed());
        // It was only out of sight for a moment: back, and nothing failed.
        let mut s = agent();
        s.on_hook(t, HookSignal::Working);
        s.set_agent(None);
        s.set_agent(Some("claude".into()));
        assert!(!s.failed());
    }

    #[test]
    fn a_permission_request_names_what_it_is_for() {
        let (mut s, t) = (agent(), t0());
        s.on_hook(t, HookSignal::Working);
        s.set_tool("Bash: cargo test".into());
        assert_eq!(s.asking_for(), None, "nothing asked yet");
        s.on_permission_request(t + ms(10), "Needs your permission to use Bash".into(), None);
        assert_eq!(s.asking_for(), Some("Bash: cargo test"));
        s.set_tool("Bash: next command".into());
        assert_eq!(s.asking_for(), Some("Bash: cargo test"), "the pending offer must retain its own detail");
        s.on_key();
        assert_eq!(s.asking_for(), None);
        // A plain ask doesn't borrow the last tool.
        s.on_hook(t + ms(20), HookSignal::Finished);
        assert_eq!(s.asking_for(), None);
    }

    #[test]
    fn usage_lasts_as_long_as_the_agent() {
        use crate::agent::usage::Usage;
        let mut s = agent();
        assert_eq!(s.usage(), None);
        let usage = Usage { context_pct: Some(42), ..Usage::default() };
        s.set_usage(usage.clone());
        assert_eq!(s.usage(), Some(&usage));
        s.set_agent(None);
        assert_eq!(s.usage(), None, "the shell it left has no context window");
        // And nothing sticks to a pane with no agent in it.
        s.set_usage(usage);
        assert_eq!(s.usage(), None);
    }

    #[test]
    fn the_idle_reminder_ends_the_turn_too() {
        let (mut s, t) = (agent(), t0());
        s.on_hook(t, HookSignal::Working);
        assert!(s.on_hook(t + ms(10), HookSignal::IdleReminder("Claude is waiting for your input".into())));
        s.on_key();
        assert_eq!(s.status(t + ms(20)), Status::Idle, "not back to Working");
    }

    #[test]
    fn another_session_in_the_same_pane_is_ignored() {
        // Claude's Bash tool runs `claude -p …`: that inner session's
        // Stop and SessionEnd must not touch the tab.
        let (mut s, t) = (agent(), t0());
        assert!(!s.on_hook_from(t, Some("outer"), HookSignal::Working));
        assert!(!s.on_hook_from(t + ms(10), Some("inner"), HookSignal::Finished));
        assert_eq!(s.status(t + ms(20)), Status::Working);
        s.on_hook_from(t + ms(30), Some("inner"), HookSignal::Ended);
        assert_eq!((s.status(t + ms(40)), s.session()), (Status::Working, Some("outer")));
        // Once the outer one ends, a new session may take the pane.
        s.on_hook_from(t + ms(50), Some("outer"), HookSignal::Ended);
        s.on_hook_from(t + ms(60), Some("next"), HookSignal::Working);
        assert_eq!(s.session(), Some("next"));
    }

    #[test]
    fn hooked_panes_ignore_output_and_bells() {
        let (mut s, t) = (agent(), t0());
        s.on_hook(t, HookSignal::Finished);
        s.on_key();
        // Claude redraws its prompt as the user types: not work.
        s.on_output(t + ms(100), 50_000);
        assert_eq!(s.status(t + ms(200)), Status::Idle);
        assert!(!s.on_bell(t + ms(300)));
        // A finished turn's wait isn't cleared by a burst of output either.
        s.on_hook(t + ms(400), HookSignal::Finished);
        s.on_output(t + ms(5000), 500_000);
        assert_eq!(s.status(t + ms(5001)), Status::Waiting);
    }

    #[test]
    fn restore_metadata_follows_only_the_active_claude_session() {
        use super::super::hooks::HookContext;
        let mut s = PaneStatus::default();
        s.set_agent(Some("claude".into()));
        let mut context = HookContext { id: Some("one".into()), permission_mode: Some("plan") };
        s.observe_claude(&context);
        assert_eq!(s.restore_session(), (Some("one"), Some("plan")));
        s.on_hook_from(t0(), Some("one"), HookSignal::Working);
        context.permission_mode = None;
        s.observe_claude(&context);
        context.id = Some("other".into());
        s.observe_claude(&context);
        assert_eq!(s.restore_session(), (Some("one"), Some("plan")));
        s.on_hook(t0(), HookSignal::Ended);
        assert_eq!(s.restore_session(), (None, None));
        s.observe_claude(&context);
        s.set_agent(None);
        s.set_agent(Some("claude".into()));
        assert_eq!(s.restore_session(), (None, None));
    }

    #[test]
    fn reopening_the_same_conversation_cannot_reuse_a_share() {
        let mut s = PaneStatus::default();
        s.set_agent(Some("claude".to_string()));
        s.set_session("same".into());
        let shared = s.session_generation();
        s.on_hook_from(Instant::now(), Some("same"), HookSignal::Working);
        assert_eq!(s.session_generation(), shared);
        s.on_hook(Instant::now(), HookSignal::Ended);
        s.set_session("same".into());
        assert_ne!(s.session_generation(), shared);
    }

    #[test]
    fn the_session_id_lasts_as_long_as_the_session() {
        let (mut s, t) = (agent(), t0());
        assert_eq!(s.session(), None);
        s.set_session("abc".into());
        s.on_hook(t, HookSignal::Working);
        assert_eq!(s.session(), Some("abc"));
        s.on_hook(t + ms(10), HookSignal::Ended);
        assert_eq!(s.session(), None, "ended: nothing to resume");
        s.set_session("def".into());
        s.set_agent(None);
        assert_eq!(s.session(), None, "the agent is gone");
    }

    #[test]
    fn session_end_goes_back_to_guessing() {
        let (mut s, t) = (agent(), t0());
        s.on_hook(t, HookSignal::Working);
        s.on_hook(t + ms(10), HookSignal::Ended);
        assert_eq!(s.status(t + ms(5000)), Status::Idle);
        assert!(s.on_bell(t + ms(6000)), "bells count again");
    }

    #[test]
    fn output_arriving_with_the_signal_keeps_waiting() {
        // The terminal reads in batches: the dialog an agent draws around
        // its bell arrives with it, before or after by milliseconds.
        let (mut s, t) = (agent(), t0());
        s.on_output(t, 1000);
        s.on_bell(t);
        s.on_output(t + ms(5), 1000 + 100 * 1024);
        s.on_output(t + ms(400), 1000 + 200 * 1024);
        assert_eq!(s.status(t + ms(500)), Status::Waiting);
    }

    #[test]
    fn a_slow_trickle_keeps_waiting() {
        // A waiting agent's own animation adds up, but never in a burst.
        let (mut s, t) = (agent(), t0());
        s.on_bell(t);
        for i in 1..=40u64 {
            s.on_output(t + ms(2000 * i), i * 1024);
        }
        assert_eq!(s.status(t + ms(80_000)), Status::Waiting);
    }

    #[test]
    fn repaint_after_resize_is_not_work() {
        let (mut s, t) = (agent(), t0());
        assert_eq!(s.status(t), Status::Idle);
        s.on_resize(t);
        s.on_output(t + ms(100), 50_000);
        assert_eq!(s.status(t + ms(200)), Status::Idle);
        // Real output later still counts.
        s.on_output(t + ms(3000), 50_100);
        assert_eq!(s.status(t + ms(3010)), Status::Working);
    }

    #[test]
    fn a_repaint_on_switching_to_its_tab_is_not_work() {
        // Told its tab has focus, an agent repaints: that isn't work.
        let (mut s, t) = (agent(), t0());
        s.on_focus_report(t);
        s.on_output(t + ms(100), 5_000);
        assert_eq!(s.status(t + ms(200)), Status::Idle);
        // Nor does it bring back a hooked turn that went quiet long ago.
        let mut hooked = agent();
        hooked.on_hook(t, HookSignal::Working);
        let later = t + HOOK_QUIET + ms(10);
        assert_eq!(hooked.status(later), Status::Idle);
        hooked.on_focus_report(later);
        hooked.on_output(later + ms(100), 5_000);
        assert_eq!(hooked.status(later + ms(200)), Status::Idle);
    }

    #[test]
    fn output_keeps_a_hooked_turn_alive_but_cannot_bring_one_back() {
        let (mut s, t) = (agent(), t0());
        s.on_hook(t, HookSignal::Working);
        // Still printing: still working, past the quiet limit.
        s.on_output(t + HOOK_QUIET - ms(10), 100);
        assert_eq!(s.status(t + HOOK_QUIET + ms(10)), Status::Working);
        // Silent for the whole limit: whatever happened, it stopped. A
        // later screen update (a redraw, typing at its prompt) is not it
        // starting again; only its hooks can say that.
        let quiet = t + HOOK_QUIET * 2;
        assert_eq!(s.status(quiet), Status::Idle);
        s.on_output(quiet + ms(10), 5_000);
        assert_eq!(s.status(quiet + ms(20)), Status::Idle);
        s.on_output(quiet + ms(5000), 9_000);
        assert_eq!(s.status(quiet + ms(5010)), Status::Idle);
        s.on_hook(quiet + ms(6000), HookSignal::Working);
        assert_eq!(s.status(quiet + ms(6010)), Status::Working);
    }

    #[test]
    fn repaint_after_resize_keeps_waiting() {
        let (mut s, t) = (agent(), t0());
        s.on_output(t, 0);
        s.on_bell(t);
        s.on_resize(t + ms(100));
        s.on_output(t + ms(200), SUBSTANTIAL_OUTPUT * 4);
        assert_eq!(s.status(t + ms(300)), Status::Waiting);
    }

    #[test]
    fn agent_exit_clears_waiting() {
        let mut s = agent();
        s.on_bell(t0());
        s.set_agent(None);
        assert_eq!(s.status(t0()), Status::Shell);
    }
}
