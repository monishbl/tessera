//! Per-app volume: the sound server's streams (sink inputs, audio.rs)
//! grouped into the apps playing them, for the island's music card and the
//! Control Center's Sound page. An app's streams share one level, one mute
//! and one output; moving it moves each of its streams to that output.
//!
//! Nothing is kept here: PipeWire's stream-restore remembers each app's
//! level and output across sessions, so the server's own reading is the
//! state, and it arrives live with audio.rs's subscription.

use super::audio::{self, Cmd, Device, Sound, Stream};

/// One app playing sound: its streams taken together
#[derive(Clone, Debug, Default, PartialEq)]
pub struct App {
    /// what its streams are grouped by: the binary, else the app's name
    /// (lower case)
    pub key: String,
    pub name: String,
    /// what to look its icon up by in the app index: its icon name or id,
    /// else its binary
    pub icon: String,
    /// the loudest of its streams (0..1 of 100%)
    pub volume: f64,
    /// every stream muted
    pub muted: bool,
    /// one stream or more not paused
    pub playing: bool,
    /// (index, channels, the output it plays to) for each stream
    pub streams: Vec<(u32, u8, u32)>,
}

impl App {
    /// The output every one of its streams plays to (None: they're split,
    /// or there are none)
    pub fn sink(&self) -> Option<u32> {
        let first = self.streams.first()?.2;
        self.streams.iter().all(|s| s.2 == first).then_some(first)
    }
}

/// Sound that isn't an app's own: the shell's event sounds (its clicks,
/// played with pw-play and the like), Tessera's own streams, and level
/// meters / monitors
pub fn excluded(s: &Stream) -> bool {
    let bin = s.binary.to_lowercase();
    audio::EVENT_PLAYERS.contains(&bin.as_str())
        || s.meter
        || bin.starts_with("tessera")
        || s.name.to_lowercase().starts_with("tessera")
        || (s.pid != 0 && s.pid == std::process::id())
}

/// The key an app's streams share: the binary (application.process.binary),
/// else application.name
pub fn key_of(s: &Stream) -> String {
    let k = if s.binary.is_empty() { &s.name } else { &s.binary };
    k.to_lowercase()
}

/// The apps playing sound, in the order the server lists their first
/// stream; `playing_only`: not ones whose every stream is paused
pub fn apps(snd: &Sound, playing_only: bool) -> Vec<App> {
    let mut out: Vec<App> = Vec::new();
    for s in snd.streams.iter().filter(|s| !excluded(s)) {
        let key = key_of(s);
        if key.is_empty() {
            continue;
        }
        let part = (s.index, s.channels, s.sink);
        match out.iter_mut().find(|a| a.key == key) {
            Some(a) => {
                a.volume = a.volume.max(s.volume);
                a.muted &= s.muted;
                a.playing |= !s.corked;
                a.streams.push(part);
                if a.icon.is_empty() {
                    a.icon = s.icon.clone();
                }
            }
            None => out.push(App {
                name: if s.name.is_empty() { title_case(&s.binary) } else { s.name.clone() },
                icon: if s.icon.is_empty() { s.binary.clone() } else { s.icon.clone() },
                volume: s.volume,
                muted: s.muted,
                playing: !s.corked,
                streams: vec![part],
                key,
            }),
        }
    }
    if playing_only {
        out.retain(|a| a.playing);
    }
    out
}

fn title_case(s: &str) -> String {
    let mut c = s.chars();
    c.next().map(|f| f.to_uppercase().collect::<String>() + c.as_str()).unwrap_or_default()
}

/// The app with this key
pub fn find(snd: &Sound, key: &str) -> Option<App> {
    apps(snd, false).into_iter().find(|a| a.key == key)
}

/// Its level set: each stream to `v` (moving a level unmutes, as the
/// other sliders do)
pub fn volume_cmds(app: &App, v: f64) -> Vec<Cmd> {
    let v = v.clamp(0.0, 1.0);
    let mut out = Vec::new();
    if app.muted {
        out.extend(app.streams.iter().map(|s| Cmd::StreamMute { index: s.0, muted: false }));
    }
    out.extend(app.streams.iter().map(|s| Cmd::StreamVolume { index: s.0, channels: s.1, volume: v }));
    out
}

