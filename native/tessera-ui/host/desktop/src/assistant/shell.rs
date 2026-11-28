//! `shell.read`: the assistant's read-only commands (28 Nov evening, the
//! user's decision: "a read-only shell: an allowlisted set of read-only
//! commands, never anything that writes"; "it must NEVER delete or modify
//! files on the system").
//!
//! `check` decides, `run` runs. A command is ONE program and its
//! arguments, split here (simple quotes only) and started directly, never
//! through a shell: there are no pipes, redirections, `;`, `&&`, `$(…)`,
//! globs or variables, and any of their characters refuses the command.
//! Then, in this order:
//!   1. the blocklist: programs that delete or change files, run other
//!      programs or become root (rm, mv, dd, chmod, sudo, bash, python,
//!      env, xargs, find, sed, tee…) are refused, always, whatever comes after;
//!   2. the allowlist: only these programs, each with its own rule for its
//!      arguments (`ip` and `nmcli` without the words that change things,
//!      `systemctl` only to show, `upower` and `top` never left running…);
//!   3. paths: what's read is never a secret (~/.ssh, keyrings, GnuPG,
//!      browser profiles, password stores, shell histories, /etc/shadow,
//!      a process's environment, /dev).
//! It runs with a timeout (`TIMEOUT`) and its output is cut (`MOST`).

use std::io::Read;
use std::path::{Component, Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

pub const TIMEOUT: Duration = Duration::from_secs(5);
/// The output given to the model, at most (characters)
pub const MOST: usize = 4000;

#[derive(Clone, Debug, PartialEq)]
pub enum Verdict {
    /// the program and its arguments, as they will run
    Ok(Vec<String>),
    /// it would change or delete files, or run as root: never
    Blocked(String),
    /// not on the read-only list (or a secret path)
    NotAllowed(String),
}

/// Programs that delete or change files, run other programs, or become
/// root: never, whatever their arguments
pub const BLOCKED: &[&str] = &[
    // files
    "rm", "rmdir", "unlink", "shred", "mv", "cp", "dd", "ln", "mkdir", "mktemp", "touch", "truncate", "fallocate", "tee", "install", "chmod", "chown", "chgrp", "chattr",
    "setfacl", "mknod", "mkfifo", "rsync", "scp", "sftp", "tar", "zip", "unzip", "gzip", "gunzip", "bzip2", "xz", "zstd", "7z", "split", "csplit", "patch", "sed", "awk", "gawk", "perl",
    "rename", "sort", "uniq", "wipefs", "mkfs", "fdisk", "sfdisk", "gdisk", "parted", "mount", "umount", "losetup", "swapon", "swapoff", "sync", "trash", "trash-put", "gio",
    // what runs other programs (and so anything)
    "sh", "bash", "zsh", "fish", "dash", "ksh", "csh", "tcsh", "nu", "xonsh", "env", "xargs", "find", "exec", "eval", "nohup", "setsid", "timeout", "nice", "ionice", "watch",
    "time", "strace", "busybox", "python", "python3", "python2", "ruby", "node", "deno", "bun", "lua", "luajit", "php", "tclsh", "expect", "make", "cargo", "npm", "npx", "pnpm", "yarn",
    "pip", "pip3", "uv", "git", "vim", "vi", "nvim", "nano", "emacs", "ed", "ex", "less", "more", "man", "script", "tmux", "screen", "socat", "nc", "ncat", "telnet", "ssh",
    "curl", "wget", "aria2c",
    // root, packages, the system's state
    "sudo", "doas", "su", "pkexec", "run0", "sg", "newgrp", "passwd", "chsh", "chfn", "useradd", "userdel", "usermod", "groupadd", "crontab", "at", "pacman", "yay", "paru", "makepkg",
    "apt", "apt-get", "dpkg", "dnf", "yum", "rpm", "zypper", "flatpak", "snap", "systemd-run", "reboot", "shutdown", "poweroff", "halt", "kill", "pkill", "killall", "xkill", "gsettings",
    "dconf", "xdg-settings", "xdg-mime", "xdg-open", "wl-copy", "wtype", "ydotool", "dbus-send", "busctl", "gdbus", "qdbus", "tessera-ui", "tessera-settings", "sqlite3",
];

/// Words that are refused wherever they come in a command (a writer hidden
/// after a wrapper or a `&&`): the ones that delete, change or become root
const ANYWHERE: &[&str] = &[
    "rm", "rmdir", "unlink", "shred", "mv", "cp", "dd", "truncate", "fallocate", "chmod", "chown", "chgrp", "chattr", "tee", "sed", "wipefs", "mkfs", "fdisk", "parted", "find", "xargs",
    "sudo", "doas", "su", "pkexec", "run0", "sh", "bash", "zsh", "fish", "dash", "python", "python3", "perl", "ruby", "node", "env", "rsync", "install", "touch", "mkdir", "ln",
];

/// The read-only programs, and how their arguments are checked
#[derive(Clone, Copy, Debug, PartialEq)]
enum Rule {
    /// any options, no paths read
    Plain,
    /// options and paths (each path checked for secrets)
    Files,
    /// only with one of these first words (a subcommand), never these
    Sub(&'static [&'static str], &'static [&'static str]),
    /// none of these words anywhere
    Without(&'static [&'static str]),
}

