//! The weather, as shell/services/Weather.qml reads it: wttr.in's JSON (no
//! API key, no account) for Settings' location (empty: wttr.in guesses from
//! the address) in Settings' units, every 30 minutes and when either setting
//! changes (`refresh()`). A reading is a `Weather` (Msg::Data); a failed one
//! keeps the last good numbers and says why (`error`: "Offline" when there's
//! no connection, "Weather unavailable" otherwise), as the QML does.
//!
//! Asked only while something shows it (#320: wttr.in finds you by your
//! address when no place is set): Settings' Weather switch on, and the menu
//! bar's item, a desktop weather widget (or a widget stack) or Control
//! Center's weather control there (`wanted`). Otherwise nothing is fetched;
//! a settings change (`refresh()`) looks again. Today's card shows only then
//! too (`today_card`).
//!
//! TESSERA_WEATHER_URL points it somewhere else (a local file or a mock
//! server: anything curl reads), for the dev sandbox and tests.

use crate::Msg;
use smithay_client_toolkit::reexports::calloop::channel::Sender;
use std::sync::{mpsc, Mutex, OnceLock};
use std::time::Duration;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Hour {
    /// 0-23
    pub hour: u32,
    pub temp: i32,
    /// a Phosphor icon name (Weather.iconFor)
    pub icon: &'static str,
    /// chance of rain, %
    pub rain: i32,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Weather {
    pub ready: bool,
    pub error: String,
    pub place: String,
    pub temp: i32,
    pub feels_like: i32,
    pub high: i32,
    pub low: i32,
    pub condition: String,
    pub icon: &'static str,
    pub hourly: Vec<Hour>,
    /// today's highest chance of rain, %
    pub rain_chance: i32,
    /// minutes after midnight
    pub sunrise: i32,
    pub sunset: i32,
}

/// wttr.in / WWO weather codes -> Phosphor icons (Weather.iconFor)
pub fn icon_for(code: i32, night: bool) -> &'static str {
    match code {
        113 => if night { "moon-stars" } else { "sun" },
        116 => if night { "cloud-moon" } else { "cloud-sun" },
        119 | 122 => "cloud",
        143 | 248 | 260 => "cloud-fog",
        200 | 386 | 389 | 392 | 395 => "cloud-lightning",
        179 | 182 | 185 | 227 | 230 | 317 | 320 | 323 | 326 | 329 | 332 | 335 | 338 | 350 | 362 | 365 | 368 | 371 | 374 | 377 => "cloud-snow",
        _ => "cloud-rain",
    }
}

/// "06:42 AM" -> minutes after midnight
fn minutes(t: &str) -> Option<i32> {
    let t = t.trim();
    let (hm, ap) = t.rsplit_once(' ')?;
    let (h, m) = hm.split_once(':')?;
    let (h, m): (i32, i32) = (h.trim().parse().ok()?, m.trim().parse().ok()?);
    let pm = ap.eq_ignore_ascii_case("PM");
    if !pm && !ap.eq_ignore_ascii_case("AM") {
        return None;
    }
    Some((h % 12 + if pm { 12 } else { 0 }) * 60 + m)
}

