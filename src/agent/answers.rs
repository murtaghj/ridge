//! Deliver only the answer meant for the request the user saw.

use std::time::Instant;

use super::grants::Grants;
use super::hooks::{Answer, HookSignal, answers_word};
use super::status::{PaneStatus, RequestId};
use crate::pane::PaneId;

pub enum Response {
    Button(Answer),
    Text(String),
}

pub struct Submission {
    pub pane: PaneId,
    pub request: RequestId,
    pub response: Response,
}

impl Submission {
    /// A replacement can arrive between drawing the list and dispatching
    /// a click, including while the pane moves between windows.
    pub fn apply(&self, status: &mut PaneStatus, grants: &mut Grants, now: Instant) {
        if status.request_id() != Some(self.request) {
            return;
        }
        let kept = status.question_is_kept();
        let mut grant = None;
        let (word, attempted) = match &self.response {
            Response::Button(answer) if status.answerable() => {
                if status.answer_policy() == super::status::AnswerPolicy::ReviewInTab
                    && *answer != Answer::Deny
                {
                    return;
                }
                let Some(word) = answer.word() else { return };
                if *answer == Answer::Always && status.always().is_none() {
                    return;
                }
                if *answer == Answer::ForNow {
                    let Some(lasting) = status
                        .always()
                        .filter(|l| l.rule.as_ref().is_some_and(|r| !r.is_empty()))
                    else {
                        return;
                    };
                    let mut grant_for_tab = lasting.clone();
                    // Codex saves a prefix for Always, but a temporary
                    // grant applies only to the exact command and cwd.
                    if status.codex_connected()
                        && let Some(detail) = status.asking_for()
                    {
                        grant_for_tab.label = detail.to_owned();
                    }
                    grant = Some(grant_for_tab);
                }
                (word.to_string(), None)
            }
            response => {
                let picked = match response {
                    Response::Text(text) => status.pick_text(text),
                    Response::Button(answer) => status.pick(*answer),
                };
                // A tick or the next question still needs input.
                let Some(answers) = picked else { return };
                (answers_word(&answers), Some(answers.join(" · ")))
            }
        };
        let delivered = status.take_reply().is_some_and(|reply| reply.send(&word));
        if delivered {
            if let Some(lasting) = grant {
                grants.grant(self.pane, &lasting, now);
            }
            if kept {
                status.question_answered();
            } else {
                status.on_hook(now, HookSignal::Working);
            }
        } else if kept {
            let value = attempted.unwrap_or_default();
            let message = format!(
                "Answer not delivered. The script stopped waiting. Your answer was “{value}”."
            );
            status.on_hook(now, HookSignal::Failed(message));
        } else {
            // An agent can still handle the prompt in its own terminal.
            status.on_key();
        }
    }
}
