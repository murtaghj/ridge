//! The Claude Code add-on: hook entries in `~/.claude/settings.json` that
//! run `ridge hook`, so Claude tells Ridge when it works, asks and
//! finishes. Installing touches only Ridge's own entries.

use std::path::{Path, PathBuf};

use serde_json::{Value, json};

/// What each hook runs: nothing outside Ridge, `ridge hook` inside it.
/// A Ridge that has moved or gone, or a hook that fails, must never show
/// up in Claude as a hook error.
pub const COMMAND: &str = r#"[ -z "$RIDGE_SOCKET" ] || [ ! -x "$RIDGE_BIN" ] || "$RIDGE_BIN" hook || true"#;
/// The hook events Ridge listens to.
pub const EVENTS: [&str; 8] =
    ["UserPromptSubmit", "PreToolUse", "PostToolUse", "PermissionRequest", "Notification", "Stop", "StopFailure", "SessionEnd"];

fn is_ours(hook: &Value) -> bool {
    hook.get("command").and_then(Value::as_str).is_some_and(|c| c == COMMAND || OLD_COMMANDS.contains(&c))
}

/// How long Claude Code lets Ridge's hook for `event` run, in seconds.
/// The two that can wait for an answer from the needs-you list (a
/// permission request, a question) get minutes; a report needs none.
fn timeout_for(event: &str) -> u64 {
    match event {
        "PermissionRequest" | "PreToolUse" => 600,
        _ => 5,
    }
}

/// Whether Ridge's hooks among `entries` all have `event`'s timeout.
fn timeouts_right(event: &str, entries: &[Value]) -> bool {
    let ours = entries.iter().filter_map(|e| e.get("hooks").and_then(Value::as_array)).flatten().filter(|h| is_ours(h));
    ours.into_iter().all(|h| h.get("timeout").and_then(Value::as_u64) == Some(timeout_for(event)))
}

/// Whether `event`'s entries include Ridge's hook.
fn has_ours(entries: &[Value]) -> bool {
    entries.iter().any(|e| e.get("hooks").and_then(Value::as_array).is_some_and(|hooks| hooks.iter().any(is_ours)))
}

