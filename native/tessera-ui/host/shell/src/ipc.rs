//! The standalone shell's IPC (what `qs ipc call <target> <fn> …` is to the QML
//! shell): a Unix socket the host listens on, and the client
//! `tessera-ui ipc call <target> <fn> [args…]` that keybinds and scripts run.
//!
//! The socket is $XDG_RUNTIME_DIR/tessera/ipc.sock (the folder 0700, the
//! socket 0600). A request is one line, a JSON array of the strings after
//! `ipc` (`["call","panels","toggle","spotlight"]`, the form shell-ipc.sh
//! passes to `qs ipc call`); it is routed with
//! tessera_core::host::route_ipc(args, Some(reply)) to the service that owns
//! the target, and what that service answers is written back (then the
//! connection closes). The client prints the answer (like `qs ipc call`
//! prints a function's return value) and exits 0; 1 when no shell answers;
//! 3 (UNKNOWN_EXIT, with the error) when the shell has no such target or
//! function (audit #563).

use serde_json::Value;
use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::time::Duration;
use tessera_core::host::{Host, Service};

/// $XDG_RUNTIME_DIR/tessera/ipc.sock (TESSERA_IPC_SOCKET names another, for tests and sandboxes)
pub fn socket_path() -> PathBuf {
    if let Some(p) = tessera_core::env::var("IPC_SOCKET").filter(|p| !p.is_empty()) {
        return PathBuf::from(p);
    }
    crate::common::runtime_dir().join("tessera/ipc.sock")
}

/// What a request carries: the strings after `ipc`, with a leading `call` dropped
/// (`qs ipc call target fn args…`; `target fn args…` also works)
pub fn parse_request(line: &str) -> Option<Vec<String>> {
    let v: Value = serde_json::from_str(line.trim()).ok()?;
    let mut args: Vec<String> = v.as_array()?.iter().map(|x| x.as_str().map(String::from).unwrap_or_else(|| x.to_string())).collect();
    if args.first().is_some_and(|a| a == "call") {
        args.remove(0);
    }
    (!args.is_empty()).then_some(args)
}

/// The request line for the strings after `ipc`
pub fn request_line(args: &[String]) -> String {
    format!("{}\n", serde_json::to_string(args).unwrap_or_else(|_| "[]".into()))
}

/// The IPC targets the shell's own parts answer: what `ipc show` lists only
/// when the host can't be asked (it lists every service's targets itself)
pub const TARGETS: &[&str] = &["panels", "shell", "rustui", "island", "activity", "cooldown", "conflicts", "lock", "loginIntro", "osd", "polkit", "welcome", "shortcut", "tour"];

/// One connection: read the request, route it, wait for the answer, write it
fn serve(mut s: UnixStream) {
    let _ = s.set_read_timeout(Some(Duration::from_secs(5)));
    let mut line = String::new();
    if BufReader::new(&s).take(1 << 20).read_line(&mut line).is_err() {
        return;
    }
    let reply = match parse_request(&line) {
        None => "tessera-ui ipc: expected a JSON array of arguments\n".to_string(),
        Some(args) => {
            // (`show` goes through the host too: every service's targets, and
            // an answer proves the host loop is turning, not only this thread)
            let (tx, rx) = std::sync::mpsc::channel::<String>();
            if !tessera_core::host::route_ipc(&args, Some(tx)) {
                if args[0] == "show" {
                    TARGETS.iter().map(|t| format!("target {t}\n")).collect()
                } else {
                    "tessera-ui ipc: the shell is not running standalone\n".to_string()
                }
            } else {
                // (a service answers within the loop's turn; no answer for 10 s: the call is done anyway)
                match rx.recv_timeout(Duration::from_secs(10)) {
                    Ok(a) if a.is_empty() => String::new(),
                    Ok(a) if a.ends_with('\n') => a,
                    Ok(a) => a + "\n",
                    Err(_) => String::new(),
                }
            }
        }
    };
    let _ = s.write_all(reply.as_bytes());
}

/// The socket's folder is safe to listen in: ours, and nobody else may write in it
pub fn dir_is_private(owner: u32, mode: u32, me: u32) -> bool {
    owner == me && mode & 0o022 == 0
}

