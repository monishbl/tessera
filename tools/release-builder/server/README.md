# Build-server helpers (saved from server1, 16 Dec 2026)

Installed in `~/bin` on the old build server, next to `tessera-release` and
`tessera-pretest` (which live one folder up).

- `tbuild <cargo args…>`: a cargo run in its own systemd scope: lowest CPU and
  IO weight, MemoryHigh 9G / MemoryMax 12G.
- `tgovernor`: watches memory every 2 s and pauses (freezes) the newest build
  scope when memory runs short, resuming it when there's room again.