/// What goes in front of the user's status line command: pass Claude
/// Code's report on to Ridge (inside Ridge only), keeping it for theirs.
pub const STATUSLINE_PREFIX: &str = r#"input=$(cat); [ -z "$RIDGE_SOCKET" ] || [ ! -x "$RIDGE_BIN" ] || printf '%s' "$input" | "$RIDGE_BIN" statusline; "#;
/// Around the user's own command, which gets the same report.
const STATUSLINE_THEIRS: (&str, &str) = (r#"printf '%s' "$input" | ( "#, " )");
/// In place of it, when they had none: print nothing, show nothing.
const STATUSLINE_NONE: &str = ":";

/// The status line command with Ridge's part in front of `theirs`.
pub fn wrap_statusline(theirs: Option<&str>) -> String {
    match theirs {
        Some(theirs) => format!("{STATUSLINE_PREFIX}{}{theirs}{}", STATUSLINE_THEIRS.0, STATUSLINE_THEIRS.1),
        None => format!("{STATUSLINE_PREFIX}{STATUSLINE_NONE}"),
    }
}

/// A wrapped status line command's original: `Some(None)` if there was
/// none, `None` if `command` isn't one of Ridge's.
pub fn unwrap_statusline(command: &str) -> Option<Option<String>> {
    let rest = command.strip_prefix(STATUSLINE_PREFIX)?;
    if rest == STATUSLINE_NONE {
        return Some(None);
    }
    Some(Some(rest.strip_prefix(STATUSLINE_THEIRS.0)?.strip_suffix(STATUSLINE_THEIRS.1)?.to_string()))
}

/// `settings` with Ridge's hooks added (once). An error says why the
/// settings can't be changed safely.
pub fn install(mut settings: Value) -> Result<Value, String> {
    let root = settings.as_object_mut().ok_or("the settings file isn't a JSON object")?;
    let hooks = root.entry("hooks").or_insert_with(|| json!({}));
    let hooks = hooks.as_object_mut().ok_or("\"hooks\" in the settings file isn't an object")?;
    for event in EVENTS {
        let entries = hooks.entry(event).or_insert_with(|| json!([]));
        let entries = entries.as_array_mut().ok_or_else(|| format!("\"hooks.{event}\" in the settings file isn't a list"))?;
        if has_ours(entries) {
            // There from before: only its time limit may be out of date.
            let hooks = entries.iter_mut().filter_map(|e| e.get_mut("hooks").and_then(Value::as_array_mut)).flatten();
            for hook in hooks.filter(|h| is_ours(h)) {
                hook["timeout"] = timeout_for(event).into();
            }
            continue;
        }
        let mut entry = json!({ "hooks": [{ "type": "command", "command": COMMAND, "timeout": timeout_for(event) }] });
        if event.ends_with("ToolUse") {
            // Every tool.
            entry = json!({ "matcher": "*", "hooks": entry["hooks"] });
        }
        entries.push(entry);
    }
    // The status line: Ridge's part goes in front of whatever is there.
    match root.get_mut("statusLine") {
        None => {
            root.insert("statusLine".to_string(), json!({ "type": "command", "command": wrap_statusline(None) }));
        },
        Some(line) => {
            if let Some(theirs) = their_statusline(line) {
                line["command"] = wrap_statusline(Some(&theirs)).into();
            }
        },
    }
    Ok(settings)
}

/// The command of a status line that is a plain command and not yet
/// wrapped. Any other kind is left alone.
fn their_statusline(line: &Value) -> Option<String> {
    if line.get("type").and_then(Value::as_str) != Some("command") {
        return None;
    }
    let command = line.get("command")?.as_str()?;
    unwrap_statusline(command).is_none().then(|| command.to_string())
}

/// Whether the status line passes its report on to Ridge, or is of a
/// kind Ridge can't wrap (and so has nothing to add to).
fn statusline_done(settings: &Value) -> bool {
    match settings.get("statusLine") {
        None => false,
        Some(line) if line.get("type").and_then(Value::as_str) != Some("command") => true,
        Some(line) => line.get("command").and_then(Value::as_str).is_some_and(|c| unwrap_statusline(c).is_some()),
    }
}

/// `settings` without Ridge's hooks; everything else as it was.
pub fn uninstall(mut settings: Value) -> Value {
    // The status line goes back to what it was.
    let wrapped = settings.get("statusLine").and_then(|l| l.get("command")).and_then(Value::as_str).and_then(unwrap_statusline);
    match wrapped {
        Some(Some(theirs)) => settings["statusLine"]["command"] = theirs.into(),
        Some(None) => {
            settings.as_object_mut().expect("has a status line").remove("statusLine");
        },
        None => {},
    }
    let Some(hooks) = settings.get_mut("hooks").and_then(Value::as_object_mut) else { return settings };
    let mut touched = false;
    for entries in hooks.values_mut().filter_map(Value::as_array_mut) {
        if !has_ours(entries) {
            continue;
        }
        touched = true;
        for entry in entries.iter_mut() {
            if let Some(list) = entry.get_mut("hooks").and_then(Value::as_array_mut) {
                list.retain(|h| !is_ours(h));
            }
        }
        // An entry that held only Ridge's hook goes with it.
        entries.retain(|e| e.get("hooks").and_then(Value::as_array).is_none_or(|l| !l.is_empty()));
    }
    if touched {
        hooks.retain(|_, entries| entries.as_array().is_none_or(|l| !l.is_empty()));
        if hooks.is_empty() {
            settings.as_object_mut().expect("has hooks").remove("hooks");
        }
    }
    settings
}

/// Whether every one of Ridge's hooks is present.
pub fn is_installed(settings: &Value) -> bool {
    let done = |event: &&str| settings["hooks"][*event].as_array().is_some_and(|entries| has_ours(entries) && timeouts_right(event, entries));
    EVENTS.iter().all(done) && statusline_done(settings)
}

/// What older Ridges installed; still recognised as Ridge's.
pub const OLD_COMMANDS: [&str; 1] = [r#"[ -z "$RIDGE_SOCKET" ] || "$RIDGE_BIN" hook"#];

/// Claude Code's settings file: under `config_dir` (its
/// `CLAUDE_CONFIG_DIR`) when that is set.
pub fn settings_path_in(home: &Path, config_dir: Option<&std::ffi::OsStr>) -> PathBuf {
    match config_dir.filter(|dir| !dir.is_empty()) {
        Some(dir) => Path::new(dir).join("settings.json"),
        None => settings_path(home),
    }
}

/// Claude Code's settings file for this user, as Claude itself finds it.
pub fn user_settings_path(home: &Path) -> PathBuf {
    settings_path_in(home, std::env::var_os("CLAUDE_CONFIG_DIR").as_deref())
}

pub fn settings_path(home: &Path) -> PathBuf {
    home.join(".claude").join("settings.json")
}

/// The add-on's version: one more each time what it installs changes.
pub const VERSION: u32 = 10;

/// What each version brought, from the first.
pub const NEW: [&str; 10] = [
    "tab status, questions and plan usage",
    "answers in the list no longer time out",
    "shows when a turn fails",
    "teaches Claude the ridge command",
    "Claude can open tabs with ridge tab new",
    "Claude names the tabs it opens",
    "Claude can look up saved project decisions",
    "Find related decisions and lessons",
    "Look up lessons before retrying a failure",
    "Check team and checkout status",
];

/// What the current version brought.
pub fn whats_new() -> &'static str {
    NEW[NEW.len() - 1]
}

/// Where the installed add-on's version is noted.
pub fn version_path(home: &Path) -> PathBuf {
    home.join(".config").join("ridge").join("claude-addon-version")
}

/// The version of the add-on that was last installed, if that is known.
pub fn installed_version(home: &Path) -> Option<u32> {
    std::fs::read_to_string(version_path(home)).ok()?.trim().parse().ok()
}

/// Note that this version is the one installed.
pub fn record_version(home: &Path) -> Result<(), String> {
    let path = version_path(home);
    let fail = |e: std::io::Error| format!("can't write {}: {e}", path.display());
    std::fs::create_dir_all(path.parent().expect("has a folder")).map_err(fail)?;
    std::fs::write(&path, format!("{VERSION}\n")).map_err(fail)
}

/// The skill that tells Claude Code about the `ridge` command.
pub const SKILL: &str = include_str!("../../assets/skill/SKILL.md");

/// A line every version of the skill has: how one of Ridge's is told
/// from a skill of the same name that the user wrote.
pub const SKILL_MARK: &str = "Ridge is the terminal this session is running in";

/// Whether the skill beside `settings` is as this Ridge would write it
/// (or is the user's own, which is theirs to keep).
fn skill_current(settings: &Path) -> bool {
    match std::fs::read_to_string(skill_path(settings)) {
        Ok(text) => text == SKILL || !text.contains(SKILL_MARK),
        Err(_) => false,
    }
}

fn write_skill(settings: &Path) -> Result<(), String> {
    if skill_current(settings) {
        return Ok(());
    }
    let path = skill_path(settings);
    let fail = |e: std::io::Error| format!("can't write {}: {e}", path.display());
    std::fs::create_dir_all(path.parent().expect("has a folder")).map_err(fail)?;
    std::fs::write(&path, SKILL).map_err(fail)
}

fn remove_skill(settings: &Path) {
    let path = skill_path(settings);
    if std::fs::read_to_string(&path).is_ok_and(|text| text.contains(SKILL_MARK)) {
        let _ = std::fs::remove_file(&path);
        // Its folder too, if that was all it held.
        let _ = std::fs::remove_dir(path.parent().expect("has a folder"));
    }
}

/// Where the skill goes, beside the settings at `settings`.
pub fn skill_path(settings: &Path) -> PathBuf {
    settings.with_file_name("skills").join("ridge").join("SKILL.md")
}

/// Where the settings as they were before installing are kept.
pub fn backup_path(settings: &Path) -> PathBuf {
    settings.with_extension("json.ridge-backup")
}

/// The settings in the file at `path`: `{}` if there is no file, an
/// error if it can't be read as JSON.
fn read(path: &Path) -> Result<(Value, Option<String>), String> {
    match std::fs::read_to_string(path) {
        Ok(text) if text.trim().is_empty() => Ok((json!({}), Some(text))),
        Ok(text) => {
            let value = serde_json::from_str(&text).map_err(|e| format!("{} isn't valid JSON ({e}); not changed", path.display()))?;
            Ok((value, Some(text)))
        },
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok((json!({}), None)),
        Err(e) => Err(format!("can't read {}: {e}", path.display())),
    }
}

/// Replace the file in one step, so a crash never leaves half a file. A
/// symlink is followed (the file it points at is replaced, not the link),
/// and the file keeps its permissions.
fn write(path: &Path, settings: &Value) -> Result<(), String> {
    let fail = |e: std::io::Error| format!("can't write {}: {e}", path.display());
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(fail)?;
    }
    let target = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let text = serde_json::to_string_pretty(settings).map_err(|e| e.to_string())? + "\n";
    let tmp = target.with_extension("json.ridge-tmp");
    std::fs::write(&tmp, text).map_err(fail)?;
    if let Ok(existing) = std::fs::metadata(&target) {
        std::fs::set_permissions(&tmp, existing.permissions()).map_err(fail)?;
    }
    std::fs::rename(&tmp, &target).map_err(fail)
}

