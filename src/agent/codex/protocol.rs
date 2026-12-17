//! Only these fields leave the relay, including a bounded final message.
//! Raw prompts, tool
//! results, authentication messages and transcript paths stay with Codex.
use crate::agent::{
    grants::Grants,
    hooks::{HookSignal, Lasting, Question},
    status::PaneStatus,
    usage::{Limit, Usage},
};
use crate::{events::Reply, pane::PaneId};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::time::Instant;

#[derive(Deserialize, Serialize, Debug)]
pub struct Report {
    pub thread: String,
    pub event: Event,
}

/// Treat a missing or unrecognised access level as a reason to review
/// the command in the native UI. A suggested prefix is not an access level.
#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
pub enum CommandAccess {
    Default,
    Elevated,
    #[default]
    Unknown,
}

impl CommandAccess {
    pub fn prompt(self, cancels: bool) -> String {
        let mut text = String::from(match self {
            Self::Default => "Allow with Codex’s default permissions?",
            Self::Elevated => "Elevated access requested outside the sandbox.",
            Self::Unknown => "Codex didn’t specify sandbox access. Review in the tab.",
        });
        if cancels {
            text.push_str(" Deny cancels this turn.");
        }
        text
    }
}

#[derive(Deserialize, Serialize, Debug)]
pub enum Event {
    Ready,
    Started {
        cwd: Option<String>,
    },
    Title(Option<String>),
    Working,
    Idle,
    Finished,
    Summary {
        info: crate::agent::inbox::Summary,
        direct: bool,
    },
    Delivery {
        ticket: u64,
        accepted: bool,
    },
    Failed(String),
    Waiting(String),
    Patch(String),
    Permission {
        #[serde(default)]
        access: CommandAccess,
        #[serde(default)]
        deny_cancels: bool,
        detail: String,
        always: Option<Lasting>,
    },
    Questions(Vec<Question>),
    Usage(Usage),
    Ended,
}

impl Event {
    pub(crate) fn expects_reply(&self) -> bool {
        matches!(
            self,
            Self::Permission { .. }
                | Self::Patch(_)
                | Self::Questions(_)
                | Self::Summary { direct: true, .. }
        )
    }
}

impl Report {
    pub fn decode(message: &str) -> Option<(crate::pane::PaneId, Self)> {
        let (id, data) = message.split_once("\ncodex-v1 ")?;
        let report: Self = serde_json::from_str(data).ok()?;
        let before_thread =
            report.thread.is_empty() && matches!(report.event, Event::Ready | Event::Ended);
        if !before_thread && !crate::agent::valid_session_id(&report.thread) {
            return None;
        }
        Some((crate::pane::PaneId(id.parse().ok()?), report))
    }
}

pub fn tokens(usage: &mut Usage, data: &Value) {
    let used = data["last"]["totalTokens"].as_u64();
    usage.context_pct = used
        .zip(data["modelContextWindow"].as_u64().filter(|n| *n > 0))
        .map(|(n, limit)| ((n as f64 * 100.0 / limit as f64).round().min(100.0)) as u8);
    usage.total_tokens = data["total"]["totalTokens"].as_u64();
}

pub fn limits(usage: &mut Usage, data: &Value) -> bool {
    if data["limitId"].as_str().is_some_and(|id| id != "codex") {
        return false;
    }
    let mut updated = false;
    for window in [&data["primary"], &data["secondary"]] {
        let Some(pct) = window["usedPercent"].as_f64() else {
            continue;
        };
        let limit = Some(Limit {
            used_pct: pct.clamp(0.0, 100.0) as u8,
            resets_at: window["resetsAt"].as_u64(),
        });
        match window["windowDurationMins"].as_u64() {
            Some(300) => usage.five_hour = limit,
            Some(10080) => usage.seven_day = limit,
            _ => continue,
        }
        updated = true;
    }
    updated
}

