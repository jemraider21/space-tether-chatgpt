//! Focus a reported terminal by its foreign-toplevel identifier.
use anyhow::{Context, Result, ensure};
use cosmic::cctk::{
    self,
    cosmic_protocols::toplevel_management::v1::client::zcosmic_toplevel_manager_v1::ZcosmicToplelevelManagementCapabilitiesV1 as Capability,
    sctk::registry::{ProvidesRegistryState, RegistryState},
    toplevel_info::{ToplevelInfoHandler, ToplevelInfoState},
    toplevel_management::{ToplevelManagerHandler, ToplevelManagerState},
    wayland_client::{
        self, Connection, QueueHandle, WEnum, globals::registry_queue_init,
        protocol::wl_seat::WlSeat,
    },
    wayland_protocols::ext::foreign_toplevel_list::v1::client::ext_foreign_toplevel_handle_v1::ExtForeignToplevelHandleV1 as Handle,
};
use space_tether_common::{CommandRunner, Native, watch::Report};
struct Windows {
    registry: RegistryState,
    info: ToplevelInfoState,
    manager: ToplevelManagerState,
    can_activate: bool,
}
impl ProvidesRegistryState for Windows {
    fn registry(&mut self) -> &mut RegistryState {
        &mut self.registry
    }
    cctk::sctk::registry_handlers!();
}
impl ToplevelInfoHandler for Windows {
    fn toplevel_info_state(&mut self) -> &mut ToplevelInfoState {
        &mut self.info
    }
    fn new_toplevel(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &Handle) {}
    fn update_toplevel(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &Handle) {}
    fn toplevel_closed(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &Handle) {}
}
impl ToplevelManagerHandler for Windows {
    fn toplevel_manager_state(&mut self) -> &mut ToplevelManagerState {
        &mut self.manager
    }
    fn capabilities(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        caps: Vec<WEnum<Capability>>,
    ) {
        self.can_activate = caps.contains(&WEnum::Value(Capability::Activate));
    }
}
cctk::sctk::delegate_registry!(Windows);
cctk::delegate_toplevel_info!(Windows);
cctk::delegate_toplevel_manager!(Windows);
wayland_client::delegate_noop!(Windows: ignore WlSeat);
fn activate(target: &str) -> Result<()> {
    let connection = Connection::connect_to_env()?;
    let (globals, mut queue) = registry_queue_init(&connection)?;
    let handle = queue.handle();
    let registry = RegistryState::new(&globals);
    let seat = globals.bind::<WlSeat, _, _>(&handle, 1..=7, ())?;
    let info = ToplevelInfoState::try_new(&registry, &handle).context("Window list unavailable")?;
    let manager = ToplevelManagerState::try_new(&registry, &handle)
        .context("Window management unavailable")?;
    let mut state = Windows {
        registry,
        info,
        manager,
        can_activate: false,
    };
    // Initial list events introduce the handles. A second roundtrip delivers their metadata.
    queue.roundtrip(&mut state)?;
    queue.roundtrip(&mut state)?;
    ensure!(state.can_activate, "The compositor restricts activation");
    let window = state
        .info
        .toplevels()
        .find(|t| t.identifier == target)
        .and_then(|t| t.cosmic_toplevel.as_ref())
        .context("Terminal window no longer available")?;
    state.manager.manager.activate(window, &seat);
    queue.roundtrip(&mut state)?;
    Ok(())
}
pub fn session(report: Report) -> Result<()> {
    report.validate()?;
    if let Some(pane) = report.pane {
        ensure!(
            Native
                .blocking_command("tmux")
                .args(["select-pane", "-t", &pane])
                .status()?
                .success(),
            "Could not select tmux pane"
        );
    }
    if report
        .window
        .as_deref()
        .is_some_and(|id| activate(id).is_ok())
    {
        return Ok(());
    }
    ensure!(
        Native
            .blocking_command("notify-send")
            .args(["--", "Return to the agent terminal", &report.session])
            .status()?
            .success(),
        "Unable to show terminal notification"
    );
    Ok(())
}
