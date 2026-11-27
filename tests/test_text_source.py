"""text-source.py: whether the selected text sits in an editable field (the
text actions offer Replace only then; Copy otherwise)."""
import importlib.util
import io
import unittest
from contextlib import redirect_stdout
from pathlib import Path

SCRIPT = Path(__file__).resolve().parent.parent / "shell/assets/scripts/text-source.py"
spec = importlib.util.spec_from_file_location("text_source", SCRIPT)
ts = importlib.util.module_from_spec(spec)
spec.loader.exec_module(ts)


class Verdict(unittest.TestCase):
    def test_an_editable_field_with_a_selection(self):
        self.assertEqual(ts.verdict({"focused", "editable", "showing"}, "entry", 1), "editable")
        # (no text interface to ask: still a focused editable field)
        self.assertEqual(ts.verdict({"focused", "editable"}, "text", None), "editable")

    def test_a_field_without_the_selection_is_a_doubt(self):
        self.assertEqual(ts.verdict({"focused", "editable"}, "entry", 0), "unknown")

    def test_read_only_things(self):
        self.assertEqual(ts.verdict({"focused"}, "document web", 1), "readonly")
        self.assertEqual(ts.verdict({"focused", "editable"}, "terminal", 1), "readonly")

    def test_nothing_focused_is_unknown(self):
        self.assertEqual(ts.verdict(set(), "entry", 1), "unknown")
        self.assertEqual(ts.verdict({"editable"}, "entry", 1), "unknown")

    def test_a_bad_pid_says_unknown(self):
        for argv in (["x"], ["x", "nope"], ["x", "0"]):
            out = io.StringIO()
            with redirect_stdout(out):
                self.assertEqual(ts.main(argv), 0)
            self.assertEqual(out.getvalue().strip(), "unknown")


if __name__ == "__main__":
    unittest.main()