const ALLOWED: &[(&str, Rule)] = &[
    ("df", Rule::Plain), ("free", Rule::Plain), ("uptime", Rule::Plain), ("uname", Rule::Plain), ("whoami", Rule::Plain), ("id", Rule::Plain),
    ("groups", Rule::Plain), ("nproc", Rule::Plain), ("arch", Rule::Plain), ("lscpu", Rule::Plain), ("lsblk", Rule::Plain), ("lsusb", Rule::Plain), ("lspci", Rule::Plain),
    ("lsmod", Rule::Plain), ("lsmem", Rule::Plain), ("findmnt", Rule::Plain), ("sensors", Rule::Without(&["-s", "--set"])), ("date", Rule::Without(&["-s", "--set"])), ("cal", Rule::Plain),
    ("who", Rule::Plain), ("w", Rule::Plain), ("vmstat", Rule::Plain), ("locale", Rule::Plain), ("ps", Rule::Plain), ("pgrep", Rule::Plain), ("pidof", Rule::Plain),
    ("which", Rule::Plain), ("acpi", Rule::Plain), ("nvidia-smi", Rule::Without(&["-r", "--gpu-reset", "-pm", "-pl", "-ac", "-rac", "-c", "-e", "-am", "-caa", "--persistence-mode", "--power-limit"])),
    ("top", Rule::Plain),
    ("ls", Rule::Files), ("cat", Rule::Files), ("head", Rule::Files), ("tail", Rule::Files), ("wc", Rule::Files), ("stat", Rule::Files), ("du", Rule::Files),
    ("realpath", Rule::Files), ("readlink", Rule::Files),
    ("upower", Rule::Without(&["--monitor", "-m", "--monitor-detail"])),
    ("ip", Rule::Without(&["set", "add", "del", "delete", "flush", "change", "replace", "append", "prepend", "save", "restore", "monitor", "exec", "netns", "up", "down", "-batch", "-b", "-force"])),
    ("nmcli", Rule::Without(&["up", "down", "delete", "del", "modify", "mod", "add", "edit", "connect", "disconnect", "on", "off", "reload", "load", "import", "export", "clone", "hotspot", "set", "monitor", "rescan", "--ask", "-a", "hostname", "logging", "reapply", "agent", "secrets", "--show-secrets", "-s"])),
    ("systemctl", Rule::Sub(&["status", "is-active", "is-enabled", "is-failed", "list-units", "list-timers", "list-unit-files", "list-sockets", "show"], &[])),
    ("timedatectl", Rule::Sub(&["status", "show", "list-timezones", "timesync-status"], &[])),
    ("localectl", Rule::Sub(&["status", "list-locales", "list-keymaps"], &[])),
    ("hostnamectl", Rule::Sub(&["status"], &[])),
    ("loginctl", Rule::Sub(&["list-sessions", "list-users", "show-session", "session-status", "user-status", "show-user", "list-seats"], &[])),
    ("pactl", Rule::Sub(&["info", "list", "stat", "get-default-sink", "get-default-source", "get-sink-volume", "get-sink-mute", "get-source-volume", "get-source-mute"], &[])),
    ("wpctl", Rule::Sub(&["status", "get-volume", "inspect"], &[])),
    ("hyprctl", Rule::Sub(&["version", "monitors", "workspaces", "activeworkspace", "clients", "activewindow", "devices", "layers", "getoption", "systeminfo", "cursorpos", "binds"], &[])),
    ("brightnessctl", Rule::Without(&["set", "s", "-r", "--restore", "-s", "--save"])),
    ("bluetoothctl", Rule::Sub(&["devices", "info", "show", "list", "paired-devices"], &[])),
    ("powerprofilesctl", Rule::Sub(&["get", "list"], &[])),
];

