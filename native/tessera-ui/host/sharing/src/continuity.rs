//! Phone continuity, on Quick Share only (files and links; no clipboard or
//! notification sync): the decisions, kept apart from the service so they
//! can be tested.
//!   - what arrived: a web link (opened at once in the quick-look browser,
//!     through tessera_core::weblink and "Open links from Tessera in"), some
//!     text (Copy), a picture (thumbnail, Copy, Edit, Quick Look, Copy text)
//!     or another file (Open, Show in folder)
//!   - what goes: a link as a URL the phone opens, a note as text, else files
//!   - to whom: "Send to phone" picks the phone last used with Quick Share
//!     (sent to or received from), kept in $XDG_STATE_HOME/tessera/
//!     quickshare-phone; one phone in sight is taken when none was used yet
//!   - where files go: Settings' folder, else ~/Downloads/Quick Share
//!   - what a received photo opens in by itself (`sharing.quickSharePhotos`:
//!     none, the default, | editor | quicklook | livetext)

use std::path::PathBuf;

/// One received text, as routed
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Text {
    /// an http(s) link: opened in the browser
    Link(String),
    /// anything else: offered to copy
    Plain(String),
}

/// A received text: a link when the phone said so (kind "url") or when the
/// whole text is one web link (some apps share a link as plain text); only
/// http and https count, never javascript:, file: or an intent
pub fn route_text(kind: &str, text: &str) -> Text {
    let t = text.trim();
    let one = !t.is_empty() && !t.contains(char::is_whitespace);
    if one && tessera_core::weblink::is_web(t) && (kind == "url" || kind == "text" || kind.is_empty()) {
        Text::Link(t.to_string())
    } else {
        Text::Plain(text.to_string())
    }
}

/// Whether a received link opens by itself: not while the screen is locked
/// (it's waiting in the alert then)
pub fn opens_at_once(locked: bool) -> bool {
    !locked
}

/// Pictures the editor, Quick Look and Live Text read (by name: the
/// helper's paths have their real extension)
pub fn is_image(path: &str) -> bool {
    image_mime(path).is_some()
}

/// The clipboard type of a picture ("Copy" puts the picture itself there)
pub fn image_mime(path: &str) -> Option<&'static str> {
    let name = path.rsplit('/').next().unwrap_or(path);
    let ext = name.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase()).unwrap_or_default();
    Some(match ext.as_str() {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "webp" => "image/webp",
        "gif" => "image/gif",
        "bmp" => "image/bmp",
        _ => return None,
    })
}

/// What a received photo opens in by itself (Settings → Phone)
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PhotoOpen {
    None,
    Editor,
    QuickLook,
    LiveText,
}

impl PhotoOpen {
    /// The saved value; anything else (an older config, a typo) is None
    pub fn from_setting(v: &str) -> Self {
        match v {
            "editor" => Self::Editor,
            "quicklook" => Self::QuickLook,
            "livetext" => Self::LiveText,
            _ => Self::None,
        }
    }
}

/// The photo that opens by itself: one picture alone, the screen unlocked
pub fn photo_to_open(paths: &[String], choice: PhotoOpen, locked: bool) -> Option<(PhotoOpen, String)> {
    if choice == PhotoOpen::None || locked || paths.len() != 1 || !is_image(&paths[0]) {
        return None;
    }
    Some((choice, paths[0].clone()))
}

/// What a "Send to phone" sends
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Outgoing {
    /// a web link: a URL payload the phone opens
    Link(String),
    /// a note: a text payload
    Text(String),
    Files(Vec<String>),
    Nothing,
}

/// The note wins when there is one (the share sheet keeps a shared text as
/// a file too, for the protocols that take only files): a link as a link
pub fn outgoing(paths: &[String], note: &str) -> Outgoing {
    let n = note.trim();
    if !n.is_empty() {
        return match route_text("", n) {
            Text::Link(u) => Outgoing::Link(u),
            Text::Plain(_) => Outgoing::Text(n.to_string()),
        };
    }
    let files: Vec<String> = paths.iter().filter(|p| p.starts_with('/')).cloned().collect();
    if files.is_empty() {
        Outgoing::Nothing
    } else {
        Outgoing::Files(files)
    }
}

impl Outgoing {
    /// The helper's send: (files, texts)
    pub fn parts(&self) -> (Vec<String>, Vec<serde_json::Value>) {
        match self {
            Self::Link(u) => (vec![], vec![serde_json::json!({"kind": "url", "text": u})]),
            Self::Text(t) => (vec![], vec![serde_json::json!({"kind": "text", "text": t})]),
            Self::Files(f) => (f.clone(), vec![]),
            Self::Nothing => (vec![], vec![]),
        }
    }
    /// What the live activity calls it
    pub fn name(&self) -> String {
        match self {
            Self::Link(u) => tessera_core::readlist::host(u),
            Self::Text(_) => "Text".into(),
            Self::Files(f) => {
                let first = crate::base(f.first().map(String::as_str).unwrap_or(""));
                if f.len() > 1 { format!("{first} and {} more", f.len() - 1) } else { first }
            }
            Self::Nothing => String::new(),
        }
    }
}

