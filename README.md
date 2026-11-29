# Space Tether

Space Tether brings coding agents into COSMIC Desktop. The first Phase 1 milestone provides the `tether` launcher and shared configuration library. The [project specification](./Space%20Tether%20%E2%80%94%20Project%20Specification%20%26%20Architecture.pdf) describes the planned desktop hub, panel applets, usage tracking, and crash diagnosis.

## Try the CLI

From the repository root on Linux with a current stable Rust toolchain:

```sh
cargo install --locked --path crates/space-tether-core
tether default           # Print the selected executable (initially codex)
tether default claude    # Select an installed agent
tether launch            # Open it in a terminal in the current workspace
```

Put Cargo's installation directory (usually `~/.cargo/bin`) on your PATH. Launching requires the selected agent and terminal to be installed.

## Configuration

Settings live in `$XDG_CONFIG_HOME/cosmic/io.github.jemraider21.SpaceTether/v1/`, with `~/.config` as the default configuration root. Each file holds one RON value. Missing keys use the defaults below.

| File | Default | Purpose |
| --- | --- | --- |
| `default_agent` | `"codex"` | Agent executable. Set it with `tether default NAME`. |
| `terminal_cmd` | `["cosmic-term", "-e"]` | Terminal executable and arguments. The launcher appends the agent as one argument. |
| `fallback_workdir` | The absolute path to `~/Work` | Existing directory to use when launching from your home directory. |

To use Kitty, for example, put `["kitty"]` in the `terminal_cmd` file. When launching from home, create `~/Work` first or set `fallback_workdir` to a quoted absolute path to an existing workspace.

## Development

```sh
cargo fmt --all --check
cargo test --workspace --locked
cargo clippy --workspace --all-targets --locked -- -D warnings
```
