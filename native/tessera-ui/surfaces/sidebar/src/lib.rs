//! The sidebar (rust.surfaces: sidebar): the AI chat, its past chats, the
//! model menu, circle to search's results, Translate and the Anime tab
//! (booru.rs, with sidebar.booru), on the left of the
//! screen it's asked on. Compare shell/modules/sidebar/ (Sidebar.qml and
//! everything it holds) and shell/services/Ai.qml; the chat itself is the AI
//! service (src/services/ai/), the Markdown markdown.rs.
//!
//! How it opens: the QML shell keeps which panel is open (Panels.qml) and,
//! while this process draws the sidebar, tells it on stdin
//! (services/RustUi.qml; src/shell.rs): `open` (on a screen), `close`, `tab`
//! (Panels.sidebarTab, sent before it opens), `attach` (a screenshot or a
//! circled picture for the chat, from ScreenTools) and `continue`
//! (Spotlight's "Continue in chat"). When it closes by itself (Escape, a
//! click outside) it says `closed`, so the shell's Panels agrees; it asks the
//! shell (`shell::ask`) for `sidebar.tab` when its tab changes,
//! `ai.reloadHistory` when it wrote the chat history, `screen.ask` for its
//! screenshot menu, `panels.openSettings` and `launch.openLink`.
//!
//! One full-screen layer surface (Sidebar.qml's window) on the screen it
//! opens on: clicks above the menu bar's 30 px pass through (its input
//! region), anywhere else outside the panel closes it. Glass: the panel on
//! the plugin's glass (radius 26), Theme.panel the tint over it; Material: a
//! solid surface container with a shadow.
//!
//! Not as the QML yet: messages' prose isn't selectable (Slint's StyledText
//! can't select; user bubbles and code can), tables size their columns
//! from their text's length (no text measuring), headings are bold (700,
//! not 600), Material
//! Symbols draw at their default weight and fill (no variable axes). Files
//! dropped on the chat come through core's data device (Part::drag).

pub mod ui {
    slint::include_modules!();
}
tessera_core::theme_global!(ui);

// tessera-core's modules (shell, wayland, theme, services, util…) under the
// names they had when everything was one crate: `crate::shell::Part`
#[allow(unused_imports)]
use tessera_core::*;

pub mod booru;
pub mod markdown;
pub mod settings;

use tessera_core::services::ai::chats::{self, ListRow};
use tessera_core::services::ai::keys::Keys;
use tessera_core::services::ai::{self, Chat, Event, Picture, Submitted};
use tessera_core::services::hypr::Glass;
use tessera_core::shell::{self, Command as ShellCommand, Part};
use tessera_core::theme;
use tessera_core::wayland::{Spec, State, Surface};
use tessera_core::Msg;
use serde_json::{json, Value};
use slint::{ComponentHandle, Model, ModelRc, SharedString, StyledText, VecModel};
use smithay_client_toolkit::reexports::client::protocol::wl_output::WlOutput;
use smithay_client_toolkit::shell::wlr_layer::{Anchor, KeyboardInteractivity, Layer};
use std::any::{Any, TypeId};
use std::collections::HashMap;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::rc::Rc;
use std::time::Duration;

pub const NS: &str = "tessera:sidebar";
const NAME: &str = "sidebar";

/// Its own messages (Msg::Part("sidebar", …)): from its callbacks and threads
enum M {
    Ai(Event),
    Minute,
    Close,
    Closed,
    Tab(i32),
    Send(String),
    Stop,
    NewChat,
    ShowHistory(bool),
    PickModel(String),
    ManageModels,
    SaveKey(String),
    AddPictures,
    /// the screenshot menu: "screen", "ask" (an area) or "circle"
    Run(&'static str),
    RemovePicture(i32),
    Copy(String),
    Link(String),
    SearchWeb(String),
    LensDone(String, Value),
    SwitchVision,
    PasteRequested,
    /// pictures made send-ready (ai-image.sh): them, the names it refused,
    /// and whether a paste found no picture (paste the text then)
    Pictures(Vec<Picture>, Vec<String>, bool),
    OpenChat(String),
    Query(String),
    SearchNow(u64),
    Searched(String, Vec<String>),
    Delete(String),
    Rename(String, String),
    Pin(String, bool),
    Move(i32),
    OpenFirst,
    Undo,
    UndoOver,
    NoticeOver,
    Forget,
    /// a screenshot from the shell, read and encoded on a thread
    Attached(Picture),
    TrEdited(String),
    TrSource(String),
    TrTarget(String),
    TrSwap,
    TrCopy,
    /// Read aloud / Stop: an answer's (its row), the translation (host tts.rs)
    Read(i32, String),
    TrRead,
    TrNow(u64),
    Translated(u64, Result<String, String>),
    BooruPick(i32),
    BooruSearch(String),
    BooruExplicit,
    BooruMore,
    BooruOpen(String),
    BooruPage(u64, Result<Vec<booru::Post>, String>),
    BooruPreview(u64, usize, slint::SharedPixelBuffer<slint::Rgba8Pixel>),
    /// a chat's or the composer's picture, decoded off the UI thread
    Picture(String, Option<slint::SharedPixelBuffer<slint::Rgba8Pixel>>),
    /// what Ollama has pulled here (None: it isn't running), for the model menu
    Pulled(Option<Vec<String>>),
    /// the ask bar answered: "send" | "no" | "never"
    AskAnswer(String),
}

/// The Anime tab's search (Booru.qml's state)
#[derive(Default)]
struct Anime {
    /// sidebar.booru, .booruProvider, .booruNsfw
    enabled: bool,
    provider: String,
    nsfw: bool,
    /// on screen since it was last chosen (Booru.qml's Loader: a fresh
    /// search each time the tab is entered)
    active: bool,
    tags: String,
    page: u32,
    loading: bool,
    error: String,
    exhausted: bool,
    gen: u64,
    /// `gen` for the preview threads: a replaced search's stop fetching
    live: std::sync::Arc<std::sync::atomic::AtomicU64>,
    cells: Rc<VecModel<ui::BooruCell>>,
}

/// "Search the web" for a circled picture: how it's going
#[derive(Clone, Default)]
struct Lens {
    busy: bool,
    ok: bool,
    note: String,
}

#[derive(Default)]
struct Tr {
    source: String,
    /// sidebar.translateTarget, as config.json has it
    target: String,
    input: String,
    result: String,
    error: String,
    gen: u64,
    /// a translation on its way (the pane says so, not the old answer)
    busy: bool,
}

struct Win {
    output: String,
    surface: Rc<Surface>,
    ui: ui::Sidebar,
    a11y: Option<crate::a11y::A11y>,
    rows: Rc<VecModel<ui::ChatRow>>,
    glass_sent: String,
    /// the tabs, the attached pictures, the models, the past chats: in place (rows.rs)
    tabs: tessera_core::rows::Rows<SharedString>,
    pictures: tessera_core::rows::Rows<slint::Image>,
    models: tessera_core::rows::Rows<ui::ModelItem>,
    chats: tessera_core::rows::Rows<ui::ChatEntry>,
}

pub struct Sidebar {
    win: Option<Win>,
    chat: Chat,
    shown: bool,
    tab: i32,
    history_open: bool,
    query: String,
    found: Vec<String>,
    searched_for: String,
    search_gen: u64,
    searching: bool,
    lens: HashMap<String, Lens>,
    images: HashMap<String, Option<slint::Image>>,
    /// pictures being decoded (on a thread: a 1568 px JPEG froze the panel)
    loading: std::collections::HashSet<String>,
    /// for those threads (set when the window is made)
    tx: Option<smithay_client_toolkit::reexports::calloop::channel::Sender<Msg>>,
    /// the streaming answer's blocks, changed in place: only the block that
    /// grew changes (a new model every 50 ms made every block again)
    stream: tessera_core::rows::Rows<ui::MdBlock>,
    /// and the Markdown blocks they were made from (not parsed or styled again)
    stream_memo: MdMemo,
    tr: Tr,
    anime: Anime,
    undo_timer: slint::Timer,
    notice_timer: slint::Timer,
    forget_timer: slint::Timer,
    /// past chats' times ("3 min ago") stay right while it's open (a minute's tick)
    minute: slint::Timer,
    search_timer: slint::Timer,
    tr_timer: slint::Timer,
    picking: bool,
    /// a drag over it carries files (its Enter said text/uri-list)
    drag_files: bool,
    /// the assistant's "Ask in sidebar": words for the chat's box once it's open (not sent)
    draft: Option<String>,
    /// what was typed and not sent, while its window is made again on another screen
    unsent: String,
}

impl Default for Sidebar {
    fn default() -> Self {
        Sidebar {
            win: None,
            chat: Chat::new(Some(chats::Store::new(chats::Store::default_dir()))),
            shown: false,
            tab: 0,
            history_open: false,
            query: String::new(),
            found: Vec::new(),
            searched_for: String::new(),
            search_gen: 0,
            searching: false,
            lens: HashMap::new(),
            images: HashMap::new(),
            loading: Default::default(),
            tx: None,
            stream: Default::default(),
            stream_memo: MdMemo::default(),
            tr: Tr { source: "auto".into(), ..Default::default() },
            anime: Anime::default(),
            undo_timer: Default::default(),
            notice_timer: Default::default(),
            forget_timer: Default::default(),
            minute: Default::default(),
            search_timer: Default::default(),
            tr_timer: Default::default(),
            picking: false,
            drag_files: false,
            draft: None,
            unsent: String::new(),
        }
    }
}

/// The checkout the shell runs from (its scripts)
fn shell_root() -> PathBuf {
    // ($TESSERA_ROOT, else the checkout the shell was started from: env::root, 17 Nov)
    crate::env::root()
}
fn script(name: &str) -> String {
    shell_root().join("shell/assets/scripts").join(name).to_string_lossy().into_owned()
}

/// Run something off the UI thread, its output ignored
fn spawn_quiet(cmd: Vec<String>) {
    std::thread::spawn(move || {
        let _ = Command::new(&cmd[0]).args(&cmd[1..]).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).status();
    });
}

