//! One kept window takes the shell's links: a link opened while a window is
//! kept open becomes a new tab in it, not a window of its own.
//!
//! The kept window listens on a Unix socket, $XDG_RUNTIME_DIR/tessera-web.sock
//! (0600, in the user's own runtime folder; a caller of another user is
//! refused by its credentials). A new `tessera-web URL` (a plain link: no
//! --lens, --portal, --signin, --quicklook, --render, --from or --at) first
//! connects there: when a kept window answers "ok", it has the link and this
//! one exits 0 (so the shell never falls back to your browser). Nothing
//! there, nothing listening (a stale socket of a window that was killed) or
//! no answer within two seconds: it opens its own window, as before.
//!
//! The line sent: {"open": URL, "reader": bool, "token": XDG_ACTIVATION_TOKEN}.

use crate::args::{Args, Mode, Place};
use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::fs::MetadataExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::time::Duration;

pub const SOCKET: &str = "tessera-web.sock";
/// the longest line taken (a link, a token)
const MOST: u64 = 16 * 1024;
const WAIT: Duration = Duration::from_secs(2);

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Handover {
    pub url: String,
    /// --reader: reading mode once it's loaded
    pub reader: bool,
    /// the activation token the shell gave (the window comes to the front with it)
    pub token: String,
}

/// $XDG_RUNTIME_DIR/tessera-web.sock (None: no runtime folder, no hand-over)
pub fn sock_path() -> Option<PathBuf> {
    let dir = std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from).filter(|d| d.is_absolute())?;
    Some(dir.join(SOCKET))
}

/// Whether this start offers its link to a kept window: a plain http(s)
/// link only. The special modes, a placed window and a file always get a
/// process of their own.
pub fn hands_over(args: &Args, token: &str) -> Option<Handover> {
    if args.mode != Mode::Browse || args.place != Place::Rules {
        return None;
    }
    let url = args.target.as_deref()?.trim();
    if !crate::nav::is_http(url) || url.len() as u64 > MOST / 2 {
        return None;
    }
    let token: String = token.trim().chars().filter(|c| !c.is_control()).take(512).collect();
    Some(Handover { url: url.to_string(), reader: args.reader, token })
}

pub fn encode(h: &Handover) -> String {
    format!("{}\n", serde_json::json!({ "open": h.url, "reader": h.reader, "token": h.token }))
}

/// A line from the socket (None: not one of ours, or not a web link)
pub fn decode(line: &str) -> Option<Handover> {
    let v: serde_json::Value = serde_json::from_str(line.trim()).ok()?;
    let url = v["open"].as_str()?.trim().to_string();
    if !crate::nav::is_http(&url) || url.chars().any(char::is_control) {
        return None;
    }
    let token: String = v["token"].as_str().unwrap_or("").chars().filter(|c| !c.is_control()).take(512).collect();
    Some(Handover { url, reader: v["reader"].as_bool().unwrap_or(false), token })
}

/// The link to the kept window. Ok: it has it (this process can go)
pub fn send(path: &Path, h: &Handover) -> std::io::Result<()> {
    let mut s = UnixStream::connect(path)?;
    s.set_read_timeout(Some(WAIT))?;
    s.set_write_timeout(Some(WAIT))?;
    s.write_all(encode(h).as_bytes())?;
    let mut answer = String::new();
    BufReader::new((&s).take(64)).read_line(&mut answer)?;
    if answer.trim() == "ok" {
        Ok(())
    } else {
        Err(std::io::Error::other("the kept window said no"))
    }
}

/// The socket, while this window is the kept one that takes links
pub struct Owner {
    listener: UnixListener,
    path: PathBuf,
    /// the socket file's inode: only that one is removed at the end
    ino: u64,
}

impl Owner {
    /// Listens at `path`. Ok(None): another kept window answers there already.
    pub fn bind(path: &Path) -> std::io::Result<Option<Owner>> {
        if UnixStream::connect(path).is_ok() {
            return Ok(None);
        }
        // (a socket left by a window that was killed: nothing answers it)
        let _ = std::fs::remove_file(path);
        let listener = UnixListener::bind(path)?;
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600));
        listener.set_nonblocking(true)?;
        let ino = std::fs::symlink_metadata(path).map(|m| m.ino()).unwrap_or(0);
        Ok(Some(Owner { listener, path: path.to_path_buf(), ino }))
    }

    /// The links that came since (never waits for a caller that isn't there)
    pub fn poll(&self) -> Vec<Handover> {
        let mut out = Vec::new();
        // (a few at most per look: a flood never holds the window up)
        for _ in 0..8 {
            match self.listener.accept() {
                Ok((s, _)) => out.extend(serve(s)),
                Err(_) => break,
            }
        }
        out
    }

    /// The socket is still this window's (not taken over by another)
    pub fn still_ours(&self) -> bool {
        std::fs::symlink_metadata(&self.path).is_ok_and(|m| m.ino() == self.ino)
    }
}

impl Drop for Owner {
    fn drop(&mut self) {
        if self.still_ours() {
            let _ = std::fs::remove_file(&self.path);
        }
    }
}

