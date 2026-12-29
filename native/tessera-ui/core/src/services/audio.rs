//! Sound (service "audio"): the default output and input with their volume
//! and mute, every output and input, and the apps playing (their streams),
//! read from the sound server over PulseAudio's protocol (pulse.rs; PipeWire
//! answers it through pipewire-pulse). A thread subscribes to the server's
//! events and sends a fresh `Sound` after each burst; another applies what
//! the surfaces ask (`send`), coalescing a drag's many volumes into the
//! newest. Shared by the OSD and, later, the Control Center.
//!
//! Volumes are 0..1 of 100% on the same cubic scale as the shell's Audio
//! (Quickshell's PipeWire), pactl and wpctl.

use super::pulse::{self, Conn, Reader, Tags};
use crate::Msg;
use smithay_client_toolkit::reexports::calloop::channel::Sender;
use std::sync::{mpsc, Mutex, OnceLock};
use std::time::{Duration, Instant};

/// An output (sink) or input (source)
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Device {
    pub index: u32,
    /// the server's name for it (alsa_output.pci-…)
    pub name: String,
    pub description: String,
    /// node.nick: a short name, when the server has one
    pub nick: String,
    pub volume: f64,
    pub muted: bool,
    pub channels: u8,
    /// on Bluetooth (device.api bluez5)
    pub bluetooth: bool,
}

/// An app playing sound (a sink input)
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Stream {
    pub index: u32,
    /// application.name, else media.name
    pub name: String,
    /// application.process.binary
    pub binary: String,
    /// application.icon-name, else application.id
    pub icon: String,
    pub volume: f64,
    pub muted: bool,
    pub channels: u8,
    /// the output (sink) it plays to, by index
    pub sink: u32,
    /// paused (corked): not playing now
    pub corked: bool,
    /// a level meter's or a monitor's stream, not an app's sound
    pub meter: bool,
    /// application.process.id (0: not said)
    pub pid: u32,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Sound {
    /// the sound server answered
    pub up: bool,
    pub default_sink: String,
    pub default_source: String,
    pub sinks: Vec<Device>,
    /// inputs, without the outputs' monitors
    pub sources: Vec<Device>,
    pub streams: Vec<Stream>,
}

impl Sound {
    pub fn sink(&self) -> Option<&Device> {
        self.sinks.iter().find(|d| d.name == self.default_sink)
    }
    pub fn source(&self) -> Option<&Device> {
        self.sources.iter().find(|d| d.name == self.default_source)
    }
    pub fn volume(&self) -> f64 {
        self.sink().map_or(0.0, |d| d.volume)
    }
    pub fn muted(&self) -> bool {
        self.sink().is_some_and(|d| d.muted)
    }
    pub fn mic_volume(&self) -> f64 {
        self.source().map_or(0.0, |d| d.volume)
    }
    pub fn mic_muted(&self) -> bool {
        self.source().is_some_and(|d| d.muted)
    }
}

/// PipeWire's stand-in output when the computer has none (no sound card, or
/// a monitor's speakers unplugged): its "Dummy Output" plays to nobody, so
/// it isn't listed as one (29 Dec)
pub fn nowhere(d: &Device) -> bool {
    d.name == "auto_null"
}

/// What a device is called, as Audio.nameOf: its nickname, description or name
pub fn name_of(d: &Device) -> String {
    [&d.nick, &d.description, &d.name].into_iter().find(|s| !s.is_empty()).cloned().unwrap_or_default()
}

/// What an output or input is called in a list, as AudioStreams.outputName:
/// its description first
pub fn list_name(d: &Device) -> String {
    [&d.description, &d.nick, &d.name].into_iter().find(|s| !s.is_empty()).cloned().unwrap_or_default()
}

/// Short event sounds (the shell's own clicks) come and go too fast to mix
/// (AudioStreams.eventPlayers)
pub const EVENT_PLAYERS: &[&str] = &["pw-play", "pw-cat", "paplay", "aplay", "canberra-gtk-play"];

// ── Reading the server's records ────────────────────────────────────────────

fn prop<'a>(props: &'a [(String, String)], k: &str) -> &'a str {
    props.iter().find(|(n, _)| n == k).map_or("", |(_, v)| v.as_str())
}

