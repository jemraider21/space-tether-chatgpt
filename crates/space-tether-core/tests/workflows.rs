use serde_json::{Value, json};
use space_tether_common::APP_ID;
use std::{
    ffi::OsStr,
    fs,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    process::{Command, Output},
};
use tempfile::TempDir;

struct Home(TempDir);
impl Home {
    fn new() -> Self {
        let home = Self(tempfile::tempdir().unwrap());
        for sub in ["Work", "bin", "config", "run", "data", "cache"] {
            fs::create_dir_all(home.path(sub)).unwrap();
        }
        home
    }
    fn path(&self, sub: &str) -> PathBuf {
        self.0.path().join(sub)
    }
    fn cmd(&self) -> Command {
        let mut c = Command::new(env!("CARGO_BIN_EXE_tether"));
        c.env("HOME", self.0.path())
            .env("XDG_CONFIG_HOME", self.path("config"))
            .env("XDG_DATA_HOME", self.path("data"))
            .env("XDG_CACHE_HOME", self.path("cache"))
            .env("CODEX_HOME", self.path(".codex"))
            .env("XDG_RUNTIME_DIR", self.path("run"))
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_AUTHOR_NAME", "Fixture")
            .env("GIT_AUTHOR_EMAIL", "fixture@example.invalid")
            .env("GIT_COMMITTER_NAME", "Fixture")
            .env("GIT_COMMITTER_EMAIL", "fixture@example.invalid")
            .env(
                "PATH",
                format!("{}:/usr/bin:/bin", self.path("bin").display()),
            )
            .current_dir(self.path("Work"));
        c
    }
    fn run(&self, args: &[&str]) -> String {
        success(self.cmd().args(args).output().unwrap())
    }
    fn config(&self) -> PathBuf {
        self.path("config/cosmic").join(APP_ID).join("v1")
    }
}
fn success(o: Output) -> String {
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    String::from_utf8(o.stdout).unwrap()
}
fn git(dir: &Path, args: impl IntoIterator<Item = impl AsRef<OsStr>>) {
    success(
        Command::new("git")
            .arg("-C")
            .arg(dir)
            .args(args)
            .output()
            .unwrap(),
    );
}

