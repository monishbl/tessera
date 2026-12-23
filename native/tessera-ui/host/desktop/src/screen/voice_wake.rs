//! The optional wake word, "Hey Tessera" (Settings → Keyboard → Voice
//! commands; off unless turned on). Fully on this computer, with nothing new
//! to install: the microphone is read (`parec`, 16 kHz mono) and its level
//! measured with dictation's VoiceMeter; only when someone speaks a short
//! phrase (0.4 to 6 s, then a pause) is that phrase written to a file in the
//! runtime folder and turned into text by the same whisper.cpp dictation
//! uses (the Tiny model when it's downloaded, else dictation's model). If it
//! starts with "Hey Tessera" (voice_intent::after_wake), the voice service is
//! told, with whatever came after it ("Hey Tessera, open Firefox" needs no
//! second breath). Nothing heard is kept: each phrase's file is deleted as
//! soon as it's read. The microphone is in use while it listens, so the
//! shell's microphone indicator shows.
//!
//! The service stops it while a command or dictation has the microphone,
//! while the screen is locked and when it's turned off.

use super::dictation_live::{push_pcm, VoiceMeter, FRAME, RATE};
use super::voice_intent::after_wake;
use std::io::Read;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

/// A phrase the listener cut out of what it heard (samples)
#[derive(Clone, Debug, Default)]
pub struct Segmenter {
    pre: std::collections::VecDeque<Vec<i16>>,
    cur: Vec<i16>,
    voiced: u32,
    quiet: u32,
    on: bool,
}

impl Segmenter {
    /// A level this high is speech
    pub const SPEECH: f32 = 0.18;
    /// Frames (50 ms) kept from before the speech began
    pub const PRE: usize = 6;
    /// A pause this long (frames) ends the phrase
    pub const END_QUIET: u32 = 12;
    /// Too short to be "Hey Tessera" (frames of speech)
    pub const MIN_VOICED: u32 = 6;
    /// The longest phrase (frames: 6 s)
    pub const MAX_FRAMES: usize = 120;

    /// One frame and its level: a finished phrase, when this ended one
    pub fn feed(&mut self, frame: &[i16], level: f32) -> Option<Vec<i16>> {
        let speech = level >= Self::SPEECH;
        if !self.on {
            if speech {
                self.on = true;
                self.cur = self.pre.drain(..).flatten().collect();
                self.voiced = 0;
                self.quiet = 0;
            } else {
                self.pre.push_back(frame.to_vec());
                while self.pre.len() > Self::PRE {
                    self.pre.pop_front();
                }
                return None;
            }
        }
        self.cur.extend_from_slice(frame);
        if speech {
            self.voiced += 1;
            self.quiet = 0;
        } else {
            self.quiet += 1;
        }
        let long = self.cur.len() >= Self::MAX_FRAMES * FRAME;
        if self.quiet >= Self::END_QUIET || long {
            self.on = false;
            let out = std::mem::take(&mut self.cur);
            if self.voiced >= Self::MIN_VOICED {
                return Some(out);
            }
        }
        None
    }
}

/// A WAV file of 16 kHz mono 16-bit samples
pub fn wav_bytes(samples: &[i16]) -> Vec<u8> {
    let data = (samples.len() * 2) as u32;
    let mut v = Vec::with_capacity(44 + data as usize);
    v.extend_from_slice(b"RIFF");
    v.extend_from_slice(&(36 + data).to_le_bytes());
    v.extend_from_slice(b"WAVEfmt ");
    v.extend_from_slice(&16u32.to_le_bytes());
    v.extend_from_slice(&1u16.to_le_bytes());
    v.extend_from_slice(&1u16.to_le_bytes());
    v.extend_from_slice(&(RATE as u32).to_le_bytes());
    v.extend_from_slice(&(RATE as u32 * 2).to_le_bytes());
    v.extend_from_slice(&2u16.to_le_bytes());
    v.extend_from_slice(&16u16.to_le_bytes());
    v.extend_from_slice(b"data");
    v.extend_from_slice(&data.to_le_bytes());
    for s in samples {
        v.extend_from_slice(&s.to_le_bytes());
    }
    v
}

/// The listener: stopped when dropped
pub struct Wake {
    stop: Arc<AtomicBool>,
}

impl Drop for Wake {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
    }
}

impl Wake {
    /// Listen; `heard(rest)` once "Hey Tessera" is said (then it stops: the
    /// service starts it again when it's done)
    pub fn spawn(script: String, model: String, heard: impl Fn(String) + Send + 'static) -> Wake {
        let stop = Arc::new(AtomicBool::new(false));
        let s2 = stop.clone();
        std::thread::spawn(move || listen(s2, script, model, heard));
        Wake { stop }
    }
}

