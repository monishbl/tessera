"""Clipboard image previews (clipboard-previews.py): decoded once, never
published half-written."""
import contextlib
import importlib.util
import io
import os
from pathlib import Path
import subprocess
import tempfile
import unittest
from unittest.mock import patch

SCRIPTS = Path(__file__).resolve().parents[1] / 'shell/assets/scripts'


def load(name):
    spec = importlib.util.spec_from_file_location(name, SCRIPTS / (name + '.py'))
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


clipboard = load('clipboard-previews')


class ClipboardTests(unittest.TestCase):
    def test_cached_images_do_not_decode_again(self):
        with tempfile.TemporaryDirectory() as tmp:
            image = Path(tmp) / '1.png'
            image.write_bytes(b'image')
            with patch.object(clipboard.subprocess, 'run') as run, contextlib.redirect_stdout(io.StringIO()) as output:
                clipboard.previews('db', tmp, [('1', str(image))])
                clipboard.previews('db', tmp, [('1', str(image))])
                run.assert_not_called()
            self.assertEqual(output.getvalue().splitlines(), [str(image), str(image)])

    def test_failed_decode_does_not_publish_partial_file(self):
        with tempfile.TemporaryDirectory() as tmp:
            image = Path(tmp) / '2.png'
            def decode(*args, **kwargs):
                kwargs['stdout'].write(b'partial')
                return type('Result', (), {'returncode': 1})()
            with patch.object(clipboard.subprocess, 'run', side_effect=decode), contextlib.redirect_stdout(io.StringIO()) as output:
                clipboard.previews('db', tmp, [('2', str(image))])
            self.assertFalse(image.exists())
            self.assertEqual(output.getvalue(), '')
            self.assertEqual(list(Path(tmp).iterdir()), [])

    def test_decodes_beyond_old_48_image_limit(self):
        with tempfile.TemporaryDirectory() as tmp:
            def decode(*args, **kwargs):
                kwargs['stdout'].write(b'image')
                return type('Result', (), {'returncode': 0})()
            pairs = [(str(i), str(Path(tmp) / (str(i) + '.png'))) for i in range(60)]
            with patch.object(clipboard.subprocess, 'run', side_effect=decode), contextlib.redirect_stdout(io.StringIO()) as output:
                clipboard.previews('db', tmp, pairs)
            self.assertEqual(len(output.getvalue().splitlines()), 60)


class RecorderTests(unittest.TestCase):
    """clipboard-watch.sh: the recorder is started again when it ends, one
    per session, and it gives up once the session is gone (24 Dec)"""
    def run_with(self, body, **env):
        with tempfile.TemporaryDirectory() as tmp:
            bins, run = Path(tmp) / 'bin', Path(tmp) / 'run'
            bins.mkdir()
            (run / 'hypr/sig').mkdir(parents=True)
            for name, text in {'wl-paste': body, 'cliphist': 'true'}.items():
                (bins / name).write_text('#!/bin/bash\n' + text + '\n')
                (bins / name).chmod(0o755)
            log = Path(tmp) / 'log'
            e = {'PATH': f'{bins}:/usr/bin:/bin', 'XDG_RUNTIME_DIR': str(run), 'HYPRLAND_INSTANCE_SIGNATURE': 'sig',
                 'LOG': str(log), 'TESSERA_CLIPBOARD_PAUSE': '0', **env}
            r = subprocess.run(['bash', str(SCRIPTS / 'clipboard-watch.sh')], env=e, capture_output=True, text=True, timeout=30)
            return r, log.read_text().splitlines() if log.exists() else []

    def test_started_again_and_given_up_when_it_only_fails(self):
        r, log = self.run_with('echo "$*" >>"$LOG"')
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertEqual(log, ['--watch cliphist store'] * 10)

    def test_one_per_session(self):
        # (each recorder tries to start another: refused while this one holds the lock)
        r, log = self.run_with(f'echo x >>"$LOG"; [ -n "$IN" ] || IN=1 bash "{SCRIPTS}/clipboard-watch.sh"')
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertEqual(len(log), 10)


if __name__ == '__main__':
    unittest.main()
