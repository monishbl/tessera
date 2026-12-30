#!/usr/bin/env python3
"""quit-app.sh (Quit in the dock, the menu bar and Search): what it ends, and
what it leaves to you. Every process here is this test's own; hyprctl,
notify-send and busctl are pretend ones on a PATH of their own."""
import json
import os
import signal
import subprocess
import sys
import tempfile
import time
import unittest
from concurrent.futures import ThreadPoolExecutor

SCRIPT = os.path.join(os.path.dirname(os.path.dirname(os.path.abspath(__file__))), "shell", "assets", "scripts", "quit-app.sh")
STUBBORN = "import signal,time\nsignal.signal(signal.SIGTERM, signal.SIG_IGN)\nprint('up', flush=True)\ntime.sleep(60)"
POLITE = "import time\nprint('up', flush=True)\ntime.sleep(60)"


class Desk:
    """A pretend desktop: the windows hyprctl lists, the alert's button"""

    def __init__(self, press=""):
        self.dir = tempfile.TemporaryDirectory(prefix="quit-app-")
        self.apps = []
        d = self.dir.name
        os.mkdir(d + "/bin")
        os.mkdir(d + "/run")
        self.windows([])
        self.tool("hyprctl", f'[ -e "{d}/broken" ] && exit 1\n'
                  f'case "$*" in *activeworkspace*) echo "{{\\"id\\": 3}}"; exit;; eval*) echo "$2" >>"{d}/evals";; esac\n'
                  # (a window moved comes back; closed, one that minimizes itself goes again)
                  f'case "$*" in *window.move*) [ -e "{d}/stuck" ] || sed -i "s/special:minimized/3/" "{d}/clients";; '
                  f'*window.close*) [ -e "{d}/shy" ] && sed -i "s/\\"3\\"/\\"special:minimized\\"/" "{d}/clients";; esac\n'
                  f'cat "{d}/clients"')
        self.tool("notify-send", f'printf "%s\\n" "$@" >>"{d}/alerts"\necho 7\n' + (f"sleep 0.5\necho {press}" if press else "exec sleep 30"))
        self.tool("busctl", f'echo "$@" >>"{d}/bus"')

    def tool(self, name, body):
        p = os.path.join(self.dir.name, "bin", name)
        with open(p, "w") as f:
            f.write("#!/bin/sh\n" + body + "\n")
        os.chmod(p, 0o755)

    def windows(self, wins):
        p = self.dir.name + "/clients"
        with open(p + ".new", "w") as f:
            json.dump([{"address": a, "pid": pid, "class": c, "workspace": {"name": ws}} for a, pid, c, ws in wins], f)
        os.replace(p + ".new", p)

    def app(self, code=POLITE, line=False):
        p = subprocess.Popen([sys.executable, "-c", code], stdout=subprocess.PIPE, start_new_session=True)
        said = p.stdout.readline()
        if line:
            p.line = said
        self.apps.append(p)
        return p

    def quit(self, *args, wait=True):
        env = dict(os.environ, PATH=self.dir.name + "/bin:/usr/bin:/bin", XDG_RUNTIME_DIR=self.dir.name + "/run")
        p = subprocess.Popen(["bash", SCRIPT, *map(str, args)], env=env, stdout=subprocess.DEVNULL, start_new_session=True)
        self.apps.append(p)
        if wait:
            p.wait(timeout=25)
        return p

    def read(self, name):
        try:
            with open(os.path.join(self.dir.name, name)) as f:
                return f.read()
        except FileNotFoundError:
            return ""

    def marks(self):
        d = self.dir.name + "/run/tessera-quit"
        return os.listdir(d) if os.path.isdir(d) else []

    def __enter__(self):
        return self

    def __exit__(self, *_):
        for p in self.apps:
            try:
                os.killpg(p.pid, signal.SIGKILL)
            except ProcessLookupError:
                pass
            p.wait()
            if p.stdout:
                p.stdout.close()
        self.dir.cleanup()


def until(what, secs=12):
    end = time.monotonic() + secs
    while time.monotonic() < end:
        if what():
            return True
        time.sleep(0.05)
    return False


