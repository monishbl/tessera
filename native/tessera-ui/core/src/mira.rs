//! Mira's local desktop API (phone Continuity): the paired phone's link,
//! its notifications, and "is the phone here" for the lock screen. Mira's
//! daemon (mirad) serves it on loopback only, http://127.0.0.1:7700/v1/,
//! behind a token in ~/.config/mira/admin.token (Mira's docs/DESKTOP-API.md).
//!
//! What lives here is what both sides need: the token (read only from a
//! private file of this user's), the proof that the answer came from the real
//! mirad (HMAC-SHA256 of our nonce under the token: a program squatting the
//! port while mirad is down can't make one), the trust question the lock
//! screen asks (surfaces/lock), and the event stream's parsing for
//! host-sharing's mira.rs (notifications and the link's state).
//!
//! Nothing here runs without the token file: no Mira, no requests.

use serde_json::Value;
use std::io::Read;
use std::path::PathBuf;
use std::time::Duration;

pub const BASE: &str = "http://127.0.0.1:7700";
pub const NONCE: &str = "X-Mira-Nonce";
pub const PROOF: &str = "x-mira-proof";

// ── SHA-256 and HMAC (FIPS 180-4, RFC 2104): the proof needs only this,
// and no crate the build has offers it ───────────────────────────────────

const K: [u32; 64] = [
    0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5, 0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174,
    0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da, 0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7, 0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967,
    0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85, 0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070,
    0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3, 0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7, 0xc67178f2,
];

pub fn sha256(data: &[u8]) -> [u8; 32] {
    let mut h: [u32; 8] = [0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab, 0x5be0cd19];
    let mut msg = data.to_vec();
    msg.push(0x80);
    while msg.len() % 64 != 56 {
        msg.push(0);
    }
    msg.extend_from_slice(&((data.len() as u64) * 8).to_be_bytes());
    for block in msg.chunks(64) {
        let mut w = [0u32; 64];
        for i in 0..16 {
            w[i] = u32::from_be_bytes([block[4 * i], block[4 * i + 1], block[4 * i + 2], block[4 * i + 3]]);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16].wrapping_add(s0).wrapping_add(w[i - 7]).wrapping_add(s1);
        }
        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut hh] = h;
        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ (!e & g);
            let t1 = hh.wrapping_add(s1).wrapping_add(ch).wrapping_add(K[i]).wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let t2 = s0.wrapping_add(maj);
            hh = g;
            g = f;
            f = e;
            e = d.wrapping_add(t1);
            d = c;
            c = b;
            b = a;
            a = t1.wrapping_add(t2);
        }
        for (x, y) in h.iter_mut().zip([a, b, c, d, e, f, g, hh]) {
            *x = x.wrapping_add(y);
        }
    }
    let mut out = [0u8; 32];
    for (i, x) in h.iter().enumerate() {
        out[4 * i..4 * i + 4].copy_from_slice(&x.to_be_bytes());
    }
    out
}

pub fn hmac_sha256(key: &[u8], msg: &[u8]) -> [u8; 32] {
    let mut k = [0u8; 64];
    if key.len() > 64 {
        k[..32].copy_from_slice(&sha256(key));
    } else {
        k[..key.len()].copy_from_slice(key);
    }
    let mut inner: Vec<u8> = k.iter().map(|b| b ^ 0x36).collect();
    inner.extend_from_slice(msg);
    let mut outer: Vec<u8> = k.iter().map(|b| b ^ 0x5c).collect();
    outer.extend_from_slice(&sha256(&inner));
    sha256(&outer)
}

pub fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

/// What the real mirad answers to `nonce`: lowercase hex of
/// HMAC-SHA256(key = the token's text, message = the nonce's text), both as
/// their ASCII, not hex-decoded (mirad's auth::proof)
pub fn proof(token: &str, nonce: &str) -> String {
    hex(&hmac_sha256(token.as_bytes(), nonce.as_bytes()))
}

/// The answer's X-Mira-Proof is the one for our nonce (compared in constant
/// time; none at all is a no)
pub fn proven(header: Option<&str>, token: &str, nonce: &str) -> bool {
    let Some(got) = header else { return false };
    let want = proof(token, nonce);
    let got = got.trim().as_bytes();
    got.len() == want.len() && got.iter().zip(want.as_bytes()).fold(0u8, |acc, (a, b)| acc | (a ^ b)) == 0
}

