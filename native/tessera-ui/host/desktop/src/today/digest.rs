//! The notification digest (core notify/digest.rs has its rules): quiet
//! notifications from the apps the person included, summed up in a few
//! short lines by an AI model, in the island and at the top of Notification
//! Center. It runs on a schedule (`digest.schedule`: every few hours while
//! enough are unread, at chosen times) or with Notification Center's
//! Summarise.
//!
//! The model: Ollama on this computer first (any model it has pulled, or
//! `digest.localModel`); else the AI model chosen in Settings → AI. One that
//! isn't on this computer is asked about each time ("Send to <model>?":
//! Send, Not now, Don't ask again = `digest.dontAsk`), in Notification
//! Center when it's open, else in the island. Only app names, titles and
//! text are sent, trimmed; never pictures, buttons or anything from an app
//! marked private (`ai.privateApps`).
//!
//! It tells the surface `{"to":"notifications","do":"digest","state":…,
//! "offer":bool,"model":…,"text":…,"lines":[{text,app,n}]}` whenever that
//! changes, and `{"do":"digestOpen","app":…}` to open a line's group.
//! Notification Center's acts (`nc` digest.run | send | cancel | never |
//! read | close) and the island's buttons (today.islandAct) come back here;
//! so do the calls `digest.run`, `digest.send`, `digest.cancel`,
//! `digest.never`, `digest.read`.

use super::common::*;
use super::notif::Notif;
use serde_json::{json, Value};
use std::collections::HashSet;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use tessera_core::host::Host;
use tessera_core::services::ai::keys::{self, Keys};
use tessera_core::services::ai::models::{self, Model, Opts};
use tessera_core::services::ai::{stream, Event};
use tessera_core::services::notify::digest::{self as dg, Line, Prompt};

/// From its threads (super::Msg::Digest)
pub enum DMsg {
    /// the local model found (none: Ollama isn't here or has no model)
    Local(u64, Option<String>),
    /// it never started: why
    Failed(u64, String),
    Ev(Event),
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Phase {
    #[default]
    Idle,
    /// finding a model, or the model is writing
    Busy,
    /// waiting for Send / Not now
    Ask,
    Ready,
    Error,
}

impl Phase {
    fn name(self) -> &'static str {
        match self {
            Phase::Idle => "idle",
            Phase::Busy => "busy",
            Phase::Ask => "ask",
            Phase::Ready => "ready",
            Phase::Error => "error",
        }
    }
}

/// How long "Send to …?" waits before it counts as Not now
const ASK_MS: i64 = 120_000;
/// How long the island shows a digest
const CARD_MS: i64 = 12_000;

#[derive(Default)]
pub struct Digest {
    pub phase: Phase,
    lines: Vec<Line>,
    /// the notifications the shown digest (or the running one) covers
    covered: HashSet<u32>,
    /// what went wrong, said in the card
    note: String,
    prompt: Option<Prompt>,
    model: Option<Model>,
    gen: u64,
    cancel: Arc<AtomicU64>,
    /// the last digest (or Not now, or the shell's start), ms
    last_run: i64,
    last_minute: i64,
    asked_at: i64,
    ask_uid: i64,
    card_uid: i64,
    told: String,
    feed_sent: String,
}

/// Its group's apps, for the island's buttons (at most three, each once)
fn line_apps(lines: &[Line]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for l in lines {
        if !l.app.is_empty() && !out.contains(&l.app) {
            out.push(l.app.clone());
        }
    }
    out.truncate(3);
    out
}

impl Digest {
    pub fn start(&mut self, h: &mut Host, notif: &Notif) {
        self.last_run = now();
        self.publish(h, notif);
    }

