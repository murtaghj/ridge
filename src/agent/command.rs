//! The `ridge` commands a script or an agent runs inside a tab to tell
//! Ridge something: `ridge notify`, `ridge status`, `ridge ask`. Each
//! becomes a report on the same channel an agent's hooks use.

/// What a command sends.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Message {
    /// A report: sent, and that is all.
    Tell(String),
    /// A question: sent, then waited on for the answer.
    Ask(String),
}

pub const USAGE: &str = "usage:
  ridge show [--attach] [--format] <file|->  preview documents, images, diffs and reports
  ridge show --compare <before> <after>      compare two images
  ridge progress <0..100|busy|pause|error|clear>
  ridge shell-integration <zsh|bash>         print prompt hooks for command blocks
  ridge commands                            browse this tab’s command output
  ridge imgcat [--width <size>] <file|->  display an image inline from a file or stdin
  ridge whoami [--json]               show this tab's identity, role and state
  ridge team status [--json]          show explicitly shared teammate states
  ridge checkout status [--json]      count other agents in this working tree
  ridge capabilities [--json]         list currently permitted status reads
  ridge doctor [--json]               check the connection and agent setup
  ridge claude install | uninstall | status
                                      manage the Claude Code add-on
  ridge update check                 check GitHub for a newer release without installing it
  ridge storage create [--import]     enable encrypted storage, optionally copying existing data
  ridge storage backup <new-file>     verify and copy a closed encrypted profile
  ridge --unlock                      open the existing encrypted profile from a terminal
  ridge --private                     keep Ridge inbox and session data in memory for this run
  ridge [--private | --unlock] --allow-shell-tabs-here
                                      allow empty shell tabs in this folder for this run
  ridge codex [options] [prompt]      open Codex with the Ridge integration
  ridge claude budget [LIMIT_USD [--spent MONTH_TO_DATE_USD] | off]
                                      view or configure a local monthly estimate
  ridge decisions [--query <text>]    read kept decisions and lessons as JSON
  ridge notify <text>                 say this tab needs you
  ridge status working                show the tab as working
  ridge status done                   mark the end of a turn
  ridge status failed [why]           show it as failed
  ridge status clear                  back to a plain tab
  ridge ask <question> <a> <b> [...]  ask in the needs-you list (2 to 4 options); prints the answer
  ridge tab new [--team] [--name <name>] [--dir <folder>] [-- <command>...]
                                      ask to open a tab here or in that folder
                                      --team joins it to this tab's team
  ridge tab name [<name>]             name this tab; no name: back to its own";

/// Marks a question that only Ridge's list can answer: the program asking
/// has no picker of its own to fall back on.
pub const KEEP_KEY: &str = "ridge_keep";

/// A tab a program asked for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NewTab {
    pub cwd: std::path::PathBuf,
    /// Typed and run in its shell.
    pub command: Option<String>,
    /// Whether it joins the team of the tab that asked.
    pub team: bool,
    /// The name it is given, in place of the one Ridge works out.
    pub name: Option<String>,
}

impl NewTab {
    pub(crate) fn preapproved(&self, folder: Option<&std::path::Path>) -> bool {
        self.command.is_none() && folder == Some(self.cwd.as_path())
    }
}

/// The longest command a new tab is given.
pub const COMMAND_MAX: usize = 2000;

/// The longest name a tab is given.
pub const NAME_MAX: usize = 60;

/// The name a received `message` gives the pane it came from (`None`:
/// take the name away).
pub fn decode_name(message: &str) -> Option<(crate::pane::PaneId, Option<String>)> {
    let (pane, json) = message.split_once('\n')?;
    let report: serde_json::Value = serde_json::from_str(json).ok()?;
    let text = report.get(NAME_KEY)?.as_str()?;
    let name = if text.trim().is_empty() { None } else { Some(name_of(text)?) };
    Some((crate::pane::PaneId(pane.trim().parse().ok()?), name))
}

const NAME_KEY: &str = "ridge_name";

