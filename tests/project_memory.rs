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
