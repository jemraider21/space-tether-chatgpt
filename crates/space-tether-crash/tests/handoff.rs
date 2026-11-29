use space_tether_common::APP_ID;
use std::{fs, os::unix::fs::PermissionsExt, process::Command};
use tempfile::tempdir;
#[test]
fn crash_notification_deduplicates_and_launches_read_only_diagnosis() {
    let temp = tempdir().unwrap();
    let root = temp.path();
    let bin = root.join("bin");
    fs::create_dir(&bin).unwrap();
    let config = root.join(".config/cosmic").join(APP_ID).join("v1");
    fs::create_dir_all(&config).unwrap();
    fs::create_dir(root.join("Work")).unwrap();
    fs::write(config.join("guardrails"), "(default:Auto)").unwrap();
    fs::write(config.join("muted_apps"), r#"["/usr/bin/muted"]"#).unwrap();
    fs::write(config.join("terminal_cmd"), r#"["test-term"]"#).unwrap();
    let journal = r#"{"COREDUMP_PID":"42","COREDUMP_EXE":"/usr/bin/demo","__REALTIME_TIMESTAMP":"100"}
{"COREDUMP_PID":"43","COREDUMP_EXE":"/usr/bin/demo","__REALTIME_TIMESTAMP":"200"}
{"COREDUMP_PID":"99","COREDUMP_EXE":"/usr/bin/muted","__REALTIME_TIMESTAMP":"300"}"#;
    fs::write(root.join("events"), journal).unwrap();
    for (name, body) in [
        ("journalctl", "cat \"$HOME/events\"; sleep 0.25"),
        ("notify-send", "echo diagnose"),
        ("test-term", "printf '%s\\n' \"$@\" > \"$HOME/args\""),
    ] {
        let file = bin.join(name);
        fs::write(&file, format!("#!/bin/sh\n{body}\n")).unwrap();
        fs::set_permissions(file, fs::Permissions::from_mode(0o755)).unwrap();
    }
    let output = Command::new(env!("CARGO_BIN_EXE_space-tether-crash"))
        .current_dir(root)
        .env("HOME", root)
        .env("PATH", format!("{}:/usr/bin", bin.display()))
        .env("XDG_CONFIG_HOME", root.join(".config"))
        .env("XDG_CACHE_HOME", root.join("cache"))
        .output()
        .unwrap();
    assert!(String::from_utf8_lossy(&output.stderr).contains("Crash journal stopped"));
    let args = fs::read_to_string(root.join("args")).unwrap();
    assert!(args.contains("read-only"));
    assert!(args.contains("PID 42"));
    assert!(!args.contains("never"));
    let records: Vec<serde_json::Value> =
        serde_json::from_slice(&fs::read(root.join("cache/space-tether/crashes.json")).unwrap())
            .unwrap();
    assert_eq!(records.len(), 1);
}
