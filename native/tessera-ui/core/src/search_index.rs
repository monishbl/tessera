//! Search's index of your files (24 Dec): what its three sides share. The
//! host keeps it (host/desktop screen/localindex.rs), Search asks it
//! (surfaces/spotlight local.rs), Settings shows it; the work itself is
//! assets/scripts/file-index.py's.

use serde_json::{json, Value};
use std::path::PathBuf;

/// The usual folders by name, so they're right in every language
pub const USUAL: [&str; 4] = ["xdg:documents", "xdg:downloads", "xdg:desktop", "xdg:screenshots"];

/// Settings: "Search inside my files" (search.index)
pub fn on(cfg: &Value) -> bool {
    cfg["search"]["index"].as_bool().unwrap_or(true)
}

/// Yours alone (0600, its folder 0700), in the cache: never backed up
pub fn db_file() -> PathBuf {
    crate::util::xdg("XDG_CACHE_HOME", ".cache").join("tessera/search/index.db")
}

pub fn script() -> Option<PathBuf> {
    crate::util::asset("shell/assets/scripts/file-index.py")
}

/// Where screenshots are saved (Pictures in your language: user-dirs.dirs, ~/Bilder…)
pub fn shots_folder() -> PathBuf {
    crate::util::user_dir("PICTURES", "Pictures").join("Screenshots")
}

/// The folder an entry of search.indexFolders means (one of USUAL, "~/…" or
/// a whole path); None: nothing it can be
pub fn folder_of(entry: &str) -> Option<PathBuf> {
    use crate::util::user_dir;
    Some(match entry {
        "xdg:documents" => user_dir("DOCUMENTS", "Documents"),
        "xdg:downloads" => user_dir("DOWNLOAD", "Downloads"),
        "xdg:desktop" => user_dir("DESKTOP", "Desktop"),
        "xdg:screenshots" => shots_folder(),
        e if e.starts_with("~/") => PathBuf::from(std::env::var_os("HOME")?).join(&e[2..]),
        e if e.starts_with('/') => PathBuf::from(e),
        _ => return None,
    })
}

/// search.indexFolders as set, else the usual ones
pub fn entries(cfg: &Value) -> Vec<String> {
    match cfg["search"]["indexFolders"].as_array() {
        Some(a) => a.iter().filter_map(|v| v.as_str().map(String::from)).collect(),
        None => USUAL.iter().map(|s| s.to_string()).collect(),
    }
}

/// The folders to look in, and the screenshots' own (its pictures' words
/// come from shot-index.py)
pub fn folders(cfg: &Value) -> (Vec<String>, Option<String>) {
    let (mut out, mut shots) = (Vec::new(), None);
    for e in entries(cfg) {
        let Some(p) = folder_of(&e).map(|p| p.to_string_lossy().into_owned()) else { continue };
        if e == "xdg:screenshots" {
            shots = Some(p);
        } else if !out.contains(&p) {
            out.push(p);
        }
    }
    (out, shots)
}

/// file-index.py serve's first line: the index, and the clipboard history as
/// it's kept already (read into its memory, never written again)
pub fn serve_setup() -> Value {
    let state = crate::util::state_dir();
    json!({
        "db": db_file().to_string_lossy(),
        "cliphist": crate::services::clipboard::db_path(),
        "times": state.join("clip-times.json").to_string_lossy(),
        "state": state.join("state.json").to_string_lossy(),
        "downloads": crate::util::user_dir("DOWNLOAD", "Downloads").to_string_lossy(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_folders_a_setting_means() {
        let (f, s) = folders(&json!({}));
        assert_eq!((f.len(), s.is_some()), (3, true));
        let (f, s) = folders(&json!({"search": {"indexFolders": ["/srv/papers", "~/Notes", "relative", "xdg:nonsense", 5, "/srv/papers"]}}));
        assert_eq!(f, vec!["/srv/papers".to_string(), format!("{}/Notes", std::env::var("HOME").unwrap_or_default())]);
        assert_eq!(s, None);
        assert_eq!(folders(&json!({"search": {"indexFolders": []}})), (vec![], None));
        assert!(on(&json!({})) && !on(&json!({"search": {"index": false}})));
    }
}
