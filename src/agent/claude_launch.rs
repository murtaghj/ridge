//! Interactive Claude settings that can be reapplied to one conversation.
//! Never persist the whole command line or run it again. It may contain a
//! prompt, credentials, a one-shot action or a different session selector.

use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ClaudeLaunch {
    skip_permissions: bool,
    allow_skip_permissions: bool,
    permission_mode: Option<String>,
    model: Option<String>,
    effort: Option<String>,
    agent: Option<String>,
    tools: Vec<String>,
    disallowed_tools: Vec<String>,
    allowed_tools: Vec<String>,
    needs_review: bool,
}

pub(super) fn permission_mode(value: &str) -> Option<&'static str> {
    [
        "default",
        "plan",
        "manual",
        "acceptEdits",
        "auto",
        "dontAsk",
        "bypassPermissions",
    ]
    .into_iter()
    .find(|m| *m == value)
}

impl ClaudeLaunch {
    /// Keep a UUID supplied to --resume or --session-id if the add-on hasn't
    /// reported the actual ID yet. A search term or fork isn't an identity.
    pub fn capture(argv: &[String]) -> (Self, Option<String>) {
        let Some(("claude", args)) = super::detect::invocation(argv) else {
            return Default::default();
        };
        let mut launch = Self::default();
        let mut id = None;
        let mut fork = false;
        let mut args = args.iter().map(String::as_str).peekable();
        while let Some(word) = args.next() {
            let (key, inline) = word
                .split_once('=')
                .map_or((word, None), |(k, v)| (k, Some(v)));
            let mut value = || inline.or_else(|| args.next_if(|a| !a.starts_with('-')));
            match key {
                "--" => break,
                "--print" | "-p" => return Default::default(),
                "--dangerously-skip-permissions" if inline.is_none() => {
                    launch.skip_permissions = true
                }
                "--allow-dangerously-skip-permissions" if inline.is_none() => {
                    launch.allow_skip_permissions = true
                }
                "--permission-mode" | "--model" | "--effort" | "--agent" => {
                    let Some(arg) = inline.or_else(|| args.next()) else {
                        launch.needs_review = true;
                        break;
                    };
                    if arg.is_empty() || arg.starts_with('-') {
                        // A missing value makes subsequent switches ambiguous.
                        launch.needs_review = true;
                        break;
                    }
                    let field = match key {
                        "--permission-mode" => &mut launch.permission_mode,
                        "--model" => &mut launch.model,
                        "--effort" => &mut launch.effort,
                        _ => &mut launch.agent,
                    };
                    *field = Some(arg.to_owned());
                }
                "--tools" | "--disallowedTools" | "--disallowed-tools" | "--allowedTools"
                | "--allowed-tools" => {
                    let rules = match key {
                        "--tools" => &mut launch.tools,
                        "--disallowedTools" | "--disallowed-tools" => &mut launch.disallowed_tools,
                        _ => &mut launch.allowed_tools,
                    };
                    if let Some(rule) = inline {
                        rules.push(rule.to_owned());
                    } else {
                        while let Some(rule) = args.next_if(|a| !a.starts_with('-')) {
                            rules.push(rule.to_owned());
                        }
                    }
                    launch.needs_review |= rules.is_empty();
                }
                "--fork-session" => fork = true,
                "--resume" | "-r" | "--session-id" => {
                    id = value().filter(|s| uuid(s)).map(str::to_owned)
                }
                // Never store or execute arbitrary configuration. Its absence
                // may change permissions, so leave the command for review.
                "--settings" | "--setting-sources" | "--agents" => {
                    launch.needs_review = true;
                    if inline.is_none() {
                        args.next_if(|arg| *arg != "--");
                    }
                }
                // These options consume a value even if it looks like a switch.
                "--system-prompt"
                | "--append-system-prompt"
                | "--name"
                | "-n"
                | "--system-prompt-file"
                | "--append-system-prompt-file"
                    if inline.is_none() =>
                {
                    args.next_if(|arg| *arg != "--");
                }
                _ => {}
            }
        }
        (launch.validated(), if fork { None } else { id })
    }

    /// Apply the same allowlist to on-disk data as to foreground processes.
    pub fn from_saved(value: &serde_json::Value) -> Self {
        serde_json::from_value::<Self>(value.clone())
            .unwrap_or_default()
            .validated()
    }