/// wttr.in's `?format=j1` at a local time (`hour`, `minute`), in metric or
/// imperial; `place`: the location asked for. None when it isn't that JSON.
/// `daylight`: the sunrise and sunset to use when the answer has none.
pub fn parse(text: &str, hour: u32, minute: u32, metric: bool, place: &str, daylight: (i32, i32)) -> Option<Weather> {
    let j: serde_json::Value = serde_json::from_str(text).ok()?;
    let cur = j["current_condition"].get(0)?;
    let today = j["weather"].get(0)?;
    let n = |v: &serde_json::Value| -> Option<i32> {
        match v {
            serde_json::Value::String(s) => s.trim().parse::<f64>().ok().map(|f| f as i32),
            serde_json::Value::Number(x) => x.as_f64().map(|f| f as i32),
            _ => None,
        }
    };
    let pick = |o: &serde_json::Value, c: &str, f: &str| n(&o[if metric { c } else { f }]);
    let astro = &today["astronomy"][0];
    let (rise, set) = (astro["sunrise"].as_str().and_then(minutes), astro["sunset"].as_str().and_then(minutes));
    let (sunrise, sunset) = match (rise, set) {
        (Some(r), Some(s)) if s > r => (r, s),
        _ => daylight,
    };
    let now_min = (hour * 60 + minute) as i32;
    let night = now_min < sunrise || now_min >= sunset;
    let hours = today["hourly"].as_array()?;
    let at = |h: &serde_json::Value| n(&h["time"]).unwrap_or(0) / 100;
    // (today's from the hour before now, then tomorrow's: in the evening
    // today has one or none left)
    let tomorrow = j["weather"][1]["hourly"].as_array().map(|a| a.as_slice()).unwrap_or(&[]);
    let hourly = hours
        .iter()
        .filter(|h| at(h) >= hour as i32 - 1)
        .chain(tomorrow.iter())
        .take(5)
        .map(|h| {
            let hh = at(h);
            Hour { hour: hh.clamp(0, 23) as u32, temp: pick(h, "tempC", "tempF").unwrap_or(0), icon: icon_for(n(&h["weatherCode"]).unwrap_or(0), !(6..19).contains(&hh)), rain: n(&h["chanceofrain"]).unwrap_or(0) }
        })
        .collect();
    let area = j["nearest_area"][0]["areaName"][0]["value"].as_str().unwrap_or("");
    Some(Weather {
        ready: true,
        error: String::new(),
        place: if place.is_empty() { area.to_string() } else { place.to_string() },
        temp: pick(cur, "temp_C", "temp_F")?,
        feels_like: pick(cur, "FeelsLikeC", "FeelsLikeF").unwrap_or(0),
        high: pick(today, "maxtempC", "maxtempF").unwrap_or(0),
        low: pick(today, "mintempC", "mintempF").unwrap_or(0),
        condition: cur["weatherDesc"][0]["value"].as_str().unwrap_or("").trim().to_string(),
        icon: icon_for(n(&cur["weatherCode"]).unwrap_or(0), night),
        hourly,
        rain_chance: hours.iter().map(|h| n(&h["chanceofrain"]).unwrap_or(0)).max().unwrap_or(0).max(0),
        sunrise,
        sunset,
    })
}

/// encodeURIComponent
pub fn encode(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || b"-_.!~*'()".contains(&b) {
            out.push(b as char);
        } else {
            out += &format!("%{b:02X}");
        }
    }
    out
}

/// Settings' location and units (metric unless "imperial")
pub fn settings(cfg: &serde_json::Value) -> (String, bool) {
    (cfg["weather"]["location"].as_str().unwrap_or("").to_string(), cfg["weather"]["units"].as_str() != Some("imperial"))
}

/// Settings → Weather's switch (weather.enabled, on unless turned off): off,
/// nothing is asked of wttr.in and no weather shows (#320)
pub fn enabled(cfg: &serde_json::Value) -> bool {
    cfg["weather"]["enabled"].as_bool().unwrap_or(true)
}

/// Config.qml's desktop widgets, for a file that has none of its own
const DEFAULT_WIDGETS: [&str; 4] = ["clock:m:0:0", "weather:m:0:1", "calendar:s:0:2", "batteries:s:1:2"];

/// Something that shows the weather is on (besides Today, which follows
/// them): the menu bar's item, a desktop weather widget or a widget stack
/// (it can turn to the weather), Control Center's weather control
pub fn shown_somewhere(cfg: &serde_json::Value) -> bool {
    let bar = cfg["menubar"]["weather"].as_bool().unwrap_or(true);
    let desktop = kinds(&cfg["desktop"]["widgets"], &DEFAULT_WIDGETS).iter().any(|k| *k == "weather" || *k == "stack");
    // (Control Center's default layout has no weather control)
    let cc = kinds(&cfg["controlCenter"]["layout"], &[]).iter().any(|k| *k == "weather");
    bar || desktop || cc
}

