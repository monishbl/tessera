//! The authentication dialog (rust.surfaces: polkit), as
//! shell/modules/polkit/Polkit.qml: when an app needs admin rights, a modal
//! dialog over a scrim asks for your password, or for a finger first when
//! fprintd is in the PAM stack (then the password once that times out).
//! A wrong password shakes it and says so; Cancel or Esc refuses.
//!
//! ── Roles: which real protocol is taken when ──────────────────────────────
//!   The polkit agent on the SYSTEM bus (agent.rs: register with polkit's
//!     Authority for this session, polkit's own helper for the
//!     conversation): only when real: not `--demo` (nor TESSERA_UI_DEMO=1)
//!     and not a sandbox (TESSERA_SANDBOX ≠ 1), and only
//!     for the session's shell: `--standalone`, or started by the QML shell
//!     naming "polkit" in `--surfaces` (stdin its pipe: tessera-ui run by
//!     hand never registers). Polkit.qml
//!     then doesn't make its own agent (RustUi.drawing("polkit")).
//!   A test agent on the SESSION bus: only when not real and
//!     TESSERA_POLKIT_TEST=1, against a fake Authority there (src/bin/
//!     fake-polkit.rs) and a fake helper (TESSERA_POLKIT_HELPER, required:
//!     polkit's own helper is never run then).
//!   Otherwise no agent at all: the dialog shows only Polkit.qml's preview
//!     (`qs ipc call polkit preview | previewFinger`, forwarded as
//!     `{"to":"polkit","preview":true,"finger":…}`), with its fake action.
//!
//! ── Bluetooth pairing (btagent.rs) ───────────────────────────────────────
//!   The same dialog asks for a Bluetooth pairing: BlueZ's default agent
//!   (org.bluez.Agent1, KeyboardDisplay) is served with the real polkit
//!   agent only (the same roles: never in a sandbox, a demo or a test).
//!   A code to check (phones: Pair / Cancel), a code to type on the device
//!   (keyboards: shown until it's paired, Cancel stops the pairing), a PIN or
//!   passkey to type here (the field), or a device asking to pair. While one
//!   shows, it comes before a password request (BlueZ gives it 60 s).
//!   Only for a device you're pairing (services::bluez::pairing_with): any
//!   other's request is a notification with Pair and Ignore, and never
//!   takes the keyboard by itself (#774).
//!
//! Not like the QML: Material's hero shape changes without morphing; Glass's
//! fingerprint turns red on a miss but doesn't pulse or shake (FingerGlyph);
//! the real agent is untested here (its socket handshake follows polkit
//! 126+'s, read from libpolkit-agent-1's strings, not its source).

pub mod ui {
    slint::include_modules!();
}
tessera_core::theme_global!(ui);

// tessera-core's modules (shell, wayland, theme, services, util…) under the
// names they had when everything was one crate: `crate::shell::Part`
#[allow(unused_imports)]
use tessera_core::*;

pub mod agent;
pub mod btagent;

use tessera_core::services::hypr::Glass;
use tessera_core::shell::Part;
use tessera_core::surfaces::polar as shape;
use tessera_core::theme;
use tessera_core::wayland::{Spec, State, Surface};
use agent::{Line, Reply, Request, SessionLine};
use btagent::{Answer, BtReply, BtRequest, Field};
use slint::ComponentHandle;
use smithay_client_toolkit::shell::wlr_layer::{Anchor, KeyboardInteractivity, Layer};
use smithay_client_toolkit::shell::WaylandSurface;
use std::any::Any;
use std::rc::Rc;
use std::time::Duration;

const NAME: &str = "polkit";
const NS: &str = "tessera:polkit";
const PREVIEW: &str = "Authentication is required to install software";
/// (the preview's Details: a made-up request's action)
const PREVIEW_ACTION: &str = "org.freedesktop.packagekit.package-install";
/// Phosphor's lock (the password request's glyph)
const LOCK: &str = "\u{e2fe}";

enum M {
    Submit(String),
    Cancel,
    MissOver,
    Gone,
    /// the wait after a conversation that failed before asking is over (its conversation)
    Retry(u64),
    /// a pairing request's notification was answered (its id; "pair",
    /// "ignore", or "" closed / ran out)
    BtNotice(u64, String),
}

/// After a conversation that ended in failure with nothing typed
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Again {
    /// a new one at once (the reader's turn was over, a prompt went unanswered)
    Now,
    /// a new one after this many ms
    After(u64),
    /// no more by itself: PAM's reason stays, Cancel or Enter goes on
    Stop,
}

/// What follows a conversation that failed with nothing typed: one that
/// asked something, or lasted (a fingerprint's turn), starts again at once;
/// one that failed straight away without asking (a helper that can't
/// start, a PAM module refusing before the prompt) waits 1 s, then 3 s, then
/// stops, so it never loops (`quick_fails`: such failures in a row, this one counted)
pub fn after_untyped_fail(quick_fails: u32, prompted: bool, quick: bool) -> Again {
    if prompted || !quick {
        Again::Now
    } else {
        match quick_fails {
            0 | 1 => Again::After(1000),
            2 => Again::After(3000),
            _ => Again::Stop,
        }
    }
}

struct Win {
    output: String,
    surface: Rc<Surface>,
    ui: ui::PolkitDialog,
    a11y: Option<crate::a11y::A11y>,
    glass_sent: String,
}

/// A Bluetooth agent's request on the dialog
struct BtReq {
    id: u64,
    /// the device's object path
    path: String,
    name: String,
    kind: btagent::Kind,
    /// None: a code that is only shown
    reply: Option<BtReply>,
}

