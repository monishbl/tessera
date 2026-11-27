//! The one executor for voice_intent's allow-listed actions (voice
//! commands' and the island assistant's: one schema, one executor): each
//! Action becomes the host call the shell already has for it (the same ones
//! Spotlight's intents, the keys and Control Center use). Nothing here runs
//! a command line made from words: an app is started from its desktop entry,
//! a web search opens the search engine's page for the words.
//!
//! Callers decide when: `voice_intent::needs_confirm` first (one click or a
//! "yes"; the assistant also reads the clipboard only when you said so),
//! then `run` (voice) or `answer` (the assistant's model, which reads what
//! an action gives back).
//!
//!   resolve(h, &action)  the app named in it, as its desktop entry's name and
//!                        id (Err: no such app; the words may go to the assistant)
//!   run(h, &action)      do it (Err: why it couldn't)
//!   answer(h, &action, done)  the same for the model, with what it gives
//!                        back: a search's results, a page's words, the
//!                        weather, the calendar (the web's on a thread,
//!                        tessera-web --render out of sight: `done` hears it)

use super::voice_intent::{describe, find_app, sentence, site, Action};
use serde_json::{json, Value};
use std::io::BufRead;
use std::time::{Duration, Instant};
use tessera_core::host::Host;
use tessera_core::services::apps::Apps;

/// Names that mean Tessera's own Settings, not an app
fn is_settings(app: &str) -> bool {
    matches!(app.trim().to_lowercase().as_str(), "settings" | "system settings" | "tessera settings" | "preferences" | "system preferences")
}

/// An app's name as said → (its shown name, its entry id); Settings is ("Settings", "")
pub fn app_entry(h: &Host, said: &str) -> Option<(String, String)> {
    if is_settings(said) {
        return Some(("Settings".into(), String::new()));
    }
    let apps = h.st.shell.get::<Apps>()?;
    find_app(&apps.entries, said).map(|e| (e.name.clone(), e.id.clone()))
}

/// The action with its app's real name in it ("firefox" → "Firefox"), or
/// Err(the name as said) when there's no such app
pub fn resolve(h: &Host, a: &Action) -> Result<Action, String> {
    let named = |app: &str, f: fn(String) -> Action| -> Result<Action, String> { app_entry(h, app).map(|(name, _)| f(name)).ok_or_else(|| app.to_string()) };
    match a {
        Action::OpenApp { app } => named(app, |app| Action::OpenApp { app }),
        Action::SwitchApp { app } => named(app, |app| Action::SwitchApp { app }),
        Action::QuitApp { app } => named(app, |app| Action::QuitApp { app }),
        Action::CloseApp { app } if !app.is_empty() => named(app, |app| Action::CloseApp { app }),
        other => Ok(other.clone()),
    }
}

/// Do it now
pub fn run(h: &mut Host, a: &Action) -> Result<(), String> {
    let shortcut = |h: &mut Host, name: &str| h.ask("shortcut", json!([name]));
    let entry = |h: &Host, app: &str| app_entry(h, app).ok_or_else(|| format!("Couldn't find {app}"));
    match a {
        Action::OpenApp { app } | Action::SwitchApp { app } => {
            let (_, id) = entry(h, app)?;
            if id.is_empty() {
                h.ask("panels.openSettings", json!([]));
            } else {
                h.ask("apps.activateOrLaunch", json!([id]));
            }
        }
        Action::CloseApp { app } if app.is_empty() => tessera_core::services::hypr::dispatch("hl.dsp.window.close()"),
        Action::CloseApp { app } | Action::QuitApp { app } => {
            let (_, id) = entry(h, app)?;
            if id.is_empty() {
                h.ask("panels.closeOpen", json!([]));
            } else {
                h.ask("apps.quit", json!([id]));
            }
        }
        Action::GoSpace { n } => h.ask("spaces.key", json!(["focus", n.to_string()])),
        Action::MoveWindow { n } => h.ask("spaces.key", json!(["move", n.to_string()])),
        Action::Timer { secs, label } => h.ask("alarms.addTimer", json!([secs, label])),
        Action::Dnd { on: true, minutes } => h.ask("focus.activate", json!(["dnd", *minutes as i64 * 60_000, false])),
        Action::Dnd { on: false, .. } => h.ask("focus.deactivate", json!([])),
        Action::Wifi { on } => h.ask("network.setWifi", json!([on])),
        Action::Bluetooth { on } => h.ask("devices.setBluetooth", json!([on])),
        Action::Volume { level } => h.ask("audio.setVolume", json!([*level as f64 / 100.0])),
        Action::VolumeStep { up } => shortcut(h, if *up { "volumeUp" } else { "volumeDown" }),
        Action::Mute { on } => h.ask("audio.setMuted", json!([on])),
        Action::Brightness { level } => h.ask("brightness.set", json!([*level as f64 / 100.0])),
        Action::BrightnessStep { up } => shortcut(h, if *up { "brightnessUp" } else { "brightnessDown" }),
        Action::WebSearch { query } => {
            let cfg = h.cfg().clone();
            let q = query.clone();
            std::thread::spawn(move || {
                let url = tessera_core::weblink::search::url(&cfg, &q);
                tessera_core::weblink::open_with(&cfg, &url);
            });
        }
        Action::Lock => shortcut(h, "lock"),
        Action::Screenshot { area } => shortcut(h, if *area { "screenshotRegion" } else { "screenshotScreen" }),
        Action::Appearance { dark } => h.ask("system.setAppearance", json!([if *dark { "dark" } else { "light" }])),
        Action::Reminder { text, at, in_minutes } => {
            let when = reminder_at(*at, *in_minutes, tessera_core::util::now_ms());
            h.ask("alarms.addAlarm", json!([when, text]));
        }
        Action::CancelTimer => {
            let next = h.state("alarms")["next"].clone();
            match next["id"].as_str() {
                Some(id) if !id.is_empty() => h.ask("alarms.cancel", json!([id])),
                _ => return Err("There's no timer or reminder to cancel".into()),
            }
        }
        Action::KeepAwake { on } => h.ask("system.setKeepAwake", json!([on, 0])),
        Action::NightLight { on } => h.ask("system.set", json!(["nightLight", on])),
        // (what only reads: the assistant asks these through `answer`)
        Action::ReadPage { url } => tessera_core::weblink::open_quick(url),
        Action::Weather | Action::Calendar { .. } | Action::ReadClipboard => return Err("Ask the assistant".into()),
    }
    Ok(())
}