/// Keep the settings as they were before Ridge first touched them: an
/// existing backup is never replaced, and it is as private as the file.
fn back_up(path: &Path, original: &str) -> Result<(), String> {
    let backup = backup_path(path);
    if backup.exists() {
        return Ok(());
    }
    let fail = |e: std::io::Error| format!("can't write {}: {e}", backup.display());
    std::fs::write(&backup, original).map_err(fail)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(path).map(|m| m.permissions().mode() & 0o777).unwrap_or(0o600);
        std::fs::set_permissions(&backup, std::fs::Permissions::from_mode(mode & 0o600 | 0o600)).map_err(fail)?;
    }
    Ok(())
}

/// Install into the file at `path` (created if missing). A file that
/// isn't valid JSON is left alone, with an error.
pub fn install_file(path: &Path) -> Result<(), String> {
    let (settings, original) = read(path)?;
    if is_installed(&settings) {
        return write_skill(path);
    }
    let settings = install(settings)?;
    if let Some(original) = original {
        back_up(path, &original)?;
    }
    write(path, &settings)?;
    write_skill(path)
}

pub fn uninstall_file(path: &Path) -> Result<(), String> {
    remove_skill(path);
    let (settings, original) = read(path)?;
    if original.is_none() {
        return Ok(());
    }
    let cleaned = uninstall(settings.clone());
    if cleaned == settings { Ok(()) } else { write(path, &cleaned) }
}

