use std::process::Command;

#[test]
fn reports_version_without_starting_the_daemon() {
    let root = tempfile::tempdir().unwrap();
    let home = root.path().join("skyhand");
    for flag in ["--version", "-V"] {
        let output = Command::new(env!("CARGO_BIN_EXE_skyhand-daemon"))
            .arg(flag)
            .env("SKYHAND_HOME", &home)
            .output()
            .unwrap();
        assert!(output.status.success());
        assert_eq!(
            String::from_utf8(output.stdout).unwrap().trim(),
            format!("Skyhand {}", skyhand_core::VERSION)
        );
        assert!(!home.exists());
    }
}

#[test]
fn installer_probe_does_not_create_a_profile() {
    let root = tempfile::tempdir().unwrap();
    let home = root.path().join("skyhand");
    let status = Command::new(env!("CARGO_BIN_EXE_skyhand-daemon"))
        .arg("--quit-if-idle")
        .env("SKYHAND_HOME", &home)
        .status()
        .unwrap();
    assert!(status.success());
    assert!(!home.exists());
}

#[test]
fn installer_probe_refuses_an_unresponsive_agent() {
    let root = tempfile::tempdir().unwrap();
    let home = root.path().join("skyhand");
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        std::fs::DirBuilder::new()
            .mode(0o700)
            .create(&home)
            .unwrap();
    }
    #[cfg(windows)]
    std::fs::create_dir(&home).unwrap();
    let lock = std::fs::File::create(home.join("agent.lock")).unwrap();
    fs2::FileExt::try_lock_exclusive(&lock).unwrap();
    let probe = || {
        Command::new(env!("CARGO_BIN_EXE_skyhand-daemon"))
            .arg("--quit-if-idle")
            .env("SKYHAND_HOME", &home)
            .output()
            .unwrap()
            .status
    };
    assert!(!probe().success());
    drop(lock);
    assert!(probe().success());
    assert!(!home.join("tasks.sqlite3").exists());
}