/// `text` as a tab's name: nothing that isn't to be seen, and not long.
pub fn name_of(text: &str) -> Option<String> {
    let name: String = text.chars().filter(|c| !c.is_control()).collect::<String>().trim().chars().take(NAME_MAX).collect();
    displayable(&name).then_some(name)
}

fn check_name(text: &str) -> Result<(), String> {
    if !text.trim().is_empty() && name_of(text).is_none() {
        return Err("ridge: the tab name contains hidden characters".into());
    }
    Ok(())
}

/// The tab asked for in a received `message`, and the pane that asked.
pub fn decode_tab(message: &str) -> Option<(crate::pane::PaneId, NewTab)> {
    let (pane, json) = message.split_once('\n')?;
    let report: serde_json::Value = serde_json::from_str(json).ok()?;
    let tab = report.get(TAB_KEY)?;
    let cwd = std::path::PathBuf::from(tab.get("cwd")?.as_str()?);
    if !cwd.is_absolute() || !reviewable(cwd.to_str()?) { return None; }
    let command = match tab.get("command") {
        None | Some(serde_json::Value::Null) => None,
        Some(value) => match value.as_str()? {
            "" => None,
            cmd if reviewable(cmd) && cmd.chars().count() <= COMMAND_MAX => Some(cmd.to_owned()),
            _ => return None,
        },
    };
    Some((crate::pane::PaneId(pane.trim().parse().ok()?), NewTab { cwd, command, team: tab.get("team").and_then(|t| t.as_bool()).unwrap_or(false), name: tab.get("name").and_then(|n| n.as_str()).and_then(name_of) }))
}

const TAB_KEY: &str = "ridge_tab";

// Strong right-to-left text can reorder shell tokens in a shaped line.
// Use the provider's own review screen for those commands. Ordinary
// conversations and names still support right-to-left languages.
pub(crate) fn reviewable(text: &str) -> bool {
    use unicode_bidi::{bidi_class, BidiClass};
    displayable(text) && !text.chars().any(|c| matches!(bidi_class(c), BidiClass::R | BidiClass::AL))
}

/// Commands are shown verbatim. Reject hidden characters instead of
/// silently changing the command that would be run.
pub(crate) fn displayable(text: &str) -> bool {
    !text.trim().is_empty() && !text.chars().any(|c| {
        c.is_control() || (c != ' ' && c.is_whitespace()) || matches!(c,
            '\u{00ad}' | '\u{034f}' | '\u{0600}'..='\u{0605}' | '\u{061c}' | '\u{06dd}' |
            '\u{070f}' | '\u{0890}'..='\u{0891}' | '\u{08e2}' | '\u{115f}' | '\u{1160}' |
            '\u{17b4}'..='\u{17b5}' | '\u{180b}'..='\u{180f}' | '\u{200b}'..='\u{200f}' |
            '\u{202a}'..='\u{202e}' | '\u{2060}'..='\u{206f}' | '\u{2800}' | '\u{3164}' |
            '\u{fe00}'..='\u{fe0f}' | '\u{feff}' | '\u{ffa0}' | '\u{fff9}'..='\u{fffb}' |
            '\u{110bd}' | '\u{110cd}' | '\u{13430}'..='\u{1343f}' | '\u{1bca0}'..='\u{1bca3}' |
            '\u{1d173}'..='\u{1d17a}' | '\u{e0000}'..='\u{e007f}' | '\u{e0100}'..='\u{e01ef}')
    })
}