/// Mute or unmute it: every stream alike (some muted, some not: all muted)
pub fn mute_cmds(app: &App) -> Vec<Cmd> {
    let to = !app.muted;
    app.streams.iter().map(|s| Cmd::StreamMute { index: s.0, muted: to }).collect()
}

/// Its streams to the output named `sink`: the ones not already on it
/// (none when there's no such output)
pub fn move_plan(app: &App, snd: &Sound, sink: &str) -> Vec<Cmd> {
    let Some(to) = snd.sinks.iter().find(|d| d.name == sink) else { return Vec::new() };
    app.streams.iter().filter(|s| s.2 != to.index).map(|s| Cmd::MoveStream { index: s.0, sink: to.name.clone() }).collect()
}

/// Send them to the sound server
pub fn send_all(cmds: Vec<Cmd>) {
    for c in cmds {
        audio::send(c);
    }
}

/// What kind of output a sink is, for its icon: "bluetooth", "headphones",
/// "display" (HDMI / DisplayPort) or "speakers"
pub fn output_kind(d: &Device) -> &'static str {
    let t = format!("{} {} {}", d.name, d.description, d.nick).to_lowercase();
    if d.bluetooth || t.contains("bluez") {
        "bluetooth"
    } else if t.contains("headphone") || t.contains("headset") {
        "headphones"
    } else if t.contains("hdmi") || t.contains("displayport") {
        "display"
    } else {
        "speakers"
    }
}

/// Its icon (a Phosphor name)
pub fn output_icon(kind: &str) -> &'static str {
    match kind {
        "bluetooth" => "bluetooth",
        "headphones" => "headphones",
        "display" => "monitor",
        _ => "speaker-high",
    }
}

/// What the app's output is called ("" while its streams are split)
pub fn output_label(app: &App, snd: &Sound) -> String {
    app.sink().and_then(|i| snd.sinks.iter().find(|d| d.index == i)).map(audio::name_of).unwrap_or_default()
}

