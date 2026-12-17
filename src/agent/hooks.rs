//! What Claude Code's hooks report, and the message `ridge hook` sends to
//! Ridge's socket: the pane id on the first line, then the hook's JSON.
//! Pure; the socket is in `hook_server.rs`.

use crate::pane::PaneId;

/// What a hook report means for a tab.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HookSignal {
    /// A prompt was submitted, or a tool is starting or has finished.
    Working,
    /// A new question or plan to review.
    Waiting(String),
    /// A notification can describe a question we already hold.
    Notice(String),
    /// Claude asks permission for a tool: a yes or no the user can give
    /// from anywhere.
    Permission(String),
    /// Claude's reminder that it has been sitting idle: needs the user,
    /// and no turn is running.
    IdleReminder(String),
    /// The turn is over.
    Finished,
    Summary(super::inbox::Summary),
    /// The turn was stopped by an error: what went wrong, in a few words.
    Failed(String),
    /// The session ended.
    Ended,
}

/// The ask shown for a finished turn.
pub const FINISHED: &str = "Turn ended";

/// What the hook's JSON (as Claude Code writes it to the hook's stdin)
/// means. `None` for events Ridge doesn't use and for anything unreadable.
pub fn signal_from_hook(json: &str) -> Option<HookSignal> {
    let report: serde_json::Value = serde_json::from_str(json).ok()?;
    let event = report.get("hook_event_name")?.as_str()?;
    // Claude asking a question, or showing its plan, is waiting on the
    // user, though it reports it as a tool starting.
    if let ("PreToolUse" | "PermissionRequest", Some(question)) = (event, question(&report)) {
        return Some(HookSignal::Waiting(question));
    }
    match event {
        "UserPromptSubmit" | "PreToolUse" | "PostToolUse" => Some(HookSignal::Working),
        "Notification" => {
            let message = report.get("message").and_then(|m| m.as_str()).map(|m| cleaned(m.trim(), QUESTION_MAX)).filter(|m| !m.is_empty());
            let message = message.unwrap_or_else(|| "Needs you".to_string());
            let idle = report.get("notification_type").and_then(|t| t.as_str()) == Some("idle_prompt");
            let kind = report.get("notification_type").and_then(|t| t.as_str());
            let permission = kind == Some("permission_prompt") || (kind.is_none() && message.contains("needs your permission"));
            Some(if idle {
                HookSignal::IdleReminder(message)
            } else if permission {
                HookSignal::Permission(message)
            } else {
                HookSignal::Notice(message)
            })
        },
        "PermissionRequest" => {
            let tool = report.get("tool_name").and_then(|t| t.as_str()).filter(|t| reviewable(t)).unwrap_or("a tool");
            Some(HookSignal::Permission(format!("Needs your permission to use {tool}")))
        },
        "Stop" => Some(super::inbox::Summary::from_stop(&report).map_or(HookSignal::Finished, HookSignal::Summary)),
        "StopFailure" => {
            // In its own words, when it has any (`ridge status failed why`).
            let own = report.get("message").and_then(|m| m.as_str()).map(|m| cleaned(m.trim(), QUESTION_MAX)).filter(|m| !m.is_empty());
            if let Some(own) = own {
                return Some(HookSignal::Failed(own));
            }
            let reason = match report.get("error").and_then(|e| e.as_str()) {
                Some("rate_limit") => "Rate limit reached",
                Some("authentication_failed") => "Not signed in",
                Some("billing_error") => "Billing problem",
                Some("invalid_request") => "Request refused",
                Some("server_error") => "Server error",
                Some("max_output_tokens") => "Reply too long",
                _ => "Stopped with an error",
            };
            Some(HookSignal::Failed(reason.to_string()))
        },
        "SessionEnd" => Some(HookSignal::Ended),
        _ => None,
    }
}

/// Carries the question through compacting.
const QUESTION_KEY: &str = "ridge_question";

/// What Claude is asking the user, when the report is one of the tools
/// that stop for an answer.
fn question(report: &serde_json::Value) -> Option<String> {
    match report.get("tool_name")?.as_str()? {
        "AskUserQuestion" => {
            if let Some(kept) = report.get(QUESTION_KEY).and_then(|q| q.as_str()) {
                return Some(kept.to_string());
            }
            let questions = report.get("tool_input").and_then(|i| i.get("questions")).and_then(|q| q.as_array());
            let first = questions.and_then(|q| q.first()).and_then(|q| q.get("question")).and_then(|q| q.as_str());
            let first = first.map(|q| cleaned(q, QUESTION_MAX)).filter(|q| !q.is_empty());
            Some(match (first, questions.map_or(0, Vec::len)) {
                (Some(first), n) if n > 1 => format!("{first} (+{} more)", n - 1),
                (Some(first), _) => first,
                (None, _) => "Has a question for you".to_string(),
            })
        },
        "ExitPlanMode" => Some("Has a plan for you to review".to_string()),
        _ => None,
    }
}

/// An answer to a permission request, given from the needs-you list.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Answer {
    /// Yes, this once.
    Allow,
    /// Yes, and don't ask again for what the request suggested.
    Always,
    /// Yes, and to the same again in this tab for the next hour.
    ForNow,
    Deny,
    /// One of the options of the question being asked, counted from 0:
    /// picked, or ticked and unticked where several can be.
    Choice(u8),
    /// The ticked options are the answer.
    Done,
}

impl Answer {
    /// The word sent back to the waiting `ridge hook`, for a yes or no.
    pub fn word(self) -> Option<&'static str> {
        match self {
            Answer::Allow | Answer::ForNow => Some("allow"),
            Answer::Always => Some("always"),
            Answer::Deny => Some("deny"),
            Answer::Choice(_) | Answer::Done => None,
        }
    }

    pub fn from_word(word: &str) -> Option<Answer> {
        [Answer::Allow, Answer::Always, Answer::Deny].into_iter().find(|a| a.word() == Some(word.trim()))
    }
}

/// A question the agent asks, with the options to pick from.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Question {
    pub text: String,
    /// The values sent back to the caller. Only the list shortens them.
    pub options: Vec<String>,
    /// Several options can be ticked.
    pub multi: bool,
    /// A fixed menu with no custom answer.
    #[serde(default)]
    pub choices_only: bool,
}

