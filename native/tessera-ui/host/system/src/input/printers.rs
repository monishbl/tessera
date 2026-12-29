//! Printers (Rust only, 30 Dec): what Settings → Printers shows and does, and
//! a notification when a document doesn't print or a printer needs you. The
//! work is shell/assets/scripts/printers.py's (CUPS over its own protocol and
//! tools, no shell); its answers are JSON.
//!
//! Bus "printers": {"status": printers.py status, "found": […], "finding",
//! "looked", "busy": what's under way, "error", "notice"}. Calls:
//! "printers.page" [bool] (Settings shows the page), "printers.find",
//! "printers.do" [what, …args] (add | address | remove | default | test |
//! resume | cancel | retry).
//!
//! CUPS starts when something prints and stops a minute after (its socket),
//! and asking it anything keeps it up: with the page closed it's asked only
//! while it runs (its cgroup is there), and seldom when nothing waits.

use super::common::after;
use serde_json::{json, Value};
use std::any::Any;
use std::collections::{HashMap, HashSet};
use std::time::Duration;
use tessera_core::host::{Host, Service};
use tessera_core::util::Live;

const TICK: u64 = 15_000;
const PAGE_TICK: u64 = 4_000;
/// (longer than CUPS' own IdleExitTimeout, 60 s: it can go while nothing waits)
const IDLE_ASK: u64 = 90_000;
/// The page looks for printers again this often
const LOOK: u64 = 30_000;

/// Is CUPS running now? By its cgroup: nothing is asked, so nothing starts it
pub fn cups_running(root: &std::path::Path) -> bool {
    ["sys/fs/cgroup/system.slice/system-cups.slice/cups.service", "sys/fs/cgroup/system.slice/cups.service"].iter().any(|p| root.join(p).is_dir())
}

/// Ask CUPS now? `since`: ms since the last answer; `fresh`: it has just started
pub fn due(page: bool, running: bool, fresh: bool, waiting: bool, since: u64) -> bool {
    page || (running && (fresh || waiting || since >= IDLE_ASK))
}

/// A notification: a live entry per printer or document (core notify/live.rs)
#[derive(Debug, PartialEq)]
pub struct Note {
    pub key: String,
    pub title: String,
    pub body: String,
    /// "" news, "done" or "remove": it's over
    pub over: &'static str,
}

fn t(v: &Value) -> &str {
    v.as_str().unwrap_or("")
}

/// A name from a printer or a document in a notification's body, which can
/// hold markup: shown as it is
fn plain(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
}

/// CUPS' own words, said plainly
pub fn said(message: &str) -> &str {
    match message {
        "Filter failed" => "It couldn't be prepared for this printer",
        "Backend failed" => "The printer couldn't be reached",
        "" => "The printer didn't take it",
        m => m,
    }
}

/// What has been said, so each thing is said once
#[derive(Default)]
pub struct Told {
    /// printer -> its trouble
    printers: HashMap<String, String>,
    /// documents that failed for good, and ones that stopped (they can go on)
    failed: HashSet<i64>,
    stopped: HashSet<i64>,
}

