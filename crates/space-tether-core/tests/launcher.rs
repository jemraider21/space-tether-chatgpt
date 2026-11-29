use space_tether_common::APP_ID;
use std::{fs, path::Path, process::Command};

fn tether(home: &Path) -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_tether"));
    cmd.env("HOME", home)
        .env("XDG_CONFIG_HOME", home.join(".config"))
        .current_dir(home);
    cmd
}

#[test]
fn launches_saved_agent_in_fallback_workspace() {
    let temp = tempfile::tempdir().unwrap();
    let home = temp.path();
    let work = home.join("Work");
    fs::create_dir(&work).unwrap();
    let initial = tether(home).arg("default").output().unwrap();
    assert!(initial.status.success());
    assert_eq!(initial.stdout, b"codex\n");

    let agent = "an agent with spaces";
    assert!(
        tether(home)
            .args(["default", agent])
            .status()
            .unwrap()
            .success()
    );
    let config = home.join(".config/cosmic").join(APP_ID).join("v1");
    fs::write(
        config.join("terminal_cmd"),
        r#"["sh", "-c", "pwd; echo $#; echo \"$1\"", "sh"]"#,
    )
    .unwrap();
    let output = tether(home).arg("launch").output().unwrap();
    assert!(output.status.success(), "{:?}", output);
    assert_eq!(
        String::from_utf8(output.stdout).unwrap(),
        format!("{}\n1\n{agent}\n", work.display())
    );

    fs::write(config.join("default_agent"), "(").unwrap();
    let invalid = tether(home).arg("launch").output().unwrap();
    assert!(!invalid.status.success());
    assert!(String::from_utf8_lossy(&invalid.stderr).contains("Invalid RON"));
}
