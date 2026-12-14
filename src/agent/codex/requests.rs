//! Match a single app-server request to a Ridge reply. Keep the native
//! prompt for requests the compact UI cannot describe faithfully.
use super::{CommandAccess, Event};
use crate::agent::hooks::{self, Lasting, Question};
use serde_json::{Value, json};

struct Field {
    id: String,
    values: Vec<(String, String)>,
    choices_only: bool,
}

pub(super) struct Request {
    pub id: Value,
    pub thread: String,
    pub item: String,
    decision: Decision,
}
enum Decision {
    ReviewInTab(&'static str),
    Permission(Option<Value>, &'static str),
    Questions(Vec<Field>),
}

use crate::agent::command::displayable as visible;

pub(super) fn file_changes(changes: &[Value]) -> Option<String> {
    let mut details = Vec::new();
    let mut size = 0;
    for change in changes {
        let path = change["path"].as_str().filter(|s| visible(s))?;
        let kind = &change["kind"];
        let op = match kind["type"].as_str()? {
            "add" => "Create",
            "delete" => "Delete",
            "update" => "Edit",
            _ => return None,
        };
        let mut description = format!("{op} {}", json!(path));
        if let Some(dest) = kind["move_path"].as_str().or(kind["movePath"].as_str()) {
            if !visible(dest) {
                return None;
            }
            description.push_str(&format!(" and move to {}", json!(dest)));
        }
        size += description.len();
        if size > 1024 {
            return None;
        }
        details.push(description);
    }
    Some(details.join(" · "))
}

impl Request {
    pub fn parse(
        method: &str,
        id: &Value,
        p: &Value,
        files: Option<&str>,
    ) -> Option<(Event, Self)> {
        if !id.is_string() && !id.is_number() {
            return None;
        }
        let thread = p["threadId"].as_str()?.to_owned();
        let item = p["itemId"].as_str()?.to_owned();
        let (event, decision) = match method {
            "item/commandExecution/requestApproval" => command(p, &thread)?,
            "item/fileChange/requestApproval" if p["grantRoot"].is_null() => {
                let files = files.filter(|s| visible(s) && s.len() <= 1024)?;
                (
                    Event::Patch(files.to_string()),
                    Decision::ReviewInTab("decline"),
                )
            }
            "item/tool/requestUserInput" => questions(p)?,
            _ => return None,
        };
        Some((
            event,
            Self {
                id: id.clone(),
                thread,
                item,
                decision,
            },
        ))
    }

    pub fn response(&self, word: &str) -> Option<Value> {
        let result = match &self.decision {
            Decision::ReviewInTab(negative) => {
                if word.trim() != "deny" {
                    return None;
                }
                json!({"decision":negative})
            }
            Decision::Permission(amendment, negative) => {
                let decision = match word.trim() {
                    "allow" => json!("accept"),
                    "deny" => json!(negative),
                    "always" => amendment.clone()?,
                    _ => return None,
                };
                json!({"decision":decision})
            }
            Decision::Questions(fields) => {
                let typed = hooks::answers_from_word(word)?;
                if typed.len() != fields.len() {
                    return None;
                }
                let mut answers = serde_json::Map::new();
                for (f, text) in fields.iter().zip(typed) {
                    let value = match f.values.iter().find(|(label, _)| label == &text) {
                        Some((_, v)) => v.as_str(),
                        None if f.choices_only => return None,
                        None => text.as_str(),
                    };
                    answers.insert(f.id.clone(), json!({"answers":[value]}));
                }
                json!({"answers":answers})
            }
        };
        Some(json!({"id":self.id,"result":result}))
    }
}

fn command(p: &Value, thread: &str) -> Option<(Event, Decision)> {
    let cmd = p["command"].as_str()?;
    let cwd = p["cwd"].as_str()?;
    if p.get("kind").is_some_and(|k| k != "command")
        || !visible(cmd)
        || !visible(cwd)
        || !p["additionalPermissions"].is_null()
        || !p["networkApprovalContext"].is_null()
        || !p["proposedNetworkPolicyAmendments"].is_null()
        || (!p["environmentId"].is_null() && p["environmentId"] != "local")
    {
        return None;
    }
    let available = match &p["availableDecisions"] {
        Value::Null => None,
        Value::Array(decisions) => Some(decisions),
        _ => return None,
    };
    if available.is_some_and(|a| !a.contains(&json!("accept"))) {
        return None;
    }
    // Codex 0.177.3 normally omits this field. Never infer authority
    // from the reason, command, prefix or the session's sandbox mode.
    let access = match p["sandboxPermissions"].as_str() {
        Some("use_default") => CommandAccess::Default,
        Some("require_escalated") => CommandAccess::Elevated,
        _ => CommandAccess::Unknown,
    };
    let negative = if available.is_none_or(|a| a.contains(&json!("decline"))) {
        "decline"
    } else if available.is_some_and(|a| a.contains(&json!("cancel"))) {
        "cancel"
    } else {
        return None;
    };
    let reason = match &p["reason"] {
        Value::Null => None,
        Value::String(s) if visible(s) => Some(s.as_str()),
        _ => return None,
    };
    let mut detail = format!("{cmd}  ·  in {cwd}");
    if let Some(why) = reason {
        detail.push_str(&format!("  ·  Reason: {why}"));
    }
    if detail.len() > 1024 {
        return None;
    }
    let deny_cancels = negative == "cancel";
    if access != CommandAccess::Default {
        return Some((
            Event::Permission {
                access,
                deny_cancels,
                detail,
                always: None,
            },
            Decision::ReviewInTab(negative),
        ));
    }
    let mut amendment = None;
    let mut always = None;
    if let Some(prefix) = p["proposedExecpolicyAmendment"].as_array()
        && !prefix.is_empty()
        && prefix.iter().all(|v| v.as_str().is_some_and(visible))
    {
        let proposed = json!({"acceptWithExecpolicyAmendment":{"execpolicy_amendment":prefix}});
        let label = format!("command prefix {}", Value::Array(prefix.clone()));
        if label.len() <= 160 && available.is_none_or(|a| a.contains(&proposed)) {
            amendment = Some(proposed);
            let rule = json!([
                "codex",
                thread,
                cwd,
                cmd,
                prefix,
                reason,
                p["sandboxPermissions"]
            ])
            .to_string();
            always = Some(Lasting {
                label,
                rule: Some(rule),
            });
        }
    }
    Some((
        Event::Permission {
            access,
            deny_cancels,
            detail,
            always,
        },
        Decision::Permission(amendment, negative),
    ))
}

fn questions(p: &Value) -> Option<(Event, Decision)> {
    let input = p["questions"].as_array()?;
    if input.is_empty() || input.len() > 16 {
        return None;
    }
    let mut fields: Vec<Field> = Vec::new();
    let mut questions = Vec::new();
    for q in input {
        let id = q["id"].as_str()?.to_owned();
        let text = q["question"].as_str()?;
        if !visible(text)
            || text.chars().count() > hooks::QUESTION_MAX
            || q["isSecret"].as_bool().unwrap_or(false)
            || id.is_empty()
            || fields.iter().any(|f| f.id == id)
        {
            return None;
        }
        let mut values: Vec<(String, String)> = Vec::new();
        let mut options = Vec::new();
        for o in q["options"].as_array().into_iter().flatten() {
            let label = o["label"].as_str()?;
            if !visible(label) || options.len() >= hooks::CHOICES_MAX {
                return None;
            }
            let shown = match o["description"]
                .as_str()
                .filter(|v| !v.is_empty() && *v != label)
            {
                Some(description) => format!("{label} — {description}"),
                None => label.to_owned(),
            };
            if !visible(&shown)
                || options.contains(&shown)
                || values.iter().any(|(_, v)| v == label)
            {
                return None;
            }
            values.push((shown.clone(), label.to_owned()));
            options.push(shown);
        }
        let choices_only = !options.is_empty() && q["isOther"] != true;
        fields.push(Field {
            id,
            values,
            choices_only,
        });
        questions.push(Question {
            text: text.to_owned(),
            options,
            choices_only,
            multi: false,
        });
    }
    Some((Event::Questions(questions), Decision::Questions(fields)))
}

#[cfg(test)]
mod tests {
    use super::*;
    fn command_request() -> Value {
        json!({"threadId":"first","itemId":"one","environmentId":"local","sandboxPermissions":"use_default","command":"cargo test","cwd":"/tmp",
     "proposedExecpolicyAmendment":["cargo","test"],
     "availableDecisions":["accept",{"acceptWithExecpolicyAmendment":{"execpolicy_amendment":["cargo","test"]}},"cancel"]})
    }
    fn parse(p: &Value) -> Option<(Event, Request)> {
        Request::parse("item/commandExecution/requestApproval", &json!(10), p, None)
    }
    #[test]
    fn unclear_or_elevated_access_never_approves_even_with_a_suggested_rule() {
        for scope in [
            None,
            Some(json!(null)),
            Some(json!("require_escalated")),
            Some(json!("future")),
            Some(json!({})),
        ] {
            let mut p = command_request();
            p.as_object_mut().unwrap().remove("sandboxPermissions");
            if let Some(value) = scope {
                p["sandboxPermissions"] = value;
            }
            p["reason"] = json!("Run tests");
            let (
                Event::Permission {
                    access,
                    detail,
                    always: None,
                    ..
                },
                request,
            ) = parse(&p).unwrap()
            else {
                panic!("expected review without any lasting rule");
            };
            if p["sandboxPermissions"] == "require_escalated" {
                assert!(access.prompt(true).contains("Elevated"));
            } else {
                assert!(access.prompt(true).contains("didn’t specify"));
            }
            assert!(detail.contains("Run tests"));
            assert!(request.response("allow").is_none());
            assert!(request.response("always").is_none());
            assert_eq!(
                request.response("deny").unwrap()["result"]["decision"],
                "cancel"
            );
        }
    }

    #[test]
    fn commands_keep_the_reason_and_different_authority_invalidates_a_grant() {
        let mut p = command_request();
        let (
            Event::Permission {
                always: Some(base), ..
            },
            _,
        ) = parse(&p).unwrap()
        else {
            panic!()
        };
        p["reason"] = json!("Check the release build.");
        let (
            Event::Permission {
                access,
                detail,
                always: Some(with_reason),
                ..
            },
            _,
        ) = parse(&p).unwrap()
        else {
            panic!()
        };
        assert_eq!(access, CommandAccess::Default);
        assert!(detail.contains("Check the release build."));
        assert_ne!(base.rule, with_reason.rule);
        p["reason"] = json!("hidden\nreason");
        assert!(parse(&p).is_none());
    }

    #[test]
    fn no_free_text_for_a_fixed_set_of_choices() {
        let p = json!({"threadId":"test","itemId":"i","questions":[
            {"id":"target","question":"Where?","isOther":false,"options":[{"label":"Local"}]}
        ]});
        let (_, r) = Request::parse("item/tool/requestUserInput", &json!(2), &p, None).unwrap();
        assert!(
            r.response(&hooks::answers_word(&["Unlisted".into()]))
                .is_none()
        );
    }
    #[test]
    fn multiple_questions_keep_order_and_send_labels_or_literal_text() {
        let mut params = json!({"threadId":"test","itemId":"i","questions":[
            {"id":"env","question":"Where?","options":[{"label":"Staging","description":"Preview only"}]},
            {"id":"name","question":"Name?"}
        ]});
        let parse = |p: &Value| Request::parse("item/tool/requestUserInput", &json!(2), p, None);
        let (Event::Questions(q), r) = parse(&params).unwrap() else {
            panic!()
        };
        assert!(q[1].options.is_empty());
        assert!(r.response("deny").is_none());
        let response = r
            .response(&hooks::answers_word(&[
                q[0].options[0].clone(),
                "Ångström 試験".into(),
            ]))
            .unwrap();
        assert_eq!(
            response["result"]["answers"],
            json!({"env":{"answers":["Staging"]},"name":{"answers":["Ångström 試験"]}})
        );
        params["questions"][0]["isSecret"] = json!(true);
        assert!(parse(&params).is_none(), "secret stays in Codex");
    }
    #[test]
    fn file_approvals_describe_operations_and_never_grant_a_whole_root() {
        let changes = json!([{"path":"/src/old","kind":{"type":"update","move_path":"/src/new"}},{"path":"/src/unused","kind":{"type":"delete"}}]);
        let files = file_changes(changes.as_array().unwrap()).unwrap();
        for text in ["/src/old", "/src/new", "/src/unused", "Delete"] {
            assert!(files.contains(text));
        }
        let mut p = json!({"threadId":"abc","itemId":"x"});
        let parse = |p: &Value| {
            Request::parse(
                "item/fileChange/requestApproval",
                &json!(1),
                p,
                Some(&files),
            )
        };
        let (_, r) = parse(&p).unwrap();
        assert!(
            r.response("allow").is_none(),
            "inspect the diff in Codex before approving"
        );
        assert!(r.response("always").is_none());
        assert_eq!(r.response("deny").unwrap()["result"]["decision"], "decline");
        p["grantRoot"] = json!("/src");
        assert!(parse(&p).is_none());
    }

    #[test]
    fn offer_only_decisions_actually_available_in_codex() {
        let mut p = command_request();
        let (
            Event::Permission {
                always: Some(l),
                deny_cancels,
                ..
            },
            r,
        ) = parse(&p).expect("local command")
        else {
            panic!()
        };
        assert!(l.label.contains("cargo"));
        assert!(deny_cancels);
        assert_eq!(
            r.response("deny\n").unwrap()["result"]["decision"],
            "cancel"
        );
        assert_eq!(
            r.response("always\n").unwrap()["result"]["decision"],
            p["availableDecisions"][1]
        );
        p["availableDecisions"] = json!(["accept", "decline"]);
        let (Event::Permission { always: None, .. }, r) = parse(&p).unwrap() else {
            panic!()
        };
        assert_eq!(
            r.response("deny\n").unwrap()["result"]["decision"],
            "decline"
        );
        assert!(r.response("always\n").is_none());
        for (field, value) in [
            ("environmentId", json!("other")),
            ("command", json!("different\nlines")),
            ("command", json!("hidden\u{200b}text")),
            ("cwd", json!("/folder\u{feff}")),
            ("kind", json!(false)),
            ("additionalPermissions", json!({})),
            ("availableDecisions", json!("invalid")),
            ("proposedNetworkPolicyAmendments", json!([{}])),
            ("networkApprovalContext", json!({})),
            ("availableDecisions", json!(["cancel"])),
        ] {
            let mut changed = p.clone();
            changed[field] = value;
            assert!(parse(&changed).is_none(), "{field}");
        }
    }
}