    /// idle | busy | ask | ready | error (`digest state` over IPC)
    pub fn state_name(&self) -> &'static str {
        self.phase.name()
    }

    pub fn owns(&self, uid: i64) -> bool {
        uid != 0 && (uid == self.ask_uid || uid == self.card_uid)
    }

    /// Every second: the shown digest follows the list; every 30 s the schedule
    pub fn tick(&mut self, h: &mut Host, notif: &mut Notif, t: u64) {
        let now = now();
        let here: HashSet<u32> = notif.list.iter().map(|n| n.id).collect();
        if self.phase == Phase::Ready {
            self.covered.retain(|id| here.contains(id));
            for l in &mut self.lines {
                l.ids.retain(|id| here.contains(id));
            }
            // (all of them read or gone: the digest goes too)
            if self.covered.is_empty() {
                self.reset(h);
            }
        }
        if self.phase == Phase::Ask && now - self.asked_at > ASK_MS {
            self.cancel(h);
        }
        if t % 30 == 0 {
            let s = dg::Settings::from(h.cfg());
            let minute = dg::local_minute(now);
            let at_time = self.last_minute != 0 && dg::crossed(&s.times, self.last_minute, minute);
            self.last_minute = minute;
            let idle = matches!(self.phase, Phase::Idle | Phase::Ready | Phase::Error);
            if idle && dg::due(&s, dg::pending(&notif.list, &s, &self.covered), now - self.last_run, at_time) {
                self.run(h, notif, false);
            }
            self.feed(h, notif, &s);
        }
        self.publish(h, notif);
    }

    /// Settings → Notifications → Digest's app list
    fn feed(&mut self, h: &mut Host, notif: &Notif, s: &dg::Settings) {
        let rows: Vec<Value> = dg::app_rows(&notif.list, s).iter().map(|r| json!({"name": r.name, "included": r.included, "private": r.private, "messaging": r.messaging})).collect();
        let v = json!(rows);
        let key = v.to_string();
        if key != self.feed_sent {
            self.feed_sent = key;
            h.ask("settings.feed", json!(["notify", {"digestApps": v}]));
        }
    }

    /// What Notification Center shows, when it changed
    pub fn publish(&mut self, h: &mut Host, notif: &Notif) {
        let s = dg::Settings::from(h.cfg());
        let offer = s.enabled && !matches!(self.phase, Phase::Busy | Phase::Ask) && !dg::select(&notif.list, &s).is_empty();
        let lines: Vec<Value> = self.lines.iter().map(|l| json!({"text": l.text, "app": l.app, "n": l.ids.len()})).collect();
        let model = self.model.as_ref().map(|m| m.name.clone()).unwrap_or_default();
        let v = json!({"do": "digest", "state": if s.enabled { self.phase.name() } else { "idle" }, "offer": offer, "model": model, "text": self.note, "lines": lines});
        let key = v.to_string();
        if key != self.told {
            self.told = key;
            h.tell("notifications", v);
        }
    }

    fn reset(&mut self, h: &mut Host) {
        self.cancel.store(0, Ordering::SeqCst);
        self.phase = Phase::Idle;
        self.lines.clear();
        self.covered.clear();
        self.note.clear();
        self.prompt = None;
        self.drop_cards(h);
    }

    fn drop_cards(&mut self, h: &mut Host) {
        for uid in [std::mem::take(&mut self.ask_uid), std::mem::take(&mut self.card_uid)] {
            if uid != 0 {
                island_remove(h, uid);
            }
        }
    }

    fn fail(&mut self, h: &mut Host, notif: &Notif, why: &str) {
        self.cancel.store(0, Ordering::SeqCst);
        self.phase = Phase::Error;
        self.note = why.to_string();
        self.lines.clear();
        self.covered.clear();
        self.prompt = None;
        self.publish(h, notif);
    }

    /// Sum up now (Summarise, or the schedule: `manual` false)
    pub fn run(&mut self, h: &mut Host, notif: &Notif, manual: bool) {
        if matches!(self.phase, Phase::Busy | Phase::Ask) {
            return;
        }
        let s = dg::Settings::from(h.cfg());
        if !s.enabled {
            return;
        }
        let picked = dg::select(&notif.list, &s);
        if picked.is_empty() {
            if manual {
                self.fail(h, notif, "Nothing to sum up. Messages and mail from the apps you include land here.");
            }
            return;
        }
        let prompt = dg::build_prompt(&picked);
        self.covered = prompt.ids.iter().copied().collect();
        self.prompt = Some(prompt);
        self.lines.clear();
        self.note.clear();
        self.model = None;
        self.phase = Phase::Busy;
        self.last_run = now();
        self.drop_cards(h);
        self.gen += 1;
        let gen = self.gen;
        self.cancel.store(gen, Ordering::SeqCst);
        let chosen = crate::ai::selected(h.cfg());
        let (url, wanted) = (s.ollama_url.clone(), s.local_model.clone());
        let send = h.sender(super::NAME);
        // (local first: is Ollama here, with a model? ~1.5 s at most, off the loop)
        std::thread::spawn(move || {
            let names = tessera_core::services::ai::ollama::pulled(&url).unwrap_or_default();
            send(Box::new(super::Msg::Digest(DMsg::Local(gen, dg::pick_local(&names, &wanted, &chosen)))));
        });
        self.publish(h, notif);
    }

    /// The local model's answer is in: use it, else the chosen one (asked about first)
    fn model_found(&mut self, h: &mut Host, notif: &Notif, local: Option<String>) {
        let s = dg::Settings::from(h.cfg());
        let m = match local {
            Some(name) => tessera_core::services::ai::ollama::as_model(&name),
            None => crate::ai::selected(h.cfg()),
        };
        if !m.configured() {
            return self.fail(h, notif, "Add an AI model in Settings → AI, or install Ollama to sum up on this computer.");
        }
        self.model = Some(m.clone());
        if dg::needs_ask(&m, &s) {
            self.phase = Phase::Ask;
            self.asked_at = now();
            // (Notification Center open: its card asks; else the island)
            if !notif.center_open && tessera_core::services::notify::model::island_on(h.cfg()) {
                let (n, color) = (self.covered.len(), accent(h, "purple"));
                self.ask_uid = island_post(
                    h,
                    json!({"kind": "custom", "icon": "sparkle", "title": format!("Send to {}?", m.name),
                        "subtitle": format!("{n} {} for a digest: app names, titles and text only", if n == 1 { "notification" } else { "notifications" }),
                        "color": color, "action": "Send", "action2": "Not now",
                        "more": [{"text": "Don't ask again"}]}),
                    ASK_MS,
                );
            }
            self.publish(h, notif);
            return;
        }
        self.send(h, notif);
    }

    /// Send the prompt to the model (asked about already, or local)
    fn send(&mut self, h: &mut Host, notif: &Notif) {
        let (Some(m), Some(p)) = (self.model.clone(), self.prompt.clone()) else { return };
        if self.ask_uid != 0 {
            island_remove(h, std::mem::take(&mut self.ask_uid));
        }
        self.phase = Phase::Busy;
        let gen = self.gen;
        let cancel = self.cancel.clone();
        let cfg = h.cfg().clone();
        let cached = h.st.shell.get::<Keys>().cloned();
        let send = h.sender(super::NAME);
        std::thread::spawn(move || {
            let fail = |e: String| send(Box::new(super::Msg::Digest(DMsg::Failed(gen, e))));
            let cred = models::credential_provider(&m);
            let mut ks = cached.unwrap_or_default();
            if m.auth != "none" && !ks.has(&cred, &m.key) {
                let mut slots: Vec<String> = keys::SLOTS.iter().map(|s| s.to_string()).collect();
                slots.push(m.key.clone());
                ks.merge(Keys::load(&slots));
            }
            if m.auth != "none" && !ks.has(&cred, &m.key) {
                return fail(format!("Add your {} {} in Settings → AI first.", models::provider_name(&m.provider), models::credential_label(&m).to_lowercase()));
            }
            let opts = Opts { system: p.system.clone(), max_tokens: Some(400), thinking: Some(false), effort: Some("low".into()) };
            let turns = [json!({"role": "user", "text": p.user})];
            let req = match models::build_request(&m, &turns, &opts, &models::Settings::from(&cfg["ai"]), &ks.get(&cred, &m.key)) {
                Ok(r) => r,
                Err(e) => return fail(e),
            };
            let s = send.clone();
            stream(req, models::protocol(&m).to_string(), gen, cancel, move |e| s(Box::new(super::Msg::Digest(DMsg::Ev(e)))));
        });
        self.publish(h, notif);
    }

    /// Not now: nothing is sent; the schedule waits its whole time again
    fn cancel(&mut self, h: &mut Host) {
        self.cancel.store(0, Ordering::SeqCst);
        self.phase = Phase::Idle;
        self.covered.clear();
        self.prompt = None;
        self.last_run = now();
        self.drop_cards(h);
    }

    /// Mark all as read: the notifications it covers leave the list
    fn read(&mut self, h: &mut Host, notif: &mut Notif) {
        let n = self.covered.len() as i64;
        for id in std::mem::take(&mut self.covered) {
            h.tell("notifications", json!({"do": "dismiss", "id": id}));
        }
        notif.unread = (notif.unread - n).max(0);
        notif.publish_unread(h);
        self.reset(h);
    }

    /// A line's group in Notification Center (opened there)
    fn open(&mut self, h: &mut Host, app: &str) {
        h.tell("notifications", json!({"do": "digestOpen", "app": app}));
        h.ask("panels.show", json!(["notificationCenter"]));
    }

    /// Notification Center's acts and the calls: run | send | cancel | never | read | close
    pub fn act(&mut self, h: &mut Host, notif: &mut Notif, what: &str) {
        match what.trim_start_matches("digest.") {
            "run" => self.run(h, notif, true),
            "send" if self.phase == Phase::Ask => self.send(h, notif),
            "never" if self.phase == Phase::Ask => {
                cfg_set("digest.dontAsk", json!(true));
                self.send(h, notif);
            }
            "cancel" if self.phase == Phase::Ask => self.cancel(h),
            "read" if self.phase == Phase::Ready => self.read(h, notif),
            "close" => {
                if self.phase == Phase::Ask {
                    self.cancel(h);
                } else if self.phase != Phase::Busy {
                    self.reset(h);
                }
            }
            _ => {}
        }
        self.publish(h, notif);
    }

    /// The island's buttons on its cards: "1" the action, "2" the second, "more <i>"
    pub fn island_act(&mut self, h: &mut Host, notif: &mut Notif, uid: i64, which: &str) {
        if uid == self.ask_uid {
            self.ask_uid = 0;
            match which {
                "1" => self.act(h, notif, "send"),
                "2" => self.act(h, notif, "cancel"),
                "more 0" => self.act(h, notif, "never"),
                _ => {}
            }
        } else if uid == self.card_uid {
            self.card_uid = 0;
            match which {
                "1" => self.act(h, notif, "read"),
                "2" => h.ask("panels.show", json!(["notificationCenter"])),
                w => {
                    let apps = line_apps(&self.lines);
                    if let Some(app) = w.strip_prefix("more ").and_then(|i| i.parse::<usize>().ok()).and_then(|i| apps.get(i)) {
                        let app = app.clone();
                        self.open(h, &app);
                    }
                }
            }
        }
    }

    pub fn message(&mut self, h: &mut Host, notif: &Notif, m: DMsg) {
        match m {
            DMsg::Local(gen, local) if gen == self.gen && self.phase == Phase::Busy => self.model_found(h, notif, local),
            DMsg::Failed(gen, why) if gen == self.gen && self.phase == Phase::Busy => self.fail(h, notif, &why),
            DMsg::Ev(Event::Done { gen, status, parser, body }) if gen == self.gen && self.phase == Phase::Busy => {
                let m = self.model.clone().unwrap_or_else(Model::none);
                if status != 200 {
                    return self.fail(h, notif, &crate::ai::error_text(&m, status, &body));
                }
                if !parser.error.is_empty() {
                    return self.fail(h, notif, &parser.error);
                }
                let Some(p) = self.prompt.take() else { return };
                let lines = dg::parse_answer(&parser.text, &p);
                if lines.is_empty() {
                    return self.fail(h, notif, "The model didn't give a summary. Try again.");
                }
                self.lines = lines;
                self.phase = Phase::Ready;
                self.cancel.store(0, Ordering::SeqCst);
                self.post_card(h, notif);
                self.publish(h, notif);
            }
            _ => {}
        }
    }

    /// The digest in the island (not over Notification Center, which shows
    /// it; not in a Focus mode)
    fn post_card(&mut self, h: &mut Host, notif: &Notif) {
        if notif.center_open || !tessera_core::services::notify::model::island_on(h.cfg()) || h.state("focus.on").as_bool().unwrap_or(false) {
            return;
        }
        let color = accent(h, "purple");
        let more: Vec<Value> = line_apps(&self.lines).iter().map(|a| json!({"text": a})).collect();
        self.card_uid = island_post(
            h,
            json!({"kind": "custom", "icon": "sparkle", "title": "Digest", "subtitle": dg::one_line(&self.lines),
                "color": color, "action": "Mark all as read", "action2": "Open", "more": more}),
            CARD_MS,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_islands_buttons_are_the_lines_apps() {
        let l = |app: &str| Line { text: "x".into(), ids: vec![1], app: app.into() };
        assert_eq!(line_apps(&[l("Signal"), l(""), l("Signal"), l("Mail"), l("CI"), l("Slack")]), vec!["Signal", "Mail", "CI"]);
        assert_eq!(Phase::Ask.name(), "ask");
    }
}