/// Each device's and stream's channel levels as last read, by Cmd::key: a
/// volume set keeps their balance (scaled, as pactl's relative set), not one
/// level for every channel
static LEVELS: Mutex<Option<std::collections::HashMap<(u8, u32), Vec<u32>>>> = Mutex::new(None);

fn remember_levels(key: (u8, u32), vol: &[u32]) {
    if let Ok(mut l) = LEVELS.lock() {
        l.get_or_insert_with(Default::default).insert(key, vol.to_vec());
    }
}

/// Only the levels of the devices and streams there now
fn forget_gone(levels: &mut std::collections::HashMap<(u8, u32), Vec<u32>>, now: &Sound) {
    levels.retain(|(kind, index), _| match kind {
        0 => now.sinks.iter().any(|d| d.index == *index),
        1 => now.sources.iter().any(|d| d.index == *index),
        _ => now.streams.iter().any(|x| x.index == *index),
    });
}

/// The channels' raw levels for an average of `v` (0..1): `levels` scaled
/// when they're known for these channels and not all silent, else `v` on
/// each; none above 100%
pub fn scaled_levels(levels: Option<&[u32]>, channels: u8, v: f64) -> Vec<u32> {
    let flat = (v.max(0.0) * pulse::NORM).round() as u32;
    let n = channels.max(1) as usize;
    match levels.filter(|l| l.len() == n && l.iter().any(|&x| x > 0)) {
        Some(l) => {
            let avg = pulse::average(l) * pulse::NORM;
            l.iter().map(|&x| ((x as f64) * flat as f64 / avg).round().min(pulse::NORM) as u32).collect()
        }
        None => vec![flat; n],
    }
}

/// One sink or source record (they share their layout up to the formats);
/// with whether it's a monitor of an output (sources only)
pub fn device(r: &mut Reader, v: u32, sink: bool) -> Option<(Device, bool)> {
    let index = r.u32()?;
    let name = r.string()?;
    let description = r.string()?;
    r.skip_n(3)?; // sample spec, channel map, owner module
    let vol = r.cvolume()?;
    remember_levels((if sink { 0 } else { 1 }, index), &vol);
    let muted = r.bool()?;
    let monitor_of = r.u32()?;
    r.skip_n(4)?; // monitor (of) name, latency, driver, flags
    let mut props = Vec::new();
    if v >= 13 {
        props = r.proplist()?;
        r.skip()?; // configured latency
    }
    if v >= 15 {
        r.skip_n(4)?; // base volume, state, volume steps, card
    }
    if v >= 16 {
        let ports = r.u32()?;
        let each = 3 + usize::from(v >= 24) + 2 * usize::from(v >= 34);
        r.skip_n(ports as usize * each)?;
        r.skip()?; // the active port
    }
    if v >= if sink { 21 } else { 22 } {
        let n = r.u8()?;
        r.skip_n(n as usize)?;
    }
    let d = Device {
        index,
        nick: prop(&props, "node.nick").to_string(),
        bluetooth: prop(&props, "device.api") == "bluez5",
        name,
        description,
        volume: pulse::average(&vol),
        muted,
        channels: vol.len() as u8,
    };
    Some((d, !sink && monitor_of != pulse::INVALID))
}

/// One sink input record
pub fn stream(r: &mut Reader, v: u32) -> Option<Stream> {
    let index = r.u32()?;
    let media = r.string()?;
    r.skip_n(2)?; // owner module, client
    let sink = r.u32()?;
    r.skip_n(2)?; // sample spec, channel map
    let vol = r.cvolume()?;
    remember_levels((4, index), &vol);
    r.skip_n(4)?; // buffer and sink latency, resample method, driver
    let muted = if v >= 11 { r.bool()? } else { false };
    let props = if v >= 13 { r.proplist()? } else { Vec::new() };
    let corked = if v >= 19 { r.bool()? } else { false };
    if v >= 20 {
        r.skip_n(2)?; // has volume, volume writable
    }
    if v >= 21 {
        r.skip()?; // format
    }
    let first = |ks: &[&str]| ks.iter().map(|k| prop(&props, k)).find(|s| !s.is_empty()).unwrap_or("").to_string();
    Some(Stream {
        index,
        name: { let n = first(&["application.name", "media.name"]); if n.is_empty() { media.clone() } else { n } },
        binary: first(&["application.process.binary"]),
        icon: first(&["application.icon-name", "application.id"]),
        volume: pulse::average(&vol),
        muted,
        channels: vol.len() as u8,
        sink,
        corked,
        meter: is_meter(&props, &media),
        pid: prop(&props, "application.process.id").parse().unwrap_or(0),
    })
}