fn mic() -> Option<std::process::Child> {
    let mut c = Command::new("setpriv");
    c.args(["--pdeathsig", "TERM", "--", "parec", "--raw", "--format=s16le", "--channels=1", "--rate=16000", "--latency-msec=50", "-d", "@DEFAULT_SOURCE@"]).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null());
    super::util::default_signals(&mut c);
    c.spawn().ok()
}

fn end(mut child: std::process::Child) {
    unsafe { libc::kill(child.id() as i32, libc::SIGTERM) };
    let _ = child.wait();
}

fn listen(stop: Arc<AtomicBool>, script: String, model: String, heard: impl Fn(String)) {
    let mut fails = 0;
    while !stop.load(Ordering::SeqCst) {
        let Some(mut child) = mic() else { return };
        let Some(mut out) = child.stdout.take() else { return end(child) };
        let mut meter = VoiceMeter::default();
        let mut seg = Segmenter::default();
        let mut buf = vec![0u8; FRAME * 2];
        let (mut odd, mut samples) = (None, Vec::with_capacity(FRAME * 2));
        let mut phrase = None;
        let started = std::time::Instant::now();
        while !stop.load(Ordering::SeqCst) {
            let n = match out.read(&mut buf) {
                Ok(0) | Err(_) => break,
                Ok(n) => n,
            };
            push_pcm(&buf[..n], &mut odd, &mut samples);
            while samples.len() >= FRAME {
                let frame: Vec<i16> = samples.drain(..FRAME).collect();
                let level = meter.frame(&frame);
                if let Some(p) = seg.feed(&frame, level) {
                    phrase = Some(p);
                }
            }
            if phrase.is_some() {
                break;
            }
        }
        // (the microphone let go while whisper reads it: no backlog after)
        drop(out);
        end(child);
        let Some(p) = phrase else {
            // (parec ended by itself: no sound server or no microphone; tried
            // again, slower each time, at most a minute apart. It gave up
            // after five, and the service still showed it listening: deaf
            // until it was turned off and on, 24 Dec)
            if started.elapsed().as_secs() < 2 {
                fails += 1;
                std::thread::sleep(std::time::Duration::from_secs((2 * fails).min(60)));
            }
            continue;
        };
        fails = 0;
        if stop.load(Ordering::SeqCst) {
            return;
        }
        let file = format!("{}/tessera/wake-{}.wav", super::util::runtime(), tessera_core::util::now_ms());
        let dir_ok = std::fs::create_dir_all(format!("{}/tessera", super::util::runtime())).is_ok();
        let wrote = dir_ok && {
            use std::os::unix::fs::OpenOptionsExt;
            std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&file).and_then(|mut f| std::io::Write::write_all(&mut f, &wav_bytes(&p))).is_ok()
        };
        if !wrote {
            continue;
        }
        // ("en": the phrase is English whatever language the commands are in)
        let out = Command::new("python3").args(["-I", &script, "transcribe", &file, &model, "en"]).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null()).output();
        let _ = std::fs::remove_file(&file);
        let text = out.ok().and_then(|o| serde_json::from_slice::<serde_json::Value>(&o.stdout).ok()).and_then(|v| v["text"].as_str().map(String::from)).unwrap_or_default();
        if stop.load(Ordering::SeqCst) {
            return;
        }
        if let Some(rest) = after_wake(&text) {
            heard(rest);
            return;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_phrase_is_cut_out_with_a_little_before_it() {
        let mut s = Segmenter::default();
        let f = vec![1i16; FRAME];
        for _ in 0..20 {
            assert!(s.feed(&f, 0.0).is_none());
        }
        for _ in 0..10 {
            assert!(s.feed(&f, 0.6).is_none());
        }
        let mut got = None;
        for _ in 0..Segmenter::END_QUIET {
            got = got.or(s.feed(&f, 0.0));
        }
        let p = got.expect("a phrase");
        assert_eq!(p.len(), (Segmenter::PRE + 10 + Segmenter::END_QUIET as usize) * FRAME);
    }

    #[test]
    fn a_cough_is_not_a_phrase_and_a_long_one_is_cut() {
        let mut s = Segmenter::default();
        let f = vec![0i16; FRAME];
        for _ in 0..2 {
            s.feed(&f, 0.6);
        }
        for _ in 0..Segmenter::END_QUIET {
            assert!(s.feed(&f, 0.0).is_none());
        }
        let mut s = Segmenter::default();
        let mut n = 0;
        let got = (0..500).find_map(|_| {
            n += 1;
            s.feed(&f, 0.9)
        });
        assert_eq!(got.map(|p| p.len()), Some(Segmenter::MAX_FRAMES * FRAME));
        assert_eq!(n, Segmenter::MAX_FRAMES);
    }

    #[test]
    fn a_wav_header() {
        let b = wav_bytes(&[1, -1]);
        assert_eq!(b.len(), 48);
        assert_eq!(super::super::dictation_live::data_offset(&b), Some(44));
    }
}