/// Carries the questions through compacting.
const QUESTIONS_KEY: &str = "ridge_questions";

/// The most options a question can have and still be listed.
pub const CHOICES_MAX: usize = 4;

/// The questions a report asks, when the needs-you list can answer them:
/// Claude about to ask, each question with a few options.
pub fn questions_from_hook(json: &str) -> Option<Vec<Question>> {
    let report: serde_json::Value = serde_json::from_str(json).ok()?;
    if report.get("hook_event_name")?.as_str()? != "PreToolUse" || report.get("tool_name")?.as_str()? != "AskUserQuestion" {
        return None;
    }
    let kept = report.get(QUESTIONS_KEY).and_then(|q| q.as_array());
    let asked = kept.or_else(|| report.get("tool_input")?.get("questions")?.as_array())?;
    let questions: Option<Vec<Question>> = asked
        .iter()
        .map(|question| {
            let options = question.get("options")?.as_array()?;
            let labels = |o: &serde_json::Value| {
                let value = o.get("label").unwrap_or(o).as_str()?;
                value.chars().any(|c| !c.is_control() && !c.is_whitespace()).then(|| value.to_owned())
            };
            let options: Vec<String> = options.iter().map(labels).collect::<Option<_>>()?;
            let text = cleaned(question.get("question")?.as_str()?, QUESTION_MAX);
            let multi = question.get("multiSelect").and_then(|m| m.as_bool()).unwrap_or(false);
            (2..=CHOICES_MAX).contains(&options.len()).then_some(Question { text, options, choices_only: false, multi })
        })
        .collect();
    questions.filter(|q| !q.is_empty())
}

/// Whether `ridge hook` waits on this report for an answer from Ridge.
pub fn waits_for_answer(json: &str) -> bool {
    is_permission_request(json) || questions_from_hook(json).is_some()
}

/// A received message that asks questions the list can answer: its pane
/// and the questions.
pub fn decode_question(message: &str) -> Option<(PaneId, Vec<Question>)> {
    let (pane, json) = message.split_once('\n')?;
    Some((PaneId(pane.trim().parse().ok()?), questions_from_hook(json)?))
}

/// The answers to an agent's questions, in order, as the word sent back
/// to the waiting `ridge hook`.
pub fn answers_word(answers: &[String]) -> String {
    format!("answers {}", serde_json::json!(answers))
}

pub fn answers_from_word(word: &str) -> Option<Vec<String>> {
    serde_json::from_str(word.trim().strip_prefix("answers ")?).ok()
}

/// What `ridge hook` prints to answer the questions in `json` (the
/// report as Claude Code gave it): they go back as they came, with an
/// answer beside each.
pub fn answers_json(json: &str, answers: &[String]) -> Option<String> {
    let report: serde_json::Value = serde_json::from_str(json).ok()?;
    if report.get("hook_event_name")?.as_str()? != "PreToolUse" || report.get("tool_name")?.as_str()? != "AskUserQuestion" {
        return None;
    }
    let mut input = report.get("tool_input")?.clone();
    let asked = input.get("questions")?.as_array()?;
    if asked.len() != answers.len() {
        return None;
    }
    let pairs: Option<serde_json::Map<String, serde_json::Value>> =
        asked.iter().zip(answers).map(|(q, a)| Some((q.get("question")?.as_str()?.to_string(), a.clone().into()))).collect();
    input.as_object_mut()?.insert("answers".to_string(), pairs?.into());
    let output = serde_json::json!({ "hookEventName": "PreToolUse", "permissionDecision": "allow", "updatedInput": input });
    Some(serde_json::json!({ "hookSpecificOutput": output }).to_string())
}

/// What "always allow" would cover for a permission request.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Lasting {
    /// In words, to show: `Bash(npm test *)`, `access to /tmp/x`.
    /// Permission cards must show this label in full.
    pub label: String,
    /// The whole rule, exactly as the request suggests it: what a grant
    /// for an hour is matched on. Never shown. Only for a rule naming its
    /// tool (a folder could cover anything done in it), and only when it
    /// fits in a message: without it, always is offered but not an hour.
    pub rule: Option<String>,
}

impl Lasting {
    /// A temporary grant only covers the session, request and rule the
    /// person actually reviewed. Never match a client-supplied rule alone.
    pub(crate) fn for_claude(
        mut self,
        session: Option<&str>,
        message: &str,
        detail: Option<&str>,
    ) -> Self {
        self.rule = self.rule.take().filter(|r| !r.is_empty()).and_then(|rule| {
            let session = session.filter(|s| !s.is_empty())?;
            let detail = detail.filter(|d| !d.is_empty())?;
            Some(
                serde_json::json!(["claude", session, message, detail, self.label, rule])
                    .to_string(),
            )
        });
        self
    }
}

/// What "always allow" would cover for this permission request. `None`
/// when the request suggests nothing lasting (or only a change of mode).
pub fn lasting(json: &str) -> Option<Lasting> {
    let report: serde_json::Value = serde_json::from_str(json).ok()?;
    permission_detail(&report)?;
    if let Some(label) = report.get(ALWAYS_KEY).and_then(|l| l.as_str()) {
        if !reviewable(label) { return None; }
        // Compacted: both were worked out from the whole report.
        let rule = report.get(RULE_KEY).and_then(|r| r.as_str()).map(str::to_string);
        return Some(Lasting { label: label.to_string(), rule });
    }
    suggested_rule(&report)
}

