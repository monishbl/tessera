//! Read aloud's player (tts.rs): ONE player for a whole speech, fed raw
//! 16-bit mono PCM on its stdin, piece after piece with no gap between
//! them (PipeWire's pw-cat, else PulseAudio's pacat, else ALSA's aplay).
//! A new player for each piece (pw-play a WAV) cost ~45 ms of silence a
//! piece, measured; this one starts once, while the first piece is made.
//!
//! A thread writes each piece in 50 ms frames, kept ~120 ms ahead of what
//! is heard (so stopping is instant: killing the player drops at most that
//! much); with each frame its loudness goes out (`level`: the menu bar's
//! `ttsLevel`), and when a piece's last frame has been heard, `played`.

use std::io::Write;
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

/// One piece to play: its file of raw PCM (removed once read) and its loudness a 50 ms
pub struct Piece {
    pub seq: u64,
    pub path: String,
    pub levels: Vec<f32>,
}

pub struct Player {
    tx: Option<mpsc::Sender<Piece>>,
    pid: i32,
    pub rate: u32,
}

/// How far ahead of what's heard the frames are written
const LEAD: Duration = Duration::from_millis(120);
const FRAME_MS: u64 = 50;

/// The command for raw mono s16 at `rate` on stdin
fn command(rate: u32) -> Option<Command> {
    let on = |p: &str| tessera_core::util::on_path(p);
    let r = rate.to_string();
    if on("pw-cat") {
        let mut c = Command::new("pw-cat");
        c.args(["--playback", "--raw", "--rate", &r, "--channels", "1", "--format", "s16", "--latency", "40ms", "-"]);
        Some(c)
    } else if on("pacat") {
        let mut c = Command::new("pacat");
        c.args(["--playback", "--raw", "--format=s16le", &format!("--rate={r}"), "--channels=1", "--latency-msec=40"]);
        Some(c)
    } else if on("aplay") {
        let mut c = Command::new("aplay");
        c.args(["-q", "-t", "raw", "-f", "S16_LE", "-r", &r, "-c", "1"]);
        Some(c)
    } else {
        None
    }
}

/// Is there a player here at all?
pub fn available() -> bool {
    ["pw-cat", "pacat", "aplay"].iter().any(|p| tessera_core::util::on_path(p))
}

impl Player {
    /// Start a player for `rate`; `played(seq)` once a piece has been heard,
    /// `level(v)` for each frame as it plays
    pub fn start(rate: u32, played: impl Fn(u64) + Send + Clone + 'static, level: impl Fn(f32) + Send + 'static) -> Option<Player> {
        let mut child = command(rate)?.stdin(Stdio::piped()).stdout(Stdio::null()).stderr(Stdio::null()).spawn().ok()?;
        let pid = child.id() as i32;
        let mut stdin = child.stdin.take()?;
        let (tx, rx) = mpsc::channel::<Piece>();
        let frame_bytes = (rate as usize * FRAME_MS as usize / 1000) * 2;
        std::thread::spawn(move || {
            // (when the next byte written will be heard)
            let mut clock: Option<Instant> = None;
            'pieces: while let Ok(p) = rx.recv() {
                let data = std::fs::read(&p.path).unwrap_or_default();
                let _ = std::fs::remove_file(&p.path);
                // (the log says when the stream ran dry between pieces: a gap heard)
                if let Some(c) = clock {
                    let dry = Instant::now().saturating_duration_since(c);
                    if dry > Duration::from_millis(20) {
                        eprintln!("tessera-ui: tts: gap of {} ms before piece {}", dry.as_millis(), p.seq);
                    }
                }
                for (k, frame) in data.chunks(frame_bytes).enumerate() {
                    let now = Instant::now();
                    // (nothing came in time: the stream ran dry and starts again now)
                    let at = match clock {
                        Some(c) if c > now => c,
                        _ => now,
                    };
                    if at > now + LEAD {
                        std::thread::sleep(at - LEAD - now);
                    }
                    if stdin.write_all(frame).is_err() {
                        // (the player died: this piece and all still to come
                        // count as heard, or the speech never ends, 24 Dec)
                        played(p.seq);
                        for p in rx.iter() {
                            let _ = std::fs::remove_file(&p.path);
                            played(p.seq);
                        }
                        break 'pieces;
                    }
                    level(p.levels.get(k).copied().unwrap_or(0.0));
                    let ms = FRAME_MS as f64 * frame.len() as f64 / frame_bytes as f64;
                    clock = Some(at + Duration::from_micros((ms * 1000.0) as u64));
                }
                let _ = stdin.flush();
                // (heard once the clock passes its last frame; the next piece is
                // written meanwhile, so the wait is a thread of its own)
                let rest = clock.map_or(Duration::ZERO, |c| c.saturating_duration_since(Instant::now()));
                let (seq, played) = (p.seq, played.clone());
                std::thread::spawn(move || {
                    std::thread::sleep(rest);
                    played(seq);
                });
            }
            drop(stdin);
            let _ = child.wait();
        });
        Some(Player { tx: Some(tx), pid, rate })
    }

    pub fn push(&self, p: Piece) {
        if let Some(tx) = &self.tx {
            let _ = tx.send(p);
        }
    }

    /// All of it given: the player plays out what it has, then ends
    pub fn finish(mut self) {
        self.tx = None;
    }

    /// Stop at once: what's queued is dropped, the player killed
    pub fn stop(mut self) {
        self.tx = None;
        unsafe { libc::kill(self.pid, libc::SIGKILL) };
    }
}