/// A fresh nonce: 16 random bytes, hex
pub fn nonce() -> Option<String> {
    let mut b = [0u8; 16];
    std::fs::File::open("/dev/urandom").and_then(|mut f| f.read_exact(&mut b)).ok()?;
    Some(hex(&b))
}

// ── The token ──────────────────────────────────────────────────────────────

/// $XDG_CONFIG_HOME/mira/admin.token (default ~/.config). Mira's own
/// MIRA_TOKEN_FILE override isn't honoured: one fixed place to trust
pub fn token_path() -> PathBuf {
    let cfg = std::env::var("XDG_CONFIG_HOME").ok().filter(|s| s.starts_with('/')).map(PathBuf::from).unwrap_or_else(|| PathBuf::from(std::env::var("HOME").unwrap_or_default()).join(".config"));
    cfg.join("mira").join("admin.token")
}

/// Mira is set up here (the token file is there): everything else stays off without it
pub fn installed() -> bool {
    token_path().exists()
}

/// A token file we may trust: a regular file of this user's that no one
/// else can read or write (mirad makes it 0600)
pub fn token_file_ok(regular: bool, owner: u32, me: u32, mode: u32) -> Result<(), &'static str> {
    if !regular {
        return Err("not a regular file");
    }
    if owner != me {
        return Err("not yours");
    }
    if mode & 0o077 != 0 {
        return Err("others can read or change it (it should be 0600)");
    }
    if mode & 0o400 == 0 {
        return Err("not readable");
    }
    Ok(())
}

/// The token from the file's text: one line of 64 hex characters, trimmed
pub fn token_text(text: &str) -> Option<String> {
    let t = text.trim();
    (t.len() == 64 && t.bytes().all(|b| b.is_ascii_hexdigit())).then(|| t.to_string())
}

/// Read the token, refusing a file that isn't private and ours (opened
/// without following a link, then checked on the open file, so it can't be
/// swapped between the check and the read). The error says why; the token
/// itself is never logged
pub fn read_token() -> Result<String, String> {
    use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
    let path = token_path();
    let f = std::fs::OpenOptions::new().read(true).custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC).open(&path).map_err(|e| format!("{}: {e}", path.display()))?;
    let m = f.metadata().map_err(|e| e.to_string())?;
    let me = unsafe { libc::geteuid() };
    token_file_ok(m.file_type().is_file(), m.uid(), me, m.mode()).map_err(|why| format!("{}: {why}", path.display()))?;
    let mut text = String::new();
    f.take(256).read_to_string(&mut text).map_err(|e| e.to_string())?;
    token_text(&text).ok_or_else(|| format!("{}: not a Mira token", path.display()))
}

// ── HTTP ───────────────────────────────────────────────────────────────────

/// A client for mirad: loopback only, never through a proxy (the token
/// would go to it), no redirects, statuses as answers
pub fn agent(global: Option<Duration>, connect: Duration) -> ureq::Agent {
    ureq::Agent::config_builder()
        .proxy(None)
        .max_redirects(0)
        .http_status_as_error(false)
        .timeout_connect(Some(connect))
        .timeout_global(global)
        .build()
        .into()
}

/// One small request with a nonce: (status, body) when the answer is
/// proven mirad's, else an error ("mirad not running", as the doc says)
pub fn request(method: &str, path: &str, token: &str, body: Option<&Value>, timeout: Duration) -> Result<(u16, String), String> {
    let n = nonce().ok_or("no randomness")?;
    let a = agent(Some(timeout), timeout);
    let url = format!("{BASE}{path}");
    let auth = format!("Bearer {token}");
    let resp = match (method, body) {
        ("POST", Some(b)) => a.post(&url).header("Authorization", &auth).header(NONCE, &n).header("Content-Type", "application/json").send(b.to_string()),
        ("POST", None) => a.post(&url).header("Authorization", &auth).header(NONCE, &n).send_empty(),
        ("PUT", Some(b)) => a.put(&url).header("Authorization", &auth).header(NONCE, &n).header("Content-Type", "application/json").send(b.to_string()),
        // (a PUT without a body is a mistake here, never a GET that answers 200)
        ("PUT", None) => return Err("PUT needs a body".into()),
        _ => a.get(&url).header("Authorization", &auth).header(NONCE, &n).call(),
    }
    .map_err(|e| e.to_string())?;
    let status = resp.status().as_u16();
    let p = resp.headers().get(PROOF).and_then(|v| v.to_str().ok()).map(str::to_string);
    if !proven(p.as_deref(), token, &n) {
        return Err("no proof: not mirad".into());
    }
    let mut text = String::new();
    let _ = resp.into_body().into_reader().take(1 << 20).read_to_string(&mut text);
    Ok((status, text))
}