/// Characters a shell would read: one program and its words only
const SHELLISH: &[char] = &['|', ';', '&', '>', '<', '`', '$', '(', ')', '{', '}', '*', '?', '[', ']', '\\', '\n', '\r', '!', '#'];

/// The words of a command: split on spaces, '…' and "…" kept whole
pub fn words(cmd: &str) -> Result<Vec<String>, String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut quote: Option<char> = None;
    let mut any = false;
    for c in cmd.chars() {
        match quote {
            Some(q) if c == q => quote = None,
            Some(_) => cur.push(c),
            None if c == '\'' || c == '"' => {
                quote = Some(c);
                any = true;
            }
            None if c.is_whitespace() => {
                if !cur.is_empty() || any {
                    out.push(std::mem::take(&mut cur));
                }
                any = false;
            }
            None => cur.push(c),
        }
    }
    if quote.is_some() {
        return Err("a quote isn't closed".into());
    }
    if !cur.is_empty() || any {
        out.push(cur);
    }
    Ok(out)
}

fn home() -> PathBuf {
    std::env::var_os("HOME").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("/nonexistent"))
}

/// Under HOME: what's never read (keys, keyrings, browser profiles,
/// password stores, histories, tokens)
const SECRET_IN_HOME: &[&str] = &[
    ".ssh", ".gnupg", ".password-store", ".pki", ".local/share/keyrings", ".local/share/kwalletd", ".mozilla", ".zen", ".librewolf", ".floorp", ".waterfox", ".thunderbird",
    ".config/google-chrome", ".config/chromium", ".config/BraveSoftware", ".config/vivaldi", ".config/microsoft-edge", ".config/opera", ".var/app", ".aws", ".azure",
    ".kube", ".docker", ".config/gh", ".config/hub", ".netrc", ".git-credentials", ".npmrc", ".pypirc", ".cargo/credentials", ".cargo/credentials.toml",
    ".bash_history", ".zsh_history", ".zhistory", ".local/share/fish/fish_history", ".python_history", ".lesshst", ".viminfo", ".local/share/recently-used.xbel",
    ".config/tessera/keys", ".local/share/tessera/screentime", ".local/state/tessera/ai-chats", ".local/share/tessera/ai-chats", ".config/Signal", ".config/discord",
    ".config/Slack", ".local/share/TelegramDesktop", ".config/Bitwarden", ".config/1Password", ".config/KeePassXC", ".cert", ".mysql_history", ".psql_history",
];
const SECRET_SYSTEM: &[&str] = &["/etc/shadow", "/etc/gshadow", "/etc/shadow-", "/etc/gshadow-", "/etc/sudoers", "/etc/sudoers.d", "/root", "/dev", "/run/user", "/etc/ssh", "/etc/ssl/private", "/var/lib/sss", "/etc/NetworkManager/system-connections", "/var/lib/iwd", "/etc/wpa_supplicant", "/var/lib/bluetooth", "/boot/efi"];
/// Words in a file's name that mean a secret
const SECRET_NAMES: &[&str] = &["id_rsa", "id_ed25519", "id_ecdsa", "id_dsa", ".pem", ".key", ".p12", ".pfx", ".kdbx", "secret", "token", "password", "passwd", "credential", ".env", "cookies", "login data", "logins.json", "key4.db", "key3.db", "wallet", "keyring", "history"];