/// Settings → AI (the shell's Settings window)
/// The tour's hello, on its sidebar task (an extra; "" otherwise)
pub fn tour_hello(tour: &Value) -> String {
    if tour["stage"].as_str() != Some("task") || tour["task"].as_str() != Some("sidebar") {
        return String::new();
    }
    match tour["name"].as_str().filter(|n| !n.is_empty()) {
        Some(n) => format!("Hi {n}! This is your sidebar: chats with the assistant, translation and more."),
        None => "Hi! This is your sidebar: chats with the assistant, translation and more.".to_string(),
    }
}

fn open_ai_settings() {
    shell::ask("panels.openSettings", json!(["ai", "Your models"]));
}

/// A web or mail link in the person's browser (Launch.openLink: nothing else opens)
fn open_link(url: &str) {
    if markdown::safe_url(url).is_some() {
        shell::ask("launch.openLink", json!([url.trim()]));
    }
}

/// `cmd` with `input` on its standard input (not an argument: one is cut at
/// 128 KiB, and every local user reads arguments in /proc), its output
fn run_with_input(cmd: &[&str], input: &str) -> std::io::Result<std::process::Output> {
    use std::io::Write;
    let mut child = Command::new(cmd[0]).args(&cmd[1..]).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn()?;
    if let Some(mut i) = child.stdin.take() {
        let _ = i.write_all(input.as_bytes());
    }
    child.wait_with_output()
}

/// The chat row read aloud now, from host tts.rs's key ("sidebar:3"); -1 none
fn speaking_row(key: &str) -> i32 {
    key.strip_prefix("sidebar:").and_then(|n| n.parse().ok()).unwrap_or(-1)
}

fn copy_text(text: &str) {
    let text = text.to_string();
    std::thread::spawn(move || {
        let _ = run_with_input(&["wl-copy"], &text);
    });
}

/// base64 (standard, padded): pictures for the request
pub fn base64(data: &[u8]) -> String {
    const A: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for c in data.chunks(3) {
        let n = (c[0] as u32) << 16 | (*c.get(1).unwrap_or(&0) as u32) << 8 | *c.get(2).unwrap_or(&0) as u32;
        out.push(A[(n >> 18) as usize & 63] as char);
        out.push(A[(n >> 12) as usize & 63] as char);
        out.push(if c.len() > 1 { A[(n >> 6) as usize & 63] as char } else { '=' });
        out.push(if c.len() > 2 { A[n as usize & 63] as char } else { '=' });
    }
    out
}

fn styled(markup: &str) -> StyledText {
    StyledText::from_markdown(markup).unwrap_or_else(|_| StyledText::from_plain_text(markup))
}

/// Markdown blocks as Slint's
fn md_blocks(text: &str) -> ModelRc<ui::MdBlock> {
    tessera_core::rows::shared(md_blocks_memo(text, &mut MdMemo::default()))
}

/// What a streaming answer's last chunk left: its blocks, the Markdown they
/// were made from, and its settled head (markdown::settled), which is not
/// read again
#[derive(Default)]
struct MdMemo {
    made: Vec<(markdown::Block, f32, ui::MdBlock)>,
    /// the text up to the settled cut
    head: String,
    /// how many of `made` came from `head` (they don't change any more)
    fixed: usize,
}

/// Markdown blocks as Slint's, reusing those made last time (`memo`): the
/// answer's settled head isn't parsed again (a long reply was re-read from
/// the start for every chunk), and blocks that read the same aren't styled
/// again, so a streaming answer works only on what grew
fn md_blocks_memo(text: &str, memo: &mut MdMemo) -> Vec<ui::MdBlock> {
    if !text.starts_with(memo.head.as_str()) {
        // (another text: from the start)
        *memo = MdMemo::default();
    }
    let from = memo.head.len();
    let cut = markdown::settled(text, from);
    let mut parsed = markdown::blocks(&text[from..cut]);
    let settled = parsed.len();
    parsed.extend(markdown::blocks(&text[cut..]));
    memo.head.push_str(&text[from..cut]);
    let fixed = memo.fixed;
    let mut next: Vec<(markdown::Block, f32, ui::MdBlock)> = Vec::with_capacity(parsed.len());
    for (j, b) in parsed.into_iter().enumerate() {
        let i = fixed + j;
        let prev = if j > 0 { next.last().map(|e| &e.0) } else { i.checked_sub(1).and_then(|p| memo.made.get(p)).map(|e| &e.0) };
        let above = markdown::gap(prev, &b);
        let made = match memo.made.get(i) {
            Some((ob, oa, m)) if *ob == b && *oa == above => m.clone(),
            _ => md_block(b.clone(), above),
        };
        next.push((b, above, made));
    }
    memo.made.truncate(fixed);
    memo.made.extend(next);
    memo.fixed = fixed + settled;
    memo.made.iter().map(|(_, _, m)| m.clone()).collect()
}

/// One Markdown block as Slint's
fn md_block(b: markdown::Block, above: f32) -> ui::MdBlock {
    ui::MdBlock {
        above,
        kind: match b.kind {
            markdown::Kind::Paragraph => 0,
            markdown::Kind::Heading => 1,
            markdown::Kind::List => 2,
            markdown::Kind::Quote => 3,
            markdown::Kind::Code => 4,
            markdown::Kind::Table => 5,
            markdown::Kind::Rule => 6,
        },
        widths: tessera_core::rows::shared(if b.kind == markdown::Kind::Table { markdown::column_widths(&b.rows, 396.0) } else { Vec::new() }),
        // (a table's columns: 0 left, 1 centred, 2 right, from its :--: row)
        align: tessera_core::rows::shared(b.align.iter().map(|a| *a as i32).collect::<Vec<_>>()),
        level: b.level as i32,
        size: markdown::HEAD[b.level.min(6)],
        // (no "****" for an empty heading or header cell: CommonMark reads it as text)
        text: if b.kind == markdown::Kind::Heading && !b.text.trim().is_empty() { styled(&format!("**{}**", b.text)) } else { styled(&b.text) },
        code: b.code.into(),
        lang: b.lang.into(),
        open: b.open,
        items: tessera_core::rows::shared(b.items.iter().map(|i| ui::MdItem { depth: i.depth as i32, marker: i.marker.as_str().into(), text: styled(&i.text) }).collect::<Vec<_>>()),
        rows: tessera_core::rows::shared(
            b.rows.iter().map(|(head, cells)| ui::MdRow { head: *head, cells: tessera_core::rows::shared(cells.iter().map(|c| styled(&if *head && !c.trim().is_empty() { format!("**{c}**") } else { c.clone() })).collect::<Vec<_>>()) }).collect::<Vec<_>>(),
        ),
    }
}

/// A picture for the chat (shown at most 200 px wide: decoded to 400 a side)
fn picture_px(path: &str) -> Option<slint::SharedPixelBuffer<slint::Rgba8Pixel>> {
    let img = image::ImageReader::open(path).ok()?.with_guessed_format().ok()?.decode().ok()?;
    let img = if img.width() > 400 || img.height() > 400 { img.thumbnail(400, 400) } else { img };
    let rgba = img.to_rgba8();
    Some(slint::SharedPixelBuffer::clone_from_slice(rgba.as_raw(), rgba.width(), rgba.height()))
}

/// The pictures worth keeping decoded: the open chat's and the composer's
fn keep_pictures<V>(images: &mut HashMap<String, V>, wanted: &[String]) {
    images.retain(|k, _| wanted.iter().any(|w| w == k));
}

