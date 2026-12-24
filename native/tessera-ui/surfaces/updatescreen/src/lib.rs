//! The update screen, in Rust: `tessera-ui --update-screen [-p] <dir>`, in
//! place of `qs -p <dir>` with shell/assets/updater/shell.qml. A full-screen
//! screen on every display while update-run.sh stops the shell, updates,
//! rebuilds and starts the new shell. Not a shell surface: its own process
//! and loop (`run`, like the greeter's), so it stays up while the shell
//! restarts; src/main.rs hands over to it before anything else.
//!
//! <dir> is the update's copy of the screen (`$T/ui`); like the QML, it reads
//!   <dir>/../status     update-run.sh's: state \t percent \t text \t detail[\x1f backup folder[\x1f restored]]
//!                       (restored: yes when the updater put everything back; only then
//!                       "Nothing was lost.", audit #697)
//!                       (state run | restart | done: fade out, quit | error: wait for Close)
//!   <dir>/../log        the update's whole output (Show details: its last lines)
//!   $XDG_STATE_HOME/tessera/build-progress.json  while the shell (or the
//!                       glass plugin) is built: the step, how far, the time
//!                       (tools/build-progress.py; tessera_core::build_progress)
//!   <dir>/../look.json  the menu icon: {"glyph": Phosphor glyph, "image": a picture's path}
//!   <dir>/Phosphor-Fill.ttf  the glyph's font (else the repository's, as the shell finds it)
//! The `-p` is accepted (and passed by the scripts) so the process reads
//! like the QML one's (`… -p $T/ui`): update-run.sh's own checks for its
//! screen (`pgrep -f -- "-p $T/ui"`, is_tessera) find either. The path holds
//! `/tessera-update.`, which every script that stops shells skips.
//! `--probe` only says it's there (exit 0, nothing drawn): the scripts ask
//! before choosing it over the QML (an older tessera-ui exits 2).
//!
//! As the QML: up at least 5 s; the status read every 250 ms until done or
//! error; done: 600 ms or more of "up to date", then a 400 ms fade and quit;
//! error: the keyboard (Return, Escape) and the pointer (Close), with Show
//! details and the output still there to read and copy (audit #695); gone after 15 minutes unless it's showing an error (or a build
//! is still going: the first build of the shell can take longer).

pub mod ui {
    slint::include_modules!();
}

use slint::ComponentHandle;
use smithay_client_toolkit::reexports::client::protocol::wl_output::WlOutput;
use smithay_client_toolkit::shell::wlr_layer::{Anchor, KeyboardInteractivity, Layer};
use smithay_client_toolkit::shell::WaylandSurface;
use std::any::Any;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{Duration, Instant};
use tessera_core::shell::Part;
use tessera_core::wayland::{Spec, State, Surface};
use tessera_core::Msg;

const NAME: &str = "updatescreen";
const NS: &str = "tessera:update";

/// Asked for: `--update-screen`
pub fn wanted(args: &[String]) -> bool {
    args.iter().skip(1).any(|a| a == "--update-screen")
}

/// `--update-screen [-p] <dir>`: the dir; `--probe` anywhere: none needed
#[derive(Debug, PartialEq)]
pub enum Ask {
    Probe,
    Show(PathBuf),
    Bad,
}

pub fn ask(args: &[String]) -> Ask {
    if args.iter().any(|a| a == "--probe") {
        return Ask::Probe;
    }
    let mut it = args.iter().skip_while(|a| *a != "--update-screen").skip(1).filter(|a| *a != "-p" && *a != "--path");
    match it.next() {
        Some(d) if !d.starts_with("--") => Ask::Show(PathBuf::from(d)),
        _ => Ask::Bad,
    }
}

/// update-run.sh's status line, as the QML reads it
#[derive(Clone, Debug, PartialEq)]
pub struct Status {
    pub phase: String,
    pub percent: f32,
    pub step: String,
    pub detail: String,
    pub backup: String,
    /// the updater said it put everything back as it was (audit #697)
    pub restored: bool,
}

