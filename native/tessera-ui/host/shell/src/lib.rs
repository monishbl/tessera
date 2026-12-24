//! The host's shell services (wave 4, core/src/host.rs): what
//! shell/TesseraShell.qml, shell/common/ and the shell-wide services do,
//! standalone. Also the IPC socket and `tessera-ui ipc call` (ipc.rs).
//! Each module names the QML file(s) it replaces; PORT-NOTES.md says what
//! is ported, what differs, and how to check it.
//!
//!   common      Paths, Config's reading and writing, UiState, Launch, SettingsMap's
//!               aliases, CoolDown's rules, KeptProcess, the wallpaper's tone
//!   panels      Panels (which panel is open and where) with RustUi's forwarding,
//!               the `panels`, `shell` and `rustui` IPC targets
//!   island      Island and IslandCycle
//!   bridges     Welcome, Overlay, Lock and the login intro, hot corners, OSD and
//!               Polkit IPC, Launch/FilePicker/Wallpaper calls, Settings' look and notify groups
//!   activity    live activities anyone can post (`ipc call activity …`), builds, notifications with progress
//!   appearance  CoolDown and the glass line
//!   glassbuild  Settings' "Glass effect is off": the plugin's build state, and building it
//!   events      Events, EventWatch, Startup, StartupSounds
//!   sounds      Sounds
//!   tour        the first-time tour (tessera_core::tour): its events, celebrations and settings
//!   intents     Intents
//!   probes      Backends, Needs, ShellPriority, Conflicts, Health, Keybinds, HyprlandLink, BugReport
//!   shortcuts   the GlobalShortcut lists, by name
//!   automations Shortcuts automations: the engine (the rules are tessera_core::automations)
//!   ipc         the socket and the client

pub mod activity;
pub mod appearance;
pub mod automations;
pub mod bridges;
pub mod common;
pub mod events;
pub mod glassbuild;
pub mod intents;
pub mod ipc;
pub mod island;
pub mod island_live;
pub mod panels;
pub mod probes;
pub mod shortcuts;
pub mod sounds;
pub mod tour;

use tessera_core::host::Service;

/// Every service of this crate (the binary collects them: src/main.rs).
/// Bridges is before Sounds: it looks for this session's mark before the
/// startup chime makes it (the login intro plays only on the first start).
pub fn services() -> Vec<Box<dyn Service>> {
    vec![
        Box::new(ipc::IpcServer::default()),
        Box::new(events::Events::default()),
        Box::new(events::Startup::default()),
        Box::new(panels::Panels::new()),
        // (before the island: it draws what this says, in the same turn)
        Box::new(activity::Activities::default()),
        Box::new(island::Island::default()),
        Box::new(appearance::Appearance::default()),
        Box::new(glassbuild::GlassBuild::default()),
        Box::new(bridges::Bridges::default()),
        // (before Sounds: a paused tour is offered only at a login, Sounds' mark not yet made)
        Box::new(tour::Tour::default()),
        Box::new(sounds::Sounds::default()),
        Box::new(intents::Intents),
        Box::new(probes::Probes::default()),
        Box::new(shortcuts::Shortcuts::default()),
        Box::new(automations::Automations::default()),
    ]
}