impl Sidebar {
    fn sender(st: &State) -> impl Fn(M) + Clone + 'static {
        let to = st.shell.sender(NAME);
        move |m: M| to(Box::new(m))
    }
    fn thread_sender(st: &State) -> impl Fn(M) + Clone + Send + 'static {
        let tx = st.tx.clone();
        move |m: M| {
            let _ = tx.send(Msg::Part(NAME, Box::new(m)));
        }
    }

    /// A picture once decoded (on a thread; none until it's there)
    fn image(&mut self, path: &str) -> Option<slint::Image> {
        if let Some(i) = self.images.get(path) {
            return i.clone();
        }
        if let Some(tx) = self.tx.clone() {
            if self.loading.insert(path.to_string()) {
                let p = path.to_string();
                std::thread::spawn(move || {
                    let px = picture_px(&p);
                    let _ = tx.send(Msg::Part(NAME, Box::new(M::Picture(p, px))));
                });
            }
        }
        None
    }

    /// The paths of the pictures shown now (the open chat's, the composer's)
    fn pictures_shown(&self) -> Vec<String> {
        let mut v: Vec<String> = self.chat.rows.iter().filter(|r| r.role == "user" && !r.image.is_empty()).flat_map(|r| r.image.split('\n').map(String::from).collect::<Vec<_>>()).collect();
        v.extend(self.chat.attachments.iter().map(|a| a.path.clone()));
        v
    }

    /// `blocks`: the answer's Markdown blocks too (sync_last makes its own)
    fn chat_row(&mut self, r: &chats::Row, blocks: bool) -> ui::ChatRow {
        let pictures: Vec<slint::Image> = if r.role == "user" && !r.image.is_empty() { r.image.split('\n').filter_map(|p| self.image(p)).collect() } else { Vec::new() };
        let lens = self.lens.get(&r.search).cloned().unwrap_or_default();
        let assistant = r.role == "assistant" && r.status != "error";
        ui::ChatRow {
            role: r.role.as_str().into(),
            text: r.text.as_str().into(),
            status: r.status.as_str().into(),
            model: r.model.as_str().into(),
            thinking: styled(&markdown::flatten(&r.thinking)),
            has_thinking: !r.thinking.is_empty(),
            pictures: tessera_core::rows::shared(pictures),
            blocks: if assistant && blocks { md_blocks(&r.text) } else { ModelRc::default() },
            search: r.search.as_str().into(),
            lens_busy: lens.busy,
            lens_note: lens.note.into(),
            lens_ok: lens.ok,
            source: if r.role == "user" { ai::assist::Source::from_tag(&r.source).shown() } else { "" }.into(),
            live: r.steps.lines().last().unwrap_or("").into(),
            steps: r.steps.lines().collect::<Vec<_>>().join(" · ").into(),
        }
    }

    /// What Ollama has pulled here, asked off the UI thread (the model menu
    /// lists them first: the one registry)
    fn ask_pulled(&self, st: &State) {
        let to = Self::thread_sender(st);
        let base = ai::ollama::base(&st.shell.cfg);
        std::thread::spawn(move || to(M::Pulled(ai::ollama::pulled(&base))));
    }

    /// A line from the host: the assistant's loop answering a question asked
    /// here (`{"assist": …}`, core assist.rs)
    fn told(&mut self, _st: &mut State, v: Value) {
        let Some(ev) = ai::assist::AssistEvent::from_json(&v["assist"]) else { return };
        let delta = matches!(ev, ai::assist::AssistEvent::Delta { .. });
        if !self.chat.assist(&ev) {
            return;
        }
        if delta {
            return self.sync_last();
        }
        self.tell_chats();
        self.sync();
    }

    /// Every row again (a new message, a chat opened)
    fn sync_rows(&mut self) {
        let rows: Vec<chats::Row> = self.chat.rows.clone();
        // (a model of its own for the next streaming answer: the rows
        // holding this one keep it as it is)
        self.stream = Default::default();
        self.stream_memo = MdMemo::default();
        let wanted = self.pictures_shown();
        keep_pictures(&mut self.images, &wanted);
        let new: Vec<ui::ChatRow> = rows.iter().map(|r| self.chat_row(r, true)).collect();
        let Some(w) = &self.win else { return };
        let grew = new.len() != w.rows.row_count();
        // (in place: a row that reads the same keeps its element, its
        // pictures and its rendered text; only new or changed rows change)
        // (the thinking, styled text, isn't compared: it changes only while
        // the last row streams, and the last row is always set)
        let same = |a: &ui::ChatRow, b: &ui::ChatRow| {
            a.role == b.role && a.text == b.text && a.status == b.status && a.model == b.model && a.has_thinking == b.has_thinking
                && a.search == b.search && a.lens_busy == b.lens_busy && a.lens_note == b.lens_note && a.lens_ok == b.lens_ok
                && a.pictures == b.pictures && a.source == b.source && a.steps == b.steps && a.live == b.live
        };
        let n = new.len();
        for (i, r) in new.into_iter().enumerate() {
            match w.rows.row_data(i) {
                Some(old) if i + 1 < n && same(&old, &r) => {}
                Some(_) => w.rows.set_row_data(i, r),
                None => w.rows.push(r),
            }
        }
        while w.rows.row_count() > n {
            w.rows.remove(w.rows.row_count() - 1);
        }
        if grew {
            w.ui.invoke_scroll_end();
        }
    }

    /// The streaming answer (the last row) only
    fn sync_last(&mut self) {
        let Some(r) = self.chat.rows.last().cloned() else { return };
        let mut row = self.chat_row(&r, false);
        if r.role == "assistant" && r.status != "error" {
            let blocks = md_blocks_memo(&r.text, &mut self.stream_memo);
            self.stream.set(blocks);
            row.blocks = self.stream.model();
        }
        if let Some(w) = &self.win {
            let n = w.rows.row_count();
            if n == self.chat.rows.len() && n > 0 {
                w.rows.set_row_data(n - 1, row);
            }
        }
    }

    /// Everything but the rows
    fn sync_state(&mut self) {
        let pictures: Vec<slint::Image> = self.chat.attachments.iter().map(|a| a.path.clone()).collect::<Vec<_>>().iter().filter_map(|p| self.image(p)).collect();
        let Some(w) = &self.win else { return };
        let c = &self.chat;
        let ui = &w.ui;
        let m = &c.model;
        ui.set_tab(self.tab);
        w.tabs.set(settings::tabs(self.anime.enabled).into_iter().map(SharedString::from).collect::<Vec<_>>());
        ui.set_model_name(m.name.as_str().into());
        ui.set_configured(c.configured());
        ui.set_needs_key(c.needs_key());
        ui.set_provider_name(c.provider_name().into());
        ui.set_credential_label(c.credential_label().to_lowercase().into());
        ui.set_credential_name(c.credential_label().into());
        ui.set_busy(c.busy());
        w.pictures.set(pictures);
        ui.set_can_attach(c.attachments.len() < ai::MAX_IMAGES && !self.picking);
        let n = c.attachments.len();
        ui.set_placeholder(
            if !c.configured() {
                "Add a model in Settings → AI".to_string()
            } else if c.needs_key() {
                "Add a credential to start".into()
            } else if n == 1 {
                "Ask about this picture".into()
            } else if n > 1 {
                "Ask about these pictures".into()
            } else {
                format!("Message {}", m.name)
            }
            .into(),
        );
        // Pictures waiting, but the model can't read them
        let blind = n > 0 && (!c.configured() || !m.vision);
        let can_see = c.can_see().cloned();
        ui.set_blind(blind);
        ui.set_blind_text(
            if !c.configured() {
                "Add an AI model that reads pictures to ask about this.".to_string()
            } else {
                format!("{} can't read pictures. {}", m.name, can_see.as_ref().map_or("Add one that can (Claude, Gemini or another vision model) in Settings → AI.".to_string(), |s| format!("{} can.", s.name)))
            }
            .into(),
        );
        ui.set_switch_label(can_see.as_ref().map_or("Add a model".to_string(), |s| format!("Switch to {}", s.name)).into());
        ui.set_switch_add(can_see.is_none());
        let lens_pic = c.attachments.iter().find(|a| a.lens).map(|a| a.path.clone()).unwrap_or_default();
        let l = self.lens.get(&lens_pic).cloned().unwrap_or_default();
        ui.set_blind_lens(lens_pic.as_str().into());
        ui.set_blind_lens_busy(l.busy);
        ui.set_blind_lens_note(l.note.into());
        ui.set_blind_lens_ok(l.ok);
        let keep = c.keep_history();
        ui.set_can_history(keep && (!c.sessions.is_empty() || c.pending_delete.is_some()));
        ui.set_history_open(self.history_open);
        // (the one registry: the models on this computer first, then the cloud ones)
        let items: Vec<ui::ModelItem> = c.entries.iter().map(|x| ui::ModelItem { key: x.key.as_str().into(), label: x.label().into(), chosen: x.key == m.key }).collect();
        w.models.set(items);
        // "Send to <model>?", or the assistant's changing tool asking
        let (shown, title, detail, send, never) = match (&c.cloud_ask, &c.confirm) {
            (Some((p, _)), _) => (true, p.title.clone(), p.detail.clone(), p.send.to_string(), p.never.clone()),
            (None, Some((q, yes))) => (true, q.clone(), String::new(), yes.clone(), String::new()),
            _ => (false, String::new(), String::new(), "Send".into(), String::new()),
        };
        ui.set_ask_shown(shown);
        ui.set_ask_title(title.into());
        ui.set_ask_detail(detail.into());
        ui.set_ask_send(send.into());
        ui.set_ask_never(never.into());
        ui.set_undo_message(c.pending_delete.as_ref().map_or(c.notice.clone(), |p| format!("Deleted “{}”", p.entry.title)).into());
        ui.set_can_undo(c.pending_delete.is_some());
        // Translate
        let target = self.tr.target.clone();
        ui.set_source_name(settings::lang_name(&self.tr.source).into());
        ui.set_target_name(settings::lang_name(&target).into());
        ui.set_source_auto(self.tr.source == "auto");
        ui.set_tr_result(self.tr.result.as_str().into());
        ui.set_tr_error(self.tr.error.as_str().into());
        ui.set_tr_busy(self.tr.busy);
        // Anime
        let a = &self.anime;
        ui.set_booru_provider(booru::provider_index(&a.provider) as i32);
        ui.set_booru_nsfw(a.nsfw);
        ui.set_booru_loading(a.loading);
        ui.set_booru_error(a.error.as_str().into());
        ui.set_booru_none(a.exhausted && a.cells.row_count() == 0);
    }

    /// The past chats as shown: grouped, filtered by the search
    fn sync_history(&mut self) {
        let Some(w) = &self.win else { return };
        let now = chats::now_ms();
        let q = self.query.trim().to_string();
        let found: &[String] = if self.searched_for == q { &self.found } else { &[] };
        let list = chats::group(&chats::filter(&self.chat.sessions, &q, found), now);
        let names: HashMap<&str, &str> = self.chat.models.iter().map(|m| (m.key.as_str(), m.name.as_str())).collect();
        let entries: Vec<ui::ChatEntry> = list
            .iter()
            .enumerate()
            .map(|(i, r)| match r {
                ListRow::Header(h) => ui::ChatEntry { header: h.as_str().into(), first: i == 0, ..Default::default() },
                ListRow::Chat(c) => {
                    let model = names.get(c.model.as_str()).copied().unwrap_or(c.model_name.as_str());
                    let when = chats::relative_time(c.updated, now);
                    ui::ChatEntry {
                        header: "".into(),
                        id: c.id.as_str().into(),
                        title: c.title.as_str().into(),
                        meta: if model.is_empty() { when } else { format!("{when} · {model}") }.into(),
                        open: c.id == self.chat.current_id,
                        pinned: c.pinned,
                        first: i == 0,
                    }
                }
            })
            .collect();
        // (by chat: a row keeps what's typed in it, a name being changed,
        // when another chat goes above it)
        w.chats.set_keyed(entries, |e| (e.id.clone(), e.header.clone()));
        w.ui.set_chats_none(self.chat.sessions.is_empty());
        w.ui.set_searching(self.searching);
    }

    /// Scroll the past chats so the selected one shows (History's rows:
    /// headers and chats, each its look's height)
    fn reveal(&self, st: &State, id: &str) {
        let Some(w) = &self.win else { return };
        let q = self.query.trim();
        let found: &[String] = if self.searched_for == q { &self.found } else { &[] };
        let list = chats::group(&chats::filter(&self.chat.sessions, q, found), chats::now_ms());
        if let Some((top, bottom)) = settings::row_span(&list, id, st.shell.look.material) {
            w.ui.invoke_reveal_chat(top, bottom);
        }
    }

    fn visible_ids(&self) -> Vec<String> {
        let q = self.query.trim();
        let found: &[String] = if self.searched_for == q { &self.found } else { &[] };
        chats::group(&chats::filter(&self.chat.sessions, q, found), chats::now_ms())
            .into_iter()
            .filter_map(|r| if let ListRow::Chat(c) = r { Some(c.id) } else { None })
            .collect()
    }

    fn sync(&mut self) {
        // (the one thread, for the assistant: thread.rs)
        self.chat.mirror();
        self.sync_rows();
        self.sync_state();
        self.sync_history();
    }

    /// After anything that may have written the chat history: the shell is told
    fn tell_chats(&mut self) {
        if std::mem::take(&mut self.chat.wrote) {
            shell::ask("ai.reloadHistory", json!([]));
        }
    }

    // ── The window ──────────────────────────────────────────────────────

    fn make_window(&mut self, st: &mut State, output: &WlOutput, name: &str) {
        let surface = st.prepare_surface(Spec {
            layer: Layer::Top,
            namespace: NS,
            output: Some((output, name)),
            anchor: Anchor::TOP | Anchor::BOTTOM | Anchor::LEFT | Anchor::RIGHT,
            size: (0, 0),
            exclusive: -1,
            keyboard: KeyboardInteractivity::None,
            margin_left: 0,
        });
        // (files dropped on the chat: AiChat.qml's DropArea; Part::drag)
        st.accept_drops(&surface, true);
        let ui = ui::Sidebar::new().expect("Sidebar");
        st.shell.apply_theme(&ui.global::<ui::Theme>());
        // (Material: the kit's switch draws its tick as a Material Symbol)
        ui.global::<ui::Symbols>().on_of(|g| tessera_core::icons::symbol(&g).into());
        let rows = Rc::new(VecModel::default());
        ui.set_rows(ModelRc::from(rows.clone()));
        ui.set_cookie(crate::surfaces::shapes::outline("cookie9").into());
        ui.set_booru_providers(ModelRc::new(VecModel::from(booru::PROVIDERS.iter().map(|p| SharedString::from(p.1)).collect::<Vec<_>>())));
        ui.set_booru_cells(ModelRc::from(self.anime.cells.clone()));
        self.anime.active = false;
        ui.set_langs(ModelRc::new(VecModel::from(settings::LANGUAGES.iter().map(|l| ui::Lang { code: l.0.into(), name: l.1.into() }).collect::<Vec<_>>())));
        let s = Self::sender(st);
        macro_rules! on {
            ($set:ident, |$($a:ident),*| $m:expr) => {{
                let s = s.clone();
                ui.$set(move |$($a),*| s($m));
            }};
            ($set:ident, $m:expr) => {{
                let s = s.clone();
                ui.$set(move || s($m));
            }};
        }
        on!(on_dismiss, M::Close);
        on!(on_closed, M::Closed);
        on!(on_tab_chosen, |i| M::Tab(i));
        on!(on_send, |t| M::Send(t.to_string()));
        on!(on_stop, M::Stop);
        on!(on_new_chat, M::NewChat);
        on!(on_show_history, |b| M::ShowHistory(b));
        on!(on_pick_model, |k| M::PickModel(k.to_string()));
        on!(on_manage_models, M::ManageModels);
        on!(on_picker_clicked, M::ManageModels);
        on!(on_save_key, |k| M::SaveKey(k.to_string()));
        on!(on_add_pictures, M::AddPictures);
        on!(on_shot_screen, M::Run("screen"));
        on!(on_shot_area, M::Run("ask"));
        on!(on_circle, M::Run("circle"));
        on!(on_remove_picture, |i| M::RemovePicture(i));
        on!(on_copy, |t| M::Copy(t.to_string()));
        on!(on_open_link, |u| M::Link(u.to_string()));
        on!(on_search_web, |p| M::SearchWeb(p.to_string()));
        on!(on_switch_vision, M::SwitchVision);
        on!(on_paste_requested, M::PasteRequested);
        on!(on_open_chat, |id| M::OpenChat(id.to_string()));
        on!(on_query_edited, |q| M::Query(q.to_string()));
        on!(on_delete_chat, |id| M::Delete(id.to_string()));
        on!(on_rename_chat, |id, t| M::Rename(id.to_string(), t.to_string()));
        on!(on_pin_chat, |id, p| M::Pin(id.to_string(), p));
        on!(on_move_selection, |d| M::Move(d));
        on!(on_open_first, M::OpenFirst);
        on!(on_undo, M::Undo);
        on!(on_ask_answer, |a| M::AskAnswer(a.to_string()));
        on!(on_tr_edited, |t| M::TrEdited(t.to_string()));
        on!(on_tr_source, |c| M::TrSource(c.to_string()));
        on!(on_tr_target, |c| M::TrTarget(c.to_string()));
        on!(on_tr_swap, M::TrSwap);
        on!(on_tr_copy, M::TrCopy);
        on!(on_read_aloud, |i, t| M::Read(i, t.to_string()));
        on!(on_tr_read, M::TrRead);
        on!(on_booru_pick, |i| M::BooruPick(i));
        on!(on_booru_search, |t| M::BooruSearch(t.to_string()));
        on!(on_booru_explicit, M::BooruExplicit);
        on!(on_booru_more, M::BooruMore);
        on!(on_booru_open, |p| M::BooruOpen(p.to_string()));
        let (tabs, pictures, models, chats) = (tessera_core::rows::Rows::new(), tessera_core::rows::Rows::new(), tessera_core::rows::Rows::new(), tessera_core::rows::Rows::new());
        ui.set_tabs(tabs.model());
        ui.set_pictures(pictures.model());
        ui.set_models(models.model());
        ui.set_chats(chats.model());
        ui.invoke_put_back(std::mem::take(&mut self.unsent).into());
        ui.invoke_set_translate_input(self.tr.input.as_str().into());
        ui.show().expect("show sidebar");
        let a11y = crate::a11y::A11y::new(&surface, st.tx.clone());
        self.win = Some(Win { output: name.to_string(), surface, ui, a11y, rows, glass_sent: String::new(), tabs, pictures, models, chats });
        self.images.clear();
        self.loading.clear();
        self.tx = Some(st.tx.clone());
        self.sync();
    }

    fn drop_window(&mut self, st: &mut State) {
        if let Some(w) = self.win.take() {
            // (the message being typed lives in the window: it was lost with it, 24 Dec)
            self.unsent = w.ui.get_composer_text().into();
            st.shell.glass.set(&w.output, NS, &[]);
            st.drop_surface(&w.surface);
        }
    }

    /// The panel's place for the screen it's on
    fn place(&mut self, st: &State) {
        let Some(w) = &self.win else { return };
        let h = st.output_named(&w.output).and_then(|o| st.outputs.info(&o)).and_then(|i| i.logical_size).map_or(1080, |s| s.1) as f32;
        w.ui.set_panel_x(settings::PANEL_X);
        w.ui.set_panel_y(settings::PANEL_Y);
        w.ui.set_panel_h(settings::panel_height(h, &st.shell.cfg));
        let (sw, sh) = st.output_named(&w.output).and_then(|o| st.outputs.info(&o)).and_then(|i| i.logical_size).unwrap_or((1920, 1080));
        // (above the menu bar, clicks go to it)
        st.set_input_region(&w.surface, Some(&[(0, settings::BAR_H, sw, sh - settings::BAR_H)]));
    }

    fn open(&mut self, st: &mut State, screen: Option<&str>, tab: Option<i32>) {
        let outs = st.outputs_now();
        let want = screen.filter(|s| !s.is_empty()).map(String::from).or_else(|| self.win.as_ref().map(|w| w.output.clone()));
        let Some((output, name)) = want.and_then(|n| outs.iter().find(|o| o.1 == n).cloned()).or_else(|| outs.first().cloned()) else { return };
        if self.win.as_ref().is_some_and(|w| w.output != name) {
            self.drop_window(st);
        }
        if self.win.is_none() {
            self.make_window(st, &output, &name);
        }
        if let Some(t) = tab {
            self.tab = t.clamp(0, settings::tabs(self.anime.enabled).len() as i32 - 1);
        }
        self.forget_timer.stop();
        if !self.minute.running() {
            let s = Self::sender(st);
            self.minute.start(slint::TimerMode::Repeated, Duration::from_secs(60), move || s(M::Minute));
        }
        self.chat.reload_sessions();
        self.ask_pulled(st);
        self.shown = true;
        self.place(st);
        self.booru_follow(st);
        let w = self.win.as_ref().unwrap();
        // The tour's sidebar task (host shell tour.rs): it greets them by
        // name (the tour has no blur while a task runs: the top layer as always)
        let tour = st.shell.get::<tessera_core::services::bridge::ShellState>().map(|s| s.get("tour").clone()).unwrap_or_default();
        w.ui.set_hello(tour_hello(&tour).into());
        if tour["stage"].as_str() == Some("task") && tour["task"].as_str() == Some("sidebar") {
            shell::ask("tour.event", json!(["sidebarOpened"]));
        }
        w.surface.layer.set_keyboard_interactivity(tessera_core::outside::POPOVER_KEYS);
        w.surface.show(0, 0);
        w.ui.set_shown(true);
        self.sync();
        let w = self.win.as_ref().unwrap();
        w.ui.invoke_opened();
        if self.history_open {
            w.ui.invoke_enter_history();
        }
        self.put_draft();
    }

    /// The assistant's words in the chat's box (on the chat tab), once it's open
    fn put_draft(&mut self) {
        if !self.shown || self.tab != 0 || self.history_open {
            return;
        }
        if let (Some(t), Some(w)) = (self.draft.take(), &self.win) {
            w.ui.invoke_set_composer(t.into());
        }
    }

    /// `say`: closed here (Escape, a click outside), so the shell is told
    fn close(&mut self, st: &mut State, say: bool) {
        if !self.shown {
            return;
        }
        self.shown = false;
        if let Some(w) = &self.win {
            w.ui.set_shown(false); // (the slide out, then Closed hides it)
            w.surface.layer.set_keyboard_interactivity(KeyboardInteractivity::None);
            w.surface.wl.commit();
            // (closed before its first frame: it never moved, so no closing
            // animation will call closed(); it stayed mapped, an invisible
            // layer taking every click)
            if w.ui.get_progress() <= 0.001 {
                w.surface.hide();
            }
        }
        self.history_open = false;
        // (open() starts it again: closed, it only woke the loop each minute)
        self.minute.stop();
        if say {
            shell::closed(NAME);
        }
        // History off: the chat lives only while it's in use (a minute after closing)
        if !self.chat.keep_history() {
            let s = Self::sender(st);
            self.forget_timer.start(slint::TimerMode::SingleShot, Duration::from_secs(60), move || s(M::Forget));
        }
    }

    fn closed(&mut self, st: &mut State) {
        if self.shown {
            return;
        }
        if let Some(w) = &mut self.win {
            w.surface.hide();
            st.shell.glass.set(&w.output, NS, &[]);
            w.glass_sent.clear();
        }
    }

    // ── The chat ────────────────────────────────────────────────────────

    fn run_submitted(&mut self, st: &mut State, s: Submitted) {
        match s {
            Submitted::Nothing => {}
            // (the box was emptied on Enter: the words go back into it)
            Submitted::Refused(text) => match &self.win {
                Some(w) => w.ui.invoke_put_back(text.into()),
                None => self.unsent = text,
            },
            Submitted::Model(key) => settings::write(&["ai", "model"], json!(key)),
            Submitted::Request(req, proto, gen, cancel) => {
                let to = Self::thread_sender(st);
                ai::stream(req, proto, gen, cancel, move |e| to(M::Ai(e)));
            }
            // (a model Ollama runs here: the assistant's tool loop answers,
            // its events coming back as {"assist": …} lines: told())
            Submitted::Assist(text) => shell::ask("assistant.ask", json!([text, "sidebar"])),
        }
        self.note_for_a_while(st);
        self.tell_chats();
        self.sync();
    }

    /// A note goes after a while (its timer, unless it's running already)
    fn note_for_a_while(&mut self, st: &State) {
        if !self.chat.notice.is_empty() && !self.notice_timer.running() {
            let s = Self::sender(st);
            self.notice_timer.start(slint::TimerMode::SingleShot, Duration::from_secs(5), move || s(M::NoticeOver));
        }
    }

    /// Pictures from files or the clipboard, made send-ready by the shell's
    /// ai-image.sh (upright, at most 1568 px, a JPEG in the runtime folder)
    fn prepare(&mut self, st: &State, args: Vec<String>, paste: bool) {
        let to = Self::thread_sender(st);
        self.picking = true;
        std::thread::spawn(move || {
            let out = Command::new(script("ai-image.sh")).args(&args).stdin(Stdio::null()).stderr(Stdio::null()).output();
            let (mut pics, mut bad) = (Vec::new(), Vec::new());
            let mut text = false;
            if let Ok(out) = out {
                text = paste && out.status.code() == Some(3);
                for line in String::from_utf8_lossy(&out.stdout).lines() {
                    let Some((file, data)) = line.split_once('\t') else { continue };
                    if file == "!" {
                        bad.push(data.to_string());
                    } else {
                        pics.push(Picture { path: file.into(), data: data.into(), media_type: "image/jpeg".into(), lens: false });
                    }
                }
            }
            to(M::Pictures(pics, bad, text));
        });
    }

    fn add_pictures(&mut self, st: &State) {
        let room = ai::MAX_IMAGES - self.chat.attachments.len().min(ai::MAX_IMAGES);
        if room == 0 {
            self.chat.note_full();
            return self.sync();
        }
        let to = Self::thread_sender(st);
        self.picking = true;
        let home = std::env::var("HOME").unwrap_or_default();
        std::thread::spawn(move || {
            let out = Command::new("python3")
                .args([script("pick-file.py").as_str(), "--multiple", "--title", "Add pictures", "--start", &format!("{home}/Pictures"), "--filter", "Pictures|*.png *.jpg *.jpeg *.webp *.gif *.heic *.avif *.bmp *.tif *.tiff"])
                .stdin(Stdio::null())
                .stderr(Stdio::null())
                .output();
            let paths: Vec<String> = out.ok().filter(|o| o.status.success()).and_then(|o| serde_json::from_slice(&o.stdout).ok()).unwrap_or_default();
            if paths.is_empty() {
                return to(M::Pictures(Vec::new(), Vec::new(), false));
            }
            Self::load_pictures(&to, paths, room);
        });
    }

    /// Pictures from files (the + button's picks, a drop): the first that
    /// fit (a message carries four), each read and sized by ai-image.sh; on
    /// a thread, the result back as M::Pictures
    fn load_pictures(to: &impl Fn(M), paths: Vec<String>, room: usize) {
        // (the first ones that fit: a message carries four)
        let n = paths.len();
        let take: Vec<String> = paths.into_iter().take(room).collect();
        let mut bad = Vec::new();
        if n > take.len() {
            bad.push(format!("\u{0}{room}"));
        }
        let out = Command::new(script("ai-image.sh")).args(&take).stdin(Stdio::null()).stderr(Stdio::null()).output();
        let mut pics = Vec::new();
        if let Ok(out) = out {
            for line in String::from_utf8_lossy(&out.stdout).lines() {
                let Some((file, data)) = line.split_once('\t') else { continue };
                if file == "!" {
                    bad.push(data.to_string());
                } else {
                    pics.push(Picture { path: file.into(), data: data.into(), media_type: "image/jpeg".into(), lens: false });
                }
            }
        }
        to(M::Pictures(pics, bad, false));
    }

    /// Circle to search's "Search the web": the picture goes to Lens only on
    /// this click (the shell's lens-upload.py); the results open in the browser
    fn search_web(&mut self, st: &State, path: String) {
        if path.is_empty() || self.lens.values().any(|l| l.busy) {
            return;
        }
        self.lens.insert(path.clone(), Lens { busy: true, ..Default::default() });
        let to = Self::thread_sender(st);
        std::thread::spawn(move || {
            let out = Command::new("python3").args(["-I", &script("lens-upload.py"), &path]).stdin(Stdio::null()).stderr(Stdio::null()).output();
            let r = match out {
                Ok(o) => serde_json::from_slice::<Value>(&o.stdout).unwrap_or(json!({"ok": false})),
                Err(_) => json!({"ok": false, "error": "Couldn't start the search. Make sure python3 is installed, then try again."}),
            };
            to(M::LensDone(path, r));
        });
    }

    fn lens_done(&mut self, path: String, r: Value) {
        let url = r["url"].as_str().unwrap_or("");
        let l = if r["ok"] == true && markdown::safe_url(url).is_some() {
            open_link(url);
            Lens { busy: false, ok: true, note: "Opened in your browser".into() }
        } else if r["fallback"] == true {
            // (Lens changed how it takes pictures: paste it there instead)
            spawn_quiet(vec!["sh".into(), "-c".into(), "wl-copy --type image/jpeg < \"$1\"".into(), "sh".into(), path.clone()]);
            open_link("https://lens.google.com/");
            Lens { busy: false, ok: true, note: "Paste the picture into Lens with Ctrl+V: it's on the clipboard.".into() }
        } else {
            Lens { busy: false, ok: false, note: r["error"].as_str().filter(|e| !e.is_empty()).unwrap_or("Couldn't search the picture. Try again.").into() }
        };
        self.lens.insert(path, l);
    }

    fn show_history(&mut self, on: bool) {
        self.history_open = on;
        if on {
            self.query.clear();
            self.found.clear();
            self.searched_for.clear();
            self.chat.reload_sessions();
            if let Some(w) = &self.win {
                w.ui.set_selected(self.chat.current_id.as_str().into());
                w.ui.invoke_enter_history();
            }
        } else if let Some(w) = &self.win {
            w.ui.invoke_focus_composer();
        }
        self.sync_state();
        self.sync_history();
    }

    fn open_chat(&mut self, id: &str) {
        let other = self.chat.current_id != id;
        match self.chat.open_chat(id) {
            Ok(key) => {
                // (another chat: rows of its own. Changed in place, an opened
                // "Thought process" stayed open on its rows, and one as long
                // as the last stayed scrolled where that one was)
                if let Some(w) = self.win.as_ref().filter(|_| other) {
                    w.rows.set_vec(vec![]);
                }
                if let Some(k) = key {
                    settings::write(&["ai", "model"], json!(k));
                }
                self.show_history(false);
            }
            Err(()) => {}
        }
        self.sync();
    }

    // ── Translate (translate-shell, a moment after typing stops) ────────

    fn translate_soon(&mut self, st: &State) {
        self.tr.gen += 1;
        let gen = self.tr.gen;
        let s = Self::sender(st);
        self.tr_timer.start(slint::TimerMode::SingleShot, Duration::from_millis(600), move || s(M::TrNow(gen)));
    }

    fn translate(&mut self, st: &State) {
        self.tr.gen += 1;
        let gen = self.tr.gen;
        self.tr.result.clear();
        self.tr.error.clear();
        self.tr.busy = false;
        if self.tr.input.trim().is_empty() {
            return;
        }
        self.tr.busy = true;
        let target = settings::translate_target(&st.shell.cfg);
        let (source, text) = (self.tr.source.clone(), self.tr.input.clone());
        let to = Self::thread_sender(st);
        std::thread::spawn(move || {
            // (the text on stdin: translate-shell reads it there with no text given)
            // (asked first: `timeout` is always there, so a missing trans isn't NotFound)
            if !tessera_core::util::on_path("trans") {
                return to(M::Translated(gen, Err("Translating needs translate-shell. Install it, then try again.".to_string())));
            }
            let out = run_with_input(&["timeout", "30", "trans", "-brief", "-no-ansi", "-s", &source, "-t", &target], &text);
            let r = match out {
                Ok(o) if o.status.success() => Ok(String::from_utf8_lossy(&o.stdout).trim().to_string()),
                _ => Err("Couldn't translate. Check your connection and translate-shell installation.".to_string()),
            };
            to(M::Translated(gen, r));
        });
    }
}

