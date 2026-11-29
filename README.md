# Space Tether

Space Tether integrates coding agents with COSMIC Desktop. The Rust workspace provides the `tether` CLI, a desktop hub with streaming chat, a usage and launcher applet, a blocked-session applet, and a user service for crash diagnosis. The [project specification](./Space%20Tether%20%E2%80%94%20Project%20Specification%20%26%20Architecture.pdf) describes the four phases.

## Install

On Linux, build with a current stable Rust toolchain, Git, pkg-config, a C/C++ toolchain and the native development libraries required by libcosmic (including Wayland, xkbcommon, fontconfig and libudev). The installer uses Just, Bash and Python 3.

```sh
just install
systemctl --user daemon-reload
systemctl --user enable --now space-tether-usage.timer space-tether-crash.service
```

The default prefix is `~/.local`. Include its `bin` directory in your desktop session's PATH. Open **Space Tether** in the application launcher. In COSMIC panel settings, add **Space Tether Agents** and **Space Tether Watch**. To install only the CLI, use `cargo install --locked --path crates/space-tether-core`.

| Component | What it does |
| --- | --- |
| Shared library and CLI | Read versioned RON settings, launch agents, manage profiles, discover models, stream prompts, store credentials and sync preferences |
| Agents applet | Switch agents, inspect observed session and weekly quotas, sync usage or open settings. Middle-click launches the selected agent |
| Desktop hub | Configure launch and approval settings, install provider tools, choose a local model based on RAM, view daily tokens, chat with models and review crash history |
| Watch applet and crash service | Display reported session states, select a tmux pane, request Wayland window activation and offer agent-assisted crash diagnosis |

## Agents and providers

```sh
tether default                            # Initially codex
tether default claude
tether terminal cosmic-term -e
tether launch
tether prompt "Explain this workspace"
tether discover
```

CLI-backed requests run the installed agent with its own authentication. Discovery checks PATH and mise shims. Codex and Claude have login-status probes. The hub can install missing CLIs with mise globally or in the selected workspace. Desktop links use the provider website when a corresponding desktop entry is absent.

Ollama and LM Studio are probed at their default loopback ports. You can also register cloud or custom endpoints. Discovery caches the latest successful model list per provider. Chat supports OpenAI-compatible, Anthropic-compatible and Gemini streaming responses. To use a key, save it through **Agents & setup** or pipe it to `tether secret NAME`. Keys and bearer tokens are stored through oo7 in Linux Secret Service, bound to both the provider name and endpoint.

```sh
tether provider local openai http://localhost:8000/v1
tether prompt "Summarize this paragraph" --provider local --model my-model
tether provider gemini gemini https://generativelanguage.googleapis.com/v1beta --auth api-key
tether agent local-codex codex --provider ollama --model phi4-mini
tether default local-codex
```

**Chat** streams into the hub. **Launch in terminal** starts the configured agent CLI. Direct API chat uses the keyring. Terminal profiles use the agent's own credentials and supported provider options. Choose a model available at the selected endpoint.

## Settings and approval rules

Each file in `$XDG_CONFIG_HOME/cosmic/io.github.jemraider21.SpaceTether/v1/` contains a single RON value. The config root defaults to `~/.config`. Writes are atomic and save the prior value in a sibling `.bak` file. The original `terminal_cmd` array remains readable. New terminal settings use `terminal_profile` with `binary` and `exec_args`.

Launching from the home directory uses `fallback_workdir`, which defaults to `~/Work` and must exist. Launches from another directory retain that workspace. Approval settings select each agent's native permission mode. Codex automatic approval retains its workspace sandbox. Workspace matching uses canonical paths.

```sh
tether guardrail allowlisted --workspace "$PWD"
tether guardrail ask --agent claude
```

Automated diagnosis has an independent `automated_auto` setting, disabled by default. Unknown custom executables support interactive launch. Noninteractive prompts and automated sessions require a recognized agent adapter.

## Usage and multi-machine sync

The 15-minute user timer invokes `tether usage-sync`. It reads Codex and Claude JSONL usage records and writes aggregate counts and observed quotas to `$XDG_CACHE_HOME/space-tether/usage.json`. The applet watches that cache and the settings directory. Each machine writes a separate usage record. A provider can supply a quota endpoint with `tether provider ... --quota-path PATH`. The poller recognizes five-hour/seven-day utilization and primary/secondary used-percent windows. A failed endpoint falls back to available log observations.

`tether sync` initializes a dedicated Git checkout in `~/.local/share/space-tether/sync`. It exchanges portable preferences under `config/`, linked skills under `skills/`, and summaries under `usage/<hostname>.json`. Configure Git author identity for commits. To sync multiple machines, clone your own **private settings repository** at this location or configure its `origin` there. This repository holds personal settings and metrics and is separate from the Space Tether source repository. Set the `sync_repo` RON key to select another existing or new checkout. Once initialized, usage polling also attempts Git sync. Conflicting preferences produce an error for reconciliation in that checkout.

## Skills, session supervision and crashes

```sh
tether skills sync
tether skills unlink --harness codex
tether theme-sync
systemctl --user enable --now space-tether-theme.path
```

The skill pack covers COSMIC RON settings, applet development and crash diagnosis. Each harness receives symlinks to its shared skill directories. Unlink removes only links owned by Space Tether. Theme sync generates an OpenCode V2 theme named `space-tether` from the light and dark COSMIC accents. Select it in OpenCode's theme picker. The theme base and its MIT notice are in `crates/space-tether-common/assets/`.

Send reports from your session manager, tmux monitor or agent hooks while the Watch applet is running.

```sh
tether watch-report build-1 active
tether watch-report build-1 blocked --pane "$TMUX_PANE"
tether watch-report build-1 done
```

`tether watch-hook` accepts Claude Code hook JSON on stdin. Configure it as a command hook for SessionStart, PermissionRequest, Notification, UserPromptSubmit, PostToolUse, Stop and SessionEnd. For other producers, the socket at `$XDG_RUNTIME_DIR/space-tether-watch.sock` accepts newline-delimited JSON with a session name, state, optional tmux pane and optional foreign-toplevel identifier (`window`). Supplying `--window ID` lets the applet request activation of the exact window. A notification directs you back to the terminal when activation is unavailable.

The crash service follows systemd-coredump journal events and filters muted executables and repeats within 60 seconds. **Diagnose with Agent** opens the configured terminal with the crash PID and timestamp. **Mute App** saves the executable in settings. This workflow requires journal access, a notification server with action support, and the selected agent. Backtraces require coredump access and debugging tools.

## Verification

```sh
cargo fmt --all --check
cargo test --workspace --locked
cargo clippy --workspace --all-targets --locked -- -D warnings
```

Tests use temporary workspaces, local Git checkouts, loopback model servers and simulated crash events. The provider tests need permission to bind a loopback socket. The native installer can be staged with `just install /tmp/space-tether-stage debug`. Installing into a staging prefix leaves service activation and panel setup to the desktop user.