/// The kinds in a "kind:…" list (`defaults` when the file has none)
fn kinds<'a>(list: &'a serde_json::Value, defaults: &[&'a str]) -> Vec<&'a str> {
    match list.as_array() {
        Some(a) => a.iter().filter_map(|e| e.as_str()).map(|e| e.split(':').next().unwrap_or("")).collect(),
        None => defaults.iter().map(|e| e.split(':').next().unwrap_or("")).collect(),
    }
}

/// Whether wttr.in is asked at all
pub fn wanted(cfg: &serde_json::Value) -> bool {
    enabled(cfg) && shown_somewhere(cfg)
}

/// Today's weather card: shown while the weather is wanted
pub fn today_card(cfg: &serde_json::Value) -> bool {
    wanted(cfg)
}

static POKE: OnceLock<Mutex<mpsc::Sender<()>>> = OnceLock::new();

/// Read it again now (the location or units changed)
pub fn refresh() {
    if let Some(p) = POKE.get().and_then(|p| p.lock().ok()) {
        let _ = p.send(());
    }
}

/// curl: (body, HTTP status; 0 when nothing answered)
fn fetch(url: &str) -> (String, u32) {
    let out = std::process::Command::new("curl").args(["-sL", "--max-time", "20", "-w", "\n%{http_code}", url]).stdin(std::process::Stdio::null()).stderr(std::process::Stdio::null()).output();
    // (1: curl itself is missing, not the network)
    let Ok(out) = out else { return (String::new(), 1) };
    let text = String::from_utf8_lossy(&out.stdout).into_owned();
    let (body, code) = text.rsplit_once('\n').unwrap_or(("", &text));
    // (a file: has no HTTP status, but read is read)
    let code = code.trim().parse().unwrap_or(0);
    let code = if code == 0 && out.status.success() && url.starts_with("file:") { 200 } else { code };
    (body.to_string(), code)
}

// ── The last good reading, kept for the next start ──────────────────────────
// wttr.in takes seconds to answer (5-6 s from a start, 17 Nov): until then the
// bar had no weather, and the reading's arrival (weather and daylight on the
// bus) redrew the bar ~6 s after the start. The last reading (XDG cache,
// weather.json) is said at once when it is fresh (FRESH_MS) for the same place
// and units; the fetch follows as always, and an unchanged answer changes
// nothing on screen. (A cache wiped: as before, the reading when it comes.)

/// A kept reading younger than this is said at the start (the service reads
/// every 30 minutes; battery saver every 2 hours)
pub const FRESH_MS: i64 = 2 * 3600 * 1000;

/// Every icon `icon_for` gives (a kept reading's names back as &'static str)
const ICONS: [&str; 9] = ["sun", "moon-stars", "cloud-sun", "cloud-moon", "cloud", "cloud-fog", "cloud-lightning", "cloud-snow", "cloud-rain"];

fn icon_named(name: &str) -> &'static str {
    ICONS.iter().copied().find(|i| *i == name).unwrap_or("cloud")
}

/// The kept reading
#[derive(Clone, Debug, PartialEq)]
pub struct Cached {
    pub age_ms: i64,
    /// Settings' location and units it was read for
    pub place: String,
    pub metric: bool,
    pub reading: Weather,
}

impl Cached {
    /// The reading to say at the start: fresh, for these settings
    pub fn fresh_for(&self, place: &str, metric: bool) -> Option<&Weather> {
        (self.age_ms < FRESH_MS && self.place == place && self.metric == metric && self.reading.ready).then_some(&self.reading)
    }
}

fn cache_file() -> std::path::PathBuf {
    crate::wallpaper::cache_dir().join("weather.json")
}

