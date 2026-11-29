use crate::{Settings, atomic_write};
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    collections::{BTreeMap, HashSet},
    fs,
    io::{BufRead, BufReader},
    path::Path,
};
use walkdir::WalkDir;

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct UsageSnapshot {
    pub daily: BTreeMap<String, BTreeMap<String, u64>>,
    pub quotas: BTreeMap<String, Quota>,
}
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Quota {
    pub observed: String,
    pub session: Option<f64>,
    pub weekly: Option<f64>,
}
fn ingest(root: &Path, agent: &str, usage: &mut UsageSnapshot) {
    let mut seen = HashSet::new();
    for entry in WalkDir::new(root)
        .into_iter()
        .filter_map(Result::ok)
        .filter(|e| e.file_type().is_file() && e.path().extension().is_some_and(|e| e == "jsonl"))
    {
        let Ok(file) = fs::File::open(entry.path()) else {
            continue;
        };
        let mut previous_total = 0;
        for line in BufReader::new(file).lines().map_while(Result::ok) {
            let Ok(v) = serde_json::from_str::<Value>(&line) else {
                continue;
            };
            let Some(time) = v["timestamp"].as_str() else {
                continue;
            };
            let Some(day) = time.get(..10) else { continue };
            let tokens = if agent == "codex" {
                if v.pointer("/payload/type").and_then(Value::as_str) != Some("token_count") {
                    continue;
                }
                if let Some(q) = v.pointer("/payload/rate_limits").filter(|q| q.is_object()) {
                    let current = usage.quotas.entry(agent.into()).or_default();
                    if time >= current.observed.as_str() {
                        *current = Quota {
                            observed: time.into(),
                            session: q.pointer("/primary/used_percent").and_then(Value::as_f64),
                            weekly: q.pointer("/secondary/used_percent").and_then(Value::as_f64),
                        };
                    }
                }
                if let Some(total) = v
                    .pointer("/payload/info/total_token_usage/total_tokens")
                    .and_then(Value::as_u64)
                {
                    let delta = total.checked_sub(previous_total).unwrap_or(total);
                    previous_total = total;
                    delta
                } else {
                    v.pointer("/payload/info/last_token_usage/total_tokens")
                        .and_then(Value::as_u64)
                        .unwrap_or(0)
                }
            } else {
                let Some(u) = v.pointer("/message/usage") else {
                    continue;
                };
                if let Some(id) = v.pointer("/message/id").and_then(Value::as_str)
                    && !seen.insert(id.to_owned())
                {
                    continue;
                }
                [
                    "input_tokens",
                    "output_tokens",
                    "cache_creation_input_tokens",
                    "cache_read_input_tokens",
                ]
                .iter()
                .filter_map(|&k| u[k].as_u64())
                .sum()
            };
            *usage
                .daily
                .entry(day.into())
                .or_default()
                .entry(agent.into())
                .or_default() += tokens;
        }
    }
}
pub async fn collect(s: &Settings) -> Result<UsageSnapshot> {
    let mut local = UsageSnapshot::default();
    let codex = std::env::var_os("CODEX_HOME")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| s.home.join(".codex"));
    ingest(&codex.join("sessions"), "codex", &mut local);
    ingest(&s.home.join(".claude/projects"), "claude", &mut local);
    let mut requests = futures_util::stream::FuturesUnordered::new();
    for (name, provider) in crate::providers::registry(s)? {
        if let Some(path) = provider.quota_path.clone() {
            requests.push(async move {
                let result = provider.quota(&name, &path).await;
                (name, result)
            });
        }
    }
    use futures_util::StreamExt;
    while let Some((name, result)) = requests.next().await {
        match result {
            Ok(quota) => {
                local.quotas.insert(name, quota);
            }
            Err(e) => eprintln!("{name} quota unavailable: {e}"),
        }
    }
    let hostname = fs::read_to_string("/proc/sys/kernel/hostname")?;
    let hostname = hostname.trim();
    ensure!(
        !hostname.is_empty()
            && hostname
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b".-_".contains(&b)),
        "Invalid hostname"
    );
    let records = crate::sync::repo(s)?.join("usage");
    atomic_write(
        &records.join(format!("{hostname}.json")),
        &serde_json::to_vec(&local)?,
    )?;
    let root = crate::sync::repo(s)?;
    if root.join(".git").exists()
        && let Err(e) = crate::sync::reconcile(s)
    {
        eprintln!("Git sync: {e}");
    }
    let mut total = UsageSnapshot::default();
    for file in fs::read_dir(records)? {
        let file = file?;
        if file.path().extension().is_none_or(|ext| ext != "json") || !file.file_type()?.is_file() {
            continue;
        }
        let bytes = fs::read(file.path())?;
        let record: UsageSnapshot = match serde_json::from_slice(&bytes) {
            Ok(record) => record,
            Err(e) => {
                eprintln!(
                    "Skipping invalid usage record {}: {e}",
                    file.path().display()
                );
                continue;
            }
        };
        for (day, agents) in record.daily {
            for (agent, n) in agents {
                *total
                    .daily
                    .entry(day.clone())
                    .or_default()
                    .entry(agent)
                    .or_default() += n;
            }
        }
        for (agent, q) in record.quotas {
            let old = total.quotas.entry(agent).or_default();
            if q.observed > old.observed {
                *old = q;
            }
        }
    }
    atomic_write(
        &s.cache.join("usage.json"),
        &serde_json::to_vec_pretty(&total)?,
    )?;
    Ok(total)
}