    fn validated(mut self) -> Self {
        self.permission_mode = self
            .permission_mode
            .filter(|m| permission_mode(m).is_some());
        self.effort = self.effort.filter(|e| {
            matches!(
                e.as_str(),
                "low" | "medium" | "high" | "xhigh" | "max" | "ultracode"
            )
        });
        let identifier = |s: &String| {
            !s.is_empty()
                && s.len() <= 200
                && !s.starts_with('-')
                && s.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"-_./:[]".contains(&b))
        };
        self.model = self.model.filter(identifier);
        if self.agent.as_ref().is_some_and(|name| !identifier(name)) {
            self.needs_review = true;
            self.agent = None;
        }
        for rules in [
            &mut self.tools,
            &mut self.disallowed_tools,
            &mut self.allowed_tools,
        ] {
            if !rules.iter().all(|s| tool_rule(s)) {
                rules.clear();
                self.needs_review = true;
            }
        }
        self
    }

    /// A tab can leave bypass while Claude is running. Keep the ability
    /// to switch back, but a hook alone must never enable bypass.
    pub fn with_reported_mode(mut self, mode: Option<&str>) -> Self {
        let Some(mode) = mode.and_then(permission_mode) else {
            return self;
        };
        if mode == "bypassPermissions" {
            return self;
        }
        if self.bypasses_permissions() || self.permission_mode.as_deref().unwrap_or("default") != mode {
            self.needs_review = true;
        }
        if self.bypasses_permissions() {
            self.skip_permissions = false;
            self.allow_skip_permissions = true;
        }
        if mode != "default" || self.permission_mode.is_some() || self.allow_skip_permissions {
            self.permission_mode = Some(mode.to_string());
        }
        self
    }

    pub(super) fn needs_review(&self) -> bool {
        self.needs_review
    }

    pub(super) fn mode(&self) -> Option<&str> {
        self.permission_mode.as_deref()
    }

    pub(super) fn needs_exact_target(&self) -> bool {
        self.bypasses_permissions()
            || self.allow_skip_permissions
            || !self.allowed_tools.is_empty()
            || matches!(
                self.permission_mode.as_deref(),
                Some("acceptEdits" | "auto")
            )
    }

    pub fn bypasses_permissions(&self) -> bool {
        self.skip_permissions || self.permission_mode.as_deref() == Some("bypassPermissions")
    }

    pub(super) fn append_to(&self, args: &mut Vec<String>) {
        if self.skip_permissions {
            args.push("--dangerously-skip-permissions".into());
        }
        if self.allow_skip_permissions {
            args.push("--allow-dangerously-skip-permissions".into());
        }
        for (flag, value) in [
            ("--permission-mode", &self.permission_mode),
            ("--model", &self.model),
            ("--effort", &self.effort),
            ("--agent", &self.agent),
        ] {
            if let Some(value) = value {
                args.extend([flag.to_owned(), value.clone()]);
            }
        }
        for (flag, rules) in [
            ("--tools", &self.tools),
            ("--disallowedTools", &self.disallowed_tools),
            ("--allowedTools", &self.allowed_tools),
        ] {
            if !rules.is_empty() {
                args.push(flag.to_owned());
                args.extend_from_slice(rules);
            }
        }
    }
}

// Variadic tool flags can sit beside a prompt. Keep only recognisable
// names and rules, and still shell-quote each argument when restoring.
fn tool_rule(s: &str) -> bool {
    if s.is_empty() || s == "default" || s == "*" {
        return true;
    }
    if s.len() > 512 || s.chars().any(char::is_control) {
        return false;
    }
    let name = |v: &str| {
        (v.starts_with("mcp__") || v.as_bytes().first().is_some_and(u8::is_ascii_uppercase))
            && v.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"_-*".contains(&b))
    };
    if let Some((tool, pattern)) = s.split_once('(') {
        name(tool) && pattern.ends_with(')')
    } else {
        s.split([',', ' ']).filter(|v| !v.is_empty()).all(name)
            && s.bytes().any(|b| b.is_ascii_alphanumeric())
    }
}

