//! The Downloads stack (rust.surfaces: dock; part `downloadsstack`), compare
//! shell/modules/dock/DownloadsStack.qml (Glass), MaterialDownloadsStack.qml
//! (Material) and DownloadsFiles.qml (the files and what a click does). The
//! dock opens it (a click on the Downloads item, or "Show Recent Files" in its
//! menu) with a message naming the screen and the x it points at:
//!   {"open":true,"screen":"DP-1","x":812.0,"barH":64.0,"gap":16.0}
//! A grid of four of the newest files in ~/Downloads (up to 12, newest
//! first, no folders or hidden files) above the dock: a click opens a file
//! (xdg-open), a right-click shares it, the eye is Quick Look, "Open in
//! Files" opens the folder. Escape, a click outside, or opening any panel
//! closes it. Glass is on the plugin's glass, Material a tonal popover with a
//! title; both spring up out of the dock.
//!
//! The files are listed again every two seconds while it's open (the QML's
//! FolderListModel is live), changed in place (Rows, by path). File icons
//! come from the shell's icon theme index (IconLookup.path, as the QML),
//! Material's glyphs are Material Symbols. Difference from the QML: a file's
//! name is shortened in the middle before it is drawn (Slint only elides at
//! the end).

use super::*;
use tessera_core::services::bridge::ShellState;
use tessera_core::theme;

const STACK_NAME: &str = "downloadsstack";
const STACK_NS: &str = "tessera:stack";

/// Its own messages (from the cards' clicks)
enum S {
    Open(i32, bool),
    Quick(i32),
    Folder,
    Dismissed,
    /// back in the dock's icon: its window can go
    Gone,
    Refresh,
    /// Downloads as listed on a worker (newest first)
    Listed(Vec<String>),
}

enum StackUi {
    Glass(ui::StackGlass),
    Material(ui::StackMaterial),
}

struct StackWin {
    output: String,
    surface: Rc<Surface>,
    ui: StackUi,
    files: Vec<String>,
    rows: Rows<ui::StackFile>,
    material: bool,
    /// (kept: dropping it stops the listing)
    _refresh: slint::Timer,
    /// the panel open when it came up: another one opening closes it
    open_was: String,
    glass_sent: String,
    settled: bool,
    /// Glass: closed, and on its way back into the dock's icon
    leaving: bool,
    /// that icon at rest (Win::icon_box)
    back: [f32; 3],
}

#[derive(Default)]
pub struct DownloadsStack {
    win: Option<StackWin>,
}

/// The newest files of a folder (no folders, no hidden files), newest first, at most `max`
pub fn newest(dir: &std::path::Path, max: usize) -> Vec<String> {
    let Ok(rd) = std::fs::read_dir(dir) else { return Vec::new() };
    let mut v: Vec<(std::time::SystemTime, String)> = rd
        .flatten()
        .filter(|e| !e.file_name().to_string_lossy().starts_with('.'))
        .filter_map(|e| {
            let md = e.metadata().ok()?;
            // (a link to a file counts as a file)
            let is_file = md.is_file() || (md.file_type().is_symlink() && e.path().is_file());
            is_file.then(|| (md.modified().unwrap_or(std::time::UNIX_EPOCH), e.path().to_string_lossy().into_owned()))
        })
        .collect();
    v.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
    v.into_iter().take(max).map(|(_, p)| p).collect()
}

/// A name shortened in the middle to `max` characters ("annual-rep…2024.pdf")
pub fn middle(name: &str, max: usize) -> String {
    let c: Vec<char> = name.chars().collect();
    if c.len() <= max || max < 4 {
        return name.to_string();
    }
    let keep = max - 1;
    let (head, tail) = (keep.div_ceil(2), keep / 2);
    format!("{}…{}", c[..head].iter().collect::<String>(), c[c.len() - tail..].iter().collect::<String>())
}

fn file_name(path: &str) -> String {
    path.rsplit('/').next().unwrap_or(path).to_string()
}

