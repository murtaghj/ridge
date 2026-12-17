#![cfg(unix)]
use ridge::{
    agent::{
        board::AgentRow,
        hooks::HookSignal,
        inbox::{Change, Inbox, Summary},
        memory::{Edit, LIMIT, Project},
        status::PaneStatus,
    },
    chrome::{
        inbox::{self, Action, Editor, View},
        needs_you::{ListItem, NeedsYouMenu},
        strip::Rect,
    },
    pane::PaneId,
};
use std::{fs, path::Path, time::Instant};
use winit::window::WindowId;

fn checkout(path: &Path) -> Project {
    fs::create_dir_all(path.join(".git/objects")).unwrap();
    fs::create_dir(path.join(".git/refs")).unwrap();
    fs::write(path.join(".git/HEAD"), "ref: refs/heads/main\n").unwrap();
    Project::at(path).unwrap()
}
fn record(log: &mut Inbox, p: &Project, n: u64) -> u64 {
    let mut status = PaneStatus::default();
    status.set_agent(Some("claude".into()));
    status.on_hook_from(
        Instant::now(),
        Some("some-session"),
        HookSignal::Summary(Summary::capture(&format!(
            "Private text\nDECISION: Secret question {n}?"
        ))),
    );
    let row = AgentRow::from_status(
        PaneId(8),
        WindowId::from(1),
        "Internal title".into(),
        &status,
        Instant::now(),
    );
    log.observe_in(&row, Some(p.clone()));
    let id = log.records().last().unwrap().id;
    assert!(log.edit(id, 1, Change::Close, "Private answer"));
    id
}
fn update(log: &mut Inbox, edit: Edit, text: &str) {
    log.edit_memory(log.memory().unwrap().revision, &edit, text)
        .unwrap()
}

#[test]
fn hidden_characters_cannot_enter_shared_memory_or_lock_an_old_profile() {
    let home = tempfile::tempdir_in("/tmp").unwrap();
    let project = checkout(&home.path().join("project"));
    let mut inbox = Inbox::open(home.path());
    let id = record(&mut inbox, &project, 1);
    let edit = Edit::Keep(id, project.clone());
    for hidden in ["a\u{200b}b", "a\u{e0001}b"] {
        assert!(inbox.edit_memory(0, &edit, hidden).is_err());
    }
    update(&mut inbox, edit, "Visible answer");
    let dir = if cfg!(target_os = "macos") {
        "Library/Application Support/Ridge"
    } else {
        ".local/share/ridge"
    };
    let path = home.path().join(dir).join("project-memory.json");
    let old = fs::read_to_string(&path)
        .unwrap()
        .replace("Visible answer", "Old\u{200b}answer");
    fs::write(path, old).unwrap();
    let mut reopened = Inbox::open(home.path());
    assert!(!reopened.unsaved);
    assert_eq!(reopened.lookup(&project, ""), "[]");
    update(
        &mut reopened,
        Edit::Replace(id, project.clone()),
        "Reviewed answer",
    );
    assert!(reopened.lookup(&project, "").contains("Reviewed answer"));
}

#[test]
fn worktrees_require_reciprocal_registration_and_stale_paths_cannot_reattach() {
    let dir = tempfile::tempdir().unwrap();
    let base = dir.path().canonicalize().unwrap();
    let root = base.join("repo");
    let p = checkout(&root);
    assert_ne!(p, checkout(&base.join("clone")));
    assert_eq!(Project::at(&base), None);
    assert_eq!(Project::at(Path::new("repo")), None);
    let link = base.join("linked");
    let admin = root.join(".git/worktrees/linked");
    fs::create_dir_all(&admin).unwrap();
    fs::create_dir_all(link.join("sub")).unwrap();
    fs::write(link.join(".git"), "gitdir: ../repo/.git/worktrees/linked\n").unwrap();
    fs::write(admin.join("HEAD"), "ref: refs/heads/linked\n").unwrap();
    fs::write(admin.join("commondir"), "../..\n").unwrap();
    assert_eq!(Project::at(&link), None);
    fs::write(admin.join("gitdir"), link.join(".git").to_str().unwrap()).unwrap();
    assert_eq!(Project::at(&link.join("sub")), Some(p.clone()));
    let fake = base.join("fake");
    fs::create_dir(&fake).unwrap();
    fs::copy(link.join(".git"), fake.join(".git")).unwrap();
    assert_eq!(Project::at(&fake), None);
    fs::create_dir(root.join("nested")).unwrap();
    std::os::unix::fs::symlink(root.join(".git"), root.join("nested/.git")).unwrap();
    assert_eq!(Project::at(&root.join("nested")), None);
    fs::rename(&root, base.join("old")).unwrap();
    assert_ne!(checkout(&root), p);
    assert!(!p.current());
    assert_eq!(Project::at(&link), None);
}

