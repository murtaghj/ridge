//! Permissions allowed for a while: "yes to this, in this tab, for the
//! next hour". Pure: the window asks it whether a request is covered.

use std::time::{Duration, Instant};

use crate::agent::hooks::Lasting;
use crate::pane::PaneId;

/// How long a grant lasts.
pub const GRANT: Duration = Duration::from_secs(60 * 60);

#[derive(Default)]
pub struct Grants {
    held: Vec<Grant>,
}

struct Grant {
    pane: PaneId,
    rule: String,
    label: String,
    until: Instant,
}

/// A grant a tab holds.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Held {
    /// The whole rule, as the request suggested it: what is matched.
    pub rule: String,
    /// The rule in words, to show.
    pub label: String,
    pub left: Duration,
}

impl Grants {
    /// Allow what `lasting` covers in `pane` for the next hour from
    /// `now`. Only its whole rule is ever matched, so without one nothing
    /// is granted. True if it was.
    pub fn grant(&mut self, pane: PaneId, lasting: &Lasting, now: Instant) -> bool {
        let Some(rule) = lasting.rule.as_deref().filter(|r| !r.is_empty()) else { return false };
        self.held.retain(|g| g.until > now && !(g.pane == pane && g.rule == rule));
        self.held.push(Grant { pane, rule: rule.to_string(), label: lasting.label.clone(), until: now + GRANT });
        true
    }

    /// Whether a request for exactly what `lasting` covers in `pane` is
    /// allowed at `now`.
    pub fn allows(&self, pane: PaneId, lasting: &Lasting, now: Instant) -> bool {
        let Some(rule) = lasting.rule.as_deref() else { return false };
        self.held.iter().any(|g| g.pane == pane && g.rule == rule && g.until > now)
    }

    /// What `pane` is allowed at `now`, and for how much longer: the
    /// soonest to end first.
    pub fn held(&self, pane: PaneId, now: Instant) -> Vec<Held> {
        let mut held: Vec<Held> = self
            .held
            .iter()
            .filter(|g| g.pane == pane && g.until > now)
            .map(|g| Held { rule: g.rule.clone(), label: g.label.clone(), left: g.until - now })
            .collect();
        held.sort_by_key(|h| h.left);
        // Sort by exact expiry, but compare only what the user can see.
        for h in &mut held {
            h.left = Duration::from_secs(minutes_left(h.left) * 60);
        }
        held
    }

    pub fn next_change(&self, now: Instant) -> Option<Instant> {
        self.held.iter().filter(|g| g.until > now).map(|g| {
            let next = minutes_left(g.until - now) - 1;
            g.until - Duration::from_secs(next * 60)
        }).min()
    }

    /// Take back the grant of `rule` in `pane`. True if there was one.
    pub fn revoke(&mut self, pane: PaneId, rule: &str) -> bool {
        let before = self.held.len();
        self.held.retain(|g| !(g.pane == pane && g.rule == rule));
        self.held.len() < before
    }

    /// Take back every grant, in every tab.
    pub fn revoke_all(&mut self) {
        self.held.clear();
    }

    /// `pane` closed: nothing is allowed there any more.
    pub fn forget(&mut self, pane: PaneId) {
        self.held.retain(|g| g.pane != pane);
    }
}

fn minutes_left(left: Duration) -> u64 {
    left.as_nanos().div_ceil(60_000_000_000) as u64
}