/// A stream that only measures or mirrors sound (a peak meter, a monitor,
/// a loopback), not an app playing: by its properties or its media name
pub fn is_meter(props: &[(String, String)], media: &str) -> bool {
    let yes = |k: &str| prop(props, k) == "true";
    let media = media.to_lowercase();
    yes("stream.monitor")
        || yes("stream.capture.sink")
        || yes("pulse.peak_detect")
        || media.contains("peak detect")
        || prop(props, "media.role").eq_ignore_ascii_case("monitor")
        || prop(props, "node.name").to_lowercase().contains("peak")
}

/// The server's defaults: (output, input) names
pub fn defaults(r: &mut Reader) -> Option<(String, String)> {
    r.skip_n(5)?; // package, version, user, host, sample spec
    Some((r.string()?, r.string()?))
}

fn read(c: &mut Conn) -> std::io::Result<Sound> {
    let bad = || std::io::Error::new(std::io::ErrorKind::InvalidData, "record");
    let v = c.version;
    let info = c.ask(pulse::GET_SERVER_INFO, Tags::new())?;
    let (default_sink, default_source) = defaults(&mut Reader::new(&info)).ok_or_else(bad)?;
    let mut s = Sound { up: true, default_sink, default_source, ..Default::default() };
    let list = c.ask(pulse::GET_SINK_INFO_LIST, Tags::new())?;
    let mut r = Reader::new(&list);
    while !r.done() {
        let d = device(&mut r, v, true).ok_or_else(bad)?.0;
        if !nowhere(&d) {
            s.sinks.push(d);
        }
    }
    let list = c.ask(pulse::GET_SOURCE_INFO_LIST, Tags::new())?;
    let mut r = Reader::new(&list);
    while !r.done() {
        let (d, monitor) = device(&mut r, v, false).ok_or_else(bad)?;
        if !monitor && !d.name.ends_with(".monitor") {
            s.sources.push(d);
        }
    }
    let list = c.ask(pulse::GET_SINK_INPUT_INFO_LIST, Tags::new())?;
    let mut r = Reader::new(&list);
    while !r.done() {
        s.streams.push(stream(&mut r, v).ok_or_else(bad)?);
    }
    // (what's gone is forgotten: every sound that ever played left its levels, 24 Dec)
    if let Ok(mut l) = LEVELS.lock() {
        if let Some(l) = l.as_mut() {
            forget_gone(l, &s);
        }
    }
    Ok(s)
}

// sink, source, sink input, server (PA_SUBSCRIPTION_MASK_*)
const MASK: u32 = 0x0001 | 0x0002 | 0x0004 | 0x0080;