fn suggested_rule(report: &serde_json::Value) -> Option<Lasting> {
    let suggestion = lasting_suggestion(report)?;
    let texts = |key: &str| suggestion.get(key).and_then(|v| v.as_array()).cloned().unwrap_or_default();
    let label = if suggestion["type"] == "addDirectories" {
        let dirs = texts("directories");
        let dirs = dirs.iter().map(|d| d.as_str().filter(|s| reviewable(s))).collect::<Option<Vec<_>>>()?;
        if dirs.is_empty() { return None; }
        format!("access to {}", dirs.join(", "))
    } else {
        let rules: Vec<String> = texts("rules")
            .iter()
            .map(|rule| {
                let tool = rule.get("toolName")?.as_str().filter(|s| reviewable(s))?;
                Some(match rule.get("ruleContent") {
                    Some(content) => format!("{tool}({})", content.as_str().filter(|s| reviewable(s))?),
                    None => tool.to_string(),
                })
            })
            .collect::<Option<_>>()?;
        rules.join(", ")
    };
    let scope = match suggestion["destination"].as_str()? {
        "session" => "this session",
        "localSettings" => "local project settings",
        "projectSettings" => "shared project settings",
        "userSettings" => "user settings, all projects",
        _ => return None,
    };
    let label = format!("{label} · {scope}");
    if !reviewable(&label) { return None; }
    let rule = Some(suggestion)
        .filter(|s| s["type"] == "addRules")
        .and_then(|s| serde_json::to_string(s).ok())
        .filter(|r| r.len() <= RULE_MAX);
    Some(Lasting { label, rule })
}

/// Where a compacted report carries its [`Lasting`].
const ALWAYS_KEY: &str = "ridge_always";
const RULE_KEY: &str = "ridge_rule";

/// The longest whole rule passed on, well inside a message.
const RULE_MAX: usize = 8 * 1024;

/// The first thing a permission request suggests that outlasts this one
/// use and is safe to grant from a list: a rule allowing more of the
/// same, or access to a folder. Never a change of mode.
fn lasting_suggestion(report: &serde_json::Value) -> Option<&serde_json::Value> {
    if report.get("hook_event_name")?.as_str()? != "PermissionRequest" {
        return None;
    }
    report.get("permission_suggestions")?.as_array()?.iter().find(|s| match s.get("type").and_then(|t| t.as_str()) {
        Some("addRules") => s.get("behavior").and_then(|b| b.as_str()) == Some("allow"),
        Some("addDirectories") => true,
        _ => false,
    })
}

/// One line, nothing that could act as a control code, cut to fit.
fn one_line(text: &str) -> String {
    cleaned(text, TOOL_MAX)
}

/// The longest question kept: the list wraps it over a few lines.
pub const QUESTION_MAX: usize = 400;

/// `text` with nothing that could act as a control code, cut to `max`.
pub fn cleaned(text: &str, max: usize) -> String {
    let clean: String = text.chars().map(|c| if c == '\n' || c == '\t' { ' ' } else { c }).filter(|c| !c.is_control()).collect();
    if clean.chars().count() > max {
        return clean.chars().take(max - 1).chain(['…']).collect();
    }
    clean
}

/// What `ridge hook` prints to give Claude Code the answer to the
/// permission request `json`. `None` leaves the decision in the terminal.
pub fn decision_json(json: &str, answer: Answer) -> Option<String> {
    let report: serde_json::Value = serde_json::from_str(json).ok()?;
    if report.get("hook_event_name")?.as_str()? != "PermissionRequest" {
        return None;
    }
    // Recheck the original input at the final boundary, including replies
    // from cached grants or an older Ridge window.
    if answer != Answer::Deny {
        permission_detail(&report)?;
        if matches!(answer, Answer::Always | Answer::ForNow) {
            suggested_rule(&report)?;
        }
    }
    let decision = match answer {
        Answer::Allow | Answer::ForNow => serde_json::json!({ "behavior": "allow" }),
        Answer::Always => serde_json::json!({ "behavior": "allow", "updatedPermissions": [lasting_suggestion(&report)?] }),
        Answer::Deny => serde_json::json!({ "behavior": "deny", "message": "Denied by the user, from Ridge's needs-you list." }),
        Answer::Choice(_) | Answer::Done => return None,
    };
    Some(serde_json::json!({ "hookSpecificOutput": { "hookEventName": "PermissionRequest", "decision": decision } }).to_string())
}

/// Whether the report is a permission request, which waits for an answer.
pub fn is_permission_request(json: &str) -> bool {
    serde_json::from_str::<serde_json::Value>(json)
        .is_ok_and(|r| r.get("hook_event_name").and_then(|e| e.as_str()) == Some("PermissionRequest") && question(&r).is_none())
}

/// A received message that is a permission request: its pane and what
/// "always" would cover.
pub fn decode_permission(message: &str) -> Option<(PaneId, Option<Lasting>)> {
    let (pane, json) = message.split_once('\n')?;
    let pane = PaneId(pane.trim().parse().ok()?);
    is_permission_request(json).then(|| (pane, lasting(json)))
}

/// The longest tool description kept.
pub const TOOL_MAX: usize = 120;

fn reviewable(text: &str) -> bool {
    text.len() <= 1024 && text.trim() == text && super::command::reviewable(text)
}

/// Validate the whole input before compacting it and again before a grant.
/// Only a shell's descriptive label can be left out of the approval text.
/// New tool options must be reviewed in the tab until we can show them.
fn permission_detail(report: &serde_json::Value) -> Option<String> {
    let tool = report.get("tool_name")?.as_str()?;
    let input = report.get("tool_input")?.as_object()?;
    let text = |key: &str| input.get(key)?.as_str().filter(|s| reviewable(s));
    match tool {
        "Bash" | "PowerShell" => {
            if !input.iter().all(|(key, value)| match key.as_str() {
                "command" => true,
                "description" => value.is_string(),
                "timeout" => value.is_u64(),
                _ => false,
            }) {
                return None;
            }
            let command = text("command")?;
            Some(match input.get("timeout") {
                Some(ms) => format!("{tool} (timeout {ms} ms): {command}"),
                None => format!("{tool}: {command}"),
            })
        },
        "Read" if input.len() == 1 => Some(format!("Read: {}", text("file_path")?)),
        _ => None,
    }
}

/// A permission detail must fit in full. Activity previews can be shortened.
pub fn tool_from_hook(json: &str) -> Option<String> {
    let report: serde_json::Value = serde_json::from_str(json).ok()?;
    if !matches!(report.get("hook_event_name")?.as_str()?, "PreToolUse" | "PermissionRequest") {
        return None;
    }
    let tool = report.get("tool_name")?.as_str()?;
    if report["hook_event_name"] == "PermissionRequest" {
        return permission_detail(&report);
    }
    let input = report.get("tool_input");
    let what = TOOL_INPUT_KEYS.iter().find_map(|key| input?.get(key)?.as_str()).filter(|w| !w.trim().is_empty());
    let line = match what {
        Some(what) => format!("{tool}: {what}"),
        None => tool.to_string(),
    };
    Some(one_line(&line))
}