/// Why the event stream didn't open
#[derive(Debug, PartialEq)]
pub enum Refused {
    /// mirad turned the token away (read it again)
    Token,
    /// no mirad: refused, timed out, or an answer without its proof
    NotRunning,
    /// a mirad from before /v1/events: it answers with its admin page (23
    /// Dec: taken for the stream, "connected" and "ended" 2,291 times)
    TooOld,
}

/// Is this answer the event stream? (its Content-Type)
pub fn is_stream(content_type: Option<&str>) -> bool {
    content_type.is_some_and(|c| c.split(';').next().unwrap_or("").trim().eq_ignore_ascii_case("text/event-stream"))
}

/// Open GET /v1/events, proven mirad's: its body, read as it comes. A
/// keep-alive comes every 15 s, so 45 s of nothing ends the read (a stream
/// that died)
pub fn open_events(token: &str) -> Result<Box<dyn Read + Send>, Refused> {
    let n = nonce().ok_or(Refused::NotRunning)?;
    let a: ureq::Agent = ureq::Agent::config_builder()
        .proxy(None)
        .max_redirects(0)
        .http_status_as_error(false)
        .timeout_connect(Some(Duration::from_secs(2)))
        .timeout_recv_response(Some(Duration::from_secs(5)))
        .timeout_per_read(Some(Duration::from_secs(45)))
        .build()
        .into();
    let resp = a
        .get(&format!("{BASE}/v1/events"))
        .header("Authorization", &format!("Bearer {token}"))
        .header(NONCE, &n)
        .header("Accept", "text/event-stream")
        .call()
        .map_err(|_| Refused::NotRunning)?;
    let status = resp.status().as_u16();
    if !proven(resp.headers().get(PROOF).and_then(|v| v.to_str().ok()), token, &n) {
        return Err(Refused::NotRunning);
    }
    match status {
        200 if is_stream(resp.headers().get("content-type").and_then(|v| v.to_str().ok())) => Ok(Box::new(resp.into_body().into_reader())),
        200 | 404 => Err(Refused::TooOld),
        401 => Err(Refused::Token),
        _ => Err(Refused::NotRunning),
    }
}

// ── Trust: "is the phone here", for the lock screen only ───────────────────

/// What one /v1/trust answer says, after its proof was checked
#[derive(Clone, Debug, PartialEq)]
pub enum Seen {
    /// a paired phone's encrypted session is live and was heard within the window
    Present { wired: bool, name: String },
    /// mirad (proven) says no
    Absent,
    /// anything else: no mirad, no proof, a timeout, a field we don't know.
    /// Never counts for an unlock, nor as "the phone went away"
    Unknown,
}

/// The longest window asked for (Mira's maximum)
pub const TRUST_WITHIN_S: u64 = 15;

/// Read an answer to GET /v1/trust?within=`within`. Fail closed: only a
/// proven 200 whose fields are all as the doc says is Present; a proven
/// `trusted: false` is Absent; the rest Unknown
pub fn verdict(status: u16, proven: bool, body: &str, within: u64) -> Seen {
    if !proven || status != 200 {
        return Seen::Unknown;
    }
    let Ok(v) = serde_json::from_str::<Value>(body) else { return Seen::Unknown };
    match v["trusted"].as_bool() {
        Some(false) => return Seen::Absent,
        Some(true) => {}
        None => return Seen::Unknown,
    }
    let link = v["link"].as_str().unwrap_or("");
    let wired = match v["wired"].as_bool() {
        Some(w) => w,
        None => return Seen::Unknown,
    };
    // (the link kinds the doc names; wired only with a cable's kind)
    if !["usb", "tether", "lan", "remote"].contains(&link) || wired != (link == "usb" || link == "tether") {
        return Seen::Unknown;
    }
    if v["encrypted"].as_bool() != Some(true) {
        return Seen::Unknown;
    }
    let ago = v["last_auth_ago_ms"].as_u64();
    let win = v["within_s"].as_u64();
    if !ago.is_some_and(|a| a <= within * 1000) || !win.is_some_and(|w| w >= 1 && w <= within) {
        return Seen::Unknown;
    }
    let name = v["device"]["name"].as_str().unwrap_or("").to_string();
    if v["device"]["id"].as_str().is_none_or(str::is_empty) {
        return Seen::Unknown;
    }
    Seen::Present { wired, name }
}