impl Default for Status {
    fn default() -> Self {
        Status { phase: "run".into(), percent: 0.0, step: "Preparing".into(), detail: String::new(), backup: String::new(), restored: false }
    }
}

/// JavaScript's parseFloat: the number at the start, else None
fn parse_float(s: &str) -> Option<f32> {
    let s = s.trim_start();
    let mut end = 0;
    let b = s.as_bytes();
    let (mut dot, mut digits) = (false, false);
    if end < b.len() && (b[end] == b'+' || b[end] == b'-') {
        end += 1;
    }
    while end < b.len() {
        match b[end] {
            b'0'..=b'9' => digits = true,
            b'.' if !dot => dot = true,
            _ => break,
        }
        end += 1;
    }
    if !digits {
        return None;
    }
    s[..end].parse().ok()
}

/// The status after reading `text` (the file), from `prev`: None when it
/// has fewer than three fields (it's left as it was). The percent only rises.
pub fn read_status(text: &str, prev: &Status, home: &str) -> Option<Status> {
    let f: Vec<&str> = text.trim().split('\t').collect();
    if f.len() < 3 {
        return None;
    }
    let pct = parse_float(f[1]).filter(|v| !v.is_nan()).unwrap_or(0.0);
    let mut d = f.get(3).copied().unwrap_or("").split('\u{1f}');
    let detail = d.next().unwrap_or("").to_string();
    let backup = d.next().unwrap_or("");
    let restored = d.next().unwrap_or("").trim() == "yes";
    // (JavaScript's replace: the first one only)
    let backup = if home.is_empty() { backup.to_string() } else { backup.replacen(home, "~", 1) };
    Some(Status { phase: f[0].to_string(), percent: prev.percent.max(pct.min(100.0)), step: f[2].to_string(), detail, backup, restored })
}

/// The one bar: the update's percent, and while a build runs (its 0…1
/// fraction), the build drawn in the room ahead of it (half of what's left
/// before 99), so a build no longer sends the bar back to 0 and its end
/// forward to the next step. Never goes back: a build's own fraction that
/// dips (its ETA comes or goes) or a step after the build that's below
/// where the build got to holds the bar where it is (audit #694)
pub fn bar_value(prev: f32, percent: f32, build: Option<f32>) -> f32 {
    let pct = percent.clamp(0.0, 100.0);
    let v = match build {
        Some(f) => pct + f.clamp(0.0, 1.0) * (99.0 - pct).max(0.0) / 2.0,
        None => pct,
    };
    prev.max(v).min(100.0)
}

/// The Copy button's word: Copy, then Copied or Couldn't copy for 2 s (audit #696)
pub fn copy_word(copied: Option<bool>) -> &'static str {
    match copied {
        None => "Copy",
        Some(true) => "Copied",
        Some(false) => "Couldn't copy",
    }
}

/// How long "up to date" stays before the fade: the screen is up at least
/// 5 s in all, however quick the update (and the message at least 600 ms).
/// A restart into an update made ready in the background (its first status
/// is "restart": update-run.sh finish) is seconds long, and so is the
/// screen: at least 2 s in all
pub fn finish_pause(open_for: Duration, restart_only: bool) -> Duration {
    Duration::from_millis(if restart_only { 2000 } else { 5000 }).saturating_sub(open_for).max(Duration::from_millis(600))
}

enum M {
    Poll,
    Close,
    Details,
    Copy,
    Fade,
    Quit,
    GiveUp,
    /// wl-copy's answer (true: it copied)
    Copied(bool),
    CopyReset,
}

struct Win {
    output: String,
    surface: Rc<Surface>,
    ui: ui::UpdateScreen,
    opened: bool,
    settled: bool,
    /// the input region last set while it works (Show details and the output)
    hit: (i32, i32, i32, i32),
}