pub fn spawn(tx: Sender<Msg>) {
    std::thread::spawn(move || {
        let mut wait = 1;
        // (the interface ended: this thread ends too. Not an io error kind: a
        // sound server that crashes mid-write gives BrokenPipe as well, and
        // that one is waited out)
        let ui_gone = std::cell::Cell::new(false);
        let gone = || {
            ui_gone.set(true);
            std::io::Error::other("ui gone")
        };
        loop {
            let mut up = false;
            let mut run = || -> std::io::Result<()> {
                let mut c = Conn::open("Tessera")?;
                c.subscribe(MASK)?;
                let mut last = read(&mut c)?;
                // (outputs that went, and when: one back within RECREATED is
                // the same device made again, not one just connected)
                let mut gone_at: std::collections::HashMap<String, Instant> = std::collections::HashMap::new();
                up = true;
                tx.send(Msg::Data(Box::new(last.clone()))).map_err(|_| gone())?;
                loop {
                    // (events that came during the last reading count too;
                    // the next reading answers the whole burst)
                    if c.events.is_empty() {
                        let p = c.wait(None)?;
                        if pulse::event(&p).is_none() {
                            continue;
                        }
                    }
                    c.events.clear();
                    let now = read(&mut c)?;
                    // A Bluetooth output that just appeared (headphones
                    // connected) becomes the default, as a phone does; not
                    // ones already there when the shell started
                    // (its profile switched, or it dropped and came back: a sink
                    // made again, which mustn't undo the output the user chose)
                    for b in &last.sinks {
                        if !now.sinks.iter().any(|d| d.name == b.name) {
                            gone_at.insert(b.name.clone(), Instant::now());
                        }
                    }
                    gone_at.retain(|_, t| t.elapsed() < RECREATED);
                    if let Some(new) = new_bluetooth_sink(&last, &now).filter(|n| !gone_at.contains_key(n)) {
                        send(Cmd::DefaultSink(new));
                    }
                    if now != last {
                        last = now.clone();
                        tx.send(Msg::Data(Box::new(now))).map_err(|_| gone())?;
                    }
                }
            };
            let e = run().err();
            if ui_gone.get() {
                return; // (the interface ended)
            }
            if up {
                wait = 1; // (it was up: a restart is looked for soon)
            }
            if crate::env::is_set("DEBUG") {
                eprintln!("debug: sound server: {e:?}");
            }
            if tx.send(Msg::Data(Box::new(Sound::default()))).is_err() {
                return;
            }
            // (the server restarting, or not up yet: look again, less often)
            std::thread::sleep(Duration::from_secs(wait));
            wait = (wait * 2).min(30);
        }
    });
}

/// A Bluetooth output back this soon after it went was made again (a
/// profile switch, a short drop), not newly connected
const RECREATED: Duration = Duration::from_secs(30);

/// A Bluetooth output in `now` that `before` didn't have, unless it's
/// already the default
pub fn new_bluetooth_sink(before: &Sound, now: &Sound) -> Option<String> {
    now.sinks
        .iter()
        .find(|d| d.bluetooth && d.name != now.default_sink && !before.sinks.iter().any(|b| b.name == d.name))
        .map(|d| d.name.clone())
}

// ── Changing things ─────────────────────────────────────────────────────────

/// What a surface asks the sound server to do (indexes and channel counts
/// from the newest `Sound`)
#[derive(Clone, Debug, PartialEq)]
pub enum Cmd {
    SinkVolume { index: u32, channels: u8, volume: f64 },
    SourceVolume { index: u32, channels: u8, volume: f64 },
    SinkMute { index: u32, muted: bool },
    SourceMute { index: u32, muted: bool },
    StreamVolume { index: u32, channels: u8, volume: f64 },
    StreamMute { index: u32, muted: bool },
    DefaultSink(String),
    DefaultSource(String),
    /// a stream to another output (by the output's name)
    MoveStream { index: u32, sink: String },
}