struct Req {
    message: String,
    cookie: String,
    user: String,
    /// the folded Details: (label, value) rows (details_rows)
    details: Vec<(String, String)>,
    /// polkit's request: its answer
    reply: Option<Reply>,
}

impl Req {
    /// Over: polkit hears the answer
    fn answer(&self, ok: bool) {
        if let Some(r) = &self.reply {
            r.send(ok);
        }
    }
}

/// What the dialog shows, from a request's conversation
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Ask {
    pub prompt: String,
    pub secret: bool,
    /// the helper waits for an answer (the field shows)
    pub required: bool,
    pub supplementary: String,
}

/// Whether what's typed shows as dots: always, but for a question whose
/// answer may be read. Before the helper has asked (as the dialog opens, and
/// after each wrong password) it isn't known yet, and what's typed ahead is a password
fn masked(ask: &Ask) -> bool {
    ask.secret || ask.prompt.is_empty()
}

/// The dialog's folded Details (audit #768): which program asks and what it
/// will run, so two requests with the same message can be told apart and a
/// surprising one spotted before the password is typed. pkexec names its
/// program, its command line and who it runs as; for any other request, the
/// program of the process polkit says asked (`program_of`: a pid's
/// program), then the action's id. Each value one line, at most 300 characters
pub fn details_rows(action: &str, details: &std::collections::HashMap<String, String>, program_of: impl Fn(u32) -> Option<String>) -> Vec<(String, String)> {
    let get = |k: &str| details.get(k).map(|v| v.trim().to_string()).filter(|v| !v.is_empty());
    let pid = |k: &str| get(k).and_then(|v| v.parse::<u32>().ok()).filter(|p| *p > 0);
    let program = get("program").or_else(|| pid("polkit.subject-pid").and_then(&program_of)).or_else(|| pid("polkit.caller-pid").and_then(&program_of));
    let mut rows = Vec::new();
    if let Some(p) = program {
        rows.push(("Program", p));
    }
    if let Some(c) = get("command_line") {
        rows.push(("Command", c));
    }
    if let Some(u) = get("user") {
        rows.push(("Runs as", u));
    }
    if !action.trim().is_empty() {
        rows.push(("Action", action.trim().to_string()));
    }
    rows.into_iter().map(|(k, v)| (k.to_string(), one_line(&v, 300))).collect()
}

/// A value on one line: control characters as spaces, cut at `max` characters
pub fn one_line(s: &str, max: usize) -> String {
    let s: String = s.chars().map(|c| if c.is_control() { ' ' } else { c }).collect();
    if s.chars().count() <= max {
        return s;
    }
    s.chars().take(max.saturating_sub(1)).collect::<String>() + "…"
}

/// A process's program: its executable, else its command's first word,
/// else its name (another user's process shows only that)
pub fn program_of(pid: u32) -> Option<String> {
    let exe = std::fs::read_link(format!("/proc/{pid}/exe")).ok().map(|p| p.to_string_lossy().trim_end_matches(" (deleted)").to_string());
    let first = || std::fs::read(format!("/proc/{pid}/cmdline")).ok().and_then(|b| b.split(|c| *c == 0).next().map(|a| String::from_utf8_lossy(a).into_owned()));
    let comm = || std::fs::read_to_string(format!("/proc/{pid}/comm")).ok().map(|s| s.trim().to_string());
    exe.filter(|s| !s.is_empty()).or_else(|| first().filter(|s| !s.is_empty())).or_else(|| comm().filter(|s| !s.is_empty()))
}

/// The message without its full stop, as Polkit.qml shows it
pub fn message_of(m: &str) -> String {
    m.strip_suffix('.').unwrap_or(m).to_string()
}

/// The prompt without its colon ("Password: " → "Password")
pub fn prompt_of(p: &str) -> String {
    let p = p.trim();
    let p = p.strip_suffix(':').unwrap_or(p).trim();
    if p.is_empty() { "Password".into() } else { p.to_string() }
}

/// A finger first: PAM asks for no text while the reader waits
pub fn finger_wait(ask: &Ask, waiting: bool) -> bool {
    let s = ask.supplementary.to_lowercase();
    !waiting && !ask.required && ["finger", "reader", "swipe"].iter().any(|w| s.contains(w))
}

/// `--surfaces` names it (not the default "everything")
pub fn explicitly_asked(args: &[String], name: &str) -> bool {
    let mut it = args.iter();
    while let Some(a) = it.next() {
        let list = if let Some(v) = a.strip_prefix("--surfaces=") { Some(v.to_string()) } else if a == "--surfaces" { it.next().cloned() } else { None };
        if list.is_some_and(|l| l.split(',').any(|s| s.trim() == name)) {
            return true;
        }
    }
    false
}

/// Started by the shell: stdin is its pipe
fn stdin_is_pipe() -> bool {
    unsafe {
        let mut s: libc::stat = std::mem::zeroed();
        libc::fstat(0, &mut s) == 0 && matches!(s.st_mode & libc::S_IFMT, libc::S_IFIFO | libc::S_IFSOCK)
    }
}