#[test]
fn only_the_reviewed_wording_is_readable_and_policy_is_checked_for_each_request() {
    let dir = tempfile::tempdir().unwrap();
    let p = checkout(&dir.path().join("one"));
    let other = checkout(&dir.path().join("two"));
    let mut log = Inbox::open(dir.path());
    assert!(log.memory().unwrap().enabled(&p));
    let id = record(&mut log, &p, 1);
    assert_eq!(log.lookup(&p, ""), "[]");
    assert!(
        log.edit_memory(0, &Edit::Keep(id, other.clone()), "no")
            .is_err()
    );
    update(
        &mut log,
        Edit::Keep(id, p.clone()),
        "Use sqlx for migrations",
    );
    let rows = log.lookup(&p, "SQLx");
    assert!(rows.contains("Use sqlx") && rows.contains("Claude"));
    for raw in [
        "Internal",
        "Private",
        "some-session",
        "Secret question",
        p.root().to_str().unwrap(),
    ] {
        assert!(!rows.contains(raw));
    }
    assert_eq!(log.lookup(&p, "Private"), "[]");
    assert_eq!(log.lookup(&other, ""), "[]");
    let mut second = Inbox::open(dir.path());
    update(&mut log, Edit::Project(p.clone(), false), "");
    assert_eq!(second.lookup(&p, ""), "[]");
    assert!(
        second
            .edit_memory(1, &Edit::Replace(id, p.clone()), "stale")
            .is_err()
    );
    assert!(
        log.edit_memory(2, &Edit::Replace(id, p.clone()), "disabled")
            .is_err()
    );
    update(&mut log, Edit::Global(false), "");
    let mut log = Inbox::open(dir.path());
    assert!(log.memory().unwrap().off);
    update(&mut log, Edit::Global(true), "");
    assert_eq!(log.lookup(&p, ""), "[]");
    update(&mut log, Edit::Project(p.clone(), true), "");
    assert_eq!(second.lookup(&p, ""), rows);
    update(&mut log, Edit::Replace(id, p.clone()), "Use diesel");
    assert_eq!(second.lookup(&p, "sqlx"), "[]");
    assert!(second.lookup(&p, "").contains("Use diesel"));
    update(&mut log, Edit::Retire(id, p.clone()), "");
    assert_eq!(second.lookup(&p, ""), "[]");
    assert_eq!(log.records()[0].outcome.as_deref(), Some("Private answer"));
    assert!(Inbox::default().memory().is_none());
    assert_eq!(Inbox::default().lookup(&p, ""), "[]");
}

#[test]
fn views_offer_explicit_keep_and_never_count_kept_answers_as_pending() {
    let dir = tempfile::tempdir().unwrap();
    let p = checkout(&dir.path().join("one"));
    let mut log = Inbox::open(dir.path());
    let id = record(&mut log, &p, 1);
    let mut menu = NeedsYouMenu::new(vec![]);
    menu.view = View::History;
    let visible = menu.filtered(inbox::items(&[], &log));
    menu.set_items(visible);
    let c = menu.selected_entry().unwrap();
    let mut edit = Editor::new(c.clone(), Action::Keep);
    assert_eq!(edit.draft, "Private answer");
    assert!(edit.card.message.contains(p.root().to_str().unwrap()));
    assert!(!edit.card.body().contains("Secret question"));
    edit.insert(&"λ".repeat(400));
    assert!(edit.limit_warning().unwrap().contains("800 bytes"));
    assert_eq!(edit.draft, "Private answer");
    edit.draft.clear();
    edit.insert(&"λ".repeat(400));
    assert!(edit.limit_warning().is_none());
    edit.draft.push('a');
    assert!(edit.limit_warning().is_some());
    for w in [270., 345., 370., 480., 720.] {
        let rect = Rect {
            x: 0.,
            y: 0.,
            w,
            h: 150.,
        };
        let buttons = c.actions(rect);
        assert!(buttons.iter().any(|(a, _)| *a == Action::Keep));
        assert!(buttons.iter().all(|(_, r)| r.right() <= w && r.x >= 0.));
    }
    update(&mut log, Edit::Keep(id, p.clone()), "edited");
    let items = inbox::memory_items(&log, Some(&p));
    assert_eq!(
        items
            .iter()
            .filter(|e| matches!(e, ListItem::Entry(_)))
            .count(),
        3
    );
    assert_eq!(log.attention(), 0);
    update(&mut log, Edit::Global(false), "");
    assert!(!format!("{:?}", inbox::memory_items(&log, Some(&p))).contains("edited"));
    assert!(!format!("{:?}", inbox::items(&[], &log)).contains("Keep("));
}