fn to_json(place: &str, metric: bool, at_ms: i64, w: &Weather) -> serde_json::Value {
    serde_json::json!({
        "at": at_ms, "place": place, "metric": metric,
        "reading": {
            "place": w.place, "temp": w.temp, "feelsLike": w.feels_like, "high": w.high, "low": w.low,
            "condition": w.condition, "icon": w.icon, "rainChance": w.rain_chance, "sunrise": w.sunrise, "sunset": w.sunset,
            "hourly": w.hourly.iter().map(|h| serde_json::json!({"hour": h.hour, "temp": h.temp, "icon": h.icon, "rain": h.rain})).collect::<Vec<_>>(),
        }
    })
}

fn from_json(v: &serde_json::Value, now_ms: i64) -> Option<Cached> {
    let r = &v["reading"];
    let i = |x: &serde_json::Value| x.as_i64().map(|n| n as i32);
    let at = v["at"].as_i64()?;
    let reading = Weather {
        ready: true,
        error: String::new(),
        place: r["place"].as_str()?.to_string(),
        temp: i(&r["temp"])?,
        feels_like: i(&r["feelsLike"]).unwrap_or(0),
        high: i(&r["high"]).unwrap_or(0),
        low: i(&r["low"]).unwrap_or(0),
        condition: r["condition"].as_str().unwrap_or("").to_string(),
        icon: icon_named(r["icon"].as_str().unwrap_or("")),
        hourly: r["hourly"]
            .as_array()
            .map(|a| {
                a.iter()
                    .map(|h| Hour { hour: h["hour"].as_u64().unwrap_or(0).min(23) as u32, temp: i(&h["temp"]).unwrap_or(0), icon: icon_named(h["icon"].as_str().unwrap_or("")), rain: i(&h["rain"]).unwrap_or(0) })
                    .collect()
            })
            .unwrap_or_default(),
        rain_chance: i(&r["rainChance"]).unwrap_or(0),
        sunrise: i(&r["sunrise"]).unwrap_or(-1),
        sunset: i(&r["sunset"]).unwrap_or(-1),
    };
    // (a clock set back: as good as new; one far ahead of it: too old)
    Some(Cached { age_ms: (now_ms - at).max(0), place: v["place"].as_str()?.to_string(), metric: v["metric"].as_bool()?, reading })
}

/// The kept reading, if there is one
pub fn cached() -> Option<Cached> {
    let text = std::fs::read_to_string(cache_file()).ok()?;
    from_json(&serde_json::from_str(&text).ok()?, crate::util::now_ms())
}

fn keep(place: &str, metric: bool, w: &Weather) {
    let path = cache_file();
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let _ = crate::util::write_atomic(&path, to_json(place, metric, crate::util::now_ms(), w).to_string().as_bytes());
}

/// How long until the next fetch, after `offline` fetches in a row that
/// nothing answered: 30 minutes normally; soon while offline (a start before
/// Wi-Fi is up said "Offline" for half an hour; 24 Dec), every 5 minutes at
/// the least often
fn wait_after(offline: u32) -> Duration {
    match offline {
        0 => Duration::from_secs(30 * 60),
        n => Duration::from_secs(60 * n.min(5) as u64),
    }
}

