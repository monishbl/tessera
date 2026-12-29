//! Screen recording (shell/services/Recorder.qml). gpu-screen-recorder
//! (hardware encoding, system audio and the microphone mixed into one track,
//! pause) when it's installed, else wf-recorder (one audio source, no
//! pause). Started from the recording toolbar (Super+Shift+5, Control
//! Center's Record), Super+Shift+R (an area), Spotlight; the island shows it
//! live with Stop, Pause, mic mute and Discard (the host state `recorder`).
//!
//! `qs ipc call recorder start|stop|pause|discard|undo|toolbar|options|screen`
//! (here also `toggleMic`, `open <file>`, `showInFolder <file>`).
//! Differences: the microphone's level meter (PipeWire peak) isn't read.

use super::service::*;
use super::util;
use serde_json::{json, Value};
use std::process::{Command, Stdio};
use tessera_core::host::Host;

/// Is this stderr gpu-screen-recorder's "can't encode on the GPU"?
/// (the recorder's own words for it only: its usage text and unrelated
/// errors, an unknown monitor or a refused portal, also say "encoder")
pub fn hw_encode_failure(text: &str) -> bool {
    let t = text.to_lowercase();
    ["vaapi", "va-api", "libva", "no h264", "nvenc", "cuda", "vulkan video"].iter().any(|k| t.contains(k))
        || t.lines().any(|l| (l.contains("failed to") || l.contains("could not") || l.contains("unable to")) && (l.contains("encoder") || l.contains("hardware")))
        || t.lines().any(|l| ["h264", "hevc", "av1"].iter().any(|c| l.contains(c)) && (l.contains("not supported") || l.contains("unavailable")))
}

/// Is this gpu-screen-recorder saying it can't run on these graphics at all,
/// its CPU encoder included? It refuses software rendering (a virtual machine
/// without 3D) and nouveau (its gl_get_gpu_info and unsupported_drm_drivers,
/// src/utils.c): wf-recorder records there (29 Dec)
pub fn gsr_cant_run(text: &str) -> bool {
    let t = text.to_lowercase();
    ["software rendering", "no /dev/dri/cardx device found", "failed to get gpu vendor", "opengl environment is not properly setup"].iter().any(|k| t.contains(k))
}

/// The package that encodes video on this computer's graphics card, from its
/// PCI vendor and device ids ("0x8086", "0x0166"): Intel's newer driver knows
/// Broadwell (2014) on; tools/packages.sh has the whole list. None: nothing
/// to install would help (AMD's is in mesa; a virtual machine)
pub fn encoder_package(vendor: &str, device: &str) -> Option<&'static str> {
    match vendor {
        "0x10de" => Some("libva-nvidia-driver"),
        "0x8086" => {
            let id = device.trim_start_matches("0x");
            let old = ["004", "01", "04", "0a0", "0a1", "0a2", "0c", "0d", "0f3", "22b", "2a", "2e"].iter().any(|p| id.starts_with(p));
            Some(if old { "libva-intel-driver" } else { "intel-media-driver" })
        }
        _ => None,
    }
}

/// What to install for this computer's graphics ("": nothing known helps)
fn encoder_hint() -> String {
    let mut out: Vec<&str> = Vec::new();
    for e in std::fs::read_dir("/sys/class/drm").into_iter().flatten().flatten() {
        let n = e.file_name().to_string_lossy().into_owned();
        if !n.starts_with("card") || n.contains('-') {
            continue;
        }
        let read = |f: &str| std::fs::read_to_string(e.path().join("device").join(f)).map(|s| s.trim().to_string()).unwrap_or_default();
        if let Some(p) = encoder_package(&read("vendor"), &read("device")).filter(|p| !out.contains(p)) {
            out.push(p);
        }
    }
    out.sort_unstable();
    if out.is_empty() { String::new() } else { format!("Install {}", out.join(" or ")) }
}

/// "x,y wxh" → gpu-screen-recorder's -region WxH+X+Y
pub fn gsr_region(region: &str) -> String {
    let parse = || -> Option<String> {
        let (pos, size) = region.split_once(' ')?;
        let (x, y) = pos.split_once(',')?;
        let (w, h) = size.split_once('x')?;
        for n in [x, y, w, h] {
            n.parse::<i64>().ok()?;
        }
        Some(format!("{w}x{h}+{x}+{y}"))
    };
    parse().unwrap_or_else(|| region.to_string())
}