pub struct UpdateScreen {
    dir: PathBuf,
    status: Status,
    home: String,
    glyph: String,
    image: Option<slint::Image>,
    wins: Vec<Win>,
    opened_at: Instant,
    seen_status: bool,
    restart_only: bool,
    finishing: bool,
    poll: slint::Timer,
    finish: slint::Timer,
    quit: slint::Timer,
    give_up: slint::Timer,
    /// the build under way, as shown
    build: Option<tessera_core::build_progress::View>,
    details: bool,
    log: String,
    polls: u32,
    /// the bar as drawn (bar_value: only rises)
    bar: f32,
    /// Copy's answer, for 2 s
    copied: Option<bool>,
    copy_reset: slint::Timer,
    /// since when update-run.sh (../pid) has been gone with the status still
    /// working: after a few seconds, the error screen with Close (audit #70)
    gone_since: Option<Instant>,
}

/// The step line for a build: "Building the shell — compiling slint (212 of 431)"
/// ("Linking the shell (the longest step, a few minutes)" says it all)
pub fn build_line(v: &tessera_core::build_progress::View) -> String {
    if v.step.is_empty() || v.step.starts_with("Linking") {
        return if v.step.is_empty() { v.title.clone() } else { v.step.clone() };
    }
    let mut c = v.step.chars();
    let first = c.next().map(|f| f.to_lowercase().collect::<String>()).unwrap_or_default();
    // (a crate's name stays as it is: only a capital word is lowered)
    let step = if v.step.split(' ').next().is_some_and(|w| w.chars().skip(1).all(|ch| ch.is_lowercase())) { first + c.as_str() } else { v.step.clone() };
    format!("{} — {step}", v.title)
}