impl Sidebar {
    fn booru_settings(&mut self, cfg: &Value) {
        self.anime.enabled = booru::enabled(cfg);
        self.anime.provider = booru::provider(cfg);
        self.anime.nsfw = booru::nsfw(cfg);
        let n = settings::tabs(self.anime.enabled).len() as i32;
        if self.tab >= n {
            self.tab = n - 1;
        }
    }

    /// The Anime tab chosen: a fresh search (Booru.qml loads anew each time
    /// its tab is entered); left: it stops
    fn booru_follow(&mut self, st: &State) {
        let on = self.win.is_some() && self.tab == 2 && self.anime.enabled;
        if on && !self.anime.active {
            self.anime.active = true;
            self.anime.tags.clear();
            if let Some(w) = &self.win {
                w.ui.invoke_booru_clear();
            }
            self.booru_search(st, true);
        } else if !on && self.anime.active {
            self.anime.active = false;
            self.anime.gen += 1;
            self.anime.live.store(self.anime.gen, std::sync::atomic::Ordering::SeqCst);
            self.anime.loading = false;
        }
    }

    /// A page of posts (`reset`: the first, the grid emptied)
    fn booru_search(&mut self, st: &State, reset: bool) {
        let a = &mut self.anime;
        if !reset && (a.loading || a.exhausted) {
            return;
        }
        if reset {
            a.gen += 1;
            a.live.store(a.gen, std::sync::atomic::Ordering::SeqCst);
            a.page = 1;
            a.cells.set_vec(Vec::new());
            a.exhausted = false;
        }
        a.loading = true;
        a.error.clear();
        let (gen, provider, tags, page, nsfw) = (a.gen, a.provider.clone(), a.tags.clone(), a.page, a.nsfw);
        let to = Self::thread_sender(st);
        std::thread::spawn(move || to(M::BooruPage(gen, booru::fetch(&provider, &tags, page, nsfw))));
    }