/// The parts of a tool's input worth showing, most telling first.
const TOOL_INPUT_KEYS: [&str; 6] = ["command", "file_path", "url", "pattern", "path", "query"];

/// The tool a received message describes, if any.
pub fn decode_tool(message: &str) -> Option<(PaneId, String)> {
    let (pane, json) = message.split_once('\n')?;
    Some((PaneId(pane.trim().parse().ok()?), tool_from_hook(json)?))
}

/// The agent's own id for the conversation the report came from.
pub fn session_from_hook(json: &str) -> Option<String> {
    let report: serde_json::Value = serde_json::from_str(json).ok()?;
    let id = report.get("session_id")?.as_str()?;
    (!id.is_empty()).then(|| id.to_string())
}

/// The session a received message names, if any.
pub fn decode_session(message: &str) -> Option<(PaneId, String)> {
    let (pane, json) = message.split_once('\n')?;
    Some((PaneId(pane.trim().parse().ok()?), session_from_hook(json)?))
}

/// The hook's JSON cut down to what Ridge reads (a `Stop` report carries
/// Claude's whole last message). `None` if it isn't a JSON object.
pub fn compact(json: &str) -> Option<String> {
    let report: serde_json::Value = serde_json::from_str(json).ok()?;
    let mut small = serde_json::Map::new();
    for key in ["hook_event_name", "message", "session_id", "notification_type", "tool_name", "error"] {
        if let Some(value) = report.get(key) {
            small.insert(key.to_string(), value.clone());
        }
    }
    // The final Stop can report both a mode change and the turn summary.
    if report.get("agent_id").is_none()
        && let Some(mode) = report["permission_mode"].as_str().and_then(super::claude_launch::permission_mode)
    {
        small.insert("permission_mode".into(), mode.into());
    }
    if report["hook_event_name"] == "Stop" {
        if let Some(info) = super::inbox::Summary::from_stop(&report) {
            small.insert("ridge_summary".into(), serde_json::to_value(info).ok()?);
        }
        return Some(serde_json::Value::Object(small).to_string());
    }
    if report["hook_event_name"] == "PermissionRequest" && question(&report).is_none() {
        if permission_detail(&report).is_some() {
            let mut input = report["tool_input"].as_object()?.clone();
            input.remove("description");
            small.insert("tool_input".into(), input.into());
            if let Some(Lasting { label, rule }) = suggested_rule(&report) {
                small.insert(ALWAYS_KEY.to_string(), label.into());
                if let Some(rule) = rule {
                    small.insert(RULE_KEY.to_string(), rule.into());
                }
            }
        }
        return Some(serde_json::Value::Object(small).to_string());
    }
    if let Some(asked) = question(&report) {
        small.insert(QUESTION_KEY.to_string(), asked.into());
    }
    if let Some(questions) = questions_from_hook(json) {
        let kept: Vec<serde_json::Value> =
            questions.iter().map(|q| serde_json::json!({ "question": q.text, "options": q.options, "multiSelect": q.multi })).collect();
        small.insert(QUESTIONS_KEY.to_string(), kept.into());
    }
    // Of a tool's input, only the line that says what it is doing (an
    // edit's whole text would ride along otherwise).
    let mut input = serde_json::Map::new();
    for key in TOOL_INPUT_KEYS {
        if let Some(text) = report.get("tool_input").and_then(|i| i.get(key)).and_then(|v| v.as_str()) {
            input.insert(key.to_string(), text.chars().take(4 * TOOL_MAX).collect::<String>().into());
        }
    }
    if !input.is_empty() {
        small.insert("tool_input".to_string(), input.into());
    }
    report.is_object().then(|| serde_json::Value::Object(small).to_string())
}

/// The message for `pane`'s hook report.
pub fn encode(pane: &str, json: &str) -> String {
    format!("{pane}\n{json}")
}

/// A received message: the pane and what it reported.
pub fn decode(message: &str) -> Option<(PaneId, HookSignal)> {
    let (pane, json) = message.split_once('\n')?;
    Some((PaneId(pane.trim().parse().ok()?), signal_from_hook(json)?))
}

/// Whether the question in `message` is one only Ridge's list can answer
/// (it came from `ridge ask`, not from an agent with its own picker).
pub fn decode_keep(message: &str) -> bool {
    let Some((_, json)) = message.split_once('\n') else { return false };
    let report: Option<serde_json::Value> = serde_json::from_str(json).ok();
    report.is_some_and(|r| r.get(super::command::KEEP_KEY).and_then(|k| k.as_bool()) == Some(true))
}

/// The conversation that sent a report, including a mode changed inside Claude.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct HookContext {
    pub id: Option<String>,
    pub permission_mode: Option<&'static str>,
}

