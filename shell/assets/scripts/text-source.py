#!/usr/bin/env python3
"""Is the selected text in an editable field? (the text actions' Replace)

    text-source.py <pid>     prints editable | readonly | unknown

Asks the app's accessibility tree (AT-SPI) for its focused object: editable
when that is an editable text field (not a terminal) holding a selection;
readonly when it's something else; unknown when the app has no tree, nothing
is focused, or the answer takes too long. The popover offers Replace only on
"editable" (Copy otherwise), so a doubt never types into the wrong place.
"""
import sys
import time

# (a large page's tree is walked only so far, and only so long)
MOST_NODES = 4000
MOST_SECONDS = 0.8


def verdict(states, role, selections):
    """editable | readonly | unknown for the focused object: its state names
    (lower case: "focused", "editable"), its role name and how many
    selections its text has (None: it has no text to ask)"""
    if "focused" not in states:
        return "unknown"
    # (a terminal says it's editable, but its selection is the output above
    # the prompt: typing would go to the shell)
    if role in ("terminal",):
        return "readonly"
    if "editable" not in states:
        return "readonly"
    if selections == 0:
        # (focus is in a field, but the selection is somewhere else)
        return "unknown"
    return "editable"


def _states(acc, Atspi):
    ss = acc.get_state_set()
    out = set()
    for name in ("FOCUSED", "EDITABLE", "SHOWING"):
        if ss.contains(getattr(Atspi.StateType, name)):
            out.add(name.lower())
    return out


def _selections(acc):
    try:
        t = acc.get_text_iface()
    except Exception:
        t = None
    if t is None:
        return None
    try:
        return t.get_n_selections()
    except Exception:
        return None


def _focused(app, Atspi, deadline):
    """The app's focused object, walking the showing part of its tree"""
    todo = [app]
    seen = 0
    while todo and seen < MOST_NODES and time.monotonic() < deadline:
        acc = todo.pop()
        seen += 1
        try:
            st = _states(acc, Atspi)
            if "focused" in st:
                return acc, st
            if acc is not app and "showing" not in st:
                continue
            n = acc.get_child_count()
            for i in range(min(n, 500) - 1, -1, -1):
                c = acc.get_child_at_index(i)
                if c is not None:
                    todo.append(c)
        except Exception:
            continue
    return None, set()


def probe(pid):
    try:
        import gi
        gi.require_version("Atspi", "2.0")
        from gi.repository import Atspi
    except Exception:
        return "unknown"
    deadline = time.monotonic() + MOST_SECONDS
    try:
        desktop = Atspi.get_desktop(0)
        for i in range(desktop.get_child_count()):
            app = desktop.get_child_at_index(i)
            if app is None:
                continue
            try:
                if app.get_process_id() != pid:
                    continue
            except Exception:
                continue
            acc, st = _focused(app, Atspi, deadline)
            if acc is None:
                return "unknown"
            try:
                role = acc.get_role_name().lower()
            except Exception:
                role = ""
            return verdict(st, role, _selections(acc))
    except Exception:
        return "unknown"
    return "unknown"


def main(argv):
    try:
        pid = int(argv[1])
    except (IndexError, ValueError):
        print("unknown")
        return 0
    print(probe(pid) if pid > 0 else "unknown")
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv))
