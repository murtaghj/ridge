//! The git branch of a folder, read straight from `.git` (no `git`
//! process: this runs every time a tab's title is checked).

use std::path::Path;

/// The longest branch name shown before it is cut.
pub const MAX_BRANCH: usize = 24;

/// The branch checked out in the repository containing `dir`: its name, or
/// a short commit id when detached. `None` outside a repository.
pub fn branch(dir: &Path) -> Option<String> {
    // Up to the repository's top; not forever on odd file systems.
    for folder in dir.ancestors().take(64) {
        let dot_git = folder.join(".git");
        let Ok(meta) = std::fs::metadata(&dot_git) else { continue };
        let git_dir = if meta.is_dir() {
            dot_git
        } else {
            // A worktree or submodule: `.git` is a file naming the real folder.
            let pointer = std::fs::read_to_string(&dot_git).ok()?;
            folder.join(pointer.strip_prefix("gitdir:")?.trim())
        };
        return parse_head(&std::fs::read_to_string(git_dir.join("HEAD")).ok()?);
    }
    None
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