pub struct Polkit {
    win: Option<Win>,
    real: bool,
    queue: Vec<Req>,
    session: Option<agent::Session>,
    conv: u64,
    ask: Ask,
    preview: bool,
    preview_finger: bool,
    error: String,
    error_count: i32,
    waiting: bool,
    /// the answer was typed before PAM asked (a reader's turn first): the
    /// prompt that follows takes it, so the check goes on (audit #770)
    early: bool,
    finger_asked_at: i64,
    finger_missed: bool,
    miss: slint::Timer,
    gone: slint::Timer,
    /// the conversation asked something (a prompt), and when it began
    prompted: bool,
    started_at: i64,
    /// what PAM last said was wrong in it (an account locked, nologin…)
    pam_error: String,
    /// conversations in a row that failed at once without asking
    quick_fails: u32,
    retry: slint::Timer,
    /// the Bluetooth agent's requests (the first one shows, before `queue`'s)
    bt: Vec<BtReq>,
    /// requests nobody here started, waiting on their notification's
    /// Pair / Ignore (they never open the dialog by themselves; #774)
    bt_notices: Vec<BtReq>,
    bt_error: String,
    /// the request the field's text was typed for (0: a password's)
    bt_front: u64,
    /// the request whose Details show (its cookie): another folds them
    details_for: String,
}

impl Default for Polkit {
    fn default() -> Self {
        let real = !crate::env::demo_mode() && !crate::env::sandboxed();
        Self {
            win: None,
            real,
            queue: Vec::new(),
            session: None,
            conv: 0,
            ask: Ask::default(),
            preview: false,
            preview_finger: false,
            error: String::new(),
            error_count: 0,
            waiting: false,
            early: false,
            finger_asked_at: 0,
            finger_missed: false,
            miss: slint::Timer::default(),
            gone: slint::Timer::default(),
            prompted: false,
            started_at: 0,
            pam_error: String::new(),
            quick_fails: 0,
            retry: slint::Timer::default(),
            bt: Vec::new(),
            bt_notices: Vec::new(),
            bt_error: String::new(),
            bt_front: 0,
            details_for: String::new(),
        }
    }
}