/// How much longer, in words: `52m` (never less than a minute).
pub fn left_words(left: Duration) -> String {
    format!("{}m", minutes_left(left).max(1))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent::hooks::lasting;

    fn min(m: u64) -> Duration {
        Duration::from_secs(m * 60)
    }

    /// What a request suggesting `rule` would cover, read as `label`.
    fn rule(rule: &str, label: &str) -> Lasting {
        Lasting { label: label.into(), rule: Some(rule.into()) }
    }

    #[test]
    fn the_list_changes_only_at_a_minute_boundary_or_expiry() {
        let t = Instant::now();
        let mut g = Grants::default();
        g.grant(PaneId(1), &rule("test", "Run tests"), t);
        let shown = |at| g.held(PaneId(1), at);
        assert_eq!(shown(t), shown(t + Duration::from_nanos(1)));
        assert_eq!(shown(t), shown(t + min(1) - Duration::from_nanos(1)));
        assert_ne!(shown(t), shown(t + min(1)));
        assert!(shown(t + GRANT).is_empty());
        assert_eq!(g.next_change(t), Some(t + min(1)));
        assert_eq!(g.next_change(t + min(1)), Some(t + min(2)));
        assert_eq!(g.next_change(t + GRANT - Duration::from_nanos(1)), Some(t + GRANT));
        assert_eq!(g.next_change(t + GRANT), None);
    }

    #[test]
    fn a_grant_covers_the_same_rule_in_the_same_tab_for_an_hour() {
        let t = Instant::now();
        let cargo = rule("Bash(cargo test *)", "cargo");
        let mut g = Grants::default();
        assert!(!g.allows(PaneId(1), &cargo, t));
        assert!(g.grant(PaneId(1), &cargo, t));
        assert!(g.allows(PaneId(1), &cargo, t + min(59)));
        // Not another tab, not another rule (nor one that only looks alike).
        assert!(!g.allows(PaneId(2), &cargo, t));
        assert!(!g.allows(PaneId(1), &rule("Bash(cargo *)", "cargo"), t));
        assert!(!g.allows(PaneId(1), &rule("Bash(cargo test *) ", "cargo"), t));
        // Never on how it reads.
        assert!(!g.allows(PaneId(1), &rule("cargo", "cargo"), t));
        // And no longer than the hour.
        assert!(!g.allows(PaneId(1), &cargo, t + GRANT));
        // Granting again starts the hour again; it is still one grant.
        g.grant(PaneId(1), &cargo, t + min(50));
        assert!(g.allows(PaneId(1), &cargo, t + min(100)));
        let held = Held { rule: "Bash(cargo test *)".into(), label: "cargo".into(), left: min(10) };
        assert_eq!(g.held(PaneId(1), t + min(100)), std::slice::from_ref(&held));
        // What a tab holds, soonest to end first; what has ended is gone.
        g.grant(PaneId(1), &rule("Edit(src/**)", "src"), t + min(20));
        assert_eq!(g.held(PaneId(1), t + min(60)).iter().map(|h| h.label.as_str()).collect::<Vec<_>>(), ["src", "cargo"]);
        assert_eq!(g.held(PaneId(1), t + min(90)).len(), 1);
        assert!(g.held(PaneId(2), t).is_empty());
        // A closed tab's grants go with it.
        g.forget(PaneId(1));
        assert!(!g.allows(PaneId(1), &rule("Edit(src/**)", "src"), t + min(21)));
        // An empty rule grants nothing.
        assert!(!g.grant(PaneId(3), &rule("", ""), t));
        assert!(!g.allows(PaneId(3), &rule("", ""), t));
        assert_eq!(left_words(min(52)), "52m");
        assert_eq!(left_words(Duration::from_secs(20)), "1m");
    }

    #[test]
    fn a_folder_or_an_unmatchable_rule_is_never_granted_for_an_hour() {
        let t = Instant::now();
        let folder = lasting(r#"{"hook_event_name":"PermissionRequest","tool_name":"Bash","tool_input":{"command":"touch /tmp/x/a"},"permission_suggestions":[{"type":"addDirectories","directories":["/tmp/x"],"destination":"session"}]}"#).unwrap();
        let mut g = Grants::default();
        assert!(!g.grant(PaneId(1), &folder, t));
        assert!(g.held(PaneId(1), t).is_empty());
        // So a later request about the same folder still asks.
        let rm = lasting(r#"{"hook_event_name":"PermissionRequest","tool_name":"Bash","tool_input":{"command":"rm -rf /tmp/x"},"permission_suggestions":[{"type":"addDirectories","directories":["/tmp/x"],"destination":"session"}]}"#).unwrap();
        assert!(!g.allows(PaneId(1), &rm, t));
    }

    #[test]
    fn a_grant_can_be_taken_back_one_at_a_time_or_all_at_once() {
        let t = Instant::now();
        let (npm, src) = (rule("Bash(npm test *)", "npm"), rule("Edit(src/**)", "src"));
        let mut g = Grants::default();
        g.grant(PaneId(1), &npm, t);
        g.grant(PaneId(1), &src, t);
        g.grant(PaneId(2), &npm, t);
        // Just that rule, just in that tab.
        assert!(g.revoke(PaneId(1), "Bash(npm test *)"));
        assert!(!g.allows(PaneId(1), &npm, t));
        assert!(g.allows(PaneId(1), &src, t));
        assert!(g.allows(PaneId(2), &npm, t));
        // Nothing to take back.
        assert!(!g.revoke(PaneId(1), "Bash(npm test *)"));
        assert!(!g.revoke(PaneId(1), "src"), "never by how it reads");
        // Every one, in every tab.
        g.revoke_all();
        assert!(!g.allows(PaneId(1), &src, t));
        assert!(!g.allows(PaneId(2), &npm, t));
        assert!(g.held(PaneId(1), t).is_empty() && g.held(PaneId(2), t).is_empty());
    }

    /// A permission request suggesting `rules` (each `[tool, content]`).
    fn ask(rules: &[[&str; 2]]) -> String {
        let rules: Vec<serde_json::Value> = rules.iter().map(|[t, c]| serde_json::json!({ "toolName": t, "ruleContent": c })).collect();
        serde_json::json!({
            "hook_event_name": "PermissionRequest",
            "tool_name": "Bash",
            "tool_input": { "command": "x" },
            "permission_suggestions": [{ "type": "addRules", "rules": rules, "behavior": "allow", "destination": "localSettings" }],
        })
        .to_string()
    }

    #[test]
    fn a_grant_covers_only_the_exact_rule_not_one_that_reads_the_same() {
        let t = Instant::now();
        let long = "a".repeat(150);
        let pairs = [
            // They differ only at the end of a long rule.
            (ask(&[["Bash", &format!("npm test {long} 1")]]), ask(&[["Bash", &format!("npm test {long} 2")]])),
            // Two rules, or one with a comma in it.
            (ask(&[["Bash", "npm test *"], ["Bash", "ls"]]), ask(&[["Bash", "npm test *), Bash(ls"]])),
            // Not a prefix rule of the same command.
            (ask(&[["Bash", "npm test *"]]), ask(&[["Bash", "npm test:*"]])),
        ];
        for (a, b) in pairs {
            let (a, b) = (lasting(&a).unwrap(), lasting(&b).unwrap());
            let mut g = Grants::default();
            assert!(g.grant(PaneId(1), &a, t));
            assert!(g.allows(PaneId(1), &a, t));
            assert!(!g.allows(PaneId(1), &b, t), "{a:?} must not cover {b:?}");
        }
        // The same request again is covered.
        let mut g = Grants::default();
        g.grant(PaneId(1), &lasting(&ask(&[["Bash", "npm test *"]])).unwrap(), t);
        assert!(g.allows(PaneId(1), &lasting(&ask(&[["Bash", "npm test *"]])).unwrap(), t));
    }
}
