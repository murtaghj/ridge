//! One short-lived count per live tab. Never store the query or returned text.
use super::{Answer, Memory, Project};
use std::time::{Duration, Instant};

pub(crate) struct Lookup {
    project: Project,
    revision: u64,
    count: usize,
    at: Instant,
}

impl Lookup {
    pub fn observe(
        last: &mut Option<Self>,
        response: Option<(Project, Answer)>,
        sent: bool,
        now: Instant,
    ) {
        let Some((project, answer)) = response else {
            *last = None;
            return;
        };
        // Empty answers and availability checks neither replace nor refresh a hit.
        if sent && answer.count > 0 {
            *last = Some(Self {
                project,
                revision: answer.revision,
                count: answer.count,
                at: now,
            });
        } else {
            last.take_if(|l| l.project != project || l.revision != answer.revision);
        }
    }

    pub fn current(&self, memory: Option<&Memory>, now: Instant) -> bool {
        now.saturating_duration_since(self.at) < Duration::from_secs(3600)
            && memory.is_some_and(|m| m.enabled(&self.project) && m.revision == self.revision)
    }

    pub fn belongs_to(&self, project: Option<&Project>) -> bool {
        project == Some(&self.project)
    }

    pub fn label(&self, now: Instant) -> String {
        let minutes = now.saturating_duration_since(self.at).as_secs() / 60;
        let age = if minutes == 0 {
            "just now".into()
        } else {
            format!("{minutes}m ago")
        };
        let noun = if self.count == 1 { "result" } else { "results" };
        format!(
            "Last lookup from this tab  ·  {} {noun}  ·  {age}",
            self.count
        )
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use crate::agent::memory::{Kept, Origin};
    use std::fs;

    fn project(root: &std::path::Path) -> Project {
        let git = root.join(".git");
        fs::create_dir_all(git.join("objects")).unwrap();
        fs::create_dir(git.join("refs")).unwrap();
        fs::write(git.join("HEAD"), "ref: refs/heads/main").unwrap();
        Project::at(root).unwrap()
    }

    #[test]
    fn count_is_bound_to_the_revision_read_from_disk_even_if_a_window_is_stale() {
        use crate::agent::{
            inbox::{Inbox, write_json},
            storage,
        };
        let home = tempfile::tempdir().unwrap();
        let p = project(&home.path().join("orders"));
        let mut window = Inbox::open(home.path());
        let mut newer = window.memory().unwrap().clone();
        newer.revision += 1;
        newer.kept.push(Kept {
            id: 1,
            project: p.clone(),
            lesson: true,
            via: Origin::Claude,
            at: 1,
            text: "Check webhook signatures.".into(),
        });
        let dir = storage::support_dir(home.path()).unwrap();
        write_json(
            &dir,
            "project-memory.json",
            &serde_json::to_vec(&newer).unwrap(),
        )
        .unwrap();
        let guard = crate::agent::inbox::lock(&dir).unwrap();
        assert!(matches!(window.try_memory_answer(&p, Some("webhook")), Err(err)
            if err.kind() == std::io::ErrorKind::WouldBlock));
        drop(guard);
        let answer = window.memory_answer(&p, Some("webhook")).unwrap();
        let now = Instant::now();
        let mut last = None;
        Lookup::observe(&mut last, Some((p, answer)), true, now);
        let lookup = last.unwrap();
        assert!(!lookup.current(window.memory(), now));
        window.refresh();
        assert!(lookup.current(window.memory(), now));
        assert!(!lookup.belongs_to(Some(&project(&home.path().join("other")))));
    }

    #[test]
    fn only_delivered_results_count_and_only_while_current() {
        let dir = tempfile::tempdir().unwrap();
        let p = project(dir.path());
        let mut memory = Memory::default();
        for id in 1..=5 {
            memory.kept.push(Kept {
                id,
                project: p.clone(),
                lesson: true,
                via: Origin::Claude,
                at: id,
                text: format!("note{id} {}", "A".repeat(760)),
            });
        }
        let now = Instant::now();
        let later = now + Duration::from_secs(180);
        let mut last = None;
        let answer = |term| (p.clone(), memory.answer(&p, term).unwrap());
        Lookup::observe(&mut last, Some(answer(None)), true, now);
        Lookup::observe(&mut last, Some(answer(Some(""))), false, now);
        assert!(last.is_none());
        let result = answer(Some(""));
        let rows: Vec<serde_json::Value> = serde_json::from_str(&result.1.json).unwrap();
        assert_eq!(rows.len(), 2, "the byte cap applies before counting");
        Lookup::observe(&mut last, Some(result), true, now);
        Lookup::observe(&mut last, Some(answer(Some("unmatched"))), true, later);
        Lookup::observe(&mut last, Some(answer(None)), true, later);
        let lookup = last.as_ref().unwrap();
        assert_eq!(
            lookup.label(later),
            "Last lookup from this tab  ·  2 results  ·  3m ago"
        );
        assert!(lookup.current(Some(&memory), later));
        assert!(!lookup.current(None, later));
        assert!(!lookup.current(Some(&memory), now + Duration::from_secs(3600)));
        assert!(!lookup.belongs_to(None));
        assert!(lookup.belongs_to(Some(&p)));
        Lookup::observe(&mut last, Some(answer(Some("note1"))), true, later);
        let lookup = last.as_ref().unwrap();
        assert!(lookup.label(later).ends_with("1 result  ·  just now"));
        memory.off = true;
        assert!(!lookup.current(Some(&memory), later));
        memory.off = false;
        memory.disabled.push(p.clone());
        assert!(!lookup.current(Some(&memory), later));
        memory.disabled.clear();
        memory.revision += 1;
        assert!(!lookup.current(Some(&memory), later));
        Lookup::observe(&mut last, None, true, later);
        assert!(last.is_none());
    }
}
