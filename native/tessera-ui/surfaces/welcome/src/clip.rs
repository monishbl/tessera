//! What Tessera offers' clips: short silent videos of the shell (the
//! website's own, shell/assets/onboarding/, tools/record-offers.sh), played
//! here as the live wallpaper plays its video: ffmpeg decodes (looping,
//! scaled to the clip's shown size in pixels, so it's sharp at any scale)
//! into raw RGBA on a pipe, off the UI thread; a thread reads one frame at a
//! time at the clip's own rate and hands it over only when the window took
//! the one before (a slow frame is dropped, never queued). The clips loop
//! softly: their last half second fades into their first (made so when
//! they're recorded). Reduce motion: one still frame from the middle.

use slint::{Rgba8Pixel, SharedPixelBuffer};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

pub type Frame = SharedPixelBuffer<Rgba8Pixel>;

/// The clips' folder (beside the shell)
pub const DIR: &str = "shell/assets/onboarding";

/// An offer's clip for a look: its own (<look>/<id>.mp4), else the one both
/// looks share (shared/<id>.mp4), else the other look's
pub fn path_of(root: &Path, look: &str, id: &str) -> Option<PathBuf> {
    let dir = root.join(DIR);
    let other = if look == "material" { "glass" } else { "material" };
    [look, "shared", other].iter().map(|d| dir.join(d).join(format!("{id}.mp4"))).find(|p| p.is_file())
}

/// The size to decode at: the shown size in pixels (even, at most 1280 wide:
/// the clips' own size)
pub fn decode_size(w: f32, h: f32, scale: f32) -> (u32, u32) {
    let (mut pw, mut ph) = ((w * scale).round().max(2.0) as u32, (h * scale).round().max(2.0) as u32);
    if pw > 1280 {
        ph = ph * 1280 / pw;
        pw = 1280;
    }
    (pw.max(2) & !1, ph.max(2) & !1)
}

/// A clip playing (dropped: it stops, ffmpeg ends)
pub struct Player {
    stop: Arc<AtomicBool>,
    child: Arc<Mutex<Option<Child>>>,
    /// the window has the last frame (it clears this as it takes one)
    pub in_flight: Arc<AtomicBool>,
}

impl Drop for Player {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(mut c) = self.child.lock().ok().and_then(|mut g| g.take()) {
            let _ = c.kill();
            std::thread::spawn(move || {
                let _ = c.wait();
            });
        }
    }
}

/// Plays `path` at (w, h) pixels; each frame to `deliver` (from its thread)
pub fn play(path: PathBuf, (w, h): (u32, u32), still: bool, deliver: impl Fn(Frame) + Send + 'static) -> Player {
    let stop = Arc::new(AtomicBool::new(false));
    let child = Arc::new(Mutex::new(None));
    let in_flight = Arc::new(AtomicBool::new(false));
    let (s, c, f) = (stop.clone(), child.clone(), in_flight.clone());
    std::thread::spawn(move || run(&path, (w, h), still, s, c, f, deliver));
    Player { stop, child, in_flight }
}

fn run(path: &Path, (w, h): (u32, u32), still: bool, stop: Arc<AtomicBool>, child: Arc<Mutex<Option<Child>>>, in_flight: Arc<AtomicBool>, deliver: impl Fn(Frame)) {
    let video = path.to_string_lossy().into_owned();
    let fps = 30.0f64;
    let filter = format!("fps={fps},scale={w}:{h}:force_original_aspect_ratio=increase:flags=lanczos,crop={w}:{h}");
    let mut args: Vec<&str> = vec!["-nostdin", "-loglevel", "error", "-threads", "2"];
    if still {
        args.extend(["-ss", "2.5"]);
    } else {
        args.extend(["-stream_loop", "-1"]);
    }
    args.extend(["-i", &video, "-an", "-sn", "-vf", &filter]);
    if still {
        args.extend(["-frames:v", "1"]);
    }
    args.extend(["-pix_fmt", "rgba", "-f", "rawvideo", "-"]);
    let Ok(mut c) = Command::new("ffmpeg").args(&args).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn() else {
        eprintln!("tessera-ui: welcome: ffmpeg didn't start for {video}");
        return;
    };
    let Some(mut out) = c.stdout.take() else { return };
    match child.lock() {
        Ok(mut g) => *g = Some(c),
        Err(_) => return,
    }
    let step = Duration::from_secs_f64(1.0 / fps);
    let mut next = Instant::now();
    loop {
        if stop.load(Ordering::Relaxed) {
            return;
        }
        let mut buf = Frame::new(w, h);
        if out.read_exact(buf.make_mut_bytes()).is_err() {
            return; // (ended: one still frame, or stopped, or unreadable)
        }
        next += step;
        let now = Instant::now();
        if next > now {
            std::thread::sleep(next - now);
        } else if now - next > Duration::from_millis(250) {
            next = now;
        }
        if stop.load(Ordering::Relaxed) {
            return;
        }
        // (the window still on the last one: this one is dropped, never queued)
        if !in_flight.swap(true, Ordering::AcqRel) {
            deliver(buf);
        }
        if still {
            return;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decoded_at_the_shown_size_in_pixels() {
        // (612 x 344 points at 1.5x: sharp, not a small frame scaled up)
        assert_eq!(decode_size(612.0, 344.25, 1.5), (918, 516));
        assert_eq!(decode_size(612.0, 344.25, 1.0), (612, 344));
        // (never past the clips' own 1280)
        assert_eq!(decode_size(900.0, 506.25, 2.0), (1280, 720));
    }

    #[test]
    fn a_looks_own_clip_then_the_shared_one() {
        let d = std::env::temp_dir().join(format!("tessera-clips-{}", std::process::id()));
        let o = d.join(DIR);
        std::fs::create_dir_all(o.join("glass")).unwrap();
        std::fs::create_dir_all(o.join("shared")).unwrap();
        std::fs::write(o.join("glass/search.mp4"), b"x").unwrap();
        std::fs::write(o.join("shared/circle.mp4"), b"x").unwrap();
        assert_eq!(path_of(&d, "glass", "search"), Some(o.join("glass/search.mp4")));
        assert_eq!(path_of(&d, "material", "search"), Some(o.join("glass/search.mp4")), "the other look's, last");
        assert_eq!(path_of(&d, "material", "circle"), Some(o.join("shared/circle.mp4")));
        assert_eq!(path_of(&d, "glass", "nope"), None);
        let _ = std::fs::remove_dir_all(&d);
    }
}
