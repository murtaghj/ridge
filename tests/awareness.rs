#![cfg(unix)]
use ridge::{
    agent::awareness::Query,
    events::{EventProxy, PaneEvent, UserEvent},
    hook_server::HookServer,
    pane::PaneId,
};
use serde_json::{Value, json};
use std::{
    fs,
    os::unix::fs::{PermissionsExt, symlink},
    process::{Command, Stdio},
    time::Duration,
};

const EXE: &str = env!("CARGO_BIN_EXE_ridge");

#[test]
fn offline_doctor_checks_launcher_order_without_executing_or_printing_paths() {
    let home = tempfile::tempdir_in("/tmp").unwrap();
    let launcher = home.path().join("early");
    let standalone = home.path().join("private-codex");
    fs::create_dir(&launcher).unwrap();
    fs::create_dir(&standalone).unwrap();
    symlink(EXE, launcher.join("codex")).unwrap();
    let fake = standalone.join("codex");
    fs::write(&fake, "#!/bin/sh\n: > \"$HOME/executed\"\n").unwrap();
    fs::set_permissions(fake, fs::Permissions::from_mode(0o700)).unwrap();
    for (path, result) in [
        ([&standalone, &launcher], "standalone_first"),
        ([&launcher, &standalone], "ridge_first"),
    ] {
        let out = Command::new(EXE)
            .env_clear()
            .env("HOME", home.path())
            .env("PATH", std::env::join_paths(path).unwrap())
            .args(["doctor", "--json"])
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(1));
        let value: Value = serde_json::from_slice(&out.stdout).unwrap();
        assert_eq!(value["connected"], false);
        assert_eq!(value["error"], "outside_ridge");
        assert_eq!(value["codex_path"], result);
        assert!(!value.to_string().contains("private-codex"));
        assert!(!home.path().join("executed").exists());
    }
}

#[test]
fn cli_requires_the_matching_api_and_only_returns_known_response_fields() {
    let dir = tempfile::tempdir_in("/tmp").unwrap();
    let (proxy, rx) = EventProxy::channel();
    let server = HookServer::start_headless(HookServer::path_in(dir.path()), proxy).unwrap();
    let mut cmd = Command::new(EXE);
    cmd.env_clear()
        .env("HOME", dir.path())
        .env("RIDGE_SOCKET", server.path())
        .env("RIDGE_PANE", "41")
        .args(["team", "status", "--json"])
        .stdout(Stdio::piped());
    let out = cmd.output().unwrap();
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(
        serde_json::from_slice::<Value>(&out.stdout).unwrap()["error"],
        "unavailable"
    );
    assert!(rx.try_recv().is_err());
    cmd.env("RIDGE_AWARENESS_V1", server.path());
    let expected = json!({"operation":"team_status","version":1,"members":[
        {"number":1,"role":"lead","agent":"claude","you":false,"state":"working"},
        {"number":2,"role":"member","agent":"codex","you":true,"state":"needs_input"}
    ]});
    for version in [1, 2] {
        let mut response = expected.clone();
        response["version"] = version.into();
        response["members"][0]["title"] = "hidden".into();
        let child = cmd.spawn().unwrap();
        let UserEvent::Pane {
            id: PaneId(41),
            event: PaneEvent::Awareness(_, Query::TeamStatus, reply),
        } = rx.recv_timeout(Duration::from_secs(5)).unwrap()
        else {
            panic!("unexpected request")
        };
        assert!(reply.send(&response.to_string()));
        let out = child.wait_with_output().unwrap();
        let value: Value = serde_json::from_slice(&out.stdout).unwrap();
        assert_eq!(out.status.success(), version == 1);
        if version == 1 {
            assert_eq!(value, expected)
        } else {
            assert_eq!(value["error"], "unavailable")
        }
    }
}
