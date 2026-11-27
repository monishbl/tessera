//! The one executor of the shared action schema (tessera_core::services::ai::
//! tools::Action): what each allowed action does, through the shell's own
//! services (timers, apps, spaces, sound, Focus…). No shell commands. The
//! policy (what asks first) is decided before this runs (tools::decide).
//!
//! Most answer at once (`Out::Now`); the web's two (a search, a page read)
//! run tessera-web --render out of sight on a thread and answer later.

use serde_json::{json, Value};
use std::io::BufRead;
use std::time::{Duration, Instant};
use tessera_core::host::Host;
use tessera_core::services::ai::tools::{site, Action, Day, Volume, When};

/// What a tool gave: the text the model reads, the links the card shows
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Got {
    pub text: String,
    pub links: Vec<(String, String)>,
    pub ok: bool,
}

impl Got {
    pub fn ok(text: impl Into<String>) -> Got {
        Got { text: text.into(), links: Vec::new(), ok: true }
    }
    pub fn fail(text: impl Into<String>) -> Got {
        Got { text: text.into(), links: Vec::new(), ok: false }
    }
}

pub enum Out {
    Now(Got),
    /// a thread answers (Inner::ToolDone with this request's number)
    Later,
}

/// The longest page text the model is given (a small model's context is short)
pub const PAGE_MOST: usize = 6000;
/// Search results given
pub const RESULTS: usize = 5;
/// A web render that hasn't answered by then is given up on
const WEB_TIMEOUT: Duration = Duration::from_secs(25);

/// Run `a` (allowed already). `done` takes a later answer.
pub fn run(h: &mut Host, a: &Action, done: impl FnOnce(Got) + Send + 'static) -> Out {
    match a {
        Action::WebSearch { query } => {
            let cfg = h.cfg().clone();
            let engine = tessera_core::weblink::search::engine(&cfg).to_string();
            let url = tessera_core::weblink::search::url(&cfg, query);
            std::thread::spawn(move || done(web_search(&engine, &url)));
            Out::Later
        }
        Action::ReadPage { url } => {
            let url = url.clone();
            std::thread::spawn(move || done(read_page(&url)));
            Out::Later
        }
        Action::Timer { seconds, label } => {
            h.ask("alarms.addTimer", json!([seconds, label]));
            Out::Now(Got::ok(format!("A {} timer is running.", human_secs(*seconds))))
        }
        Action::Reminder { text, when } => {
            let now = tessera_core::util::now_ms();
            let at = reminder_at(*when, now);
            h.ask("alarms.addAlarm", json!([at, text]));
            let t = tessera_core::services::calendar::local(at);
            let day = if tessera_core::services::calendar::day_bounds(now).1 <= at { " tomorrow" } else { "" };
            Out::Now(Got::ok(format!("Reminder set for {}:{:02}{day}: {text}", t.h, t.mi)))
        }
        Action::OpenApp { name } => match find_app(h, name) {
            Some((id, label)) => {
                h.ask("apps.launch", json!([id]));
                Out::Now(Got::ok(format!("Opened {label}.")))
            }
            None => Out::Now(Got::fail(format!("There's no app called {name} on this computer."))),
        },
        Action::CloseApp { name } => match find_app(h, name) {
            Some((id, label)) => {
                h.ask("apps.quit", json!([id]));
                Out::Now(Got::ok(format!("Closed {label}.")))
            }
            None => Out::Now(Got::fail(format!("There's no app called {name} open."))),
        },
        // (the dynamic spaces' planner: what Super+N and Super+Shift+N do)
        Action::GoToSpace { number } => {
            h.ask("wm", json!(["spaces.key", "focus", number.to_string()]));
            Out::Now(Got::ok(format!("On space {number}.")))
        }
        Action::MoveWindow { space } => {
            h.ask("wm", json!(["spaces.key", "move", space.to_string()]));
            Out::Now(Got::ok(format!("Moved the front window to space {space}.")))
        }
        Action::SetVolume(v) => Out::Now(volume(h, *v)),
        Action::SetBrightness { percent } => {
            let present = h.st.shell.get::<tessera_core::services::brightness::Backlight>().is_some_and(|b| b.present);
            if !present {
                return Out::Now(Got::fail("This screen's brightness can't be changed here."));
            }
            tessera_core::services::brightness::set(*percent as f64 / 100.0);
            h.tell("osd", json!({"key": "brightness"}));
            Out::Now(Got::ok(format!("Brightness is {percent}%.")))
        }
        Action::DoNotDisturb { on, minutes } => {
            if *on {
                h.ask("focus.activate", json!(["dnd", minutes, false]));
                Out::Now(Got::ok(if *minutes > 0 { format!("Do Not Disturb is on for {minutes} min.") } else { "Do Not Disturb is on.".into() }))
            } else {
                h.ask("focus.deactivate", json!([]));
                Out::Now(Got::ok("Do Not Disturb is off."))
            }
        }
        Action::Weather => Out::Now(weather(h)),
        Action::Calendar(day) => Out::Now(calendar(h, day)),
        Action::ReadClipboard => {
            std::thread::spawn(move || {
                let got = match tessera_core::paste::read_text(Instant::now() + Duration::from_secs(2)) {
                    Some(tessera_core::paste::Got::Text(t)) if !t.trim().is_empty() => Got::ok(cut(&t, PAGE_MOST)),
                    _ => Got::fail("There's no text on the clipboard."),
                };
                done(got);
            });
            Out::Later
        }
        Action::Setting { which, on } => Out::Now(setting(h, which, *on)),
        Action::CancelTimer => {
            let next = h.state("alarms")["next"].clone();
            match next["id"].as_str() {
                Some(id) if !id.is_empty() => {
                    h.ask("alarms.cancel", json!([id]));
                    let label = next["label"].as_str().unwrap_or("");
                    Out::Now(Got::ok(if label.is_empty() { "Cancelled the next timer.".to_string() } else { format!("Cancelled: {label}.") }))
                }
                _ => Out::Now(Got::fail("There's no timer or reminder to cancel.")),
            }
        }
    }
}

