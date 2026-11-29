use crate::{CommandRunner, Native, Settings, atomic_write};
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use std::fs;
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Crash {
    pub executable: String,
    pub pid: u32,
    pub timestamp: String,
}
impl Crash {
    pub fn from_journal(v: &serde_json::Value) -> Option<Self> {
        let pid = v["COREDUMP_PID"].as_str()?.parse().ok()?;
        Some(Self {
            pid,
            executable: v["COREDUMP_EXE"].as_str()?.into(),
            timestamp: v["__REALTIME_TIMESTAMP"].as_str()?.into(),
        })
    }
    pub fn diagnose(&self, s: &Settings) -> Result<()> {
        ensure!(self.pid > 0, "Invalid crash PID");
        let prompt = format!(
            "Use the diagnose-crash skill to inspect coredumpctl PID {}. Verify the event timestamp (Unix microseconds {}) before attributing a cause.",
            self.pid,
            self.timestamp.parse::<u64>()?
        );
        s.agent_command(&Native, Some(&prompt), true, true)?
            .spawn()?;
        Ok(())
    }
}
pub fn history(s: &Settings) -> Result<Vec<Crash>> {
    let path = s.cache.join("crashes.json");
    match fs::read(path) {
        Ok(data) => Ok(serde_json::from_slice(&data)?),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(e) => Err(e.into()),
    }
}
pub fn record(s: &Settings, c: Crash) -> Result<()> {
    let mut events = history(s)?;
    events.insert(0, c);
    events.truncate(100);
    atomic_write(&s.cache.join("crashes.json"), &serde_json::to_vec(&events)?)
}
pub fn notify(s: &Settings, c: &Crash) -> Result<()> {
    let output = Native
        .blocking_command("notify-send")
        .args([
            "-a",
            "Space Tether",
            "-A",
            "diagnose=Diagnose with Agent",
            "-A",
            "mute=Mute App",
            "--",
            "Application crashed",
            &c.executable,
        ])
        .output()?;
    ensure!(output.status.success(), "Desktop notification failed");
    match output.stdout.trim_ascii() {
        b"diagnose" => c.diagnose(s)?,
        b"mute" => {
            let mut apps = s.read("muted_apps", Vec::<String>::new())?;
            if !apps.contains(&c.executable) {
                apps.push(c.executable.clone());
                s.write("muted_apps", &apps)?;
            }
        }
        _ => (),
    }
    Ok(())
}
