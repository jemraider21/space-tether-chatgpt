use anyhow::{Context, Result};
use clap::{Parser, Subcommand};
use space_tether_common::Settings;
use std::os::unix::process::CommandExt;

#[derive(Parser)]
#[command(
    name = "tether",
    version,
    about = "Launch coding agents on COSMIC Desktop"
)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Print or set the default agent executable.
    Default { name: Option<String> },
    /// Open the default agent in the configured terminal.
    Launch,
}

fn main() -> Result<()> {
    let cli = Cli::parse();
    let settings = Settings::discover()?;
    match cli.command {
        Command::Default { name: Some(name) } => settings.set_default_agent(&name),
        Command::Default { name: None } => {
            println!("{}", settings.default_agent()?);
            Ok(())
        }
        Command::Launch => {
            let mut command = settings.launch_command()?;
            let error = command.exec();
            Err(error)
                .with_context(|| format!("Cannot launch terminal {:?}", command.get_program()))
        }
    }
}