pub fn spawn(tx: Sender<Msg>) {
    let (ptx, prx) = mpsc::channel();
    let _ = POKE.set(Mutex::new(ptx));
    std::thread::spawn(move || {
        let mut last = Weather { icon: "cloud", sunrise: 390, sunset: 1110, ..Default::default() };
        // (the last start's reading, at once, while wttr.in is asked)
        {
            let cfg = crate::theme::read_json();
            let (place, metric) = settings(&cfg);
            if let Some(w) = cached().as_ref().filter(|_| wanted(&cfg)).and_then(|c| c.fresh_for(&place, metric)) {
                last = w.clone();
                if tx.send(Msg::Data(Box::new(last.clone()))).is_err() {
                    return;
                }
            }
        }
        let mut offline = 0u32;
        loop {
            let cfg = crate::theme::read_json();
            // (nothing shows it: nothing is asked; a settings change looks again)
            if !wanted(&cfg) {
                if last.ready {
                    last = Weather { icon: "cloud", sunrise: last.sunrise, sunset: last.sunset, ..Default::default() };
                    if tx.send(Msg::Data(Box::new(last.clone()))).is_err() {
                        return;
                    }
                }
                match prx.recv() {
                    Ok(()) => continue,
                    Err(_) => return,
                }
            }
            let (place, metric) = settings(&cfg);
            let url = crate::env::var("WEATHER_URL").filter(|u| !u.is_empty()).unwrap_or_else(|| format!("https://wttr.in/{}?format=j1", encode(&place)));
            let (body, code) = fetch(&url);
            offline = if code == 0 { offline.saturating_add(1) } else { 0 };
            let t = crate::services::calendar::local(crate::util::now_ms());
            if code != 200 {
                last.error = match code {
                    0 => "Offline".into(),
                    1 => "Weather needs curl".into(),
                    _ => "Weather unavailable".into(),
                };
            } else {
                match parse(&body, t.h as u32, t.mi as u32, metric, &place, (last.sunrise, last.sunset)) {
                    Some(w) => {
                        keep(&place, metric, &w);
                        last = w;
                    }
                    None => last.error = "Weather unavailable".into(),
                }
            }
            if tx.send(Msg::Data(Box::new(last.clone()))).is_err() {
                return;
            }
            // every 30 minutes (sooner while offline), or at once when asked (settings changed)
            // (battery saver: every 2 hours, saver.rs)
            match prx.recv_timeout(crate::saver::stretch(wait_after(offline))) {
                Ok(()) | Err(mpsc::RecvTimeoutError::Timeout) => {}
                Err(mpsc::RecvTimeoutError::Disconnected) => return,
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn offline_is_tried_again_soon() {
        let mins = |n| wait_after(n).as_secs() / 60;
        assert_eq!([mins(0), mins(1), mins(2), mins(5), mins(400)], [30, 1, 2, 5, 5]);
    }

    #[test]
    fn asked_only_while_something_shows_it() {
        use serde_json::json;
        // (the defaults: the bar's item and the desktop's weather widget)
        assert!(wanted(&json!({})));
        assert!(!wanted(&json!({"weather": {"enabled": false}})));
        let none = json!({"menubar": {"weather": false}, "desktop": {"widgets": ["clock:m:0:0", "calendar:s:0:2"]}});
        assert!(!wanted(&none));
        assert!(!today_card(&none));
        // the desktop's widget, a stack, or Control Center's control is enough
        assert!(wanted(&json!({"menubar": {"weather": false}, "desktop": {"widgets": ["weather:s:0:0"]}})));
        assert!(wanted(&json!({"menubar": {"weather": false}, "desktop": {"widgets": ["stack:m:1:1"]}})));
        assert!(wanted(&json!({"menubar": {"weather": false}, "desktop": {"widgets": []}, "controlCenter": {"layout": ["wifi:2x1", "weather:2x1"]}})));
        assert!(!wanted(&json!({"menubar": {"weather": false}, "desktop": {"widgets": []}})));
        // the switch wins over all of them
        assert!(!wanted(&json!({"weather": {"enabled": false}, "menubar": {"weather": true}})));
    }

    const J1: &str = r#"{"current_condition":[{"temp_C":"11","temp_F":"52","FeelsLikeC":"9","FeelsLikeF":"48","weatherCode":"116","weatherDesc":[{"value":"Partly cloudy "}]}],
"nearest_area":[{"areaName":[{"value":"Lyon"}]}],
"weather":[{"maxtempC":"14","maxtempF":"57","mintempC":"6","mintempF":"43","astronomy":[{"sunrise":"07:31 AM","sunset":"05:21 PM"}],
"hourly":[{"time":"0","tempC":"7","tempF":"45","weatherCode":"113","chanceofrain":"0"},{"time":"300","tempC":"6","tempF":"43","weatherCode":"113","chanceofrain":"0"},
{"time":"600","tempC":"6","tempF":"43","weatherCode":"122","chanceofrain":"10"},{"time":"900","tempC":"9","tempF":"48","weatherCode":"116","chanceofrain":"20"},
{"time":"1200","tempC":"13","tempF":"55","weatherCode":"296","chanceofrain":"64"},{"time":"1500","tempC":"14","tempF":"57","weatherCode":"116","chanceofrain":"5"},
{"time":"1800","tempC":"11","tempF":"52","weatherCode":"113","chanceofrain":"0"},{"time":"2100","tempC":"8","tempF":"46","weatherCode":"113","chanceofrain":"0"}]}]}"#;

    #[test]
    fn a_reading_from_wttr() {
        let w = parse(J1, 10, 15, true, "", (390, 1110)).unwrap();
        assert_eq!((w.temp, w.high, w.low, w.rain_chance), (11, 14, 6, 64));
        assert_eq!((w.condition.as_str(), w.icon, w.place.as_str()), ("Partly cloudy", "cloud-sun", "Lyon"));
        assert_eq!((w.sunrise, w.sunset), (451, 1041));
        // from the hour before now, five of them; night icons after 19:00
        assert_eq!(w.hourly.iter().map(|h| h.hour).collect::<Vec<_>>(), vec![9, 12, 15, 18, 21]);
        assert_eq!(w.hourly[1].icon, "cloud-rain");
        assert_eq!(w.hourly[4].icon, "moon-stars");
        let f = parse(J1, 20, 0, false, "Paris", (390, 1110)).unwrap();
        assert_eq!((f.temp, f.icon, f.place.as_str()), (52, "cloud-moon", "Paris"));
        assert_eq!(f.hourly.len(), 1);
        assert!(parse("<html>", 10, 0, true, "", (390, 1110)).is_none());
        // with tomorrow's in the answer: the evening goes on into it (audit #859)
        let mut v: serde_json::Value = serde_json::from_str(J1).unwrap();
        let day = v["weather"][0].clone();
        v["weather"].as_array_mut().unwrap().push(day);
        let e = parse(&v.to_string(), 20, 0, true, "", (390, 1110)).unwrap();
        assert_eq!(e.hourly.iter().map(|h| h.hour).collect::<Vec<_>>(), vec![21, 0, 3, 6, 9]);
    }

    #[test]
    fn a_kept_reading_comes_back_the_same() {
        let w = parse(J1, 10, 15, true, "", (390, 1110)).unwrap();
        let v = to_json("", true, 1_000, &w);
        let c = from_json(&serde_json::from_str(&v.to_string()).unwrap(), 1_000 + 60_000).unwrap();
        assert_eq!(c.reading, w);
        assert_eq!(c.age_ms, 60_000);
        // said at the start only while fresh, for the same place and units
        assert_eq!(c.fresh_for("", true), Some(&w));
        assert_eq!(c.fresh_for("", false), None);
        assert_eq!(c.fresh_for("Oslo", true), None);
        assert_eq!(from_json(&v, 1_000 + FRESH_MS).unwrap().fresh_for("", true), None);
        // an icon it doesn't know: a cloud
        assert_eq!(icon_named("rainbow"), "cloud");
        assert!(from_json(&serde_json::json!({"at": 1}), 2).is_none());
    }

    #[test]
    fn locations_in_the_link() {
        assert_eq!(encode("São Paulo"), "S%C3%A3o%20Paulo");
        assert_eq!(encode(""), "");
        assert_eq!(settings(&serde_json::json!({"weather": {"units": "imperial", "location": "Oslo"}})), ("Oslo".into(), false));
        assert!(settings(&serde_json::Value::Null).1);
        assert_eq!(minutes("12:05 AM"), Some(5));
        assert_eq!(minutes("12:05 PM"), Some(725));
    }
}