impl Cmd {
    /// Which thing it sets: a newer command for the same one replaces it
    fn key(&self) -> (u8, u32) {
        match self {
            Cmd::SinkVolume { index, .. } => (0, *index),
            Cmd::SourceVolume { index, .. } => (1, *index),
            Cmd::SinkMute { index, .. } => (2, *index),
            Cmd::SourceMute { index, .. } => (3, *index),
            Cmd::StreamVolume { index, .. } => (4, *index),
            Cmd::StreamMute { index, .. } => (5, *index),
            Cmd::DefaultSink(_) => (6, 0),
            Cmd::DefaultSource(_) => (7, 0),
            Cmd::MoveStream { index, .. } => (8, *index),
        }
    }
    fn request(&self) -> (u32, Tags) {
        let t = Tags::new();
        let clamp = |v: f64| v.clamp(0.0, 1.0);
        let levels = LEVELS.lock().ok().and_then(|l| l.as_ref().and_then(|m| m.get(&self.key()).cloned()));
        let at = |channels: u8, v: f64| scaled_levels(levels.as_deref(), channels, clamp(v));
        match self {
            Cmd::SinkVolume { index, channels, volume } => (pulse::SET_SINK_VOLUME, t.u32(*index).null().levels(&at(*channels, *volume))),
            Cmd::SourceVolume { index, channels, volume } => (pulse::SET_SOURCE_VOLUME, t.u32(*index).null().levels(&at(*channels, *volume))),
            Cmd::SinkMute { index, muted } => (pulse::SET_SINK_MUTE, t.u32(*index).null().bool(*muted)),
            Cmd::SourceMute { index, muted } => (pulse::SET_SOURCE_MUTE, t.u32(*index).null().bool(*muted)),
            Cmd::StreamVolume { index, channels, volume } => (pulse::SET_SINK_INPUT_VOLUME, t.u32(*index).levels(&at(*channels, *volume))),
            Cmd::StreamMute { index, muted } => (pulse::SET_SINK_INPUT_MUTE, t.u32(*index).bool(*muted)),
            Cmd::DefaultSink(n) => (pulse::SET_DEFAULT_SINK, t.string(n)),
            Cmd::DefaultSource(n) => (pulse::SET_DEFAULT_SOURCE, t.string(n)),
            // (pa_context_move_sink_input_by_name: the stream, no sink index, its name)
            Cmd::MoveStream { index, sink } => (pulse::MOVE_SINK_INPUT, t.u32(*index).u32(pulse::INVALID).string(sink)),
        }
    }
}

/// The newest of each, in the order first asked
pub fn coalesce(cmds: Vec<Cmd>) -> Vec<Cmd> {
    let mut out: Vec<Cmd> = Vec::new();
    for c in cmds {
        match out.iter_mut().find(|o| o.key() == c.key()) {
            Some(o) => *o = c,
            None => out.push(c),
        }
    }
    out
}

static CMDS: OnceLock<Mutex<mpsc::Sender<Cmd>>> = OnceLock::new();