impl Told {
    /// What's new in this answer. `learn` (the first one, whenever CUPS wakes):
    /// when the shell started; what older documents say is only learned
    pub fn news(&mut self, st: &Value, learn: Option<i64>) -> Vec<Note> {
        let mut out = Vec::new();
        let none = vec![];
        let printers = st["printers"].as_array().unwrap_or(&none);
        let jobs = st["jobs"].as_array().unwrap_or(&none);
        let old = |j: &Value| learn.is_some_and(|t| j["at"].as_i64().unwrap_or(0) < t);
        let mine = |p: &str| jobs.iter().filter(|j| j["mine"] == true && t(&j["printer"]) == p).count();
        let info = |p: &str| printers.iter().find(|x| t(&x["name"]) == p).map_or(p, |x| t(&x["info"])).to_string();
        for p in printers {
            let name = t(&p["name"]);
            let n = mine(name);
            // (trouble nobody's document waits for is only on the page)
            let trouble = if n == 0 {
                String::new()
            } else if p["stops"] == true {
                t(&p["trouble"]).to_string()
            } else if t(&p["state"]) == "stopped" {
                "Paused".into()
            } else {
                String::new()
            };
            let was = self.printers.get(name).cloned().unwrap_or_default();
            if trouble == was {
                continue;
            }
            if trouble.is_empty() {
                self.printers.remove(name);
                out.push(Note { key: format!("print:{name}"), title: t(&p["info"]).into(), body: "Printing again".into(), over: if n > 0 { "done" } else { "remove" } });
            } else {
                let waiting = if n == 1 { "Your document waits.".to_string() } else { format!("{n} of your documents wait.") };
                let how = if t(&p["state"]) == "stopped" { " Settings → Printers starts it again." } else { "" };
                self.printers.insert(name.to_string(), trouble.clone());
                if jobs.iter().filter(|j| j["mine"] == true && t(&j["printer"]) == name).all(old) {
                    continue;
                }
                out.push(Note { key: format!("print:{name}"), title: t(&p["info"]).into(), body: format!("{}. {waiting}{how}", plain(&trouble)), over: "" });
            }
        }
        // (a printer removed with its trouble)
        let gone: Vec<String> = self.printers.keys().filter(|k| !printers.iter().any(|p| t(&p["name"]) == k.as_str())).cloned().collect();
        for name in gone {
            self.printers.remove(&name);
            out.push(Note { key: format!("print:{name}"), title: name, body: String::new(), over: "remove" });
        }
        let couldnt = |j: &Value| {
            let id = j["id"].as_i64().unwrap_or(0);
            let title = format!("Couldn't print “{}”", t(&j["name"]));
            Note { key: format!("printjob:{id}"), title, body: format!("{}: {}. Settings → Printers has it.", plain(&info(t(&j["printer"]))), plain(said(t(&j["message"])).trim_end_matches('.'))), over: "" }
        };
        let mut stopped = HashSet::new();
        for j in jobs.iter().filter(|j| j["mine"] == true && t(&j["state"]) == "stopped") {
            // (its printer's own trouble says it already)
            if self.printers.contains_key(t(&j["printer"])) {
                continue;
            }
            let id = j["id"].as_i64().unwrap_or(0);
            stopped.insert(id);
            if !self.stopped.contains(&id) && !old(j) {
                out.push(couldnt(j));
            }
        }
        let failed = st["failed"].as_array().unwrap_or(&none);
        for id in self.stopped.difference(&stopped) {
            // (tried again or cancelled; one that failed for good stays said)
            if !failed.iter().any(|j| j["id"].as_i64() == Some(*id)) {
                out.push(Note { key: format!("printjob:{id}"), title: String::new(), body: String::new(), over: "remove" });
            }
        }
        for j in failed {
            let id = j["id"].as_i64().unwrap_or(0);
            if self.failed.insert(id) && !self.stopped.contains(&id) && !old(j) {
                out.push(couldnt(j));
            }
        }
        self.stopped = stopped;
        out
    }
}

/// printers.py's arguments for what the page asks (None: nothing sensible).
/// `--x=value` in one piece, so a value can't be taken for an option
pub fn arguments(what: &str, a: &[Value]) -> Option<Vec<String>> {
    let s = |i: usize| a.get(i).map(|v| v.as_str().map_or_else(|| v.to_string(), String::from)).unwrap_or_default();
    Some(match what {
        "add" if !s(0).is_empty() => vec!["add".into(), format!("--uri={}", s(0)), format!("--backup={}", s(1)), format!("--name={}", s(2)), format!("--location={}", s(3))],
        "address" if !s(0).trim().is_empty() => vec!["add".into(), format!("--address={}", s(0).trim())],
        "remove" | "default" | "test" | "resume" | "cancel" | "retry" if !s(0).is_empty() && !s(0).starts_with('-') => vec![what.into(), s(0)],
        _ => return None,
    })
}

enum M {
    Tick(u64),
    Status(Option<Value>),
    Found(Option<Value>),
    Done(String, Option<Value>),
}

#[derive(Default)]
pub struct Printers {
    page: bool,
    gen: u64,
    told: Told,
    /// when the shell started (seconds), until CUPS' first answer
    learn: Option<i64>,
    was_running: bool,
    asking: bool,
    asked_at: u64,
    status: Value,
    finding: bool,
    looked_at: u64,
    found: Value,
    busy: String,
    error: String,
    notice: String,
}

impl Printers {
    fn script(&self, h: &Host, args: Vec<String>, secs: u64, then: impl FnOnce(Option<Value>) -> M + Send + 'static) {
        let mut cmd = vec!["python3".to_string(), "-I".into(), crate::util::script("printers.py")];
        cmd.extend(args);
        let send = h.sender("Printers");
        crate::util::spawn_capture(cmd, Duration::from_secs(secs), move |r| send(Box::new(then(r.and_then(|(_, o)| serde_json::from_str::<Value>(o.trim()).ok())))));
    }

    fn ask(&mut self, h: &Host) {
        if !self.asking {
            self.asking = true;
            self.script(h, vec!["status".into()], 40, M::Status);
        }
    }