    fn booru_page(&mut self, st: &State, gen: u64, r: Result<Vec<booru::Post>, String>) {
        let a = &mut self.anime;
        if gen != a.gen {
            return;
        }
        a.loading = false;
        match r {
            Err(e) => a.error = e,
            Ok(posts) => {
                a.exhausted = posts.is_empty();
                a.page += 1;
                let first = a.cells.row_count();
                for p in &posts {
                    a.cells.push(ui::BooruCell { picture: Default::default(), ready: false, page: p.page.as_str().into() });
                }
                // (the pictures, one after another, each as it comes)
                let to = Self::thread_sender(st);
                let live = a.live.clone();
                std::thread::spawn(move || {
                    for (i, p) in posts.iter().enumerate() {
                        if live.load(std::sync::atomic::Ordering::SeqCst) != gen {
                            break;
                        }
                        if let Some(px) = booru::preview(&p.preview, 400) {
                            to(M::BooruPreview(gen, first + i, px));
                        }
                    }
                });
            }
        }
    }
}

impl Part for Sidebar {
    fn name(&self) -> &'static str {
        NAME
    }

    fn start(&mut self, st: &mut State) {
        st.shell.want("ai");
        // (this chat is the one thread every surface adds to: thread.rs)
        self.chat.shared = true;
        self.chat.configure(&st.shell.cfg);
        self.ask_pulled(st);
        self.tr.target = settings::translate_target(&st.shell.cfg);
        self.booru_settings(&st.shell.cfg.clone());
        self.chat.start_history();
        self.chat.mirror();
        self.tell_chats();
    }

    fn command(&mut self, st: &mut State, c: &ShellCommand) {
        let cmd = &c.args;
        match c.cmd.as_str() {
            "open" => self.open(st, c.screen.as_deref(), cmd["tab"].as_i64().map(|t| t as i32)),
            "close" => self.close(st, false),
            "tab" => {
                self.tab = cmd["tab"].as_i64().unwrap_or(0).clamp(0, settings::tabs(self.anime.enabled).len() as i64 - 1) as i32;
                self.booru_follow(st);
                self.sync_state();
                self.put_draft();
            }
            // A screenshot (lens: circled) for the chat, from the shell's screen tools
            "attach" => {
                // (read and encoded on a thread: a 4K capture is a few MB)
                let path = cmd["path"].as_str().unwrap_or("").to_string();
                let lens = cmd["lens"] == true;
                let to = Self::thread_sender(st);
                std::thread::spawn(move || {
                    if let Ok(bytes) = std::fs::read(&path) {
                        to(M::Attached(Picture { path, data: base64(&bytes), media_type: "image/jpeg".into(), lens }));
                    }
                });
            }
            // the assistant's "Ask in sidebar": the words in the box, for you to send
            "draft" => {
                self.draft = cmd["text"].as_str().filter(|t| !t.trim().is_empty()).map(String::from);
                self.history_open = false;
                self.put_draft();
            }
            "continue" => {
                let n = self.chat.rows.len();
                self.chat.continue_quick(cmd["question"].as_str().unwrap_or(""), cmd["answer"].as_str().unwrap_or(""));
                // Circle to Search's: the circled picture goes with the question
                // (sent again with the next message, shown on the question, and
                // the answer's "Search the web" searches it)
                let path = cmd["image"].as_str().unwrap_or("");
                if self.chat.rows.len() == n + 2 && !path.is_empty() {
                    if let Ok(bytes) = std::fs::read(path) {
                        let h = self.chat.history.len();
                        self.chat.history[h - 2]["images"] = json!([{"data": base64(&bytes), "mediaType": "image/jpeg"}]);
                        self.chat.rows[n].image = path.to_string();
                        self.chat.rows[n + 1].search = path.to_string();
                        self.chat.save(true);
                    }
                }
                self.tab = 0;
                self.history_open = false;
                self.tell_chats();
                self.sync();
            }
            // a turn asked elsewhere (the island, Search, voice, Circle to
            // Search, text actions): into the one thread (thread::append_line)
            "append" => {
                let s = |k: &str| cmd[k].as_str().unwrap_or("").to_string();
                let steps: Vec<String> = cmd["steps"].as_array().map(|l| l.iter().filter_map(|x| x.as_str().map(String::from)).collect()).unwrap_or_default();
                self.chat.append(&s("source"), &s("question"), &s("answer"), &s("model"), &steps);
                self.tell_chats();
                self.sync();
            }
            // New chat from elsewhere (the assistant card's): a new thread
            "newChat" => {
                self.chat.new_chat();
                self.history_open = false;
                self.tell_chats();
                self.sync();
            }
            other => eprintln!("tessera-ui: sidebar: no command {other:?}"),
        }
    }

    fn output_removed(&mut self, st: &mut State, name: &str) {
        if self.win.as_ref().is_some_and(|w| w.output == name) {
            self.close(st, true);
            self.drop_window(st);
        }
    }

    fn config_changed(&mut self, st: &mut State, look: bool) {
        self.chat.configure(&st.shell.cfg);
        self.tr.target = settings::translate_target(&st.shell.cfg);
        let (nsfw, provider) = (self.anime.nsfw, self.anime.provider.clone());
        self.booru_settings(&st.shell.cfg.clone());
        // (changed in Settings while it shows: search again, as the QML's binding does)
        if self.anime.active && (nsfw != self.anime.nsfw || provider != self.anime.provider) {
            self.booru_search(st, true);
        }
        self.booru_follow(st);
        if look {
            if let Some(w) = &mut self.win {
                st.shell.apply_theme(&w.ui.global::<ui::Theme>());
                w.glass_sent.clear();
            }
        }
        self.place(st);
        self.sync();
    }

    fn plugin_changed(&mut self, st: &mut State) {
        if let Some(w) = &mut self.win {
            st.shell.apply_theme(&w.ui.global::<ui::Theme>());
            w.glass_sent.clear();
        }
    }

    fn data(&mut self, st: &mut State, what: TypeId) {
        // (what's read aloud now: its button shows Stop; host tts.rs's state)
        if what == TypeId::of::<tessera_core::services::bridge::ShellState>() {
            if let (Some(w), Some(s)) = (&self.win, st.shell.get::<tessera_core::services::bridge::ShellState>()) {
                let key = s.str("tts.key");
                w.ui.set_speaking_row(speaking_row(key));
                w.ui.set_tr_speaking(key == "translate");
            }
        }
        if what == TypeId::of::<Keys>() {
            if let Some(k) = st.shell.get::<Keys>() {
                self.chat.keys.merge(k.clone());
            }
            self.sync_state();
        }
    }

    fn message(&mut self, st: &mut State, msg: Box<dyn Any + Send>) {
        // (a line for the sidebar: the assistant's events)
        let msg = match msg.downcast::<Value>() {
            Ok(v) => return self.told(st, *v),
            Err(m) => m,
        };
        let Ok(m) = msg.downcast::<M>() else { return };
        match *m {
            M::Ai(Event::Update { gen, text, thinking }) => {
                if self.chat.update(gen, text, thinking) {
                    self.sync_last();
                }
                return;
            }
            M::Ai(Event::Done { gen, status, parser, body }) => {
                // (the rows are synced once, at the end of message())
                let _ = self.chat.done(gen, status, &parser, &body);
            }
            M::Attached(p) => {
                self.tab = 0;
                self.history_open = false;
                let s = if p.lens {
                    self.chat.search_picture(p)
                } else {
                    self.chat.attach(p);
                    Submitted::Nothing
                };
                self.run_submitted(st, s);
            }
            M::Close => self.close(st, true),
            M::Closed => self.closed(st),
            M::Tab(i) => {
                self.tab = i;
                shell::ask("sidebar.tab", json!([i]));
                if let Some(w) = &self.win {
                    w.ui.invoke_opened();
                }
            }
            M::Send(t) => {
                // (a new question: whatever is read aloud stops)
                shell::ask("tts.stop", json!(["question"]));
                let s = self.chat.submit(&t);
                return self.run_submitted(st, s);
            }
            M::Stop => {
                if self.chat.assisting {
                    shell::ask("assistant.stop", json!([]));
                }
                self.chat.stop()
            }
            M::NewChat => {
                if self.chat.assisting {
                    shell::ask("assistant.stop", json!([]));
                }
                // (a row read aloud goes with its chat)
                shell::ask("tts.stop", json!(["close"]));
                self.chat.new_chat();
                self.history_open = false;
                if let Some(w) = &self.win {
                    w.ui.invoke_focus_composer();
                }
            }
            M::ShowHistory(on) => self.show_history(on),
            M::PickModel(k) => {
                if let Some(key) = self.chat.set_model(&k) {
                    // (the one setting every surface reads: registry.rs)
                    for (path, v) in self.chat.choice_writes(&key) {
                        let keys: Vec<&str> = path.split('.').collect();
                        settings::write(&keys, v.clone());
                        settings::set(&mut st.shell.cfg, &keys, v);
                    }
                }
            }
            M::Pulled(names) => {
                self.chat.set_pulled(names.unwrap_or_default());
            }
            M::AskAnswer(a) => {
                if self.chat.confirm.take().is_some() && self.chat.cloud_ask.is_none() {
                    shell::ask("assistant.confirm", json!([a == "send"]));
                } else if matches!(self.chat.cloud_ask, Some((_, true))) {
                    // (the assistant's: it sends, or not, and keeps "Don't ask again")
                    self.chat.cloud_ask = None;
                    shell::ask("assistant.consent", json!([a != "no", a == "never"]));
                } else {
                    let (s, back) = self.chat.answer_cloud(a != "no");
                    match (back, &self.win) {
                        (Some(t), Some(w)) => w.ui.invoke_set_composer(t.into()),
                        (Some(t), None) => self.unsent = t,
                        _ => {}
                    }
                    return self.run_submitted(st, s);
                }
            }
            M::ManageModels => open_ai_settings(),
            M::SaveKey(k) => {
                self.chat.save_credential(&k);
            }
            M::AddPictures => self.add_pictures(st),
            M::Run(what) => shell::ask("screen.ask", json!([what])),
            M::RemovePicture(i) => self.chat.detach(i.max(0) as usize),
            M::Copy(t) => copy_text(&t),
            M::Link(u) => open_link(&u),
            M::SearchWeb(p) => self.search_web(st, p),
            M::LensDone(p, r) => self.lens_done(p, r),
            M::SwitchVision => match self.chat.can_see().map(|m| m.key.clone()) {
                Some(k) => {
                    if let Some(key) = self.chat.set_model(&k) {
                        settings::write(&["ai", "model"], json!(key));
                    }
                    if let Some(w) = &self.win {
                        w.ui.invoke_focus_composer();
                    }
                }
                None => open_ai_settings(),
            },
            M::PasteRequested => {
                if self.chat.attachments.len() >= ai::MAX_IMAGES {
                    self.chat.note_full();
                } else {
                    self.prepare(st, vec!["--clipboard".into()], true);
                }
            }
            M::Pictures(pics, bad, text) => {
                self.picking = false;
                for p in pics {
                    self.chat.attach(p);
                }
                let (room, names): (Vec<String>, Vec<String>) = bad.into_iter().partition(|b| b.starts_with('\u{0}'));
                if let Some(r) = room.first() {
                    self.chat.note(&format!("Only the first {} of those were added: a message carries {} pictures.", &r[1..], ai::MAX_IMAGES));
                }
                if !names.is_empty() {
                    self.chat.note(&format!("Couldn't add {}: only pictures up to 64 MB (JPEG, PNG, WebP, GIF, HEIC…) can be sent.", names.join(", ")));
                }
                if text {
                    if let Some(w) = &self.win {
                        w.ui.invoke_paste_text();
                    }
                }
            }
            M::OpenChat(id) => return self.open_chat(&id),
            M::Query(q) => {
                self.query = q;
                self.search_gen += 1;
                let gen = self.search_gen;
                let s = Self::sender(st);
                self.search_timer.start(slint::TimerMode::SingleShot, Duration::from_millis(250), move || s(M::SearchNow(gen)));
                self.sync_history();
                return;
            }
            M::SearchNow(gen) => {
                if gen != self.search_gen {
                    return;
                }
                let q = self.query.trim().to_string();
                if q.is_empty() {
                    self.found.clear();
                    self.searched_for.clear();
                } else {
                    self.searching = true;
                    let dir = chats::Store::default_dir();
                    let to = Self::thread_sender(st);
                    std::thread::spawn(move || {
                        let ids = chats::search_files(&dir, &q);
                        to(M::Searched(q, ids));
                    });
                }
            }
            M::Searched(q, ids) => {
                self.searching = false;
                if q == self.query.trim() {
                    self.searched_for = q;
                    self.found = ids;
                }
            }
            M::Delete(id) => {
                // (the selection moves on to the next chat)
                let ids = self.visible_ids();
                let i = ids.iter().position(|x| *x == id);
                let next = i.and_then(|i| ids.get(i + 1).or(i.checked_sub(1).and_then(|j| ids.get(j)))).cloned().unwrap_or_default();
                self.chat.delete_chat(&id);
                if let Some(w) = &self.win {
                    w.ui.set_selected(next.as_str().into());
                    w.ui.invoke_focus_history_list();
                }
                let s = Self::sender(st);
                self.undo_timer.start(slint::TimerMode::SingleShot, Duration::from_secs(8), move || s(M::UndoOver));
            }
            M::Rename(id, t) => self.chat.rename_chat(&id, &t),
            M::Pin(id, p) => self.chat.set_pinned(&id, p),
            // (0: Down from the search field, landing on the selected chat
            // first; Up from the first: back to the field)
            M::Move(d) => {
                let ids = self.visible_ids();
                if let Some(w) = &self.win {
                    let sel = w.ui.get_selected().to_string();
                    let i = ids.iter().position(|x| *x == sel);
                    if d < 0 && i.unwrap_or(0) == 0 {
                        w.ui.invoke_focus_history_search();
                        return;
                    }
                    let next = match i {
                        None => ids.first(),
                        Some(i) => ids.get((i as i64 + d as i64).clamp(0, ids.len() as i64 - 1) as usize),
                    };
                    if let Some(n) = next.cloned() {
                        w.ui.set_selected(n.as_str().into());
                        w.ui.invoke_focus_history_list();
                        self.reveal(st, &n);
                    }
                }
                return;
            }
            M::OpenFirst => {
                if let Some(id) = self.visible_ids().first().cloned() {
                    return self.open_chat(&id);
                }
            }
            M::Undo => {
                self.undo_timer.stop();
                if let Some(k) = self.chat.undo_delete() {
                    settings::write(&["ai", "model"], json!(k));
                }
            }
            M::UndoOver => self.chat.finish_delete(),
            M::NoticeOver => self.chat.notice.clear(),
            M::Picture(path, px) => {
                self.loading.remove(&path);
                if self.pictures_shown().contains(&path) {
                    self.images.insert(path, px.map(slint::Image::from_rgba8));
                    self.sync_rows();
                    self.sync_state();
                }
            }
            M::Minute => {
                if self.shown && self.history_open {
                    self.sync_history();
                }
                // (only the times move: no row changes, no Markdown parsed again)
                return;
            }
            M::Forget => {
                if !self.shown && !self.chat.keep_history() && !self.chat.rows.is_empty() {
                    if self.chat.busy() {
                        // (still answering: asked again in a minute, not kept for good)
                        let s = Self::sender(st);
                        self.forget_timer.start(slint::TimerMode::SingleShot, Duration::from_secs(60), move || s(M::Forget));
                    } else {
                        self.chat.new_chat();
                    }
                }
            }
            M::TrEdited(t) => {
                self.tr.input = t;
                return self.translate_soon(st);
            }
            M::TrNow(gen) => {
                if gen == self.tr.gen {
                    self.translate(st);
                }
            }
            M::TrSource(c) => {
                self.tr.source = c;
                self.translate(st);
            }
            M::TrTarget(c) => {
                settings::write(&["sidebar", "translateTarget"], json!(c));
                settings::set(&mut st.shell.cfg, &["sidebar", "translateTarget"], json!(c));
                self.translate(st);
            }
            M::TrSwap => {
                if self.tr.source != "auto" {
                    let old = std::mem::replace(&mut self.tr.source, settings::translate_target(&st.shell.cfg));
                    settings::write(&["sidebar", "translateTarget"], json!(old));
                    settings::set(&mut st.shell.cfg, &["sidebar", "translateTarget"], json!(old));
                    self.tr.input = swapped(&self.tr.input, &self.tr.result);
                    if let Some(w) = &self.win {
                        w.ui.invoke_set_translate_input(self.tr.input.as_str().into());
                    }
                    self.translate(st);
                }
            }
            M::TrCopy => copy_text(&self.tr.result),
            M::Read(i, t) => shell::ask("tts.toggle", json!([format!("sidebar:{i}"), t, "sidebar", ""])),
            M::TrRead => shell::ask("tts.toggle", json!(["translate", self.tr.result, "sidebar", self.tr.target])),
            M::BooruPick(i) => {
                let id = booru::PROVIDERS[(i.max(0) as usize).min(booru::PROVIDERS.len() - 1)].0;
                settings::write(&["sidebar", "booruProvider"], json!(id));
                settings::set(&mut st.shell.cfg, &["sidebar", "booruProvider"], json!(id));
                self.anime.provider = id.into();
                self.booru_search(st, true);
            }
            M::BooruSearch(t) => {
                self.anime.tags = t;
                self.booru_search(st, true);
            }
            M::BooruExplicit => {
                let on = !self.anime.nsfw;
                settings::write(&["sidebar", "booruNsfw"], json!(on));
                settings::set(&mut st.shell.cfg, &["sidebar", "booruNsfw"], json!(on));
                self.anime.nsfw = on;
                self.booru_search(st, true);
            }
            M::BooruMore => {
                if self.anime.loading || self.anime.exhausted {
                    return;
                }
                self.booru_search(st, false);
            }
            M::BooruOpen(p) => open_link(&p),
            M::BooruPage(gen, r) => self.booru_page(st, gen, r),
            M::BooruPreview(gen, i, px) => {
                if gen == self.anime.gen {
                    if let Some(mut c) = self.anime.cells.row_data(i) {
                        c.picture = slint::Image::from_rgba8(px);
                        c.ready = true;
                        self.anime.cells.set_row_data(i, c);
                    }
                }
                return;
            }
            M::Translated(gen, r) => {
                if gen == self.tr.gen {
                    self.tr.busy = false;
                    match r {
                        Ok(t) => self.tr.result = t,
                        Err(e) => self.tr.error = e,
                    }
                }
            }
        }
        self.tr.target = settings::translate_target(&st.shell.cfg);
        // A note to show for a while
        self.note_for_a_while(st);
        self.tell_chats();
        self.booru_follow(st);
        self.sync_state();
        self.sync_history();
        // (new rows, statuses, the lens's notes; the one thread for the assistant)
        self.chat.mirror();
        self.sync_rows();
    }

    fn keyboard_left(&mut self, _: &mut State, _: &Rc<Surface>) {}

    /// Files dragged over the sidebar (AiChat.qml's DropArea, keys
    /// text/uri-list): only on the chat (tab 0, not past chats) and only
    /// files; let go, the pictures among them are added as the + button's are
    fn drag(&mut self, st: &mut State, _: &Rc<Surface>, ev: &tessera_core::dnd::Drag) {
        use tessera_core::dnd::Drag;
        // (on the panel: AiChat fills it below the tabs)
        let inside = |x: f32, y: f32| {
            self.win.as_ref().is_some_and(|w| {
                let (px, py, ph) = (w.ui.get_panel_x(), w.ui.get_panel_y(), w.ui.get_panel_h());
                x >= px && x <= px + 420.0 && y >= py && y <= py + ph
            })
        };
        let at = match ev {
            Drag::Enter { x, y, .. } | Drag::Motion { x, y } | Drag::Drop { x, y, .. } => inside(*x, *y),
            Drag::Leave => false,
        };
        let on_chat = at && self.win.as_ref().is_some_and(|w| w.ui.get_tab() == 0) && !self.history_open;
        let over = match ev {
            Drag::Enter { mimes, ours, .. } => {
                self.drag_files = !ours && mimes.iter().any(|m| m == "text/uri-list");
                let ok = on_chat && self.drag_files;
                if !ok {
                    st.refuse_drop();
                }
                ok
            }
            Drag::Motion { .. } => {
                let ok = on_chat && self.drag_files;
                if !ok {
                    st.refuse_drop();
                }
                ok
            }
            Drag::Leave => {
                self.drag_files = false;
                false
            }
            Drag::Drop { uris, .. } => {
                self.drag_files = false;
                let files: Vec<String> = uris
                    .iter()
                    .filter_map(|u| u.strip_prefix("file://"))
                    .map(|p| tessera_core::services::mpris::percent_decode(p.trim_start_matches("localhost")))
                    .collect();
                if !on_chat || files.is_empty() {
                    st.refuse_drop();
                } else {
                    let room = ai::MAX_IMAGES - self.chat.attachments.len().min(ai::MAX_IMAGES);
                    if room == 0 {
                        self.chat.note_full();
                        self.note_for_a_while(st);
                        self.sync();
                    } else {
                        let to = Self::thread_sender(st);
                        std::thread::spawn(move || Self::load_pictures(&to, files, room));
                    }
                }
                false
            }
        };
        if let Some(w) = &self.win {
            w.ui.set_drop_over(over);
        }
    }

    fn surface_closed(&mut self, st: &mut State, s: &Rc<Surface>) {
        if self.win.as_ref().is_some_and(|w| Rc::ptr_eq(&w.surface, s)) {
            self.close(st, true);
            self.drop_window(st);
        }
    }

    /// The panel's glass for the plugin as it slides (Glass only), then the
    /// accessibility tree
    fn after_frame(&mut self, st: &mut State) {
        let kbd = st.keyboard_surface();
        let Some(w) = &mut self.win else { return };
        let f = kbd.as_ref().is_some_and(|k| Rc::ptr_eq(k, &w.surface));
        if let Some(a) = w.a11y.as_mut() {
            a.update(false, f);
        }
        if !st.shell.plugin || st.shell.look.material || !w.surface.mapped.get() {
            return;
        }
        let ui = &w.ui;
        let p = ui.get_panel_opacity();
        // (stretched to the right while the slide's spring overshoots, as the ui)
        let shapes: Vec<tessera_core::theme::GlassShape> = if p > 0.002 { vec![theme::glass_shape(&st.shell.look, ui.get_slide_x(), ui.get_panel_y(), settings::PANEL_W * ui.get_stretch(), ui.get_panel_h(), 26.0, p, 1.0)] } else { Vec::new() };
        let key = tessera_core::theme::glass_key(&shapes);
        if key != w.glass_sent {
            st.shell.glass.set(&w.output, NS, &shapes);
            w.glass_sent = key;
        }
    }

    fn a11y(&mut self) -> Vec<&mut crate::a11y::A11y> {
        self.win.as_mut().and_then(|w| w.a11y.as_mut()).into_iter().collect()
    }

    fn stats(&self) {
        if let Some(w) = &self.win {
            eprintln!("tessera-ui: stats {}", w.surface.stats.borrow_mut().report("sidebar"));
        }
    }

    fn quit(&mut self, _: &mut State) {
        self.chat.stop();
        self.chat.finish_delete();
        if let Some(w) = &self.win {
            Glass::clear_now(&w.output, NS);
        }
    }
}