/// `ipc call sharing toPhone …`'s words: one web link (a note), else the
/// files that exist (absolute paths; a file:// URI too)
pub fn ipc_args(args: &[String]) -> (Vec<String>, String) {
    let joined = args.join(" ");
    if let Text::Link(u) = route_text("url", &joined) {
        return (vec![], u);
    }
    let files = args
        .iter()
        .map(|a| a.strip_prefix("file://").unwrap_or(a).to_string())
        .filter(|p| p.starts_with('/') && tessera_core::away::is_file(std::path::Path::new(p), true))
        .collect();
    (files, String::new())
}

/// Where "Send to phone" goes
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Target {
    /// the phone is in sight: its id now
    Now(String, String),
    /// the last phone, not in sight yet: wait for it by name
    Wait(String),
    /// no phone known: the share sheet asks (and offers the QR code)
    Ask,
}

/// Devices Quick Share finds that are phones (or tablets): a laptop or a
/// Chromebook in the list isn't "your phone"
pub fn is_phone(kind: &str) -> bool {
    matches!(kind, "phone" | "tablet" | "unknown" | "")
}

/// The default device: the last-used phone (by name: ids change each time a
/// phone shows itself); else, none used yet, the one phone in sight
pub fn pick_phone(last: Option<&str>, devices: &[(String, String, String)]) -> Target {
    let phones: Vec<&(String, String, String)> = devices.iter().filter(|d| is_phone(&d.1)).collect();
    if let Some(name) = last.map(str::trim).filter(|n| !n.is_empty()) {
        return match devices.iter().find(|d| d.0 == name) {
            Some(d) => Target::Now(d.2.clone(), d.0.clone()),
            None => Target::Wait(name.to_string()),
        };
    }
    match phones.as_slice() {
        [one] => Target::Now(one.2.clone(), one.0.clone()),
        _ => Target::Ask,
    }
}

/// Whether a device seen in a finished transfer becomes the last-used phone
pub fn remember(kind: &str, name: &str) -> bool {
    !name.trim().is_empty() && is_phone(kind) && name != "A nearby device"
}

pub fn last_phone_file() -> PathBuf {
    tessera_core::util::xdg("XDG_STATE_HOME", ".local/state").join("tessera/quickshare-phone")
}

pub fn read_last_phone() -> Option<String> {
    let s = std::fs::read_to_string(last_phone_file()).ok()?;
    let n = s.lines().next().unwrap_or("").trim().to_string();
    (!n.is_empty()).then_some(n)
}

/// Written only when it changed (a name the phone chose: one line, short)
pub fn write_last_phone(name: &str) {
    let clean: String = name.chars().filter(|c| !c.is_control()).take(120).collect();
    if clean.trim().is_empty() || read_last_phone().as_deref() == Some(clean.as_str()) {
        return;
    }
    let f = last_phone_file();
    if let Some(d) = f.parent() {
        let _ = std::fs::create_dir_all(d);
    }
    let _ = std::fs::write(&f, format!("{clean}\n"));
}

/// Where received files go: Settings' folder when one is set (the current
/// behaviour kept), else "Quick Share" inside Downloads (in your language)
pub fn dest_folder(setting: &str, downloads: &str) -> String {
    let s = setting.trim();
    if !s.is_empty() {
        return s.to_string();
    }
    format!("{}/Quick Share", downloads.trim_end_matches('/'))
}

// ── The service's side ─────────────────────────────────────────────────
use crate::{act, base, Sharing, GREEN};
use serde_json::{json, Value};
use tessera_core::host::Host;

/// The "more" buttons of a received picture's alert
pub fn picture_buttons(path: &str) -> Vec<Value> {
    vec![
        json!({"text": "Copy", "act": act("share.copyImage", json!([path]))}),
        json!({"text": "Edit", "act": act("screen.editShot", json!([path]))}),
        json!({"text": "Quick Preview", "act": act("panels.quickLook", json!([path]))}),
        json!({"text": "Copy text", "act": act("livetext.copyText", json!([path]))}),
    ]
}