/// The report for `args` (the command and what follows it), run in the
/// folder `cwd`, or why not.
pub fn message(args: &[String], cwd: &std::path::Path) -> Result<Message, String> {
    if let [tab, name, words @ ..] = args
        && tab == "tab" && name == "name" {
            let title = words.join(" ");
            check_name(&title)?;
            return Ok(Message::Tell(serde_json::json!({ NAME_KEY: title }).to_string()));
        }
    if let [tab, new, rest @ ..] = args
        && tab == "tab" && new == "new" {
            let (mut dir, mut team, mut rest) = (cwd.to_path_buf(), false, rest);
            let mut name = None;
            let words = loop {
                rest = match rest {
                    [] => break &[][..],
                    [dashes, words @ ..] if dashes == "--" => break words,
                    [flag, to, rest @ ..] if flag == "--dir" => {
                        dir = cwd.join(to);
                        rest
                    },
                    [flag, to, rest @ ..] if flag == "--name" => {
                        check_name(to)?;
                        name = Some(to.clone());
                        rest
                    },
                    [flag, rest @ ..] if flag == "--team" => {
                        team = true;
                        rest
                    },
                    _ => return Err(USAGE.to_string()),
                };
            };
            if words.iter().any(|w| w.chars().any(char::is_control)) {
                return Err("ridge: a command can't contain control characters".to_string());
            }
            let command: Vec<String> = words.iter().map(|w| crate::input::paste::shell_word(w)).collect();
            let command = command.join(" ");
            if !dir.to_str().is_some_and(reviewable) || (!command.is_empty() && !reviewable(&command)) {
                return Err("ridge: the folder or command includes hidden or right-to-left characters that can't be safely reviewed here".to_string());
            }
            let length = command.chars().count();
            if length > COMMAND_MAX {
                return Err(format!("ridge: the command is too long ({length} characters; at most {COMMAND_MAX})"));
            }
            let report = serde_json::json!({ TAB_KEY: { "cwd": dir.to_string_lossy(), "command": command, "team": team, "name": name } });
            return Ok(Message::Tell(report.to_string()));
        }
    use crate::agent::hooks::{QUESTION_MAX, cleaned};
    use serde_json::json;
    let usage = || USAGE.to_string();
    let text = |words: &[String]| cleaned(words.join(" ").trim(), QUESTION_MAX);
    let (command, rest) = args.split_first().ok_or_else(usage)?;
    let tell = |report: serde_json::Value| Ok(Message::Tell(report.to_string()));
    match (command.as_str(), rest) {
        ("notify", words) if !text(words).is_empty() => tell(json!({ "hook_event_name": "Notification", "message": text(words) })),
        ("status", [state]) if state == "working" => tell(json!({ "hook_event_name": "UserPromptSubmit" })),
        ("status", [state]) if state == "done" => tell(json!({ "hook_event_name": "Stop" })),
        ("status", [state]) if state == "clear" => tell(json!({ "hook_event_name": "SessionEnd" })),
        ("status", [state, why @ ..]) if state == "failed" => tell(json!({ "hook_event_name": "StopFailure", "message": text(why) })),
        ("ask", [question, options @ ..]) if !text(std::slice::from_ref(question)).is_empty() && (2..=crate::agent::hooks::CHOICES_MAX).contains(&options.len()) && options.iter().any(|o| o.trim().is_empty()) => {
            Err("ridge: a choice can't be empty".to_string())
        },
        ("ask", [question, options @ ..]) if !text(std::slice::from_ref(question)).is_empty() && (2..=crate::agent::hooks::CHOICES_MAX).contains(&options.len()) && options.iter().any(|o| o.chars().any(char::is_control)) => {
            Err("ridge: a choice can't contain control characters".to_string())
        },
        ("ask", [question, options @ ..]) if !text(std::slice::from_ref(question)).is_empty() && (2..=crate::agent::hooks::CHOICES_MAX).contains(&options.len()) => {
            let options: Vec<_> = options.iter().map(|o| json!({ "label": o.trim() })).collect();
            let report = json!({
                "hook_event_name": "PreToolUse",
                "tool_name": "AskUserQuestion",
                "tool_input": { "questions": [{ "question": text(std::slice::from_ref(question)), "options": options, "multiSelect": false }] },
                KEEP_KEY: true,
            });
            Ok(Message::Ask(report.to_string()))
        },
        _ => Err(usage()),
    }
}

