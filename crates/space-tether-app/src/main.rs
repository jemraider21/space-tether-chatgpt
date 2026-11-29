use anyhow::{Context, Result, ensure};
use clap::Parser;
use cosmic::{
    Application, ApplicationExt, Element,
    app::{Core, Task},
    iced::{self, Length},
    widget::{self, nav_bar},
};
use futures::{StreamExt, channel::mpsc};
use space_tether_common::{
    APP_ID, CommandRunner, Native, Settings,
    agents::{self, Approval, GuardrailPolicy},
    crash::{self, Crash},
    providers::{self, Adapter, Auth, Model, Provider, Turn},
    usage::UsageSnapshot,
    watch::Report,
};
use std::{collections::BTreeMap, fs, path::PathBuf, time::Duration};

const PAGES: [(&str, &str); 5] = [
    ("overview", "Overview"),
    ("setup", "Agents & setup"),
    ("chat", "Chat"),
    ("skills", "Skills & theming"),
    ("watch", "Crash & watch"),
];
#[derive(Parser)]
struct Args {
    #[arg(long,value_parser=["overview","setup","chat","skills","watch"])]
    page: Option<String>,
}
fn main() -> Result<()> {
    let args = Args::parse();
    let settings = Settings::discover()?;
    let page = args.page.unwrap_or_else(|| {
        if settings.directory.join("default_agent").is_file() {
            "overview".into()
        } else {
            "setup".into()
        }
    });
    cosmic::app::run::<Hub>(
        cosmic::app::Settings::default().size(iced::Size::new(960., 720.)),
        (page, settings),
    )?;
    Ok(())
}
#[derive(Clone, Debug)]
enum Msg {
    Tick,
    Refresh,
    Found(BTreeMap<String, Vec<Model>>),
    Edit(Field, String),
    Status(String),
    Run(String, Vec<String>),
    SaveProfile,
    SaveLaunch,
    Policy(Approval),
    Model(String, String),
    Send,
    Delta(String),
    ChatDone(String),
    Diagnose(Crash),
    Unmute(String),
    SaveSecret,
    PickAdapter(usize),
    PickAuth(usize),
    ProjectInstall(bool),
    ScopePolicy(Approval),
    Automated(bool),
    AllowWorkspace,
    Preset(&'static str, &'static str, usize),
    SaveChatChoice,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Field {
    Agent,
    Directory,
    Provider,
    Base,
    Model,
    Prompt,
    Secret,
}
struct Hub {
    core: Core,
    nav: nav_bar::Model,
    s: Settings,
    fields: BTreeMap<Field, String>,
    status: String,
    models: BTreeMap<String, Vec<Model>>,
    usage: UsageSnapshot,
    messages: Vec<Turn>,
    busy: bool,
    conversation_target: Option<(String, String, String)>,
    project_install: bool,
    adapter: usize,
    auth: usize,
    crashes: Vec<Crash>,
    sessions: BTreeMap<String, Report>,
    muted: Vec<String>,
    recommended: &'static str,
}
fn action(program: &str, args: &[&str]) -> Msg {
    Msg::Run(program.into(), args.iter().map(|a| a.to_string()).collect())
}
fn button(label: &str, msg: Msg) -> Element<'_, Msg> {
    widget::button::standard(label).on_press(msg).into()
}
impl Hub {
    fn field(&self, f: Field) -> &str {
        self.fields.get(&f).map(String::as_str).unwrap_or("")
    }
    fn input<'a>(&'a self, label: &'a str, f: Field) -> Element<'a, Msg> {
        widget::text_input(label, self.field(f))
            .on_input(move |v| Msg::Edit(f, v))
            .into()
    }
    fn read_state(&mut self) {
        self.usage =
            serde_json::from_slice(&fs::read(self.s.cache.join("usage.json")).unwrap_or_default())
                .unwrap_or_default();
        self.crashes = crash::history(&self.s).unwrap_or_default();
        self.sessions = space_tether_common::watch::socket()
            .ok()
            .and_then(|p| fs::read(p.with_extension("json")).ok())
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default();
        self.muted = self.s.read("muted_apps", Vec::new()).unwrap_or_default();
    }
    fn save_launch(&self) -> Result<()> {
        let dir = PathBuf::from(self.field(Field::Directory));
        ensure!(
            dir.is_absolute() && dir.is_dir(),
            "Choose an existing absolute directory"
        );
        self.s.set_default_agent(self.field(Field::Agent))?;
        self.s.write("fallback_workdir", &dir)
    }
    fn load_provider(&mut self) {
        self.fields.remove(&Field::Secret);
        if let Ok(profiles) = providers::registry(&self.s)
            && let Some(p) = profiles.get(self.field(Field::Provider))
        {
            self.fields.insert(Field::Base, p.base.clone());
            self.adapter = match p.adapter {
                Adapter::OpenAi => 0,
                Adapter::Anthropic => 1,
                Adapter::Gemini => 2,
                Adapter::Ollama => 3,
                Adapter::LmStudio => 4,
            };
            self.auth = match p.auth {
                Auth::None => 0,
                Auth::ApiKey => 1,
                Auth::Bearer => 2,
            };
        }
    }
    fn save_provider(&self) -> Result<()> {
        let name = self.field(Field::Provider);
        ensure!(!name.is_empty(), "Enter a provider name");
        let mut all = providers::registry(&self.s)?;
        let p = Provider {
            quota_path: all.get(name).and_then(|p| p.quota_path.clone()),
            base: self.field(Field::Base).into(),
            adapter: [
                Adapter::OpenAi,
                Adapter::Anthropic,
                Adapter::Gemini,
                Adapter::Ollama,
                Adapter::LmStudio,
            ][self.adapter],
            auth: [Auth::None, Auth::ApiKey, Auth::Bearer][self.auth],
        };
        p.validate()?;
        all.insert(name.into(), p);
        self.s.write("providers", &all)
    }
    fn start_chat(&mut self) -> Task<Msg> {
        if self.busy || self.field(Field::Prompt).trim().is_empty() {
            return Task::none();
        }
        let name = self.field(Field::Provider).to_string();
        let model = self.field(Field::Model).to_string();
        let Some(p) = providers::registry(&self.s)
            .ok()
            .and_then(|mut r| r.remove(&name))
        else {
            self.status = "Configure this provider in Agents & setup".into();
            return Task::none();
        };
        let target = (name.clone(), p.base.clone(), model.clone());
        if self.conversation_target.as_ref() != Some(&target) {
            self.messages.clear();
        }
        self.conversation_target = Some(target);
        self.busy = true;
        self.status.clear();
        self.messages.push(Turn {
            role: "user".into(),
            content: self.fields.remove(&Field::Prompt).unwrap_or_default(),
        });
        let history = self.messages.clone();
        self.messages.push(Turn {
            role: "assistant".into(),
            content: String::new(),
        });
        let (tx, rx) = mpsc::unbounded();
        let send = async move {
            let result = p
                .conversation(&name, &model, &history, |text| {
                    let _ = tx.unbounded_send(Msg::Delta(text.into()));
                })
                .await;
            let _ = tx.unbounded_send(Msg::ChatDone(
                result.err().map(|e| e.to_string()).unwrap_or_default(),
            ));
        };
        let stream = futures::stream::select(
            rx,
            futures::stream::once(send).filter_map(|_| async { None }),
        );
        cosmic::task::stream(stream)
    }
}
impl Application for Hub {
    type Executor = cosmic::executor::Default;
    type Flags = (String, Settings);
    type Message = Msg;
    const APP_ID: &'static str = APP_ID;
    fn core(&self) -> &Core {
        &self.core
    }
    fn core_mut(&mut self) -> &mut Core {
        &mut self.core
    }
    fn init(core: Core, (page, s): Self::Flags) -> (Self, Task<Msg>) {
        let mut nav = nav_bar::Model::default();
        for (id, title) in PAGES {
            nav.insert().text(title).data(id);
        }
        nav.activate_position(PAGES.iter().position(|p| p.0 == page).unwrap_or(0) as u16);
        let ram = fs::read_to_string("/proc/meminfo")
            .unwrap_or_default()
            .lines()
            .find_map(|l| {
                l.strip_prefix("MemTotal:")?
                    .split_whitespace()
                    .next()?
                    .parse::<u64>()
                    .ok()
            })
            .unwrap_or(0);
        let recommended = if ram < 6 * 1024 * 1024 {
            "qwen3:1.7b"
        } else if ram <= 9 * 1024 * 1024 {
            "phi4-mini"
        } else {
            "qwen3.5:4b"
        };
        let (provider, model) = s
            .read("chat_choice", ("ollama".to_owned(), recommended.to_owned()))
            .unwrap_or_else(|_| ("ollama".into(), recommended.into()));
        let fields = BTreeMap::from([
            (Field::Agent, s.default_agent().unwrap_or_default()),
            (
                Field::Directory,
                s.read("fallback_workdir", s.home.join("Work"))
                    .unwrap_or_default()
                    .display()
                    .to_string(),
            ),
            (Field::Provider, provider),
            (Field::Base, "http://localhost:11434".into()),
            (Field::Model, model),
        ]);
        let mut hub = Self {
            core,
            nav,
            s,
            fields,
            recommended,
            status: String::new(),
            models: BTreeMap::new(),
            usage: UsageSnapshot::default(),
            messages: vec![],
            busy: false,
            conversation_target: None,
            project_install: false,
            adapter: 3,
            auth: 0,
            crashes: vec![],
            sessions: BTreeMap::new(),
            muted: vec![],
        };
        hub.load_provider();
        hub.read_state();
        let title = hub.set_window_title("Space Tether".into(), hub.core.main_window_id().unwrap());
        (
            hub,
            Task::batch([title, cosmic::task::message(Msg::Refresh)]),
        )
    }
    fn nav_model(&self) -> Option<&nav_bar::Model> {
        Some(&self.nav)
    }
    fn on_nav_select(&mut self, id: nav_bar::Id) -> Task<Msg> {
        self.nav.activate(id);
        Task::none()
    }
    fn subscription(&self) -> iced::Subscription<Msg> {
        iced::time::every(Duration::from_secs(4)).map(|_| Msg::Tick)
    }
    fn update(&mut self, m: Msg) -> Task<Msg> {
        let result: Result<()> = match m {
            Msg::Preset(name, url, adapter) => {
                self.fields.insert(Field::Provider, name.into());
                self.fields.insert(Field::Base, url.into());
                self.fields.remove(&Field::Secret);
                self.adapter = adapter;
                self.auth = 1;
                Ok(())
            }
            Msg::SaveChatChoice => self.s.write(
                "chat_choice",
                &(self.field(Field::Provider), self.field(Field::Model)),
            ),
            Msg::ProjectInstall(v) => {
                self.project_install = v;
                Ok(())
            }
            Msg::ScopePolicy(mode) => self
                .s
                .read("guardrails", GuardrailPolicy::default())
                .and_then(|mut p| {
                    p.overrides
                        .insert(self.field(Field::Agent).to_string(), mode);
                    self.s.write("guardrails", &p)
                }),
            Msg::Automated(v) => self
                .s
                .read("guardrails", GuardrailPolicy::default())
                .and_then(|mut p| {
                    p.automated_auto = v;
                    self.s.write("guardrails", &p)
                }),
            Msg::AllowWorkspace => self
                .s
                .read("guardrails", GuardrailPolicy::default())
                .and_then(|mut p| {
                    let path = PathBuf::from(self.field(Field::Directory)).canonicalize()?;
                    ensure!(path.is_dir(), "Choose a workspace directory");
                    if !p.workspaces.contains(&path) {
                        p.workspaces.push(path);
                    }
                    self.s.write("guardrails", &p)
                }),
            Msg::Tick => {
                self.read_state();
                Ok(())
            }
            Msg::Edit(f, v) => {
                self.fields.insert(f, v);
                if f == Field::Provider {
                    self.load_provider();
                }
                Ok(())
            }
            Msg::PickAdapter(i) => {
                self.adapter = i;
                Ok(())
            }
            Msg::PickAuth(i) => {
                self.auth = i;
                Ok(())
            }
            Msg::Refresh => {
                let s = self.s.clone();
                return cosmic::task::future(async move {
                    match providers::discover(&s).await {
                        Ok(m) => Msg::Found(m),
                        Err(e) => Msg::Status(e.to_string()),
                    }
                });
            }
            Msg::Found(m) => {
                self.models = m;
                Ok(())
            }
            Msg::Model(p, m) => {
                self.fields.insert(Field::Provider, p);
                self.fields.insert(Field::Model, m);
                self.load_provider();
                Ok(())
            }
            Msg::Status(s) => {
                self.status = s;
                self.read_state();
                Ok(())
            }
            Msg::SaveLaunch => self.save_launch(),
            Msg::SaveProfile => self.save_provider(),
            Msg::Policy(mode) => self
                .s
                .read("guardrails", GuardrailPolicy::default())
                .and_then(|mut p| {
                    p.default = mode;
                    self.s.write("guardrails", &p)
                }),
            Msg::Unmute(name) => {
                self.muted.retain(|v| v != &name);
                self.s.write("muted_apps", &self.muted)
            }
            Msg::Diagnose(c) => c.diagnose(&self.s),
            Msg::SaveSecret => {
                let p = providers::registry(&self.s);
                let name = self.field(Field::Provider).to_string();
                let secret = self.fields.remove(&Field::Secret).unwrap_or_default();
                return cosmic::task::future(async move {
                    let result = async {
                        p?.get(&name)
                            .context("Save provider first")?
                            .store(&name, &secret)
                            .await
                    }
                    .await;
                    Msg::Status(
                        result
                            .err()
                            .map(|e| e.to_string())
                            .unwrap_or_else(|| "Credential saved".into()),
                    )
                });
            }
            Msg::Run(bin, args) => {
                self.status = format!("Running {bin}…");
                return cosmic::task::future(async move {
                    let r = Native.command(&bin).args(args).output().await;
                    Msg::Status(match r {
                        Ok(o) if o.status.success() => "Done".into(),
                        Ok(o) => String::from_utf8_lossy(&o.stderr).into(),
                        Err(e) => e.to_string(),
                    })
                });
            }
            Msg::Send => return self.start_chat(),
            Msg::Delta(s) => {
                if let Some(last) = self.messages.last_mut() {
                    last.content.push_str(&s);
                }
                Ok(())
            }
            Msg::ChatDone(err) => {
                self.busy = false;
                self.status = err;
                Ok(())
            }
        };
        if let Err(e) = result {
            self.status = e.to_string();
        }
        Task::none()
    }
    fn view(&self) -> Element<'_, Msg> {
        let page = self
            .nav
            .active_data::<&str>()
            .copied()
            .unwrap_or("overview");
        let mut col = widget::column([]).padding(20).spacing(12);
        match page {
            "overview" => {
                col = col
                    .push(widget::text::title2("Provider usage"))
                    .push(button("Sync now", action("tether", &["usage-sync"])));
                if self.usage.quotas.is_empty() {
                    col = col.push(widget::text("No quota observations yet"));
                }
                for (name, q) in &self.usage.quotas {
                    for (window, used) in [("5-hour session", q.session), ("Weekly", q.weekly)] {
                        if let Some(v) = used {
                            col = col
                                .push(widget::text(format!("{name} · {window} · {v:.0}% used")))
                                .push(widget::determinate_linear(v as f32 / 100.));
                        }
                    }
                }
                col = col.push(widget::text::heading("Daily tokens"));
                let max = self
                    .usage
                    .daily
                    .values()
                    .map(|a| a.values().sum::<u64>())
                    .max()
                    .unwrap_or(1)
                    .max(1);
                for (date, agents) in self.usage.daily.iter().rev().take(30) {
                    let total: u64 = agents.values().sum();
                    col = col
                        .push(widget::text(format!("{date}   {total}")))
                        .push(widget::determinate_linear(total as f32 / max as f32));
                }
            }
            "setup" => {
                col = col
                    .push(widget::text::title2("Agents & setup"))
                    .push(self.input("Default agent", Field::Agent))
                    .push(self.input("Fallback workspace", Field::Directory))
                    .push(button("Save launcher", Msg::SaveLaunch));
                col = col.push(button("Launch in terminal", action("tether", &["launch"])));
                col = col.push(widget::text::heading("Terminal"));
                for t in agents::terminals() {
                    let mut args = vec!["terminal".into(), t.binary.clone()];
                    args.extend(t.exec_args);
                    col = col.push(
                        widget::button::standard(t.binary)
                            .on_press(Msg::Run("tether".into(), args)),
                    );
                }
                col = col.push(widget::text::heading(format!(
                    "Approval policy · {:?}",
                    self.s
                        .read("guardrails", GuardrailPolicy::default())
                        .unwrap_or_default()
                        .default
                )));
                for (label, m) in [
                    ("Ask every time", Approval::Ask),
                    ("Allowlisted workspaces", Approval::Allowlisted),
                    ("Auto-approve", Approval::Auto),
                ] {
                    col = col.push(button(label, Msg::Policy(m)));
                }
                col = col
                    .push(widget::text::heading("Provider connection"))
                    .push(button(
                        "Gemini API preset",
                        Msg::Preset(
                            "gemini",
                            "https://generativelanguage.googleapis.com/v1beta",
                            2,
                        ),
                    ))
                    .push(button(
                        "Mistral API preset",
                        Msg::Preset("mistral", "https://api.mistral.ai/v1", 0),
                    ))
                    .push(self.input("Profile name", Field::Provider))
                    .push(self.input("API base URL", Field::Base))
                    .push(widget::dropdown(
                        vec![
                            "OpenAI compatible",
                            "Anthropic compatible",
                            "Gemini",
                            "Ollama",
                            "LM Studio",
                        ],
                        Some(self.adapter),
                        Msg::PickAdapter,
                    ))
                    .push(widget::dropdown(
                        vec!["No credential", "API key", "OAuth bearer token"],
                        Some(self.auth),
                        Msg::PickAuth,
                    ))
                    .push(button("Save provider", Msg::SaveProfile))
                    .push(
                        widget::secure_input(
                            "Provider credential",
                            self.field(Field::Secret),
                            None,
                            true,
                        )
                        .on_input(|v| Msg::Edit(Field::Secret, v)),
                    )
                    .push(button("Save in keyring", Msg::SaveSecret));
                let policy = self
                    .s
                    .read("guardrails", GuardrailPolicy::default())
                    .unwrap_or_default();
                col = col
                    .push(button("Allow the fallback workspace", Msg::AllowWorkspace))
                    .push(widget::text(format!(
                        "Approval for {} · {:?}",
                        self.field(Field::Agent),
                        policy
                            .overrides
                            .get(self.field(Field::Agent))
                            .unwrap_or(&policy.default)
                    )))
                    .push(widget::dropdown(
                        vec!["Ask", "Allowlisted", "Auto-approve"],
                        None,
                        |i| {
                            Msg::ScopePolicy(
                                [Approval::Ask, Approval::Allowlisted, Approval::Auto][i],
                            )
                        },
                    ))
                    .push(
                        widget::toggler(policy.automated_auto)
                            .label("Apply interactive approvals to automated sessions".to_owned())
                            .on_toggle(Msg::Automated),
                    );
                col = col.push(widget::text::heading("Install tools")).push(
                    widget::toggler(self.project_install)
                        .label("Install for the fallback workspace".to_owned())
                        .on_toggle(Msg::ProjectInstall),
                );
                for (name, pkg) in space_tether_common::tools::CLI_PACKAGES {
                    if agents::executable(name).is_none() {
                        col = col.push(
                            widget::button::standard(format!("Install {name} with mise")).on_press(
                                if self.project_install {
                                    action(
                                        "mise",
                                        &["-C", self.field(Field::Directory), "use", pkg],
                                    )
                                } else {
                                    action("mise", &["use", "--global", pkg])
                                },
                            ),
                        );
                    }
                }
                for tool in space_tether_common::tools::DESKTOP {
                    if !tool.installed(&self.s) {
                        col = col.push(
                            widget::button::standard(format!("Open {}", tool.name))
                                .on_press(action("xdg-open", &[tool.website])),
                        );
                    }
                }
                col = col
                    .push(widget::text(format!(
                        "Suggested local model · {}",
                        self.recommended
                    )))
                    .push(button(
                        "Download with Ollama",
                        action("ollama", &["pull", self.recommended]),
                    ));
            }
            "chat" => {
                col = col
                    .push(widget::text::title2("Chat"))
                    .push(self.input("Provider", Field::Provider))
                    .push(self.input("Model", Field::Model))
                    .push(button("Discover models", Msg::Refresh))
                    .push(button("Use this chat default", Msg::SaveChatChoice));
                for (p, models) in &self.models {
                    for model in models {
                        col = col.push(
                            widget::button::text(format!(
                                "{p} / {}  {} {}",
                                model.id,
                                model.parameters.as_deref().unwrap_or(""),
                                model.quantization.as_deref().unwrap_or("")
                            ))
                            .on_press(Msg::Model(p.clone(), model.id.clone())),
                        );
                    }
                }
                for turn in &self.messages {
                    col = col
                        .push(widget::text::heading(&turn.role))
                        .push(widget::text(&turn.content));
                }
                col = col.push(self.input("Message", Field::Prompt)).push(
                    widget::button::suggested("Send")
                        .on_press_maybe((!self.busy).then_some(Msg::Send)),
                );
            }
            "skills" => {
                col = col.push(widget::text::title2("Skills & theming"));
                for name in ["claude", "codex", "opencode"] {
                    let linked =
                        space_tether_common::sync::skills_linked(&self.s, name).unwrap_or(false);
                    col = col.push(
                        widget::toggler(linked)
                            .label(format!("Skills for {name}"))
                            .on_toggle(move |enable| {
                                action(
                                    "tether",
                                    &[
                                        "skills",
                                        if enable { "sync" } else { "unlink" },
                                        "--harness",
                                        name,
                                    ],
                                )
                            }),
                    );
                }
                col = col
                    .push(button(
                        "Generate OpenCode theme",
                        action("tether", &["theme-sync"]),
                    ))
                    .push(button(
                        "Watch COSMIC colors",
                        action(
                            "systemctl",
                            &["--user", "enable", "--now", "space-tether-theme.path"],
                        ),
                    ))
                    .push(button(
                        "Build an applet",
                        action("tether", &["build-applet"]),
                    ));
            }
            _ => {
                col = col.push(widget::text::title2("Crash & watch"));
                for r in self.sessions.values() {
                    col = col.push(widget::text(format!("{} · {:?}", r.session, r.state)));
                }
                if self.sessions.is_empty() {
                    col = col.push(widget::text("No reported sessions"));
                }
                for c in &self.crashes {
                    col = col
                        .push(widget::text(format!("{} · PID {}", c.executable, c.pid)))
                        .push(button("Diagnose", Msg::Diagnose(c.clone())));
                }
                if self.crashes.is_empty() {
                    col = col.push(widget::text("No recorded crashes"));
                }
                for name in &self.muted {
                    col = col.push(
                        widget::button::text(format!("Unmute {name}"))
                            .on_press(Msg::Unmute(name.clone())),
                    );
                }
            }
        }
        if !self.status.is_empty() {
            col = col.push(widget::text(&self.status));
        }
        widget::scrollable(col.width(Length::Fill)).into()
    }
}
