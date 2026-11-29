use crate::{CommandRunner, Settings};
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    env, fs,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    process::Command,
};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TerminalProfile {
    pub binary: String,
    pub exec_args: Vec<String>,
}
#[derive(Default, Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub enum Approval {
    #[default]
    Ask,
    Allowlisted,
    Auto,
}
#[derive(Default, Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
#[serde(deny_unknown_fields)]
pub struct GuardrailPolicy {
    pub default: Approval,
    pub overrides: BTreeMap<String, Approval>,
    pub workspaces: Vec<PathBuf>,
    pub automated_auto: bool,
}
#[derive(Default, Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AgentProfile {
    pub binary: String,
    pub model: Option<String>,
    #[serde(default)]
    pub provider: Option<String>,
}
pub const AGENTS: [&str; 4] = ["codex", "claude", "gemini", "opencode"];
pub fn executable(name: &str) -> Option<PathBuf> {
    let path = env::var_os("PATH").unwrap_or_default();
    let mut dirs: Vec<_> = env::split_paths(&path).collect();
    if let Some(root) = env::var_os("MISE_DATA_DIR")
        .map(PathBuf::from)
        .or_else(|| env::var_os("HOME").map(|p| PathBuf::from(p).join(".local/share/mise")))
    {
        dirs.push(root.join("shims"));
    }
    dirs.into_iter()
        .map(|d| d.join(name))
        .find(|p| fs::metadata(p).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0))
}
pub fn terminals() -> Vec<TerminalProfile> {
    [
        ("cosmic-term", &["-e"][..]),
        ("ghostty", &["-e"]),
        ("alacritty", &["-e"]),
        ("kitty", &[]),
        ("wezterm", &["start", "--"]),
        ("foot", &[]),
    ]
    .into_iter()
    .filter(|(name, _)| executable(name).is_some())
    .map(|(binary, args)| TerminalProfile {
        binary: binary.into(),
        exec_args: args.iter().map(|s| s.to_string()).collect(),
    })
    .collect()
}
impl Settings {
    pub fn terminal(&self) -> Result<TerminalProfile> {
        if self.directory.join("terminal_profile").exists() {
            return self.read(
                "terminal_profile",
                TerminalProfile {
                    binary: "cosmic-term".into(),
                    exec_args: vec![],
                },
            );
        }
        let fallback = terminals().into_iter().next().unwrap_or(TerminalProfile {
            binary: "cosmic-term".into(),
            exec_args: vec!["-e".into()],
        });
        if !self.directory.join("terminal_cmd").exists() {
            return Ok(fallback);
        }
        let args = self.read("terminal_cmd", Vec::<String>::new())?;
        let (bin, rest) = args
            .split_first()
            .context("terminal_cmd must contain a terminal executable")?;
        Ok(TerminalProfile {
            binary: bin.clone(),
            exec_args: rest.to_vec(),
        })
    }
    pub fn agent_command(
        &self,
        runner: &impl CommandRunner,
        prompt: Option<&str>,
        terminal: bool,
        automated: bool,
    ) -> Result<Command> {
        let name = self.default_agent()?;
        let profiles = self.read("agent_profiles", BTreeMap::<String, AgentProfile>::new())?;
        let profile = profiles.get(&name);
        let binary = profile.map_or(&name, |p| &p.binary);
        crate::validate_agent(binary)?;
        let kind = Path::new(binary)
            .file_name()
            .and_then(|p| p.to_str())
            .unwrap_or(binary);
        let dir = self.workdir()?.canonicalize()?;
        let policy = self.read("guardrails", GuardrailPolicy::default())?;
        let mode = *policy.overrides.get(&name).unwrap_or(&policy.default);
        let auto = (!automated || policy.automated_auto)
            && match mode {
                Approval::Ask => false,
                Approval::Auto => true,
                Approval::Allowlisted => policy
                    .workspaces
                    .iter()
                    .any(|p| p.is_absolute() && p.canonicalize().is_ok_and(|p| dir.starts_with(p))),
            };
        let program = executable(binary).unwrap_or_else(|| PathBuf::from(binary));
        let mut cmd = if terminal {
            let t = self.terminal()?;
            let mut c = runner.blocking_command(&t.binary);
            c.args(t.exec_args).arg(&program);
            c
        } else {
            runner.blocking_command(program.to_str().context("Non-UTF8 executable")?)
        };
        cmd.current_dir(dir);
        if let Some(model) = profile.and_then(|p| p.model.as_ref()) {
            cmd.arg("--model").arg(model);
        }
        if let Some(name) = profile.and_then(|p| p.provider.as_deref()) {
            let providers = crate::providers::registry(self)?;
            let provider = providers
                .get(name)
                .context("Unknown agent provider profile")?;
            provider.validate()?;
            match (kind, provider.adapter) {
                (
                    "codex",
                    crate::providers::Adapter::Ollama | crate::providers::Adapter::LmStudio,
                ) => {
                    cmd.args([
                        "--oss",
                        "--local-provider",
                        if provider.adapter == crate::providers::Adapter::Ollama {
                            "ollama"
                        } else {
                            "lmstudio"
                        },
                    ]);
                    cmd.env("CODEX_OSS_BASE_URL", &provider.base);
                }
                (
                    "claude",
                    crate::providers::Adapter::Anthropic
                    | crate::providers::Adapter::Ollama
                    | crate::providers::Adapter::LmStudio,
                ) => {
                    cmd.env("ANTHROPIC_BASE_URL", provider.base.trim_end_matches("/v1"));
                }
                ("gemini", crate::providers::Adapter::Gemini) => {
                    cmd.env(
                        "GOOGLE_GEMINI_BASE_URL",
                        provider.base.trim_end_matches("/v1beta"),
                    );
                }
                ("opencode", _) => {
                    ensure!(
                        profile
                            .and_then(|p| p.model.as_ref())
                            .is_some_and(|m| m.starts_with(&format!("{name}/"))),
                        "OpenCode requires a configured provider/model ID"
                    );
                }
                _ => bail!(
                    "Unsupported terminal provider for {kind}. Use tether prompt --provider for direct API requests."
                ),
            }
        }
        match kind {
            "codex" => {
                cmd.args([
                    "--ask-for-approval",
                    if auto { "never" } else { "on-request" },
                    "--sandbox",
                    if automated && !auto {
                        "read-only"
                    } else {
                        "workspace-write"
                    },
                ]);
                if !terminal {
                    cmd.arg("exec");
                }
            }
            "claude" => {
                cmd.args([
                    "--permission-mode",
                    if auto {
                        "bypassPermissions"
                    } else if automated {
                        "plan"
                    } else {
                        "default"
                    },
                ]);
                if !terminal {
                    cmd.args([
                        "--verbose",
                        "--output-format",
                        "stream-json",
                        "--include-partial-messages",
                        "-p",
                    ]);
                }
            }
            "gemini" => {
                cmd.args([
                    "--approval-mode",
                    if auto {
                        "yolo"
                    } else if automated {
                        "plan"
                    } else {
                        "default"
                    },
                ]);
                if !terminal {
                    cmd.args(["--output-format", "stream-json", "-p"]);
                } else if prompt.is_some() {
                    cmd.arg("-i");
                }
            }
            "opencode" => {
                let effect = if auto { "allow" } else { "ask" };
                let policy = serde_json::json!({"permissions":[{"action":"*","resource":"*","effect":effect}]});
                cmd.env("OPENCODE_CONFIG_CONTENT", policy.to_string());
                if automated {
                    cmd.args(["--agent", "plan"]);
                }
                if !terminal {
                    cmd.arg("run");
                }
            }
            _ if automated || auto || !terminal => bail!("No approval/prompt adapter for {kind}"),
            _ => (),
        }
        if let Some(text) = prompt {
            if kind == "opencode" && terminal {
                cmd.arg("--prompt");
            } else if kind != "gemini" {
                cmd.arg("--");
            }
            cmd.arg(text);
        }
        Ok(cmd)
    }
}
