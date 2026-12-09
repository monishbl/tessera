//! The system's snapshots, listed (Settings → Software Update → Snapshots):
//! read only. Nothing here takes, deletes or goes back to a snapshot; the
//! page hands that to Btrfs Assistant.
//!
//! Snapper lists them for you when its root config lets you
//! (ALLOW_USERS/ALLOW_GROUPS); else, and always for Timeshift (root's only),
//! the root helper's `snapshots list` (without a password for an
//! administrator at this computer: 49-tessera.rules), which answers with
//! the same entries already read ({"tool", "snapshots": […]}).
//!
//! Then each pair snap-pac takes around a pacman run (pre, post) is one
//! entry, said in words ("System update: 242 packages"), newest first.

use serde_json::Value;

/// One snapshot as the tools list it
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Snap {
    pub number: i64,
    /// "2026-12-09 10:30:01" (local time), "" when unknown
    pub date: String,
    pub description: String,
    /// "single", "pre" or "post"
    pub kind: String,
    /// a post's pre
    pub pre: Option<i64>,
    /// snapper's cleanup ("number", "timeline", "")
    pub cleanup: String,
    /// userdata important=yes (snap-pac's for the kernel and the like)
    pub important: bool,
    /// timeshift's tags (O B H D W M)
    pub tags: String,
}

/// What a list said: its tool and its snapshots (without snapper's 0, the system now)
pub fn parse(text: &str) -> Result<(String, Vec<Snap>), String> {
    let v: Value = serde_json::from_str(text.trim()).map_err(|e| format!("the list couldn't be read ({e})"))?;
    // (the root helper's: already read, with its tool)
    if let Some(list) = v["snapshots"].as_array() {
        let tool = v["tool"].as_str().unwrap_or("snapper").to_string();
        return Ok((tool, list.iter().filter_map(snap_of).collect()));
    }
    // (snapper --jsonout list: {"root": […]}, a config's name over its list)
    let rows = v.get("root").and_then(Value::as_array).or_else(|| v.as_object().and_then(|o| o.values().find_map(Value::as_array)));
    match rows {
        Some(r) => Ok(("snapper".into(), r.iter().filter_map(snap_of).collect())),
        None => Err("the list wasn't snapper's".into()),
    }
}

fn snap_of(r: &Value) -> Option<Snap> {
    let number = r["number"].as_i64().filter(|n| *n > 0)?;
    let pre = r.get("pre").or_else(|| r.get("pre-number")).or_else(|| r.get("pre_number")).and_then(Value::as_i64);
    let kind = match r["type"].as_str() {
        Some(k @ ("single" | "pre" | "post")) => k.to_string(),
        _ if pre.is_some() => "post".into(),
        _ => "single".into(),
    };
    let important = match &r["userdata"] {
        Value::Object(o) => o.get("important").and_then(Value::as_str).is_some_and(|x| x == "yes"),
        Value::String(s) => s.split(',').any(|kv| kv.trim() == "important=yes"),
        _ => false,
    };
    let text = |k: &str| r[k].as_str().unwrap_or("").to_string();
    Some(Snap { number, date: text("date"), description: text("description"), pre: if kind == "post" { pre } else { None }, kind, cleanup: text("cleanup"), important, tags: text("tags") })
}

/// One line of the page: a snapshot, or a pre/post pair as one
#[derive(Debug, Clone, PartialEq)]
pub struct Entry {
    /// "2026-12-09" ("" when the tool gave no date)
    pub day: String,
    /// (hour, minute)
    pub hm: Option<(u32, u32)>,
    pub title: String,
    /// which snapshots, and how the tool keeps them
    pub detail: String,
    pub important: bool,
    /// the newest number (sorting, and the row's id)
    pub number: i64,
}

/// What a pacman command line (snap-pac's pre description) did
fn pacman_op(cmd: &str) -> Option<&'static str> {
    let mut words = cmd.split_whitespace();
    // (the program: pacman itself, by any path)
    let prog = words.next()?;
    if prog.rsplit('/').next() != Some("pacman") {
        return None;
    }
    let (mut sync, mut up, mut remove, mut files) = (false, false, false, false);
    for w in words {
        match w {
            "--" => break,
            "--sync" => sync = true,
            "--sysupgrade" => up = true,
            "--remove" => remove = true,
            "--upgrade" => files = true,
            _ => {
                if let Some(f) = w.strip_prefix('-').filter(|f| !f.starts_with('-')) {
                    sync |= f.contains('S');
                    up |= f.contains('u');
                    remove |= f.contains('R');
                    files |= f.contains('U');
                }
            }
        }
    }
    if sync {
        Some(if up { "update" } else { "install" })
    } else if remove {
        Some("remove")
    } else if files {
        Some("files")
    } else {
        None
    }
}

