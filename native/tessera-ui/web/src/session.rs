//! A kept window's file, kept.json in the data folder: its size (the next
//! kept window opens at it) and its tabs while it's open. A kept window
//! closed by you marks it closed. One that never got to (the shell or the
//! computer restarted, it was killed) leaves it open: the next browsing
//! window's menu offers "Reopen last tabs". Nothing reopens by itself.

use serde::{Deserialize, Serialize};
use std::path::Path;

pub const FILE: &str = "kept.json";
pub const MAX_TABS: usize = 30;

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Kept {
    /// the kept window's size when it was last kept
    #[serde(default)]
    pub size: Option<(i32, i32)>,
    /// the process that kept it
    #[serde(default)]
    pub pid: u32,
    /// its tabs' addresses, left to right
    #[serde(default)]
    pub tabs: Vec<String>,
    /// the tab that was shown
    #[serde(default)]
    pub current: usize,
    /// still open (not closed by you)
    #[serde(default)]
    pub open: bool,
}

/// A size worth keeping (a window's, not a glitch's)
pub fn size_ok(w: i32, h: i32) -> bool {
    (320..=16384).contains(&w) && (240..=16384).contains(&h)
}

/// An address worth reopening
pub fn worth(url: &str) -> bool {
    matches!(crate::nav::scheme_of(url).as_str(), "http" | "https" | "file") && url.len() < 8192
}

impl Kept {
    pub fn load(p: &Path) -> Kept {
        std::fs::read_to_string(p).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
    }

    pub fn save(&self, p: &Path) -> std::io::Result<()> {
        use std::os::unix::fs::PermissionsExt;
        let tmp = p.with_extension("json.tmp");
        std::fs::write(&tmp, serde_json::to_string(self).unwrap_or_default())?;
        let _ = std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o600));
        std::fs::rename(&tmp, p)
    }

    /// The tabs as they are now (the ones worth reopening)
    pub fn set_tabs(&mut self, pid: u32, tabs: &[String], current: usize) {
        self.pid = pid;
        let mut cur = 0;
        self.tabs.clear();
        for (i, t) in tabs.iter().enumerate() {
            if self.tabs.len() >= MAX_TABS {
                break;
            }
            if worth(t) {
                if i <= current {
                    cur = self.tabs.len();
                }
                self.tabs.push(t.clone());
            }
        }
        self.current = cur;
        self.open = true;
    }

    /// Whether to offer "Reopen last tabs": a kept window that was never
    /// closed, whose process isn't running now
    pub fn offers(&self, alive: impl Fn(u32) -> bool) -> bool {
        self.open && !self.tabs.is_empty() && !(self.pid != 0 && alive(self.pid))
    }

    /// The size, when it's one to open at
    pub fn size(&self) -> Option<(i32, i32)> {
        self.size.filter(|&(w, h)| size_ok(w, h))
    }
}

/// That process is a tessera-web running now
pub fn alive(pid: u32) -> bool {
    pid != std::process::id() && std::fs::read_to_string(format!("/proc/{pid}/comm")).is_ok_and(|c| c.trim() == "tessera-web")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reopening_is_offered_only_after_a_restart() {
        let mut k = Kept::default();
        assert!(!k.offers(|_| false));
        k.set_tabs(42, &["https://a.b/".into(), "about:blank".into(), "https://c.d/x".into()], 2);
        assert_eq!(k.tabs, vec!["https://a.b/".to_string(), "https://c.d/x".to_string()]);
        assert_eq!(k.current, 1);
        // (its window still running: no)
        assert!(!k.offers(|p| p == 42));
        // (the computer or the shell restarted, or it was killed: yes)
        assert!(k.offers(|_| false));
        // (closed by you: no)
        k.open = false;
        assert!(!k.offers(|_| false));
        // (only blank tabs: nothing to reopen)
        let mut e = Kept::default();
        e.set_tabs(1, &["about:blank".into()], 0);
        assert!(!e.offers(|_| false));
    }

    #[test]
    fn the_shown_tab_is_kept_and_the_list_is_short() {
        let mut k = Kept::default();
        k.set_tabs(1, &["about:blank".into(), "https://a.b/".into()], 0);
        assert_eq!(k.current, 0);
        let many: Vec<String> = (0..50).map(|i| format!("https://a.b/{i}")).collect();
        k.set_tabs(1, &many, 49);
        assert_eq!(k.tabs.len(), MAX_TABS);
        assert_eq!(k.current, MAX_TABS - 1);
    }

    #[test]
    fn the_file_round_trips() {
        let dir = std::env::temp_dir().join(format!("tessera-web-kept-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join(FILE);
        assert_eq!(Kept::load(&p), Kept::default());
        let mut k = Kept { size: Some((1400, 900)), ..Default::default() };
        k.set_tabs(7, &["https://a.b/".into()], 0);
        k.save(&p).unwrap();
        assert_eq!(Kept::load(&p), k);
        assert_eq!(k.size(), Some((1400, 900)));
        assert_eq!(Kept { size: Some((10, 10)), ..Default::default() }.size(), None);
        std::fs::write(&p, "not json").unwrap();
        assert_eq!(Kept::load(&p), Kept::default());
        // (older files without some keys still read)
        std::fs::write(&p, r#"{"size":[800,600]}"#).unwrap();
        assert_eq!(Kept::load(&p).size(), Some((800, 600)));
        assert!(!alive(std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