/// The files' rows: name and icon (IconLookup.path(Search.iconForFile(path),
/// "text-x-generic") in the shell's icon theme, unstyled)
fn file_rows(st: &State, files: &[String], material: bool) -> Vec<ui::StackFile> {
    let icons = st.shell.get::<Icons>();
    files
        .iter()
        .map(|p| {
            let name: slint::SharedString = middle(&file_name(p), if material { 12 } else { 11 }).into();
            let path = match icons {
                Some(i) => i.path(&[tessera_core::rank::icon_for_file(p)], &["text-x-generic"]),
                None => tessera_core::icon_theme::find(tessera_core::rank::icon_for_file(p), None).or_else(|| tessera_core::icon_theme::find("text-x-generic", None)),
            };
            let icon = path.and_then(|path| slint::Image::load_from_path(&path).ok());
            ui::StackFile { key: p.as_str().into(), name, has_icon: icon.is_some(), icon: icon.unwrap_or_default() }
        })
        .collect()
}

impl DownloadsStack {
    /// `from`, `back`: the dock's icon as it's drawn now, and at rest (its
    /// left edge, its bottom above the screen's, its size; 0: not known)
    fn open(&mut self, st: &mut State, output: &str, x: f32, bar_h: f32, gap: f32, from: [f32; 3], back: [f32; 3]) {
        // (not told to the dock: it is opening this one)
        self.unmake(st);
        let Some(wl) = st.output_named(output) else { return };
        let material = st.shell.look.material;
        let surface = overlay_surface(st, &wl, output);
        // (a folder on a drive that hasn't answered: as last listed, the rest as it comes)
        let files = tessera_core::away::known("newest", &downloads_dir(), |d| newest(d, 12)).unwrap_or_default();
        let rows = Rows::new();
        rows.set_keyed(file_rows(st, &files, material), |f| f.key.clone());
        let to = st.shell.sender(STACK_NAME);
        let open_was = st.shell.get::<ShellState>().map(|s| s.str("open").to_string()).unwrap_or_default();
        let ui = if material {
            let u = ui::StackMaterial::new().expect("StackMaterial");
            st.shell.apply_theme(&u.global::<ui::Theme>());
            u.global::<ui::Symbols>().on_of(|g| tessera_core::icons::symbol(&g).into());
            u.set_files(rows.model());
            u.set_stack_x(x);
            u.set_bar_height(bar_h);
            u.set_bottom_gap(gap);
            u.set_cookie(tessera_core::surfaces::shapes::outline("cookie9").into());
            let (a, b, c, d) = (to.clone(), to.clone(), to.clone(), to);
            u.on_open(move |i, right| a(Box::new(S::Open(i, right))));
            u.on_quick_look(move |i| b(Box::new(S::Quick(i))));
            u.on_folder(move || c(Box::new(S::Folder)));
            u.on_dismissed(move || d(Box::new(S::Dismissed)));
            u.show().expect("show stack");
            u.set_shown(true);
            u.invoke_focus_keys();
            StackUi::Material(u)
        } else {
            let u = ui::StackGlass::new().expect("StackGlass");
            st.shell.apply_theme(&u.global::<ui::Theme>());
            u.set_files(rows.model());
            u.set_stack_x(x);
            u.set_bar_height(bar_h);
            u.set_bottom_gap(gap);
            u.set_on_glass(st.shell.plugin);
            set_from(&u, from);
            let to2 = to.clone();
            u.on_closed(move || to2(Box::new(S::Gone)));
            let (a, b, c, d) = (to.clone(), to.clone(), to.clone(), to);
            u.on_open(move |i, right| a(Box::new(S::Open(i, right))));
            u.on_quick_look(move |i| b(Box::new(S::Quick(i))));
            u.on_folder(move || c(Box::new(S::Folder)));
            u.on_dismissed(move || d(Box::new(S::Dismissed)));
            u.show().expect("show stack");
            u.set_shown(true);
            u.invoke_focus_keys();
            StackUi::Glass(u)
        };
        let refresh = slint::Timer::default();
        let to = st.shell.sender(STACK_NAME);
        refresh.start(slint::TimerMode::Repeated, Duration::from_secs(2), move || to(Box::new(S::Refresh)));
        self.win = Some(StackWin { output: output.to_string(), surface, ui, files, rows, material, _refresh: refresh, open_was, glass_sent: String::new(), settled: false, leaving: false, back });
    }