/// Ask the sound server (from any thread; never blocks)
pub fn send(cmd: Cmd) {
    let tx = CMDS.get_or_init(|| {
        let (tx, rx) = mpsc::channel::<Cmd>();
        std::thread::spawn(move || {
            let mut conn: Option<Conn> = None;
            while let Ok(first) = rx.recv() {
                let mut cmds = vec![first];
                cmds.extend(rx.try_iter());
                for c in coalesce(cmds) {
                    // (once more on a fresh connection if the old one broke)
                    for _ in 0..2 {
                        if conn.is_none() {
                            conn = Conn::open("Tessera controls").ok();
                        }
                        let Some(k) = conn.as_mut() else { break };
                        let (cmd, body) = c.request();
                        match k.ask(cmd, body) {
                            Ok(_) => break,
                            Err(e) if e.kind() == std::io::ErrorKind::Other => break, // (the server said no)
                            Err(_) => conn = None,
                        }
                    }
                    if let Some(k) = conn.as_mut() {
                        k.events.clear();
                    }
                }
            }
        });
        Mutex::new(tx)
    });
    if let Ok(tx) = tx.lock() {
        let _ = tx.send(cmd);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A sink record as pipewire-pulse sends it at protocol 32
    pub fn sink_record(index: u32, name: &str, desc: &str, vol: f64, muted: bool, props: &[(&str, &str)]) -> Vec<u8> {
        let mut t = Tags::new().u32(index).string(name).string(desc).0;
        t.extend([b'a', 3, 2, 0, 0, 0xbb, 0x80, b'm', 2, 1, 2]);
        t.extend(Tags::new().u32(0).cvolume(2, vol).bool(muted).u32(5).string(&format!("{name}.monitor")).0);
        t.extend([b'U', 0, 0, 0, 0, 0, 0, 0, 0]);
        t.extend(Tags::new().string("PipeWire").u32(0).proplist(props).0);
        t.extend([b'U', 0, 0, 0, 0, 0, 0, 0, 0, b'V', 0, 1, 0, 0]);
        t.extend(Tags::new().u32(0).u32(65537).u32(1).u32(1).string("analog-output-speaker").string("Speakers").u32(100).u32(0).string("analog-output-speaker").0);
        t.extend([b'B', 1, b'f', b'B', 1, b'P', b'N']);
        t
    }

    #[test]
    fn a_dummy_output_is_not_an_output() {
        let read = |name: &str| device(&mut Reader::new(&sink_record(1, name, "Dummy Output", 1.0, false, &[])), 32, true).unwrap().0;
        assert!(nowhere(&read("auto_null")));
        assert!(!nowhere(&read("alsa_output.usb-Acme_DAC-00.analog-stereo")));
    }

    #[test]
    fn levels_of_what_is_gone_are_forgotten() {
        let mut l: std::collections::HashMap<(u8, u32), Vec<u32>> = [((0, 1), vec![1]), ((0, 2), vec![1]), ((1, 1), vec![1]), ((4, 7), vec![1]), ((4, 8), vec![1])].into();
        let now = Sound { sinks: vec![Device { index: 1, ..Default::default() }], streams: vec![Stream { index: 8, ..Default::default() }], ..Default::default() };
        forget_gone(&mut l, &now);
        let mut k: Vec<_> = l.into_keys().collect();
        k.sort();
        assert_eq!(k, vec![(0, 1), (4, 8)]);
    }

    #[test]
    fn reads_outputs_as_the_server_sends_them() {
        let mut list = sink_record(42, "alsa_output.pci", "Built-in Audio Analog Stereo", 0.5, false, &[("node.nick", "Speakers")]);
        list.extend(sink_record(43, "bluez_output.AA", "Buds", 0.25, true, &[("device.api", "bluez5")]));
        let mut r = Reader::new(&list);
        let (a, _) = device(&mut r, 32, true).unwrap();
        let (b, _) = device(&mut r, 32, true).unwrap();
        assert!(r.done());
        assert_eq!((a.index, a.volume, a.muted, a.channels, a.bluetooth), (42, 0.5, false, 2, false));
        assert_eq!(name_of(&a), "Speakers");
        assert_eq!(list_name(&a), "Built-in Audio Analog Stereo");
        assert_eq!((b.index, b.volume, b.muted, b.bluetooth), (43, 0.25, true, true));
        assert_eq!(name_of(&b), "Buds");
    }

    #[test]
    fn a_volume_keeps_the_balance() {
        // (audit #834) left at 100%, right at 50%: set to 50% on average
        let n = pulse::NORM as u32;
        assert_eq!(scaled_levels(Some(&[n, n / 2]), 2, 0.5), vec![(n as f64 * 2.0 / 3.0).round() as u32, (n as f64 / 3.0).round() as u32]);
        // (louder: none past 100%)
        assert_eq!(scaled_levels(Some(&[n, n / 2]), 2, 1.0), vec![n, (n as f64 * 2.0 / 3.0).round() as u32]);
        // unknown, another channel count, or silent: the level on each
        assert_eq!(scaled_levels(None, 2, 0.5), vec![n / 2, n / 2]);
        assert_eq!(scaled_levels(Some(&[n]), 2, 0.5), vec![n / 2, n / 2]);
        assert_eq!(scaled_levels(Some(&[0, 0]), 2, 0.25), vec![n / 4, n / 4]);
    }

    #[test]
    fn bluetooth_output_that_appears_becomes_default() {
        let d = |n: &str, bt: bool| Device { name: n.into(), bluetooth: bt, ..Default::default() };
        let before = Sound { up: true, default_sink: "alsa".into(), sinks: vec![d("alsa", false)], ..Default::default() };
        let now = Sound { sinks: vec![d("alsa", false), d("bluez_output.AA", true)], ..before.clone() };
        assert_eq!(new_bluetooth_sink(&before, &now).as_deref(), Some("bluez_output.AA"));
        // (already there, already the default, or not Bluetooth: no switch)
        assert_eq!(new_bluetooth_sink(&now, &now), None);
        let chosen = Sound { default_sink: "bluez_output.AA".into(), ..now.clone() };
        assert_eq!(new_bluetooth_sink(&before, &chosen), None);
        let usb = Sound { sinks: vec![d("alsa", false), d("usb", false)], ..before.clone() };
        assert_eq!(new_bluetooth_sink(&before, &usb), None);
    }

    #[test]
    fn a_stream_and_the_defaults() {
        let mut t = Tags::new().u32(7).string("Playback").u32(1).u32(2).u32(42).0;
        t.extend([b'a', 3, 2, 0, 0, 0xbb, 0x80, b'm', 2, 1, 2]);
        t.extend(Tags::new().cvolume(2, 0.75).0);
        t.extend([b'U', 0, 0, 0, 0, 0, 0, 0, 0, b'U', 0, 0, 0, 0, 0, 0, 0, 0]);
        t.extend(Tags::new().null().string("PipeWire").bool(false).proplist(&[("application.name", "Firefox"), ("application.process.binary", "firefox")]).bool(false).bool(true).bool(true).0);
        t.extend([b'f', b'B', 1, b'P', b'N']);
        let s = stream(&mut Reader::new(&t), 32).unwrap();
        assert_eq!((s.index, s.name.as_str(), s.binary.as_str(), s.volume, s.muted), (7, "Firefox", "firefox", 0.75, false));
        assert_eq!((s.sink, s.corked, s.meter), (42, false, false));

        let mut t = Tags::new().string("pulseaudio").string("15.0.0").string("me").string("host").0;
        t.extend([b'a', 3, 2, 0, 0, 0xbb, 0x80]);
        t.extend(Tags::new().string("alsa_output.pci").string("alsa_input.pci").u32(1).0);
        assert_eq!(defaults(&mut Reader::new(&t)), Some(("alsa_output.pci".into(), "alsa_input.pci".into())));
    }

    #[test]
    fn meters_and_monitors_are_told_apart() {
        let p = |kv: &[(&str, &str)]| kv.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect::<Vec<_>>();
        assert!(is_meter(&p(&[("stream.monitor", "true")]), "x"));
        assert!(is_meter(&p(&[]), "Peak detect"));
        assert!(is_meter(&p(&[("node.name", "pavucontrol-peak")]), ""));
        assert!(!is_meter(&p(&[("application.name", "Firefox")]), "AudioStream"));
        assert!(!is_meter(&p(&[("stream.monitor", "false")]), "Playback"));
    }

    #[test]
    fn a_move_names_its_output() {
        let (cmd, body) = Cmd::MoveStream { index: 7, sink: "bluez_output.AA".into() }.request();
        assert_eq!(cmd, pulse::MOVE_SINK_INPUT);
        assert_eq!(body.0, Tags::new().u32(7).u32(pulse::INVALID).string("bluez_output.AA").0);
        // (two moves of one stream: the newest wins; of two streams: both go)
        let m = |i: u32, s: &str| Cmd::MoveStream { index: i, sink: s.into() };
        assert_eq!(coalesce(vec![m(1, "a"), m(1, "b"), m(2, "a")]), vec![m(1, "b"), m(2, "a")]);
    }

    #[test]
    fn the_default_output_and_its_level() {
        let d = |n: &str, v: f64, m: bool| Device { name: n.into(), volume: v, muted: m, ..Default::default() };
        let s = Sound { up: true, default_sink: "b".into(), sinks: vec![d("a", 0.1, false), d("b", 0.6, true)], ..Default::default() };
        assert_eq!((s.volume(), s.muted()), (0.6, true));
        assert_eq!((s.mic_volume(), s.mic_muted()), (0.0, false));
    }

    #[test]
    fn a_drag_sends_only_its_newest_level() {
        let v = |x: f64| Cmd::SinkVolume { index: 1, channels: 2, volume: x };
        let m = Cmd::SinkMute { index: 1, muted: false };
        assert_eq!(coalesce(vec![m.clone(), v(0.1), v(0.2), v(0.3)]), vec![m, v(0.3)]);
        let other = Cmd::SinkVolume { index: 2, channels: 2, volume: 0.5 };
        assert_eq!(coalesce(vec![v(0.1), other.clone(), v(0.2)]), vec![v(0.2), other]);
    }
}