impl UpdateScreen {
    pub fn new(dir: PathBuf, font: bool) -> Self {
        let (mut glyph, mut image) = (String::new(), None);
        if let Some(j) = std::fs::read_to_string(dir.join("../look.json")).ok().and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok()) {
            glyph = j["glyph"].as_str().unwrap_or("").to_string();
            let path = j["image"].as_str().unwrap_or("");
            if !path.is_empty() {
                image = picture(Path::new(path));
            }
        }
        if !font {
            glyph.clear();
        }
        UpdateScreen {
            dir,
            status: Status::default(),
            home: std::env::var("HOME").unwrap_or_default(),
            glyph,
            image,
            wins: Vec::new(),
            opened_at: Instant::now(),
            seen_status: false,
            restart_only: false,
            finishing: false,
            poll: slint::Timer::default(),
            finish: slint::Timer::default(),
            quit: slint::Timer::default(),
            give_up: slint::Timer::default(),
            build: None,
            details: false,
            log: String::new(),
            polls: 0,
            bar: 0.0,
            copied: None,
            copy_reset: slint::Timer::default(),
            gone_since: None,
        }
    }

    fn send(st: &State) -> impl Fn(M) + Clone + 'static {
        let to = st.shell.sender(NAME);
        move |m| to(Box::new(m))
    }

    fn error(&self) -> bool {
        self.status.phase == "error"
    }

    /// The build's progress and (Show details) the output, with the status
    fn reload_build(&mut self) {
        self.polls = self.polls.wrapping_add(1);
        let b = if self.status.phase == "run" { tessera_core::build_progress::read().filter(|v| v.active) } else { None };
        let log_due = self.details && (self.polls % 4 == 1 || self.log.is_empty());
        if log_due {
            self.log = tessera_core::build_progress::tail(&self.dir.join("../log"), 200);
        }
        if b != self.build || log_due {
            self.build = b;
            self.push();
        }
    }

    fn reload(&mut self, st: &mut State) {
        self.reload_build();
        let read = std::fs::read_to_string(self.dir.join("../status")).ok().and_then(|text| read_status(&text, &self.status, &self.home));
        // (no status to read, and nobody left to write one: it stopped. The
        // screen takes every click, so it must never wait for nothing)
        let mut s = match read {
            Some(s) => s,
            None if self.dir.exists() && runner_alive(&self.dir.join("../pid")) => return,
            None => self.status.clone(),
        };
        // (its runner gone, killed or crashed, with the status still saying it works)
        if s.phase != "done" && s.phase != "error" && !(self.dir.exists() && runner_alive(&self.dir.join("../pid"))) {
            let since = *self.gone_since.get_or_insert_with(Instant::now);
            if since.elapsed() >= Duration::from_secs(8) {
                s = Status { phase: "error".into(), percent: s.percent, step: "The update stopped unexpectedly".into(),
                             detail: "Close this, then run Software Update again.".into(), backup: String::new(), restored: false };
            }
        } else {
            self.gone_since = None;
        }
        let was_error = self.error();
        // (the first status it reads: a restart only, or a whole update)
        if !self.seen_status {
            self.seen_status = true;
            self.restart_only = s.phase == "restart";
        }
        self.status = s;
        // (the error screen keeps the output: read to its end once more)
        if self.error() && !was_error && self.details {
            self.log = tessera_core::build_progress::tail(&self.dir.join("../log"), 200);
        }
        self.push();
        if self.error() != was_error {
            self.input(st);
        }
        if self.status.phase == "done" || self.error() {
            self.poll.stop();
        }
        if self.status.phase == "done" && !self.finishing {
            self.finishing = true;
            let to = Self::send(st);
            self.finish.start(slint::TimerMode::SingleShot, finish_pause(self.opened_at.elapsed(), self.restart_only), move || to(M::Fade));
        }
    }

    fn push(&mut self) {
        let frac = self.build.as_ref().filter(|_| self.status.phase == "run").and_then(|b| b.fraction);
        self.bar = bar_value(self.bar, self.status.percent, frac);
        for w in &self.wins {
            let g = w.ui.global::<ui::Up>();
            g.set_phase(self.status.phase.clone().into());
            g.set_percent(self.status.percent);
            g.set_step(self.status.step.clone().into());
            g.set_detail(self.status.detail.clone().into());
            g.set_backup(self.status.backup.clone().into());
            g.set_restored(self.status.restored);
            g.set_build(self.build.is_some());
            if let Some(b) = &self.build {
                g.set_build_step(build_line(b).into());
                g.set_build_time(b.time.clone().into());
                g.set_build_fraction(b.fraction.unwrap_or(-1.0));
            }
            g.set_bar(self.bar);
            g.set_details(self.details);
            g.set_log(self.log.clone().into());
            g.set_copy_word(copy_word(self.copied).into());
        }
    }

    /// While it works only Show details (and the open output) takes clicks:
    /// the rectangle the UI says, set again when it moves
    fn hit_region(st: &mut State, w: &mut Win) {
        let ui = &w.ui;
        let r = (ui.get_hit_x() as i32, ui.get_hit_y() as i32, ui.get_hit_w().ceil() as i32, ui.get_hit_h().ceil() as i32);
        // (the rectangle is kept for the record only: the whole opaque screen
        // takes the pointer, so a click never lands, unseen, in a window
        // under it; audit #69)
        if r != w.hit {
            w.hit = r;
            let _ = st;
        }
    }

    /// Only the error screen takes input (QML: its mask and keyboard focus)
    fn input(&self, st: &mut State) {
        let error = self.error();
        for w in &self.wins {
            Self::input_of(st, w, error);
        }
    }

    fn input_of(st: &mut State, w: &Win, error: bool) {
        // (all of it takes the pointer; the keyboard: the error screen's
        // own, else on demand: a click on the screen takes it from the app
        // under it, and a password prompt still gets it; audit #69)
        st.set_input_region(&w.surface, None);
        w.surface.layer.set_keyboard_interactivity(if error { KeyboardInteractivity::Exclusive } else { KeyboardInteractivity::OnDemand });
        w.surface.layer.commit();
        if error {
            w.ui.invoke_focus_keys();
        }
    }
}

/// The update's output onto the clipboard: wl-copy with the file on its
/// stdin; false when there's no file, no wl-copy, or it failed
fn copy_file(log: &Path) -> bool {
    use std::os::unix::process::CommandExt;
    let Ok(f) = std::fs::File::open(log) else { return false };
    let mut c = std::process::Command::new("wl-copy");
    c.stdin(f).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null());
    // (signals unblocked in the child, as bridge::run's; audit #104)
    unsafe {
        c.pre_exec(|| {
            tessera_core::util::child_signals();
            Ok(())
        });
    }
    c.status().is_ok_and(|s| s.success())
}