/// What an action gave the model: the text it reads, the links the card shows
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
    /// `done` hears it from a thread
    Later,
}

/// The longest page text the model is given (a small model's context is short)
pub const PAGE_MOST: usize = 6000;
/// Search results given
pub const RESULTS: usize = 5;
/// A web render that hasn't answered by then is given up on
const WEB_TIMEOUT: Duration = Duration::from_secs(25);

/// Run `a` for the assistant's model (allowed already: needs_confirm and
/// the clipboard's rule were asked): what reads gives its text back; what
/// does, `run`'s, said in a few words
pub fn answer(h: &mut Host, a: &Action, done: impl FnOnce(Got) + Send + 'static) -> Out {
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
        Action::Weather => Out::Now(weather(h)),
        Action::Calendar { day } => Out::Now(calendar(h, day)),
        // (a screenshot would have the island in it; voice takes it after the island goes)
        Action::Screenshot { .. } => Out::Now(Got::fail("Screenshots are taken with Print or by voice.")),
        other => {
            let a = match resolve(h, other) {
                Ok(a) => a,
                Err(name) => return Out::Now(Got::fail(format!("There's no app called {name} on this computer."))),
            };
            Out::Now(match run(h, &a) {
                Ok(()) => Got::ok(format!("Done: {}.", sentence(&describe(&a)))),
                Err(e) => Got::fail(e),
            })
        }
    }
}

/// When a reminder goes off, in ms: at h:m today (tomorrow once that's
/// past), else in some minutes
pub fn reminder_at(at: Option<(u32, u32)>, in_minutes: u32, now: i64) -> i64 {
    use tessera_core::services::calendar::{local, make};
    match at {
        None => now + in_minutes as i64 * 60_000,
        Some((hh, mm)) => {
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

fn calendar(h: &Host, day: &str) -> Got {
    use tessera_core::services::calendar::{day_bounds, local, make, Calendar};
    let now = tessera_core::util::now_ms();
    let p: Vec<i32> = day.split('-').filter_map(|x| x.parse().ok()).collect();
    let at = match (day, p.as_slice()) {
        ("tomorrow", _) => {
            let t = local(now);
            make(t.y, t.mo, t.d + 1, 12, 0, 0)
        }
        (_, [y, m, d]) => make(*y, m - 1, *d, 12, 0, 0),
        _ => now,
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
            if !super::voice_intent::web_link(&url) || !seen.insert(url.clone()) {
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
    fn settings_by_its_names() {
        for s in ["Settings", "system settings", " preferences "] {
            assert!(is_settings(s), "{s}");
        }
        assert!(!is_settings("firefox"));
    }

    #[test]
    fn reminders_go_off_later_never_before() {
        let now = tessera_core::services::calendar::make(2026, 10, 27, 18, 0, 0);
        assert_eq!(reminder_at(None, 5, now), now + 300_000);
        assert_eq!(reminder_at(Some((19, 30)), 0, now) - now, 90 * 60_000);
        // (past already today: tomorrow)
        let at = reminder_at(Some((9, 0)), 0, now);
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