/// Listen on the socket (a stale one from a shell that died is replaced; one
/// that answers is not: a second shell would fight the first)
pub fn listen(path: &Path) -> std::io::Result<UnixListener> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
        let _ = std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700));
        // (a folder someone else made, or one others may write in, could have the
        // socket swapped under us: refuse it rather than answer through it)
        let m = std::fs::metadata(dir)?;
        if !dir_is_private(m.uid(), m.permissions().mode(), unsafe { libc::getuid() }) {
            return Err(std::io::Error::new(std::io::ErrorKind::PermissionDenied, format!("{} isn't private to this user", dir.display())));
        }
    }
    if path.exists() {
        if UnixStream::connect(path).is_ok() {
            return Err(std::io::Error::new(std::io::ErrorKind::AddrInUse, "another tessera-ui answers on the IPC socket"));
        }
        let _ = std::fs::remove_file(path);
    }
    let l = UnixListener::bind(path)?;
    let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600));
    Ok(l)
}

#[derive(Default)]
pub struct IpcServer {
    path: Option<PathBuf>,
}

impl Service for IpcServer {
    fn name(&self) -> &'static str {
        "Ipc"
    }
    fn start(&mut self, _h: &mut Host) {
        let path = socket_path();
        match listen(&path) {
            Ok(l) => {
                self.path = Some(path);
                std::thread::spawn(move || {
                    use std::sync::atomic::{AtomicUsize, Ordering};
                    static OPEN: AtomicUsize = AtomicUsize::new(0);
                    for s in l.incoming().flatten() {
                        // (a thread each: a slow client never holds up the next;
                        // at most 32 at once, so a runaway script can't pile them up)
                        if OPEN.fetch_add(1, Ordering::SeqCst) >= 32 {
                            OPEN.fetch_sub(1, Ordering::SeqCst);
                            continue;
                        }
                        std::thread::spawn(move || {
                            serve(s);
                            OPEN.fetch_sub(1, Ordering::SeqCst);
                        });
                    }
                });
            }
            Err(e) => eprintln!("tessera-ui: ipc: no socket at {}: {e}", path.display()),
        }
    }
    fn quit(&mut self, _h: &mut Host) {
        if let Some(p) = self.path.take() {
            let _ = std::fs::remove_file(p);
        }
    }
}

/// Ask a socket: the request, the whole answer
pub fn ask(path: &Path, args: &[String]) -> std::io::Result<String> {
    let mut s = UnixStream::connect(path)?;
    s.set_read_timeout(Some(Duration::from_secs(15)))?;
    s.write_all(request_line(args).as_bytes())?;
    let mut out = String::new();
    s.read_to_string(&mut out)?;
    Ok(out)
}

/// `tessera-ui ipc …` (args after "ipc"): the exit code
pub fn client(args: &[String]) -> i32 {
    let mut args: Vec<String> = args.to_vec();
    if args.is_empty() || args[0] == "-h" || args[0] == "--help" {
        eprintln!("usage: tessera-ui ipc call <target> <function> [arguments…]\n       tessera-ui ipc show");
        return 2;
    }
    if args[0] != "call" && args[0] != "show" {
        args.insert(0, "call".into());
    }
    if args[0] == "call" && args.len() < 3 {
        eprintln!("tessera-ui ipc: call needs a target and a function");
        return 2;
    }
    let path = socket_path();
    match ask(&path, &args) {
        Ok(out) => answered(&out),
        Err(e) => {
            // (a socket nothing listens on is left by a tessera-ui that
            // crashed: removed, so shell-ipc.sh's next call goes straight to
            // the QML fallback instead of trying it first)
            if stale(&e) {
                let _ = std::fs::remove_file(&path);
            }
            eprintln!("tessera-ui ipc: no Tessera shell is running ({e})");
            1
        }
    }
}

/// The exit code when the shell answered that nothing has that target or
/// function (a typo, a renamed verb). Not 1: shell-ipc.sh takes 1 as "no
/// shell here" and tries the QML one (audit #563)
pub const UNKNOWN_EXIT: i32 = 3;

/// What the client does with the shell's answer: prints it and exits 0, or
/// says that nothing answers that call and exits UNKNOWN_EXIT
fn answered(out: &str) -> i32 {
    if let Some(call) = tessera_core::host::unknown_in(out) {
        eprintln!("tessera-ui ipc: the shell has no such command: {call} (tessera-ui ipc show lists its targets)");
        return UNKNOWN_EXIT;
    }
    print!("{out}");
    let _ = std::io::stdout().flush();
    0
}