#[test]
fn cap_is_per_project_and_pruning_history_does_not_retire_kept_items() {
    let dir = tempfile::tempdir().unwrap();
    let p = checkout(&dir.path().join("one"));
    let other = checkout(&dir.path().join("two"));
    let mut log = Inbox::open(dir.path());
    for i in 0..LIMIT {
        let id = record(&mut log, &p, i as u64);
        update(
            &mut log,
            Edit::Keep(id, p.clone()),
            &format!("choice-{i}. {}", "λ".repeat(155)),
        );
    }
    let full = record(&mut log, &p, 99);
    assert!(
        log.edit_memory(LIMIT as u64, &Edit::Keep(full, p.clone()), "one more")
            .is_err()
    );
    let rows = log.lookup(&p, "");
    assert!(rows.len() <= 2048);
    assert_eq!(
        serde_json::from_str::<Vec<serde_json::Value>>(&rows)
            .unwrap()
            .len(),
        5
    );
    let second = record(&mut log, &other, 0);
    update(&mut log, Edit::Keep(second, other.clone()), "separate");
    for i in 1..=301 {
        record(&mut log, &other, i);
    }
    let mut log = Inbox::open(dir.path());
    assert_eq!(log.records().len(), 300);
    assert!(log.lookup(&p, "choice-0.").contains("choice-0."));
    update(&mut log, Edit::Retire(1, p.clone()), "");
    assert_eq!(log.lookup(&p, "choice-0."), "[]");
    assert!(log.lookup(&other, "").contains("separate"));
}

#[test]
fn stale_revocation_wins_and_offline_cleanup_never_publishes() {
    let dir = tempfile::tempdir().unwrap();
    let p = checkout(&dir.path().join("one"));
    let mut log = Inbox::open(dir.path());
    let mut stale = Inbox::open(dir.path());
    let id = record(&mut log, &p, 42);
    update(&mut log, Edit::Keep(id, p.clone()), "original");
    stale
        .edit_memory(0, &Edit::Project(p.clone(), false), "")
        .unwrap();
    assert_eq!(log.lookup(&p, ""), "[]");
    assert!(
        log.edit_memory(1, &Edit::Project(p.clone(), true), "")
            .is_err()
    );
    log.edit_memory(0, &Edit::Global(false), "").unwrap();
    assert!(log.memory().unwrap().off);
    fs::rename(p.root(), dir.path().join("moved")).unwrap();
    let managed = inbox::manage_saved(&log);
    assert!(
        managed
            .iter()
            .any(|i| matches!(i,ListItem::Entry(c) if c.message=="original"))
    );
    update(&mut log, Edit::Retire(id, p), "");
    assert!(Inbox::open(dir.path()).memory().unwrap().kept.is_empty());
}

