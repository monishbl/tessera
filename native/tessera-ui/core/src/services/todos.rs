//! Your to-dos, as shell/services/Todos.qml keeps them on this computer
//! (UiState's `todos` in $XDG_STATE_HOME/tessera/state.json). The file is
//! watched (inotify); a change of the to-dos sends new `Todos` (Msg::Data).
//!
//! Changing one (ticking it off) is the shell's: it owns state.json while it
//! runs and the accounts' tasks (Google Tasks, Microsoft To Do, iCloud
//! Reminders). A surface asks it (`shell::ask("todos.toggle", [key])`) and
//! sees the change here. Standalone, `list` has the accounts' open tasks
//! after yours (keys "google/…", "cloud/…": services::accounts).

use crate::Msg;
use smithay_client_toolkit::reexports::calloop::channel::Sender;
use std::time::Duration;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Todo {
    /// "local/<id>" (Todos.list's key; the accounts' have their own)
    pub key: String,
    pub text: String,
    pub done: bool,
    /// ms, 0 when undated
    pub due: i64,
    pub all_day: bool,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Todos {
    pub list: Vec<Todo>,
}

/// Todos.sorted: soonest due first, the undated after in the order added
pub fn sorted(mut items: Vec<Todo>) -> Vec<Todo> {
    items.sort_by_key(|t| if t.due != 0 { t.due } else { i64::MAX });
    items
}

/// One to-do from JSON (state.json's, or the shell's for an account's task)
pub fn todo_from(t: &serde_json::Value, key: String) -> Todo {
    Todo {
        key,
        text: t["text"].as_str().unwrap_or("").to_string(),
        done: t["done"].as_bool().unwrap_or(false),
        due: t["due"].as_f64().map_or(0, |f| f as i64),
        all_day: t["allDay"].as_bool().unwrap_or(false),
    }
}

/// state.json's to-dos
pub fn read(text: &str) -> Todos {
    let v: serde_json::Value = serde_json::from_str(text).unwrap_or_default();
    let list = v["todos"]
        .as_array()
        .map(|a| a.iter().filter(|t| t.is_object()).map(|t| todo_from(t, format!("local/{}", t["id"].as_str().unwrap_or("")))).collect())
        .unwrap_or_default();
    Todos { list }
}

/// Followed as it's written (looked at every second before, all day; 25 Dec)
pub fn spawn(tx: Sender<Msg>) {
    let path = crate::util::state_dir().join("state.json");
    let file = path.to_string_lossy().into_owned();
    let last: std::sync::Mutex<Option<String>> = Default::default();
    let look = std::sync::Arc::new(move || {
        // (one at a time: the newest file is always the last one told)
        let mut last = last.lock().unwrap_or_else(|e| e.into_inner());
        let text = std::fs::read_to_string(&path).unwrap_or_default();
        // (the state changes for much else: only the to-dos count)
        let mine = serde_json::from_str::<serde_json::Value>(&text).map(|v| v["todos"].to_string()).unwrap_or_default();
        if last.as_ref() == Some(&mine) {
            return true;
        }
        *last = Some(mine);
        super::accounts::todos_read(read(&text), &tx)
    });
    let l = look.clone();
    super::clipboard::watch_db(&file, move || l());
    std::thread::spawn(move || {
        look();
        // (changed between the watch starting and that first look: nothing is missed)
        std::thread::sleep(Duration::from_secs(2));
        look();
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn todos_from_the_state_file_soonest_first() {
        let t = read(r#"{"todos":[{"id":"a","text":"water plants","done":false},{"id":"b","text":"Buy milk","done":false,"due":1793277000000,"allDay":false,"notified":true},{"id":"c","text":"Ship","done":true}],"overlay":{}}"#);
        assert_eq!(t.list.len(), 3);
        assert_eq!(t.list[1].key, "local/b");
        let open: Vec<_> = sorted(t.list.into_iter().filter(|x| !x.done).collect()).into_iter().map(|x| x.text).collect();
        assert_eq!(open, vec!["Buy milk", "water plants"]);
        assert!(read("{}").list.is_empty() && read("nope").list.is_empty());
    }
}
