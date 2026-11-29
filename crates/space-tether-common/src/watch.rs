use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::{io::Write, os::unix::net::UnixStream, path::PathBuf};
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum State {
    Active,
    Blocked,
    Done,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Report {
    pub session: String,
    pub state: State,
    pub pane: Option<String>,
    pub window: Option<String>,
}
impl Report {
    pub fn validate(&self) -> Result<()> {
        ensure!(
            !self.session.trim().is_empty()
                && self.session.len() <= 256
                && !self.session.chars().any(char::is_control),
            "Invalid session"
        );
        if let Some(p) = &self.pane {
            ensure!(
                p.strip_prefix('%')
                    .is_some_and(|v| !v.is_empty() && v.bytes().all(|b| b.is_ascii_digit())),
                "Expected a tmux pane id"
            );
        }
        Ok(())
    }
    pub fn send(&self) -> Result<()> {
        self.validate()?;
        let mut stream = UnixStream::connect(socket()?).context("Connect to Space Tether Watch")?;
        writeln!(stream, "{}", serde_json::to_string(self)?)?;
        Ok(())
    }
}
pub fn socket() -> Result<PathBuf> {
    Ok(
        PathBuf::from(std::env::var_os("XDG_RUNTIME_DIR").context("Missing XDG_RUNTIME_DIR")?)
            .join("space-tether-watch.sock"),
    )
}
