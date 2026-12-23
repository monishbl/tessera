# What's pending

Updated 23 December 2026.

Where things stand: the Rust shell (`native/tessera-ui`) is the shell. The QML
shell in `shell/` is frozen as the basic fallback (it starts only when the Rust
shell fails twice, with a notice and Try again) and gets compatibility fixes
only. The site (tessera.monishbl.in) serves `/get`. What only the Rust shell
has, and each change's status, is kept in
[native/tessera-ui/RUST-ONLY.md](native/tessera-ui/RUST-ONLY.md); this file
lists only what waits on something else.

## Not yet tried on real hardware

The rows in RUST-ONLY.md whose status says "laptop check pending", "phone
tests pending" or "needs a real session". At the time of writing:

- Popovers closing on a press on another screen (two screens).
- Quick Share with a real phone: the share sheet path, receiving over
  Bluetooth with the faster link, the laptop on 2.4 GHz while receiving.
- The real polkit prompt and the Bluetooth alerts in a standalone session.
- The Tessera boot splashes (Breathe, Orbit, Frost, Bloom) at a real boot.
- The 3-finger long press for circle to search, and "Search the web"
  (Google Lens) through to the browser.

- Phone Continuity with a real phone and the new mirad: notifications, calls
  and their buttons, copied text, unlocking over the cable.
- Docking and undocking with "Restore layouts when displays change".
- The energy history and battery chart on a computer with a battery.
- The snapshot list against a real Snapper.

## Waits on something outside the code

- **Releases**: GitHub has none, so every update is built on the computer
  that takes it (10 to 20 minutes, in the background). Downloads come back
  once a release is signed and published (docs/releases.md); nothing in the
  installs has to change for that.
- **The GitLab mirror** (tools/sources.txt) isn't there: the project page
  says 404. Updates work without it; it only matters when GitHub is down.
- **Dependencies held back**: zune-jpeg at 0.5.15 (a newer one shifts the
  accent colour of some photos away from matugen's); smithay-client-toolkit
  at 0.20 (0.21 dispatches every Wayland object in one way, which the
  shell's own protocols can't share without a rewrite); zbus at 5 (accesskit
  still needs 5: 6 beside it would be both).

## Offered, waiting for a yes

- **Hide GRUB's menu**: it shows for 5 s every boot; hidden, it would show
  only while you hold Esc or Shift (it's also how you reach snapshots).

## Later

- **Website media**: check the hero film and screenshots for the old product
  names ("App Store", "Spotlight", "Control Center") and re-render any that
  still show them.
