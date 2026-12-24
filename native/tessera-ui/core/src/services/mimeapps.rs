//! The system's default apps: which one opens a web link, mail, a PDF… in
//! every app, not only this shell (24 Dec: the browser chosen in Settings was
//! the shell's alone, and links in other apps still opened the old one).
//!
//! The standard mimeapps.list (the freedesktop MIME applications spec), as
//! xdg-open, GTK, Qt and the Flatpak portal read it. Only read until the
//! person chooses; choosing changes the lines of those types and keeps the
//! rest of the file as it is.

use super::apps::{Apps, Entry};
use std::path::PathBuf;

/// What a choice covers: the types it sets, those the app says it opens (the
/// first says whether an app is offered at all)
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Role {
    Browser,
    Mail,
    Pdf,
    Pictures,
    Videos,
    Music,
}

impl Role {
    pub fn types(self) -> &'static [&'static str] {
        match self {
            Role::Browser => &["x-scheme-handler/https", "x-scheme-handler/http", "text/html", "application/xhtml+xml"],
            Role::Mail => &["x-scheme-handler/mailto", "message/rfc822"],
            Role::Pdf => &["application/pdf"],
            Role::Pictures => &["image/png", "image/jpeg", "image/webp", "image/gif", "image/avif", "image/heif", "image/bmp", "image/tiff", "image/svg+xml"],
            Role::Videos => &["video/mp4", "video/x-matroska", "video/webm", "video/quicktime", "video/x-msvideo", "video/mpeg", "video/ogg"],
            Role::Music => &["audio/mpeg", "audio/flac", "audio/ogg", "audio/x-vorbis+ogg", "audio/x-opus+ogg", "audio/mp4", "audio/x-wav", "audio/aac"],
        }
    }
}

/// The installed apps for it, by name: (id, name). Two of one name (the
/// distribution's and a Flatpak) are told apart by their ids
pub fn choices(apps: &Apps, role: Role) -> Vec<(String, String)> {
    let first = role.types()[0];
    // (not Tessera's own: its quick-look browser hands links to this one)
    let mut fit: Vec<&Entry> = apps.entries.iter().filter(|e| !e.no_display && !e.id.to_lowercase().starts_with("tessera") && e.mime.iter().any(|m| m == first)).collect();
    fit.sort_by_key(|e| (e.name.to_lowercase(), e.id.clone()));
    fit.iter()
        .map(|e| {
            let twice = fit.iter().filter(|o| o.name == e.name).count() > 1;
            (e.id.clone(), if twice { format!("{} ({})", e.name, e.id) } else { e.name.clone() })
        })
        .collect()
}

/// Where the list may be, the one that counts first: your own (this
/// desktop's before the general one), then the system's
fn files() -> Vec<PathBuf> {
    let var = |k: &str, d: &str| std::env::var(k).ok().filter(|s| !s.is_empty()).unwrap_or_else(|| d.into());
    let mut dirs = vec![crate::util::xdg("XDG_CONFIG_HOME", ".config")];
    dirs.extend(var("XDG_CONFIG_DIRS", "/etc/xdg").split(':').filter(|d| !d.is_empty()).map(PathBuf::from));
    dirs.extend(super::apps::data_dirs().into_iter().map(|d| d.join("applications")));
    let desktops: Vec<String> = var("XDG_CURRENT_DESKTOP", "").split(':').filter(|d| !d.is_empty()).map(|d| format!("{}-mimeapps.list", d.to_lowercase())).collect();
    dirs.iter().flat_map(|d| desktops.iter().map(String::as_str).chain(["mimeapps.list"]).map(|n| d.join(n)).collect::<Vec<_>>()).collect()
}

/// The lists as they are now, the one that counts first
pub fn read() -> Vec<String> {
    files().iter().filter_map(|f| std::fs::read_to_string(f).ok()).collect()
}

/// The [Default Applications] of one list for this type
fn listed(text: &str, mime: &str) -> Vec<String> {
    let mut inside = false;
    for l in text.lines().map(str::trim) {
        if l.starts_with('[') {
            inside = l == "[Default Applications]";
        } else if inside {
            if let Some((_, v)) = l.split_once('=').filter(|(k, _)| k.trim() == mime) {
                return v.split(';').map(|x| x.trim().trim_end_matches(".desktop").to_string()).filter(|x| !x.is_empty()).collect();
            }
        }
    }
    Vec::new()
}

/// The app chosen for it (its id), as the spec finds it: the first listed
/// that's installed. None: nothing chosen, so each app picks its own way
pub fn current(lists: &[String], apps: &Apps, role: Role) -> Option<String> {
    let mime = role.types()[0];
    lists.iter().flat_map(|t| listed(t, mime)).find_map(|id| apps.by_id(&id).map(|e| e.id.clone()))
}