/// Mute (Some(true)) or unmute a microphone by its sound-server name (""
/// or "default": the default one): core's sound connection when it has
/// that input, else pactl (PulseAudio or pipewire-pulse), else wpctl for
/// the default one. (wpctl takes PipeWire ids, not these names, so a chosen
/// microphone never muted before)
fn source_mute(h: &Host, mic: &str, muted: Option<bool>) {
    use tessera_core::services::audio::{self, Cmd, Sound};
    let default = mic.is_empty() || mic == "default";
    if let Some(s) = h.st.shell.get::<Sound>() {
        let d = if default { s.source() } else { s.sources.iter().find(|d| d.name == mic) };
        if let Some(d) = d {
            audio::send(Cmd::SourceMute { index: d.index, muted: muted.unwrap_or(!d.muted) });
            return;
        }
    }
    let how = match muted {
        Some(true) => "1",
        Some(false) => "0",
        None => "toggle",
    };
    if util::has("pactl") {
        util::detached(&["pactl", "set-source-mute", if default { "@DEFAULT_SOURCE@" } else { mic }, how]);
    } else if default && util::has("wpctl") {
        util::detached(&["wpctl", "set-mute", "@DEFAULT_AUDIO_SOURCE@", how]);
    }
}

/// Whether that microphone is muted now (core's sound connection; false
/// when it doesn't know it)
fn source_muted(h: &Host, mic: &str) -> bool {
    use tessera_core::services::audio::Sound;
    let default = mic.is_empty() || mic == "default";
    h.st.shell.get::<Sound>().and_then(|s| if default { s.source() } else { s.sources.iter().find(|d| d.name == mic) }).is_some_and(|d| d.muted)
}

/// The recording is there and has something in it (taken as yes on a drive
/// that hasn't answered: the recorder said it wrote it)
pub fn written(file: &str) -> bool {
    tessera_core::away::stat(std::path::Path::new(file)).is_none_or(|s| s.file && s.len > 0)
}

impl ScreenSvc {
    fn rec_cfg_str(h: &Host, k: &str, d: &str) -> String {
        h.cfg()["recorder"][k].as_str().unwrap_or(d).to_string()
    }

    /// Spotlight / Control Center's Record: the area to record, with the mode
    /// bar (its Entire screen and Options; 25 Dec: a toolbar of its own)
    pub(super) fn open_toolbar(&mut self, h: &mut Host) {
        if self.recording {
            return self.stop(h);
        }
        self.select(h, "record");
    }

    /// The recording options (frame rate, format, quality, sound, countdown,
    /// folder) live in the toolbar's Options: this opens it with them showing
    pub(super) fn open_options(&mut self, h: &mut Host) {
        if self.recording {
            return;
        }
        // (the mode bar's Options: the selection ends)
        self.selecting.clear();
        self.toolbar_options = true;
        self.toolbar_record = true;
        self.open_toolbar_panel(h);
    }

    fn open_toolbar_panel(&mut self, h: &mut Host) {
        // said before the panel opens (RustBridge.qml's onOpenChanged)
        h.say(json!({"cmd": "options", "surface": "screentools", "open": self.toolbar_options, "record": self.toolbar_record}));
        self.toolbar_options = false;
        self.refresh_mics(h);
        let scr = focused(h).map(|s| s.name).unwrap_or_default();
        h.ask("panels.show", json!(["screenTools", scr]));
    }

    /// Start what the toolbar has selected
    pub(super) fn record_area(&mut self, h: &mut Host, area: &str) {
        util::cfg_set("recorder.area", json!(area));
        if area == "screen" {
            self.record_screen(h);
        } else {
            self.select(h, if area == "window" { "record-window" } else { "record" });
        }
    }

    pub(super) fn record_screen(&mut self, h: &mut Host) {
        h.ask("panels.closeOpen", json!([]));
        let out = focused(h).map(|s| s.name).unwrap_or_default();
        self.start(h, json!({"output": out}));
    }

    /// A region was chosen to record (ScreenTools.startRecording)
    pub(super) fn start_recording(&mut self, h: &mut Host, geo: String) {
        self.start(h, json!({"region": geo}));
    }

