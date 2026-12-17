//! The git branch of a folder, read straight from `.git` (no `git`
//! process: this runs every time a tab's title is checked).

use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;

use crate::pane::PaneId;

/// The longest branch name shown before it is cut.
pub const MAX_BRANCH: usize = 24;

/// The branch checked out in the repository containing `dir`: its name, or
/// a short commit id when detached. `None` outside a repository.
pub fn branch(dir: &Path) -> Option<String> {
    resolve(dir).map(|(_, branch)| branch)
}

/// Identify the working tree itself. Linked worktrees can share their
/// object store and branch label while editing completely different files.
pub(crate) fn checkout(dir: &Path) -> Option<(Arc<Path>, String)> {
    if !dir.is_absolute() { return None; }
    let cwd = dir.canonicalize().ok()?;
    let (root, branch) = resolve(&cwd)?;
    Some((Arc::from(root), branch))
}

fn resolve(dir: &Path) -> Option<(&Path, String)> {
    // Up to the repository's top; not forever on odd file systems.
    for folder in dir.ancestors().take(64) {
        let dot_git = folder.join(".git");
        let Ok(meta) = std::fs::metadata(&dot_git) else { continue };
        let git_dir = if meta.is_dir() {
            dot_git
        } else {
            // A worktree or submodule: `.git` is a file naming the real folder.
            if !meta.is_file() || meta.len() > 8192 { return None; }
            let pointer = std::fs::read_to_string(&dot_git).ok()?;
            folder.join(pointer.strip_prefix("gitdir:")?.trim())
        };
        let head = git_dir.join("HEAD");
        let meta = std::fs::metadata(&head).ok()?;
        if !meta.is_file() || meta.len() > 8192 { return None; }
        return parse_head(&std::fs::read_to_string(head).ok()?).map(|branch| (folder, branch));
    }
    None
}

/// Only shared checkouts are shown. Keep this out of the saved session,
/// project access rules and agent status.
#[derive(Clone, Default, Debug, PartialEq, Eq)]
pub struct Sharing {
    counts: HashMap<PaneId, usize>,
    pub summary: String,
}

impl Sharing {
    pub fn count(&self, id: PaneId) -> Option<usize> {
        self.counts.get(&id).copied()
    }
}

#[derive(Default)]
pub struct Checkouts {
    agents: Vec<(PaneId, Arc<Path>)>,
    pub shared: Option<Arc<Sharing>>,
}

impl Checkouts {
    pub(crate) fn others_in(&self, pane: PaneId, root: &Path) -> usize {
        self.agents.iter().filter(|(id, path)| *id != pane && path.as_ref() == root).count()
    }

    /// Run on board sync across all windows. No filesystem work here.
    /// Reuse the previous result on the common path (only output changed).
    pub fn refresh<'a>(&mut self, agents: impl Iterator<Item = (PaneId, &'a Arc<Path>)> + Clone) -> bool {
        let mut live = agents.clone();
        if self.agents.iter().all(|(id, path)| live.next().is_some_and(|(p, root)| *id == p && path == root))
            && live.next().is_none() {
            return false;
        }
        self.agents.clear();
        self.agents.extend(agents.map(|(id, path)| (id, path.clone())));
        let mut roots = HashMap::new();
        for (_, root) in &self.agents {
            *roots.entry(root.as_ref()).or_insert(0) += 1;
        }
        roots.retain(|_, n| *n > 1);
        if roots.is_empty() {
            if self.shared.take().is_some() {
                log::debug!("shared checkout agents: 0");
                return true;
            }
            return false;
        }
        let counts: HashMap<_, _> = self.agents.iter().filter_map(|(id, root)| {
            Some((*id, *roots.get(root.as_ref())?))
        }).collect();
        let total = counts.len();
        let summary = if roots.len() == 1 {
            let name = roots.keys().next().and_then(|root| root.file_name()?.to_str())
                .filter(|s| crate::agent::command::displayable(s) && s.chars().count() <= 44);
            let mut label = format!("{total} agents share a checkout");
            if let Some(name) = name {
                label.push_str("  ·  ");
                label.push_str(name);
            }
            label
        } else {
            format!("{total} agents across {} shared checkouts", roots.len())
        };
        let next = Sharing { counts, summary };
        if self.shared.as_deref() == Some(&next) { return false; }
        log::debug!("shared checkout agents: {total}");
        self.shared = Some(Arc::new(next));
        true
    }
}