/// Ask mirad now (blocking, at most about a second: call it off the UI
/// thread). Never cached: every unlock decision asks again
pub fn trust(within: u64) -> Seen {
    let within = within.clamp(1, TRUST_WITHIN_S);
    let Ok(token) = read_token() else { return Seen::Unknown };
    match request("GET", &format!("/v1/trust?within={within}"), &token, None, Duration::from_millis(1000)) {
        Ok((status, body)) => verdict(status, true, &body, within),
        Err(_) => Seen::Unknown,
    }
}

// ── The event stream (GET /v1/events) ──────────────────────────────────────

/// Server-sent events, line by line: (event name, data) once each is complete
#[derive(Default)]
pub struct Sse {
    buf: Vec<u8>,
    event: String,
    data: String,
}

/// A line longer than this is dropped (an event is one JSON line; a phone's
/// notification is capped at about 1.2 KB, a snapshot at 100 of them)
const SSE_LINE_MAX: usize = 1 << 20;

impl Sse {
    pub fn feed(&mut self, bytes: &[u8]) -> Vec<(String, String)> {
        let mut out = Vec::new();
        self.buf.extend_from_slice(bytes);
        while let Some(i) = self.buf.iter().position(|b| *b == b'\n') {
            let line: Vec<u8> = self.buf.drain(..=i).collect();
            let line = String::from_utf8_lossy(&line);
            let line = line.trim_end_matches(['\n', '\r']);
            if line.is_empty() {
                if !self.data.is_empty() {
                    let ev = if self.event.is_empty() { "message".to_string() } else { std::mem::take(&mut self.event) };
                    out.push((ev, std::mem::take(&mut self.data)));
                }
                self.event.clear();
            } else if line.starts_with(':') {
                // (a keep-alive comment)
            } else if let Some(v) = line.strip_prefix("event:") {
                self.event = v.trim_start().to_string();
            } else if let Some(v) = line.strip_prefix("data:") {
                if !self.data.is_empty() {
                    self.data.push('\n');
                }
                self.data.push_str(v.strip_prefix(' ').unwrap_or(v));
            }
        }
        if self.buf.len() > SSE_LINE_MAX {
            self.buf.clear();
        }
        out
    }
}

/// The linked phone, as the shell shows it
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Phone {
    pub id: String,
    pub name: String,
    /// "usb" | "tether" | "lan" | "remote" | "" (between paths)
    pub link: String,
}

/// One of the phone's notifications (the doc's Notification object)
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PhoneNote {
    pub id: String,
    pub device_name: String,
    pub package: String,
    pub app: String,
    pub title: String,
    pub text: String,
    /// posted at, ms (the phone's clock)
    pub time: i64,
    pub clearable: bool,
    pub call: bool,
    /// its buttons, as the phone sent them (an older mirad sends none)
    pub actions: Vec<PhoneAction>,
}

/// One of a phone notification's buttons (the doc's Action)
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PhoneAction {
    /// the phone's own number for it (not its place in the list)
    pub index: u8,
    pub title: String,
    /// it takes typed text (a Reply)
    pub input: bool,
}

/// A call's own buttons (the doc's): Answer, Decline, Hang up
pub const ANSWER: u8 = 100;
pub const DECLINE: u8 = 101;
pub const HANG_UP: u8 = 102;

/// The most buttons kept of one notification (the doc says at most 3; a
/// call's own three and an app's, should a phone send both, still fit)
const ACTIONS_MAX: usize = 6;

/// The buttons from a notification's `actions`: each with an index of
/// 0–255 and a title, the rest dropped; none at all from an older mirad
pub fn actions_from(v: &Value) -> Vec<PhoneAction> {
    let Some(list) = v.as_array() else { return vec![] };
    let mut out: Vec<PhoneAction> = Vec::new();
    for a in list {
        let Some(index) = a["index"].as_u64().and_then(|i| u8::try_from(i).ok()) else { continue };
        let title: String = a["title"].as_str().unwrap_or("").trim().chars().take(40).collect();
        if title.is_empty() || out.iter().any(|x| x.index == index) {
            continue;
        }
        out.push(PhoneAction { index, title, input: a["input"].as_bool().unwrap_or(false) });
        if out.len() == ACTIONS_MAX {
            break;
        }
    }
    out
}

/// The longest reply the phone takes (the doc's)
pub const TEXT_MAX: usize = 1000;

/// POST /v1/notifications/{id}/action's body: the button, and the text only
/// for a button that takes it (trimmed; empty or only spaces is none; capped
/// at the phone's limit)
pub fn action_body(index: u8, text: Option<&str>) -> Value {
    let mut b = serde_json::json!({ "index": index });
    if let Some(t) = text.map(str::trim).filter(|t| !t.is_empty()) {
        b["text"] = Value::from(t.chars().take(TEXT_MAX).collect::<String>());
    }
    b
}