    // ── Microphones ─────────────────────────────────────────────────────
    pub(super) fn refresh_mics(&mut self, h: &mut Host) {
        let send = h.sender("ScreenTools");
        // (core's sound reading first: no pactl needed, plain PulseAudio or PipeWire)
        if let Some(s) = h.st.shell.get::<tessera_core::services::audio::Sound>().filter(|s| s.up && !s.sources.is_empty()) {
            let list: Vec<Value> = s.sources.iter().map(|d| json!({"name": d.name, "description": if d.description.is_empty() { d.name.clone() } else { d.description.clone() }})).collect();
            send(Box::new(Mics(list)));
            return;
        }
        std::thread::spawn(move || {
            let out = Command::new("pactl").args(["-f", "json", "list", "sources"]).stdin(Stdio::null()).stderr(Stdio::null()).output();
            let list: Vec<Value> = out
                .ok()
                .and_then(|o| serde_json::from_slice::<Value>(&o.stdout).ok())
                .and_then(|v| v.as_array().cloned())
                .map(|a| {
                    a.into_iter()
                        .filter(|s| s["monitor_source"].as_str().map_or(true, |m| m.is_empty()) && !s["name"].as_str().unwrap_or("").ends_with(".monitor"))
                        .map(|s| {
                            let name = s["name"].as_str().unwrap_or("").to_string();
                            let d = s["description"].as_str().filter(|d| !d.is_empty()).unwrap_or(&name).to_string();
                            json!({"name": name, "description": d})
                        })
                        .collect()
                })
                .unwrap_or_default();
            send(Box::new(Mics(list)));
        });
    }

    /// Mute / unmute the microphone being recorded (restored when it ends)
    /// (the microphone the recording started with, even if Settings changed since)
    pub(super) fn toggle_mic(&mut self, h: &mut Host) {
        if !self.recording || self.mic_source.is_empty() {
            return;
        }
        let mic = self.mic_source.clone();
        source_mute(h, &mic, Some(!self.mic_muted));
        self.mic_muted = !self.mic_muted;
    }

    /// The screen locked while recording: the microphone goes quiet (the
    /// lock screen and the room aren't recorded with sound)
    pub(super) fn mute_for_lock(&mut self, h: &mut Host) {
        if self.recording && !self.mic_source.is_empty() && !self.mic_muted {
            let mic = self.mic_source.clone();
            source_mute(h, &mic, Some(true));
            self.mic_muted = true;
        }
    }

    /// The screen locked: a recording running (and not already ending or
    /// being discarded) is stopped the normal way, so its file is finished
    /// and saved; true when settled() should call stop()
    pub(super) fn lock_stops_recording(&mut self) -> bool {
        if self.rec_pid.is_none() || self.rec_stopping || self.discarding {
            return false;
        }
        self.stopped_by_lock = true;
        true
    }

    fn restore_mic(&mut self, h: &mut Host) {
        // (what it was before the recording: muted stays muted, and only
        // that microphone is touched)
        if !self.mic_source.is_empty() && self.mic_muted != self.mic_was_muted {
            let mic = self.mic_source.clone();
            source_mute(h, &mic, Some(self.mic_was_muted));
        }
        self.mic_muted = false;
        self.mic_source.clear();
    }

    // ── Countdown ───────────────────────────────────────────────────────
    pub(super) fn cancel_countdown(&mut self) {
        self.tick_gen += 1;
        self.countdown = 0;
        self.pending = None;
    }

    pub(super) fn tick(&mut self, h: &mut Host, gen: u64) {
        if gen != self.tick_gen || self.countdown <= 0 {
            return;
        }
        self.countdown -= 1;
        if self.countdown <= 0 {
            self.tick_gen += 1;
            if let Some(p) = self.pending.take() {
                self.launch(h, p, false, false);
            }
        } else {
            util::later(h.sender("ScreenTools"), 1000, Box::new(Tick(gen)));
        }
    }

    // ── Start / stop ────────────────────────────────────────────────────
    /// what: { output: "DP-1" } (a whole display) or { region: "x,y wxh" }
    pub(super) fn start(&mut self, h: &mut Host, what: Value) {
        if self.recording || self.countdown > 0 || self.rec_starting || self.locked {
            return;
        }
        if !self.available() {
            return self.no_recorder(h);
        }
        h.ask("panels.closeOpen", json!([]));
        let n = h.cfg()["recorder"]["countdown"].as_i64().unwrap_or(0).max(0);
        if n > 0 {
            self.pending = Some(what);
            self.countdown = n;
            self.tick_gen += 1;
            util::later(h.sender("ScreenTools"), 1000, Box::new(Tick(self.tick_gen)));
        } else {
            // (a second start before this arrives starts nothing: key repeat,
            // a double click, IPC twice)
            self.rec_starting = true;
            util::later(h.sender("ScreenTools"), 0, Box::new(StartRec(what)));
        }
    }