/// Whether the file at `path` has the add-on. A missing or unreadable
/// file doesn't.
pub fn installed_in_file(path: &Path) -> bool {
    read(path).is_ok_and(|(settings, _)| is_installed(&settings)) && skill_current(path)
}

/// The marker that the user said "Not now" to the offer.
pub fn declined_path(home: &Path) -> PathBuf {
    home.join(".config").join("ridge").join("claude-addon-declined")
}

/// Remember that the offer was declined.
pub fn decline(home: &Path) -> Result<(), String> {
    let path = declined_path(home);
    let fail = |e: std::io::Error| format!("can't write {}: {e}", path.display());
    std::fs::create_dir_all(path.parent().expect("has a folder")).map_err(fail)?;
    std::fs::write(&path, "The Claude Code add-on was offered and declined. Delete this file to be asked again.\n").map_err(fail)
}

/// Whether an add-on from an older Ridge is there, short of what this
/// one installs.
pub fn is_outdated(settings: &Value) -> bool {
    let some = EVENTS.iter().any(|event| settings["hooks"][event].as_array().is_some_and(|entries| has_ours(entries)));
    some && !is_installed(settings)
}

/// Whether the settings file at `path` holds an older Ridge's add-on.
pub fn outdated_in_file(path: &Path) -> bool {
    read(path).is_ok_and(|(settings, _)| is_outdated(&settings) || (is_installed(&settings) && !skill_current(path)))
}