#[test]
fn mixed_versions_and_a_busy_writer_do_not_silently_grant_access() {
    let dir = tempfile::tempdir().unwrap();
    let p = checkout(&dir.path().join("two"));
    let mut log = Inbox::open(dir.path());
    let id = record(&mut log, &p, 0);
    update(&mut log, Edit::Keep(id, p.clone()), "test-note");
    let path = dir.path().join(if cfg!(target_os = "macos") {
        "Library/Application Support/Ridge"
    } else {
        ".local/share/ridge"
    });
    let lock = fs::OpenOptions::new()
        .append(true)
        .open(path.join("inbox.lock"))
        .unwrap();
    lock.try_lock().unwrap();
    assert_eq!(log.lookup(&p, ""), "[]");
    assert!(log.edit_memory(1, &Edit::Global(false), "").is_err());
    assert!(log.memory_error.is_some());
    drop(lock);
    update(&mut log, Edit::Global(false), "");
    assert!(log.memory_error.is_none());
    fs::write(path.join("inbox.json"), br#"{"next":0,"entries":[]}"#).unwrap();
    let mut log = Inbox::open(dir.path());
    assert_eq!(log.lookup(&p, ""), "[]");
    assert!(log.memory().unwrap().off);
    update(&mut log, Edit::Global(true), "");
    assert!(log.lookup(&p, "").contains("test-note"));
    assert!(record(&mut log, &p, 1) > id);
    fs::write(path.join("project-memory.json"), b"damaged").unwrap();
    assert_eq!(log.lookup(&p, ""), "[]");
    assert!(log.edit_memory(3, &Edit::Global(true), "").is_err());
}

#[test]
fn lookup_never_uses_a_caller_supplied_path() {
    let exe = env!("CARGO_BIN_EXE_ridge");
    let run = |args: &[&str]| {
        std::process::Command::new(exe)
            .env_clear()
            .args(args)
            .output()
            .unwrap()
    };
    assert_eq!(run(&["decisions"]).stdout, b"[]\n");
    assert_eq!(
        run(&["decisions", "--project", "another"]).status.code(),
        Some(2)
    );
    assert_eq!(
        run(&["decisions", "--query", &"x".repeat(257)])
            .status
            .code(),
        Some(2)
    );
}

fn report(log: &mut Inbox, p: &Project, text: &str, failed: bool) -> AgentRow {
    let mut status = PaneStatus::default();
    status.set_agent(Some("codex".into()));
    let signal = if failed {
        HookSignal::Failed(text.into())
    } else {
        HookSignal::Summary(Summary::capture(text))
    };
    status.on_hook_from(Instant::now(), Some("order-session"), signal);
    let row = AgentRow::from_status(
        PaneId(19),
        WindowId::from(1),
        "Private orders tab".into(),
        &status,
        Instant::now(),
    );
    log.observe_in(&row, Some(p.clone()));
    row
}

fn card_with(items: &[ListItem], predicate: impl Fn(&inbox::Card) -> bool) -> &inbox::Card {
    items
        .iter()
        .find_map(|item| match item {
            ListItem::Entry(c) if predicate(c) => Some(c),
            _ => None,
        })
        .expect("expected card")
}

#[test]
fn incident_lessons_need_their_own_review_and_never_publish_private_metadata() {
    let dir = tempfile::tempdir().unwrap();
    let p = checkout(&dir.path().join("orders"));
    let other = checkout(&dir.path().join("unrelated"));
    let mut log = Inbox::open(dir.path());
    report(&mut log, &p, "Sensitive endpoint failed", true);
    let incident = log.records()[0].clone();
    assert_eq!(incident.project.as_ref(), Some(&p));
    let op = Edit::Lesson(incident.id, p.clone());
    assert!(log.edit_memory(0, &op, "too early").is_err());
    assert!(log.edit(
        incident.id,
        incident.version,
        Change::Close,
        "Sensitive private resolution"
    ));
    assert_eq!(log.lookup(&p, ""), "[]");
    assert!(
        log.edit_memory(0, &Edit::Keep(incident.id, p.clone()), "wrong type")
            .is_err()
    );
    let cards = inbox::items(&[], &log);
    let card = card_with(&cards, |c| c.record.is_some());
    let editor = Editor::new(card.clone(), Action::Lesson);
    assert!(editor.sharing() && editor.draft.is_empty());
    assert!(!editor.card.body().contains("Sensitive"));
    assert!(log.edit_memory(0, &op, " ").is_err());
    update(
        &mut log,
        op,
        "Check webhook signatures before retrying payments",
    );
    let id = record(&mut log, &p, 2);
    update(
        &mut log,
        Edit::Link(
            p.clone(),
            id,
            incident.id,
            Some(ridge::agent::connections::Relation::Related),
        ),
        "",
    );
    let mut log = Inbox::open(dir.path());
    let data: serde_json::Value =
        serde_json::from_str(&log.lookup(&p, "payments webhook")).unwrap();
    assert_eq!(
        data[0]["lesson"],
        "Check webhook signatures before retrying payments"
    );
    assert_eq!(data[0].as_object().unwrap().len(), 3);
    assert_eq!(data[0]["via"], "Codex");
    assert_eq!(log.lookup(&p, "Sensitive"), "[]");
    assert_eq!(log.lookup(&other, ""), "[]");
    assert_eq!(
        log.memory()
            .unwrap()
            .connections
            .for_item(incident.id)
            .count(),
        1
    );
    update(&mut log, Edit::Retire(incident.id, p.clone()), "");
    assert_eq!(log.lookup(&p, ""), "[]");
    assert_eq!(log.memory().unwrap().connections.for_item(id).count(), 0);
    assert!(
        log.records()
            .iter()
            .any(|r| r.id == incident.id && r.text.contains("Sensitive"))
    );
}

#[test]
fn a_related_answer_opens_as_a_draft_for_the_right_turn_and_only_that_project() {
    use inbox::related::{Panel, Role};
    let dir = tempfile::tempdir().unwrap();
    let p = checkout(&dir.path().join("orders"));
    let other = checkout(&dir.path().join("another"));
    let mut log = Inbox::open(dir.path());
    for (i, project, value) in [
        (1, &p, "Enable webhook retries"),
        (2, &other, "Enable webhook retries elsewhere"),
    ] {
        let id = record(&mut log, project, i);
        update(&mut log, Edit::Keep(id, project.clone()), value);
    }
    let mut row = report(&mut log, &p, "Should I disable webhook retries?", false);
    row.source.can_reply = true;
    let all = inbox::items(&[row], &log);
    let ask = card_with(&all, |c| c.suggested);
    assert!(ask.background.contains("Possible conflict"));
    let mut panel = Panel::open(ask, 0.0).unwrap();
    let related = panel.items(&all, &log).unwrap();
    assert!(!format!("{related:?}").contains("elsewhere"));
    let result = card_with(&related, |c| matches!(c.related, Role::Target { .. }));
    let editor = panel
        .editor(&related, result, Action::UseDraft, log.memory().unwrap())
        .unwrap();
    assert_eq!(editor.action, Action::Reply);
    assert_eq!(editor.draft, "Enable webhook retries");
    assert_eq!(editor.card.update, ask.update);
    assert_eq!(editor.card.pane, ask.pane);
    assert!(log.deliveries.is_empty() && log.attention() == 0);
    panel.hide(result);
    assert!(
        !panel
            .items(&all, &log)
            .unwrap()
            .iter()
            .any(|c| matches!(c,ListItem::Entry(e) if matches!(e.related,Role::Target{..})))
    );
    let new = report(&mut log, &p, "Should I disable webhook retries?", false);
    assert!(panel.items(&inbox::items(&[new], &log), &log).is_none());
    update(&mut log, Edit::Project(p.clone(), false), "");
    assert!(
        panel
            .editor(&related, result, Action::UseDraft, log.memory().unwrap())
            .is_none()
    );
    assert!(panel.items(&all, &log).is_none());
}

#[test]
fn links_conflicts_and_supersession_are_private_atomic_and_bounded() {
    use ridge::agent::connections::Relation;
    let dir = tempfile::tempdir().unwrap();
    let p = checkout(&dir.path().join("one"));
    let other = checkout(&dir.path().join("two"));
    let mut log = Inbox::open(dir.path());
    let old = record(&mut log, &p, 1);
    let new = record(&mut log, &p, 2);
    let foreign = record(&mut log, &other, 3);
    for (id, t) in [
        (old, "Disable webhook retries"),
        (new, "Enable webhook retries"),
    ] {
        update(&mut log, Edit::Keep(id, p.clone()), t);
    }
    for b in [foreign, new, 999] {
        assert!(
            log.edit_memory(
                2,
                &Edit::Link(p.clone(), new, b, Some(Relation::Related)),
                ""
            )
            .is_err()
        );
        assert!(
            log.edit_memory(2, &Edit::Supersede(p.clone(), new, b), "")
                .is_err()
        );
    }
    update(
        &mut log,
        Edit::Link(p.clone(), new, old, Some(Relation::Conflict)),
        "",
    );
    let mut log = Inbox::open(dir.path());
    assert_eq!(
        log.memory().unwrap().connections.for_item(old).next(),
        Some((new, Relation::Conflict))
    );
    let op = Edit::Supersede(p.clone(), new, old);
    assert!(log.edit_memory(2, &op, "").is_err());
    assert!(log.lookup(&p, "").contains("Disable"));
    update(&mut log, op, "");
    let mut log = Inbox::open(dir.path());
    let output = log.lookup(&p, "");
    assert!(output.contains("Enable") && !output.contains("Disable"));
    assert_eq!(log.lookup(&p, "Disable"), "[]");
    let m = log.memory().unwrap();
    assert_eq!(m.connections.successor(old), Some(new));
    assert_eq!(
        m.connections.history(new).next().unwrap().text,
        "Disable webhook retries"
    );
    assert_eq!(m.connections.for_item(new).count(), 0);
    assert!(
        log.edit_memory(4, &Edit::Keep(old, p.clone()), "reinstate")
            .is_err()
    );
    for i in 1..=13 {
        update(
            &mut log,
            Edit::Replace(new, p.clone()),
            &format!("Version {i}"),
        );
    }
    let m = log.memory().unwrap();
    assert_eq!(m.connections.history(new).count(), 10);
    assert_eq!(m.connections.successor(old), Some(new));
    assert!(
        log.edit_memory(
            log.memory().unwrap().revision,
            &Edit::Keep(old, p.clone()),
            "stale text"
        )
        .is_err()
    );
    let m = log.memory().unwrap();
    assert_eq!(
        m.connections.history(new).next().unwrap().text,
        "Version 12"
    );
    let data: serde_json::Value = serde_json::from_str(&log.lookup(&p, "")).unwrap();
    assert_eq!(data[0]["decision"], "Version 13");
    assert_eq!(data[0].as_object().unwrap().len(), 3);
    update(&mut log, Edit::Retire(new, p.clone()), "");
    assert_eq!(log.memory().unwrap().connections.history(new).count(), 0);
    assert_eq!(log.lookup(&p, ""), "[]");
}

#[test]
fn superseding_keeps_other_conflicts_and_reconfirming_is_a_no_op() {
    use ridge::agent::connections::Relation;
    let dir = tempfile::tempdir().unwrap();
    let mut log = Inbox::open(dir.path());
    let p = checkout(&dir.path().join("one"));
    let [a, b, c] = [1, 2, 3].map(|n| {
        let id = record(&mut log, &p, n);
        update(&mut log, Edit::Keep(id, p.clone()), &format!("Rule {n}"));
        id
    });
    update(
        &mut log,
        Edit::Link(p.clone(), a, c, Some(Relation::Conflict)),
        "",
    );
    update(&mut log, Edit::Supersede(p.clone(), a, b), "");
    let before = log.memory().unwrap().clone();
    assert_eq!(
        before.connections.for_item(a).next(),
        Some((c, Relation::Conflict))
    );
    update(&mut log, Edit::Replace(a, p.clone()), "Rule 1");
    assert_eq!(log.memory().unwrap(), &before);
    update(&mut log, Edit::Supersede(p.clone(), c, a), "");
    let m = log.memory().unwrap();
    assert_eq!(m.connections.successor(a), Some(c));
    assert_eq!(m.connections.successor(b), Some(c));
    assert_eq!(m.connections.for_item(c).count(), 0);
    assert_eq!(m.connections.history(c).count(), 2);
}

#[test]
fn browse_links_only_the_selected_items_with_confirmed_actions() {
    use inbox::related::{Panel, Role};
    use ridge::agent::connections::Relation;
    let dir = tempfile::tempdir().unwrap();
    let mut log = Inbox::open(dir.path());
    let p = checkout(&dir.path().join("one"));
    let id = record(&mut log, &p, 1);
    let second = record(&mut log, &p, 2);
    for (id, value) in [
        (id, "Enable webhook retries"),
        (second, "Disable webhook retries"),
    ] {
        update(&mut log, Edit::Keep(id, p.clone()), value);
    }
    let remote = checkout(&dir.path().join("two"));
    record(&mut log, &remote, 3);
    for action in [
        Action::Conflict,
        Action::Unlink,
        Action::Link,
        Action::Supersede,
    ] {
        let base = inbox::memory_items(&log, Some(&p));
        let anchor = card_with(&base, |c| c.message.starts_with("Enable"));
        let mut panel = Panel::open(anchor, 0.).unwrap();
        panel.browse = true;
        let related = panel.items(&base, &log).unwrap();
        assert!(!format!("{related:?}").contains("Secret question 3"));
        let target = card_with(
            &related,
            |c| matches!(c.related,Role::Target{id,..} if id==second),
        );
        for w in [250., 270., 330., 460., 720.] {
            let rect = Rect {
                x: 0.,
                y: 0.,
                w,
                h: target.height() + target.button_extra(w),
            };
            let controls = target.actions(rect);
            assert!(controls.iter().any(|(a, _)| *a == action));
            for (n, (_, r)) in controls.iter().enumerate() {
                assert!(r.x >= 0. && r.right() <= w && r.y >= 70. && r.y + r.h <= rect.h);
                assert!(
                    controls[..n]
                        .iter()
                        .all(|(_, other)| other.y != r.y || other.right() < r.x)
                );
            }
        }
        let editor = panel
            .editor(&related, target, action, log.memory().unwrap())
            .unwrap();
        assert!(editor.confirming() && editor.draft.is_empty());
        assert!(editor.card.body().contains("Enable") && editor.card.body().contains("Disable"));
        let (rev, op) = editor.card.memory.unwrap();
        log.edit_memory(rev, &op, "").unwrap();
        let m = log.memory().unwrap();
        assert!(panel.editor(&related, target, action, m).is_none());
        let expected = match action {
            Action::Link => Some(Relation::Related),
            Action::Conflict => Some(Relation::Conflict),
            _ => None,
        };
        assert_eq!(
            m.connections.for_item(id).next(),
            expected.map(|r| (second, r))
        );
    }
    assert!(!log.lookup(&p, "").contains("Disable"));
}

#[test]
fn old_profile_loads_and_matches_are_bounded_and_conservative() {
    let dir = tempfile::tempdir().unwrap();
    let p = checkout(&dir.path().join("shop"));
    let mut log = Inbox::open(dir.path());
    for (i, text) in [
        "Enable webhook retries",
        "Enable webhook retries on staging",
        "Webhook retries after timeout",
        "Webhook retries in checkout",
        "Webhook retries at night",
        "Disable webhook retries in production",
    ]
    .iter()
    .enumerate()
    {
        let id = record(&mut log, &p, i as u64);
        update(&mut log, Edit::Keep(id, p.clone()), text);
    }
    let mut original = serde_json::to_value(log.memory().unwrap()).unwrap();
    original.as_object_mut().unwrap().remove("connections");
    for kept in original["kept"].as_array_mut().unwrap() {
        kept.as_object_mut().unwrap().remove("lesson");
    }
    let m: ridge::agent::memory::Memory = serde_json::from_value(original).unwrap();
    assert!(m.valid());
    assert_eq!(m.query(&p, ""), log.lookup(&p, ""));
    assert!(m.query(&p, "retry").contains("Enable webhook retries"));
    assert_eq!(m.query(&p, "retry limit"), "[]");
    assert!(
        m.query(&p, "webhook retry")
            .contains("Enable webhook retries")
    );
    let row = report(&mut log, &p, "Should I disable webhook retries?", false);
    let items = inbox::items(&[row], &log);
    let ask = card_with(&items, |c| c.suggested);
    let panel = inbox::related::Panel::open(ask, 0.).unwrap();
    let related = panel.items(&items, &log).unwrap();
    let labels: Vec<_> = related
        .iter()
        .filter_map(|item| match item {
            ListItem::Entry(c) if matches!(c.related, inbox::related::Role::Target { .. }) => {
                Some(c.label())
            }
            _ => None,
        })
        .collect();
    assert_eq!(
        labels,
        ["Possible conflict", "Suggested match", "Suggested match"]
    );
    for q in [
        "Should I disable webhook retries on mobile?",
        "Should I disable or enable webhook retries?",
        "Should I enable webhook retries?",
    ] {
        let row = report(&mut log, &p, q, false);
        let cards = inbox::items(&[row], &log);
        assert!(
            !card_with(&cards, |c| c.suggested)
                .background
                .contains("Possible conflict"),
            "{q}"
        );
    }
}

#[test]
fn local_search_crosses_projects_but_never_changes_agent_lookup_or_seen_state() {
    use inbox::search::{Group, Hit};
    let dir = tempfile::tempdir().unwrap();
    let p = checkout(&dir.path().join("orders"));
    let other = checkout(&dir.path().join("other"));
    let mut log = Inbox::open(dir.path());
    let row = report(&mut log, &p, "Private trace M-45", true);
    let r = log.records()[0].clone();
    assert!(log.edit(r.id, r.version, Change::Close, "Rebuilt private rows"));
    update(
        &mut log,
        Edit::Lesson(r.id, p.clone()),
        "Parcel export preflight M-42",
    );
    let id = record(&mut log, &other, 2);
    update(
        &mut log,
        Edit::Keep(id, other.clone()),
        "Parcel export destination",
    );
    let mut menu = NeedsYouMenu::new(vec![]);
    menu.view = View::History;
    menu.project = Some(p.clone());
    let contents = |menu: &mut NeedsYouMenu, log: &Inbox| {
        menu.contents(inbox::items(std::slice::from_ref(&row), log), log)
    };
    let count = |items: &[ListItem]| {
        items
            .iter()
            .filter(|i| matches!(i, ListItem::Entry(_)))
            .count()
    };
    let prior = log.lookup(&p, "");
    assert_eq!(count(&contents(&mut menu, &log)), 2);
    menu.search_click(Hit::Field);
    menu.search_text("shipping");
    assert_eq!(count(&contents(&mut menu, &log)), 2);
    menu.search_click(Hit::Choose(Group::Project, 1));
    let items = contents(&mut menu, &log);
    assert_eq!(count(&items), 1);
    assert_eq!(card_with(&items, |c| c.lesson).pane, Some(row.pane));
    menu.set_items(items);
    menu.search.backspace(true);
    menu.search_text("preflight");
    assert!(menu.selected_entry().unwrap().lesson);
    menu.search_click(Hit::Choose(Group::Agent, 1));
    assert_eq!(count(&contents(&mut menu, &log)), 0);
    menu.search_click(Hit::Reset);
    menu.search_text("private rows");
    let items = contents(&mut menu, &log);
    menu.set_items(items.clone());
    let mut last = ridge::chrome::needs_you::LastLook::default();
    last.record(
        &menu,
        &menu.layout(winit::dpi::LogicalSize::new(1280., 720.), 900.),
    );
    assert_eq!(
        inbox::filtered(inbox::items(&[], &log), View::History, &last, true).1,
        2
    );
    let incident = card_with(&items, |c| c.record.is_some());
    let panel = inbox::related::Panel::open(incident, 7.).unwrap();
    menu.related = Some(panel);
    let items = contents(&mut menu, &log);
    let root = card_with(&items, |c| c.record.is_some());
    assert!(root.context.contains("Rebuilt private rows") && root.context.contains("M-42"));
    menu.leave_related();
    assert_eq!(menu.search.query, "private rows");
    assert_eq!(menu.offset, 7.);
    assert_eq!(prior, log.lookup(&p, ""));
    assert_eq!(log.lookup(&p, "private"), "[]");
    assert_eq!(log.attention(), 0);
    menu.view = View::Memory;
    assert_eq!(count(&contents(&mut menu, &log)), 0);
    menu.view = View::History;
    menu.search_click(Hit::Reset);
    menu.search_text("M-42");
    update(&mut log, Edit::Project(p.clone(), false), "");
    assert_eq!(count(&contents(&mut menu, &log)), 0);
    assert_eq!(log.lookup(&p, "M-42"), "[]");
    menu.view = View::Memory;
    menu.manage_saved = true;
    assert!(
        card_with(&contents(&mut menu, &log), |c| c.lesson)
            .pane
            .is_none()
    );
}

#[test]
fn resume_requires_matching_snapshot_provider_and_unchanged_project() {
    use ridge::agent::sessions::{HistoryEntry, SavedSession, Snapshot, TabSnap, WindowSnap};
    let dir = tempfile::tempdir().unwrap();
    let p = checkout(&dir.path().join("orders"));
    let mut log = Inbox::open(dir.path());
    let id = record(&mut log, &p, 1);
    update(&mut log, Edit::Keep(id, p.clone()), "Approved");
    let mut menu = NeedsYouMenu::new(vec![]);
    menu.view = View::Memory;
    menu.project = Some(p.clone());
    let mut saved = |agent: &str, session: Option<&str>| {
        let tab = TabSnap {
            cwd: Some(p.root().into()),
            agent: Some(SavedSession::capture(agent, session, p.root().into(), &[])),
            ..Default::default()
        };
        let earlier = HistoryEntry {
            saved_at: 1,
            snapshot: Snapshot {
                windows: vec![WindowSnap {
                    tabs: vec![tab],
                    active: 0,
                    ..Default::default()
                }],
            },
        };
        let mut items = menu.contents(inbox::items(&[], &log), &log);
        let mut sessions = inbox::source::Sessions::default();
        sessions.refresh(&[earlier]);
        sessions.attach(&mut items);
        items
    };
    for (agent, session) in [
        ("codex", Some("some-session")),
        ("claude", None),
        ("claude", Some("unrelated")),
    ] {
        assert!(
            card_with(&saved(agent, session), |c| c.message == "Approved")
                .resume
                .is_none()
        );
    }
    let items = saved("claude", Some("some-session"));
    let c = card_with(&items, |c| c.message == "Approved");
    assert!(c.resume_tab(&items).is_some());
    assert!(c.resume_tab(&[]).is_none());
    let editor = Editor::new(c.clone(), Action::Resume);
    assert!(editor.confirming() && editor.card.body().contains("claude --resume some-session"));
    let snapshot = c.resume.as_deref().unwrap().clone();
    let run = |tabs| HistoryEntry {
        saved_at: 1,
        snapshot: Snapshot {
            windows: vec![WindowSnap {
                tabs,
                active: 0,
                ..Default::default()
            }],
        },
    };
    let mut index = inbox::source::Sessions::default();
    let available = |index: &inbox::source::Sessions| {
        let mut items = inbox::memory_items(&log, Some(&p));
        let hit = items
            .iter_mut()
            .find_map(|item| match item {
                ListItem::Entry(k) if k.message == "Approved" => Some(k),
                _ => None,
            })
            .unwrap();
        hit.session.clone_from(&c.session);
        index.attach(&mut items);
        card_with(&items, |k| k.message == "Approved")
            .resume
            .is_some()
    };
    index.refresh(&[
        run(vec![snapshot.clone(), snapshot.clone()]),
        run(vec![snapshot.clone()]),
    ]);
    assert!(!available(&index));
    index.refresh(&[run(vec![snapshot])]);
    assert!(available(&index));
    index.started(c.session.clone(), PaneId(119));
    index.sync(&[], [PaneId(119)].into_iter());
    assert!(!available(&index));
    index.sync(&[], std::iter::empty());
    assert!(available(&index));
    fs::rename(p.root(), dir.path().join("moved")).unwrap();
    checkout(p.root());
    assert!(c.resume_tab(&items).is_none());
    assert_eq!(
        Editor::new(c.clone(), Action::Resume).action,
        Action::Inspect
    );
}

#[test]
fn reviewed_lesson_reappears_only_on_a_specific_open_incident_in_the_same_project() {
    let dir = tempfile::tempdir().unwrap();
    let p = checkout(&dir.path().join("exports"));
    let other = checkout(&dir.path().join("other"));
    let mut log = Inbox::open(dir.path());
    report(
        &mut log,
        &p,
        "Export failed. Regenerated lockfile. PRIVATE-123",
        true,
    );
    let incident = log.records()[0].clone();
    assert!(log.edit(
        incident.id,
        incident.version,
        Change::Close,
        "Added a row count check against the manifest. Account PRIVATE-512 /tmp/private"
    ));
    let cards = inbox::items(&[], &log);
    let card = card_with(&cards, |c| c.record.is_some());
    let mut editor = Editor::new(card.clone(), Action::Lesson);
    assert!(editor.card.body().contains("Suggested lesson"));
    assert!(!editor.card.body().contains("PRIVATE"));
    assert_eq!(
        editor.draft,
        "Check the export row count against the manifest before publishing."
    );
    editor.insert(" Block publication on mismatch.");
    assert_eq!(log.lookup(&p, ""), "[]");
    drop(editor);
    let mut editor = Editor::new(card.clone(), Action::Lesson);
    assert!(!editor.draft.contains("Block"));
    editor.insert(" Alert the operator.");
    update(
        &mut log,
        Edit::Lesson(incident.id, p.clone()),
        &editor.draft,
    );
    let answer = log.lookup(&p, "manifest export");
    assert!(answer.contains("Alert the operator."));
    assert!(!answer.to_lowercase().contains("private"));

    let decision = record(&mut log, &p, 2);
    update(
        &mut log,
        Edit::Keep(decision, p.clone()),
        "Export manifest mismatch error",
    );
    let preview = |log: &Inbox, text: &str| {
        let items = inbox::items(&[], log);
        card_with(&items, |c| c.message == text).background.clone()
    };
    for (project, text) in [
        (&p, "Manifest manifest error"),
        (&p, "Export check failed"),
        (&other, "Manifest export failure in other project"),
    ] {
        report(&mut log, project, text, true);
        assert!(preview(&log, text).is_empty(), "{text}");
    }
    let text = "Export manifest mismatch error";
    report(&mut log, &p, text, true);
    let hint = preview(&log, text);
    assert!(
        hint.contains("Related lesson") && hint.contains("Alert the operator."),
        "{hint}"
    );
    assert!(!hint.contains("Related decision"));
    update(&mut log, Edit::Project(p.clone(), false), "");
    assert!(preview(&log, text).is_empty());
    update(&mut log, Edit::Project(p.clone(), true), "");
    let r = log
        .records()
        .iter()
        .find(|r| r.text == text)
        .unwrap()
        .clone();
    assert!(log.edit(r.id, r.version, Change::Close, "Resolved"));
    assert!(preview(&log, text).is_empty());
}