    /// Close it. Glass: clicks and keys are the screen's again at once, while
    /// it goes back into the dock's icon (S::Gone then drops it); Material's
    /// is gone at once, as the QML's Loader
    fn close(&mut self, st: &mut State) {
        let Some(w) = self.win.as_mut() else { return };
        let StackUi::Glass(u) = &w.ui else { return self.drop_win(st) };
        if w.leaving {
            return;
        }
        w.leaving = true;
        w._refresh.stop();
        set_from(u, w.back);
        u.set_shown(false);
        st.set_input_region(&w.surface, Some(&[]));
        w.surface.layer.set_keyboard_interactivity(KeyboardInteractivity::None);
        w.surface.wl.commit();
        // (closed before its first frame: it never moved, so nothing would
        // say gone, and the dock stayed out for it)
        if u.get_at_o() <= 0.001 {
            self.drop_win(st);
        }
    }

    /// Its window gone now, and the dock told (it may hide again)
    fn drop_win(&mut self, st: &mut State) {
        if self.unmake(st) {
            st.shell.sender("dock")(Box::new(M::StackClosed));
        }
    }

    fn unmake(&mut self, st: &mut State) -> bool {
        let Some(w) = self.win.take() else { return false };
        st.shell.glass.set(&w.output, STACK_NS, &[]);
        w.surface.hide(); // (unmapped now: dropping the window alone leaves it on screen)
        st.drop_surface(&w.surface);
        true
    }

    /// It is up (not on its way out)
    fn up(&self) -> bool {
        self.win.as_ref().is_some_and(|w| !w.leaving)
    }

    fn said(&mut self, st: &mut State, v: &serde_json::Value) {
        match v["open"].as_bool() {
            Some(true) => {
                let screen = v["screen"].as_str().unwrap_or("").to_string();
                let Some(out) = Some(screen).filter(|s| !s.is_empty()).or_else(|| st.outputs_now().into_iter().next().map(|o| o.1)) else { return };
                self.open(st, &out, v["x"].as_f64().unwrap_or(0.0) as f32, v["barH"].as_f64().unwrap_or(64.0) as f32, v["gap"].as_f64().unwrap_or(16.0) as f32, box_of(&v["from"]), box_of(&v["back"]));
            }
            Some(false) => self.close(st),
            None => {}
        }
    }
}

/// The dock's icon in a message (Win::icon_box): none if it isn't there
fn box_of(v: &serde_json::Value) -> [f32; 3] {
    let n = |i: usize| v[i].as_f64().map(|n| n as f32);
    match (n(0), n(1), n(2)) {
        (Some(x), Some(bottom), Some(size)) => [x, bottom, size],
        _ => [0.0; 3],
    }
}

/// A file's picture in the Glass card at `card` (stack.slint: cells of 96 px,
/// 8 px between the rows, 12 px in; the 48 px picture 8 px down): x, y,
/// width, height, corners
fn file_box([x, y]: [f32; 2], i: usize) -> [f32; 5] {
    [x + 12.0 + (i % 4) as f32 * 96.0 + 24.0, y + 12.0 + (i / 4) as f32 * 104.0 + 8.0, 48.0, 48.0, 10.0]
}

fn set_from(u: &ui::StackGlass, [x, bottom, size]: [f32; 3]) {
    u.set_from_x(x);
    u.set_from_bottom(bottom);
    u.set_from_size(size);
}

