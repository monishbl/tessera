# Search extensions

Your own programs can add results to Search (Super+Space) and the Overview's
search. Put an executable file in `~/.config/tessera/spotlight.d/`. It can be
any language. Turn the feature off in Settings → Default Apps → Search →
Search extensions. If the folder holds no programs, nothing runs.

## When a program runs

- Only after 3 or more characters, and once typing pauses (about 350 ms).
- Never for Search's own modes: `?` (AI), `>` (commands), `:` (emoji),
  `/` (files) or `;` (the clipboard).
- All programs run at the same time. At most 8 run, taken in order of
  their names.
- Search reads the folder each time it opens, so a new program counts the
  next time you open Search.

## What a program gets

- The query is its only argument, `argv[1]`, exactly as typed (trimmed). It
  is never passed through a shell, so quotes and `;` are just text.
- No input. stdin is `/dev/null`, and stderr is thrown away.
- A minimal environment: `PATH=/usr/local/bin:/usr/bin:/bin`, `HOME` and
  `LANG`, and nothing else (no tokens, no `DISPLAY`/`WAYLAND_DISPLAY`). The
  program starts in your home folder.
- It runs in its own process group. After **800 ms** that whole group is
  killed. Only the full lines it printed before then count.

## What it prints

One JSON object per line:

```json
{"title": "Ticket 42", "subtitle": "Open in the tracker", "icon": "bug", "action": {"open": "https://example.org/t/42"}}
{"title": "Meeting notes", "action": {"open": "/home/you/Notes/meeting.md"}}
{"title": "SHA-256 of the query", "action": {"copy": "9f86d0…"}}
```

- `title`: required. Up to 200 characters, with control characters removed.
- `subtitle`: optional. Up to 300 characters. If it's missing, the
  program's file name is shown instead.
- `icon`: optional. Either an icon-theme name (`[A-Za-z0-9._+-]`) or an
  absolute path to a picture. If it's missing, a puzzle-piece glyph is shown.
- `action`: required, with exactly one of:
  - `{"open": "<target>"}`, where the target is an `http://` or `https://`
    address, or an absolute path (opened in its app; Space shows it in Quick
    Look). Search ignores any other scheme (`file:`, `javascript:`, …) and
    any path containing `..`.
  - `{"copy": "<text>"}`, which copies up to 16 KiB of text.

Search ignores lines that aren't valid. It reads at most 64 KiB of output
and shows **10 results in all**, counting every program together. The
results appear in their own "Extensions" section, after your apps and
actions and before "Ask AI" and the web row. They are never the top hit.

## Which programs are trusted

Search skips a program (silently) unless all of these hold:

- the folder `spotlight.d` belongs to you and no one else can write to it
  (no group or world write bit);
- the program is a regular file that belongs to you, can be run by you, and
  is not group- or world-writable;
- if it's a symlink, the link is yours and the file it points to passes the
  same checks;
- its name doesn't start with `.` or end with `~`.

## Example

```sh
#!/bin/sh
# ~/.config/tessera/spotlight.d/man-pages  (chmod 700)
man -k -- "$1" 2>/dev/null | head -5 | while IFS= read -r line; do
  name=${line%% *}
  printf '{"title":"%s","subtitle":"man page","action":{"copy":"man %s"}}\n' "$name" "$name"
done
```

(A real script should JSON-escape what it prints. `jq -nc --arg t "$x"
'{title:$t, action:{copy:$t}}'` does that.)

Code: `native/tessera-ui/core/src/search_ext.rs` (the rules above, running
the programs) and `surfaces/spotlight/src/providers.rs` (results as rows).