fn human_secs(s: i64) -> String {
    if s >= 3600 && s % 3600 == 0 {
        format!("{}-hour", s / 3600)
    } else if s >= 60 && s % 60 == 0 {
        format!("{}-minute", s / 60)
    } else if s < 60 {
        format!("{s}-second")
    } else {
        format!("{}:{:02}", s / 60, s % 60)
    }
}

/// When a reminder goes off, in ms: at h:m today, or tomorrow once that's past
pub fn reminder_at(when: When, now: i64) -> i64 {
    use tessera_core::services::calendar::{local, make};
    match when {
        When::InMinutes(m) => now + m * 60_000,
        When::At(hh, mm) => {
            let t = local(now);
            let today = make(t.y, t.mo, t.d, hh as i32, mm as i32, 0);
            if today > now {
                today
            } else {
                make(t.y, t.mo, t.d + 1, hh as i32, mm as i32, 0)
            }
        }
    }
}

/// An app by what you called it: (its desktop id, its name)
fn find_app(h: &Host, name: &str) -> Option<(String, String)> {
    let apps = h.st.shell.get::<tessera_core::services::apps::Apps>()?;
    let list: Vec<(&str, &str, &str)> = apps.entries.iter().filter(|e| !e.no_display).map(|e| (e.id.as_str(), e.name.as_str(), e.generic_name.as_str())).collect();
    pick_app(&list, name).map(|(id, n)| (id.to_string(), n.to_string()))
}

/// The best match: the name exactly, then a name starting with it, then
/// one containing it, then the id or the generic name containing it
pub fn pick_app<'a>(list: &[(&'a str, &'a str, &'a str)], want: &str) -> Option<(&'a str, &'a str)> {
    let w = want.trim().to_lowercase();
    if w.is_empty() {
        return None;
    }
    let by = |f: &dyn Fn(&(&str, &str, &str)) -> bool| list.iter().find(|e| f(e)).map(|e| (e.0, e.1));
    by(&|e| e.1.to_lowercase() == w)
        .or_else(|| by(&|e| e.1.to_lowercase().starts_with(&w)))
        .or_else(|| by(&|e| e.1.to_lowercase().contains(&w)))
        .or_else(|| by(&|e| e.0.to_lowercase().contains(&w.replace(' ', ""))))
        .or_else(|| by(&|e| !e.2.is_empty() && e.2.to_lowercase().contains(&w)))
}