    fn find(&mut self, h: &Host) {
        if !self.finding {
            self.finding = true;
            self.looked_at = super::common::now_ms();
            self.script(h, vec!["find".into()], 40, M::Found);
        }
    }

    fn arm(&mut self, h: &Host) {
        self.gen += 1;
        after(h.sender("Printers"), if self.page { PAGE_TICK } else { TICK }, M::Tick(self.gen));
    }

    fn publish(&self) {
        crate::bus::put(
            "printers",
            json!({"status": self.status, "found": self.found["found"], "finding": self.finding, "looked": self.found.is_object(), "busy": self.busy, "error": self.error, "notice": self.notice}),
        );
    }
}

impl Service for Printers {
    fn name(&self) -> &'static str {
        "Printers"
    }
    fn calls(&self) -> &'static [&'static str] {
        &["printers"]
    }
    fn start(&mut self, h: &mut Host) {
        self.was_running = cups_running(std::path::Path::new("/"));
        self.learn = Some((super::common::now_ms() / 1000) as i64);
        if self.was_running {
            self.ask(h);
        }
        self.arm(h);
    }
    fn call(&mut self, h: &mut Host, call: &str, args: &Value) {
        let a: Vec<Value> = args.as_array().cloned().unwrap_or_default();
        match call.split_once('.').map_or("", |x| x.1) {
            "page" => {
                let on = a.first().and_then(Value::as_bool).unwrap_or(false);
                if on != self.page {
                    self.page = on;
                    if on {
                        self.error.clear();
                        self.notice.clear();
                        self.ask(h);
                        self.find(h);
                    }
                    self.arm(h);
                }
            }
            "find" => self.find(h),
            "do" => {
                let what = a.first().and_then(Value::as_str).unwrap_or("").to_string();
                if !self.busy.is_empty() {
                    return;
                }
                if let Some(cmd) = arguments(&what, &a[a.len().min(1)..]) {
                    let on = a.get(1).map(|v| v.as_str().map_or_else(|| v.to_string(), String::from)).unwrap_or_default();
                    self.busy = format!("{what}:{on}");
                    self.error.clear();
                    self.notice.clear();
                    self.script(h, cmd, 200, move |v| M::Done(what, v));
                }
            }
            _ => {}
        }
        self.publish();
    }
    fn message(&mut self, h: &mut Host, msg: Box<dyn Any + Send>) {
        let Ok(m) = msg.downcast::<M>() else { return };
        match *m {
            M::Tick(g) => {
                if g != self.gen {
                    return;
                }
                let running = cups_running(std::path::Path::new("/"));
                let fresh = running && !self.was_running;
                self.was_running = running;
                let waiting = self.status["jobs"].as_array().is_some_and(|j| !j.is_empty());
                let now = super::common::now_ms();
                if due(self.page, running, fresh, waiting, now.saturating_sub(self.asked_at)) {
                    self.ask(h);
                }
                if self.page && now.saturating_sub(self.looked_at) >= LOOK {
                    self.find(h);
                }
                self.arm(h);
            }
            M::Status(v) => {
                self.asking = false;
                self.asked_at = super::common::now_ms();
                if let Some(v) = v {
                    if v["on"] == true {
                        let learn = std::mem::take(&mut self.learn);
                        for n in self.told.news(&v, learn) {
                            let live = if n.over.is_empty() { Live::key(&n.key, 1) } else { Live::resolved(&n.key, n.over) };
                            tessera_core::util::notify_live("Printers", "printer", "normal", &live, &n.title, &n.body);
                        }
                    }
                    self.status = v;
                }
            }
            M::Found(v) => {
                self.finding = false;
                if let Some(v) = v {
                    self.found = v;
                }
            }
            M::Done(what, v) => {
                self.busy.clear();
                let v = v.unwrap_or_else(|| json!({"ok": false, "error": "It didn't finish. Try again."}));
                if v["ok"] == true {
                    self.notice = match what.as_str() {
                        "test" => "A test page is on its way to the printer.".into(),
                        "add" | "address" => "The printer is ready to use.".into(),
                        _ => String::new(),
                    };
                } else {
                    self.error = v["error"].as_str().filter(|e| !e.is_empty()).unwrap_or("It didn't work. Try again.").to_string();
                }
                self.ask(h);
                if matches!(what.as_str(), "add" | "address" | "remove") {
                    self.find(h);
                }
            }
        }
        self.publish();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn st(state: &str, stops: bool, trouble: &str, jobs: Value, failed: Value) -> Value {
        json!({"on": true, "printers": [{"name": "Office", "info": "Office <1>", "state": state, "stops": stops, "trouble": trouble}], "jobs": jobs, "failed": failed})
    }
    fn doc(id: i64, state: &str, mine: bool) -> Value {
        json!({"id": id, "printer": "Office", "name": "a & b.pdf", "state": state, "message": "Filter failed", "mine": mine, "at": 100})
    }

    #[test]
    fn a_printers_trouble_is_said_once_and_ends() {
        let mut told = Told::default();
        let out = st("printing", true, "Out of paper", json!([doc(4, "printing", true)]), json!([]));
        let n = told.news(&out, None);
        assert_eq!(n.len(), 1);
        assert_eq!((n[0].key.as_str(), n[0].title.as_str(), n[0].body.as_str(), n[0].over), ("print:Office", "Office <1>", "Out of paper. Your document waits.", ""));
        assert!(told.news(&out, None).is_empty());
        let n = told.news(&st("printing", false, "", json!([doc(4, "printing", true)]), json!([])), None);
        assert_eq!((n.len(), n[0].over), (1, "done"));
        // (nobody's own document waits: nothing said)
        assert!(told.news(&st("stopped", false, "", json!([doc(5, "waiting", false)]), json!([])), None).is_empty());
        // (paused, then the document is cancelled: the entry goes)
        assert!(told.news(&st("stopped", false, "", json!([doc(6, "waiting", true)]), json!([])), None)[0].body.starts_with("Paused. "));
        assert_eq!(told.news(&st("stopped", false, "", json!([]), json!([])), None)[0].over, "remove");
    }

    #[test]
    fn a_document_that_failed_is_one_entry() {
        let mut told = Told::default();
        let stopped = st("idle", false, "", json!([doc(7, "stopped", true), doc(8, "stopped", false)]), json!([]));
        let n = told.news(&stopped, None);
        assert_eq!(n.len(), 1);
        assert_eq!(n[0].key, "printjob:7");
        assert_eq!(n[0].title, "Couldn't print “a & b.pdf”");
        assert_eq!(n[0].body, "Office &lt;1&gt;: It couldn't be prepared for this printer. Settings → Printers has it.");
        assert!(told.news(&stopped, None).is_empty());
        // (tried again: it goes; failed for good: said, once)
        assert_eq!(told.news(&st("printing", false, "", json!([doc(7, "printing", true)]), json!([])), None)[0].over, "remove");
        let failed = st("idle", false, "", json!([]), json!([doc(7, "failed", true)]));
        assert_eq!(told.news(&failed, None).len(), 1);
        assert!(told.news(&failed, None).is_empty());
    }

    #[test]
    fn what_was_so_before_the_shell_is_only_learned() {
        let mut told = Told::default();
        let old = st("stopped", false, "", json!([doc(1, "waiting", true)]), json!([doc(2, "failed", true)]));
        assert!(told.news(&old, Some(500)).is_empty());
        assert!(told.news(&old, None).is_empty());
        // (CUPS was asleep and its first answer has a document of now)
        let mut told = Told::default();
        let mut new = old.clone();
        new["failed"][0]["at"] = json!(600);
        let n = told.news(&new, Some(500));
        assert_eq!((n.len(), n[0].key.as_str()), (1, "printjob:2"));
    }

    #[test]
    fn cups_is_left_to_sleep() {
        assert!(!due(false, false, false, true, u64::MAX));
        assert!(due(false, true, true, false, 0));
        assert!(due(false, true, false, true, 0));
        // (past CUPS' 60 s idle time before it's asked again)
        assert!(!due(false, true, false, false, 60_000));
        assert!(due(false, true, false, false, IDLE_ASK));
        assert!(due(true, false, false, false, 0));
        let d = std::env::temp_dir().join(format!("tessera-cups-{}", std::process::id()));
        assert!(!cups_running(&d));
        std::fs::create_dir_all(d.join("sys/fs/cgroup/system.slice/system-cups.slice/cups.service")).unwrap();
        assert!(cups_running(&d));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn arguments_stay_values() {
        assert_eq!(arguments("add", &[json!("ipp://p.local:631/ipp/print"), json!(""), json!("--x; rm"), json!("")]).unwrap()[3], "--name=--x; rm");
        assert_eq!(arguments("cancel", &[json!(12)]).unwrap(), ["cancel", "12"]);
        assert!(arguments("remove", &[json!("-x")]).is_none());
        assert!(arguments("remove", &[]).is_none());
        assert!(arguments("sh", &[json!("x")]).is_none());
    }
}
