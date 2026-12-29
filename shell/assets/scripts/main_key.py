#!/usr/bin/env python3
"""The main key's name, for the words that say which keys to press.

Settings → Keyboard → Main key (keyboard.mainKey, keyboard.swapAltSuper), by
the rules of hypr/tessera/main-key.lua. Run on its own it prints the keys that
start the shell again.
"""
import json
import os


def name(cfg):
    """What's marked on the main key: Super, Alt or Caps Lock."""
    k = cfg.get("keyboard") if isinstance(cfg, dict) else None
    k = k if isinstance(k, dict) else {}
    main, swap = k.get("mainKey"), k.get("swapAltSuper") is True
    if main == "caps":
        return "Caps Lock"
    return "Alt" if (main == "alt") != swap else "Super"


def settings():
    base = os.environ.get("XDG_CONFIG_HOME") or os.path.join(os.path.expanduser("~"), ".config")
    try:
        with open(os.path.join(base, "tessera", "config.json"), encoding="utf-8") as f:
            return json.load(f)
    except (OSError, ValueError):
        return {}


def restart_keys(cfg=None):
    return name(settings() if cfg is None else cfg) + "+Ctrl+Escape"


if __name__ == "__main__":
    print(restart_keys())