fn volume(h: &mut Host, v: Volume) -> Got {
    use tessera_core::services::audio::{send, Cmd, Sound};
    let Some(dev) = h.st.shell.get::<Sound>().and_then(|s| s.sink().cloned()) else { return Got::fail("There's no sound output.") };
    let ch = dev.channels.max(1);
    let set = |vol: f64| {
        if dev.muted {
            send(Cmd::SinkMute { index: dev.index, muted: false });
        }
        send(Cmd::SinkVolume { index: dev.index, channels: ch, volume: vol.clamp(0.0, 1.0) });
    };
    let said = match v {
        Volume::Set(p) => {
            set(p as f64 / 100.0);
            format!("The volume is {p}%.")
        }
        Volume::Up | Volume::Down => {
            let to = (dev.volume + if v == Volume::Up { 0.1 } else { -0.1 }).clamp(0.0, 1.0);
            set(to);
            format!("The volume is {}%.", (to * 100.0).round())
        }
        Volume::Mute => {
            send(Cmd::SinkMute { index: dev.index, muted: true });
            "The sound is muted.".into()
        }
        Volume::Unmute => {
            send(Cmd::SinkMute { index: dev.index, muted: false });
            "The sound is on.".into()
        }
    };
    h.tell("osd", json!({"key": "volume"}));
    Got::ok(said)
}

fn weather(h: &Host) -> Got {
    if !tessera_core::services::weather::enabled(h.cfg()) {
        return Got::fail("Weather is turned off in Settings.");
    }
    let Some(w) = h.st.shell.get::<tessera_core::services::weather::Weather>().filter(|w| w.ready) else {
        return Got::fail("The weather isn't available right now.");
    };
    let unit = if tessera_core::services::weather::settings(h.cfg()).1 { "°C" } else { "°F" };
    let mut s = format!("{}: {}{unit}, {}. Feels like {}{unit}. High {}{unit}, low {}{unit}. Chance of rain {}%.", w.place, w.temp, w.condition, w.feels_like, w.high, w.low, w.rain_chance);
    let next: Vec<String> = w.hourly.iter().take(6).map(|x| format!("{}:00 {}{unit} rain {}%", x.hour, x.temp, x.rain)).collect();
    if !next.is_empty() {
        s += &format!(" Next hours: {}.", next.join(", "));
    }
    Got::ok(s)
}

fn calendar(h: &Host, day: &Day) -> Got {
    use tessera_core::services::calendar::{day_bounds, local, make, Calendar};
    let now = tessera_core::util::now_ms();
    let at = match day {
        Day::Today => now,
        Day::Tomorrow => {
            let t = local(now);
            make(t.y, t.mo, t.d + 1, 12, 0, 0)
        }
        Day::Date(y, m, d) => make(*y, m - 1, *d, 12, 0, 0),
    };
    let (from, to) = day_bounds(at);
    let Some(c) = h.st.shell.get::<Calendar>() else { return Got::fail("The calendar isn't available right now.") };
    let list = c.between(from, to);
    let t = local(from);
    let head = format!("{:04}-{:02}-{:02}", t.y, t.mo + 1, t.d);
    if list.is_empty() {
        return Got::ok(format!("{head}: nothing on the calendar."));
    }
    let rows: Vec<String> = list
        .iter()
        .take(20)
        .map(|e| {
            let place = if e.location.is_empty() { String::new() } else { format!(" ({})", cut(&e.location, 80)) };
            if e.all_day {
                format!("All day: {}{place}", cut(&e.title, 120))
            } else {
                let (a, b) = (local(e.start), local(e.end.max(e.start)));
                format!("{}:{:02}–{}:{:02} {}{place}", a.h, a.mi, b.h, b.mi, cut(&e.title, 120))
            }
        })
        .collect();
    Got::ok(format!("{head}:\n{}", rows.join("\n")))
}

fn setting(h: &mut Host, which: &str, on: bool) -> Got {
    use tessera_core::services::radio::{toggle, Radio};
    let name = match which {
        "dark_mode" => {
            if h.st.shell.look.dark != on {
                h.ask("system.toggleDarkMode", json!([]));
            }
            "Dark mode"
        }
        "wifi" => {
            toggle(Radio::Wifi, on);
            "Wi-Fi"
        }
        "bluetooth" => {
            toggle(Radio::Bluetooth, on);
            "Bluetooth"
        }
        "keep_awake" => {
            h.ask("system.setKeepAwake", json!([on, 0]));
            "Keep awake"
        }
        "night_light" => {
            h.ask("system.set", json!(["nightLight", on]));
            "Night light"
        }
        _ => return Got::fail("That setting can't be changed from here."),
    };
    Got::ok(format!("{name} is {}.", if on { "on" } else { "off" }))
}

