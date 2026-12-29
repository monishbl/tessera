//! tessera-core: what every surface of tessera-ui shares (docs/rust-ui-surfaces.md,
//! "The workspace"). The platform (Wayland layer surfaces, EGL, accessibility,
//! frame statistics), the shell's common state and the `Part` trait every
//! surface implements (shell.rs), the look's tokens (theme.rs, ui/theme.slint),
//! the services that read the system (services/), and helpers more than one
//! surface uses. Each surface is a crate of its own (native/tessera-ui/surfaces/),
//! and the tessera-ui binary (src/main.rs) names them all.
//!
//! A surface crate's lib.rs brings these modules in under the names they had
//! when everything was one crate (`crate::shell`, `crate::wayland`…), so a
//! surface's code reads the same as before the split.

pub mod a11y;
pub mod appicon;
pub mod away; // (files that may sit on a drive that doesn't answer, asked about without holding the UI thread)
pub mod clip; // (short silent clips decoded by ffmpeg into frames: Welcome's offers)
pub mod assistant_ui; // (the assistant's results panel and keys: the island and Spotlight's centre mode)
pub mod assistant_logo; // (the assistant's icon: the Badge filled with the edge light)
pub mod automations; // (Shortcuts automations: the rules, their schema and matching; the engine is host-shell's)
pub mod build_info; // (which build this is: --version, Settings → About and Software Update)
pub mod build_resolve; // (how build.rs decides it; tested in build_info)
pub mod build_progress; // (tools/build-progress.py's file: Software Update, the update screen)
pub mod cfgfile; // (config.json and state.json read and changed safely)
pub mod contain; // (a panic in one part never takes the shell down: contain.rs)
pub mod crash; // (crash reports: crash.rs)
pub mod damage;
pub mod dnd;
pub mod edgefx; // (the screen-edge light: Circle to Search and the assistant)
#[cfg(feature = "skia")]
pub mod skia;
pub mod egl;
pub mod gpu;
pub mod inhibit;
pub mod lock_widgets; // (the lock screen's small widgets: which and in what order, lock.widgets)
pub mod locale; // (the system's language for dates and times: names, 12/24-hour, the week's first day)
pub mod mainkey; // (the main key instead of Super, Alt and Super swapped)
pub mod keynames; // (media, symbol and keypad keys by plain name: shortcuts sheet, Settings, probes)
pub mod keystate; // (Caps Lock and the keyboard layout now: the password fields' hint, #761)
pub mod outside; // (popovers close on a press on any screen: outside.rs)
pub mod mira; // (Mira's local desktop API: the paired phone's link, notifications and trust for the lock)
pub mod memory; // (malloc's arenas and threshold, freed memory given back when quiet: memory.rs)
pub mod env;
pub mod old_names; // (Tessera's old name, until it has moved on every machine: old_names.rs)
pub mod face; // (face unlock's PAM services, hints and `--face-live`)
pub mod health; // (the health record Settings → Health shows: health.rs)
pub mod global_shortcuts; // (Hyprland's global shortcuts, as Quickshell's GlobalShortcut: standalone)
pub mod host; // (wave 4: the QML shell's side, in Rust; standalone only)
pub mod icon_theme;
pub mod iconmark;
pub mod idle; // (ext-idle-notify-v1 readings, wayland.rs State::idle_set)
pub mod icons;
pub mod paste; // (the clipboard read through data-control, no wl-paste: paste.rs)
pub mod picture;
pub mod power_supply; // (/sys/class/power_supply: own batteries, adapters of any name)
pub mod rank;
pub mod readlist; // (the reading list: share sheet "Read later", Search and Today, tessera-web --reader)
pub mod pacing; // (the display's refresh, frames on screen, frame timers, the idle timer grid)
pub mod perf; // (debug: loop stalls and list/window reloads, TESSERA_DEBUG: perf.rs)
pub mod rows; // (lists changed in place, not handed a new model: rows.rs)
pub mod selection; // (the text selected anywhere: Super+Shift+G's search, text actions)
pub mod search_route; // (the shell's answers for Search reach the part that asked: Search or the Overview)
pub mod search_ext; // (Search extensions: your programs in ~/.config/tessera/spotlight.d, docs/search-extensions.md)
pub mod search_index; // (Search's index of your files: its settings and place; host localindex.rs keeps it)
pub mod screentime; // (Settings → Screen time: the private record of app use, off by default: screentime.rs)
pub mod saver; // (battery saver: 60 Hz, reduced motion, slower background refreshes)
pub mod runloop;
pub mod seed;
pub mod services;
pub mod settings;
pub mod settings_history; // (config.json's earlier copies, kept as Tessera changes it: Settings → Software Update → Snapshots)
pub mod snapshots; // (the system's snapshots listed, read only: Settings → Software Update → Snapshots)
pub mod shell;
pub mod spacemap;
pub mod stats;
pub mod sysstat; // (the last minute of CPU, memory, network: desktop, resources, overlay)
pub mod surfaces;
pub mod textflex; // (Material's text face drawn as Qt draws it: textflex.rs)
pub mod theme;
pub mod tls;
pub mod tour; // (the first-time tour: its steps, words and settings, tour.rs)
pub mod swipe; // (motion that follows the finger: cards swiped away, panels pulled: swipe.rs, ui/swipe.slint)
pub mod touch; // (wl_touch as the pointer: taps, drags, long presses; every surface)
pub mod util;
pub mod wallpaper;
pub mod wayland;
pub mod weblink; // (web links: tessera-web, Tessera's quick-look browser, or the default browser)
pub mod wm;
pub mod xkblist; // (the keyboard layouts there are: Settings, host-system)
pub mod work; // (blocking work off the UI thread: a fixed pool and ordered lanes)

pub enum Msg {
    Run(Box<dyn FnOnce() + Send>),
    Quit,
    /// A service's new reading (any type; the shell keeps the newest of each)
    Data(Box<dyn std::any::Any + Send>),
    /// A message for one surface's part, by name
    Part(&'static str, Box<dyn std::any::Any + Send>),
    GlassPlugin(bool),
    ConfigChanged,
    A11yActivate(u64),
    A11yAction(u64, accesskit::ActionRequest),
    /// A line as the shell writes it to stdin, said by the host (standalone:
    /// host.rs, Host::say); the binary handles it as if it came on stdin
    Line(String),
}