/// update-run.sh still running: its pid file names a live process (no pid
/// file: an older runner, taken as alive)
pub fn runner_alive(pid_file: &Path) -> bool {
    let Ok(text) = std::fs::read_to_string(pid_file) else { return true };
    let Ok(pid) = text.trim().parse::<u32>() else { return true };
    Path::new(&format!("/proc/{pid}")).exists()
}

/// The menu icon's picture (the distro's logo: SVG or a bitmap), 52 px at 2×
fn picture(path: &Path) -> Option<slint::Image> {
    let img = tessera_core::appicon::load(path, 104)?;
    let mut buf = slint::SharedPixelBuffer::<slint::Rgba8Pixel>::new(img.w as u32, img.h as u32);
    for (d, s) in buf.make_mut_slice().iter_mut().zip(img.px.iter()) {
        let c = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
        *d = slint::Rgba8Pixel { r: c(s[0]), g: c(s[1]), b: c(s[2]), a: c(s[3]) };
    }
    Some(slint::Image::from_rgba8_premultiplied(buf))
}

impl Part for UpdateScreen {
    fn name(&self) -> &'static str {
        NAME
    }

    fn start(&mut self, st: &mut State) {
        eprintln!("tessera-ui: update screen, {}", self.dir.display());
        self.opened_at = Instant::now();
        let to = Self::send(st);
        self.poll.start(slint::TimerMode::Repeated, Duration::from_millis(250), move || to(M::Poll));
        // A last way out if the updater itself is gone
        let to = Self::send(st);
        self.give_up.start(slint::TimerMode::SingleShot, Duration::from_secs(15 * 60), move || to(M::GiveUp));
        self.reload(st);
    }

    fn output_added(&mut self, st: &mut State, output: &WlOutput, name: &str) {
        if self.wins.iter().any(|w| w.output == name) {
            return;
        }
        let error = self.error();
        let surface = st.prepare_surface(Spec {
            layer: Layer::Overlay,
            namespace: NS,
            output: Some((output, name)),
            anchor: Anchor::TOP | Anchor::BOTTOM | Anchor::LEFT | Anchor::RIGHT,
            size: (0, 0),
            exclusive: -1,
            keyboard: if error { KeyboardInteractivity::Exclusive } else { KeyboardInteractivity::OnDemand },
            margin_left: 0,
        });
        let ui = ui::UpdateScreen::new().expect("UpdateScreen");
        let g = ui.global::<ui::Up>();
        g.set_glyph(self.glyph.clone().into());
        g.set_has_image(self.image.is_some());
        if let Some(i) = &self.image {
            g.set_image(i.clone());
        }
        let to = Self::send(st);
        g.on_close(move || to(M::Close));
        let to = Self::send(st);
        g.on_toggle_details(move || to(M::Details));
        let to = Self::send(st);
        g.on_copy_log(move || to(M::Copy));
        // (a window made while it fades out starts out faded)
        g.set_leaving(self.quit.running());
        ui.show().expect("show");
        let w = Win { output: name.to_string(), surface, ui, opened: false, settled: false, hit: (0, 0, 0, 0) };
        // (from the start, not only once an error came: clicks went through
        // the opaque screen to the windows under it; 24 Dec)
        Self::input_of(st, &w, error);
        self.wins.push(w);
        self.push();
    }

    fn output_removed(&mut self, st: &mut State, name: &str) {
        if let Some(i) = self.wins.iter().position(|w| w.output == name) {
            let w = self.wins.remove(i);
            st.drop_surface(&w.surface);
        }
    }

    fn surface_closed(&mut self, st: &mut State, surface: &Rc<Surface>) {
        if let Some(i) = self.wins.iter().position(|w| Rc::ptr_eq(&w.surface, surface)) {
            let w = self.wins.remove(i);
            st.drop_surface(&w.surface);
        }
    }

    fn message(&mut self, st: &mut State, msg: Box<dyn Any + Send>) {
        let Ok(m) = msg.downcast::<M>() else { return };
        match *m {
            M::Poll => self.reload(st),
            M::Close => st.exit = true,
            M::Details => {
                self.details = !self.details;
                self.log.clear();
                self.reload_build();
                self.push();
            }
            M::Copy => {
                // (on a thread; its exit status says Copied or Couldn't copy)
                let log = self.dir.join("../log");
                let tx = st.tx.clone();
                std::thread::spawn(move || {
                    let ok = copy_file(&log);
                    let _ = tx.send(Msg::Part(NAME, Box::new(M::Copied(ok))));
                });
            }
            M::Copied(ok) => {
                self.copied = Some(ok);
                self.push();
                let to = Self::send(st);
                self.copy_reset.start(slint::TimerMode::SingleShot, Duration::from_secs(2), move || to(M::CopyReset));
            }
            M::CopyReset => {
                self.copied = None;
                self.push();
            }
            M::GiveUp => {
                // (a build still going: the first one of the shell can take longer)
                if self.build.is_some() {
                    let to = Self::send(st);
                    self.give_up.start(slint::TimerMode::SingleShot, Duration::from_secs(5 * 60), move || to(M::GiveUp));
                } else if !self.error() {
                    st.exit = true;
                }
            }
            M::Fade => {
                for w in &self.wins {
                    w.ui.global::<ui::Up>().set_leaving(true);
                }
                let to = Self::send(st);
                self.quit.start(slint::TimerMode::SingleShot, Duration::from_millis(450), move || to(M::Quit));
            }
            M::Quit => st.exit = true,
        }
    }

    fn after_frame(&mut self, st: &mut State) {
        let error = self.error();
        for w in self.wins.iter_mut() {
            if !error {
                Self::hit_region(st, w);
            }
            tessera_core::picture::second_frame(&w.surface, &mut w.settled);
            // (fades in once it's on screen: QML's shown = 1 at start)
            if !w.opened && w.surface.mapped.get() {
                w.opened = true;
                w.ui.global::<ui::Up>().set_opened(true);
            }
        }
    }
}