impl Polkit {
    fn send(st: &State) -> impl Fn(Box<dyn Any + Send>) + Clone + Send + 'static {
        st.shell.sender(NAME)
    }

    fn shown(&self) -> bool {
        self.preview || !self.queue.is_empty() || !self.bt.is_empty()
    }

    fn fake_helper() -> Option<String> {
        crate::env::var("POLKIT_HELPER").filter(|h| !h.is_empty())
    }

    /// The window, on the focused screen (Hyprland's), else the first
    fn window(&mut self, st: &mut State) -> bool {
        if self.win.is_some() {
            return true;
        }
        // (Hyprland's focused screen as its event thread last read it: no request on the UI thread)
        let focused = st.shell.get::<crate::services::hypr::Snapshot>().map(|s| s.focused.clone()).filter(|f| !f.is_empty());
        let outputs = st.outputs_now();
        let Some((wl, name)) = outputs.iter().find(|(_, n)| Some(n) == focused.as_ref()).or(outputs.first()).cloned() else { return false };
        let surface = st.prepare_surface(Spec {
            layer: Layer::Overlay,
            namespace: NS,
            output: Some((&wl, &name)),
            anchor: Anchor::TOP | Anchor::BOTTOM | Anchor::LEFT | Anchor::RIGHT,
            size: (0, 0),
            exclusive: -1,
            keyboard: KeyboardInteractivity::Exclusive,
            margin_left: 0,
        });
        let ui = ui::PolkitDialog::new().expect("PolkitDialog");
        st.shell.apply_theme(&ui.global::<ui::Theme>());
        ui.global::<ui::Symbols>().on_of(|g| crate::icons::symbol(&g).into());
        ui.set_user(agent::user_of(unsafe { libc::getuid() }).into());
        let to = Self::send(st);
        {
            let to = to.clone();
            ui.on_submit(move |t| to(Box::new(M::Submit(t.to_string()))));
        }
        ui.on_cancel(move || to(Box::new(M::Cancel)));
        // (#760 #761 #763: the field's width, Caps Lock, the keyboard's button)
        ui.on_mask(|t| tessera_core::keystate::dots(&t).into());
        {
            let screen = name.clone();
            ui.on_osk(move || crate::shell::ask("panels.toggle", serde_json::json!(["keyboard", screen])));
        }
        Self::aids(st, &ui, &name);
        ui.show().expect("show polkit");
        let a11y = crate::a11y::A11y::new(&surface, st.tx.clone());
        self.win = Some(Win { output: name, surface, ui, a11y, glass_sent: String::new() });
        true
    }

    fn push(&mut self, st: &mut State) {
        let shown = self.shown();
        if shown {
            self.gone.stop();
            if !self.window(st) {
                return;
            }
        }
        let Some(w) = &self.win else { return };
        // (whose password the helper asks for: the request's own user, which
        // is root or another admin when you aren't one; the dialog named you
        // every time; audit #93)
        if let Some(r) = self.queue.first().filter(|_| !self.preview) {
            if !r.user.is_empty() {
                w.ui.set_user(r.user.clone().into());
            }
        }
        let fw = self.preview_finger || (!self.preview && finger_wait(&self.ask, self.waiting));
        let message = if self.preview { PREVIEW.to_string() } else { self.queue.first().map(|r| message_of(&r.message)).unwrap_or_default() };
        let hero = if fw { if self.finger_missed { "softBurst" } else { "clover8" } } else if !self.error.is_empty() { "softBurst" } else { "cookie9" };
        let ui = &w.ui;
        // (a Bluetooth pairing first; the field's text never carries over
        // between a pairing and a password)
        let front = self.bt.first().map_or(0, |b| b.id);
        let switched = front != self.bt_front;
        self.bt_front = front;
        if switched {
            ui.set_text("".into());
        }
        if let Some(b) = self.bt.first() {
            let t = btagent::texts(&b.kind, &b.name);
            ui.set_pair(true);
            ui.set_message(t.title.into());
            ui.set_detail(t.detail.into());
            ui.set_code(t.code.into());
            ui.set_prompt(t.prompt.into());
            ui.set_secret(false);
            ui.set_numeric(t.field == Field::Passkey);
            ui.set_field_shown(t.field != Field::None);
            ui.set_ok_label(t.ok.into());
            ui.set_ok_shown(!t.ok.is_empty());
            ui.set_ok_needs_text(t.field != Field::None);
            ui.set_error(self.bt_error.clone().into());
            ui.set_error_count(self.error_count);
            ui.set_waiting(false);
            ui.set_finger_wait(false);
            ui.set_finger_missed(false);
            ui.set_details(Default::default());
            ui.set_glyph(crate::icons::glyph_or("bluetooth", "lock").into());
            ui.set_hero(shape::outline("cookie9", "cookie9", 0.0, 0.0).into());
        } else {
            ui.set_pair(false);
            ui.set_detail("".into());
            ui.set_code("".into());
            ui.set_numeric(false);
            ui.set_field_shown(true);
            ui.set_ok_label("Allow".into());
            ui.set_ok_shown(true);
            ui.set_ok_needs_text(true);
            ui.set_glyph(LOCK.into());
            ui.set_message(message.into());
            // (the request's Details, folded each time another request comes to the front; #768)
            let (cookie, rows) = if self.preview {
                (String::new(), vec![("Action".to_string(), PREVIEW_ACTION.to_string())])
            } else {
                self.queue.first().map(|r| (r.cookie.clone(), r.details.clone())).unwrap_or_default()
            };
            if cookie != self.details_for {
                self.details_for = cookie;
                ui.set_details_open(false);
                // (never one request's password in the next one's field: with
                // two waiting, one more Enter allowed the second; 24 Dec)
                ui.set_text("".into());
            }
            let rows: Vec<ui::PkDetail> = rows.into_iter().map(|(k, v)| ui::PkDetail { label: k.into(), value: v.into() }).collect();
            ui.set_details(slint::ModelRc::new(slint::VecModel::from(rows)));
            ui.set_prompt(if self.preview { "Password".into() } else { prompt_of(&self.ask.prompt).into() });
            ui.set_secret(self.preview || masked(&self.ask));
            ui.set_error(self.error.clone().into());
            ui.set_error_count(self.error_count);
            ui.set_waiting(self.waiting);
            ui.set_finger_wait(fw);
            ui.set_finger_missed(self.finger_missed && fw);
            ui.set_hero(shape::outline(hero, hero, 0.0, 0.0).into());
        }
        if switched && shown && ui.get_shown() {
            ui.invoke_focus_field();
        }
        if shown && !ui.get_shown() {
            ui.set_text("".into());
            w.surface.layer.set_keyboard_interactivity(KeyboardInteractivity::Exclusive);
            w.surface.show(0, 0);
            ui.set_shown(true);
            ui.invoke_focus_field();
        } else if !shown && ui.get_shown() {
            ui.set_shown(false);
            ui.set_text("".into());
            w.surface.layer.set_keyboard_interactivity(KeyboardInteractivity::None);
            w.surface.layer.commit();
            let to = Self::send(st);
            self.gone.start(slint::TimerMode::SingleShot, Duration::from_millis(600), move || to(Box::new(M::Gone)));
        }
    }

    /// A conversation for the request in front
    fn start_session(&mut self, st: &State) {
        self.session = None;
        self.ask = Ask::default();
        self.retry.stop();
        self.prompted = false;
        self.early = false;
        self.pam_error.clear();
        self.started_at = crate::util::now_ms();
        let Some(r) = self.queue.first() else { return };
        self.conv += 1;
        // (a test runs only its fake helper; the real agent only polkit's)
        let fake = if self.real { None } else { Self::fake_helper() };
        if !self.real && fake.is_none() {
            return;
        }
        match agent::converse(self.conv, &r.user, &r.cookie, fake.as_deref(), Self::send(st)) {
            Ok(s) => self.session = Some(s),
            Err(e) => {
                eprintln!("tessera-ui: polkit: can't start the helper ({e})");
                self.error = "Couldn't ask for the password. Try again.".into();
            }
        }
    }

    /// The request in front is over (answered or cancelled)
    fn finish(&mut self, st: &mut State, ok: bool) {
        if let Some(mut s) = self.session.take() {
            s.stop();
        }
        self.retry.stop();
        self.quick_fails = 0;
        if !self.queue.is_empty() {
            let r = self.queue.remove(0);
            r.answer(ok);
        }
        self.error.clear();
        self.waiting = false;
        self.finger_missed = false;
        if !self.queue.is_empty() {
            self.start_session(st);
        }
        self.push(st);
    }

    // ── Bluetooth pairing ───────────────────────────────────────────────

    fn bt_request(&mut self, st: &mut State, r: BtRequest) {
        match r {
            BtRequest::Ask { id, path, name, kind, reply, ours } => {
                // (the same request again: a keyboard's digits typed so far)
                if let Some(b) = self.bt.iter_mut().chain(self.bt_notices.iter_mut()).find(|b| b.id == id) {
                    b.kind = kind;
                    b.name = name;
                } else if ours {
                    self.bt.push(BtReq { id, path, name, kind, reply });
                } else {
                    // (nobody here started it: a notification, never the
                    // dialog that takes the keyboard; #774)
                    self.bt_notice(st, id, &kind, &name);
                    self.bt_notices.push(BtReq { id, path, name, kind, reply });
                    return;
                }
                self.push(st);
            }
            BtRequest::Gone { id } => {
                if let Some(i) = self.bt_notices.iter().position(|b| b.id == id) {
                    if let Some(r) = self.bt_notices.remove(i).reply {
                        r.send(Answer::Cancelled);
                    }
                }
                if let Some(i) = self.bt.iter().position(|b| b.id == id) {
                    let b = self.bt.remove(i);
                    if let Some(r) = b.reply {
                        r.send(Answer::Cancelled);
                    }
                    if i == 0 {
                        self.bt_error.clear();
                    }
                    self.push(st);
                }
            }
            BtRequest::CancelAll => {
                for b in self.bt_notices.drain(..) {
                    if let Some(r) = b.reply {
                        r.send(Answer::Cancelled);
                    }
                }
                if !self.bt.is_empty() {
                    for b in self.bt.drain(..) {
                        if let Some(r) = b.reply {
                            r.send(Answer::Cancelled);
                        }
                    }
                    self.bt_error.clear();
                    self.push(st);
                }
            }
            BtRequest::Registered(Ok(())) => eprintln!("tessera-ui: bluetooth agent registered (the default, {})", btagent::CAPABILITY),
            BtRequest::Registered(Err(e)) => eprintln!("tessera-ui: bluetooth agent not registered yet ({e}): again when bluetoothd starts"),
        }
    }

    /// A pairing request nobody here started, as a notification with Pair
    /// and Ignore (notify-send waits for the answer, on a thread; it runs out
    /// with BlueZ's own wait). Without notify-send it's turned down
    fn bt_notice(&self, st: &State, id: u64, kind: &btagent::Kind, name: &str) {
        let n = btagent::notice(kind, name);
        let to = Self::send(st);
        let secs = btagent::TIMEOUT.as_secs().to_string();
        std::thread::spawn(move || {
            let out = std::process::Command::new("timeout")
                .args([secs.as_str(), "notify-send", "-a", "Bluetooth", "-i", "bluetooth", "-A", "pair=Pair", "-A", "ignore=Ignore", "--", n.title.as_str(), n.body.as_str()])
                .stdin(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .output();
            let choice = out.map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string()).unwrap_or_default();
            to(Box::new(M::BtNotice(id, choice)));
        });
    }

    /// The notification's answer: Pair answers it (or opens the dialog for
    /// a code), Ignore turns it down
    fn bt_noticed(&mut self, st: &mut State, id: u64, choice: &str) {
        let Some(i) = self.bt_notices.iter().position(|b| b.id == id) else { return };
        let b = self.bt_notices.remove(i);
        match btagent::notice_do(&b.kind, choice) {
            btagent::NoticeDo::Answer(a) => {
                if let Some(r) = b.reply {
                    r.send(a);
                }
            }
            btagent::NoticeDo::Dialog => {
                self.bt.push(b);
                self.push(st);
            }
            btagent::NoticeDo::StopPairing => {
                if let Some(r) = b.reply {
                    r.send(Answer::No);
                } else {
                    btagent::cancel_pairing(b.path);
                }
            }
        }
    }

    /// Pair (or Enter): the answer, when the field's content does
    fn bt_submit(&mut self, st: &mut State, text: &str) {
        let Some(b) = self.bt.first() else { return };
        match btagent::answer_for(&b.kind, text) {
            Ok(a) => {
                let b = self.bt.remove(0);
                if let Some(r) = b.reply {
                    r.send(a);
                }
                self.bt_error.clear();
            }
            // (a code that's only shown: nothing to answer)
            Err("") => return,
            Err(why) => {
                self.bt_error = why.to_string();
                self.error_count += 1;
            }
        }
        self.push(st);
    }

    /// Cancel (or Esc): turned down; a shown code's pairing is stopped
    fn bt_cancel(&mut self, st: &mut State) {
        if self.bt.is_empty() {
            return;
        }
        let b = self.bt.remove(0);
        match b.reply {
            Some(r) => {
                r.send(Answer::No);
            }
            None => btagent::cancel_pairing(b.path),
        }
        self.bt_error.clear();
        self.push(st);
    }

    fn cancel(&mut self, st: &mut State) {
        if !self.bt.is_empty() {
            return self.bt_cancel(st);
        }
        if self.preview {
            self.preview = false;
            self.preview_finger = false;
            self.error.clear();
            self.waiting = false;
            self.push(st);
            return;
        }
        self.finish(st, false);
    }

    fn submit(&mut self, st: &mut State, text: String) {
        if !self.bt.is_empty() {
            return self.bt_submit(st, &text);
        }
        if self.preview {
            self.error = "Incorrect password. Try again.".into();
            self.error_count += 1;
            self.push(st);
            return;
        }
        if self.queue.is_empty() || self.waiting {
            return;
        }
        // (stopped after failing again and again before asking: Enter tries once more)
        if self.session.is_none() && !self.retry.running() {
            self.quick_fails = 0;
            self.error.clear();
            self.start_session(st);
            self.push(st);
            return;
        }
        if text.is_empty() {
            return;
        }
        let Some(s) = &self.session else { return };
        // (at most PAM's own limit, 512 bytes)
        let mut text = text;
        if text.len() > 512 {
            let mut at = 512;
            while !text.is_char_boundary(at) {
                at -= 1;
            }
            text.truncate(at);
        }
        self.early = !self.ask.required;
        self.waiting = true;
        self.error.clear();
        s.respond(&text);
        self.ask.required = false;
        self.push(st);
    }

    fn line(&mut self, st: &mut State, id: u64, line: Line) {
        if self.session.as_ref().map(|s| s.id) != Some(id) {
            return;
        }
        let now = crate::util::now_ms();
        if let Line::Error(t) = &line {
            self.pam_error = t.clone();
        }
        match line {
            Line::Prompt { echo, text } => {
                self.prompted = true;
                self.ask.prompt = text;
                self.ask.secret = !echo;
                // (an answer typed during the reader's turn is already on its
                // way: this prompt takes it, still "Checking…", and a wrong
                // one says so below)
                if std::mem::take(&mut self.early) && self.waiting {
                    self.ask.required = false;
                } else {
                    self.ask.required = true;
                    self.waiting = false;
                }
            }
            Line::Info(t) | Line::Error(t) => {
                let l = t.to_lowercase();
                if ["fail", "no match", "not match"].iter().any(|w| l.contains(w)) {
                    if now - self.finger_asked_at >= 700 {
                        self.finger_missed = true;
                        let to = Self::send(st);
                        self.miss.start(slint::TimerMode::SingleShot, Duration::from_millis(1600), move || to(Box::new(M::MissOver)));
                    }
                } else if ["place", "swipe", "finger"].iter().any(|w| l.contains(w)) {
                    self.finger_asked_at = now;
                }
                self.ask.supplementary = t;
            }
            Line::Done(true) => return self.finish(st, true),
            Line::Done(false) => {
                // (only a typed password is "incorrect"; then PAM asks again: a new conversation)
                let typed = self.waiting;
                self.waiting = false;
                if typed {
                    self.quick_fails = 0;
                    self.error = "Incorrect password. Try again.".into();
                    // (emptied, as the lock and the login screen do)
                    if let Some(w) = &self.win {
                        w.ui.set_text("".into());
                    }
                    self.error_count += 1;
                    self.start_session(st);
                    return self.push(st);
                }
                // (nothing typed, over at once: PAM's own reason stays
                // readable, as the new conversation wipes what it said; a
                // reader's turn that ran out says nothing, as before)
                let quick = now - self.started_at < 2000 && !self.prompted;
                let said = std::mem::take(&mut self.pam_error);
                self.error = if quick { said } else { String::new() };
                if quick {
                    self.quick_fails += 1;
                } else {
                    self.quick_fails = 0;
                }
                match after_untyped_fail(self.quick_fails, self.prompted, quick) {
                    Again::Now => self.start_session(st),
                    Again::After(ms) => {
                        if let Some(mut s) = self.session.take() {
                            s.stop();
                        }
                        self.ask = Ask::default();
                        let (to, conv) = (Self::send(st), self.conv);
                        self.retry.start(slint::TimerMode::SingleShot, Duration::from_millis(ms), move || to(Box::new(M::Retry(conv))));
                    }
                    Again::Stop => {
                        eprintln!("tessera-ui: polkit: the password check fails before asking: stopped trying");
                        if let Some(mut s) = self.session.take() {
                            s.stop();
                        }
                        self.ask = Ask::default();
                        if self.error.is_empty() {
                            self.error = "Couldn't ask for the password. Press Enter to try again.".into();
                        }
                        self.error_count += 1;
                    }
                }
            }
        }
        self.push(st);
    }
}