class QuitApp(unittest.TestCase):
    def test_one_that_ends_by_itself_is_left(self):
        with Desk() as d:
            a = d.app("import time\nprint('up', flush=True)\ntime.sleep(1)")
            d.quit("--name", "App", a.pid)
            self.assertEqual(a.wait(1), 0)
            self.assertEqual(d.read("alerts"), "")

    def test_nothing_in_sight_ends_even_a_stubborn_one(self):
        with Desk() as d:
            a = d.app(STUBBORN)
            d.quit("--name", "App", a.pid)
            self.assertEqual(a.wait(1), -signal.SIGKILL)

    def test_a_window_up_is_never_ended_without_you(self):
        for args in ([], ["--name", "App"]):
            with Desk() as d:
                a = d.app()
                d.windows([("0x1", a.pid, "editor", "1")])
                p = d.quit(*args, a.pid, wait=False)
                if args:  # (a busy computer takes longer to ask)
                    self.assertTrue(until(lambda: d.read("alerts") and d.marks()))
                    time.sleep(1)
                else:
                    p.wait(timeout=12)
                self.assertIsNone(a.poll())
                # (as the QML shell calls it: no alert, and it's done)
                self.assertEqual(p.poll() is None, bool(args))
                self.assertEqual("App is still open" in d.read("alerts"), bool(args))
                self.assertEqual(d.marks(), [str(a.pid)] if args else [])

    def test_the_alerts_button_ends_it(self):
        with Desk(press="force") as d:
            a = d.app(STUBBORN)
            d.windows([("0x1", a.pid, "editor", "1")])
            d.quit("--name", "App", a.pid)
            self.assertEqual(a.wait(1), -signal.SIGKILL)
            self.assertEqual(d.marks(), [])

    def test_force_quit_in_a_menu_ends_it_and_the_alert(self):
        with Desk() as d:
            a = d.app()
            d.windows([("0x1", a.pid, "editor", "1")])
            first = d.quit("--name", "App", a.pid, wait=False)
            self.assertTrue(until(d.marks))
            self.assertTrue(until(lambda: "force=Force quit" in d.read("alerts")))
            d.quit("--force", "--name", "App", a.pid)
            self.assertEqual(a.wait(1), -signal.SIGTERM)
            first.wait(5)
            self.assertIn("CloseNotification u 7", d.read("bus"))
            self.assertEqual(d.marks(), [])

    def test_a_window_the_app_put_away_itself_asks_nothing(self):
        # (Webex minimizes itself on close; any app may)
        with Desk() as d:
            a = d.app()
            d.windows([("0x1", a.pid, "chat", "special:minimized")])
            d.quit("--name", "Chat", "--was", "0x9,0x1", a.pid)
            self.assertEqual(a.wait(1), -signal.SIGTERM)

    def test_one_you_had_minimized_comes_back_to_ask(self):
        for stuck in (False, True):
            with Desk() as d:
                if stuck:  # (it can't be brought back: left all the same)
                    open(d.dir.name + "/stuck", "w").close()
                a = d.app()
                d.windows([("0x1", a.pid, "editor", "special:minimized")])
                d.quit("--name", "Editor", "--was", "", a.pid, wait=False)
                self.assertTrue(until(d.marks))
                self.assertIsNone(a.poll())
                self.assertIn('workspace = 3, follow = true, window = "address:0x1"', d.read("evals"))
                self.assertEqual("special:minimized" in d.read("clients"), stuck)

    def test_a_question_among_minimized_windows_comes_back_too(self):
        with Desk() as d:
            a = d.app()
            d.windows([("0x1", a.pid, "editor", "special:minimized"), ("0x2", a.pid, "editor", "special:minimized")])
            d.quit("--name", "Editor", "--was", "", a.pid, wait=False)
            self.assertTrue(until(d.marks))
            self.assertIsNone(a.poll())
            ev = d.read("evals")
            for w in ("0x1", "0x2"):
                self.assertIn(f'follow = true, window = "address:{w}"', ev)
            # (closing the question would answer it)
            self.assertEqual(ev.count("window.close"), 1)
            self.assertIn('window.close({ window = "address:0x1"', ev)

    def test_one_that_minimized_itself_before_is_ended(self):
        with Desk() as d:
            open(d.dir.name + "/shy", "w").close()
            a = d.app()
            d.windows([("0x1", a.pid, "chat", "special:minimized")])
            d.quit("--name", "Chat", "--was", "", a.pid)
            self.assertEqual(a.wait(1), -signal.SIGTERM)
            self.assertEqual(d.read("alerts"), "")

    def test_answered_and_hidden_it_ends(self):
        with Desk() as d:
            a = d.app()
            d.windows([("0x1", a.pid, "editor", "1")])
            p = d.quit("--name", "App", a.pid, wait=False)
            self.assertTrue(until(d.marks))
            d.windows([])
            p.wait(15)
            self.assertEqual(a.wait(1), -signal.SIGTERM)

    def test_when_it_cant_tell_it_ends_nothing(self):
        with Desk() as d:
            open(d.dir.name + "/broken", "w").close()
            a = d.app()
            d.quit(a.pid)
            self.assertIsNone(a.poll())

    def test_a_sessions_own_processes_are_never_ended(self):
        # (a process named as the shell is; even forced)
        with Desk() as d:
            a = d.app("import time\nopen('/proc/self/comm','w').write('tessera-ui')\nprint('up', flush=True)\ntime.sleep(60)")
            d.quit("--force", a.pid)
            d.quit("--name", "Shell", a.pid)
            self.assertIsNone(a.poll())

    def test_another_apps_process_is_kept(self):
        # (a browser a link opened, still under the app that opened it)
        with Desk() as d:
            # (with a helper of its own: a browser's, an editor's)
            other = "import subprocess,time\\nh=subprocess.Popen(['sleep','60'])\\nprint(h.pid, flush=True)\\ntime.sleep(60)"
            a = d.app(f"import subprocess,sys,time\nc=subprocess.Popen([sys.executable,'-c',\"{other}\"],stdout=subprocess.PIPE)\nprint(c.pid, int(c.stdout.readline()), flush=True)\ntime.sleep(60)", line=True)
            child, helper = map(int, a.line.split())
            d.quit("--name", "App", "--keep", f"5,{child}", a.pid)
            self.assertEqual(a.wait(1), -signal.SIGTERM)
            os.kill(child, 0)
            os.kill(helper, 0)

    def test_odd_arguments_end_nothing(self):
        with Desk() as d:
            a = d.app()
            self.assertEqual(d.quit("--what", a.pid).returncode, 2)
            d.quit("--name", "App", "1", "x", "-5")
            self.assertIsNone(a.poll())


if __name__ == "__main__":
    # (each waits seconds, on its own processes: side by side)
    names = unittest.TestLoader().getTestCaseNames(QuitApp)

    def one(n):
        r = unittest.TestResult()
        QuitApp(n).run(r)
        return n, r

    bad = 0
    with ThreadPoolExecutor(6) as pool:
        for n, r in pool.map(one, names):
            for _, why in r.failures + r.errors:
                bad += 1
                print("FAIL", n, "\n" + why)
    print(f"Ran {len(names)} tests: " + ("OK" if not bad else f"{bad} failed"))
    sys.exit(1 if bad else 0)