/// Whether to offer the add-on now that Claude Code has been seen: only
/// if it's neither installed nor declined.
pub fn should_offer(home: &Path) -> bool {
    !installed_in_file(&user_settings_path(home)) && !declined_path(home).exists()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_addon_has_a_version_that_installing_records() {
        let home = std::env::temp_dir().join(format!("ridge-addon-version-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        assert_eq!(installed_version(&home), None);
        record_version(&home).unwrap();
        assert_eq!(installed_version(&home), Some(VERSION));
        std::fs::write(version_path(&home), "2\n").unwrap();
        assert_eq!(installed_version(&home), Some(2));
        std::fs::write(version_path(&home), "soon").unwrap();
        assert_eq!(installed_version(&home), None);
        // Every version says what it brought, in a line that fits the card.
        assert_eq!(NEW.len() as u32, VERSION);
        assert!(NEW.iter().all(|line| !line.is_empty() && line.chars().count() <= 43), "{NEW:?}");
        assert_eq!(whats_new(), NEW[NEW.len() - 1]);
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn the_skill_is_installed_with_the_addon_and_kept_current() {
        let home = std::env::temp_dir().join(format!("ridge-skill-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        let settings = settings_path(&home);
        let skill = skill_path(&settings);
        assert_eq!(skill, home.join(".claude").join("skills").join("ridge").join("SKILL.md"));
        assert!(!installed_in_file(&settings) && !outdated_in_file(&settings));
        install_file(&settings).unwrap();
        assert_eq!(std::fs::read_to_string(&skill).unwrap(), SKILL);
        assert!(SKILL.starts_with("---\nname: ridge\n"), "a skill Claude Code can load");
        assert!(installed_in_file(&settings) && !outdated_in_file(&settings));
        // An older Ridge's skill (or none, with its hooks there): out of date.
        std::fs::write(&skill, format!("---\nname: ridge\n---\n{SKILL_MARK}, long ago.\n")).unwrap();
        assert!(!installed_in_file(&settings) && outdated_in_file(&settings));
        std::fs::remove_file(&skill).unwrap();
        assert!(!installed_in_file(&settings) && outdated_in_file(&settings));
        // Installing again brings it up to date, hooks untouched.
        let before = std::fs::read_to_string(&settings).unwrap();
        install_file(&settings).unwrap();
        assert_eq!(std::fs::read_to_string(&skill).unwrap(), SKILL);
        assert_eq!(std::fs::read_to_string(&settings).unwrap(), before);
        // Uninstalling takes it away; a skill the user wrote there stays.
        uninstall_file(&settings).unwrap();
        assert!(!skill.exists() && !skill.parent().unwrap().exists());
        std::fs::create_dir_all(skill.parent().unwrap()).unwrap();
        std::fs::write(&skill, "---\nname: ridge\n---\nMy own notes on mountain ridges.\n").unwrap();
        uninstall_file(&settings).unwrap();
        assert!(skill.exists(), "not Ridge's: left alone");
        // Nor is it replaced, or counted as missing, by an install.
        install_file(&settings).unwrap();
        assert!(std::fs::read_to_string(&skill).unwrap().contains("mountain ridges"));
        assert!(installed_in_file(&settings));
        let _ = std::fs::remove_dir_all(&home);
    }

    fn ours(settings: &Value, event: &str) -> usize {
        settings["hooks"][event]
            .as_array()
            .map(|entries| {
                entries.iter().flat_map(|e| e["hooks"].as_array().cloned().unwrap_or_default()).filter(|h| h["command"] == COMMAND).count()
            })
            .unwrap_or(0)
    }

    fn users() -> Value {
        json!({
            "model": "opus",
            "permissions": { "allow": ["Bash(git status)"] },
            "hooks": {
                "Stop": [{ "hooks": [{ "type": "command", "command": "say done" }] }],
                "PreCompact": [{ "hooks": [{ "type": "command", "command": "echo compacting" }] }]
            }
        })
    }

    #[test]
    fn install_adds_every_hook_to_empty_settings() {
        let s = install(json!({})).unwrap();
        for event in EVENTS {
            assert_eq!(ours(&s, event), 1, "{event}");
        }
        assert!(is_installed(&s));
        assert!(!is_installed(&json!({})));
        assert_eq!(s["hooks"]["Stop"][0]["hooks"][0]["type"], "command");
    }

    #[test]
    fn install_keeps_the_users_settings_and_hooks() {
        let s = install(users()).unwrap();
        assert_eq!(s["model"], "opus");
        assert_eq!(s["permissions"], users()["permissions"]);
        assert_eq!(s["hooks"]["PreCompact"], users()["hooks"]["PreCompact"]);
        assert_eq!(s["hooks"]["Stop"][0], users()["hooks"]["Stop"][0], "the user's own Stop hook stays first");
        assert_eq!(ours(&s, "Stop"), 1);
        // Key order is kept: the file isn't reshuffled.
        assert_eq!(s.as_object().unwrap().keys().collect::<Vec<_>>(), ["model", "permissions", "hooks", "statusLine"]);
    }

    #[test]
    fn the_status_line_is_wrapped_and_comes_back_exactly() {
        // The user's own: still run, with the same report, after Ridge's part.
        let theirs = json!({ "statusLine": { "type": "command", "command": "~/.claude/statusline.sh --fancy", "padding": 2 } });
        let installed = install(theirs.clone()).unwrap();
        let command = installed["statusLine"]["command"].as_str().unwrap();
        assert!(command.starts_with(STATUSLINE_PREFIX) && command.contains("~/.claude/statusline.sh --fancy"), "{command}");
        assert_eq!(installed["statusLine"]["padding"], 2);
        assert!(is_installed(&installed));
        assert_eq!(install(installed.clone()).unwrap(), installed, "twice changes nothing");
        assert_eq!(uninstall(installed)["statusLine"], theirs["statusLine"]);
        // None before: one that shows nothing, and none again after.
        let installed = install(json!({})).unwrap();
        assert_eq!(installed["statusLine"], json!({ "type": "command", "command": wrap_statusline(None) }));
        assert_eq!(uninstall(installed), json!({}));
        // Hooks alone are no longer the whole add-on.
        let mut hooks_only = install(json!({})).unwrap();
        hooks_only.as_object_mut().unwrap().remove("statusLine");
        assert!(!is_installed(&hooks_only));
        // A status line of a kind Ridge doesn't know is left alone.
        let odd = json!({ "statusLine": { "type": "something-new", "path": "x" } });
        let installed = install(odd.clone()).unwrap();
        assert_eq!(installed["statusLine"], odd["statusLine"]);
        assert!(is_installed(&installed));
    }

    #[test]
    fn the_wrapped_status_line_runs_theirs_with_the_report() {
        let run = |command: &str| {
            let mut child = std::process::Command::new("/bin/sh")
                .args(["-c", command])
                .env_remove("RIDGE_SOCKET")
                .stdin(std::process::Stdio::piped())
                .stdout(std::process::Stdio::piped())
                .spawn()
                .unwrap();
            std::io::Write::write_all(&mut child.stdin.take().unwrap(), br#"{"a":"it's 100%"}"#).unwrap();
            String::from_utf8(child.wait_with_output().unwrap().stdout).unwrap()
        };
        assert_eq!(run(&wrap_statusline(Some("cat; echo ' <- theirs'"))), "{\"a\":\"it's 100%\"} <- theirs\n");
        assert_eq!(run(&wrap_statusline(None)), "");
        assert_eq!(unwrap_statusline(&wrap_statusline(Some("a | b"))), Some(Some("a | b".to_string())));
        assert_eq!(unwrap_statusline(&wrap_statusline(None)), Some(None));
        assert_eq!(unwrap_statusline("a | b"), None);
    }

    #[test]
    fn hooks_that_wait_for_an_answer_are_given_the_time() {
        let installed = install(json!({})).unwrap();
        let timeout = |settings: &Value, event: &str| settings["hooks"][event][0]["hooks"][0]["timeout"].as_u64();
        // An answer from the list can take minutes; a report takes none.
        assert_eq!((timeout(&installed, "PermissionRequest"), timeout(&installed, "PreToolUse")), (Some(600), Some(600)));
        assert_eq!((timeout(&installed, "PostToolUse"), timeout(&installed, "Stop")), (Some(5), Some(5)));
        assert!(crate::hook_server::ANSWER_WAIT.as_secs() < 600, "Ridge gives up first, and cleanly");
        // An install from before, which cut every hook off at 5 seconds, is brought up to date.
        let mut old = installed.clone();
        old["hooks"]["PermissionRequest"][0]["hooks"][0]["timeout"] = 5.into();
        old["hooks"]["PreToolUse"][0]["hooks"][0]["timeout"] = 5.into();
        assert!(!is_installed(&old));
        assert_eq!(install(old).unwrap(), installed);
        assert_eq!(uninstall(installed), json!({}));
    }

    #[test]
    fn the_error_stop_is_listened_for() {
        let installed = install(json!({})).unwrap();
        assert_eq!(installed["hooks"]["StopFailure"][0]["hooks"][0]["command"], COMMAND);
        // An install from before it existed is completed, not doubled.
        let mut old = installed.clone();
        old["hooks"].as_object_mut().unwrap().remove("StopFailure");
        assert!(!is_installed(&old));
        assert_eq!(install(old).unwrap()["hooks"]["StopFailure"], installed["hooks"]["StopFailure"]);
    }

    #[test]
    fn an_older_install_is_out_of_date_not_missing() {
        let installed = install(json!({})).unwrap();
        assert!(!is_outdated(&json!({})) && !is_outdated(&installed), "missing, and current");
        let mut old = installed.clone();
        old["hooks"].as_object_mut().unwrap().remove("StopFailure");
        assert!(is_outdated(&old));
        // The user's own hooks alone are not an install of Ridge's.
        assert!(!is_outdated(&users()));
    }

    #[test]
    fn other_ridges_are_noticed_by_their_sockets() {
        let dir = std::env::temp_dir().join(format!("ridge-others-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        for name in ["ridge-100.sock", "ridge-200.sock", "ridge-300.sock", "ridge-x.sock", "other-400.sock"] {
            std::fs::write(dir.join(name), "").unwrap();
        }
        // 100 is this one; 200 was killed and left its socket behind.
        assert_eq!(crate::hook_server::other_ridges(&dir, 100, |pid| pid == 300 || pid == 400), vec![300]);
        assert!(crate::hook_server::other_ridges(&dir, 300, |pid| pid == 300).is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn installing_twice_changes_nothing() {
        let once = install(users()).unwrap();
        assert_eq!(install(once.clone()).unwrap(), once);
    }

    #[test]
    fn a_partial_install_is_completed_not_doubled() {
        let mut s = install(json!({})).unwrap();
        s["hooks"].as_object_mut().unwrap().remove("Notification");
        assert!(!is_installed(&s));
        let s = install(s).unwrap();
        assert!(EVENTS.iter().all(|e| ours(&s, e) == 1));
    }

    #[test]
    fn uninstall_restores_exactly_what_was_there() {
        assert_eq!(uninstall(install(users()).unwrap()), users());
        assert_eq!(uninstall(install(json!({})).unwrap()), json!({}));
        assert_eq!(uninstall(users()), users(), "nothing of ours: nothing changes");
    }

    #[test]
    fn settings_of_an_unexpected_shape_are_refused() {
        assert!(install(json!([1, 2])).is_err());
        assert!(install(json!({ "hooks": "nope" })).is_err());
        assert!(install(json!({ "hooks": { "Stop": "nope" } })).is_err());
    }

    fn temp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("ridge-addon-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn install_file_creates_backs_up_and_uninstalls() {
        let home = temp("a");
        let path = settings_path(&home);
        // No file, no folder: both are made.
        install_file(&path).unwrap();
        assert!(installed_in_file(&path));
        assert!(!backup_path(&path).exists(), "nothing to back up");
        uninstall_file(&path).unwrap();
        assert!(!installed_in_file(&path));

        // An existing file is backed up as it was.
        let original = serde_json::to_string_pretty(&users()).unwrap();
        std::fs::write(&path, &original).unwrap();
        install_file(&path).unwrap();
        assert_eq!(std::fs::read_to_string(backup_path(&path)).unwrap(), original);
        let written = std::fs::read_to_string(&path).unwrap();
        assert!(written.ends_with('\n') && written.contains("\n  \"model\""), "pretty, two-space indent");
        uninstall_file(&path).unwrap();
        assert_eq!(serde_json::from_str::<Value>(&std::fs::read_to_string(&path).unwrap()).unwrap(), users());
    }

    #[test]
    fn offered_until_installed_or_declined() {
        let home = temp("offer");
        assert!(should_offer(&home));
        install_file(&settings_path(&home)).unwrap();
        assert!(!should_offer(&home), "installed");
        uninstall_file(&settings_path(&home)).unwrap();
        assert!(should_offer(&home));
        decline(&home).unwrap();
        assert!(!should_offer(&home), "declined, and remembered");
    }

    #[test]
    fn a_missing_ridge_binary_never_fails_claudes_hook() {
        let run = |bin: &str, socket: &str| {
            std::process::Command::new("sh").args(["-c", COMMAND]).env("RIDGE_BIN", bin).env("RIDGE_SOCKET", socket).status().unwrap()
        };
        assert!(run("/nonexistent/ridge", "/tmp/x.sock").success(), "moved or deleted app");
        assert!(run("/usr/bin/false", "/tmp/x.sock").success(), "a failing hook command");
        assert!(run("/nonexistent/ridge", "").success(), "outside Ridge");
    }

    #[test]
    fn hooks_from_an_older_ridge_still_count_as_ours() {
        let old = json!({ "hooks": EVENTS.iter().map(|e| (e.to_string(), json!([{ "hooks": [{ "type": "command", "command": OLD_COMMANDS[0] }] }]))).collect::<serde_json::Map<_, _>>() });
        // Its hooks are Ridge's and aren't doubled; only what that Ridge
        // lacked (the status line) is added.
        assert!(!is_installed(&old), "it predates the status line");
        let now = install(old.clone()).unwrap();
        assert!(is_installed(&now));
        for event in EVENTS {
            let entries = now["hooks"][event].as_array().unwrap();
            assert_eq!((entries.len(), entries[0]["hooks"][0]["command"].as_str()), (1, Some(OLD_COMMANDS[0])), "not doubled, not rewritten");
            assert_eq!(entries[0]["hooks"][0]["timeout"].as_u64(), Some(timeout_for(event)), "given its time limit");
        }
        assert_eq!(uninstall(now), json!({}));
        assert_eq!(uninstall(old), json!({}));
    }

    #[test]
    #[cfg(unix)]
    fn a_symlinked_settings_file_stays_a_link() {
        let home = temp("link");
        let real = home.join("dotfiles-settings.json");
        std::fs::write(&real, "{}").unwrap();
        let path = settings_path(&home);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::os::unix::fs::symlink(&real, &path).unwrap();
        install_file(&path).unwrap();
        assert!(std::fs::symlink_metadata(&path).unwrap().file_type().is_symlink());
        // (The skill goes beside the link, where Claude Code looks.)
        assert!(installed_in_file(&path) && is_installed(&read(&real).unwrap().0), "the change reached the real file");
    }

    #[test]
    #[cfg(unix)]
    fn private_settings_stay_private() {
        use std::os::unix::fs::PermissionsExt;
        let home = temp("perm");
        let path = settings_path(&home);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, r#"{"env":{"KEY":"secret"}}"#).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
        install_file(&path).unwrap();
        let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(&path), 0o600);
        assert_eq!(mode(&backup_path(&path)), 0o600);
    }

    #[test]
    fn the_first_backup_is_never_overwritten() {
        let home = temp("backup");
        let path = settings_path(&home);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, r#"{"model":"opus"}"#).unwrap();
        install_file(&path).unwrap();
        // One of Ridge's hooks is removed by hand; installing again repairs it.
        let mut s: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        s["hooks"].as_object_mut().unwrap().remove("Stop");
        std::fs::write(&path, s.to_string()).unwrap();
        install_file(&path).unwrap();
        assert_eq!(std::fs::read_to_string(backup_path(&path)).unwrap(), r#"{"model":"opus"}"#);
    }

    #[test]
    fn claudes_config_dir_is_respected() {
        let home = Path::new("/Users/me");
        assert_eq!(settings_path_in(home, None), PathBuf::from("/Users/me/.claude/settings.json"));
        assert_eq!(settings_path_in(home, Some("/elsewhere".as_ref())), PathBuf::from("/elsewhere/settings.json"));
        assert_eq!(settings_path_in(home, Some("".as_ref())), PathBuf::from("/Users/me/.claude/settings.json"));
    }

    #[test]
    fn a_file_that_is_not_json_is_left_alone() {
        let home = temp("b");
        let path = settings_path(&home);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, "{ not json").unwrap();
        assert!(install_file(&path).is_err());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "{ not json");
        assert!(!installed_in_file(&path));
    }
}
