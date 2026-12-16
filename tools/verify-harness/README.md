# Screenshot sandbox harness (saved from server1, 16 Dec 2026)

The scripts that drove `tools/visual-compare.sh` on the old build server
(`~/tessera-verify/cmp`): two checkouts side by side (`old`, `new`), each built
into its own `stage/`, then captured in nested Hyprland sandboxes.

- `build.sh`: builds the glass plugin and `tessera-ui` for `old` then `new`.
- `one.sh <old|new> <glob> [outdir]`: captures the scenes matching the glob
  (`tools/visual-scenes.txt`) on that side, Intel render node.
- `one-nv.sh`: the same on the NVIDIA render node.
- `capture.sh`, `build-fix.sh`: older one-off variants, kept for reference.

Paths inside are the old server's (`~/tessera-verify/cmp`); adjust them on new
hardware. `P` (vptr) and `K` (vkbd) in scenes come from `sandbox/tools/build.sh`.