/// The list with `id` as the default for these types: their lines in
/// [Default Applications] only (and out of [Removed Associations], where
/// one would still refuse it). The rest is kept as it is
pub fn with_default(text: &str, types: &[&str], id: &str) -> String {
    let file = format!("{id}.desktop");
    let mut out: Vec<String> = Vec::new();
    let mut left: Vec<&str> = types.to_vec();
    let mut section = String::new();
    let mut found = false;
    // (after the section's last line, before the blank one that ends it)
    let close = |out: &mut Vec<String>, left: &mut Vec<&str>| {
        let at = out.iter().rposition(|l| !l.trim().is_empty()).map_or(0, |i| i + 1);
        let new: Vec<String> = left.drain(..).map(|t| format!("{t}={file}")).collect();
        drop(out.splice(at..at, new));
    };
    for l in text.lines() {
        let t = l.trim();
        if t.starts_with('[') {
            if section == "[Default Applications]" {
                close(&mut out, &mut left);
            }
            section = t.to_string();
            found |= section == "[Default Applications]";
            out.push(l.to_string());
            continue;
        }
        let key = t.split_once('=').map(|(k, _)| k.trim()).filter(|k| types.contains(k));
        match (section.as_str(), key) {
            ("[Default Applications]", Some(k)) => {
                // (once each: a second line for a type would never be read)
                if let Some(i) = left.iter().position(|x| *x == k) {
                    left.remove(i);
                    out.push(format!("{k}={file}"));
                }
            }
            ("[Removed Associations]", Some(k)) => {
                let rest: Vec<&str> = t.split_once('=').map_or("", |x| x.1).split(';').map(str::trim).filter(|x| !x.is_empty() && *x != file).collect();
                if !rest.is_empty() {
                    out.push(format!("{k}={};", rest.join(";")));
                }
            }
            _ => out.push(l.to_string()),
        }
    }
    if section == "[Default Applications]" {
        close(&mut out, &mut left);
    } else if !found {
        if out.last().is_some_and(|l| !l.trim().is_empty()) {
            out.push(String::new());
        }
        out.push("[Default Applications]".into());
        out.extend(left.iter().map(|t| format!("{t}={file}")));
    }
    out.join("\n") + "\n"
}

/// Make it the default: your mimeapps.list, and this desktop's own list
/// where that already says otherwise (it would win)
pub fn set(e: &Entry, role: Role) -> std::io::Result<()> {
    let first = role.types()[0];
    let types: Vec<&str> = role.types().iter().copied().filter(|t| *t == first || e.mime.iter().any(|m| m == t)).collect();
    let dir = crate::util::xdg("XDG_CONFIG_HOME", ".config");
    let read = |p: &std::path::Path| match std::fs::read_to_string(p) {
        Err(x) if x.kind() == std::io::ErrorKind::NotFound => Ok(String::new()),
        r => r, // (one that can't be read is never written over)
    };
    for p in files().iter().filter(|p| p.parent() == Some(dir.as_path()) && p.file_name().is_some_and(|n| n != "mimeapps.list")) {
        let text = read(p)?;
        if types.iter().any(|t| !listed(&text, t).is_empty()) {
            crate::util::write_atomic(p, with_default(&text, &types, &e.id).as_bytes())?;
        }
    }
    let p = dir.join("mimeapps.list");
    crate::util::write_atomic(&p, with_default(&read(&p)?, &types, &e.id).as_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn app(id: &str, name: &str, mime: &str) -> Entry {
        super::super::apps::parse_for(id, &format!("[Desktop Entry]\nType=Application\nName={name}\nExec=x\nMimeType={mime}\n"), &[], &[], |_| true).unwrap()
    }

    #[test]
    fn every_installed_browser_is_offered_flatpaks_too() {
        let web = "text/html;x-scheme-handler/http;x-scheme-handler/https;";
        let a = Apps::from_entries(vec![app("org.mozilla.firefox", "Firefox", web), app("firefox", "Firefox", web), app("com.vivaldi.Vivaldi", "Vivaldi", web), app("gimp", "GIMP", "image/png"), app("tessera-web", "Tessera", web)]);
        let c = choices(&a, Role::Browser);
        assert_eq!(c.iter().map(|x| x.1.as_str()).collect::<Vec<_>>(), ["Firefox (firefox)", "Firefox (org.mozilla.firefox)", "Vivaldi"]);
        assert_eq!(choices(&a, Role::Pictures), [("gimp".to_string(), "GIMP".to_string())]);
    }

    #[test]
    fn the_one_that_counts_is_the_first_installed() {
        let a = Apps::from_entries(vec![app("firefox", "Firefox", ""), app("chromium", "Chromium", "")]);
        let l = |s: &str| s.to_string();
        let mine = l("[Added Associations]\nx-scheme-handler/https=chromium.desktop;\n[Default Applications]\nx-scheme-handler/https=gone.desktop;firefox.desktop\n");
        let system = l("[Default Applications]\nx-scheme-handler/https=chromium.desktop\n");
        assert_eq!(current(&[mine, system.clone()], &a, Role::Browser).as_deref(), Some("firefox"));
        assert_eq!(current(&[system], &a, Role::Browser).as_deref(), Some("chromium"));
        assert_eq!(current(&[], &a, Role::Browser), None);
    }

    #[test]
    fn choosing_changes_only_those_lines() {
        let was = "# mine\n[Default Applications]\ntext/html=old.desktop;\ninode/directory=nautilus.desktop\n\n[Removed Associations]\ntext/html=zen.desktop;x.desktop;\nimage/png=zen.desktop;\n";
        let now = with_default(was, &["x-scheme-handler/https", "text/html"], "zen");
        assert_eq!(now, "# mine\n[Default Applications]\ntext/html=zen.desktop\ninode/directory=nautilus.desktop\nx-scheme-handler/https=zen.desktop\n\n[Removed Associations]\ntext/html=x.desktop;\nimage/png=zen.desktop;\n");
        // the same again changes nothing more
        assert_eq!(with_default(&now, &["x-scheme-handler/https", "text/html"], "zen"), now);
        // no file yet, and one without the section
        assert_eq!(with_default("", &["text/html"], "zen"), "[Default Applications]\ntext/html=zen.desktop\n");
        assert_eq!(with_default("[Added Associations]\na/b=c.desktop;", &["text/html"], "zen"), "[Added Associations]\na/b=c.desktop;\n\n[Default Applications]\ntext/html=zen.desktop\n");
    }
}