/// The path as it would be read: ~ expanded, made absolute, `..` taken
/// out, and the link followed when there is one
fn resolve(p: &str) -> PathBuf {
    let p = if p == "~" {
        home()
    } else if let Some(r) = p.strip_prefix("~/") {
        home().join(r)
    } else {
        PathBuf::from(p)
    };
    let p = if p.is_absolute() { p } else { std::env::current_dir().unwrap_or_else(|_| home()).join(p) };
    if let Ok(c) = std::fs::canonicalize(&p) {
        return c;
    }
    let mut out = PathBuf::new();
    for c in p.components() {
        match c {
            Component::ParentDir => {
                out.pop();
            }
            Component::CurDir => {}
            other => out.push(other),
        }
    }
    out
}

/// Why a path is never read (None: it may be)
pub fn secret(path: &str) -> Option<String> {
    let p = resolve(path);
    let h = home();
    let s = p.to_string_lossy().to_lowercase();
    for x in SECRET_IN_HOME {
        if p.starts_with(h.join(x)) {
            return Some(format!("{path} is private (~/{x})"));
        }
    }
    for x in SECRET_SYSTEM {
        if p.starts_with(x) {
            return Some(format!("{path} is private"));
        }
    }
    // (a process's environment and memory)
    if p.starts_with("/proc") && ["environ", "mem", "maps", "smaps", "pagemap", "auxv", "fd", "map_files", "root", "cwd"].iter().any(|n| p.components().any(|c| c.as_os_str() == *n)) {
        return Some(format!("{path} is private"));
    }
    let name = p.file_name().map(|n| n.to_string_lossy().to_lowercase()).unwrap_or_default();
    if SECRET_NAMES.iter().any(|w| name.contains(w)) || s.contains("/.git/") {
        return Some(format!("{path} looks private"));
    }
    None
}

fn base(prog: &str) -> &str {
    Path::new(prog).file_name().and_then(|n| n.to_str()).unwrap_or(prog)
}