/// A post's description as snap-pac writes it (the packages, cut short
/// with "..." when long): the names, and whether that's all of them
fn packages(desc: &str) -> (Vec<String>, bool) {
    let d = desc.trim();
    let (d, cut) = match d.strip_suffix("...").or_else(|| d.strip_suffix('…')) {
        Some(x) => (x, true),
        None => (d, false),
    };
    (d.split_whitespace().map(str::to_string).collect(), !cut)
}

fn names(list: &[String], all: bool) -> String {
    let shown: Vec<&str> = list.iter().take(3).map(String::as_str).collect();
    let more = !all || list.len() > 3;
    match (shown.len(), more) {
        (0, _) => String::new(),
        (_, true) => format!("{} and more", shown.join(", ")),
        (1, false) => shown[0].to_string(),
        (_, false) => format!("{} and {}", shown[..shown.len() - 1].join(", "), shown[shown.len() - 1]),
    }
}

fn count(n: usize, word: &str) -> String {
    format!("{n} {word}{}", if n == 1 { "" } else { "s" })
}

/// A snapshot (or a pacman run's pair) in words
pub fn title(tool: &str, pre: Option<&Snap>, post: Option<&Snap>, single: Option<&Snap>) -> String {
    if let Some(s) = single {
        let d = s.description.trim();
        if tool == "timeshift" {
            if d.contains("{created before upgrade}") || d.contains("timeshift-autosnap") {
                return "Before a system update".into();
            }
            if !d.is_empty() {
                return d.to_string();
            }
            return match s.tags.chars().next() {
                Some('B') => "At startup".into(),
                Some('H') => "Hourly snapshot".into(),
                Some('D') => "Daily snapshot".into(),
                Some('W') => "Weekly snapshot".into(),
                Some('M') => "Monthly snapshot".into(),
                _ => "Snapshot".into(),
            };
        }
        return match d {
            "Before Tessera update" => "Before a Tessera update".into(),
            "boot" => "At startup".into(),
            "timeline" | "" if s.cleanup == "timeline" => "Hourly snapshot".into(),
            "" => format!("Snapshot {}", s.number),
            _ => match pacman_op(d) {
                // (a pre on its own: pacman stopped before snap-pac's post)
                Some(_) => format!("{} (didn't finish)", title(tool, Some(s), None, None)),
                None => d.to_string(),
            },
        };
    }
    let cmd = pre.map_or("", |p| p.description.as_str());
    let (list, all) = post.map(|p| packages(&p.description)).unwrap_or((vec![], false));
    match pacman_op(cmd) {
        Some("update") if all && !list.is_empty() => format!("System update: {}", count(list.len(), "package")),
        Some("update") => "System update".into(),
        Some(op) => {
            let what = match op {
                "remove" => "Removed",
                _ => "Installed",
            };
            let n = names(&list, all);
            if n.is_empty() {
                format!("{what} packages")
            } else {
                format!("{what} {n}")
            }
        }
        None => {
            let d = cmd.trim();
            if d.is_empty() {
                format!("Snapshots {} and {}", pre.map_or(0, |p| p.number), post.map_or(0, |p| p.number))
            } else {
                d.to_string()
            }
        }
    }
}

/// How the tool keeps it, in words
fn kept(s: &Snap) -> &'static str {
    match s.cleanup.as_str() {
        "number" => "removed as newer ones come",
        "timeline" => "removed as it gets old",
        "" => "kept until you delete it",
        _ => "",
    }
}

fn detail(tool: &str, numbers: &[i64], s: &Snap, extra: &str) -> String {
    let mut parts = Vec::new();
    if tool == "timeshift" {
        parts.push("Timeshift".to_string());
    } else {
        let n: Vec<String> = numbers.iter().map(i64::to_string).collect();
        parts.push(format!("Snapper {}", n.join(" and ")));
        let k = kept(s);
        if !k.is_empty() {
            parts.push(k.to_string());
        }
    }
    if s.important {
        parts.push("important".into());
    }
    if !extra.is_empty() {
        parts.push(extra.to_string());
    }
    let mut out = parts.join(" · ");
    if let Some(c) = out.get_mut(0..1) {
        c.make_ascii_uppercase();
    }
    out
}