/// What a `HEAD` file's contents mean.
fn parse_head(head: &str) -> Option<String> {
    let head = head.trim();
    let name: String = match head.strip_prefix("ref: refs/heads/") {
        Some(branch) => branch.chars().filter(|c| !c.is_control()).collect(),
        // Detached: a commit id.
        None if head.len() >= 7 && head.chars().all(|c| c.is_ascii_hexdigit()) => head[..7].to_string(),
        None => return None,
    };
    if name.is_empty() {
        return None;
    }
    if name.chars().count() > MAX_BRANCH {
        return Some(name.chars().take(MAX_BRANCH - 1).chain(['…']).collect());
    }
    Some(name)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn temp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("ridge-git-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn head_names_a_branch_or_a_commit() {
        assert_eq!(parse_head("ref: refs/heads/main\n").as_deref(), Some("main"));
        assert_eq!(parse_head("ref: refs/heads/feature/login-fix\n").as_deref(), Some("feature/login-fix"));
        assert_eq!(parse_head("4f2a9c1d8e7b6a5f4e3d2c1b0a9f8e7d6c5b4a39\n").as_deref(), Some("4f2a9c1"));
        assert_eq!(parse_head(""), None);
        assert_eq!(parse_head("garbage\n"), None);
        assert_eq!(parse_head("ref: refs/heads/\n"), None);
    }

    #[test]
    fn long_names_are_cut_and_odd_ones_cleaned() {
        let long = format!("ref: refs/heads/{}\n", "x".repeat(60));
        let shown = parse_head(&long).unwrap();
        assert_eq!(shown.chars().count(), MAX_BRANCH);
        assert!(shown.ends_with('…'));
        // Nothing that could act as a control code reaches the strip.
        assert_eq!(parse_head("ref: refs/heads/a\u{1b}[31mb\n").as_deref(), Some("a[31mb"));
    }

    #[test]
    fn found_from_any_folder_inside_the_repository() {
        let repo = temp("repo");
        std::fs::create_dir_all(repo.join(".git")).unwrap();
        std::fs::write(repo.join(".git/HEAD"), "ref: refs/heads/stage-3\n").unwrap();
        let deep = repo.join("src/chrome");
        std::fs::create_dir_all(&deep).unwrap();
        assert_eq!(branch(&repo).as_deref(), Some("stage-3"));
        assert_eq!(branch(&deep).as_deref(), Some("stage-3"));
        assert_eq!(branch(&temp("plain")), None);
    }

    #[test]
    fn a_checkout_is_shared_only_while_multiple_agents_are_in_that_tree() {
        let main = temp("shared");
        let deep = main.join("a/b");
        let other = temp("shared-linked");
        let linked = main.join(".git/worktrees/other");
        std::fs::create_dir_all(&linked).unwrap();
        std::fs::create_dir_all(&deep).unwrap();
        for dir in [main.join(".git"), linked.clone()] {
            std::fs::write(dir.join("HEAD"), "c0ffeed123456789").unwrap();
        }
        std::fs::write(other.join(".git"), format!("gitdir: {}", linked.display())).unwrap();
        let (a, label) = checkout(&main).unwrap();
        let (b, _) = checkout(&deep).unwrap();
        let (c, other_label) = checkout(&other).unwrap();
        assert_eq!(label, other_label);
        assert_eq!(a, b);
        assert_ne!(b, c);
        assert!(checkout(Path::new(".")).is_none());
        let mut state = Checkouts::default();
        let agents = [(PaneId(1), &a), (PaneId(2), &b), (PaneId(3), &c)];
        assert!(state.refresh(agents.into_iter()));
        assert!(!state.refresh(agents.into_iter()));
        let shared = state.shared.as_ref().unwrap();
        assert_eq!(shared.count(PaneId(1)), Some(2));
        assert_eq!(shared.count(PaneId(2)), Some(2));
        assert_eq!(shared.count(PaneId(3)), None);
        assert!(state.refresh(agents[1..].iter().copied()));
        assert!(state.shared.is_none());
        assert!(!state.refresh(std::iter::empty()));
    }

    #[test]
    fn separate_groups_are_counted_independently_and_folder_controls_are_never_shown() {
        let one: Arc<Path> = Path::new("/a/repo\nmalformed").into();
        let two: Arc<Path> = Path::new("/b/repo").into();
        let mut state = Checkouts::default();
        let agents = [(PaneId(1), &one), (PaneId(2), &one), (PaneId(3), &two), (PaneId(4), &two), (PaneId(5), &two)];
        assert!(state.refresh(agents.into_iter()));
        let shared = state.shared.as_ref().unwrap();
        assert_eq!(shared.count(PaneId(4)), Some(3));
        assert_eq!(shared.summary, "5 agents across 2 shared checkouts");
        assert!(state.refresh(agents[..2].iter().copied()));
        assert_eq!(state.shared.as_ref().unwrap().summary, "2 agents share a checkout");
    }

    #[test]
    fn a_worktrees_own_branch_is_read() {
        // In a worktree `.git` is a file pointing at the real git folder.
        let main = temp("wt-main");
        let gitdir = main.join(".git/worktrees/feature");
        std::fs::create_dir_all(&gitdir).unwrap();
        std::fs::write(gitdir.join("HEAD"), "ref: refs/heads/feature\n").unwrap();
        let tree = temp("wt-tree");
        std::fs::write(tree.join(".git"), format!("gitdir: {}\n", gitdir.display())).unwrap();
        assert_eq!(branch(&tree).as_deref(), Some("feature"));
        // A relative pointer is relative to the worktree.
        let rel = temp("wt-rel");
        std::fs::create_dir_all(rel.join("real")).unwrap();
        std::fs::write(rel.join("real/HEAD"), "ref: refs/heads/rel\n").unwrap();
        std::fs::write(rel.join(".git"), "gitdir: real\n").unwrap();
        assert_eq!(branch(&rel).as_deref(), Some("rel"));
    }
}