/// What went wrong with a press, in words for a short notice: None when the
/// phone was told (200), else (title, body)
pub fn action_failed(answer: &Result<(u16, String), String>) -> Option<(&'static str, &'static str)> {
    match answer {
        Ok((200, _)) => None,
        Ok((409, _)) => Some(("Your phone didn't answer", "It isn't linked right now. Use your phone instead.")),
        Ok((404, _)) => Some(("Your phone didn't answer", "That's no longer on your phone.")),
        Ok((429, _)) => Some(("Your phone didn't answer", "Too many at once. Try again in a moment.")),
        _ => Some(("Your phone didn't answer", "Try again, or use your phone.")),
    }
}

/// What GET or PUT /v1/settings said
#[derive(Clone, Debug, PartialEq)]
pub enum Settings {
    /// a proven 200 whose `clipboard_to_phone` is a yes or no
    Known { clipboard_to_phone: bool },
    /// an older mirad, without /v1/settings (404, or 405 for a PUT)
    Unsupported,
    /// anything else: no mirad, no proof, an error, a field not as the doc says
    Failed,
}

pub fn settings_from(answer: &Result<(u16, String), String>) -> Settings {
    match answer {
        Ok((200, body)) => match serde_json::from_str::<Value>(body).ok().and_then(|v| v["clipboard_to_phone"].as_bool()) {
            Some(on) => Settings::Known { clipboard_to_phone: on },
            None => Settings::Failed,
        },
        Ok((404 | 405, _)) => Settings::Unsupported,
        _ => Settings::Failed,
    }
}

/// PUT /v1/settings's body: only the one switch a desktop may change
pub fn settings_body(clipboard_to_phone: bool) -> Value {
    serde_json::json!({ "clipboard_to_phone": clipboard_to_phone })
}

/// Ask mirad for its settings (blocking, a few seconds at most: off the UI thread)
pub fn get_settings() -> Settings {
    let Ok(token) = read_token() else { return Settings::Failed };
    settings_from(&request("GET", "/v1/settings", &token, None, Duration::from_secs(3)))
}

/// Change "clipboard to phone" in Mira (blocking: off the UI thread)
pub fn put_clipboard_to_phone(on: bool) -> Settings {
    let Ok(token) = read_token() else { return Settings::Failed };
    settings_from(&request("PUT", "/v1/settings", &token, Some(&settings_body(on)), Duration::from_secs(3)))
}

/// Press one of a notification's buttons on the phone (blocking: off the UI
/// thread). Only ever for a press here: nothing calls it on its own
pub fn press(id: &str, index: u8, text: Option<&str>) -> Result<(u16, String), String> {
    if !note_id_ok(id) {
        return Err("not a notification id".into());
    }
    let token = read_token()?;
    request("POST", &format!("/v1/notifications/{id}/action"), &token, Some(&action_body(index, text)), Duration::from_secs(3))
}

/// The id is the doc's: 16 hex (URL-safe); anything else is refused, so a
/// dismiss's path can't be steered
pub fn note_id_ok(id: &str) -> bool {
    !id.is_empty() && id.len() <= 64 && id.bytes().all(|b| b.is_ascii_hexdigit())
}

pub fn phone_from(v: &Value) -> Option<Phone> {
    let id = v["id"].as_str()?.to_string();
    Some(Phone { id, name: v["name"].as_str().unwrap_or("").to_string(), link: v["link"].as_str().unwrap_or("").to_string() })
}

pub fn note_from(v: &Value) -> Option<PhoneNote> {
    let id = v["id"].as_str()?.to_string();
    if !note_id_ok(&id) {
        return None;
    }
    let s = |k: &str| v[k].as_str().unwrap_or("").to_string();
    Some(PhoneNote {
        id,
        device_name: s("device_name"),
        package: s("package"),
        app: s("app"),
        title: s("title"),
        text: s("text"),
        time: v["time"].as_i64().unwrap_or(0),
        clearable: v["clearable"].as_bool().unwrap_or(false),
        call: v["call"].as_bool().unwrap_or(false),
        actions: actions_from(&v["actions"]),
    })
}

/// What mirad's state says (GET /v1/state, or a snapshot's `state`)
#[derive(Clone, Debug, Default, PartialEq)]
pub struct State {
    pub linked: bool,
    pub phone: Option<Phone>,
    pub clipboard_to_phone: bool,
    pub clipboard_from_phone: bool,
}