/// A connect error that means the socket file is there but nothing listens
/// (the shell that made it died without its quit())
pub fn stale(e: &std::io::Error) -> bool {
    e.kind() == std::io::ErrorKind::ConnectionRefused
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_socket_folder_must_be_ours_and_closed() {
        assert!(dir_is_private(1000, 0o40700, 1000));
        assert!(!dir_is_private(1001, 0o40700, 1000));
        assert!(!dir_is_private(1000, 0o40777, 1000));
        assert!(!dir_is_private(1000, 0o41777, 1000));
    }

    #[test]
    fn requests_are_json_arrays_with_or_without_call() {
        assert_eq!(parse_request(r#"["call","panels","toggle","spotlight"]"#), Some(vec!["panels".into(), "toggle".into(), "spotlight".into()]));
        assert_eq!(parse_request(r#" ["lock","lock"] "#), Some(vec!["lock".into(), "lock".into()]));
        // (numbers and booleans arrive as their text)
        assert_eq!(parse_request(r#"["island","hot",true]"#), Some(vec!["island".into(), "hot".into(), "true".into()]));
        for bad in ["", "panels toggle", "{}", "[]", r#"["call"]"#] {
            assert_eq!(parse_request(bad), None, "{bad}");
        }
    }

    #[test]
    fn request_lines_round_trip_awkward_arguments() {
        let args: Vec<String> = ["call", "panels", "shareFiles", "/a b\n/c\"d"].iter().map(|s| s.to_string()).collect();
        let line = request_line(&args);
        assert!(line.ends_with('\n') && line.matches('\n').count() == 1);
        assert_eq!(parse_request(&line).unwrap(), args[1..].to_vec());
    }

    #[test]
    fn the_client_gets_the_servers_answer() {
        let dir = std::env::temp_dir().join(format!("tessera-ipc-test-{}", std::process::id()));
        let path = dir.join("ipc.sock");
        let l = listen(&path).unwrap();
        assert_eq!(std::fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o600);
        let t = std::thread::spawn(move || {
            let (mut s, _) = l.accept().unwrap();
            let mut line = String::new();
            BufReader::new(&s).read_line(&mut line).unwrap();
            let args = parse_request(&line).unwrap();
            s.write_all(format!("got {}\n", args.join(" ")).as_bytes()).unwrap();
        });
        let out = ask(&path, &["call".into(), "shell".into(), "ready".into()]).unwrap();
        assert_eq!(out, "got shell ready\n");
        t.join().unwrap();
        // a second shell does not take the socket of one that answers
        let l2 = listen(&path);
        assert!(l2.is_ok(), "(the first is gone: the stale socket is replaced)");
        drop(l2);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_socket_left_by_a_dead_shell_is_stale() {
        let dir = std::env::temp_dir().join(format!("tessera-ipc-stale-{}", std::process::id()));
        let path = dir.join("ipc.sock");
        drop(listen(&path).unwrap());
        assert!(path.exists(), "(a crash leaves the file)");
        let e = ask(&path, &["call".into(), "lock".into(), "lock".into()]).unwrap_err();
        assert!(stale(&e), "{e}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_call_the_shell_doesnt_know_exits_3() {
        assert_eq!(answered(&tessera_core::host::unknown_answer("lokc", "lock")), UNKNOWN_EXIT);
        assert_eq!(answered("yes\n"), 0);
        assert_eq!(answered(""), 0);
        // (not 1, which shell-ipc.sh takes as "no shell" and goes on to the QML one)
        assert_ne!(UNKNOWN_EXIT, 1);
        let sh = include_str!("../../../../../shell/assets/scripts/shell-ipc.sh");
        assert!(sh.contains("[[ $rc -ne 1 ]] && exit \"$rc\""), "shell-ipc.sh passes 3 on");
    }

    #[test]
    fn nobody_listening_is_an_error() {
        let p = std::env::temp_dir().join("tessera-ipc-nobody-here.sock");
        assert!(ask(&p, &["call".into(), "a".into(), "b".into()]).is_err());
    }
}