impl Part for Polkit {
    fn name(&self) -> &'static str {
        NAME
    }

    fn start(&mut self, st: &mut State) {
        // (the real agent only for the session's shell: the standalone shell
        // (`--standalone`, the whole shell), or the one the QML shell started
        // naming it; tessera-ui run by hand draws every surface and mustn't
        // become the session's agent. 17 Nov: the standalone shell counted as
        // neither, so the session had no agent at all and everything that
        // needs an administrator's password said "Not allowed" without asking)
        let named = explicitly_asked(&std::env::args().collect::<Vec<_>>(), NAME) && stdin_is_pipe();
        // (the whole shell: `--standalone` made the host, not TESSERA_STANDALONE
        // alone, which a tessera-ui run by hand from the shell's terminal inherits)
        if self.real && !(tessera_core::host::whole_shell() || named) {
            self.real = false;
        }
        let test = !self.real && crate::env::var("POLKIT_TEST").as_deref() == Some("1") && Self::fake_helper().is_some();
        if self.real || test {
            agent::spawn(self.real, Self::send(st));
        }
        // (Bluetooth's pairing agent: the real shell's only, on the system
        // bus; never a test's, as sandboxes share the system bus)
        if self.real {
            btagent::serve(Self::send(st));
        }
        eprintln!(
            "tessera-ui: polkit: {}",
            if self.real { "the agent, on the system bus" } else if test { "a test agent, on the session bus, with a fake helper" } else { "no agent (previews only)" }
        );
    }

    fn message(&mut self, st: &mut State, msg: Box<dyn Any + Send>) {
        let msg = match msg.downcast::<Request>() {
            Ok(r) => {
                match *r {
                    Request::Begin { action, message, cookie, user, details, reply } => {
                        let first = self.queue.is_empty();
                        let details = details_rows(&action, &details, program_of);
                        self.queue.push(Req { message, cookie, user, details, reply: Some(reply) });
                        if first {
                            self.error.clear();
                            self.start_session(st);
                        }
                        self.push(st);
                    }
                    Request::Cancel { cookie } => {
                        if self.queue.first().is_some_and(|r| r.cookie == cookie) {
                            self.finish(st, false);
                        } else if let Some(i) = self.queue.iter().position(|r| r.cookie == cookie) {
                            self.queue.remove(i).answer(false);
                        }
                    }
                    // (and Settings → Health hears it: only the QML prompt told it,
                    // so with the Rust shell Health always said the password
                    // prompt wasn't registered; 19 Nov)
                    Request::Registered(Ok(())) => {
                        eprintln!("tessera-ui: polkit: agent registered");
                        crate::shell::ask("health.setPolkit", serde_json::json!(["yes"]));
                    }
                    Request::Registered(Err(e)) => {
                        eprintln!("tessera-ui: polkit: agent not registered ({e})");
                        crate::shell::ask("health.setPolkit", serde_json::json!(["no"]));
                    }
                }
                return;
            }
            Err(m) => m,
        };
        let msg = match msg.downcast::<BtRequest>() {
            Ok(r) => return self.bt_request(st, *r),
            Err(m) => m,
        };
        let msg = match msg.downcast::<SessionLine>() {
            Ok(l) => return self.line(st, l.0, l.1),
            Err(m) => m,
        };
        let msg = match msg.downcast::<serde_json::Value>() {
            Ok(v) => {
                if v["preview"].as_bool() == Some(true) {
                    self.preview = true;
                    self.preview_finger = v["finger"].as_bool().unwrap_or(false);
                    self.error.clear();
                    self.push(st);
                }
                return;
            }
            Err(m) => m,
        };
        let Ok(m) = msg.downcast::<M>() else { return };
        match *m {
            M::Submit(t) => self.submit(st, t),
            M::Cancel => self.cancel(st),
            M::MissOver => {
                self.finger_missed = false;
                self.push(st);
            }
            M::BtNotice(id, choice) => self.bt_noticed(st, id, &choice),
            M::Retry(conv) => {
                if conv == self.conv && self.session.is_none() && !self.queue.is_empty() {
                    self.start_session(st);
                    self.push(st);
                }
            }
            M::Gone => {
                if !self.shown() {
                    if let Some(w) = self.win.take() {
                        Glass::clear_now(&w.output, NS);
                        w.surface.hide(); // (unmapped now: dropping the window alone leaves it on screen)
                        st.drop_surface(&w.surface);
                    }
                }
            }
        }
    }

    fn config_changed(&mut self, st: &mut State, look: bool) {
        if look {
            if let Some(w) = &self.win {
                st.shell.apply_theme(&w.ui.global::<ui::Theme>());
            }
        }
    }

    fn keys_changed(&mut self, st: &mut State) {
        self.aids_now(st);
    }

    fn data(&mut self, st: &mut State, what: std::any::TypeId) {
        // (the on-screen keyboard came up or went: Panels' state)
        if what == std::any::TypeId::of::<crate::services::bridge::ShellState>() {
            self.aids_now(st);
        }
    }

    /// (the only screen went and came back with a request waiting)
    fn output_added(&mut self, st: &mut State, _output: &smithay_client_toolkit::reexports::client::protocol::wl_output::WlOutput, _name: &str) {
        if self.win.is_none() && self.shown() {
            self.push(st);
        }
    }

    fn output_removed(&mut self, st: &mut State, name: &str) {
        if self.win.as_ref().is_some_and(|w| w.output == name) {
            let w = self.win.take().unwrap();
            w.surface.hide();
            st.drop_surface(&w.surface);
            if self.shown() {
                self.push(st);
            }
        }
    }

    /// Hyprland closed the window (its screen went; this comes before
    /// output_removed): made again while a request waits, or it waited
    /// unseen until its app gave up (24 Dec). At most once for a window that
    /// reached the screen: one closed before that isn't tried again here,
    /// output_added does it
    fn surface_closed(&mut self, st: &mut State, s: &Rc<Surface>) {
        if self.win.as_ref().is_some_and(|w| Rc::ptr_eq(&w.surface, s)) {
            let w = self.win.take().unwrap();
            let was_up = w.surface.mapped.get();
            st.drop_surface(&w.surface);
            if was_up && self.shown() {
                self.push(st);
            }
        }
    }

    fn after_frame(&mut self, st: &mut State) {
        let kbd = st.keyboard_surface();
        let Some(w) = &mut self.win else { return };
        let f = kbd.as_ref().is_some_and(|k| Rc::ptr_eq(k, &w.surface));
        if let Some(a) = w.a11y.as_mut() {
            a.update(false, f);
        }
        if !w.surface.mapped.get() || !st.shell.plugin || st.shell.look.material {
            return;
        }
        let ui = &w.ui;
        let s = ui.get_body_scale();
        let (bw, bh) = (ui.get_body_w(), ui.get_body_h());
        let x = ui.get_body_x() + bw * (1.0 - s) / 2.0;
        let y = ui.get_body_y() + bh * (1.0 - s) / 2.0;
        let o = ui.get_body_opacity();
        let shape = theme::glass_shape(&st.shell.look, x, y, bw * s, bh * s, 28.0 * s, o, 1.0);
        let key = tessera_core::theme::glass_key(&shape);
        if key != w.glass_sent {
            st.shell.glass.set(&w.output, NS, if o > 0.002 { std::slice::from_ref(&shape) } else { &[] });
            w.glass_sent = key;
        }
    }

    fn a11y(&mut self) -> Vec<&mut crate::a11y::A11y> {
        self.win.as_mut().and_then(|w| w.a11y.as_mut()).into_iter().collect()
    }

    fn quit(&mut self, _: &mut State) {
        // (requests still open are refused: polkit asks the next agent)
        for r in self.queue.drain(..) {
            r.answer(false);
        }
        for b in self.bt.drain(..).chain(self.bt_notices.drain(..)) {
            if let Some(r) = b.reply {
                r.send(Answer::Cancelled);
            }
        }
        if let Some(w) = &self.win {
            Glass::clear_now(&w.output, NS);
        }
    }
}

