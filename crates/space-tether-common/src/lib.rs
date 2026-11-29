//! Shared configuration and host integration for the Space Tether binaries.
pub mod agents;
pub mod crash;
pub mod providers;
pub mod sync;
pub mod theme;
pub mod tools;
pub mod usage;
pub mod watch;

use anyhow::{Context, Result, ensure};
use serde::{Serialize, de::DeserializeOwned};
use std::{
    env, fs,
    io::Write,
    path::{Path, PathBuf},
    process::Command,
};
use tempfile::NamedTempFile;

pub const APP_ID: &str = "io.github.jemraider21.SpaceTether";
#[derive(Clone)]
pub struct Settings {
    pub directory: PathBuf,
    pub home: PathBuf,
    pub data: PathBuf,
    pub cache: PathBuf,
}

pub fn atomic_write(path: &Path, bytes: &[u8]) -> Result<()> {
    let parent = path.parent().context("Missing parent directory")?;
    fs::create_dir_all(parent)?;
    let mut file = NamedTempFile::new_in(parent)?;
    file.write_all(bytes)?;
    file.as_file().sync_all()?;
    file.persist(path)?;
    Ok(())
}

impl Settings {
    pub fn discover() -> Result<Self> {
        let home = PathBuf::from(env::var_os("HOME").context("HOME is unset")?);
        ensure!(home.is_absolute(), "HOME must be absolute");
        let xdg = |key, fallback| {
            env::var_os(key)
                .map(PathBuf::from)
                .filter(|p| p.is_absolute())
                .unwrap_or_else(|| home.join(fallback))
        };
        Ok(Self {
            directory: cosmic_config::get_config_dir()
                .context("Missing COSMIC config root")?
                .join("cosmic")
                .join(APP_ID)
                .join("v1"),
            data: xdg("XDG_DATA_HOME", ".local/share").join("space-tether"),
            cache: xdg("XDG_CACHE_HOME", ".cache").join("space-tether"),
            home,
        })
    }
    pub fn read<T: DeserializeOwned>(&self, key: &str, default: T) -> Result<T> {
        ensure!(valid_key(key), "Invalid settings key");
        let path = self.directory.join(key);
        match fs::read_to_string(&path) {
            Ok(value) => {
                ron::from_str(&value).with_context(|| format!("Invalid RON in {}", path.display()))
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(default),
            Err(e) => Err(e.into()),
        }
    }
    pub fn write<T: Serialize + ?Sized>(&self, key: &str, value: &T) -> Result<()> {
        ensure!(valid_key(key), "Invalid settings key");
        self.apply(key, ron::to_string(value)?.as_bytes())
    }
    pub(crate) fn apply(&self, key: &str, bytes: &[u8]) -> Result<()> {
        ron::de::from_bytes::<serde::de::IgnoredAny>(bytes)?;
        let path = self.directory.join(key);
        match fs::read(&path) {
            Ok(old) if old == bytes => return Ok(()),
            Ok(old) => atomic_write(&path.with_extension("bak"), &old)?,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => (),
            Err(e) => return Err(e.into()),
        }
        atomic_write(&path, bytes)
    }
    pub fn default_agent(&self) -> Result<String> {
        let name = self.read("default_agent", String::from("codex"))?;
        validate_agent(&name)?;
        Ok(name)
    }
    pub fn set_default_agent(&self, name: &str) -> Result<()> {
        validate_agent(name)?;
        self.write("default_agent", name)
    }
    pub fn launch_command(&self) -> Result<Command> {
        self.agent_command(&Native, None, true, false)
    }
    pub fn workdir(&self) -> Result<PathBuf> {
        let current = env::current_dir()?;
        if current != self.home {
            return Ok(current);
        }
        let dir = self.read("fallback_workdir", self.home.join("Work"))?;
        ensure!(
            dir.is_absolute() && dir.is_dir(),
            "fallback_workdir must name an existing absolute directory: {}",
            dir.display()
        );
        Ok(dir)
    }
}
fn valid_key(key: &str) -> bool {
    !key.is_empty() && key.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
}
fn validate_agent(value: &str) -> Result<()> {
    ensure!(
        !value.trim().is_empty() && !value.starts_with('-') && !value.contains('\0'),
        "Expected an agent executable name or path"
    );
    Ok(())
}

pub trait CommandRunner {
    fn command(&self, program: &str) -> tokio::process::Command;
    fn blocking_command(&self, program: &str) -> Command {
        self.command(program).into_std()
    }
}
pub struct Native;
impl CommandRunner for Native {
    fn command(&self, program: &str) -> tokio::process::Command {
        if matches!(
            program,
            "tether"
                | "space-tether-app"
                | "space-tether-watch"
                | "space-tether-crash"
                | "space-tether-applet"
        ) && let Ok(current) = env::current_exe()
        {
            let sibling = current.with_file_name(program);
            if sibling.is_file() {
                return tokio::process::Command::new(sibling);
            }
        }
        tokio::process::Command::new(program)
    }
}