/// Swap's new text: the translation, or while there's none (still
/// translating, or it failed) what was typed (it was erased, 24 Dec)
fn swapped(input: &str, result: &str) -> String {
    if result.trim().is_empty() { input } else { result }.to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_tours_hello_by_name_on_its_task_only() {
        assert_eq!(tour_hello(&json!({"stage": "task", "task": "sidebar", "name": "Ada"})), "Hi Ada! This is your sidebar: chats with the assistant, translation and more.");
        assert!(tour_hello(&json!({"stage": "task", "task": "sidebar", "name": ""})).starts_with("Hi! "));
        assert_eq!(tour_hello(&json!({"stage": "task", "task": "desk", "name": "Ada"})), "");
        assert_eq!(tour_hello(&json!({"stage": "intro", "task": "sidebar", "name": "Ada"})), "", "the task, not its card");
        assert_eq!(tour_hello(&json!(null)), "");
    }

    #[test]
    fn the_row_read_aloud() {
        assert_eq!(speaking_row("sidebar:3"), 3);
        assert_eq!(speaking_row("assistant"), -1);
        assert_eq!(speaking_row(""), -1);
    }

    #[test]
    fn base64_as_coreutils() {
        assert_eq!(base64(b""), "");
        assert_eq!(base64(b"f"), "Zg==");
        assert_eq!(base64(b"fo"), "Zm8=");
        assert_eq!(base64(b"foo"), "Zm9v");
        assert_eq!(base64(&[0xff, 0xfe, 0x00, 0x10]), "//4AEA==");
    }

    #[test]
    fn replies_become_blocks_slint_reads() {
        let b = md_blocks("# Plan\n\n- **one**\n- [two](https://x.y)\n\n| a | b |\n|---|---|\n| 1 | 2 |\n\n```sh\nls\n```");
        let kinds: Vec<i32> = b.iter().map(|x| x.kind).collect();
        assert_eq!(kinds, [1, 2, 5, 4]);
        assert_eq!(b.row_data(0).unwrap().size, 20.0);
        assert_eq!(b.row_data(1).unwrap().items.row_count(), 2);
        assert_eq!(b.row_data(3).unwrap().code, "ls");
    }

    #[test]
    fn streaming_reuses_the_blocks_that_did_not_change() {
        let mut memo = MdMemo::default();
        let a = md_blocks_memo("# Plan\n\nfirst para", &mut memo);
        let b = md_blocks_memo("# Plan\n\nfirst paragraph grows", &mut memo);
        assert_eq!(a.len(), 2);
        assert_eq!(b.len(), 2);
        // the heading block is the very same (its lists keep their models)
        assert!(a[0] == b[0]);
        assert!(a[1] != b[1]);
        assert_eq!(memo.made.len(), 2);
        // and the same as made afresh
        let fresh = md_blocks("# Plan\n\nfirst paragraph grows");
        assert_eq!(fresh.row_count(), 2);
        assert_eq!(fresh.row_data(1).unwrap().kind, b[1].kind);
    }

    #[test]
    fn streaming_parses_only_past_the_settled_head() {
        let full = "# Plan\n\nfirst para\n\n| n | price |\n|:-:|--:|\n| 1 | 2.50 |\n\n- a\n- b\n\nend of it";
        let mut memo = MdMemo::default();
        for k in (0..=full.len()).step_by(3).chain([full.len()]) {
            let got = md_blocks_memo(&full[..k], &mut memo);
            let fresh = md_blocks(&full[..k]);
            assert_eq!(got.len(), fresh.row_count(), "at {k}");
            for (i, g) in got.iter().enumerate() {
                let f = fresh.row_data(i).unwrap();
                assert_eq!((g.kind, g.above, g.code.clone()), (f.kind, f.above, f.code.clone()), "at {k} block {i}");
            }
        }
        // the head is settled up to the table's blank line (a list holds it)
        assert!(memo.head.ends_with("2.50 |\n\n"));
        assert_eq!(memo.fixed, 3);
        // a table's alignment reaches Slint
        let t = md_blocks("| n | price |\n|:-:|--:|\n| 1 | 2.50 |").row_data(0).unwrap();
        assert_eq!(t.align.iter().collect::<Vec<_>>(), [1, 2]);
        // another text starts over
        let other = md_blocks_memo("Hello", &mut memo);
        assert_eq!(other.len(), 1);
        assert_eq!(memo.fixed, 0);
    }

    #[test]
    fn swap_keeps_the_text_without_a_translation() {
        assert_eq!(swapped("hello", "hola"), "hola");
        assert_eq!(swapped("hello", ""), "hello");
    }

    #[test]
    fn only_shown_pictures_stay_decoded() {
        let mut m: HashMap<String, Option<i32>> = HashMap::new();
        m.insert("/a.jpg".into(), Some(1));
        m.insert("/b.jpg".into(), None);
        keep_pictures(&mut m, &["/b.jpg".to_string()]);
        assert_eq!(m.len(), 1);
        assert!(m.contains_key("/b.jpg"));
    }
}