fn serve(s: UnixStream) -> Option<Handover> {
    let _ = s.set_nonblocking(false);
    let _ = s.set_read_timeout(Some(Duration::from_millis(500)));
    let _ = s.set_write_timeout(Some(Duration::from_millis(500)));
    if !same_user(&s) {
        return None;
    }
    let mut line = String::new();
    BufReader::new((&s).take(MOST)).read_line(&mut line).ok()?;
    let h = decode(&line);
    let _ = (&s).write_all(if h.is_some() { b"ok\n" } else { b"no\n" });
    h
}

/// The caller is this user (SO_PEERCRED)
fn same_user(s: &UnixStream) -> bool {
    use std::os::unix::io::AsRawFd;
    let mut cred = libc::ucred { pid: 0, uid: u32::MAX, gid: 0 };
    let mut len = std::mem::size_of::<libc::ucred>() as libc::socklen_t;
    let r = unsafe { libc::getsockopt(s.as_raw_fd(), libc::SOL_SOCKET, libc::SO_PEERCRED, &mut cred as *mut libc::ucred as *mut libc::c_void, &mut len) };
    r == 0 && cred.uid == unsafe { libc::getuid() }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::args::Rect;

    fn browse(target: Option<&str>) -> Args {
        Args { mode: Mode::Browse, place: Place::Rules, title: None, target: target.map(str::to_string), reader: false, placeholder: None }
    }

    #[test]
    fn only_plain_links_are_handed_over() {
        let h = hands_over(&browse(Some(" https://example.com/a ")), "tok").unwrap();
        assert_eq!(h, Handover { url: "https://example.com/a".into(), reader: false, token: "tok".into() });
        assert!(hands_over(&browse(Some("http://a.b")), "").is_some());
        let mut r = browse(Some("https://a.b/story"));
        r.reader = true;
        assert!(hands_over(&r, "").unwrap().reader);
        // (a blank window, a file, a search, another scheme: a window of its own)
        assert_eq!(hands_over(&browse(None), ""), None);
        assert_eq!(hands_over(&browse(Some("/home/me/a.html")), ""), None);
        assert_eq!(hands_over(&browse(Some("file:///home/me/a.html")), ""), None);
        assert_eq!(hands_over(&browse(Some("water lilies")), ""), None);
        assert_eq!(hands_over(&browse(Some("mailto:a@b.c")), ""), None);
        // (the special modes and placed windows always get their own process)
        for mode in [Mode::QuickLook, Mode::Portal, Mode::Lens("/tmp/p.png".into()), Mode::SignIn { url: "https://a.b".into(), done: "x://".into() }] {
            let mut a = browse(Some("https://a.b"));
            a.mode = mode;
            assert_eq!(hands_over(&a, ""), None);
        }
        let r = Rect { x: 0, y: 0, w: 10, h: 10 };
        for place in [Place::From(r), Place::At(r)] {
            let mut a = browse(Some("https://a.b"));
            a.place = place;
            assert_eq!(hands_over(&a, ""), None);
        }
    }

    #[test]
    fn the_line_round_trips() {
        let h = Handover { url: "https://a.b/?q=\"x\"\n".trim().into(), reader: true, token: "t-1".into() };
        let line = encode(&h);
        assert!(line.ends_with('\n') && line.matches('\n').count() == 1);
        assert_eq!(decode(&line), Some(h));
        assert_eq!(decode("{\"open\":\"javascript:alert(1)\"}"), None);
        assert_eq!(decode("{\"open\":\"file:///etc/passwd\"}"), None);
        assert_eq!(decode("nonsense"), None);
        assert_eq!(decode(""), None);
        assert_eq!(decode("{\"open\":\"https://a.b\"}").unwrap().token, "");
    }

    #[test]
    fn a_kept_window_takes_the_link() {
        let dir = std::env::temp_dir().join(format!("tessera-web-single-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join(SOCKET);
        // (nobody there: the caller opens its own window)
        let h = Handover { url: "https://example.com/".into(), reader: false, token: String::new() };
        assert!(send(&path, &h).is_err());
        // (a stale file: taken over)
        std::fs::write(&path, b"").unwrap();
        let owner = Owner::bind(&path).unwrap().expect("bound");
        assert!(owner.still_ours());
        assert_eq!(std::fs::metadata(&path).map(|m| m.mode() & 0o777).unwrap(), 0o600);
        // (a second kept window leaves it to the first)
        assert!(Owner::bind(&path).unwrap().is_none());
        assert!(owner.poll().is_empty());
        let (p, h2) = (path.clone(), h.clone());
        let caller = std::thread::spawn(move || send(&p, &h2).is_ok());
        let mut got = Vec::new();
        for _ in 0..200 {
            got.extend(owner.poll());
            if !got.is_empty() {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(caller.join().unwrap());
        assert_eq!(got, vec![h.clone()]);
        // (gone with the window: the next caller opens its own)
        drop(owner);
        assert!(!path.exists());
        assert!(send(&path, &h).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