impl Drop for Player {
    fn drop(&mut self) {
        if self.tx.take().is_some() {
            unsafe { libc::kill(self.pid, libc::SIGKILL) };
        }
    }
}

/// The thinking tone (voice2, 28 Nov): a short PCM loop played over and over
/// on a player of its own until stopped (dropped), kept only 60 ms ahead of
/// what's heard, so it stops at once. The loop is a 16-bit mono WAV
/// (shell/assets/sounds/voice/thinking.wav, made by tools/make-voice-sounds.py).
pub struct Looper {
    pid: i32,
    stop: std::sync::Arc<std::sync::atomic::AtomicBool>,
}

/// A WAV file's rate and its samples' bytes (16-bit PCM mono only)
pub fn wav_pcm(bytes: &[u8]) -> Option<(u32, Vec<u8>)> {
    let at = crate::screen::dictation_live::data_offset(bytes)?;
    if bytes.len() < 36 || u16::from_le_bytes([bytes[20], bytes[21]]) != 1 || u16::from_le_bytes([bytes[22], bytes[23]]) != 1 || u16::from_le_bytes([bytes[34], bytes[35]]) != 16 {
        return None;
    }
    let rate = u32::from_le_bytes([bytes[24], bytes[25], bytes[26], bytes[27]]);
    let data = bytes.get(at..)?;
    (rate > 0 && data.len() >= 2).then(|| (rate, data[..data.len() & !1].to_vec()))
}

impl Looper {
    pub fn start(wav: &str) -> Option<Looper> {
        let (rate, pcm) = wav_pcm(&std::fs::read(wav).ok()?)?;
        let mut child = command(rate)?.stdin(Stdio::piped()).stdout(Stdio::null()).stderr(Stdio::null()).spawn().ok()?;
        let pid = child.id() as i32;
        let mut stdin = child.stdin.take()?;
        let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let s2 = stop.clone();
        let frame_bytes = (rate as usize * FRAME_MS as usize / 1000) * 2;
        std::thread::spawn(move || {
            let lead = Duration::from_millis(60);
            let mut clock = Instant::now();
            'all: while !s2.load(std::sync::atomic::Ordering::Relaxed) {
                for frame in pcm.chunks(frame_bytes) {
                    if s2.load(std::sync::atomic::Ordering::Relaxed) {
                        break 'all;
                    }
                    let now = Instant::now();
                    if clock < now {
                        clock = now;
                    }
                    if clock > now + lead {
                        std::thread::sleep(clock - lead - now);
                    }
                    if stdin.write_all(frame).is_err() {
                        break 'all;
                    }
                    clock += Duration::from_micros(FRAME_MS * 1000 * frame.len() as u64 / frame_bytes as u64);
                }
            }
            drop(stdin);
            let _ = child.wait();
        });
        Some(Looper { pid, stop })
    }
}

impl Drop for Looper {
    fn drop(&mut self) {
        self.stop.store(true, std::sync::atomic::Ordering::Relaxed);
        unsafe { libc::kill(self.pid, libc::SIGKILL) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_wavs_samples() {
        let mut w = b"RIFF\0\0\0\0WAVEfmt ".to_vec();
        w.extend_from_slice(&16u32.to_le_bytes());
        w.extend_from_slice(&1u16.to_le_bytes());
        w.extend_from_slice(&1u16.to_le_bytes());
        w.extend_from_slice(&24000u32.to_le_bytes());
        w.extend_from_slice(&48000u32.to_le_bytes());
        w.extend_from_slice(&2u16.to_le_bytes());
        w.extend_from_slice(&16u16.to_le_bytes());
        w.extend_from_slice(b"data");
        w.extend_from_slice(&6u32.to_le_bytes());
        w.extend_from_slice(&[1, 0, 2, 0, 3, 0, 9]);
        assert_eq!(wav_pcm(&w), Some((24000, vec![1, 0, 2, 0, 3, 0])));
        assert_eq!(wav_pcm(b"nope"), None);
        // (the loop the shell plays: 24 kHz, 2 s)
        let f = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../../shell/assets/sounds/voice/thinking.wav");
        let (rate, pcm) = wav_pcm(&std::fs::read(&f).expect("thinking.wav")).expect("a 16-bit mono WAV");
        assert_eq!((rate, pcm.len()), (24000, 96000));
    }
}