/// Why a report can't be delivered: the folder a new tab asks for isn't one.
pub fn folder_problem(message: &Message) -> Option<String> {
    let Message::Tell(json) = message else { return None };
    let (_, tab) = decode_tab(&format!("0\n{json}"))?;
    (!tab.cwd.is_dir()).then(|| format!("ridge: no such folder: {}", tab.cwd.display()))
}

/// `path` (a PATH) with `dir` added at the end, unless it is there
/// already: where `ridge` is, so that a tab's programs can run it by name
/// without it getting in front of anything.
pub fn path_with(path: Option<&str>, dir: &str) -> String {
    match path.filter(|p| !p.is_empty()) {
        Some(path) if path.split(':').any(|entry| entry == dir) => path.to_string(),
        Some(path) => format!("{path}:{dir}"),
        None => dir.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent::hooks::{HookSignal, signal_from_hook};

    fn run(args: &[&str]) -> Result<Message, String> {
        message(&args.iter().map(|a| a.to_string()).collect::<Vec<_>>(), std::path::Path::new("/work/here"))
    }

    fn tab(args: &[&str]) -> NewTab {
        match run(args) {
            Ok(Message::Tell(json)) => decode_tab(&format!("3\n{json}")).expect("a tab").1,
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn a_tab_can_be_named_and_given_its_own_name_back() {
        let named = |args: &[&str]| match run(args) {
            Ok(Message::Tell(json)) => decode_name(&format!("7\n{json}")).expect("a name"),
            other => panic!("{other:?}"),
        };
        assert_eq!(named(&["tab", "name", "API agent"]), (crate::pane::PaneId(7), Some("API agent".to_string())));
        // Several words need no quotes; nothing odd rides along; not without end.
        assert_eq!(named(&["tab", "name", "API", "agent\x1b[31m"]).1.as_deref(), Some("API agent[31m"));
        assert_eq!(named(&["tab", "name", &"x".repeat(200)]).1.unwrap().chars().count(), NAME_MAX);
        // No name: back to the one Ridge works out.
        assert_eq!(named(&["tab", "name"]).1, None);
        assert_eq!(named(&["tab", "name", "  "]).1, None);
        assert_eq!(name_of("dev\u{202e}prod"), None);
        assert_eq!(name_of("de\u{200b}v"), None);
        assert!(name_of("שלום").is_some());
        for title in ["dev\u{202e}prod", "de\u{200b}v"] {
            assert!(run(&["tab", "name", title]).is_err());
            assert!(run(&["tab", "new", "--name", title]).is_err());
            let bad = serde_json::json!({ NAME_KEY: title });
            assert!(decode_name(&format!("7\n{bad}")).is_none());
        }
        assert!(run(&["tab", "new", "--", "echo", "שלום"]).is_err());
        // A new tab can come with its name.
        let made = tab(&["tab", "new", "--name", "Dev server", "--team", "--", "npm", "run", "dev"]);
        assert_eq!((made.name.as_deref(), made.team, made.command.as_deref()), (Some("Dev server"), true, Some("npm run dev")));
        assert_eq!(tab(&["tab", "new"]).name, None);
        assert!(decode_name("7\n{\"hook_event_name\":\"Stop\"}").is_none());
    }

    #[test]
    fn shell_tab_consent_only_covers_the_launch_folder_and_never_a_command() {
        let here = Some(std::path::Path::new("/work/here"));
        assert!(!tab(&["tab", "new"]).preapproved(None));
        assert!(tab(&["tab", "new"]).preapproved(here));
        assert!(!tab(&["tab", "new", "--dir", "other"]).preapproved(here));
        assert!(!tab(&["tab", "new", "--dir", ".."]).preapproved(here));
        assert!(!tab(&["tab", "new", "--", "echo", "hi"]).preapproved(here));
    }

    #[test]
    fn a_new_tab_keeps_shell_expansion_prefixes_literal() {
        let made = tab(&["tab", "new", "--", "echo", "~", "~/notes", "=echo", "ordinary"]);
        assert_eq!(made.command.as_deref(), Some("echo '~' '~/notes' '=echo' ordinary"));
    }

    #[test]
    fn a_new_tab_opens_in_a_folder_and_can_run_something() {
        use std::path::PathBuf;
        // Where the command was run, unless told otherwise.
        assert_eq!(tab(&["tab", "new"]), NewTab { cwd: PathBuf::from("/work/here"), command: None, team: false, name: None });
        // On its own unless asked to join the tab that opened it.
        assert!(tab(&["tab", "new", "--team"]).team);
        let joined = tab(&["tab", "new", "--dir", "/srv/app", "--team", "--", "claude", "--team"]);
        assert_eq!((joined.team, joined.cwd, joined.command.as_deref()), (true, PathBuf::from("/srv/app"), Some("claude --team")));
        assert!(tab(&["tab", "new", "--team", "--dir", "/srv/app"]).team);
        assert!(!tab(&["tab", "new", "--", "echo", "--team"]).team);
        assert_eq!(tab(&["tab", "new", "--dir", "/srv/app"]).cwd, PathBuf::from("/srv/app"));
        assert_eq!(tab(&["tab", "new", "--dir", "web"]).cwd, PathBuf::from("/work/here/web"));
        // What follows `--` is typed there as one command, each word kept whole.
        let made = tab(&["tab", "new", "--dir", "/srv/app", "--", "npm", "run", "dev"]);
        assert_eq!(made.command.as_deref(), Some("npm run dev"));
        assert_eq!(tab(&["tab", "new", "--", "echo", "a b", "it's"]).command.as_deref(), Some(r"echo 'a b' 'it'\''s'"));
        // Nothing that could act as a key press rides along.
        assert_eq!(run(&["tab", "new", "--", "echo", "a\rb\x1b"]), Err("ridge: a command can't contain control characters".to_string()));
        assert_eq!(run(&["tab", "new", "--", "echo", "a\nb"]), Err("ridge: a command can't contain control characters".to_string()));
        assert_eq!(tab(&["tab", "new", "--"]).command, None);
        for cmd in ["a\rb", "a\u{200b}b", &"x".repeat(COMMAND_MAX + 1)] {
            let bad = serde_json::json!({ TAB_KEY: { "cwd": "/tmp", "command": cmd } });
            assert!(decode_tab(&format!("3\n{bad}")).is_none());
        }
        // Other reports are not tabs.
        assert!(decode_tab("3\n{\"hook_event_name\":\"Stop\"}").is_none());
        for bad in [&["tab"][..], &["tab", "old"], &["tab", "new", "--dir"], &["tab", "new", "extra"]] {
            assert_eq!(run(bad), Err(USAGE.to_string()), "{bad:?}");
        }
    }

    fn told(args: &[&str]) -> Option<HookSignal> {
        match run(args) {
            Ok(Message::Tell(json)) => signal_from_hook(&json),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn notify_and_status_become_the_signals_agents_send() {
        assert_eq!(told(&["notify", "Deploy", "finished"]), Some(HookSignal::Notice("Deploy finished".to_string())));
        assert_eq!(told(&["status", "working"]), Some(HookSignal::Working));
        assert_eq!(told(&["status", "done"]), Some(HookSignal::Finished));
        assert_eq!(told(&["status", "failed"]), Some(HookSignal::Failed("Stopped with an error".to_string())));
        assert_eq!(told(&["status", "failed", "tests", "broke"]), Some(HookSignal::Failed("tests broke".to_string())));
        assert_eq!(told(&["status", "clear"]), Some(HookSignal::Ended));
        // Nothing that could act as a control code reaches the list.
        assert_eq!(told(&["notify", "a\x1b[31mb\nc"]), Some(HookSignal::Notice("a[31mb c".to_string())));
    }

    #[test]
    fn a_question_carries_its_options_and_is_kept_for_the_list() {
        let Ok(Message::Ask(json)) = run(&["ask", "Ship it?", "Yes", "Not yet"]) else { panic!() };
        let questions = crate::agent::hooks::questions_from_hook(&json).unwrap();
        assert_eq!((questions.len(), questions[0].text.as_str(), questions[0].options.as_slice(), questions[0].multi), (1, "Ship it?", &["Yes".to_string(), "Not yet".to_string()][..], false));
        assert_eq!(signal_from_hook(&json), Some(HookSignal::Waiting("Ship it?".to_string())));
        let sent = format!("7\n{json}");
        assert!(crate::agent::hooks::decode_keep(&sent));
        assert!(crate::agent::hooks::decode_question(&sent).is_some());
        // Claude's own questions are not kept: its picker can take them.
        assert!(!crate::agent::hooks::decode_keep(r#"7
{"hook_event_name":"PreToolUse","tool_name":"AskUserQuestion"}"#));
    }

    #[test]
    fn ridge_goes_last_on_the_path_once() {
        assert_eq!(path_with(Some("/usr/bin:/bin"), "/Apps/Ridge.app/Contents/MacOS"), "/usr/bin:/bin:/Apps/Ridge.app/Contents/MacOS");
        assert_eq!(path_with(Some("/usr/bin:/r:/bin"), "/r"), "/usr/bin:/r:/bin");
        assert_eq!(path_with(None, "/r"), "/r");
        assert_eq!(path_with(Some(""), "/r"), "/r");
    }

    #[test]
    fn anything_else_explains_itself() {
        for bad in [&["notify"][..], &["notify", "  "], &["status"], &["status", "busy"], &["ask", "Ship it?"], &["ask", "Q", "only one"], &["ask", "Q", "1", "2", "3", "4", "5"], &["ask", "", "a", "b"], &["frobnicate"], &[]] {
            assert_eq!(run(bad), Err(USAGE.to_string()), "{bad:?}");
        }
    }

    #[test]
    fn a_choice_with_control_characters_is_refused_and_one_with_spaces_is_trimmed() {
        assert_eq!(run(&["ask", "Q", "a\nb", "No"]), Err("ridge: a choice can't contain control characters".to_string()));
        let Ok(Message::Ask(json)) = run(&["ask", "Q", "  Yes ", "No"]) else { panic!("refused") };
        assert!(json.contains(r#""label":"Yes""#), "{json}");
    }

    #[test]
    fn an_empty_choice_is_refused_by_name() {
        for bad in [&["ask", "Q", "", "No"][..], &["ask", "Q", "Yes", "   "]] {
            assert_eq!(run(bad), Err("ridge: a choice can't be empty".to_string()), "{bad:?}");
        }
    }

    #[test]
    fn an_overlong_command_is_refused_not_cut_short() {
        let long = "x".repeat(COMMAND_MAX + 1);
        let Err(why) = run(&["tab", "new", "--", &long]) else { panic!("accepted") };
        assert_eq!(why, format!("ridge: the command is too long ({} characters; at most {COMMAND_MAX})", COMMAND_MAX + 1));
        // Quoting counts: spaces add two quotes.
        let spaced = "x ".repeat(COMMAND_MAX / 2);
        assert!(run(&["tab", "new", "--", &spaced]).is_err());
        assert!(run(&["tab", "new", "--", &"x".repeat(COMMAND_MAX)]).is_ok());
    }

    #[test]
    fn a_tab_in_a_missing_folder_is_refused() {
        let there = std::env::temp_dir();
        let tell = |dir: &str| -> Option<String> { folder_problem(&message(&["tab".into(), "new".into(), "--dir".into(), dir.into()], &there).unwrap()) };
        assert_eq!(tell("/definitely/not/here"), Some("ridge: no such folder: /definitely/not/here".to_string()));
        assert_eq!(tell("."), None);
        let file = there.join(format!("ridge-folder-test-{}", std::process::id()));
        std::fs::write(&file, "").unwrap();
        assert!(tell(file.to_str().unwrap()).is_some());
        std::fs::remove_file(&file).unwrap();
        assert_eq!(folder_problem(&message(&["notify".into(), "hi".into()], &there).unwrap()), None);
    }
}
