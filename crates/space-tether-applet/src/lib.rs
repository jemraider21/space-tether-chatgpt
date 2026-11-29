mod focus;
use cosmic::{
    Application, Element,
    app::{Core, Task},
    iced::{self, Rectangle, window::Id},
    surface::action::{app_popup, destroy_popup},
    widget,
};
use notify::Watcher;
use space_tether_common::{
    CommandRunner, Native, Settings,
    agents::AGENTS,
    usage::UsageSnapshot,
    watch::{Report, State},
};
use std::{
    collections::BTreeMap,
    fs,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};
pub fn run<const WATCH: bool>() -> iced::Result {
    cosmic::applet::run::<Panel<WATCH>>(())
}
struct Panel<const WATCH: bool> {
    core: Core,
    popup: Option<Id>,
    agent: String,
    usage: UsageSnapshot,
    sessions: BTreeMap<String, Report>,
    status: String,
    dirty: Arc<AtomicBool>,
    _watch: Option<notify::RecommendedWatcher>,
    pulse: bool,
}
#[derive(Clone, Debug)]
enum Msg {
    Closed(Id),
    Surface(cosmic::surface::Action<Msg>),
    Tick,
    Focus(Report),
    Run(String, Vec<String>),
    Finished(String),
}
impl<const WATCH: bool> Panel<WATCH> {
    fn refresh(&mut self) -> anyhow::Result<()> {
        let s = Settings::discover()?;
        self.agent = s.default_agent()?;
        self.usage =
            serde_json::from_slice(&fs::read(s.cache.join("usage.json")).unwrap_or_default())
                .unwrap_or_default();
        if WATCH {
            self.sessions = serde_json::from_slice(
                &fs::read(space_tether_common::watch::socket()?.with_extension("json"))
                    .unwrap_or_default(),
            )
            .unwrap_or_default();
        }
        Ok(())
    }
    fn popup_view(&self) -> Element<'_, Msg> {
        let mut col = widget::column([]).spacing(8).padding(12);
        if WATCH {
            if self.sessions.is_empty() {
                col = col.push(widget::text("No reported sessions"));
            }
            for r in self.sessions.values() {
                col = col.push(widget::text(format!("{} · {:?}", r.session, r.state)));
                col =
                    col.push(widget::button::text("Go to session").on_press(Msg::Focus(r.clone())));
            }
        } else {
            col = col.push(widget::text::heading(format!("Agent · {}", self.agent)));
            for name in AGENTS {
                col = col
                    .push(widget::button::text(name).on_press(cmd("tether", &["default", name])));
            }
            if self.usage.quotas.is_empty() {
                col = col.push(widget::text("Quota data unavailable"));
            }
            for (name, q) in &self.usage.quotas {
                for (label, value) in [("5 hours", q.session), ("Weekly", q.weekly)] {
                    if let Some(v) = value {
                        col = col
                            .push(widget::text(format!("{name} · {label} · {v:.0}% used")))
                            .push(widget::determinate_linear(v as f32 / 100.0));
                    }
                }
            }
            col = col
                .push(widget::button::text("Launch").on_press(cmd("tether", &["launch"])))
                .push(widget::button::text("Sync now").on_press(cmd("tether", &["usage-sync"])))
                .push(
                    widget::button::text("Build applet").on_press(cmd("tether", &["build-applet"])),
                );
        }
        col = col.push(widget::button::text("Configure…").on_press(cmd(
            "space-tether-app",
            &["--page", if WATCH { "watch" } else { "setup" }],
        )));
        if !self.status.is_empty() {
            col = col.push(widget::text(&self.status));
        }
        self.core.applet.popup_container(col).into()
    }
}
fn cmd(program: &str, args: &[&str]) -> Msg {
    Msg::Run(program.into(), args.iter().map(|s| s.to_string()).collect())
}
impl<const WATCH: bool> Application for Panel<WATCH> {
    type Executor = cosmic::executor::Default;
    type Flags = ();
    type Message = Msg;
    const APP_ID: &'static str = if WATCH {
        "io.github.jemraider21.SpaceTether.Watch"
    } else {
        "io.github.jemraider21.SpaceTether.Applet"
    };
    fn core(&self) -> &Core {
        &self.core
    }
    fn core_mut(&mut self) -> &mut Core {
        &mut self.core
    }
    fn init(core: Core, (): ()) -> (Self, Task<Msg>) {
        let dirty = Arc::new(AtomicBool::new(true));
        let flag = dirty.clone();
        let watcher = (|| -> anyhow::Result<_> {
            let s = Settings::discover()?;
            let mut w =
                notify::recommended_watcher(move |event: notify::Result<notify::Event>| {
                    if event.is_ok_and(|e| {
                        matches!(
                            e.kind,
                            notify::EventKind::Create(_)
                                | notify::EventKind::Modify(_)
                                | notify::EventKind::Remove(_)
                        )
                    }) {
                        flag.store(true, Ordering::Release);
                    }
                })?;
            let mut dirs = vec![s.directory, s.cache];
            if WATCH {
                dirs.push(
                    space_tether_common::watch::socket()?
                        .parent()
                        .unwrap()
                        .into(),
                );
            }
            for dir in dirs {
                fs::create_dir_all(&dir)?;
                w.watch(&dir, notify::RecursiveMode::NonRecursive)?;
            }
            Ok(w)
        })();
        let status = watcher
            .as_ref()
            .err()
            .map(ToString::to_string)
            .unwrap_or_default();
        let mut p = Self {
            core,
            popup: None,
            agent: String::new(),
            usage: UsageSnapshot::default(),
            sessions: BTreeMap::new(),
            status,
            dirty,
            _watch: watcher.ok(),
            pulse: false,
        };
        if let Err(e) = p.refresh() {
            p.status = e.to_string();
        }
        (p, Task::none())
    }
    fn subscription(&self) -> iced::Subscription<Msg> {
        iced::time::every(Duration::from_millis(750)).map(|_| Msg::Tick)
    }
    fn on_close_requested(&self, id: Id) -> Option<Msg> {
        Some(Msg::Closed(id))
    }
    fn update(&mut self, msg: Msg) -> Task<Msg> {
        match msg {
            Msg::Tick => {
                self.pulse = !self.pulse;
                if (self.dirty.swap(false, Ordering::AcqRel) || self._watch.is_none())
                    && let Err(e) = self.refresh()
                {
                    self.status = e.to_string();
                }
            }
            Msg::Closed(id) => {
                if self.popup == Some(id) {
                    self.popup = None;
                }
            }
            Msg::Surface(action) => return cosmic::task::message(cosmic::Action::Surface(action)),
            Msg::Finished(s) => {
                self.status = s;
                self.dirty.store(true, Ordering::Release);
            }
            Msg::Focus(r) => {
                return cosmic::task::future(async move {
                    let result = tokio::task::spawn_blocking(move || focus::session(r)).await;
                    Msg::Finished(match result {
                        Ok(Ok(())) => String::new(),
                        Ok(Err(e)) => e.to_string(),
                        Err(e) => e.to_string(),
                    })
                });
            }
            Msg::Run(program, args) => {
                return cosmic::task::future(async move {
                    let out = Native.command(&program).args(args).output().await;
                    Msg::Finished(match out {
                        Ok(o) if o.status.success() => String::new(),
                        Ok(o) => String::from_utf8_lossy(&o.stderr).into(),
                        Err(e) => e.to_string(),
                    })
                });
            }
        }
        Task::none()
    }
    fn view(&self) -> Element<'_, Msg> {
        let current = self.popup;
        let count = self
            .sessions
            .values()
            .filter(|r| r.state == State::Blocked)
            .count();
        let button = if WATCH && count > 0 {
            self.core.applet.button_from_element(
                widget::text(format!("{} {count}", if self.pulse { "●" } else { "○" })),
                true,
            )
        } else {
            self.core.applet.icon_button(if WATCH {
                "notifications-disabled-symbolic"
            } else {
                "utilities-terminal-symbolic"
            })
        };
        let button = button.on_press_with_rectangle(move |offset, bounds| {
            if let Some(id) = current {
                return Msg::Surface(destroy_popup(id));
            }
            Msg::Surface(app_popup::<Self>(
                |_| Default::default(),
                move |state| {
                    let id = Id::unique();
                    state.popup = Some(id);
                    let mut p = state.core.applet.get_popup_settings(
                        state.core.main_window_id().unwrap(),
                        id,
                        None,
                        None,
                        None,
                    );
                    p.positioner.anchor_rect = Rectangle {
                        x: (bounds.x - offset.x) as i32,
                        y: (bounds.y - offset.y) as i32,
                        width: bounds.width as i32,
                        height: bounds.height as i32,
                    };
                    p
                },
                Some(Box::new(|state| {
                    state.popup_view().map(cosmic::Action::App)
                })),
            ))
        });
        if WATCH {
            button.into()
        } else {
            iced::widget::mouse_area(button)
                .on_middle_press(cmd("tether", &["launch"]))
                .into()
        }
    }
    fn style(&self) -> Option<iced::theme::Style> {
        Some(cosmic::applet::style())
    }
}
