use crate::{CommandRunner, Native, Settings, atomic_write};
use anyhow::{Context, Result, bail, ensure};
use std::{
    fs, io,
    os::unix::fs::symlink,
    path::{Path, PathBuf},
};

pub const SKILLS: [&str; 3] = [
    "cosmic-config-ron",
    "diagnose-crash",
    "libcosmic-applet-dev",
];
const PREFS: [&str; 9] = [
    "default_agent",
    "agent_profiles",
    "terminal_profile",
    "terminal_cmd",
    "guardrails",
    "providers",
    "fallback_workdir",
    "muted_apps",
    "chat_choice",
];
pub fn repo(s: &Settings) -> Result<PathBuf> {
    let path = s.read("sync_repo", s.data.join("sync"))?;
    ensure!(path.is_absolute(), "sync_repo must be absolute");
    Ok(path)
}
fn git(dir: &Path, args: &[&str]) -> Result<String> {
    let out = Native
        .blocking_command("git")
        .arg("-C")
        .arg(dir)
        .env("GIT_TERMINAL_PROMPT", "0")
        .args(args)
        .output()?;
    ensure!(
        out.status.success(),
        "git {}: {}",
        args[0],
        String::from_utf8_lossy(&out.stderr)
    );
    Ok(String::from_utf8(out.stdout)?.trim().to_owned())
}
fn optional(path: &Path) -> Result<Option<Vec<u8>>> {
    match fs::read(path) {
        Ok(v) => Ok(Some(v)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e.into()),
    }
}
fn validate(key: &str, data: &[u8]) -> Result<()> {
    match key {
        "default_agent" => crate::validate_agent(&ron::de::from_bytes::<String>(data)?)?,
        "agent_profiles" => {
            let profiles = ron::de::from_bytes::<
                std::collections::BTreeMap<String, crate::agents::AgentProfile>,
            >(data)?;
            for p in profiles.values() {
                crate::validate_agent(&p.binary)?;
            }
        }
        "providers" => {
            for provider in ron::de::from_bytes::<crate::providers::Registry>(data)?.values() {
                provider.validate()?;
            }
        }
        "guardrails" => {
            ron::de::from_bytes::<crate::agents::GuardrailPolicy>(data)?;
        }
        "terminal_profile" => {
            ron::de::from_bytes::<crate::agents::TerminalProfile>(data)?;
        }
        "muted_apps" | "terminal_cmd" => {
            ron::de::from_bytes::<Vec<String>>(data)?;
        }
        "fallback_workdir" => {
            ensure!(
                ron::de::from_bytes::<PathBuf>(data)?.is_absolute(),
                "Expected an absolute workspace"
            );
        }
        "chat_choice" => {
            ron::de::from_bytes::<(String, String)>(data)?;
        }
        _ => bail!("Unknown portable setting {key}"),
    }
    Ok(())
}
pub fn reconcile(s: &Settings) -> Result<()> {
    let root = repo(s)?;
    fs::create_dir_all(&root)?;
    fs::create_dir_all(&s.cache)?;
    let lock = fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(s.cache.join("sync.lock"))?;
    lock.lock()?;
    if !root.join(".git").exists() {
        git(&root, &["init", "-b", "main"])?;
    }
    ensure!(
        !root.join(".git/rebase-merge").exists()
            && !root.join(".git/rebase-apply").exists()
            && git(&root, &["diff", "--name-only", "--diff-filter=U"])?.is_empty(),
        "Resolve the pending Git operation in {}",
        root.display()
    );
    let remote = git(&root, &["remote"])?.lines().any(|v| v == "origin");
    for sub in ["skills", "usage", "config"] {
        fs::create_dir_all(root.join(sub))?;
    }
    let mut initial = std::collections::BTreeMap::new();
    // Stage local portable changes before rebasing. Preserve conflicting edits in Git.
    for key in PREFS {
        let local = optional(&s.directory.join(key))?;
        initial.insert(key, local.clone());
        let shared = optional(&root.join("config").join(key))?;
        let base = optional(&s.cache.join("sync-base").join(key))?;
        if let Some(data) = local
            && Some(&data) != base.as_ref()
            && Some(&data) != shared.as_ref()
        {
            ensure!(
                shared.is_none() || shared == base,
                "Conflicting preference {key}. Reconcile the two copies before syncing."
            );
            validate(key, &data)?;
            atomic_write(&root.join("config").join(key), &data)?;
        }
    }
    let mut paths = vec!["skills".to_string(), "usage".to_string()];
    paths.extend(
        PREFS
            .iter()
            .filter(|key| root.join("config").join(key).is_file())
            .map(|key| format!("config/{key}")),
    );
    let paths: Vec<_> = paths.iter().map(String::as_str).collect();
    let mut add = vec!["add", "--"];
    add.extend_from_slice(&paths);
    git(&root, &add)?;
    if !git(&root, &["diff", "--cached", "--name-only"])?.is_empty() {
        let mut commit = vec![
            "commit",
            "--only",
            "-m",
            "Sync Space Tether preferences, skills and usage",
            "--",
        ];
        // Git rejects empty, untracked directories in a path-limited commit.
        let staged = git(&root, &["diff", "--cached", "--name-only"])?;
        commit.extend(staged.lines().filter(|p| {
            paths.iter().any(|root| {
                p == root
                    || p.strip_prefix(root)
                        .is_some_and(|tail| tail.starts_with('/'))
            })
        }));
        if commit.len() > 5 {
            git(&root, &commit)?;
        }
    }
    if remote {
        let branch = git(&root, &["branch", "--show-current"])?;
        ensure!(!branch.is_empty(), "Sync repo requires a branch");
        if !git(
            &root,
            &[
                "ls-remote",
                "--heads",
                "origin",
                &format!("refs/heads/{branch}"),
            ],
        )?
        .is_empty()
        {
            git(&root, &["pull", "--rebase", "origin", &branch])?;
        }
        if !git(&root, &["branch", "--list", &branch])?.is_empty() {
            git(&root, &["push", "-u", "origin", &branch])?;
        }
    }
    for key in PREFS {
        if let Some(data) = optional(&root.join("config").join(key))? {
            validate(key, &data)?;
            ensure!(
                optional(&s.directory.join(key))? == initial[key],
                "Local preference {key} changed during sync. Retry after reconciling concurrent edits."
            );
            s.apply(key, &data)?;
            atomic_write(&s.cache.join("sync-base").join(key), &data)?;
        }
    }
    Ok(())
}
fn harness_dir(s: &Settings, harness: &str) -> Result<PathBuf> {
    Ok(match harness {
        "codex" => std::env::var_os("CODEX_HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|| s.home.join(".codex"))
            .join("skills"),
        "claude" => s.home.join(".claude/skills"),
        "opencode" => cosmic_config::get_config_dir()
            .context("Missing config root")?
            .join("opencode/skills"),
        _ => bail!("Unknown harness {harness}"),
    })
}
pub fn skills_linked(s: &Settings, harness: &str) -> Result<bool> {
    let root = harness_dir(s, harness)?;
    let shared = repo(s)?.join("skills");
    Ok(SKILLS
        .iter()
        .all(|name| root.join(name).read_link().ok() == Some(shared.join(name))))
}
pub fn unlink_skills(s: &Settings, harness: &str) -> Result<()> {
    let root = harness_dir(s, harness)?;
    let shared = repo(s)?.join("skills");
    for name in SKILLS {
        let target = root.join(name);
        if target.read_link().ok() == Some(shared.join(name)) {
            fs::remove_file(target)?;
        }
    }
    Ok(())
}
pub fn link_skills(s: &Settings, harness: &str) -> Result<()> {
    let shared = repo(s)?.join("skills");
    let root = harness_dir(s, harness)?;
    fs::create_dir_all(&root)?;
    for (name, body) in SKILLS.into_iter().zip([
        include_str!("../../../skills/cosmic-config-ron/SKILL.md"),
        include_str!("../../../skills/diagnose-crash/SKILL.md"),
        include_str!("../../../skills/libcosmic-applet-dev/SKILL.md"),
    ]) {
        let source = shared.join(name);
        fs::create_dir_all(&source)?;
        let doc = source.join("SKILL.md");
        if !doc.exists() {
            atomic_write(&doc, body.as_bytes())?;
        }
        let target = root.join(name);
        if target.read_link().ok().as_ref() == Some(&source) {
            continue;
        }
        symlink(&source, &target).with_context(|| format!("Cannot link {}", target.display()))?;
    }
    Ok(())
}