/// A font file from the screen's copy, for Slint's text; false: not there
pub fn register_font(path: &Path) -> bool {
    use slint::fontique_012::fontique;
    let Ok(file) = std::fs::File::open(path) else { return false };
    // (read, not mapped: the copy is removed while the screen may still run)
    let mut data = Vec::new();
    if std::io::Read::read_to_end(&mut &file, &mut data).is_err() || data.is_empty() {
        return false;
    }
    let mut collection = slint::fontique_012::shared_collection();
    !collection.register_fonts(fontique::Blob::new(std::sync::Arc::new(data)), None).is_empty()
}

/// The screen's own loop (main.rs's, with this one part and no shell on
/// stdin): ends when it's done, closed, after 15 minutes, or on SIGTERM.
pub fn run(args: &[String], started: Instant) {
    use calloop::signals::{Signal, Signals};
    use calloop::EventLoop;
    use smithay_client_toolkit::reexports::calloop_wayland_source::WaylandSource;

    let dir = match ask(args) {
        Ask::Probe => return,
        Ask::Show(d) => d,
        Ask::Bad => {
            eprintln!("tessera-ui: usage: tessera-ui --update-screen [-p] <dir> (the update's copy of the screen: <dir>/../status)");
            std::process::exit(2);
        }
    };
    let mut event_loop: EventLoop<'static, State> = EventLoop::try_new().expect("event loop");
    let lh = event_loop.handle();
    let signals = Signals::new(&[Signal::SIGTERM, Signal::SIGINT]).expect("signalfd");
    lh.insert_source(signals, |_, _, state: &mut State| state.exit = true).unwrap();

    let Ok(conn) = smithay_client_toolkit::reexports::client::Connection::connect_to_env() else {
        eprintln!("tessera-ui: update screen: no Wayland display");
        std::process::exit(1);
    };
    let Ok((globals, queue)) = smithay_client_toolkit::reexports::client::globals::registry_queue_init(&conn) else {
        eprintln!("tessera-ui: update screen: the compositor's registry didn't answer");
        std::process::exit(1);
    };
    let qh = queue.handle();
    WaylandSource::new(conn.clone(), queue).insert(lh.clone()).unwrap();
    let (tx, rx) = calloop::channel::channel::<Msg>();
    lh.insert_source(rx, |ev, _, state: &mut State| {
        if let calloop::channel::Event::Msg(m) = ev {
            tessera_core::runloop::handle(state, m);
        }
    })
    .unwrap();

    let egl = tessera_core::egl::Egl::new(conn.backend().display_ptr() as *mut _).expect("EGL");
    slint::platform::set_platform(Box::new(tessera_core::wayland::Platform { tx: tx.clone() })).expect("platform");
    // The glyph's font from the screen's copy (the repository is being
    // rewritten meanwhile); the repository's when the copy has none
    let font = register_font(&dir.join("Phosphor-Fill.ttf")) || {
        tessera_core::runloop::register_fonts();
        true
    };
    let glass = tessera_core::services::hypr::Glass::spawn(tx.clone());
    let parts: Vec<Box<dyn Part>> = vec![Box::new(UpdateScreen::new(dir, font))];
    let shell = tessera_core::shell::Shell::new(tx.clone(), glass, tessera_core::surfaces::Surfaces::default());
    let mut state = State::new(&globals, qh, egl, lh.clone(), tx.clone(), shell, parts, started);
    state.each_part(|p, st| p.start(st));

    while !state.exit {
        let timeout = if state.wants_frame_soon() {
            Some(Duration::ZERO)
        } else if state.animating_unpaced() {
            Some(tessera_core::pacing::refresh())
        } else {
            slint::platform::duration_until_next_timer_update()
        };
        if let Err(e) = event_loop.dispatch(timeout, &mut state) {
            eprintln!("tessera-ui: update screen: event loop: {e}");
            break;
        }
        slint::platform::update_timers_and_animations();
        state.render_all();
        state.each_part(|p, st| p.after_frame(st));
        state.flush_glass();
    }
    state.each_part(|p, st| p.quit(st));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_runner_that_is_gone_is_seen() {
        let dir = std::env::temp_dir().join(format!("tessera-upd-pid-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let f = dir.join("pid");
        assert!(runner_alive(&f)); // (no pid file: an older runner)
        std::fs::write(&f, format!("{}\n", std::process::id())).unwrap();
        assert!(runner_alive(&f));
        std::fs::write(&f, "4000000000\n").unwrap();
        assert!(!runner_alive(&f));
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn args(a: &[&str]) -> Vec<String> {
        std::iter::once("tessera-ui").chain(a.iter().copied()).map(String::from).collect()
    }

    #[test]
    fn asked_for_with_its_folder() {
        assert!(wanted(&args(&["--update-screen", "/run/user/1000/tessera-update.ab12/ui"])));
        assert!(!wanted(&args(&["--surfaces", "osd"])));
        assert_eq!(ask(&args(&["--update-screen", "-p", "/r/tessera-update.x/ui"])), Ask::Show("/r/tessera-update.x/ui".into()));
        assert_eq!(ask(&args(&["--update-screen", "/r/tessera-update.x/ui"])), Ask::Show("/r/tessera-update.x/ui".into()));
        assert_eq!(ask(&args(&["--update-screen", "--probe"])), Ask::Probe);
        assert_eq!(ask(&args(&["--update-screen"])), Ask::Bad);
        assert_eq!(ask(&args(&["--update-screen", "-p"])), Ask::Bad);
    }

    #[test]
    fn the_status_line_as_update_run_writes_it() {
        let s0 = Status::default();
        let s = read_status("run\t42\tDownloading\t\n", &s0, "/home/ada").unwrap();
        assert_eq!((s.phase.as_str(), s.percent, s.step.as_str(), s.detail.as_str()), ("run", 42.0, "Downloading", ""));
        // (the percent never goes back, and stops at 100)
        let s2 = read_status("run\t10\tBuilding", &s, "/home/ada").unwrap();
        assert_eq!(s2.percent, 42.0);
        assert_eq!(read_status("done\t250\tUpdate installed\t", &s2, "").unwrap().percent, 100.0);
        assert_eq!(read_status("run\tabc\tX", &s0, "").unwrap().percent, 0.0);
        assert_eq!(read_status("run\t92.5%\tX", &s0, "").unwrap().percent, 92.5);
        // too few fields: left as it was
        assert_eq!(read_status("run\t5", &s, ""), None);
        assert_eq!(read_status("", &s, ""), None);
        let e = read_status("error\t100\tThe update didn't finish\tIt broke.\u{1f}/home/ada/.local/state/tessera/backup-1\n", &s, "/home/ada").unwrap();
        assert_eq!((e.phase.as_str(), e.detail.as_str(), e.backup.as_str()), ("error", "It broke.", "~/.local/state/tessera/backup-1"));
        // (no word from the updater: not said to be restored)
        assert!(!e.restored);
    }

    #[test]
    fn nothing_was_lost_only_when_the_updater_says_so() {
        let s0 = Status::default();
        let yes = read_status("error\t100\tThe update didn't finish\tNo network.\u{1f}/home/ada/b\u{1f}yes\n", &s0, "/home/ada").unwrap();
        assert!(yes.restored);
        assert_eq!(yes.backup, "~/b");
        let no = read_status("error\t100\tThe update didn't finish\tIt couldn't all be put back.\u{1f}/home/ada/b\u{1f}no", &s0, "/home/ada").unwrap();
        assert!(!no.restored);
        let none = read_status("error\t100\tThe update stopped unexpectedly\tSee the log.", &s0, "").unwrap();
        assert!(!none.restored && none.backup.is_empty());
    }

    #[test]
    fn the_bar_never_jumps_back_for_a_build() {
        // 45 % then a build: it starts at 45, not 2, and moves into the room ahead
        let b = bar_value(0.0, 45.0, None);
        assert_eq!(b, 45.0);
        let b = bar_value(b, 45.0, Some(0.02));
        assert!(b >= 45.0 && b < 46.0, "{b}");
        let b = bar_value(b, 45.0, Some(0.97));
        assert!(b > 70.0 && b < 72.0, "{b}");
        // (the build's fraction dips when its ETA comes: the bar holds)
        let held = bar_value(b, 45.0, Some(0.5));
        assert_eq!(held, b);
        // the build over, the next step at 60: held, not sent back
        assert_eq!(bar_value(b, 60.0, None), b);
        // and on to the next step past it
        assert_eq!(bar_value(b, 85.0, None), 85.0);
        assert_eq!(bar_value(85.0, 100.0, None), 100.0);
        assert!(bar_value(0.0, 99.0, Some(1.0)) <= 100.0);
    }

    #[test]
    fn copy_says_how_it_went() {
        assert_eq!(copy_word(None), "Copy");
        assert_eq!(copy_word(Some(true)), "Copied");
        assert_eq!(copy_word(Some(false)), "Couldn't copy");
        assert!(!copy_file(Path::new("/nonexistent/tessera-update-log")));
    }

    #[test]
    fn a_build_in_one_line() {
        use tessera_core::build_progress::View;
        let v = |title: &str, step: &str| View { title: title.into(), step: step.into(), active: true, ..Default::default() };
        assert_eq!(build_line(&v("Building the shell", "Compiling slint (212 of 431)")), "Building the shell — compiling slint (212 of 431)");
        assert_eq!(build_line(&v("Linking the shell", "Linking the shell (the longest step, a few minutes)")), "Linking the shell (the longest step, a few minutes)");
        assert_eq!(build_line(&v("Building the glass plugin", "")), "Building the glass plugin");
        // (a name in capitals stays as it is)
        assert_eq!(build_line(&v("Building the shell", "GTK headers")), "Building the shell — GTK headers");
    }

    #[test]
    fn up_at_least_five_seconds() {
        assert_eq!(finish_pause(Duration::from_millis(1000), false), Duration::from_millis(4000));
        assert_eq!(finish_pause(Duration::from_millis(4800), false), Duration::from_millis(600));
        assert_eq!(finish_pause(Duration::from_secs(90), false), Duration::from_millis(600));
        // (the restart into a staged update: seconds, not five)
        assert_eq!(finish_pause(Duration::from_millis(1000), true), Duration::from_millis(1000));
        assert_eq!(finish_pause(Duration::from_millis(2500), true), Duration::from_millis(600));
    }
}