fn day_hm(date: &str) -> (String, Option<(u32, u32)>) {
    let day = date.get(..10).filter(|d| d.as_bytes().get(4) == Some(&b'-')).unwrap_or("").to_string();
    let hm = date.get(11..16).and_then(|t| Some((t.get(..2)?.parse().ok()?, t.get(3..5)?.parse().ok()?)));
    (day, hm)
}

/// The page's entries, newest first: a post with its pre as one
pub fn entries(tool: &str, snaps: &[Snap]) -> Vec<Entry> {
    let by: std::collections::HashMap<i64, &Snap> = snaps.iter().map(|s| (s.number, s)).collect();
    let paired: std::collections::HashSet<i64> = snaps.iter().filter(|s| s.kind == "post").filter_map(|s| s.pre).filter(|p| by.contains_key(p)).collect();
    let mut out = Vec::new();
    for s in snaps {
        if s.kind == "pre" && paired.contains(&s.number) {
            continue;
        }
        let e = match (s.kind.as_str(), s.pre.and_then(|p| by.get(&p).copied())) {
            ("post", Some(pre)) => {
                let (list, all) = packages(&s.description);
                // (the packages, when the title doesn't name them)
                let extra = if pacman_op(&pre.description) == Some("update") && !list.is_empty() { names(&list, all) } else { String::new() };
                let (day, hm) = day_hm(&s.date);
                Entry { day, hm, title: title(tool, Some(pre), Some(s), None), detail: detail(tool, &[pre.number, s.number], s, &extra), important: s.important || pre.important, number: s.number }
            }
            _ => {
                let (day, hm) = day_hm(&s.date);
                Entry { day, hm, title: title(tool, None, None, Some(s)), detail: detail(tool, &[s.number], s, ""), important: s.important, number: s.number }
            }
        };
        out.push(e);
    }
    out.sort_by(|a, b| (&b.day, b.hm, b.number).cmp(&(&a.day, a.hm, a.number)));
    out
}

/// Days since 1970-01-01 of a "YYYY-MM-DD" date
pub fn civil_day(day: &str) -> Option<i64> {
    let y: i64 = day.get(..4)?.parse().ok()?;
    let m: i64 = day.get(5..7)?.parse().ok()?;
    let d: i64 = day.get(8..10)?.parse().ok()?;
    if !(1..=12).contains(&m) || !(1..=31).contains(&d) {
        return None;
    }
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
    Some(era * 146097 + yoe * 365 + yoe / 4 - yoe / 100 + doy - 719468)
}

/// A day's heading: Today, Yesterday, "Monday 7 December" (with the year
/// when it isn't this one)
pub fn day_heading(day: &str, today: &str) -> String {
    let (Some(d), Some(t)) = (civil_day(day), civil_day(today)) else { return if day.is_empty() { "Undated".into() } else { day.to_string() } };
    match t - d {
        0 => return "Today".into(),
        1 => return "Yesterday".into(),
        _ => {}
    }
    const DAYS: [&str; 7] = ["Thursday", "Friday", "Saturday", "Sunday", "Monday", "Tuesday", "Wednesday"];
    const MONTHS: [&str; 12] = ["January", "February", "March", "April", "May", "June", "July", "August", "September", "October", "November", "December"];
    let wd = DAYS[d.rem_euclid(7) as usize];
    let m = day[5..7].parse::<usize>().unwrap_or(1);
    let dn = day[8..10].parse::<u32>().unwrap_or(1);
    let mut out = format!("{wd} {dn} {}", MONTHS[m - 1]);
    if day[..4] != today[..4] {
        out.push_str(&format!(" {}", &day[..4]));
    }
    out
}

// ── Reading the list ───────────────────────────────────────────────────────

/// What asking for the list gave
#[derive(Debug, PartialEq)]
pub enum Listing {
    Got(String, Vec<Snap>),
    /// only root can list them (Snapper's config doesn't allow you; Timeshift)
    NeedsRoot(String),
    /// no Snapper root config and no Timeshift
    NoTool,
    /// why not, in words
    Failed(String),
}

const SNAPPER_CONFIG: &str = "/etc/snapper/configs/root";
const HELPER: &str = "/usr/lib/tessera/tessera-root";
const POLICY: &str = "/usr/share/polkit-1/actions/org.tessera.root.policy";

/// (exit code, stdout, stderr); a minute at most
fn run(cmd: &[&str]) -> (i32, String, String) {
    let mut c = std::process::Command::new("timeout");
    c.arg("120").args(cmd).stdin(std::process::Stdio::null());
    crate::util::plain_locale(&mut c);
    match c.output() {
        Ok(o) => (o.status.code().unwrap_or(-1), String::from_utf8_lossy(&o.stdout).into_owned(), String::from_utf8_lossy(&o.stderr).into_owned()),
        Err(e) => (-1, String::new(), e.to_string()),
    }
}

