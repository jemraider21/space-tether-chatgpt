//! Shared access to Space Tether's versioned COSMIC settings.
use anyhow::{Context, Result, ensure};
use serde::de::DeserializeOwned;
use std::{env, fs, io::Write, path::PathBuf};
use tempfile::NamedTempFile;

pub const APP_ID: &str = "io.github.jemraider21.SpaceTether";

pub struct Settings {
    directory: PathBuf,
    home: PathBuf,
}

impl Settings {
    pub fn discover() -> Result<Self> {
        let home = PathBuf::from(env::var_os("HOME").context("HOME is unset")?);
        ensure!(home.is_absolute(), "HOME must be absolute");
        let config = env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .filter(|path| path.is_absolute())
            .unwrap_or_else(|| home.join(".config"));
        Ok(Self {
            directory: config.join("cosmic").join(APP_ID).join("v1"),
            home,
        })
    }

    fn read<T: DeserializeOwned>(&self, key: &str, default: T) -> Result<T> {
        let path = self.directory.join(key);
        match fs::read_to_string(&path) {
            Ok(value) => {
                ron::from_str(&value).with_context(|| format!("Invalid RON in {}", path.display()))
            }
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(default),
            Err(err) => Err(err).with_context(|| format!("Cannot read {}", path.display())),
        }
    }

    pub fn default_agent(&self) -> Result<String> {
        let agent = self.read("default_agent", String::from("codex"))?;
        validate_agent(&agent)?;
        Ok(agent)
    }

    pub fn set_default_agent(&self, agent: &str) -> Result<()> {
        validate_agent(agent)?;
        fs::create_dir_all(&self.directory)?;
        let mut file = NamedTempFile::new_in(&self.directory)?;
        writeln!(file, "{}", ron::to_string(agent)?)?;
        file.persist(self.directory.join("default_agent"))?;
        Ok(())
    }

    pub fn launch_command(&self) -> Result<std::process::Command> {
        let terminal = self.read(
            "terminal_cmd",
            vec![String::from("cosmic-term"), String::from("-e")],
        )?;
        let (program, args) = terminal
            .split_first()
            .context("terminal_cmd must contain a terminal executable")?;
        let mut command = std::process::Command::new(program);
        command.args(args).arg(self.default_agent()?);
        if env::current_dir()? == self.home {
            let workdir = self.read("fallback_workdir", self.home.join("Work"))?;
            ensure!(
                workdir.is_absolute() && workdir.is_dir(),
                "fallback_workdir must name an existing absolute directory: {}",
                workdir.display()
            );
            command.current_dir(workdir);
        }
        Ok(command)
    }
}

fn validate_agent(agent: &str) -> Result<()> {
    ensure!(
        !agent.trim().is_empty() && !agent.starts_with('-') && !agent.contains('\0'),
        "Expected an agent executable name or path"
    );
    Ok(())
}