impl Polkit {
    /// What sits with the field (#761, #763): Caps Lock and the layout
    /// (tessera_core::keystate), the on-screen keyboard's button
    /// (Settings → Accessibility), whether the keyboard is up on this screen
    /// (Panels, by the shell's state) and how much of it the keyboard takes
    fn aids(st: &State, ui: &ui::PolkitDialog, output: &str) {
        let k = tessera_core::keystate::now();
        ui.set_caps(k.caps);
        ui.set_layout(k.layout().into());
        ui.set_osk_button(tessera_core::settings::OskButton::from_cfg(&st.shell.cfg).shown(tessera_core::touch::has_touch()));
        let (open, screen) = st.shell.get::<crate::services::bridge::ShellState>().map(|s| s.keyboard()).unwrap_or_default();
        ui.set_osk_up(open == "keyboard" && (screen.is_empty() || screen == output));
        let size = crate::surfaces::kit::screen_named(st, output).unwrap_or((1920.0, 1080.0));
        ui.set_osk_covers(crate::surfaces::kit::osk_covers(size.0));
    }

    fn aids_now(&self, st: &State) {
        if let Some(w) = &self.win {
            Self::aids(st, &w.ui, &w.output);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn texts_as_the_qml_shows_them() {
        assert_eq!(message_of("Authentication is required to install software."), "Authentication is required to install software");
        assert_eq!(prompt_of("Password: "), "Password");
        assert_eq!(prompt_of("  "), "Password");
        assert_eq!(prompt_of("PIN:"), "PIN");
    }

    #[test]
    fn typed_ahead_of_the_question_is_hidden() {
        assert!(masked(&Ask::default()));
        assert!(masked(&Ask { prompt: "Password: ".into(), secret: true, ..Default::default() }));
        assert!(!masked(&Ask { prompt: "User name: ".into(), secret: false, ..Default::default() }));
    }

    #[test]
    fn details_say_who_asks_and_what_runs() {
        use std::collections::HashMap;
        let d = |v: &[(&str, &str)]| v.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect::<HashMap<_, _>>();
        let none = |_: u32| None;
        // pkexec: its program, the command line, who it runs as, then the action
        let pk = d(&[("program", "/usr/bin/rm"), ("command_line", "/usr/bin/rm -rf /srv/old"), ("user", "root"), ("polkit.caller-pid", "4242")]);
        let rows = details_rows("org.freedesktop.policykit.exec", &pk, |_| Some("/usr/bin/bash".into()));
        let labels: Vec<&str> = rows.iter().map(|(k, _)| k.as_str()).collect();
        assert_eq!(labels, ["Program", "Command", "Runs as", "Action"]);
        assert_eq!(rows[0].1, "/usr/bin/rm", "pkexec's own program, not the caller's");
        assert_eq!(rows[1].1, "/usr/bin/rm -rf /srv/old");
        // others: the asking process's program (the subject's first, then the caller's)
        let other = d(&[("polkit.subject-pid", "77"), ("polkit.caller-pid", "88")]);
        let rows = details_rows("org.freedesktop.NetworkManager.settings.modify.system", &other, |p| (p == 77).then(|| "/usr/bin/nm-connection-editor".into()));
        assert_eq!(rows[0], ("Program".into(), "/usr/bin/nm-connection-editor".into()));
        let rows = details_rows("a.b", &other, |p| (p == 88).then(|| "/usr/bin/caller".into()));
        assert_eq!(rows[0].1, "/usr/bin/caller");
        // nothing known: only the action; nothing at all: no rows
        assert_eq!(details_rows("a.b", &d(&[("polkit.caller-pid", "x")]), none), vec![("Action".into(), "a.b".into())]);
        assert!(details_rows("", &HashMap::new(), none).is_empty());
        // one line each, cut when long
        let cmd = format!("echo {}\nrm -rf /", "a".repeat(400));
        let long = d(&[("command_line", cmd.as_str())]);
        let rows = details_rows("", &long, none);
        assert!(!rows[0].1.contains('\n') && rows[0].1.chars().count() == 300 && rows[0].1.ends_with('…'));
        // (this process's own program reads back)
        assert!(program_of(std::process::id()).is_some_and(|p| !p.is_empty()));
        assert_eq!(program_of(0), None);
    }

    #[test]
    fn a_finger_first() {
        let a = Ask { supplementary: "Place your finger on the fingerprint reader".into(), ..Default::default() };
        assert!(finger_wait(&a, false));
        // (not while a typed password is checked, nor once the field is asked for)
        assert!(!finger_wait(&a, true));
        assert!(!finger_wait(&Ask { required: true, ..a.clone() }, false));
        assert!(!finger_wait(&Ask::default(), false));
    }

    #[test]
    fn failures_before_any_question_back_off_then_stop() {
        // a helper that dies at once, again and again: 1 s, 3 s, then no more
        assert_eq!(after_untyped_fail(1, false, true), Again::After(1000));
        assert_eq!(after_untyped_fail(2, false, true), Again::After(3000));
        assert_eq!(after_untyped_fail(3, false, true), Again::Stop);
        assert_eq!(after_untyped_fail(9, false, true), Again::Stop);
        // one that asked, or lasted (the reader's turn): again at once
        assert_eq!(after_untyped_fail(5, true, false), Again::Now);
        assert_eq!(after_untyped_fail(0, false, false), Again::Now);
    }

    #[test]
    fn only_when_named() {
        let a = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert!(explicitly_asked(&a(&["ui", "--surfaces", "lock,polkit"]), "polkit"));
        assert!(explicitly_asked(&a(&["ui", "--surfaces=polkit"]), "polkit"));
        assert!(!explicitly_asked(&a(&["ui"]), "polkit"));
        assert!(!explicitly_asked(&a(&["ui", "--surfaces", "lock"]), "polkit"));
    }

    #[test]
    fn never_real_in_a_test() {
        // (the test binary is neither --demo nor told it's a sandbox; what
        // makes it real is only those two, never the environment's buses)
        let p = Polkit::default();
        assert_eq!(p.real, !crate::env::demo_mode() && !crate::env::sandboxed());
    }
}
