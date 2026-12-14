//! Read-only program status (OSC 7501). A dialog may have its own id
//! while the parent task keeps running. No terminal text is a reply route.
use super::Provider;
use base64::{
    Engine,
    engine::general_purpose::{STANDARD, STANDARD_NO_PAD},
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum State {
    Idle,
    Working,
    Done,
    Error,
    Blocked(&'static str),
    Clear,
}

impl State {
    fn priority(self) -> u8 {
        match self {
            Self::Clear => 0,
            Self::Idle => 1,
            Self::Working => 2,
            Self::Done => 3,
            Self::Error => 4,
            Self::Blocked(_) => 5,
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub struct Report {
    provider: Option<Provider>,
    id: String,
    state: State,
}

fn segment(name: &str) -> bool {
    (1..=32).contains(&name.len())
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_.+-".contains(&b))
}

// Validate optional free text but keep it out of lock-screen notifications.
fn valid_text(value: &str, max: usize) -> bool {
    let decoder = if value.ends_with('=') {
        STANDARD
    } else {
        STANDARD_NO_PAD
    };
    value.len() <= max.div_ceil(3) * 4
        && decoder.decode(value).is_ok_and(|bytes| {
            bytes.len() <= max
                && std::str::from_utf8(&bytes).is_ok_and(|text| !text.chars().any(char::is_control))
        })
}

impl Report {
    pub(super) fn parse(body: &str) -> Option<Self> {
        let (mut app, mut id, mut state, mut kind) = (None, None, "", "");
        for part in body.split(':') {
            let Some((key, value)) = part.split_once('=') else {
                continue;
            };
            let value = value.trim();
            match key.trim() {
                "app" => app = Some(value),
                "id" => id = Some(value),
                "state" => state = value,
                "kind" => kind = value,
                "msg" if !valid_text(value, 2048) => return None,
                "title" if !valid_text(value, 192) => return None,
                _ => {}
            }
        }
        let state = match state {
            "working" => State::Working,
            "idle" => State::Idle,
            "done" => State::Done,
            "error" => State::Error,
            "clear" => State::Clear,
            "blocked" => State::Blocked(match kind {
                "permission" => "Waiting for approval in the tab",
                "question" if app == Some("claude-code") => {
                    "Answer in Claude’s tab. For choices in Needs You, check ridge claude status."
                }
                "question" => "Waiting for an answer in the tab",
                "auth" => "Waiting for sign-in",
                _ => "Needs your attention",
            }),
            _ => return None,
        };
        let provider = match app {
            Some("claude-code") => Some(Provider::Claude),
            Some("codex") => Some(Provider::Codex),
            None if state == State::Clear => None,
            _ => return None,
        };
        if id.is_some_and(|s| {
            s.len() > 128 || s.split('/').count() > 8 || !s.split('/').all(segment)
        }) {
            return None;
        }
        Some(Self {
            provider,
            state,
            id: id.unwrap_or_default().to_owned(),
        })
    }
}

#[derive(Default)]
pub(super) struct Records(Vec<Report>);

impl Records {
    pub fn active(&self) -> bool {
        !self.0.is_empty()
    }

    pub fn reset(&mut self) {
        self.0.clear();
    }

    pub fn update(&mut self, foreground: &str, report: Report) -> Option<State> {
        if report
            .provider
            .is_some_and(|provider| provider.program() != foreground)
        {
            return None;
        }
        let clear = report.state == State::Clear;
        let before = self.0.len();
        self.0.retain(|old| {
            let child = report.id.is_empty()
                || old
                    .id
                    .strip_prefix(&report.id)
                    .is_some_and(|rest| rest.starts_with('/'));
            old.id != report.id && !(clear && child)
        });
        if !clear {
            if self.0.len() >= 64 {
                self.0.remove(0);
            }
            self.0.push(report);
        } else if self.0.len() == before {
            return None;
        }
        Some(
            self.0
                .iter()
                .map(|r| r.state)
                .max_by_key(|s| s.priority())
                .unwrap_or(State::Clear),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent::status::{Mark, PaneStatus, Status};
    use std::time::{Duration, Instant};

    fn report(body: &str) -> Report {
        Report::parse(body).unwrap()
    }

    #[test]
    fn a_claude_question_with_only_status_explains_how_to_check_the_addon() {
        let mut pane = PaneStatus::default();
        pane.set_agent(Some("claude".into()));
        assert!(pane.on_program(Instant::now(), report("app=claude-code:state=blocked:kind=question")));
        assert!(pane.ask().unwrap().contains("ridge claude status"));
        assert!(!pane.answerable() && pane.request_id().is_none());
    }

    #[test]
    fn named_codex_dialog_blocks_then_restores_the_parent() {
        let t = Instant::now();
        let mut pane = PaneStatus::default();
        pane.set_agent(Some("codex".into()));
        pane.on_program(t, report("state=working:app=codex"));
        assert_eq!(pane.status(t + Duration::from_secs(600)), Status::Working);
        assert!(pane.on_program(
            t,
            report("state=blocked:app=codex:kind=permission:id=dialog")
        ));
        assert!(!pane.on_program(t, report("state=working:app=codex")));
        assert_eq!(pane.ask(), Some("Waiting for approval in the tab"));
        assert!(!pane.answerable() && pane.request_id().is_none());
        assert!(!pane.on_bell(t));
        pane.on_output(t + Duration::from_secs(2), 50_000);
        assert_eq!(pane.status(t), Status::Waiting);
        pane.on_program(t, report("state=clear:id=dialog"));
        assert_eq!(pane.status(t), Status::Working);
        assert!(pane.on_program(t, report("state=done:app=codex")));
        assert_eq!(pane.mark(), Mark::Done);
        pane.on_program(t, report("state=clear"));
        assert_eq!(pane.status(t), Status::Idle);
        assert!(!pane.codex_connected());
    }

    #[test]
    fn status_can_never_replace_a_hook_offer_or_identify_the_foreground_program() {
        let t = Instant::now();
        let mut pane = PaneStatus::default();
        let blocked = || report("app=claude-code:state=blocked:kind=auth:msg=SGVsbG8=");
        assert!(!pane.on_program(t, blocked()));
        assert_eq!(pane.status(t), Status::Shell);
        pane.set_agent(Some("claude".into()));
        assert!(!pane.on_program(t, report("app=codex:state=blocked")));
        assert!(pane.on_program(t, blocked()));
        assert_eq!(pane.ask(), Some("Waiting for sign-in"));
        assert!(!pane.on_permission_request(t, "Run tests?".into(), None));
        let id = pane.request_id().unwrap();
        for signal in [
            "state=clear",
            "state=idle:app=claude-code",
            "state=error:app=claude-code",
        ] {
            assert!(!pane.on_program(t, report(signal)));
            assert_eq!(pane.request_id(), Some(id));
        }
        assert_eq!(pane.ask(), Some("Run tests?"));
    }

    #[test]
    fn malformed_status_is_ignored() {
        for body in [
            "state=wrong:app=codex",
            "app=codex:state=idle:id=bad//id",
            "app=codex:state=blocked:msg=Cg==",
            "app=codex:state=error:msg=!",
            "state=blocked",
        ] {
            assert!(Report::parse(body).is_none());
        }
    }
}