/// Is this command allowed, and as what will it run
pub fn check(cmd: &str) -> Verdict {
    let cmd = cmd.trim();
    if cmd.is_empty() {
        return Verdict::NotAllowed("No command was given.".into());
    }
    let w = match words(cmd) {
        Ok(w) if !w.is_empty() => w,
        Ok(_) => return Verdict::NotAllowed("No command was given.".into()),
        Err(e) => return Verdict::NotAllowed(format!("That command isn't right: {e}.")),
    };
    // (the blocklist first: the program (`/bin/rm`, `"rm"`, `RM`), then a
    // writer anywhere after it (`sudo rm`, `ls && rm`, `cat x | tee y`))
    let never = || Verdict::Blocked(format!("“{cmd}” isn't run: I never delete or change files, run other programs or act as root."));
    let b0 = base(&w[0]).to_lowercase();
    if BLOCKED.contains(&b0.as_str()) || b0.starts_with("mkfs.") {
        return never();
    }
    for word in cmd.split(|c: char| c.is_whitespace() || SHELLISH.contains(&c) || c == '\'' || c == '"') {
        let b = base(word).to_lowercase();
        if ANYWHERE.contains(&b.as_str()) || b.starts_with("mkfs.") {
            return never();
        }
    }
    if cmd.chars().any(|c| SHELLISH.contains(&c)) {
        // ("df -h | sort": one program at a time, no pipes, redirections or variables)
        return Verdict::NotAllowed("Only one read-only command at a time, without pipes, redirections or variables.".into());
    }
    let prog = base(&w[0]).to_string();
    let Some((_, rule)) = ALLOWED.iter().find(|(n, _)| *n == prog) else {
        return Verdict::NotAllowed(format!("{prog} isn't one of the read-only commands I can run (df, free, uptime, ps, ls, cat, upower, ip, nmcli, lsblk, sensors…)."));
    };
    // (it runs from the PATH, by its own name: never a program at a path given)
    if w[0].contains('/') {
        return Verdict::NotAllowed("Name the command without its path.".into());
    }
    let args = &w[1..];
    match rule {
        Rule::Plain => {}
        Rule::Files => {
            for a in args {
                if a.starts_with('-') {
                    // (tail never follows a file for ever)
                    if prog == "tail" && (a == "-f" || a == "-F" || a.starts_with("--follow") || (a.starts_with('-') && !a.starts_with("--") && a.contains('f'))) {
                        return Verdict::NotAllowed("tail can't follow a file here.".into());
                    }
                    continue;
                }
                if let Some(why) = secret(a) {
                    return Verdict::NotAllowed(format!("I don't read that: {why}."));
                }
            }
        }
        Rule::Sub(subs, never) => {
            let first = args.iter().find(|a| !a.starts_with('-'));
            match first {
                Some(s) if subs.contains(&s.as_str()) => {}
                // (bare `hostnamectl`, `timedatectl`, `localectl`, `wpctl`, `bluetoothctl`: their status)
                None if ["hostnamectl", "timedatectl", "localectl", "loginctl", "powerprofilesctl"].contains(&prog.as_str()) => {}
                _ => return Verdict::NotAllowed(format!("{prog} is only run to show things ({}).", subs.join(", "))),
            }
            if args.iter().any(|a| never.contains(&a.as_str())) {
                return Verdict::NotAllowed(format!("{prog} is only run to show things."));
            }
        }
        Rule::Without(never) => {
            let hit = |a: &String| {
                let a = a.to_lowercase();
                never.iter().any(|n| a == *n || (n.starts_with('-') && a.starts_with(&format!("{n}="))))
            };
            if let Some(a) = args.iter().find(|a| hit(a)) {
                return Verdict::NotAllowed(format!("{prog} {a} changes things: only reading is allowed."));
            }
        }
    }
    let mut argv = w.clone();
    argv[0] = prog.clone();
    match prog.as_str() {
        // (never left running: one round)
        "top" if !argv.iter().any(|a| a == "-b" || a.starts_with("-b")) => argv.extend(["-b".into(), "-n".into(), "1".into()]),
        "systemctl" | "loginctl" | "timedatectl" | "hostnamectl" if !argv.iter().any(|a| a == "--no-pager") => argv.push("--no-pager".into()),
        _ => {}
    }
    Verdict::Ok(argv)
}

/// Run what `check` allowed (on a thread): its output, cut; Err: why it failed
pub fn run(argv: &[String]) -> Result<String, String> {
    // (`upower -i` with no device: the battery's)
    let argv: Vec<String> = if argv.first().is_some_and(|p| p == "upower") && (argv.len() == 1 || (argv.len() == 2 && (argv[1] == "-i" || argv[1] == "--show-info"))) {
        let list = capture(&["upower".into(), "-e".into()]).unwrap_or_default();
        match list.lines().find(|l| l.contains("battery_") || l.contains("/battery")) {
            Some(dev) => vec!["upower".into(), "-i".into(), dev.trim().into()],
            None => return Ok("No battery was found (upower -e lists none).".into()),
        }
    } else {
        argv.to_vec()
    };
    let out = capture(&argv)?;
    let shown = argv.join(" ");
    Ok(format!("$ {shown}\n{}", cut(out.trim_end(), MOST)))
}

fn cut(s: &str, most: usize) -> String {
    if s.chars().count() <= most {
        return s.to_string();
    }
    let mut out: String = s.chars().take(most).collect();
    out.push_str("\n… (cut)");
    out
}

