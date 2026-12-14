use ridge::agent::sessions::{self, Keeper, Snapshot, TabSnap, WindowSnap};

#[test]
fn an_unchanged_snapshot_is_still_due_after_a_failed_write() {
    let mut keeper = Keeper::new(Snapshot::default());
    let current = Snapshot {
        windows: vec![WindowSnap {
            tabs: vec![TabSnap {
                cwd: Some(std::env::temp_dir()),
                ..Default::default()
            }],
            ..Default::default()
        }],
    };
    // A file cannot be a parent directory. Use the running test executable
    // as that parent so the write fails without altering any session files.
    let impossible = std::env::current_exe().unwrap().join("sessions.json");
    let pending = keeper.to_save(current.clone(), true).expect("new snapshot");
    sessions::save(&impossible, pending).expect_err("write below a file must fail");
    assert!(
        keeper.to_save(current, true).is_some(),
        "The failed save was treated as successful"
    );
}