    /// No gpu-screen-recorder and no wf-recorder: said, with what to install
    pub(super) fn no_recorder(&mut self, h: &mut Host) {
        let why = "Install gpu-screen-recorder (or wf-recorder) to record the screen.";
        if self.island_says(h) {
            util::island_post(h, json!({"kind": "recording", "icon": "warning-circle", "title": "Install a screen recorder", "subtitle": why, "color": "danger"}), 6000);
        } else {
            tessera_core::util::notify("Screen Recording", "", "normal", "Install a screen recorder", why);
        }
    }

    /// Without hardware encoding (Intel without intel-media-driver, NVIDIA
    /// without libva-nvidia-driver, a VM) gpu-screen-recorder exits at once;
    /// launch() then runs it again once with the CPU encoder (H.264 only)
    pub(super) fn launch(&mut self, h: &mut Host, what: Value, cpu: bool, keep_file: bool) {
        self.rec_starting = false;
        // (a start posted just before the lock: nothing is recorded while locked)
        if self.locked {
            return;
        }
        // (one recorder at a time: a second would take over rec_pid and the
        // first could not be stopped from the shell)
        if what.is_null() || self.rec_pid.is_some() {
            return;
        }
        self.last_what = Some(what.clone());
        self.cpu_encoding = cpu;
        let folder = self.folder(h);
        if !keep_file {
            self.file = format!("{}/Screen Recording {}.mp4", folder, util::stamp(false));
        }
        let cfg = h.cfg()["recorder"].clone();
        let mic = cfg["mic"].as_str().unwrap_or("").to_string();
        let fps = cfg["fps"].as_i64().filter(|f| *f > 0).unwrap_or(60).to_string();
        let mut audio: Vec<String> = Vec::new();
        if cfg["systemAudio"].as_bool().unwrap_or(true) {
            audio.push("default_output".into());
        }
        if !mic.is_empty() {
            audio.push(if mic == "default" { "default_input".into() } else { mic.clone() });
        }
        let mut cmd: Vec<String>;
        let mut ask_sink = false;
        if self.gsr() {
            cmd = vec!["gpu-screen-recorder".into()];
            if let Some(region) = what["region"].as_str() {
                cmd.extend(["-w".into(), "region".into(), "-region".into(), gsr_region(region)]);
            } else {
                cmd.extend(["-w".into(), what["output"].as_str().filter(|o| !o.is_empty()).unwrap_or("screen").to_string()]);
            }
            let codec = if cpu { "h264".to_string() } else { cfg["codec"].as_str().filter(|c| !c.is_empty()).unwrap_or("h264").to_string() };
            // the CPU encoder only does H.264
            cmd.extend([
                "-f".into(), fps, "-k".into(), codec, "-q".into(), cfg["quality"].as_str().filter(|c| !c.is_empty()).unwrap_or("high").to_string(),
                "-c".into(), "mp4".into(), "-cursor".into(), if cfg["cursor"].as_bool().unwrap_or(true) { "yes".into() } else { "no".into() },
            ]);
            if cpu {
                cmd.extend(["-encoder".into(), "cpu".into()]);
            }
            if !audio.is_empty() {
                cmd.extend(["-a".into(), audio.join("|")]); // one track, mixed
            }
            cmd.extend(["-o".into(), self.file.clone()]);
        } else {
            // wf-recorder: one audio source (the microphone if chosen, else
            // what's playing, through the output's monitor)
            cmd = vec!["wf-recorder".into(), "-r".into(), fps, "-f".into(), self.file.clone()];
            if let Some(region) = what["region"].as_str() {
                cmd.extend(["-g".into(), region.into()]);
            } else if let Some(o) = what["output"].as_str().filter(|o| !o.is_empty()) {
                cmd.extend(["-o".into(), o.into()]);
            }
            if !mic.is_empty() {
                cmd.push(format!("--audio={}", if mic == "default" { "default" } else { mic.as_str() }));
            } else if cfg["systemAudio"].as_bool().unwrap_or(true) {
                // (core's reading first: pactl isn't always installed)
                let known = h.st.shell.get::<tessera_core::services::audio::Sound>().map(|s| s.default_sink.clone()).unwrap_or_default();
                // (else asked by the recorder's own shell, with a time limit: a
                // sound server that hangs held this whole shell here, 24 Dec)
                if known.is_empty() {
                    ask_sink = true;
                } else {
                    cmd.push(format!("--audio={known}.monitor"));
                }
            }
        }
        // (setpriv: if the shell dies, the recording is finished and stops
        // with it, rather than carrying on with no indicator and filling the disk)
        let run = if ask_sink {
            "mkdir -p \"$1\" && shift && s=$(timeout -k 1 3 pactl get-default-sink 2>/dev/null); s=${s:+$s.monitor}; exec \"$@\" \"--audio=${s:-default}\""
        } else {
            "mkdir -p \"$1\" && shift && exec \"$@\""
        };
        let mut full: Vec<String> = ["setpriv", "--pdeathsig", "INT", "--", "sh", "-c", run, "sh"].iter().map(|s| s.to_string()).collect();
        full.push(folder);
        full.extend(cmd);
        self.discarding = false;
        self.rec_stopping = false;
        self.stopped_by_lock = false;
        self.paused = false;
        let mut command = Command::new(&full[0]);
        command.args(&full[1..]).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::piped());
        util::default_signals(&mut command); // (so it hears the stop)
        let child = command.spawn();
        let mut child = match child {
            Ok(c) => c,
            Err(_) => return self.rec_failed(h, "The recorder couldn't be started. Try again, or check that the display is still connected."),
        };
        self.rec_gen += 1;
        let gen = self.rec_gen;
        self.rec_pid = Some(child.id() as i32);
        self.recording = true;
        // the microphone recorded and how it was: put back as it was at the end
        self.mic_source = mic.clone();
        self.mic_was_muted = !mic.is_empty() && source_muted(h, &mic);
        self.mic_muted = self.mic_was_muted;
        self.started = tessera_core::util::now_ms();
        // (24 Dec: wf-recorder takes one source; with the microphone on, the
        // computer's sound was missing and nothing said so)
        let lost = lost_sound(self.gsr(), &mic, cfg["systemAudio"].as_bool().unwrap_or(true));
        if self.island_says(h) {
            let (sub, ms) = if lost { (LOST_SOUND.to_string(), 7000) } else { (format!("Stop it here or with {}", tessera_core::mainkey::said("SUPER SHIFT R")), 3000) };
            util::island_post(h, json!({"kind": "recording", "icon": "record", "title": "Recording", "subtitle": sub, "color": "danger"}), ms);
        } else if lost {
            tessera_core::util::notify("Screen Recording", "", "normal", "Recording the microphone only", LOST_SOUND);
        }
        let send = h.sender("ScreenTools");
        std::thread::spawn(move || {
            use std::io::Read;
            let mut err = String::new();
            if let Some(mut e) = child.stderr.take() {
                let _ = e.read_to_string(&mut err);
            }
            // (killed by a signal: 128 + its number, as a shell says it)
            let code = child.wait().ok().map(|s| {
                use std::os::unix::process::ExitStatusExt;
                s.code().unwrap_or_else(|| 128 + s.signal().unwrap_or(0))
            }).unwrap_or(-1);
            send(Box::new(RecExit(gen, code, err)));
        });
    }

    pub(super) fn stop(&mut self, _h: &mut Host) {
        if self.countdown > 0 {
            return self.cancel_countdown();
        }
        let Some(p) = self.rec_pid else { return };
        if self.paused && self.gsr() {
            unsafe { libc::kill(p, libc::SIGUSR2) }; // resume first, so the end is written
        }
        unsafe { libc::kill(p, libc::SIGINT) }; // stop and finish the file
        // (a recorder waiting on a frame or a stuck encoder doesn't end on
        // SIGINT: SIGTERM after 4 s, SIGKILL 3 s after that)
        if !self.rec_stopping {
            self.rec_stopping = true;
            util::later(_h.sender("ScreenTools"), 4000, Box::new(RecEscalate(self.rec_gen, 1)));
        }
    }

    /// Stop not heard: harder, as long as it's still the same recording
    pub(super) fn rec_escalate(&mut self, h: &mut Host, gen: u64, step: u8) {
        let Some(p) = self.rec_pid.filter(|_| gen == self.rec_gen && self.rec_stopping) else { return };
        if step == 1 {
            eprintln!("Recorder: no end 4 s after SIGINT, sending SIGTERM to {p}");
            unsafe { libc::kill(p, libc::SIGTERM) };
            util::later(h.sender("ScreenTools"), 3000, Box::new(RecEscalate(gen, 2)));
        } else {
            eprintln!("Recorder: still running, SIGKILL to {p}");
            unsafe { libc::kill(p, libc::SIGKILL) };
        }
    }

    pub(super) fn toggle_pause(&mut self, _h: &mut Host) {
        let Some(p) = self.rec_pid else { return };
        if !self.gsr() {
            return;
        }
        unsafe { libc::kill(p, libc::SIGUSR2) }; // pause / resume
        let now = tessera_core::util::now_ms();
        if self.paused {
            self.started += now - self.paused_at;
        } else {
            self.paused_at = now;
        }
        self.paused = !self.paused;
    }

    /// Discard: stop, and throw the file away unless Undo is pressed within 8 s
    pub(super) fn discard(&mut self, h: &mut Host) {
        if self.rec_pid.is_none() {
            return;
        }
        self.discarding = true;
        self.stop(h);
    }

    pub(super) fn undo_discard(&mut self, h: &mut Host) {
        let f = std::mem::take(&mut self.discarded);
        if !f.is_empty() {
            self.saved(h, &f);
        }
    }

    pub(super) fn drop_now(&mut self, file: String) {
        if self.discarded == file && !file.is_empty() {
            util::detached(&["rm", "-f", "--", &file]);
            self.discarded.clear();
        }
    }

    fn island_says(&self, h: &Host) -> bool {
        let i = &h.cfg()["island"];
        i["enabled"].as_bool().unwrap_or(true) && i["events"].as_array().is_some_and(|e| e.iter().any(|x| x == "recording"))
    }

    pub(super) fn rec_exited(&mut self, h: &mut Host, gen: u64, code: i32, err: String) {
        if gen != self.rec_gen {
            return;
        }
        self.rec_pid = None;
        let stopping = std::mem::take(&mut self.rec_stopping);
        let by_lock = std::mem::take(&mut self.stopped_by_lock);
        // asked to stop and ended by a signal (INT 130, TERM 143, KILL 137):
        // whatever was written is the recording
        let code = if stopping && [130, 143, 137, 255].contains(&code) && written(&self.file) { 0 } else { code };
        self.restore_mic(h);
        self.recording = false;
        self.paused = false;
        let f = self.file.clone();
        if self.discarding {
            self.discarding = false;
            // a second Discard within the Undo time: the first one is final now
            if !self.discarded.is_empty() && self.discarded != f {
                util::detached(&["rm", "-f", "--", &self.discarded.clone()]);
            }
            self.discarded = f.clone();
            util::later(h.sender("ScreenTools"), 8000, Box::new(DropNow(f.clone())));
            self.dropped(h, &f);
        } else if code != 0 && code != 130 && code != 255 {
            // no hardware encoder: once more on the CPU, same file
            if self.gsr() && !self.cpu_encoding && !self.locked && tessera_core::util::now_ms() - self.started < 10000 && hw_encode_failure(&err) {
                eprintln!("Recorder: hardware encoding failed, retrying on the CPU: {}", err.trim().lines().last().unwrap_or(""));
                if let Some(w) = self.last_what.clone() {
                    return self.launch(h, w, true, true);
                }
            }
            // it can't run here at all: the other recorder, from now on
            if self.gsr() && self.tool(2) && !self.locked && tessera_core::util::now_ms() - self.started < 10000 && gsr_cant_run(&err) {
                eprintln!("Recorder: gpu-screen-recorder can't use these graphics, wf-recorder instead: {}", err.trim().lines().last().unwrap_or(""));
                self.gsr_no = true;
                if let Some(w) = self.last_what.clone() {
                    return self.launch(h, w, false, true);
                }
            }
            let e = err.lines().filter(|l| !l.trim().is_empty()).last().unwrap_or("").to_string();
            if self.cpu_encoding && hw_encode_failure(&err) {
                let hint = encoder_hint();
                self.rec_failed(h, &format!("Your graphics card can't encode video now, and the CPU encoder failed too. {}.", if hint.is_empty() { "Install wf-recorder".to_string() } else { format!("{hint}, or wf-recorder") }));
            } else if !e.is_empty() {
                self.rec_failed(h, &e);
            } else {
                self.rec_failed(h, &format!("The recorder stopped (code {code}). Try again, or check that the display is still connected."));
            }
        } else if !written(&f) {
            // (ended "fine" with nothing written: stopped before its first
            // frame, or a folder it couldn't write to. "Recording saved"
            // then pointed at no file)
            eprintln!("Recorder: ended (code {code}) without a file: {}", err.trim().lines().last().unwrap_or(""));
            self.rec_failed(h, "Nothing was recorded. Try again, and record for a moment longer.");
        } else {
            if by_lock {
                self.saved_on_lock(h, &f);
            } else {
                self.saved(h, &f);
            }
            // (said when there's something to install; else it's just how it records here)
            let hint = if self.cpu_encoding { encoder_hint() } else { String::new() };
            if !hint.is_empty() {
                if self.island_says(h) {
                    util::island_post(h, json!({"kind": "recording", "icon": "info", "title": "Recorded with the CPU", "subtitle": hint, "color": "orange"}), 8000);
                } else {
                    util::notify("Screen Recording", "Recorded with the CPU", &format!("Your graphics card can't encode video now. {hint} to record with it."));
                }
            }
        }
    }

    fn base(f: &str) -> &str {
        f.rsplit('/').next().unwrap_or(f)
    }

    /// Recorder.saved: the island says it, else a notification with Open / Show in folder
    fn saved(&mut self, h: &mut Host, f: &str) {
        if self.island_says(h) {
            util::island_post(h, json!({"kind": "recording", "icon": "record", "title": "Recording saved", "subtitle": Self::base(f), "color": "danger",
                "more": [{"text": "Open", "call": "recorder.open", "args": [f]}, {"text": "Show in folder", "call": "recorder.showInFolder", "args": [f]}]}), 6000);
            return;
        }
        let m = util::file_manager(h.cfg());
        util::detached(&[
            "sh", "-c",
            "a=$(timeout 600 notify-send -a 'Screen Recording' -i video-x-generic -A open=Open -A folder='Show in folder' 'Recording saved' \"$(basename \"$1\")\"); [ \"$a\" = open ] && xdg-open \"$1\"; [ \"$a\" = folder ] && ${2:-xdg-open} \"$(dirname \"$1\")\"",
            "sh", f, &m,
        ]);
    }

    /// Stopped because the screen locked: always a notification (the island
    /// isn't seen behind the lock screen; the notification waits in the
    /// list), with the same Open / Show in folder as a finished recording
    fn saved_on_lock(&mut self, h: &mut Host, f: &str) {
        let m = util::file_manager(h.cfg());
        util::detached(&[
            "sh", "-c",
            "a=$(timeout 3600 notify-send -a 'Screen Recording' -i video-x-generic -A open=Open -A folder='Show in folder' \"$3\" \"$(basename \"$1\")\"); [ \"$a\" = open ] && xdg-open \"$1\"; [ \"$a\" = folder ] && ${2:-xdg-open} \"$(dirname \"$1\")\"",
            "sh", f, &m, saved_title(true),
        ]);
    }

    fn rec_failed(&mut self, h: &mut Host, why: &str) {
        if self.island_says(h) {
            util::island_post(h, json!({"kind": "recording", "icon": "warning-circle", "title": "Recording didn't work", "subtitle": why, "color": "danger"}), 6000);
        } else {
            tessera_core::util::notify("Screen Recording", "", "critical", "Recording didn't work", why);
        }
    }

    fn dropped(&mut self, h: &mut Host, f: &str) {
        if self.island_says(h) {
            util::island_post(h, json!({"kind": "recording", "icon": "trash", "title": "Recording discarded", "subtitle": Self::base(f), "color": "danger",
                "more": [{"text": "Undo", "call": "recorder.undo", "args": []}]}), 8000);
            return;
        }
        // (Undo asks the shell back: shell-ipc.sh call recorder undo)
        let ipc = util::script("shell-ipc.sh");
        util::detached(&[
            "sh", "-c",
            "a=$(timeout 600 notify-send -a 'Screen Recording' -t 8000 -A undo=Undo 'Recording discarded' \"$(basename \"$1\")\"); [ \"$a\" = undo ] && \"$2\" call recorder undo",
            "sh", f, &ipc,
        ]);
    }
}