/// A layer surface over a whole output that takes the keyboard (Escape)
fn overlay_surface(st: &mut State, wl: &WlOutput, name: &str) -> Rc<Surface> {
    st.prepare_surface(Spec {
        layer: Layer::Overlay,
        namespace: STACK_NS,
        output: Some((wl, name)),
        anchor: Anchor::TOP | Anchor::BOTTOM | Anchor::LEFT | Anchor::RIGHT,
        size: (0, 0),
        exclusive: -1,
        keyboard: KeyboardInteractivity::Exclusive,
        margin_left: 0,
    })
}

impl Part for DownloadsStack {
    fn name(&self) -> &'static str {
        STACK_NAME
    }

    fn command(&mut self, st: &mut State, cmd: &tessera_core::shell::Command) {
        match cmd.cmd.as_str() {
            "open" => {
                let mut v = cmd.args.clone();
                v["open"] = serde_json::json!(true);
                if let Some(s) = &cmd.screen {
                    v["screen"] = serde_json::json!(s);
                }
                self.said(st, &v);
            }
            "close" => self.close(st),
            _ => {}
        }
    }

    fn message(&mut self, st: &mut State, msg: Box<dyn Any + Send>) {
        if msg.is::<tessera_core::outside::Elsewhere>() {
            return self.close(st);
        }
        let msg = match msg.downcast::<serde_json::Value>() {
            Ok(v) => return self.said(st, &v),
            Err(m) => m,
        };
        let Ok(m) = msg.downcast::<S>() else { return };
        let path = |w: &Option<StackWin>, i: i32| w.as_ref().and_then(|w| w.files.get(i.max(0) as usize).cloned());
        // (on its way out: only its end is news)
        if !self.up() && !matches!(*m, S::Gone) {
            return;
        }
        match *m {
            S::Gone => {
                if !self.up() {
                    self.drop_win(st);
                }
            }
            S::Open(i, right) => {
                let Some(p) = path(&self.win, i) else { return };
                self.close(st);
                // right-click: share it with a nearby device
                if right {
                    crate::shell::ask("panels.share", serde_json::json!([[p]]));
                } else {
                    apps::run(vec!["xdg-open".into(), p], "open", None);
                }
            }
            S::Quick(i) => {
                if let Some(p) = path(&self.win, i) {
                    // (Glass: it grows out of the file's icon)
                    if let Some(StackWin { ui: StackUi::Glass(u), output, .. }) = &self.win {
                        let b = file_box([u.get_at_x(), u.get_at_y()], i.max(0) as usize);
                        st.shell.sender("quicklook")(Box::new(serde_json::json!({"quickLookFrom": b, "path": p, "output": output})));
                    }
                    crate::shell::ask("panels.quickLook", serde_json::json!([p]));
                }
            }
            S::Folder => {
                self.close(st);
                let cfg = st.shell.cfg.clone();
                open_folder(&cfg, &downloads_dir());
            }
            S::Dismissed => self.close(st),
            // (listed off the UI thread: a big or network Downloads folder
            // stalled the stack's spring and every surface every 2 s)
            S::Refresh => {
                // (one at a time: a drive that doesn't answer got a waiting thread every 2 s)
                static LISTING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
                if LISTING.swap(true, std::sync::atomic::Ordering::SeqCst) {
                    return;
                }
                let to = st.shell.sender(STACK_NAME);
                std::thread::spawn(move || {
                    let list = newest(&downloads_dir(), 12);
                    LISTING.store(false, std::sync::atomic::Ordering::SeqCst);
                    to(Box::new(S::Listed(list)));
                });
            }
            S::Listed(files) => {
                let Some(w) = self.win.as_ref() else { return };
                if files != w.files {
                    let rows = file_rows(st, &files, w.material);
                    let w = self.win.as_mut().unwrap();
                    w.rows.set_keyed(rows, |f| f.key.clone());
                    w.files = files;
                }
            }
        }
    }

    /// Opening any panel closes the stack (DockLogic.qml)
    fn data(&mut self, st: &mut State, what: TypeId) {
        if what != TypeId::of::<ShellState>() {
            return;
        }
        let now = st.shell.get::<ShellState>().map(|s| s.str("open").to_string()).unwrap_or_default();
        if self.win.as_ref().is_some_and(|w| w.open_was != now) {
            self.close(st);
        }
    }

    fn config_changed(&mut self, st: &mut State, look: bool) {
        // (each look has its own stack: it closes)
        if look && self.win.is_some() {
            self.drop_win(st);
        }
    }

    fn output_removed(&mut self, st: &mut State, name: &str) {
        if self.win.as_ref().is_some_and(|w| w.output == name) {
            self.drop_win(st);
        }
    }

    fn surface_closed(&mut self, st: &mut State, s: &Rc<Surface>) {
        if self.win.as_ref().is_some_and(|w| Rc::ptr_eq(&w.surface, s)) {
            self.drop_win(st);
        }
    }

    /// Glass: the card on the plugin's glass, as it's drawn
    fn after_frame(&mut self, st: &mut State) {
        // (open, it closes on a press on another screen too: outside.rs)
        match self.win.as_ref().filter(|w| !w.leaving) {
            Some(w) => tessera_core::outside::open(&st.tx, STACK_NAME, &w.output),
            None => tessera_core::outside::close(&st.tx, STACK_NAME),
        }
        let Some(w) = self.win.as_mut() else { return };
        crate::picture::second_frame(&w.surface, &mut w.settled);
        let StackUi::Glass(u) = &w.ui else { return };
        if !st.shell.plugin || !w.surface.mapped.get() {
            return;
        }
        let shape = theme::morph_glass(&st.shell.look, [u.get_at_x(), u.get_at_y(), u.get_at_w(), u.get_at_h(), u.get_at_r()], u.get_at_o(), 1.0);
        let key = format!("{shape:?}");
        if key != w.glass_sent {
            st.shell.glass.set(&w.output, STACK_NS, shape.as_slice());
            w.glass_sent = key;
        }
    }

    fn quit(&mut self, _: &mut State) {
        if let Some(w) = &self.win {
            tessera_core::services::hypr::Glass::clear_now(&w.output, STACK_NS);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_files_picture_in_the_stack() {
        assert_eq!(file_box([700.0, 500.0], 0), [736.0, 520.0, 48.0, 48.0, 10.0]);
        assert_eq!(file_box([700.0, 500.0], 5), [832.0, 624.0, 48.0, 48.0, 10.0]);
    }

    #[test]
    fn the_icon_it_grows_out_of() {
        assert_eq!(box_of(&serde_json::json!([812.5, 18.0, 48.0])), [812.5, 18.0, 48.0]);
        // (opened by the shell, or an older dock: the plain pop)
        assert_eq!(box_of(&serde_json::Value::Null), [0.0; 3]);
        assert_eq!(box_of(&serde_json::json!([812.5, 18.0])), [0.0; 3]);
    }

    #[test]
    fn long_names_are_cut_in_the_middle() {
        assert_eq!(middle("short.pdf", 14), "short.pdf");
        assert_eq!(middle("annual-report-final-2024.pdf", 14), "annual-…24.pdf");
        assert_eq!(middle("annual-report-final-2024.pdf", 14).chars().count(), 14);
        assert_eq!(middle("ab", 3), "ab");
    }

    #[test]
    fn the_newest_files_without_folders_or_hidden_ones() {
        let dir = std::env::temp_dir().join(format!("tessera-stack-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("a-folder")).unwrap();
        for (i, n) in ["old.txt", "mid.txt", ".hidden", "new.txt"].iter().enumerate() {
            let p = dir.join(n);
            std::fs::write(&p, n).unwrap();
            let t = std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_000_000 + i as u64 * 100);
            std::fs::File::options().write(true).open(&p).unwrap().set_modified(t).unwrap();
        }
        let got: Vec<String> = newest(&dir, 2).iter().map(|p| file_name(p)).collect();
        assert_eq!(got, vec!["new.txt", "mid.txt"]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_name_is_the_last_part_of_a_path() {
        assert_eq!(file_name("/home/a/Downloads/x.zip"), "x.zip");
    }
}
