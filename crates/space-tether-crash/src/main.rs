use anyhow::{Context, Result, bail};
use space_tether_common::{
    CommandRunner, Native, Settings,
    crash::{self, Crash},
};
use std::{
    collections::HashMap,
    io::{BufRead, BufReader},
    process::Stdio,
    time::{Duration, Instant},
};
fn main() -> Result<()> {
    let s = Settings::discover()?;
    let mut journal = Native
        .blocking_command("journalctl")
        .args([
            "--follow",
            "--lines=0",
            "--output=json",
            "MESSAGE_ID=fc2e22bc6ee647b6b90729ab34a250b1",
        ])
        .stdout(Stdio::piped())
        .spawn()?;
    let mut recent = HashMap::<String, Instant>::new();
    for line in BufReader::new(journal.stdout.take().context("Missing journal pipe")?).lines() {
        let Some(c) = serde_json::from_str(&line?)
            .ok()
            .as_ref()
            .and_then(Crash::from_journal)
        else {
            continue;
        };
        recent.retain(|_, t| t.elapsed() < Duration::from_secs(60));
        if s.read("muted_apps", Vec::<String>::new())?
            .contains(&c.executable)
            || recent.contains_key(&c.executable)
        {
            continue;
        }
        recent.insert(c.executable.clone(), Instant::now());
        crash::record(&s, c.clone())?;
        let settings = s.clone();
        std::thread::spawn(move || {
            if let Err(e) = crash::notify(&settings, &c) {
                eprintln!("{e}");
            }
        });
    }
    bail!("Crash journal stopped: {}", journal.wait()?)
}