/// Text cut to `most` characters, on a word where it can
pub fn cut(s: &str, most: usize) -> String {
    let s = s.trim();
    if s.chars().count() <= most {
        return s.to_string();
    }
    let mut out: String = s.chars().take(most).collect();
    if let Some(i) = out.rfind(char::is_whitespace).filter(|i| *i > most / 2) {
        out.truncate(i);
    }
    out.push('…');
    out
}

/// Blank lines and runs of spaces squeezed (a page's text, for the model)
pub fn squeeze(s: &str) -> String {
    let mut out = String::new();
    let mut blank = 0;
    for l in s.lines() {
        let l = l.split_whitespace().collect::<Vec<_>>().join(" ");
        if l.is_empty() {
            blank += 1;
            continue;
        }
        if !out.is_empty() {
            out.push_str(if blank > 0 { "\n\n" } else { "\n" });
        }
        blank = 0;
        out.push_str(&l);
    }
    out
}

// ── The web, out of sight (tessera-web --render) ───────────────────────

/// What a render said
enum Rendered {
    Done { links: Option<String>, text: Option<String> },
    Blocked,
    Failed(String),
}

static RUNS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

fn render(url: &str, selector: Option<&str>) -> Rendered {
    if tessera_core::weblink::bin().is_none() {
        return Rendered::Failed("The quick-look browser (tessera-web) isn't installed.".into());
    }
    let n = RUNS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let dir = std::path::PathBuf::from(std::env::var("XDG_RUNTIME_DIR").unwrap_or_else(|_| "/tmp".into())).join("tessera-assistant").join(format!("{}-{n}", std::process::id()));
    let _ = std::fs::create_dir_all(&dir);
    let mut args = vec!["--render".to_string(), url.to_string(), "--out".into(), dir.to_string_lossy().into_owned(), "--width".into(), "1024".into(), "--height".into(), "2400".into()];
    if let Some(s) = selector {
        args.push("--selector".into());
        args.push(s.into());
    }
    let mut child = match tessera_core::weblink::spawn_render(&args) {
        Ok(c) => c,
        Err(e) => return Rendered::Failed(format!("The page couldn't be opened: {e}")),
    };
    // (a render that hangs is stopped: it never holds the assistant)
    let pid = child.id() as i32;
    let finished = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    {
        let f = finished.clone();
        std::thread::spawn(move || {
            let until = Instant::now() + WEB_TIMEOUT;
            while Instant::now() < until {
                if f.load(std::sync::atomic::Ordering::Relaxed) {
                    return;
                }
                std::thread::sleep(Duration::from_millis(200));
            }
            unsafe { libc::kill(pid, libc::SIGTERM) };
        });
    }
    let mut out = Rendered::Failed("The page didn't load in time.".into());
    if let Some(stdout) = child.stdout.take() {
        for line in std::io::BufReader::new(stdout).lines().map_while(Result::ok) {
            let v: Value = serde_json::from_str(&line).unwrap_or(Value::Null);
            match v["event"].as_str() {
                Some("rendered") => {
                    let s = |k: &str| v[k].as_str().map(String::from);
                    out = Rendered::Done { links: s("links"), text: s("text") };
                    break;
                }
                Some("blocked") => {
                    out = Rendered::Blocked;
                    break;
                }
                Some("error") => {
                    out = Rendered::Failed(v["message"].as_str().unwrap_or("The page couldn't be read.").to_string());
                    break;
                }
                _ => {}
            }
        }
    }
    finished.store(true, std::sync::atomic::Ordering::Relaxed);
    let _ = child.kill();
    let _ = child.wait();
    // (what it read goes with the answer: nothing kept)
    let read = |p: &Option<String>| p.as_ref().and_then(|p| std::fs::read_to_string(p).ok());
    let out = match out {
        Rendered::Done { links, text } => Rendered::Done { links: read(&links), text: read(&text) },
        o => o,
    };
    let _ = std::fs::remove_dir_all(&dir);
    out
}

/// A search's results from the engine's page (links.json: Google's carry
/// `result`, `url`, `snippet`); other engines: the page's text
pub fn results(links_json: &str) -> Vec<(String, String, String)> {
    let l: Vec<Value> = serde_json::from_str(links_json).unwrap_or_default();
    let mut seen = std::collections::HashSet::new();
    l.iter()
        .filter(|x| x["result"].as_bool() == Some(true))
        .filter_map(|x| {
            let url = x["url"].as_str().or_else(|| x["href"].as_str())?.to_string();
            if !tessera_core::services::ai::tools::web_link(&url) || !seen.insert(url.clone()) {
                return None;
            }
            Some((x["title"].as_str().unwrap_or("").to_string(), url, x["snippet"].as_str().unwrap_or("").to_string()))
        })
        .take(RESULTS)
        .collect()
}