impl Report {
    /// Only an explicit open can change this pane's conversation. Late
    /// reports from the last turn must never withdraw a newer request.
    pub fn apply(
        self,
        now: Instant,
        status: &mut PaneStatus,
        grants: &Grants,
        pane: PaneId,
        reply: Option<Reply>,
    ) -> bool {
        if self.thread.is_empty() {
            if matches!(self.event, Event::Ready | Event::Ended) {
                status.codex_ready(matches!(self.event, Event::Ready));
            }
            return false;
        }
        if let Event::Started { cwd } = self.event {
            if status.agent().is_none_or(|name| name == "codex") {
                status.begin_codex(now, self.thread, cwd);
            }
            return false;
        }
        if !status.codex_connected() || status.session() != Some(&self.thread) {
            return false;
        }
        let signal = match self.event {
            Event::Ready => return false,
            Event::Started { .. } => unreachable!(),
            Event::Idle => {
                status.on_hook(now, HookSignal::Working);
                status.on_interrupt();
                return false;
            }
            Event::Title(name) => {
                status.set_session_title(name.and_then(|s| crate::agent::command::name_of(&s)));
                return false;
            }
            Event::Working => HookSignal::Working,
            Event::Failed(reason) => HookSignal::Failed(reason),
            Event::Finished => HookSignal::Finished,
            Event::Delivery { .. } => return false,
            Event::Summary { mut info, direct } => {
                info.bound();
                let started = status.on_hook(now, HookSignal::Summary(info));
                if direct {
                    status.offer_followup(reply);
                }
                return started;
            }
            Event::Waiting(message) => HookSignal::Waiting(message),
            Event::Patch(detail) => {
                let Some(reply) = reply else {
                    return false;
                };
                status.set_tool(detail);
                let started = status.on_permission_request(
                    now,
                    "Review the diff in Codex to approve these changes.".into(),
                    None,
                );
                status.require_tab_review();
                status.attach_reply(reply);
                return started;
            }
            Event::Ended => HookSignal::Ended,
            Event::Usage(mut usage) => {
                if !crate::agent::usage::has_limits(&usage)
                    && let Some(previous) = status.usage()
                {
                    usage.five_hour = previous.five_hour;
                    usage.seven_day = previous.seven_day;
                }
                status.set_usage(usage);
                return false;
            }
            Event::Permission {
                access,
                deny_cancels,
                detail,
                always,
            } => {
                let Some(reply) = reply else {
                    return false;
                };
                // Bind the opaque key to exactly what Ridge displayed. A
                // socket client cannot reuse it with a different command.
                use crate::agent::command::reviewable as displayable;
                if !displayable(&detail)
                    || detail.len() > 1024
                    || always.as_ref().is_some_and(|l| !displayable(&l.label))
                {
                    return false;
                }
                let message = access.prompt(deny_cancels);
                if access != CommandAccess::Default {
                    status.set_tool(detail);
                    let started = status.on_permission_request(now, message, None);
                    status.require_tab_review();
                    status.attach_reply(reply);
                    return started;
                }
                let always = always.map(|mut lasting| {
                    if let Some(key) = lasting.rule.take().filter(|key| !key.is_empty()) {
                        lasting.rule = Some(
                            serde_json::json!([
                                "codex",
                                self.thread,
                                message,
                                detail,
                                lasting.label,
                                key
                            ])
                            .to_string(),
                        );
                    }
                    lasting
                });
                if always
                    .as_ref()
                    .is_some_and(|rule| grants.allows(pane, rule, now))
                {
                    if reply.send("allow") {
                        status.on_hook(now, HookSignal::Working);
                    }
                    return false;
                }
                status.set_tool(detail);
                let started = status.on_permission_request(now, message, always);
                status.attach_reply(reply);
                return started;
            }
            Event::Questions(questions) => {
                let Some(reply) = reply else {
                    return false;
                };
                if questions.is_empty() {
                    return false;
                }
                let waiting = status.waiting_since().is_some();
                let started = status.on_question(now, questions) && !waiting;
                status.attach_reply(reply);
                return started;
            }
        };
        status.on_hook(now, signal)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn context_is_for_one_request_tokens_for_all_turns_and_limits_for_this_provider() {
        let mut u = Usage::default();
        tokens(
            &mut u,
            &json!({"last":{"totalTokens":3000},"total":{"totalTokens":24000},"modelContextWindow":10000}),
        );
        assert_eq!(u.context_pct, Some(30));
        assert_eq!(u.total_tokens, Some(24000));
        assert_eq!(
            crate::agent::usage::usage_line(&u).unwrap(),
            "ctx 30% · 24.0k tokens"
        );
        assert!(!limits(
            &mut u,
            &json!({"limitId":"other","primary":{"windowDurationMins":300,"usedPercent":100}})
        ));
        assert!(limits(
            &mut u,
            &json!({"limitId":"codex","primary":{"windowDurationMins":10080,"usedPercent":30,"resetsAt":2000},"secondary":{"windowDurationMins":300,"usedPercent":7}})
        ));
        assert_eq!(
            u.seven_day,
            Some(Limit {
                used_pct: 30,
                resets_at: Some(2000)
            })
        );
        assert_eq!(
            u.five_hour,
            Some(Limit {
                used_pct: 7,
                resets_at: None
            })
        );
        tokens(
            &mut u,
            &json!({"last":{"totalTokens":2},"modelContextWindow":0}),
        );
        assert_eq!(u.context_pct, None);
    }
}
