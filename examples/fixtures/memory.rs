//! Exercise the real project checks and review workflow in a throwaway profile.
use ridge::{
    agent::{
        board::AgentRow,
        inbox::{Change, Inbox, Summary, Update},
        memory::{Edit, Project},
    },
    chrome::{
        inbox::{self, related::Panel},
        needs_you::{ListItem, NeedsYouMenu},
    },
};
use std::fs;

pub fn populate(menu: &mut NeedsYouMenu, mut rows: Vec<AgentRow>, view: &str) {
    let temp = tempfile::tempdir().unwrap();
    let repo = temp.path().join("Checkout");
    fs::create_dir_all(repo.join(".git/refs")).unwrap();
    fs::create_dir(repo.join(".git/objects")).unwrap();
    fs::write(repo.join(".git/HEAD"), "ref: refs/heads/main\n").unwrap();
    let p = Project::at(&repo).unwrap();
    let mut inbox = Inbox::open(temp.path());
    let mut claude = rows.pop().unwrap();
    claude.title = "claude — payments".into();
    claude.source.session = Some("webhooks".into());
    for (question, answer, incident) in [
        ("DECISION: How should we handle webhook failures?", "Enable webhook retries", false),
        (
            "Staging delivery failed",
            "Check the webhook signature before retrying a failed delivery.",
            true,
        ),
    ] {
        claude.source.update = Some(Update::new(Summary::capture(question), incident));
        inbox.observe_in(&claude, Some(p.clone()));
        let id = inbox.records().last().unwrap().id;
        assert!(inbox.edit(id, 1, Change::Close, "Private notes"));
        let op = if incident { Edit::Lesson(id, p.clone()) } else { Edit::Keep(id, p.clone()) };
        inbox.edit_memory(inbox.memory().unwrap().revision, &op, answer).unwrap();
    }
    let codex = &mut rows[0];
    codex.title = "codex — release".into();
    codex.source.session = Some("release".into());
    let text = if view == "connections" {
        "DECISION: Disable webhook retries"
    } else {
        "Should I disable webhook retries? The delivery worker can now handle failures."
    };
    codex.source.update = Some(Update::new(Summary::capture(text), false));
    inbox.observe_in(codex, Some(p.clone()));
    if view == "connections" {
        let id = inbox.records().last().unwrap().id;
        assert!(inbox.edit(id, 1, Change::Close, "Disable retries"));
        inbox.edit_memory(2, &Edit::Keep(id, p.clone()), "Pause retries").unwrap();
        inbox.edit_memory(3, &Edit::Replace(id, p.clone()), "Disable webhook retries").unwrap();
        inbox
            .edit_memory(
                4,
                &Edit::Link(p.clone(), id, 2, Some(ridge::agent::connections::Relation::Related)),
                "",
            )
            .unwrap();
        menu.view = inbox::View::Memory;
        menu.project = Some(p.clone());
    }
    let items = if view == "connections" {
        inbox::memory_items(&inbox, Some(&p))
    } else {
        inbox::items(&rows, &inbox)
    };
    if view == "matches" {
        let items = menu.filtered(items);
        menu.set_items(items);
        return;
    }
    let anchor = items
        .iter()
        .find_map(|item| match item {
            ListItem::Entry(c) if c.suggested || c.message == "Disable webhook retries" => Some(c),
            _ => None,
        })
        .unwrap();
    let panel = Panel::open(anchor, 0.).unwrap();
    menu.set_items(panel.items(&items, &inbox).unwrap());
    menu.related = Some(panel);
}