impl Sharing {
    /// The alert for files that arrived (Quick Share, or a phone's browser
    /// through the QR code): one file with Open and Show in folder, a
    /// picture with its thumbnail and Copy, Edit, Quick Look, Copy text
    pub fn received_files_alert(&mut self, h: &mut Host, title: &str, paths: &[String], wher: &str) {
        let Some(first) = paths.first().cloned() else { return };
        let one = paths.len() == 1;
        let picture = one && is_image(&first);
        let photos = paths.iter().all(|p| is_image(p));
        let mut e = json!({"kind": "custom", "icon": if photos { "image" } else { "check-circle" }, "title": title,
            "subtitle": if one { base(&first) } else { format!("{} {} in {wher}", paths.len(), if photos { "photos" } else { "files" }) }, "color": GREEN,
            "action": if one { "Open" } else { "Show in folder" }, "onAction": if one { act("share.fileOpen", json!([first])) } else { act("share.fileReveal", json!([first])) },
            "action2": if one { "Show in folder" } else { "" }, "onAction2": act("share.fileReveal", json!([first]))});
        if photos {
            // (the thumbnail: the island decodes the file, off the loop)
            e["picture"] = json!(first);
        }
        if picture {
            e["more"] = json!(picture_buttons(&first));
        }
        self.island(h, e, if picture { 12000 } else { 8000 });
    }

    /// "Continue on laptop": a received photo in the screenshot editor,
    /// Quick Look, or read for its text (Live Text's Copy text)
    pub fn photo_open(&mut self, h: &mut Host, how: PhotoOpen, path: &str) {
        match how {
            PhotoOpen::Editor => h.ask("screen.editShot", json!([path])),
            PhotoOpen::QuickLook => h.ask("panels.quickLook", json!([path])),
            PhotoOpen::LiveText => h.ask("livetext.copyText", json!([path])),
            PhotoOpen::None => {}
        }
    }

    /// Copy: the picture itself on the clipboard (only a picture, at most 64 MB)
    pub fn copy_image(&self, path: &str) {
        let Some(mime) = image_mime(path) else { return };
        let path = path.to_string();
        std::thread::spawn(move || {
            let small = std::fs::metadata(&path).map(|m| m.is_file() && m.len() <= 64 << 20).unwrap_or(false);
            if let (true, Ok(bytes)) = (small, std::fs::read(&path)) {
                tessera_core::util::pipe_to(&["wl-copy", "-t", mime], bytes);
            }
        });
    }

    /// A received link's "Open in browser": your default browser, whatever
    /// "Open links from Tessera in" says (web links only)
    pub fn open_browser(&self, url: &str) {
        if !tessera_core::weblink::is_web(url) {
            return;
        }
        // (Settings → Default apps' browser, as tessera-web's own button does)
        let chosen = self.cfg_str("defaultApps.browser", "").trim().to_string();
        if chosen.is_empty() {
            tessera_core::weblink::xdg_open(url.trim());
        } else {
            crate::proc::detach(&["sh", "-c", &format!("{chosen} \"$1\""), "sh", url.trim()]);
        }
    }

    /// The last-used phone's name, for the share sheet's "Send to …"
    pub fn last_phone(&self) -> String {
        read_last_phone().unwrap_or_default()
    }

    /// "Send to phone" (the share sheet's way, tessera-web's menu,
    /// Spotlight's web results, `tessera-ui ipc call sharing toPhone …`):
    /// Quick Share's own send to the last-used phone, waited for when it
    /// isn't in sight yet; with no phone known, the share sheet (the devices
    /// nearby, and the QR code for an iPhone)
    pub fn send_to_phone(&mut self, h: &mut Host, paths: &[String], note: &str) {
        let what = outgoing(paths, note);
        if what == Outgoing::Nothing {
            return;
        }
        self.quick.phone_what = Some(what.clone());
        let last = read_last_phone();
        match pick_phone(last.as_deref(), &self.quick.devices) {
            Target::Now(id, _) => {
                eprintln!("tessera-ui: quickshare: send to phone (in sight)");
                self.quick_send_what(&id, false, &what);
            }
            Target::Wait(name) => {
                eprintln!("tessera-ui: quickshare: send to phone (waiting for it)");
                self.island(h, json!({"kind": "custom", "key": format!("send:{name}"), "icon": "device-mobile", "title": format!("Sending to {name}"),
                    "subtitle": "Open Quick Share on it to receive", "color": crate::BLUE}), 4000);
                self.quick_send_what(&name, true, &what);
            }
            Target::Ask => self.to_phone_ask(h),
        }
    }

    /// The share sheet with what "Send to phone" had, to pick a device
    pub fn to_phone_ask(&mut self, h: &mut Host) {
        match self.quick.phone_what.clone() {
            Some(Outgoing::Files(f)) => self.panels_share(h, f, None, ""),
            Some(Outgoing::Link(t)) | Some(Outgoing::Text(t)) => self.share_text(h, &t, None),
            _ => {}
        }
    }