pub fn state_from(v: &Value) -> State {
    State {
        linked: v["linked"].as_bool().unwrap_or(false),
        phone: phone_from(&v["phone"]),
        clipboard_to_phone: v["clipboard_to_phone"].as_bool().unwrap_or(false),
        clipboard_from_phone: v["clipboard_from_phone"].as_bool().unwrap_or(false),
    }
}

/// One event from the stream
#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    /// replace everything with this
    Snapshot(State, Vec<PhoneNote>),
    Link { up: bool, phone: Option<Phone> },
    Posted(PhoneNote),
    /// (id, why: "phone" | "dismissed" | "unlinked")
    Removed(String, String),
    /// the phone sent text (mirad has put it on the clipboard already)
    Clipboard,
}

pub fn event_from(name: &str, data: &str) -> Option<Event> {
    let v: Value = serde_json::from_str(data).ok()?;
    Some(match name {
        "snapshot" => Event::Snapshot(state_from(&v["state"]), v["notifications"].as_array().map(|l| l.iter().filter_map(note_from).collect()).unwrap_or_default()),
        "link" => Event::Link { up: v["up"].as_bool().unwrap_or(false), phone: phone_from(&v["phone"]) },
        "notification_posted" => Event::Posted(note_from(&v["notification"])?),
        "notification_removed" => {
            let id = v["id"].as_str()?.to_string();
            Event::Removed(id, v["reason"].as_str().unwrap_or("").to_string())
        }
        "clipboard" => Event::Clipboard,
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn sha256_known_answers() {
        assert_eq!(hex(&sha256(b"")), "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855");
        assert_eq!(hex(&sha256(b"abc")), "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
        // (more than one block)
        assert_eq!(hex(&sha256(&[b'a'; 200])), "c2a908d98f5df987ade41b5fce213067efbcc21ef2240212a41e54b5e7c28ae5");
    }

    #[test]
    fn only_an_event_stream_is_one() {
        assert!(is_stream(Some("text/event-stream")) && is_stream(Some("Text/Event-Stream; charset=utf-8")));
        assert!(!is_stream(Some("text/html")) && !is_stream(Some("text/html; x=text/event-stream")) && !is_stream(None));
    }

    #[test]
    fn hmac_rfc4231_vectors() {
        // test case 2
        assert_eq!(hex(&hmac_sha256(b"Jefe", b"what do ya want for nothing?")), "5bdcc146bf60754e6a042426089575c75a003f089d2739839dec58b964ec3843");
        // test case 6: a key longer than a block is hashed first
        assert_eq!(hex(&hmac_sha256(&[0xaa; 131], b"Test Using Larger Than Block-Size Key - Hash Key First")), "60e431591ee0b67f0d8a26aacbf5b77f8e0bc6213728c5140546040f0ee37f54");
    }

    #[test]
    fn the_proof_is_mirads() {
        // the doc's check: printf %s "$N" | openssl dgst -sha256 -hmac "$T"
        // (key and message as their text, not hex-decoded)
        let token = "ab".repeat(32);
        let n = "00112233445566778899aabbccddeeff";
        let p = "9eb5ebbd3c5dcc6a9eb65ac55f44e624d3f475dd2278f22407fd7374706c0be0";
        assert_eq!(proof(&token, n), p);
        assert!(proven(Some(p), &token, n));
        assert!(proven(Some(&format!(" {p} ")), &token, n));
        assert!(!proven(Some(&p.to_uppercase()), &token, n));
        assert!(!proven(Some(p), &token, "00112233445566778899aabbccddeef0"));
        assert!(!proven(Some(p), &"cd".repeat(32), n));
        assert!(!proven(Some(&p[..63]), &token, n));
        assert!(!proven(None, &token, n));
        assert!(!proven(Some(""), &token, n));
    }

    #[test]
    fn only_a_private_token_file_of_ours() {
        assert!(token_file_ok(true, 1000, 1000, 0o100600).is_ok());
        assert!(token_file_ok(true, 1000, 1000, 0o100400).is_ok());
        assert!(token_file_ok(true, 1000, 1000, 0o100640).is_err());
        assert!(token_file_ok(true, 1000, 1000, 0o100604).is_err());
        assert!(token_file_ok(true, 1000, 1000, 0o100666).is_err());
        assert!(token_file_ok(true, 0, 1000, 0o100600).is_err());
        assert!(token_file_ok(false, 1000, 1000, 0o040700).is_err());
        assert!(token_file_ok(true, 1000, 1000, 0o100200).is_err());
        assert_eq!(token_text(&format!("{}\n", "a1".repeat(32))), Some("a1".repeat(32)));
        assert_eq!(token_text("short"), None);
        assert_eq!(token_text(&"zz".repeat(32)), None);
        assert_eq!(token_text(""), None);
    }

    fn trusted() -> Value {
        json!({"trusted": true, "reason": "", "device": {"id": "5f1ce2", "name": "Test phone"}, "link": "usb", "wired": true, "encrypted": true,
               "last_auth_at": 1765280123456u64, "last_auth_ago_ms": 412, "within_s": 15})
    }

    #[test]
    fn trust_fails_closed() {
        let ok = trusted().to_string();
        assert_eq!(verdict(200, true, &ok, 15), Seen::Present { wired: true, name: "Test phone".into() });
        // no proof, another status, not JSON
        assert_eq!(verdict(200, false, &ok, 15), Seen::Unknown);
        assert_eq!(verdict(401, true, &ok, 15), Seen::Unknown);
        assert_eq!(verdict(200, true, "{", 15), Seen::Unknown);
        assert_eq!(verdict(200, true, "", 15), Seen::Unknown);
        // a proven no
        assert_eq!(verdict(200, true, &json!({"trusted": false, "reason": "no paired phone is linked", "device": null, "link": null, "wired": false}).to_string(), 15), Seen::Absent);
        // fields that aren't as the doc says
        let with = |k: &str, v: Value| {
            let mut t = trusted();
            t[k] = v;
            verdict(200, true, &t.to_string(), 15)
        };
        assert_eq!(with("trusted", json!("yes")), Seen::Unknown);
        assert_eq!(with("encrypted", json!(false)), Seen::Unknown);
        assert_eq!(with("encrypted", Value::Null), Seen::Unknown);
        assert_eq!(with("link", json!("bluetooth")), Seen::Unknown);
        assert_eq!(with("link", Value::Null), Seen::Unknown);
        assert_eq!(with("wired", Value::Null), Seen::Unknown);
        // wired must match the link's kind
        assert_eq!(with("link", json!("lan")), Seen::Unknown);
        assert_eq!(with("device", Value::Null), Seen::Unknown);
        assert_eq!(with("last_auth_ago_ms", Value::Null), Seen::Unknown);
        assert_eq!(with("within_s", json!(60)), Seen::Unknown);
        assert_eq!(with("within_s", json!(0)), Seen::Unknown);
        let mut lan = trusted();
        lan["link"] = json!("lan");
        lan["wired"] = json!(false);
        assert_eq!(verdict(200, true, &lan.to_string(), 15), Seen::Present { wired: false, name: "Test phone".into() });
    }

    #[test]
    fn trust_must_be_fresh() {
        let mut t = trusted();
        t["last_auth_ago_ms"] = json!(15_000);
        assert!(matches!(verdict(200, true, &t.to_string(), 15), Seen::Present { .. }));
        t["last_auth_ago_ms"] = json!(15_001);
        assert_eq!(verdict(200, true, &t.to_string(), 15), Seen::Unknown);
        // a stricter window asked for: the answer must keep to it
        t["last_auth_ago_ms"] = json!(6_000);
        t["within_s"] = json!(15);
        assert_eq!(verdict(200, true, &t.to_string(), 5), Seen::Unknown);
        t["within_s"] = json!(5);
        assert_eq!(verdict(200, true, &t.to_string(), 5), Seen::Unknown);
        t["last_auth_ago_ms"] = json!(900);
        assert!(matches!(verdict(200, true, &t.to_string(), 5), Seen::Present { .. }));
    }

    #[test]
    fn events_come_whole_from_the_stream() {
        let mut s = Sse::default();
        assert!(s.feed(b": keep-alive\n\nevent: link\ndata: {\"type\":\"link\",").is_empty());
        let out = s.feed(b"\"up\":true,\"phone\":{\"id\":\"5f\",\"name\":\"Test phone\",\"link\":\"usb\"}}\r\n\r\n");
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].0, "link");
        assert_eq!(event_from(&out[0].0, &out[0].1), Some(Event::Link { up: true, phone: Some(Phone { id: "5f".into(), name: "Test phone".into(), link: "usb".into() }) }));
        let n = json!({"id": "9c41d07ab2e3f6a1", "device": "5f", "device_name": "Test phone", "package": "org.example.chat", "app": "Chat", "title": "Alex", "text": "On my way",
                       "time": 1765280012345u64, "category": "msg", "clearable": true, "call": false, "message": true});
        let snap = json!({"type": "snapshot", "state": {"linked": true, "phone": null, "phones": [], "notifications": 1, "clipboard_to_phone": true, "clipboard_from_phone": true}, "notifications": [n, {"id": "../x"}]});
        let out = s.feed(format!("event: snapshot\ndata: {snap}\n\n").as_bytes());
        match event_from(&out[0].0, &out[0].1) {
            Some(Event::Snapshot(st, notes)) => {
                assert!(st.linked && st.clipboard_to_phone && st.phone.is_none());
                // (an id that isn't the doc's is dropped)
                assert_eq!(notes.len(), 1);
                assert_eq!(notes[0].app, "Chat");
                assert!(notes[0].clearable && !notes[0].call);
            }
            e => panic!("{e:?}"),
        }
        assert_eq!(event_from("notification_removed", r#"{"id":"9c41d07ab2e3f6a1","reason":"phone"}"#), Some(Event::Removed("9c41d07ab2e3f6a1".into(), "phone".into())));
        assert_eq!(event_from("something_new", "{}"), None);
        assert_eq!(event_from("notification_posted", r#"{"notification":{"id":"a b"}}"#), None);
    }
    #[test]
    fn a_notifications_buttons() {
        let n = json!({"id": "9c41d07ab2e3f6a1", "title": "Alex", "actions": [
            {"index": 2, "title": "Reply", "input": true}, {"index": 0, "title": " Mark as read "},
            {"index": 300, "title": "Too big"}, {"index": 1, "title": ""}, {"index": 0, "title": "Again"}, {"title": "No index"}]});
        let a = note_from(&n).unwrap().actions;
        assert_eq!(a, vec![PhoneAction { index: 2, title: "Reply".into(), input: true }, PhoneAction { index: 0, title: "Mark as read".into(), input: false }]);
        // an older mirad: no actions at all, or not a list
        assert!(note_from(&json!({"id": "9c41d07ab2e3f6a1"})).unwrap().actions.is_empty());
        assert!(actions_from(&json!("Reply")).is_empty());
        let many: Vec<Value> = (0..10).map(|i| json!({"index": i, "title": "B"})).collect();
        assert_eq!(actions_from(&Value::Array(many)).len(), ACTIONS_MAX);
    }

    #[test]
    fn a_press_says_only_what_it_should() {
        assert_eq!(action_body(ANSWER, None), json!({"index": 100}));
        assert_eq!(action_body(2, Some("  On my way ")), json!({"index": 2, "text": "On my way"}));
        // (only spaces: pressed as it is)
        assert_eq!(action_body(2, Some(" \n ")), json!({"index": 2}));
        assert_eq!(action_body(2, Some(&"x".repeat(1500)))["text"].as_str().unwrap().chars().count(), TEXT_MAX);
        assert_eq!(action_failed(&Ok((200, r#"{"ok":true,"sent":true}"#.into()))), None);
        for s in [400, 404, 409, 429, 500] {
            assert!(action_failed(&Ok((s, String::new()))).is_some(), "{s}");
        }
        assert!(action_failed(&Err("no proof: not mirad".into())).is_some());
        assert!(press("../x", 0, None).is_err());
    }

    #[test]
    fn mirads_settings_fail_closed() {
        let ok = |b: &str| settings_from(&Ok((200, b.to_string())));
        assert_eq!(ok(r#"{"clipboard_to_phone": true, "clipboard_from_phone": true, "notifications": true}"#), Settings::Known { clipboard_to_phone: true });
        assert_eq!(ok(r#"{"clipboard_to_phone": false}"#), Settings::Known { clipboard_to_phone: false });
        assert_eq!(ok(r#"{"clipboard_to_phone": "yes"}"#), Settings::Failed);
        assert_eq!(ok("{"), Settings::Failed);
        // an older mirad
        assert_eq!(settings_from(&Ok((404, r#"{"error":"not found"}"#.into()))), Settings::Unsupported);
        assert_eq!(settings_from(&Ok((405, String::new()))), Settings::Unsupported);
        assert_eq!(settings_from(&Ok((500, r#"{"error":"couldn't save"}"#.into()))), Settings::Failed);
        assert_eq!(settings_from(&Ok((400, String::new()))), Settings::Failed);
        assert_eq!(settings_from(&Err("no proof: not mirad".into())), Settings::Failed);
        assert_eq!(settings_body(true), json!({"clipboard_to_phone": true}));
    }
}