/// As you: Snapper's list when its config allows you
pub fn load_as_user() -> Listing {
    if std::path::Path::new(SNAPPER_CONFIG).exists() && crate::util::on_path("snapper") {
        let base = ["snapper", "--jsonout", "-c", "root", "list"];
        let mut r = run(&[&base[..], &["--disable-used-space"]].concat());
        if r.0 != 0 && (r.2.contains("disable-used-space") || r.2.contains("nknown option")) {
            r = run(&base);
        }
        if r.0 == 0 {
            return match parse(&r.1) {
                Ok((tool, s)) => Listing::Got(tool, s),
                Err(e) => Listing::Failed(format!("Snapper's {e}.")),
            };
        }
        // ("No permissions.": not in its ALLOW_USERS or ALLOW_GROUPS)
        return Listing::NeedsRoot("snapper".into());
    }
    if crate::util::on_path("timeshift") {
        return Listing::NeedsRoot("timeshift".into());
    }
    Listing::NoTool
}

/// Is the root helper's list there (an older helper hasn't it), and does it
/// go without a password (an administrator: 49-tessera.rules)?
pub fn helper_quiet() -> bool {
    let has = std::fs::read_to_string(POLICY).is_ok_and(|p| p.contains("\"org.tessera.root.snapshots\""));
    let wheel = run(&["id", "-Gn"]).1.split_whitespace().any(|g| g == "wheel");
    has && wheel && std::path::Path::new(HELPER).exists()
}

