use crate::{APP_ID, Settings, atomic_write};
use anyhow::{Context, Result, bail, ensure};
use futures_util::{StreamExt, stream::FuturesUnordered};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, HashMap},
    time::Duration,
};

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq)]
pub enum Adapter {
    OpenAi,
    Anthropic,
    Gemini,
    Ollama,
    LmStudio,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Provider {
    pub adapter: Adapter,
    pub base: String,
    #[serde(default)]
    pub auth: Auth,
    #[serde(default)]
    pub quota_path: Option<String>,
}
#[derive(Debug, Default, Clone, Copy, Serialize, Deserialize)]
pub enum Auth {
    #[default]
    None,
    ApiKey,
    Bearer,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Model {
    pub id: String,
    pub size: Option<u64>,
    #[serde(default)]
    pub parameters: Option<String>,
    pub quantization: Option<String>,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Turn {
    pub role: String,
    pub content: String,
}
pub type Registry = BTreeMap<String, Provider>;
pub fn registry(s: &Settings) -> Result<Registry> {
    s.read(
        "providers",
        Registry::from([
            (
                "ollama".into(),
                Provider {
                    adapter: Adapter::Ollama,
                    base: "http://localhost:11434".into(),
                    auth: Auth::None,
                    quota_path: None,
                },
            ),
            (
                "lmstudio".into(),
                Provider {
                    adapter: Adapter::LmStudio,
                    base: "http://localhost:1234".into(),
                    auth: Auth::None,
                    quota_path: None,
                },
            ),
        ]),
    )
}
impl Provider {
    pub fn validate(&self) -> Result<()> {
        let u = reqwest::Url::parse(&self.base)?;
        ensure!(
            u.username().is_empty()
                && u.password().is_none()
                && u.query().is_none()
                && u.fragment().is_none(),
            "Provider URL cannot include credentials, query or fragment"
        );
        ensure!(
            u.scheme() == "https"
                || (u.scheme() == "http"
                    && matches!(u.host_str(), Some("localhost" | "127.0.0.1" | "[::1]"))),
            "Use HTTPS or loopback HTTP"
        );
        Ok(())
    }
    fn attrs<'a>(&'a self, name: &'a str) -> HashMap<&'a str, &'a str> {
        HashMap::from([
            ("application", APP_ID),
            ("provider", name),
            ("endpoint", self.base.as_str()),
        ])
    }
    pub async fn store(&self, name: &str, secret: &str) -> Result<()> {
        self.validate()?;
        ensure!(!secret.is_empty(), "Empty secret");
        let ring = oo7::Keyring::new().await?;
        ring.unlock().await?;
        ring.create_item(
            &format!("Space Tether / {name}"),
            &self.attrs(name),
            secret,
            true,
        )
        .await?;
        Ok(())
    }
    pub async fn credential(&self, name: &str) -> Result<oo7::Secret> {
        let ring = oo7::Keyring::new().await?;
        let item = ring
            .search_items(&self.attrs(name))
            .await?
            .into_iter()
            .next()
            .context("Missing provider secret in keyring")?;
        if item.is_locked().await? {
            item.unlock().await?;
        }
        Ok(item.secret().await?)
    }
    async fn request(
        &self,
        name: &str,
        path: &str,
        body: Option<Value>,
    ) -> Result<reqwest::Response> {
        self.validate()?;
        let client = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(Duration::from_secs(3))
            .timeout(Duration::from_secs(if body.is_some() { 180 } else { 8 }))
            .build()?;
        let url = format!("{}/{}", self.base.trim_end_matches('/'), path);
        let mut req = if let Some(payload) = body {
            client.post(url).json(&payload)
        } else {
            client.get(url)
        };
        if self.adapter == Adapter::Anthropic {
            req = req.header("anthropic-version", "2023-06-01");
        }
        if !matches!(self.auth, Auth::None) {
            let secret = self.credential(name).await?;
            let value = std::str::from_utf8(secret.as_ref())?;
            req = match (self.auth, self.adapter) {
                (Auth::ApiKey, Adapter::Anthropic) => req.header("x-api-key", value),
                (Auth::ApiKey, Adapter::Gemini) => req.header("x-goog-api-key", value),
                _ => req.bearer_auth(value),
            }
        }
        let response = req.send().await?.error_for_status()?;
        ensure!(
            response.status().is_success(),
            "Unexpected provider response {}",
            response.status()
        );
        Ok(response)
    }
    pub async fn quota(&self, name: &str, path: &str) -> Result<crate::usage::Quota> {
        let value = self
            .request(name, path.trim_start_matches('/'), None)
            .await?
            .json::<Value>()
            .await?;
        let percent = |fields: [&str; 2]| {
            fields
                .iter()
                .find_map(|p| value.pointer(p).and_then(Value::as_f64))
                .filter(|v| (0.0..=100.0).contains(v))
        };
        let session = percent([
            "/five_hour/utilization",
            "/rate_limit/primary_window/used_percent",
        ]);
        let weekly = percent([
            "/seven_day/utilization",
            "/rate_limit/secondary_window/used_percent",
        ]);
        ensure!(
            session.is_some() || weekly.is_some(),
            "No supported quota windows"
        );
        Ok(crate::usage::Quota {
            observed: jiff::Timestamp::now().to_string(),
            session,
            weekly,
        })
    }
    pub async fn models(&self, name: &str) -> Result<Vec<Model>> {
        let (path, list) = match self.adapter {
            Adapter::Ollama => ("api/tags", "models"),
            Adapter::LmStudio => ("api/v1/models", "models"),
            Adapter::Gemini => ("models", "models"),
            _ => ("models", "data"),
        };
        let value = self
            .request(name, path, None)
            .await?
            .json::<Value>()
            .await?;
        Ok(value[list]
            .as_array()
            .context("Missing model list")?
            .iter()
            .filter_map(|m| {
                Some(Model {
                    id: m["id"]
                        .as_str()
                        .or(m["key"].as_str())
                        .or(m["name"].as_str())?
                        .trim_start_matches("models/")
                        .into(),
                    parameters: m
                        .pointer("/details/parameter_size")
                        .or(m.get("params_string"))
                        .and_then(Value::as_str)
                        .map(String::from),
                    size: m["size"].as_u64().or(m["size_bytes"].as_u64()),
                    quantization: m
                        .pointer("/details/quantization_level")
                        .or(m.pointer("/quantization/name"))
                        .and_then(Value::as_str)
                        .map(String::from),
                })
            })
            .collect())
    }
    pub async fn chat(
        &self,
        name: &str,
        model: &str,
        prompt: &str,
        emit: impl FnMut(&str),
    ) -> Result<()> {
        self.conversation(
            name,
            model,
            &[Turn {
                role: "user".into(),
                content: prompt.into(),
            }],
            emit,
        )
        .await
    }
    pub async fn conversation(
        &self,
        name: &str,
        model: &str,
        turns: &[Turn],
        mut emit: impl FnMut(&str),
    ) -> Result<()> {
        ensure!(!model.is_empty(), "Model required");
        let messages = json!(turns);
        let (path, data) = match self.adapter {
            Adapter::Gemini => {
                ensure!(
                    model
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b"-._".contains(&b)),
                    "Invalid Gemini model id"
                );
                (
                    format!("models/{model}:streamGenerateContent?alt=sse"),
                    json!({"contents":turns.iter().map(|t|json!({"role":if t.role=="assistant"{"model"}else{"user"},"parts":[{"text":t.content}]})).collect::<Vec<_>>()}),
                )
            }
            Adapter::Anthropic => (
                "messages".into(),
                json!({"model":model,"max_tokens":4096,"stream":true,"messages":messages}),
            ),
            adapter => (
                if matches!(adapter, Adapter::Ollama | Adapter::LmStudio) {
                    "v1/chat/completions"
                } else {
                    "chat/completions"
                }
                .into(),
                json!({"model":model,"stream":true,"messages":messages}),
            ),
        };
        let mut stream = self.request(name, &path, Some(data)).await?.bytes_stream();
        let mut buffer = Vec::new();
        let mut saw_event = false;
        while let Some(chunk) = stream.next().await {
            for byte in chunk? {
                if byte != b'\n' {
                    buffer.push(byte);
                    ensure!(buffer.len() < 8 * 1024 * 1024, "Oversize stream event");
                    continue;
                }
                let line = std::str::from_utf8(&buffer)?.trim();
                if let Some(data) = line.strip_prefix("data:") {
                    if data.trim() == "[DONE]" {
                        return Ok(());
                    }
                    let event: Value = serde_json::from_str(data)?;
                    saw_event = true;
                    if event.get("error").is_some() {
                        bail!("Provider returned an error during streaming")
                    }
                    if let Some(text) = event
                        .pointer("/choices/0/delta/content")
                        .or(event.pointer("/delta/text"))
                        .and_then(Value::as_str)
                    {
                        emit(text);
                    }
                    if let Some(parts) = event
                        .pointer("/candidates/0/content/parts")
                        .and_then(Value::as_array)
                    {
                        for part in parts {
                            if let Some(text) = part["text"].as_str() {
                                emit(text);
                            }
                        }
                    }
                }
                buffer.clear();
            }
        }
        ensure!(
            saw_event && buffer.is_empty(),
            "Incomplete provider event stream"
        );
        Ok(())
    }
}
pub async fn discover(s: &Settings) -> Result<BTreeMap<String, Vec<Model>>> {
    let cache = s.cache.join("models.json");
    let mut models: BTreeMap<String, Vec<Model>> =
        serde_json::from_slice(&std::fs::read(&cache).unwrap_or_default()).unwrap_or_default();
    let profiles = registry(s)?;
    models.retain(|name, _| profiles.contains_key(name));
    let mut pending = FuturesUnordered::new();
    for (name, p) in profiles {
        pending.push(async move {
            let result = p.models(&name).await;
            (name, result)
        });
    }
    while let Some((name, result)) = pending.next().await {
        match result {
            Ok(found) => {
                models.insert(name, found);
            }
            Err(e) => eprintln!("{name}: {e}"),
        }
    }
    atomic_write(&cache, &serde_json::to_vec(&models)?)?;
    Ok(models)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        io::{BufRead, BufReader, Read, Write},
        net::TcpListener,
    };
    #[tokio::test]
    async fn streams_each_wire_format_and_preserves_conversation_history() {
        for (adapter, path, event) in [
            (
                Adapter::OpenAi,
                "/chat/completions",
                json!({"choices":[{"delta":{"content":"héllo"}}]}),
            ),
            (
                Adapter::Anthropic,
                "/messages",
                json!({"type":"content_block_delta","delta":{"text":"héllo"}}),
            ),
            (
                Adapter::Gemini,
                "/models/test:streamGenerateContent?alt=sse",
                json!({"candidates":[{"content":{"parts":[{"text":"héllo"}]}}]}),
            ),
        ] {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let p = Provider {
                adapter,
                base: format!("http://{}", listener.local_addr().unwrap()),
                auth: Auth::None,
                quota_path: None,
            };
            let server = std::thread::spawn(move || {
                let (mut stream, _) = listener.accept().unwrap();
                let mut reader = BufReader::new(&mut stream);
                let mut headers = String::new();
                loop {
                    let mut line = String::new();
                    reader.read_line(&mut line).unwrap();
                    if line == "\r\n" {
                        break;
                    }
                    headers.push_str(&line);
                }
                assert!(headers.starts_with(&format!("POST {path} ")));
                let length = headers
                    .to_lowercase()
                    .lines()
                    .find_map(|s| {
                        s.strip_prefix("content-length: ")
                            .and_then(|v| v.parse::<usize>().ok())
                    })
                    .unwrap();
                let mut body = vec![0; length];
                reader.read_exact(&mut body).unwrap();
                assert!(String::from_utf8(body).unwrap().contains("earlier answer"));
                let data = format!("data: {event}\r\n\r\n");
                write!(stream,"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\n\r\n",data.len()).unwrap();
                for byte in data.as_bytes() {
                    stream.write_all(&[*byte]).unwrap();
                }
            });
            let mut out = String::new();
            p.conversation(
                "test",
                "test",
                &[
                    Turn {
                        role: "assistant".into(),
                        content: "earlier answer".into(),
                    },
                    Turn {
                        role: "user".into(),
                        content: "continue".into(),
                    },
                ],
                |d| out.push_str(d),
            )
            .await
            .unwrap();
            server.join().unwrap();
            assert_eq!(out, "héllo");
        }
    }
}