    /// A web link as a QR code an iPhone's camera opens (nothing served)
    pub fn link_url_code(&mut self, h: &mut Host, url: &str) {
        if tessera_core::weblink::is_web(url) {
            self.link_url(h, url);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn d(n: &str, k: &str, id: &str) -> (String, String, String) {
        (n.into(), k.into(), id.into())
    }

    #[test]
    fn a_link_opens_text_is_copied() {
        assert_eq!(route_text("url", " https://example.com/a "), Text::Link("https://example.com/a".into()));
        // (an app that shares its link as plain text: still a link)
        assert_eq!(route_text("text", "http://x.org"), Text::Link("http://x.org".into()));
        assert_eq!(route_text("text", "see https://x.org"), Text::Plain("see https://x.org".into()));
        for bad in ["javascript:alert(1)", "file:///etc/passwd", "intent://x#Intent;end", "tel:123"] {
            assert_eq!(route_text("url", bad), Text::Plain(bad.into()), "{bad}");
        }
        // (an address or a phone number is never opened)
        assert_eq!(route_text("address", "https://maps.example/x"), Text::Plain("https://maps.example/x".into()));
        assert!(opens_at_once(false) && !opens_at_once(true));
    }

    #[test]
    fn pictures_get_the_picture_actions() {
        assert!(is_image("/d/IMG_1.JPG") && is_image("/d/a.webp") && is_image("/d/x.png"));
        assert!(!is_image("/d/report.pdf") && !is_image("/d/noext") && !is_image("/d.jpg/clip.mp4"));
        assert_eq!(image_mime("/d/a.jpeg"), Some("image/jpeg"));
    }

    #[test]
    fn a_photo_opens_by_itself_only_when_asked() {
        let one = vec!["/d/a.jpg".to_string()];
        assert_eq!(photo_to_open(&one, PhotoOpen::None, false), None);
        assert_eq!(photo_to_open(&one, PhotoOpen::from_setting("editor"), false), Some((PhotoOpen::Editor, "/d/a.jpg".into())));
        assert_eq!(photo_to_open(&one, PhotoOpen::LiveText, true), None);
        assert_eq!(photo_to_open(&["/d/a.pdf".into()], PhotoOpen::QuickLook, false), None);
        assert_eq!(photo_to_open(&[one[0].clone(), one[0].clone()], PhotoOpen::QuickLook, false), None);
        assert_eq!(PhotoOpen::from_setting("bogus"), PhotoOpen::None);
    }

    #[test]
    fn a_link_goes_as_a_link_a_note_as_text_else_files() {
        assert_eq!(outgoing(&["/run/x/Link 1.txt".into()], "https://example.com/story"), Outgoing::Link("https://example.com/story".into()));
        assert_eq!(outgoing(&["/run/x/Text 1.txt".into()], "milk, eggs"), Outgoing::Text("milk, eggs".into()));
        assert_eq!(outgoing(&["/a.jpg".into(), "b.jpg".into()], ""), Outgoing::Files(vec!["/a.jpg".into()]));
        assert_eq!(outgoing(&[], " "), Outgoing::Nothing);
        let (f, t) = Outgoing::Link("https://e.com".into()).parts();
        assert!(f.is_empty() && t[0]["kind"] == "url");
        assert_eq!(Outgoing::Files(vec!["/a/x.png".into(), "/a/y.png".into()]).name(), "x.png and 1 more");
    }

    #[test]
    fn send_to_phone_picks_the_last_used_phone() {
        let devs = vec![d("Pixel 8", "phone", "Q1"), d("Office Chromebook", "laptop", "Q2")];
        assert_eq!(pick_phone(Some("Pixel 8"), &devs), Target::Now("Q1".into(), "Pixel 8".into()));
        // (not in sight: waited for, by name)
        assert_eq!(pick_phone(Some("Galaxy S24"), &devs), Target::Wait("Galaxy S24".into()));
        // none used yet: the one phone in sight, never the laptop
        assert_eq!(pick_phone(None, &devs), Target::Now("Q1".into(), "Pixel 8".into()));
        assert_eq!(pick_phone(Some("  "), &devs[1..]), Target::Ask);
        assert_eq!(pick_phone(None, &[d("A", "phone", "1"), d("B", "phone", "2")]), Target::Ask);
        assert_eq!(pick_phone(None, &[]), Target::Ask);
    }

    #[test]
    fn only_phones_are_remembered() {
        assert!(remember("phone", "Pixel 8") && remember("tablet", "Tab S9"));
        assert!(!remember("laptop", "Desk") && !remember("phone", " ") && !remember("phone", "A nearby device"));
    }

    #[test]
    fn files_go_to_quick_share_in_downloads_unless_set() {
        assert_eq!(dest_folder("", "/home/a/Downloads"), "/home/a/Downloads/Quick Share");
        assert_eq!(dest_folder("", "/home/a/Téléchargements/"), "/home/a/Téléchargements/Quick Share");
        assert_eq!(dest_folder("/home/a/Phone", "/home/a/Downloads"), "/home/a/Phone");
    }
}