fn web_search(engine: &str, url: &str) -> Got {
    let selector = (engine == "google").then_some("#center_col");
    match render(url, selector) {
        Rendered::Done { links, text } => {
            let found = results(links.as_deref().unwrap_or("[]"));
            if !found.is_empty() {
                let body: Vec<String> = found.iter().enumerate().map(|(i, (t, u, s))| format!("{}. {t}\n{u}\n{s}", i + 1)).collect();
                let mut g = Got::ok(body.join("\n\n"));
                g.links = found.into_iter().map(|(t, u, _)| (if t.is_empty() { site(&u) } else { t }, u)).collect();
                return g;
            }
            let t = squeeze(text.as_deref().unwrap_or(""));
            if t.is_empty() {
                return Got::fail("The search found nothing.");
            }
            let mut g = Got::ok(cut(&t, PAGE_MOST / 2));
            g.links = vec![("Search results".into(), url.to_string())];
            g
        }
        Rendered::Blocked => {
            let mut g = Got::fail("The search engine wants to check this is a person; the user can open the search in the browser.");
            g.links = vec![("Open the search".into(), url.to_string())];
            g
        }
        Rendered::Failed(e) => Got::fail(e),
    }
}

fn read_page(url: &str) -> Got {
    match render(url, None) {
        Rendered::Done { text, .. } => {
            let t = squeeze(text.as_deref().unwrap_or(""));
            let mut g = if t.is_empty() { Got::fail("The page has no text to read.") } else { Got::ok(cut(&t, PAGE_MOST)) };
            g.links = vec![(site(url), url.to_string())];
            g
        }
        Rendered::Blocked => Got::fail("The page wants to check this is a person."),
        Rendered::Failed(e) => Got::fail(e),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn apps_by_what_you_call_them() {
        let l = [("org.mozilla.firefox", "Firefox", "Web Browser"), ("org.kde.dolphin", "Dolphin", "File Manager"), ("kitty", "kitty", "Terminal"), ("org.gnome.Calculator", "Calculator", "")];
        assert_eq!(pick_app(&l, "firefox"), Some(("org.mozilla.firefox", "Firefox")));
        assert_eq!(pick_app(&l, "Calc"), Some(("org.gnome.Calculator", "Calculator")));
        assert_eq!(pick_app(&l, "file manager"), Some(("org.kde.dolphin", "Dolphin")));
        assert_eq!(pick_app(&l, "terminal"), Some(("kitty", "kitty")));
        assert_eq!(pick_app(&l, "photoshop"), None);
        assert_eq!(pick_app(&l, "  "), None);
    }

    #[test]
    fn reminders_go_off_later_never_before() {
        let now = tessera_core::services::calendar::make(2026, 10, 27, 18, 0, 0);
        assert_eq!(reminder_at(When::InMinutes(5), now), now + 300_000);
        let at = reminder_at(When::At(19, 30), now);
        assert_eq!(at - now, 90 * 60_000);
        // (past already today: tomorrow)
        let at = reminder_at(When::At(9, 0), now);
        assert!(at > now && at - now <= 24 * 3600_000);
        assert_eq!(tessera_core::services::calendar::local(at).h, 9);
    }

    #[test]
    fn text_cut_and_squeezed() {
        assert_eq!(cut("short", 10), "short");
        let c = cut("one two three four five six", 12);
        assert!(c.ends_with('…') && c.chars().count() <= 13);
        assert_eq!(squeeze("  a   b \n\n\n  c\n d  "), "a b\n\nc\nd");
    }

    #[test]
    fn search_results_from_the_page() {
        let j = r#"[{"href":"https://x.com","title":"nav"},{"result":true,"url":"https://a.org/1","title":"A","snippet":"aa"},{"result":true,"url":"https://a.org/1","title":"A again"},{"result":true,"url":"javascript:x","title":"bad"},{"result":true,"href":"https://b.org","title":"B"}]"#;
        let r = results(j);
        assert_eq!(r, vec![("A".into(), "https://a.org/1".into(), "aa".into()), ("B".into(), "https://b.org".into(), String::new())]);
        assert!(results("nope").is_empty());
    }
}