/// The icon for where the app plays now (split or unknown: speakers)
pub fn app_output_icon(app: &App, snd: &Sound) -> &'static str {
    output_icon(app.sink().and_then(|i| snd.sinks.iter().find(|d| d.index == i)).map_or("speakers", output_kind))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn st(index: u32, name: &str, binary: &str, vol: f64, sink: u32) -> Stream {
        Stream { index, name: name.into(), binary: binary.into(), volume: vol, channels: 2, sink, ..Default::default() }
    }

    fn sink(index: u32, name: &str, desc: &str, bt: bool) -> Device {
        Device { index, name: name.into(), description: desc.into(), bluetooth: bt, ..Default::default() }
    }

    fn sound(streams: Vec<Stream>) -> Sound {
        Sound {
            up: true,
            default_sink: "alsa_output.speakers".into(),
            sinks: vec![sink(1, "alsa_output.speakers", "Speakers", false), sink(2, "bluez_output.AA", "Buds", true), sink(3, "alsa_output.hdmi", "HDMI Monitor", false)],
            streams,
            ..Default::default()
        }
    }

    #[test]
    fn streams_group_into_their_apps() {
        let mut tab = st(12, "Firefox", "firefox", 0.3, 1);
        tab.muted = true;
        let snd = sound(vec![st(10, "Firefox", "firefox", 0.6, 1), st(11, "Spotify", "spotify", 0.8, 2), tab]);
        let a = apps(&snd, false);
        assert_eq!(a.iter().map(|a| a.key.as_str()).collect::<Vec<_>>(), vec!["firefox", "spotify"]);
        let ff = &a[0];
        assert_eq!(ff.streams.iter().map(|s| s.0).collect::<Vec<_>>(), vec![10, 12]);
        // (the loudest level; muted only when every stream is)
        assert_eq!((ff.volume, ff.muted), (0.6, false));
        assert_eq!(ff.sink(), Some(1));
        assert_eq!(output_label(ff, &snd), "Speakers");
        assert_eq!(app_output_icon(&a[1], &snd), "bluetooth");
        // (no binary: grouped by the app's name, any case)
        let snd = sound(vec![st(1, "Game", "", 0.5, 1), st(2, "game", "", 0.5, 3)]);
        let a = apps(&snd, false);
        assert_eq!(a.len(), 1);
        assert_eq!(a[0].sink(), None);
        assert_eq!(output_label(&a[0], &snd), "");
        // (a name from its binary when it has none)
        assert_eq!(apps(&sound(vec![st(1, "", "mpv", 0.5, 1)]), false)[0].name, "Mpv");
    }

    #[test]
    fn paused_apps_only_when_asked() {
        let mut paused = st(2, "Spotify", "spotify", 0.5, 1);
        paused.corked = true;
        let snd = sound(vec![st(1, "Firefox", "firefox", 0.5, 1), paused]);
        assert_eq!(apps(&snd, true).len(), 1);
        assert_eq!(apps(&snd, false).len(), 2);
        assert!(!apps(&snd, false)[1].playing);
    }

    #[test]
    fn own_sounds_and_meters_are_left_out() {
        let mut meter = st(3, "pavucontrol", "pavucontrol", 0.5, 1);
        meter.meter = true;
        let mut own = st(4, "Firefox", "firefox", 0.5, 1);
        own.pid = std::process::id();
        let snd = sound(vec![
            st(1, "click", "pw-play", 0.5, 1),
            st(2, "Tessera", "tessera-ui", 0.5, 1),
            meter,
            own,
            st(5, "Tessera captions", "", 0.5, 1),
            st(6, "", "", 0.5, 1),
            st(7, "Firefox", "firefox", 0.5, 1),
        ]);
        let a = apps(&snd, false);
        assert_eq!(a.iter().map(|a| a.streams.iter().map(|s| s.0).collect::<Vec<_>>()).collect::<Vec<_>>(), vec![vec![7]]);
        assert!(excluded(&st(1, "x", "PAPLAY", 0.5, 1)));
        assert!(!excluded(&st(1, "Firefox", "firefox", 0.5, 1)));
    }

    #[test]
    fn a_level_and_a_mute_reach_every_stream() {
        let mut a = apps(&sound(vec![st(10, "Firefox", "firefox", 0.6, 1), st(12, "Firefox", "firefox", 0.3, 1)]), false).remove(0);
        assert_eq!(volume_cmds(&a, 1.4), vec![Cmd::StreamVolume { index: 10, channels: 2, volume: 1.0 }, Cmd::StreamVolume { index: 12, channels: 2, volume: 1.0 }]);
        assert_eq!(mute_cmds(&a), vec![Cmd::StreamMute { index: 10, muted: true }, Cmd::StreamMute { index: 12, muted: true }]);
        a.muted = true;
        let c = volume_cmds(&a, 0.5);
        assert_eq!(c[0], Cmd::StreamMute { index: 10, muted: false });
        assert_eq!(c.len(), 4);
        assert_eq!(mute_cmds(&a)[1], Cmd::StreamMute { index: 12, muted: false });
    }

    #[test]
    fn moving_an_app_moves_only_what_isnt_there() {
        let snd = sound(vec![st(10, "Firefox", "firefox", 0.6, 1), st(12, "Firefox", "firefox", 0.3, 2)]);
        let a = find(&snd, "firefox").unwrap();
        assert_eq!(move_plan(&a, &snd, "bluez_output.AA"), vec![Cmd::MoveStream { index: 10, sink: "bluez_output.AA".into() }]);
        assert_eq!(move_plan(&a, &snd, "alsa_output.speakers"), vec![Cmd::MoveStream { index: 12, sink: "alsa_output.speakers".into() }]);
        assert_eq!(move_plan(&a, &snd, "alsa_output.hdmi").len(), 2);
        // (an output that went: nothing)
        assert!(move_plan(&a, &snd, "gone").is_empty());
        assert!(find(&snd, "nobody").is_none());
    }

    #[test]
    fn outputs_by_kind() {
        assert_eq!(output_kind(&sink(2, "bluez_output.AA", "Buds", true)), "bluetooth");
        assert_eq!(output_kind(&sink(1, "alsa_output.usb", "USB Headset", false)), "headphones");
        assert_eq!(output_kind(&sink(3, "alsa_output.pci.hdmi-stereo", "HDMI", false)), "display");
        assert_eq!(output_kind(&sink(1, "alsa_output.pci", "Built-in Audio", false)), "speakers");
        assert_eq!(output_icon("display"), "monitor");
    }
}