pub fn context(message: &str) -> HookContext {
    let Some((_, json)) = message.split_once('\n') else { return HookContext::default() };
    let Ok(report) = serde_json::from_str::<serde_json::Value>(json) else { return HookContext::default() };
    HookContext {
        id: report["session_id"].as_str().filter(|id| !id.is_empty()).map(str::to_string),
        permission_mode: report["permission_mode"].as_str().filter(|_| report.get("agent_id").is_none())
            .and_then(super::claude_launch::permission_mode),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hook(event: &str, extra: &str) -> String {
        format!(r#"{{"session_id":"s","cwd":"/tmp","hook_event_name":"{event}"{extra}}}"#)
    }

    #[test]
    fn prompt_and_tool_events_mean_working() {
        for event in ["UserPromptSubmit", "PreToolUse", "PostToolUse"] {
            assert_eq!(signal_from_hook(&hook(event, "")), Some(HookSignal::Working), "{event}");
        }
    }

    #[test]
    fn a_question_from_claude_is_a_wait_not_work() {
        let ask = hook("PreToolUse", r#","tool_name":"AskUserQuestion","tool_input":{"questions":[{"question":"What should I do\nwith them?","header":"Leftovers","options":[{"label":"Move both to Bin"}]},{"question":"And then?"}]}"#);
        let want = Some(HookSignal::Waiting("What should I do with them? (+1 more)".into()));
        assert_eq!(signal_from_hook(&ask), want);
        assert_eq!(signal_from_hook(&compact(&ask).unwrap()), want, "survives compacting");
        let one = hook("PreToolUse", r#","tool_name":"AskUserQuestion","tool_input":{"questions":[{"question":"Which one?"}]}"#);
        assert_eq!(signal_from_hook(&one), Some(HookSignal::Waiting("Which one?".into())));
        let bare = hook("PreToolUse", r#","tool_name":"AskUserQuestion""#);
        assert_eq!(signal_from_hook(&bare), Some(HookSignal::Waiting("Has a question for you".into())));
        let plan = hook("PreToolUse", r#","tool_name":"ExitPlanMode","tool_input":{"plan":"1. Do it"}"#);
        assert_eq!(signal_from_hook(&plan), Some(HookSignal::Waiting("Has a plan for you to review".into())));
        // Answering it is not a yes or no: no Allow and Deny, and the hook does not wait.
        let request = hook("PermissionRequest", r#","tool_name":"AskUserQuestion","tool_input":{"questions":[{"question":"Which one?"}]}"#);
        assert_eq!(signal_from_hook(&request), Some(HookSignal::Waiting("Which one?".into())));
        assert!(!is_permission_request(&request));
        // Once answered, it is working again.
        let done = hook("PostToolUse", r#","tool_name":"AskUserQuestion""#);
        assert_eq!(signal_from_hook(&done), Some(HookSignal::Working));
    }

    const ASK: &str = r#","tool_name":"AskUserQuestion","tool_input":{"questions":[{"question":"What should I do with them?","header":"Leftovers","multiSelect":false,"options":[{"label":"Move both to Bin (Recommended)","description":"x"},{"label":"Delete both"},{"label":"Leave them"}]},{"question":"Which toppings?","multiSelect":true,"options":[{"label":"Ham"},{"label":"Cheese"}]}]}"#;

    fn q(text: &str, options: &[&str], multi: bool) -> Question {
        Question { text: text.into(), options: options.iter().map(|o| o.to_string()).collect(), choices_only: false, multi }
    }

    #[test]
    fn compact_preserves_long_choice_values() {
        let value = "日本語".repeat(100);
        let json = hook("PreToolUse", &ASK.replace("Cheese", &value));
        let questions = questions_from_hook(&compact(&json).unwrap()).unwrap();
        assert_eq!(questions[1].options[1], value);
    }

    #[test]
    fn questions_offer_their_choices() {
        let ask = hook("PreToolUse", ASK);
        let asked = vec![
            q("What should I do with them?", &["Move both to Bin (Recommended)", "Delete both", "Leave them"], false),
            q("Which toppings?", &["Ham", "Cheese"], true),
        ];
        let want = Some(asked.clone());
        assert_eq!(questions_from_hook(&ask), want);
        assert_eq!(questions_from_hook(&compact(&ask).unwrap()), want, "survives compacting");
        assert!(waits_for_answer(&ask) && !is_permission_request(&ask));
        assert_eq!(decode_question(&encode("4", &compact(&ask).unwrap())), Some((PaneId(4), asked)));
        // Too many options to list, or nothing to pick from: only the tab can answer.
        let many = hook("PreToolUse", r#","tool_name":"AskUserQuestion","tool_input":{"questions":[{"question":"A?","options":[{"label":"1"},{"label":"2"},{"label":"3"},{"label":"4"},{"label":"5"}]}]}"#);
        let none = hook("PreToolUse", r#","tool_name":"AskUserQuestion","tool_input":{"questions":[]}"#);
        let other = hook("PreToolUse", r#","tool_name":"Bash","tool_input":{"command":"ls"}"#);
        for json in [many, none, other, hook("PostToolUse", ASK), hook("PreToolUse", r#","tool_name":"ExitPlanMode""#)] {
            assert_eq!(questions_from_hook(&json), None, "{json}");
            assert!(!waits_for_answer(&json));
        }
        assert!(waits_for_answer(&hook("PermissionRequest", r#","tool_name":"Bash""#)));
    }

    #[test]
    fn answers_go_back_beside_the_questions() {
        let answers = ["Delete both".to_string(), "Ham, Cheese".to_string()];
        assert_eq!(answers_from_word(&answers_word(&answers)), Some(answers.to_vec()));
        assert_eq!(answers_from_word("allow"), None);
        let out: serde_json::Value = serde_json::from_str(&answers_json(&hook("PreToolUse", ASK), &answers).unwrap()).unwrap();
        let o = &out["hookSpecificOutput"];
        assert_eq!((o["hookEventName"].as_str(), o["permissionDecision"].as_str()), (Some("PreToolUse"), Some("allow")));
        assert_eq!(o["updatedInput"]["answers"]["What should I do with them?"], "Delete both");
        assert_eq!(o["updatedInput"]["answers"]["Which toppings?"], "Ham, Cheese");
        assert_eq!(o["updatedInput"]["questions"][0]["header"], "Leftovers", "the questions go back as they came");
        // Not an answer to every question, or not a question at all: say nothing.
        assert_eq!(answers_json(&hook("PreToolUse", ASK), &answers[..1]), None);
        assert_eq!(answers_json(&hook("PermissionRequest", r#","tool_name":"Bash""#), &answers), None);
        assert_eq!(Answer::from_word("allow\n"), Some(Answer::Allow));
        assert_eq!((Answer::from_word("x"), Answer::Choice(1).word(), Answer::Deny.word()), (None, None, Some("deny")));
    }

    #[test]
    fn a_turn_that_ends_in_an_error_says_why() {
        let failed = |extra: &str| signal_from_hook(&compact(&hook("StopFailure", extra)).unwrap());
        assert_eq!(failed(r#","error":"rate_limit","error_details":"429""#), Some(HookSignal::Failed("Rate limit reached".into())));
        assert_eq!(failed(r#","error":"authentication_failed""#), Some(HookSignal::Failed("Not signed in".into())));
        assert_eq!(failed(r#","error":"billing_error""#), Some(HookSignal::Failed("Billing problem".into())));
        assert_eq!(failed(r#","error":"server_error""#), Some(HookSignal::Failed("Server error".into())));
        assert_eq!(failed(r#","error":"max_output_tokens""#), Some(HookSignal::Failed("Reply too long".into())));
        assert_eq!(failed(r#","error":"invalid_request""#), Some(HookSignal::Failed("Request refused".into())));
        // Anything else, or nothing said: still a failure.
        assert_eq!(failed(r#","error":"something_new""#), Some(HookSignal::Failed("Stopped with an error".into())));
        assert_eq!(failed(""), Some(HookSignal::Failed("Stopped with an error".into())));
    }

    #[test]
    fn notification_carries_claudes_message() {
        let json = hook("Notification", r#","message":"Claude needs your permission to use Bash""#);
        assert_eq!(signal_from_hook(&json), Some(HookSignal::Permission("Claude needs your permission to use Bash".into())));
        // No message: still a wait.
        assert_eq!(signal_from_hook(&hook("Notification", "")), Some(HookSignal::Notice("Needs you".into())));
    }

    #[test]
    fn the_idle_reminder_is_told_apart() {
        let json = hook("Notification", r#","message":"Claude is waiting for your input","notification_type":"idle_prompt""#);
        assert_eq!(signal_from_hook(&json), Some(HookSignal::IdleReminder("Claude is waiting for your input".into())));
        assert_eq!(signal_from_hook(&compact(&json).unwrap()), signal_from_hook(&json), "survives compacting");
    }

    #[test]
    fn a_permission_request_is_told_apart() {
        let typed = hook("Notification", r#","message":"Claude needs your permission to use Bash","notification_type":"permission_prompt""#);
        assert_eq!(signal_from_hook(&typed), Some(HookSignal::Permission("Claude needs your permission to use Bash".into())));
        // Older Claude Code sends no type: the wording tells.
        let untyped = hook("Notification", r#","message":"Claude needs your permission to use Edit""#);
        assert_eq!(signal_from_hook(&untyped), Some(HookSignal::Permission("Claude needs your permission to use Edit".into())));
        // Any other ask stays a plain wait.
        let other = hook("Notification", r#","message":"Claude has a question for you""#);
        assert_eq!(signal_from_hook(&other), Some(HookSignal::Notice("Claude has a question for you".into())));
    }

    const ASK_RULE: &str = r#"{"session_id":"s1","hook_event_name":"PermissionRequest","tool_name":"Bash","tool_input":{"command":"npm test -- auth"},"permission_suggestions":[{"type":"setMode","mode":"acceptEdits","destination":"session"},{"type":"addRules","rules":[{"toolName":"Bash","ruleContent":"npm test *"}],"behavior":"allow","destination":"localSettings"}]}"#;

    #[test]
    fn temporary_claude_permission_matches_the_entire_reviewed_request() {
        use crate::agent::grants::Grants;
        let now = std::time::Instant::now();
        let rule = |session, label: &str, detail| Lasting {
            label: label.into(), rule: Some("same".into())
        }.for_claude(Some(session), "Run tests?", detail);
        let mut grants = Grants::default();
        let original = rule("one", "Tests", Some("test a"));
        assert!(grants.grant(PaneId(1), &original, now));
        assert!(grants.allows(PaneId(1), &original, now));
        assert!(rule("", "Tests", Some("test a")).rule.is_none());
        for other in [
            rule("two", "Tests", Some("test a")),
            rule("one", "Different", Some("test a")),
            rule("one", "Tests", Some("test b")),
            rule("one", "Tests", None),
        ] {
            assert!(!grants.allows(PaneId(1), &other, now));
        }
    }
    const ASK_DIR: &str = r#"{"hook_event_name":"PermissionRequest","tool_name":"Bash","tool_input":{"command":"touch /tmp/x/a"},"permission_suggestions":[{"type":"addDirectories","directories":["/tmp/x"],"destination":"session"},{"type":"setMode","mode":"acceptEdits","destination":"session"}]}"#;
    const ASK_BARE: &str = r#"{"hook_event_name":"PermissionRequest","tool_name":"WebFetch","tool_input":{"url":"https://example.com"},"permission_suggestions":[{"type":"setMode","mode":"acceptEdits","destination":"session"}]}"#;

    #[test]
    fn a_permission_request_is_a_wait_that_names_its_tool() {
        assert_eq!(signal_from_hook(ASK_RULE), Some(HookSignal::Permission("Needs your permission to use Bash".into())));
        assert_eq!(tool_from_hook(ASK_RULE).as_deref(), Some("Bash: npm test -- auth"));
        assert!(is_permission_request(ASK_RULE));
        assert!(!is_permission_request(&hook("Stop", "")));
        assert!(!is_permission_request("junk"));
    }

    #[test]
    fn always_is_offered_only_for_a_lasting_rule() {
        let label = |json: &str| lasting(json).map(|l| l.label);
        assert_eq!(label(ASK_RULE).as_deref(), Some("Bash(npm test *) · local project settings"));
        assert_eq!(label(ASK_DIR).as_deref(), Some("access to /tmp/x · this session"));
        assert!(label(&ASK_RULE.replace("localSettings", "userSettings")).unwrap().ends_with("all projects"));
        assert!(label(&ASK_RULE.replace("localSettings", "unknown")).is_none());
        // A change of mode is too much to hand out from a list.
        assert_eq!(label(ASK_BARE), None);
        assert_eq!(label(&hook("Stop", "")), None);
        // The rule is the whole suggestion, as the request gave it.
        let rule = lasting(ASK_RULE).unwrap().rule;
        assert_eq!(rule.as_deref(), Some(r#"{"type":"addRules","rules":[{"toolName":"Bash","ruleContent":"npm test *"}],"behavior":"allow","destination":"localSettings"}"#));
        // A folder names no tool: always adds it, but nothing is matched
        // on it for an hour.
        assert_eq!(lasting(ASK_DIR).unwrap().rule, None);
        // A scope too long to show cannot be granted from the list.
        let huge = ASK_RULE.replace("npm test *", &"x".repeat(RULE_MAX));
        assert_eq!(lasting(&huge), None);
        assert_eq!(lasting(&compact(&huge).unwrap()), None);
    }

    #[test]
    fn the_answer_is_what_claude_code_expects() {
        let value = |json: &str, a| serde_json::from_str::<serde_json::Value>(&decision_json(json, a).unwrap()).unwrap();
        let allow = value(ASK_RULE, Answer::Allow);
        assert_eq!(allow["hookSpecificOutput"]["hookEventName"], "PermissionRequest");
        assert_eq!(allow["hookSpecificOutput"]["decision"], serde_json::json!({"behavior": "allow"}));
        let deny = value(ASK_RULE, Answer::Deny);
        assert_eq!(deny["hookSpecificOutput"]["decision"]["behavior"], "deny");
        assert!(deny["hookSpecificOutput"]["decision"]["message"].as_str().unwrap().contains("Ridge"));
        // Always: allow, and hand back the rule the request itself suggested.
        let always = value(ASK_RULE, Answer::Always);
        assert_eq!(always["hookSpecificOutput"]["decision"]["behavior"], "allow");
        assert_eq!(always["hookSpecificOutput"]["decision"]["updatedPermissions"], serde_json::json!([{"type":"addRules","rules":[{"toolName":"Bash","ruleContent":"npm test *"}],"behavior":"allow","destination":"localSettings"}]));
        // Nothing lasting to grant: "always" is not an answer.
        assert_eq!(decision_json(ASK_BARE, Answer::Always), None);
        assert_eq!(decision_json(&hook("Stop", ""), Answer::Allow), None);
    }

    #[test]
    fn a_permission_request_survives_the_trip() {
        let message = encode("9", &compact(ASK_DIR).unwrap());
        let dir = Lasting { label: "access to /tmp/x · this session".into(), rule: None };
        assert_eq!(decode_permission(&message), Some((PaneId(9), Some(dir))));
        let message = encode("9", &compact(ASK_RULE).unwrap());
        assert!(decode_permission(&message).unwrap().1.unwrap().rule.is_some(), "the rule rides along");
        assert_eq!(decode_permission(&encode("9", &compact(ASK_BARE).unwrap())), Some((PaneId(9), None)));
        assert_eq!(decode_permission(&encode("9", &compact(&hook("Stop", "")).unwrap())), None);
        assert_eq!(Answer::from_word("always\n"), Some(Answer::Always));
        assert_eq!(Answer::from_word("maybe"), None);
    }

    #[test]
    fn claude_card_keeps_the_end_of_a_reviewable_command() {
        let command = format!("echo {} end", "a".repeat(600));
        let ask = ASK_RULE.replace("npm test -- auth", &command);
        let wire = compact(&ask).unwrap();
        assert_eq!(tool_from_hook(&wire), Some(format!("Bash: {command}")));
        assert!(decision_json(&ask, Answer::Allow).is_some());
    }

    #[test]
    fn claude_permissions_that_cannot_be_shown_never_grant() {
        for command in ["echo a\necho b", "echo\tx", "echo \u{202e}x", "echo \u{1d173}x", "echo \u{fe0f}x", "", &"a".repeat(1100)] {
            let mut raw: serde_json::Value = serde_json::from_str(ASK_RULE).unwrap();
            raw["tool_input"]["command"] = command.into();
            assert_review_in_tab(&raw);
        }
    }

    fn assert_review_in_tab(raw: &serde_json::Value) {
        let ask = raw.to_string();
        let wire = compact(&ask).unwrap();
        assert!(serde_json::from_str::<serde_json::Value>(&wire).unwrap().get("tool_input").is_none());
        for report in [&ask, &wire] {
            assert_eq!(tool_from_hook(report), None);
            assert_eq!(decode_permission(&encode("9", report)), Some((PaneId(9), None)));
            for answer in [Answer::Allow, Answer::Always, Answer::ForNow] {
                assert_eq!(decision_json(report, answer), None);
            }
            assert!(decision_json(report, Answer::Deny).is_some());
        }
    }

    #[test]
    fn claude_permissions_require_all_execution_details() {
        use serde_json::json;
        for (tool, input) in [
            ("Edit", json!({"file_path":"notes", "old_string":"a", "new_string":"b"})),
            ("Write", json!({"file_path":"notes", "content":"first draft"})),
            ("MultiEdit", json!({"file_path":"notes"})),
            ("NotebookEdit", json!({"file_path":"notes"})),
            ("mcp__example__run", json!({"command":"example", "args":["more"]})),
            ("Unknown", json!({"command":"example"})),
            ("Read", json!({"file_path":"notes", "offset":2})),
            ("Bash", json!({"command":"npm test", "dangerouslyDisableSandbox":true})),
            ("Bash", json!({"command":"npm test", "run_in_background":true})),
            ("PowerShell", json!({"command":"npm test", "extra":false})),
            ("Bash", json!({"command":"npm test", "timeout":"invalid"})),
            ("Bash", json!({"command":"npm test", "description":{}})),
        ] {
            let mut raw: serde_json::Value = serde_json::from_str(ASK_RULE).unwrap();
            raw["tool_name"] = tool.into();
            raw["tool_input"] = input;
            assert_review_in_tab(&raw);
        }
    }

    #[test]
    fn claude_permissions_retain_the_command_and_timeout() {
        let mut raw: serde_json::Value = serde_json::from_str(ASK_RULE).unwrap();
        raw["tool_input"]["description"] = "Run tests".into();
        raw["tool_input"]["timeout"] = 5000.into();
        let ask = raw.to_string();
        for report in [&ask, &compact(&ask).unwrap()] {
            assert_eq!(tool_from_hook(report).as_deref(), Some("Bash (timeout 5000 ms): npm test -- auth"));
            assert!(lasting(report).is_some());
            assert!(decision_json(report, Answer::Allow).is_some());
        }
        let read = serde_json::json!({"hook_event_name":"PermissionRequest", "tool_name":"Read", "tool_input":{"file_path":"notes"}});
        assert_eq!(tool_from_hook(&compact(&read.to_string()).unwrap()).as_deref(), Some("Read: notes"));
    }

    #[test]
    fn claude_rule_must_be_shown_whole_for_a_lasting_grant() {
        for rule in [r"npm\ntest *", "npm\u{200b} test *", &"a".repeat(1500)] {
            let ask = ASK_RULE.replace("npm test *", rule);
            assert!(lasting(&compact(&ask).unwrap()).is_none());
            assert!(decision_json(&ask, Answer::Always).is_none());
            assert!(decision_json(&ask, Answer::Allow).is_some());
        }
    }

    #[test]
    fn the_tool_being_used_is_described() {
        let bash = hook("PreToolUse", r#","tool_name":"Bash","tool_input":{"command":"cargo test --lib","description":"Run tests"}"#);
        assert_eq!(tool_from_hook(&bash).as_deref(), Some("Bash: cargo test --lib"));
        let edit = hook("PreToolUse", r#","tool_name":"Edit","tool_input":{"file_path":"/Users/me/ridge/src/auth.rs","old_string":"a","new_string":"b"}"#);
        assert_eq!(tool_from_hook(&edit).as_deref(), Some("Edit: /Users/me/ridge/src/auth.rs"));
        let fetch = hook("PreToolUse", r#","tool_name":"WebFetch","tool_input":{"url":"https://example.com/x","prompt":"read"}"#);
        assert_eq!(tool_from_hook(&fetch).as_deref(), Some("WebFetch: https://example.com/x"));
        // No input worth showing: just the tool.
        let other = hook("PreToolUse", r#","tool_name":"TodoWrite","tool_input":{"todos":[]}"#);
        assert_eq!(tool_from_hook(&other).as_deref(), Some("TodoWrite"));
        assert_eq!(tool_from_hook(&hook("Stop", "")), None);
    }

    #[test]
    fn tool_descriptions_are_one_safe_line() {
        let long = hook("PreToolUse", &format!(r#","tool_name":"Bash","tool_input":{{"command":"echo {}"}}"#, "x".repeat(500)));
        let shown = tool_from_hook(&long).unwrap();
        assert_eq!(shown.chars().count(), TOOL_MAX);
        assert!(shown.ends_with('…'));
        let multi = hook("PreToolUse", r#","tool_name":"Bash","tool_input":{"command":"cd /tmp\nrm -rf x\u001b[31m"}"#);
        assert_eq!(tool_from_hook(&multi).as_deref(), Some("Bash: cd /tmp rm -rf x[31m"));
        // It survives the trip through `ridge hook`.
        let bash = hook("PreToolUse", r#","tool_name":"Bash","tool_input":{"command":"ls"}"#);
        assert_eq!(tool_from_hook(&compact(&bash).unwrap()).as_deref(), Some("Bash: ls"));
    }

    #[test]
    fn stop_and_session_end() {
        assert_eq!(signal_from_hook(&hook("Stop", r#","stop_hook_active":false"#)), Some(HookSignal::Finished));
        assert_eq!(signal_from_hook(&hook("SessionEnd", "")), Some(HookSignal::Ended));
    }

    #[test]
    fn unknown_events_and_junk_are_ignored() {
        assert_eq!(signal_from_hook(&hook("PreCompact", "")), None);
        assert_eq!(signal_from_hook("not json"), None);
        assert_eq!(signal_from_hook("{}"), None);
    }

    #[test]
    fn compact_keeps_the_meaning_and_drops_the_bulk() {
        let big = hook("Stop", &format!(r#","last_assistant_message":"{}""#, "x".repeat(100_000)));
        let small = compact(&big).unwrap();
        assert!(small.len() < 1500);
        let Some(HookSignal::Summary(info)) = signal_from_hook(&small) else { panic!() };
        assert_eq!(info.text.chars().count(), 1200);
        let ask = compact(&hook("Notification", r#","message":"Allow?""#)).unwrap();
        assert_eq!(signal_from_hook(&ask), Some(HookSignal::Notice("Allow?".into())));
        assert_eq!(compact("junk"), None);
    }

    #[test]
    fn stop_keeps_the_restore_mode_and_inbox_question_together() {
        let report = hook("Stop", r#","permission_mode":"plan","last_assistant_message":"Should I publish the preview?""#);
        let small = compact(&report).unwrap();
        let session = context(&encode("1", &small));
        assert_eq!(session.id.as_deref(), Some("s"));
        assert_eq!(session.permission_mode, Some("plan"));
        let Some(HookSignal::Summary(info)) = signal_from_hook(&small) else { panic!() };
        assert_eq!(info.suggestion.as_deref(), Some("Should I publish the preview?"));
    }

    #[test]
    fn a_subagent_cannot_change_the_main_sessions_restore_mode() {
        let mode = |extra: &str| {
            let json = hook("PreToolUse", extra);
            context(&encode("1", &compact(&json).unwrap())).permission_mode
        };
        assert_eq!(mode(r#","permission_mode":"plan""#), Some("plan"));
        assert_eq!(mode(r#","permission_mode":"plan","agent_id":"worker""#), None);
        assert_eq!(mode(r#","permission_mode":"arbitrary""#), None);
    }

    #[test]
    fn the_session_id_survives_compacting() {
        let json = r#"{"session_id":"abc-123","cwd":"/tmp","hook_event_name":"Stop","last_assistant_message":"long"}"#;
        assert_eq!(session_from_hook(json).as_deref(), Some("abc-123"));
        let small = compact(json).unwrap();
        assert_eq!(decode_session(&encode("4", &small)), Some((PaneId(4), "abc-123".to_string())));
        assert_eq!(decode_session(&encode("4", r#"{"hook_event_name":"Stop"}"#)), None);
        assert_eq!(session_from_hook(r#"{"session_id":""}"#), None);
    }

    #[test]
    fn message_round_trips() {
        let json = hook("Stop", "");
        assert_eq!(decode(&encode("42", &json)), Some((PaneId(42), HookSignal::Finished)));
    }

    #[test]
    fn bad_messages_are_dropped() {
        assert_eq!(decode(""), None);
        assert_eq!(decode("42"), None);
        assert_eq!(decode(&encode("not-a-number", &hook("Stop", ""))), None);
        assert_eq!(decode(&encode("42", "junk")), None);
    }
}