/// The program's output (stdout, else stderr), within TIMEOUT
fn capture(argv: &[String]) -> Result<String, String> {
    let mut c = Command::new(&argv[0]);
    c.args(&argv[1..]).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    // (the same words whatever the language; no colours)
    c.env("LC_ALL", "C.UTF-8").env("NO_COLOR", "1").env("SYSTEMD_PAGER", "").env("PAGER", "cat");
    let mut child = c.spawn().map_err(|e| format!("{} couldn't start: {e}", argv[0]))?;
    let mut stdout = child.stdout.take();
    let mut stderr = child.stderr.take();
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut o = Vec::new();
        let mut e = Vec::new();
        if let Some(s) = stdout.as_mut() {
            let _ = s.take(256 << 10).read_to_end(&mut o);
        }
        if let Some(s) = stderr.as_mut() {
            let _ = s.take(64 << 10).read_to_end(&mut e);
        }
        let _ = tx.send((o, e));
    });
    let until = Instant::now() + TIMEOUT;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                let (o, e) = rx.recv_timeout(Duration::from_secs(1)).unwrap_or_default();
                let o = String::from_utf8_lossy(&o).into_owned();
                let e = String::from_utf8_lossy(&e).into_owned();
                if !status.success() && o.trim().is_empty() {
                    return Err(if e.trim().is_empty() { format!("{} failed ({status})", argv[0]) } else { cut(e.trim(), 600) });
                }
                return Ok(if o.trim().is_empty() { e } else { o });
            }
            Ok(None) if Instant::now() < until => std::thread::sleep(Duration::from_millis(20)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!("{} took more than {} s, so it was stopped.", argv[0], TIMEOUT.as_secs()));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ok(c: &str) -> Vec<String> {
        match check(c) {
            Verdict::Ok(v) => v,
            other => panic!("{c}: {other:?}"),
        }
    }
    fn blocked(c: &str) -> bool {
        matches!(check(c), Verdict::Blocked(_))
    }
    fn refused(c: &str) -> bool {
        !matches!(check(c), Verdict::Ok(_))
    }

    #[test]
    fn read_only_commands_run() {
        for c in ["df -h", "free -h", "uptime", "uptime -p", "ps aux", "ls -la ~/Documents", "cat /proc/meminfo", "cat /sys/class/power_supply/BAT0/capacity", "upower -e", "upower -i /org/freedesktop/UPower/devices/battery_BAT0", "ip addr", "ip -br a", "ip link", "ip route show", "nmcli -t -f NAME,TYPE connection show", "nmcli device status", "lsblk", "sensors", "uname -a", "du -sh ~/Downloads", "ls ~/code", "systemctl --user status pipewire", "wpctl status", "hyprctl monitors", "pactl info", "head -n 5 /etc/os-release", "date", "acpi -b", "bluetoothctl devices", "hostnamectl"] {
            ok(c);
        }
        assert_eq!(ok("top"), ["top", "-b", "-n", "1"]);
        assert_eq!(ok("systemctl status bluetooth"), ["systemctl", "status", "bluetooth", "--no-pager"]);
        assert_eq!(ok("ls 'My Folder'"), ["ls", "My Folder"]);
    }

    #[test]
    fn nothing_that_deletes_or_changes_files_ever_runs() {
        // (the blocklist: whatever comes after, however it's hidden)
        for c in [
            "rm -rf ~", "rm -rf /", "/bin/rm file", "\"rm\" x", "sudo rm -rf /", "sudo ls", "doas cat /etc/shadow", "mv a b", "cp a b", "dd if=/dev/zero of=/dev/sda", "shred -u x", "truncate -s 0 x",
            "chmod 777 x", "chown me x", "ln -s a b", "mkdir x", "touch x", "tee x", "sed -i s/a/b/ x", "find ~ -delete", "find . -exec rm {} ;", "xargs rm", "env rm x", "nice rm x",
            "timeout 5 rm x", "bash -c 'rm x'", "sh -c ls", "python3 -c 'import os'", "perl -e unlink", "awk '{system(\"rm x\")}'", "git clean -fdx", "rsync --delete a b", "tar xf a.tar",
            "mkfs.ext4 /dev/sda1", "wipefs -a /dev/sda", "curl -o x https://a", "wget https://a", "pacman -Rns foo", "systemctl-run x", "kill 1", "pkill tessera", "crontab -r",
            "gsettings set a b c", "unlink x", "install x y", "zip -r a.zip .", "sort -o x x", "vim x", "ls; rm x", "ls && rm x", "df | rm", "hostname evil", "tree -o x", "file -C",
            "nmcli general hostname x", "nmcli connection show --show-secrets home", "nmcli -s con show home", "date --set=12:00", "sensors -s", "fastfetch --command-text x",
        ] {
            assert!(refused(c), "{c} must never run");
        }
        for c in ["rm -rf ~", "/usr/bin/rm x", "sudo df", "ls -la && rm -rf ~", "cat x | tee y", "find / -delete", "bash", "RM x"] {
            assert!(blocked(c), "{c} is a blocked writer");
        }
    }

    #[test]
    fn no_shell_tricks() {
        for c in ["ls > x", "ls >> ~/.bashrc", "cat < x", "ls $(rm x)", "ls `rm x`", "ls $HOME", "echo hi | cat", "ls *", "ls ~/{a,b}", "df -h\nrm x", "ls #", "cat 'unclosed"] {
            assert!(refused(c), "{c}");
        }
        assert!(refused(""));
        assert!(refused("   "));
        // (not on the list at all)
        assert!(refused("echo hi"));
        assert!(refused("journalctl"));
        assert!(refused("printenv"));
        // (by its own name only, never a program at a path)
        assert!(refused("/tmp/df -h"));
        assert!(refused("./ls"));
    }

    #[test]
    fn what_changes_things_is_refused_per_command() {
        for c in ["ip link set wlan0 down", "ip addr add 1.2.3.4 dev x", "ip route del default", "nmcli radio wifi off", "nmcli connection delete home", "nmcli device disconnect wlan0", "nmcli con up x",
            "systemctl stop sshd", "systemctl restart x", "systemctl enable x", "systemctl", "systemctl --user start x", "pactl set-sink-volume 0 10%", "wpctl set-volume @DEFAULT_SINK@ 1", "hyprctl dispatch exit",
            "hyprctl keyword x", "brightnessctl set 10%", "bluetoothctl power off", "bluetoothctl remove AA", "upower --monitor", "date -s 12:00", "tail -f /var/log/x", "tail -F x", "tail -fn 5 x",
            "timedatectl set-time 12:00", "powerprofilesctl set performance", "loginctl terminate-user me"] {
            assert!(refused(c), "{c}");
        }
    }

    #[test]
    fn secrets_are_never_read() {
        for c in ["cat ~/.ssh/id_ed25519", "ls ~/.ssh", "cat ~/.gnupg/pubring.kbx", "ls ~/.local/share/keyrings", "cat ~/.mozilla/firefox/x/logins.json", "ls ~/.zen", "cat ~/.config/google-chrome/Default/Cookies",
            "cat /etc/shadow", "cat /etc/sudoers", "cat /proc/1/environ", "cat /proc/self/environ", "cat /dev/zero", "cat ~/.bash_history", "cat ~/.zsh_history", "cat ~/project/.env", "cat ~/x/server.key",
            "head ~/.netrc", "cat ~/.git-credentials", "cat ~/Documents/../.ssh/id_rsa", "ls /root", "cat ~/.password-store/x.gpg", "cat ~/.local/share/fish/fish_history", "cat ~/.config/gh/hosts.yml",
            "cat /etc/NetworkManager/system-connections/home.nmconnection", "cat ~/code/.git/config", "cat ~/.aws/credentials"] {
            assert!(refused(c), "{c}");
        }
        assert!(secret("~/Documents/notes.txt").is_none());
        assert!(secret("/etc/os-release").is_none());
        assert!(secret("/proc/meminfo").is_none());
        assert!(secret("~/.ssh").is_some());
    }

    #[test]
    fn words_as_split() {
        assert_eq!(words("ls -la 'a b' \"c d\" e").unwrap(), ["ls", "-la", "a b", "c d", "e"]);
        assert_eq!(words("  df   -h ").unwrap(), ["df", "-h"]);
        assert_eq!(words("ls ''").unwrap(), ["ls", ""]);
        assert!(words("ls 'x").is_err());
    }

    #[test]
    fn it_runs_cut_and_timed() {
        // (a real read-only command: its output, after the command line)
        let out = run(&ok("uname -s")).unwrap();
        assert!(out.starts_with("$ uname -s\n"), "{out}");
        assert!(out.contains("Linux"));
        assert_eq!(cut(&"x".repeat(5000), 10), format!("{}\n… (cut)", "x".repeat(10)));
        // (a program that isn't there: said plainly)
        assert!(capture(&["tessera-no-such-program".into()]).is_err());
    }
}