/// The title of the "saved" alert: a recording the lock stopped says why
pub(super) fn saved_title(by_lock: bool) -> &'static str {
    if by_lock { "Recording saved \u{2014} the screen locked" } else { "Recording saved" }
}

/// Both the microphone and the computer's sound are wanted, but the recorder
/// (wf-recorder) can take only one: the microphone is
fn lost_sound(gsr: bool, mic: &str, system: bool) -> bool {
    !gsr && !mic.is_empty() && system
}

const LOST_SOUND: &str = "Only the microphone: install gpu-screen-recorder to record the computer's sound with it";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_recorder_that_drops_the_computers_sound_says_so() {
        assert!(lost_sound(false, "default", true));
        // gpu-screen-recorder mixes both; one source alone loses nothing
        assert!(!lost_sound(true, "default", true) && !lost_sound(false, "", true) && !lost_sound(false, "default", false));
    }

    #[test]
    fn the_lock_stops_a_running_recording_once() {
        let mut s = ScreenSvc::new();
        // nothing recording: nothing to stop
        assert!(!s.lock_stops_recording());
        assert!(!s.stopped_by_lock);
        // recording: stopped, and the save will say the lock did it
        s.rec_pid = Some(1);
        s.recording = true;
        assert!(s.lock_stops_recording());
        assert!(s.stopped_by_lock);
        // already ending (Stop pressed, or the lock's stop sent): not again
        s.rec_stopping = true;
        assert!(!s.lock_stops_recording());
        // being discarded: the discard wins, no "saved"
        let mut d = ScreenSvc::new();
        d.rec_pid = Some(1);
        d.discarding = true;
        assert!(!d.lock_stops_recording());
        assert!(!d.stopped_by_lock);
    }

    #[test]
    fn a_lock_stop_says_why_it_was_saved() {
        assert_eq!(saved_title(false), "Recording saved");
        assert_eq!(saved_title(true), "Recording saved \u{2014} the screen locked");
    }

    #[test]
    fn regions_become_gsr_regions() {
        assert_eq!(gsr_region("100,50 800x600"), "800x600+100+50");
        assert_eq!(gsr_region("-1920,0 1920x1080"), "1920x1080+-1920+0");
        assert_eq!(gsr_region("odd"), "odd");
    }

    #[test]
    fn a_recording_counts_only_when_its_file_has_something() {
        let d = std::env::temp_dir().join(format!("tessera-rec-test-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let (empty, full) = (d.join("empty.mp4"), d.join("full.mp4"));
        std::fs::write(&empty, b"").unwrap();
        std::fs::write(&full, b"ftyp").unwrap();
        assert!(written(&full.to_string_lossy()));
        assert!(!written(&empty.to_string_lossy()));
        assert!(!written(&d.join("none.mp4").to_string_lossy()));
        assert!(!written(&d.to_string_lossy()));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn graphics_the_gpu_recorder_refuses_go_to_the_other_one() {
        assert!(gsr_cant_run("gsr error: your opengl environment is not properly setup. It's using llvmpipe (software rendering) for opengl instead of your graphics card. Please make sure your graphics driver is properly installed"));
        assert!(gsr_cant_run("gsr error: failed to get gpu vendor"));
        assert!(!gsr_cant_run("gsr error: failed to create vaapi context"));
        assert!(!gsr_cant_run("Error: unknown monitor DP-9"));
        // (only a warning: it goes on)
        assert!(!gsr_cant_run("gsr warning: unknown (unsupported) gpu vendor: Foo, renderer: Bar, recording may not work but continuing anyways"));
    }

    #[test]
    fn the_encoder_to_install_follows_the_card() {
        assert_eq!(encoder_package("0x8086", "0x0166"), Some("libva-intel-driver")); // Ivy Bridge
        assert_eq!(encoder_package("0x8086", "0x22b1"), Some("libva-intel-driver")); // Braswell
        assert_eq!(encoder_package("0x8086", "0x1616"), Some("intel-media-driver")); // Broadwell
        assert_eq!(encoder_package("0x8086", "0x0a84"), Some("intel-media-driver")); // Apollo Lake, beside Haswell's 0a..
        assert_eq!(encoder_package("0x8086", "0x64a0"), Some("intel-media-driver")); // Lunar Lake (xe)
        assert_eq!(encoder_package("0x10de", "0x25a2"), Some("libva-nvidia-driver"));
        for (v, d) in [("0x1002", "0x73df"), ("0x1af4", "0x1050"), ("0x1234", "0x1111"), ("", "")] {
            assert_eq!(encoder_package(v, d), None);
        }
    }

    #[test]
    fn missing_encoders_are_told_apart() {
        assert!(hw_encode_failure("Error: failed to create vaapi context"));
        assert!(!hw_encode_failure("permission denied"));
        // (its usage text and other errors say "encoder" too)
        assert!(!hw_encode_failure("usage: gpu-screen-recorder -w <window_id|monitor> [-encoder gpu|cpu]"));
        assert!(!hw_encode_failure("Error: unknown monitor DP-9, encoding stopped"));
        assert!(hw_encode_failure("gsr error: failed to open the video encoder"));
    }
}
