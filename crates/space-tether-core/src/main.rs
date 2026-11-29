use anyhow::{Context, Result, ensure};
use clap::{Parser, Subcommand, ValueEnum};
use space_tether_common::{
    CommandRunner, Native, Settings,
    agents::{self, Approval, GuardrailPolicy, TerminalProfile},
    providers::{self, Adapter, Auth, Provider},
    sync, usage, watch,
};
use std::{
    io::{self, IsTerminal, Read, Write},
    os::unix::process::CommandExt,
    path::PathBuf,
};

#[derive(Parser)]
#[command(name = "tether", version, about = "Coding agents on COSMIC Desktop")]
struct Cli {
    #[command(subcommand)]
    command: Command,
}
#[derive(Subcommand)]
enum Command {
    /// Print or select the default agent.
    Default { name: Option<String> },
    /// Save a named agent profile for use with tether default.
    Agent {
        name: String,
        binary: String,
        #[arg(long)]
        model: Option<String>,
        #[arg(long)]
        provider: Option<String>,
    },
    /// Start an interactive agent.
    Launch,
    /// Stream a prompt through the default CLI or a configured API.
    Prompt {
        text: String,
        #[arg(long, requires = "model")]
        provider: Option<String>,
        #[arg(long, requires = "provider")]
        model: Option<String>,
    },
    /// Discover agent tools, terminals and model servers.
    Discover,
    /// Save a provider profile. The base URL includes the API version for cloud adapters.
    Provider {
        name: String,
        #[arg(value_enum)]
        adapter: Api,
        base: String,
        #[arg(long, value_enum, default_value = "none")]
        auth: Credential,
        #[arg(long)]
        quota_path: Option<String>,
    },
    /// Read the provider credential from piped standard input.
    Secret { name: String },
    /// Set the terminal executable and its arguments.
    Terminal {
        binary: String,
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        exec_args: Vec<String>,
    },
    /// Configure interactive approval rules.
    Guardrail {
        #[arg(value_enum)]
        mode: Mode,
        #[arg(long)]
        agent: Option<String>,
        #[arg(long)]
        workspace: Vec<PathBuf>,
        #[arg(long)]
        automated_auto: Option<bool>,
    },
    /// Merge portable preferences, skills and usage through the sync Git checkout.
    Sync,
    /// Collect per-machine usage and refresh the panel cache.
    UsageSync,
    /// Generate the OpenCode theme from COSMIC accents.
    ThemeSync,
    /// Start an interactive applet development session.
    BuildApplet,
    Skills {
        #[command(subcommand)]
        action: Skills,
    },
    /// Accept a Claude Code hook event on stdin.
    WatchHook,
    /// Send a session state change to the watch applet.
    WatchReport {
        session: String,
        #[arg(value_enum)]
        state: Status,
        #[arg(long)]
        pane: Option<String>,
        #[arg(long)]
        window: Option<String>,
    },
}
#[derive(Clone, ValueEnum)]
enum Api {
    Openai,
    Anthropic,
    Gemini,
    Ollama,
    Lmstudio,
}
#[derive(Clone, ValueEnum)]
enum Credential {
    None,
    ApiKey,
    Bearer,
}
#[derive(Clone, ValueEnum)]
enum Mode {
    Ask,
    Allowlisted,
    Auto,
}
#[derive(Clone, ValueEnum)]
enum Status {
    Active,
    Blocked,
    Done,
}
#[derive(Subcommand)]
enum Skills {
    Unlink {
        #[arg(long)]
        harness: String,
    },
    Sync {
        #[arg(long)]
        harness: Option<String>,
    },
}
#[tokio::main]
async fn main() -> Result<()> {
    let cli = Cli::parse();
    let s = Settings::discover()?;
    match cli.command {
        Command::Default { name: Some(n) } => s.set_default_agent(&n)?,
        Command::Default { name: None } => println!("{}", s.default_agent()?),
        Command::Agent {
            name,
            binary,
            model,
            provider,
        } => {
            if let Some(id) = &provider {
                ensure!(
                    providers::registry(&s)?.contains_key(id),
                    "Unknown provider"
                );
            }
            let mut profiles = s.read(
                "agent_profiles",
                std::collections::BTreeMap::<String, agents::AgentProfile>::new(),
            )?;
            profiles.insert(
                name,
                agents::AgentProfile {
                    binary,
                    model,
                    provider,
                },
            );
            s.write("agent_profiles", &profiles)?;
        }
        Command::Launch => {
            return Err(s.launch_command()?.exec()).context("Cannot launch terminal");
        }
        Command::Prompt {
            text,
            provider,
            model,
        } => {
            if let (Some(name), Some(model)) = (provider, model) {
                providers::registry(&s)?
                    .get(&name)
                    .context("Unknown provider")?
                    .chat(&name, &model, &text, |delta| {
                        print!("{delta}");
                        let _ = io::stdout().flush();
                    })
                    .await?;
                println!();
            } else {
                return Err(s.agent_command(&Native, Some(&text), false, false)?.exec())
                    .context("Cannot start agent");
            }
        }
        Command::Discover => {
            for name in agents::AGENTS {
                if let Some(path) = agents::executable(name) {
                    println!("{name}: {}", path.display());
                    let args = match name {
                        "codex" => Some(["login", "status"]),
                        "claude" => Some(["auth", "status"]),
                        _ => None,
                    };
                    if let Some(args) = args {
                        let mut cmd = Native.command(path.to_str().context("Invalid tool path")?);
                        cmd.args(args).kill_on_drop(true);
                        if let Ok(Ok(out)) =
                            tokio::time::timeout(std::time::Duration::from_secs(4), cmd.output())
                                .await
                        {
                            println!("  authenticated: {}", out.status.success());
                        }
                    }
                }
            }
            for tool in space_tether_common::tools::DESKTOP {
                println!(
                    "{}: {}",
                    tool.name,
                    if tool.installed(&s) {
                        "installed"
                    } else {
                        "available online"
                    }
                );
            }
            println!(
                "Terminals: {}",
                serde_json::to_string(&agents::terminals())?
            );
            println!(
                "{}",
                serde_json::to_string_pretty(&providers::discover(&s).await?)?
            );
        }
        Command::Provider {
            name,
            adapter,
            base,
            auth,
            quota_path,
        } => {
            let p = Provider {
                quota_path,
                base,
                adapter: match adapter {
                    Api::Openai => Adapter::OpenAi,
                    Api::Anthropic => Adapter::Anthropic,
                    Api::Gemini => Adapter::Gemini,
                    Api::Ollama => Adapter::Ollama,
                    Api::Lmstudio => Adapter::LmStudio,
                },
                auth: match auth {
                    Credential::None => Auth::None,
                    Credential::ApiKey => Auth::ApiKey,
                    Credential::Bearer => Auth::Bearer,
                },
            };
            p.validate()?;
            let mut profiles = providers::registry(&s)?;
            profiles.insert(name, p);
            s.write("providers", &profiles)?;
        }
        Command::Secret { name } => {
            ensure!(!io::stdin().is_terminal(), "Pipe the secret to stdin");
            let mut secret = String::new();
            io::stdin().read_to_string(&mut secret)?;
            providers::registry(&s)?
                .get(&name)
                .context("Unknown provider")?
                .store(&name, secret.trim_end_matches(['\n', '\r']))
                .await?;
        }
        Command::Terminal { binary, exec_args } => {
            ensure!(!binary.is_empty(), "Empty terminal");
            s.write("terminal_profile", &TerminalProfile { binary, exec_args })?;
        }
        Command::Guardrail {
            mode,
            agent,
            workspace,
            automated_auto,
        } => {
            let mut policy = s.read("guardrails", GuardrailPolicy::default())?;
            let mode = match mode {
                Mode::Ask => Approval::Ask,
                Mode::Auto => Approval::Auto,
                Mode::Allowlisted => Approval::Allowlisted,
            };
            if let Some(name) = agent {
                policy.overrides.insert(name, mode);
            } else {
                policy.default = mode;
            }
            for dir in workspace {
                let dir = dir.canonicalize()?;
                ensure!(dir.is_dir(), "Expected workspace directory");
                if !policy.workspaces.contains(&dir) {
                    policy.workspaces.push(dir);
                }
            }
            if let Some(auto) = automated_auto {
                policy.automated_auto = auto;
            }
            s.write("guardrails", &policy)?;
        }
        Command::Sync => sync::reconcile(&s)?,
        Command::ThemeSync => space_tether_common::theme::sync(&s)?,
        Command::BuildApplet => return Err(s
            .agent_command(
                &Native,
                Some("Use the libcosmic-applet-dev skill to help me build a native panel applet."),
                true,
                false,
            )?
            .exec())
        .context("Cannot start applet development session"),
        Command::UsageSync => {
            usage::collect(&s).await?;
        }
        Command::Skills {
            action: Skills::Unlink { harness },
        } => sync::unlink_skills(&s, &harness)?,
        Command::Skills {
            action: Skills::Sync { harness },
        } => {
            if let Some(name) = harness {
                sync::link_skills(&s, &name)?;
            } else {
                for name in ["claude", "codex", "opencode"] {
                    sync::link_skills(&s, name)?;
                }
            }
        }
        Command::WatchHook => {
            let event: serde_json::Value = serde_json::from_reader(io::stdin().take(1024 * 1024))?;
            let state = match event["hook_event_name"].as_str() {
                Some("SessionStart" | "UserPromptSubmit" | "PostToolUse") => watch::State::Active,
                Some("PermissionRequest" | "Notification" | "Stop") => watch::State::Blocked,
                Some("SessionEnd") => watch::State::Done,
                _ => return Ok(()),
            };
            watch::Report {
                session: event["session_id"]
                    .as_str()
                    .context("Missing session id")?
                    .into(),
                state,
                pane: std::env::var("TMUX_PANE").ok(),
                window: std::env::var("SPACE_TETHER_WINDOW").ok(),
            }
            .send()?;
        }
        Command::WatchReport {
            session,
            state,
            pane,
            window,
        } => watch::Report {
            window,
            session,
            pane,
            state: match state {
                Status::Active => watch::State::Active,
                Status::Blocked => watch::State::Blocked,
                Status::Done => watch::State::Done,
            },
        }
        .send()?,
    }
    Ok(())
}