fn uuid(s: &str) -> bool {
    s.len() == 36
        && s.bytes().enumerate().all(|(i, b)| match i {
            8 | 13 | 18 | 23 => b == b'-',
            _ => b.is_ascii_hexdigit(),
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent::sessions::shell_line;
    fn parse(words: &[&str]) -> (ClaudeLaunch, Option<String>) {
        ClaudeLaunch::capture(&words.iter().map(|s| s.to_string()).collect::<Vec<_>>())
    }
    fn flags(launch: &ClaudeLaunch) -> Option<String> {
        let mut args = vec![];
        launch.append_to(&mut args);
        shell_line(&args)
    }

    #[test]
    fn only_interactive_settings_survive() {
        let (settings, _) = parse(&[
            "/bin/claude",
            "--dangerously-skip-permissions",
            "--model=opus[1m]",
            "--effort",
            "high",
            "--agent",
            "reviewer",
            "--settings",
            "private.json",
            "a private prompt",
            "--",
            "--permission-mode",
            "plan",
        ]);
        assert_eq!(
            flags(&settings).as_deref(),
            Some(
                "--dangerously-skip-permissions --model 'opus[1m]' --effort high --agent reviewer"
            )
        );
        assert!(
            !serde_json::to_string(&settings)
                .unwrap()
                .contains("private")
        );
        for words in [
            &["claude", "--", "--dangerously-skip-permissions"][..],
            &[
                "claude",
                "--append-system-prompt",
                "--dangerously-skip-permissions",
            ],
            &["claude", "-p", "--dangerously-skip-permissions"],
            &["other", "--dangerously-skip-permissions"],
            &["claude", "explain --dangerously-skip-permissions"],
        ] {
            assert_eq!(parse(words), Default::default());
        }
    }

    #[test]
    fn tool_restrictions_stay_with_the_permission_mode() {
        let (settings, _) = parse(&[
            "claude",
            "--permission-mode=manual",
            "--effort=ultracode",
            "--tools",
            "Read,Edit",
            "--disallowedTools",
            "Bash(git push *)",
            "Write",
            "--allowed-tools=Read(src/**)",
            "--",
            "skip this prompt",
        ]);
        assert_eq!(
            flags(&settings).as_deref(),
            Some(
                "--permission-mode manual --effort ultracode --tools Read,Edit --disallowedTools 'Bash(git push *)' Write --allowedTools 'Read(src/**)'"
            )
        );
        assert_eq!(
            flags(&parse(&["claude", "--tools", ""]).0).as_deref(),
            Some("--tools ''")
        );
    }

    #[test]
    fn availability_is_distinct_from_actually_bypassing() {
        let (settings, _) = parse(&[
            "node",
            "--enable-source-maps",
            "/bin/claude.js",
            "--permission-mode=plan",
            "--allow-dangerously-skip-permissions",
        ]);
        assert!(!settings.bypasses_permissions());
        assert_eq!(
            flags(&settings).as_deref(),
            Some("--allow-dangerously-skip-permissions --permission-mode plan")
        );
    }

    #[test]
    fn a_missing_setting_cannot_turn_its_value_into_a_bypass_switch() {
        for key in ["--permission-mode", "--agent", "--effort", "--model"] {
            let (launch, _) = parse(&["claude", key, "--dangerously-skip-permissions"]);
            assert!(!launch.bypasses_permissions());
            assert!(launch.needs_review());
        }
    }

    #[test]
    fn a_hook_can_take_a_tab_out_of_bypass_but_cannot_enable_it() {
        let (launch, _) = parse(&["claude", "--dangerously-skip-permissions"]);
        let plan = launch.with_reported_mode(Some("plan"));
        assert_eq!(
            flags(&plan).as_deref(),
            Some("--allow-dangerously-skip-permissions --permission-mode plan")
        );
        let plain = ClaudeLaunch::default().with_reported_mode(Some("bypassPermissions"));
        assert_eq!(flags(&plain), None);
    }

    #[test]
    fn only_an_exact_resume_target_can_supply_a_missing_id() {
        let id = "0b5e1c2a-7f3d-4e21-9a10-1234567890ab";
        assert_eq!(parse(&["claude", "--resume", id]).1.as_deref(), Some(id));
        assert_eq!(parse(&["claude", "-r", id, "--fork-session"]).1, None);
        assert_eq!(parse(&["claude", "--resume", "search"]).1, None);
    }

    #[test]
    fn malformed_settings_cannot_add_shell_commands_or_switches() {
        let settings = ClaudeLaunch::from_saved(&serde_json::json!({
            "permission_mode":"plan\nwhoami", "effort":"low; pwd", "model":"$(id)",
            "agent":"--dangerously-skip-permissions"
        }));
        assert_eq!(flags(&settings), None);
        let bad_rules = ClaudeLaunch::from_saved(&serde_json::json!({
            "allowed_tools":["--dangerously-skip-permissions"], "disallowed_tools":["Bash(foo\nbar)"]
        }));
        assert!(bad_rules.needs_review());
        assert_eq!(flags(&bad_rules), None);
    }
}