#[test]
fn guardrails_use_the_resolved_workspace_and_each_agent_override() {
    let h = Home::new();
    let shims = h.path(".local/share/mise/shims");
    fs::create_dir_all(&shims).unwrap();
    let fake = shims.join("codex");
    fs::write(&fake, "#!/bin/sh\nprintf '%s\\n' \"$@\"\n").unwrap();
    fs::set_permissions(&fake, fs::Permissions::from_mode(0o755)).unwrap();
    h.run(&[
        "guardrail",
        "allowlisted",
        "--workspace",
        h.path("Work").to_str().unwrap(),
    ]);
    let out = h.run(&["prompt", "--", "--literal prompt"]);
    assert!(out.contains("never\n--sandbox\nworkspace-write"));
    assert!(out.ends_with("exec\n--\n--literal prompt\n"));
    let outside = success(
        h.cmd()
            .current_dir(h.path("data"))
            .args(["prompt", "check"])
            .output()
            .unwrap(),
    );
    assert!(outside.contains("on-request"));
    h.run(&["guardrail", "ask", "--agent", "codex"]);
    assert!(h.run(&["prompt", "check"]).contains("on-request"));
    assert!(h.config().join("guardrails.bak").is_file());
}
#[test]
fn usage_merges_machines_and_skills_link_idempotently() {
    let h = Home::new();
    let codex = h.path(".codex/sessions");
    fs::create_dir_all(&codex).unwrap();
    let record = json!({"timestamp":"2026-11-20T22:00:00Z","payload":{"type":"token_count","info":{"last_token_usage":{"total_tokens":40}},"rate_limits":{"primary":{"used_percent":12},"secondary":{"used_percent":2}}}});
    fs::write(
        codex.join("fixture.jsonl"),
        format!("bad partial record\n{record}\n"),
    )
    .unwrap();
    let repo = h.path("data/space-tether/sync");
    fs::create_dir_all(repo.join("usage")).unwrap();
    fs::write(
        repo.join("usage/other-host.json"),
        r#"{"daily":{"2026-11-20":{"codex":9}}}"#,
    )
    .unwrap();
    for _ in 0..2 {
        h.run(&["usage-sync"]);
        h.run(&["skills", "sync"]);
    }
    let snapshot: Value =
        serde_json::from_slice(&fs::read(h.path("cache/space-tether/usage.json")).unwrap())
            .unwrap();
    assert_eq!(snapshot["daily"]["2026-11-20"]["codex"], 49);
    assert_eq!(snapshot["quotas"]["codex"]["session"], 12.0);
    assert!(h.path(".codex/skills/diagnose-crash").is_symlink());
    assert!(
        h.path("config/opencode/skills/libcosmic-applet-dev/SKILL.md")
            .is_file()
    );
}
#[test]
fn two_machines_exchange_preferences_through_a_real_git_remote() {
    let first = Home::new();
    let second = Home::new();
    let bare = tempfile::tempdir().unwrap();
    git(bare.path(), ["init", "--bare", "--initial-branch=main"]);
    for h in [&first, &second] {
        let root = h.path("data/space-tether");
        fs::create_dir_all(&root).unwrap();
        git(
            &root,
            [
                OsStr::new("clone"),
                bare.path().as_os_str(),
                OsStr::new("sync"),
            ],
        );
    }
    first.run(&["default", "claude"]);
    first.run(&["sync"]);
    second.run(&["sync"]);
    assert_eq!(second.run(&["default"]), "claude\n");
    second.run(&["default", "gemini"]);
    second.run(&["sync"]);
    first.run(&["sync"]);
    assert_eq!(first.run(&["default"]), "gemini\n");
}

#[test]
fn discovers_local_servers_and_polls_quota_independently() {
    use std::{
        io::{BufRead, BufReader, Write},
        net::TcpListener,
    };
    let home = Home::new();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let worker = std::thread::spawn(move || {
        for _ in 0..3 {
            let (mut socket, _) = listener.accept().unwrap();
            let mut reader = BufReader::new(&mut socket);
            let mut request = String::new();
            reader.read_line(&mut request).unwrap();
            loop {
                let mut line = String::new();
                reader.read_line(&mut line).unwrap();
                if line == "\r\n" {
                    break;
                }
            }
            let body = if request.starts_with("GET /api/tags ") {
                json!({"models":[{"name":"local-test","details":{"quantization_level":"Q4","parameter_size":"4B"}}]})
            } else if request.starts_with("GET /api/v1/models ") {
                json!({"models":[{"key":"studio-test"}]})
            } else {
                assert!(request.starts_with("GET /quota "));
                json!({"five_hour":{"utilization":32.0},"seven_day":{"utilization":7.0}})
            };
            let bytes = body.to_string();
            write!(
                socket,
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                bytes.len(),
                bytes
            )
            .unwrap();
        }
    });
    home.run(&[
        "provider",
        "ollama",
        "ollama",
        &url,
        "--quota-path",
        "quota",
    ]);
    home.run(&["provider", "lmstudio", "lmstudio", &url]);
    let listing = home.run(&["discover"]);
    assert!(listing.contains("studio-test"));
    assert!(listing.contains("local-test"));
    home.run(&["usage-sync"]);
    worker.join().unwrap();
    let snapshot: Value =
        serde_json::from_slice(&fs::read(home.path("cache/space-tether/usage.json")).unwrap())
            .unwrap();
    assert_eq!(snapshot["quotas"]["ollama"]["weekly"], 7.0);
    let cached = home.run(&["discover"]);
    assert!(cached.contains("local-test"));
}