/// Through the root helper (pkexec: quiet for an administrator here, else
/// the password)
pub fn load_with_helper() -> Listing {
    if crate::env::sandboxed() {
        return Listing::Failed("Not from the test session.".into());
    }
    let script = format!(
        "{}[ -x \"$h\" ] && grep -q '\\.root\\.snapshots\"' \"$policy\" 2>/dev/null || {{ echo 'tessera-root: Update Tessera to list the snapshots here.' >&2; exit 3; }}; exec pkexec \"$h\" snapshots list",
        crate::old_names::root_pick(HELPER, POLICY)
    );
    let (code, out, err) = run(&["sh", "-c", &script]);
    match code {
        0 => match parse(&out) {
            Ok((tool, s)) => Listing::Got(tool, s),
            Err(e) => Listing::Failed(format!("The {e}.")),
        },
        126 => Listing::Failed("Not shown: the password was cancelled.".into()),
        127 => Listing::Failed("Not allowed (an administrator's password is needed).".into()),
        _ => {
            let m = crate::old_names::without_helper_prefix(err.trim().lines().last().unwrap_or(""));
            Listing::Failed(if m.trim().is_empty() { "The snapshots couldn't be listed.".into() } else { m.trim().to_string() })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // snapper --jsonout -c root list, as with snap-pac (made up)
    const SNAPPER: &str = r#"{"root": [
        {"subvolume": "/", "number": 0, "type": "single", "pre-number": null, "date": "", "cleanup": "", "description": "current", "userdata": null},
        {"subvolume": "/", "number": 40, "type": "single", "pre-number": null, "date": "2026-12-07 08:00:00", "cleanup": "timeline", "description": "timeline", "userdata": null},
        {"subvolume": "/", "number": 41, "type": "pre", "pre-number": null, "date": "2026-12-08 21:04:11", "cleanup": "number", "description": "pacman -Syu", "userdata": {"important": "yes"}},
        {"subvolume": "/", "number": 42, "type": "post", "pre-number": 41, "date": "2026-12-08 21:06:40", "cleanup": "number", "description": "linux mesa firefox", "userdata": {"important": "yes"}},
        {"subvolume": "/", "number": 43, "type": "pre", "pre-number": null, "date": "2026-12-09 09:10:00", "cleanup": "number", "description": "/usr/bin/pacman -S --needed --config /etc/pacman.conf -- extra/htop", "userdata": null},
        {"subvolume": "/", "number": 44, "type": "post", "pre-number": 43, "date": "2026-12-09 09:10:05", "cleanup": "number", "description": "htop", "userdata": null},
        {"subvolume": "/", "number": 45, "type": "single", "pre-number": null, "date": "2026-12-09 11:00:00", "cleanup": "", "description": "Before Tessera update", "userdata": null},
        {"subvolume": "/", "number": 46, "type": "pre", "pre-number": null, "date": "2026-12-09 12:00:00", "cleanup": "number", "description": "pacman -Rns foo", "userdata": null}
    ]}"#;

    #[test]
    fn snappers_list_and_the_helpers_read_alike() {
        let (tool, s) = parse(SNAPPER).unwrap();
        assert_eq!(tool, "snapper");
        assert_eq!(s.len(), 7);
        assert_eq!(s[2].pre, Some(41));
        assert!(s[1].important);
        let helper = r#"{"tool": "timeshift", "snapshots": [{"number": 0, "date": "x"}, {"number": 1, "date": "2026-12-07 10:30:01", "description": "", "type": "single", "pre": null, "cleanup": "", "userdata": {}, "tags": "D"}]}"#;
        let (tool, s) = parse(helper).unwrap();
        assert_eq!(tool, "timeshift");
        assert_eq!(s.len(), 1);
        assert_eq!(s[0].tags, "D");
        assert!(parse("[1, 2]").is_err());
        assert!(parse("not json").is_err());
    }

    #[test]
    fn pairs_are_one_entry_newest_first_said_in_words() {
        let (tool, s) = parse(SNAPPER).unwrap();
        let e = entries(&tool, &s);
        let titles: Vec<&str> = e.iter().map(|x| x.title.as_str()).collect();
        assert_eq!(titles, vec!["Removed packages (didn't finish)", "Before a Tessera update", "Installed htop", "System update: 3 packages", "Hourly snapshot"]);
        assert_eq!(e[3].detail, "Snapper 41 and 42 · removed as newer ones come · important · linux, mesa and firefox");
        assert_eq!(e[1].detail, "Snapper 45 · kept until you delete it");
        assert_eq!((e[3].day.as_str(), e[3].hm), ("2026-12-08", Some((21, 6))));
        assert!(e[3].important);
    }

    #[test]
    fn a_cut_short_package_list_isnt_counted() {
        let pre = Snap { number: 1, kind: "pre".into(), description: "pacman -Syu".into(), ..Default::default() };
        let post = Snap { number: 2, kind: "post".into(), pre: Some(1), description: "a b c d e f...".into(), ..Default::default() };
        assert_eq!(title("snapper", Some(&pre), Some(&post), None), "System update");
        let many: String = (0..242).map(|i| format!("p{i} ")).collect();
        let post = Snap { description: many, ..post };
        assert_eq!(title("snapper", Some(&pre), Some(&post), None), "System update: 242 packages");
        // (not pacman: its own words)
        let pre = Snap { description: "my own".into(), ..pre };
        assert_eq!(title("snapper", Some(&pre), Some(&post), None), "my own");
    }

    #[test]
    fn pacmans_operations() {
        assert_eq!(pacman_op("pacman -Syu"), Some("update"));
        assert_eq!(pacman_op("pacman -Syyu --noconfirm"), Some("update"));
        assert_eq!(pacman_op("pacman --sync --sysupgrade"), Some("update"));
        assert_eq!(pacman_op("pacman -Qi foo"), None);
        assert_eq!(pacman_op("/usr/bin/pacman -S foo"), Some("install"));
        assert_eq!(pacman_op("pacman -Rns foo"), Some("remove"));
        assert_eq!(pacman_op("pacman -U /var/cache/pacman/pkg/x.pkg.tar.zst"), Some("files"));
        assert_eq!(pacman_op("yay -Syu"), None);
        assert_eq!(pacman_op(""), None);
    }

    #[test]
    fn timeshifts_words() {
        let s = |d: &str, t: &str| Snap { number: 1, description: d.into(), tags: t.into(), kind: "single".into(), date: "2026-12-07 10:30:01".into(), ..Default::default() };
        assert_eq!(title("timeshift", None, None, Some(&s("{timeshift-autosnap} {created before upgrade}", "O"))), "Before a system update");
        assert_eq!(title("timeshift", None, None, Some(&s("", "D"))), "Daily snapshot");
        assert_eq!(title("timeshift", None, None, Some(&s("mine", "O"))), "mine");
        assert_eq!(entries("timeshift", &[s("", "B")])[0].detail, "Timeshift");
    }

    #[test]
    fn day_headings() {
        assert_eq!(civil_day("1970-01-01"), Some(0));
        assert_eq!(day_heading("2026-12-09", "2026-12-09"), "Today");
        assert_eq!(day_heading("2026-12-08", "2026-12-09"), "Yesterday");
        assert_eq!(day_heading("2026-12-07", "2026-12-09"), "Monday 7 December");
        assert_eq!(day_heading("2025-03-01", "2026-12-09"), "Saturday 1 March 2025");
        assert_eq!(day_heading("", "2026-12-09"), "Undated");
    }
}
