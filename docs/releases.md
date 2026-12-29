# Ready-made tessera-ui: releases, signing, channels

Tessera's Rust programs, **tessera-ui** (the interface in Rust) and
**tessera-events** (the system watcher), don't have to be compiled on your
computer. The release builder (below) builds them on `<builder>` for every new
`native/` on `main`, `beta` and every `v*` tag; the user's laptop signs them
and publishes them as GitHub releases; and the installer and Software Update
download the build for the exact version they install. You can still build
them yourself.

## How it works

One entry point does it all: `tools/native-install.py`. `tools/build-native.sh`
(the installer, `tessera rebuild`) and Software Update (`tools/tessera-update.py`)
both go through it.

1. **Which build.** Builds are named by the git tree of `native/` at that
   commit (`git rev-parse HEAD:native`), not by the commit itself. That is
   exactly the Rust sources, so a commit that changes only QML uses the build
   made for the commit before it. The signed manifest also records the commit
   it was built from; when your checkout knows that commit, its `native/` tree
   must be the same.
2. **Which processor.** `/proc/cpuinfo` decides: **x86-64-v3** when every core
   has avx, avx2, bmi1, bmi2, fma, movbe, f16c, lzcnt (shown as `abm`) and
   xsave (Intel Haswell and AMD Excavator onwards), otherwise **generic**
   (any x86-64). Other architectures have no ready-made build.
3. **Where.** A `v*` tag pointing at the commit has its own release; then
   the rolling prereleases, your channel's first: `tessera-ui-latest` (main,
   Stable) and `tessera-ui-beta` (beta, Beta). A build is found by its tree in
   either, so a version promoted from beta to main uses the build beta already
   has. Downloads use curl (https only, timeouts, three retries, a size limit).
4. **Checks**, all of them before anything is installed:
   - the manifest's minisign signature, against `tools/tessera-ui.pub` in
     your checkout (with python-cryptography, which Tessera already installs,
     or the `minisign` program);
   - the signed comment names this tree, and so does the manifest;
   - the archive's size and sha256 match the manifest, and so does each
     program's sha256;
   - each program answers `--version` with the manifest's version. It runs
     without any display (`WAYLAND_DISPLAY`, `WAYLAND_SOCKET` and `DISPLAY`
     unset); nothing else is ever run.
5. **Swap.** Each program is written next to the old one and renamed over it.
   The old one becomes `tessera-ui.prev` (and `tessera-events.prev`), and
   `tessera-ui.json` says where each came from (ready-made or built here, the
   variant, tree and commit). A running tessera-ui keeps its own copy until the
   shell restarts it. One install runs at a time (a lock in the folder).
6. **On any failure** (no build for this version yet, no network, a bad
   signature or checksum) the installed programs stay exactly as they were,
   and it says why. In `auto` it then builds here instead. If that fails too,
   the old build stays, and with no tessera-ui at all the shell draws
   everything in QML.

Everything lives in `$XDG_DATA_HOME/tessera/bin` (usually
`~/.local/share/tessera/bin`).

### Modes

`rust.uiSource` in `~/.config/tessera/config.json`:

| Mode | What it does |
|---|---|
| `auto` (default) | The signed ready-made build for this version and processor. Built here when there isn't one: a checkout with your own edits in `native/`, a version not built yet, no network, or no release key yet. |
| `build` | Always built here (the `local` profile, with the build cache), for this processor's level: x86-64-v3 or generic, as its ready-made build. |
| `buildTuned` | Built here for this processor only (`RUSTFLAGS=-C target-cpu=native`, in its own target folder). |

The installer asks nothing about this by default. Advanced is collapsed:
press **a** on the review page of the interactive installer (anything that
can't work here, such as no cargo or less than about 4 GB of free memory or
disk, is greyed out with the reason). With the classic prompts, or
unattended, pass `./install.sh --ui-source=build` or `--ui-source=buildTuned`.
The plan shows which one applies.

By hand:

```sh
tools/build-native.sh              # as rust.uiSource says
tools/build-native.sh --build      # build here, generic
tools/build-native.sh --tuned      # build here, for this processor
tools/native-install.py status     # what's installed, and from where
tools/native-install.py plan --online   # what an install would do now
tools/native-install.py restore    # swap the .prev build back (and again to undo that)
```

### Updates and going back

Software Update's check asks the helper what the new version would get, and
the "Updates are ready" line says so, for example
`Tessera 1a2b3c4d → 5e6f7a8b · tessera-ui: ready-made (v3)`, or
`tessera-ui: built here, tuned`. When updating, the new build is installed
right after the new code is in, inside the part of the update that rolls back
on failure. If the update rolls back, the code goes back and
`native-install.py install --only-prev` swaps the previous build back from
`.prev`, with no download or build. Any time the checkout returns to the
version of the `.prev` build, an install swaps it back instead of downloading.

## Background updates

Since 19 Nov (the Rust shell; the QML shell keeps its older one-button way)
Software Update has two parts, each with its own Update, and neither stops
the shell while it works:

- **Tessera**: `tools/tessera-update.py stage`, started on its own (setsid),
  gets the new version ready beside the installed one while you keep working.
  It takes the repo lock, checks again, then:
  1. tessera-ui and tessera-events for the new commit go into
     `$XDG_DATA_HOME/tessera/bin/.staged/` (`native-install.py stage`): only
     the programs whose own sources change (see *Skipped when unchanged*), by a
     signed patch when there is one, else the whole archive, else built here
     (from the staging checkout, with the build cache);
  2. any part whose sources change (the glass plugin, the shaders, the native
     helpers) is built from the **staging checkout**, a sparse git worktree of
     the new commit at `$XDG_CACHE_HOME/tessera/stage-src` (kept between
     updates, so only what changed rebuilds), into
     `$XDG_STATE_HOME/tessera/update-staged/<part>/`;
  3. `update-staged/staged.json` records the commit, your conflict choices
     and what's ready. **The checkout itself is never touched**: the running
     shell keeps reading its assets from it.

  Progress is `$XDG_STATE_HOME/tessera/update-job/status.json` (state running
  | ready | done | error | cancelled; phase prepare | download | build | parts;
  percent, bytes, how: patch | full | build). Settings and the island show it
  ("Downloading a patch · 8.0 MB", "Building Tessera" with the build's own
  percent); Cancel stops the job's whole process group and leaves nothing
  staged.

  Ready: a notification "Tessera is ready to restart" with **Restart shell
  now**; Settings shows the same. Otherwise the restart happens the moment the
  screen next locks (the compositor confirms the lock: `lockSecure`; no
  update screen then, and the new shell takes the lock back:
  `allow_session_lock_restore`, the locked mark) or at the next login
  (`launch-shell.sh`, before any shell starts). The restart is
  `update-run.sh … finish [locked]`: it checks what's staged is still for this
  checkout (else the shell isn't touched), holds the shell lock (the
  watchdogs don't count it), stops the shell, runs `tessera-update.py finish`
  (the same `apply` as ever, pinned to exactly the staged commit, with
  `native-install.py install --staged` and the staged parts copied in: renames
  and copies, a few seconds), and starts the new shell behind the update
  screen (2 s at least, not 5). Conflicts that appeared since staging (a
  setting changed) settle the way that changes nothing of yours; a file you
  changed since stops it with nothing changed. Windows stay open.

- **System packages**: `sysupdate.py` as before (snapshot, pacman, the AUR),
  in the background with its progress; no full-screen screen. A kernel, its
  firmware or microcode, a graphics driver (mesa, NVIDIA, Vulkan, X drivers),
  systemd, glibc or D-Bus ends with "Restart the computer to finish"
  (`sysupdate.needs_restart`), never interrupting. A new Hyprland: its glass
  plugin is rebuilt in the background afterwards (`tools/build-plugin.sh`,
  into `$XDG_DATA_HOME/tessera`, beside the loaded one) and Hyprland loads it
  at the next login.

One part at a time: each Update waits while the other runs, and says so.

### Never a half state

`apply` writes a journal (`$XDG_STATE_HOME/tessera/update-journal.json`)
before it changes anything and after each step (settings backed up, your
edits stashed, the new version taken, settings changed, programs in). An
update cut off anywhere (power off, reboot, logout, a crash, a kill) is put
back at the next start: `launch-shell.sh` runs `tessera-update.py finish
--if-ready`, which first runs `recover()`: the old version, your edits, the
files set aside, your settings and the old programs (`install --only-prev`),
exactly as before, with a note for Software Update. A staged update stays
staged (it isn't the one that broke). The background job cut off (its status
says running, its process is gone) is **resumed** in the background when the
shell starts, from what it was asked (`update-job/request.json`): downloads
carry on where they stopped (see below), builds come from the cache. On 19
Nov a reboot during the old flow's local build left the checkout at the new
version and tessera-ui at the old one, unnoticed; both cases are tests now
(`tests/test_background_update.py`, one per point it can be cut off at).

### A new shell that doesn't start

After a restart into an update, `fresh-update.json` marks the new build; the
Rust shell removes it once it has been up a minute. If it doesn't stay up
(launch-shell.sh's count of starts reaches two) while the mark is there,
`native-install.py rollback` brings back the build before it (`.prev`, no
download), marks the new native/ tree bad (`bad-builds.json`: that version
isn't offered again, a newer one is), and the shell says "The new version
didn't start. Back on …". Only if that build fails too does the QML fallback
take over, as before.

### Downloads

Archives and patches are downloaded through `bin/.downloads/` with `curl
--continue-at -` and retries on any error: one cut off carries on next time.
Each is checked against its signed size and sha256 (and a patch's own
signature) before it's used; a bad one is thrown away whole. GitHub, then its
GitLab mirror, as ever.

### Patches

Each set `<builder>` builds also carries zstd `--patch-from` patches (`-19
--long=28`) from the last three published builds of the same release to this
one, per variant and program: `tessera-ui-<tree>-<variant>.<program>.from-<12
hex of the old tree>.zst`. A program that didn't change gets none. The signed
manifest lists each under its variant: `"patches": {<old tree>: {<program>:
{file, size, sha256, from_sha256}}}`. The laptop checks each against the
manifest and signs it like the archives; rolling releases prune a build's
patches with it (same name prefix). `native-install.py` uses a patch when the
installed program's sha256 is its `from_sha256`, verifies the patch's
signature (its signed comment names the file and the tree) and checksum,
applies it, and checks the rebuilt program's sha256 against the manifest;
anything off and it downloads the whole archive instead. Measured on 19 Nov
(two consecutive beta builds, x86-64-v3): a tessera-ui patch is 8.0 MB
against a 29.9 MB archive (41 s to make on `<builder>`, under a second to apply);
an unchanged tessera-events needs nothing.

### Skipped when unchanged

Each program and part has its own source key, compared with what the
installed one was built from:

| Part | Key |
| --- | --- |
| tessera-ui | git tree of `native/tessera-ui` + the files outside it it compiles in (`UI_EXTRA`: Config.qml, phosphor.js, …; a test keeps the list honest) |
| tessera-events | git tree of `native/tessera-events` |
| glass plugin | git tree of `hypr/plugin/tessera-glass` + Hyprland's headers version |
| shaders | the blobs of every `*.frag`/`*.vert` under shell/ and material/ |
| native helpers | git tree of `shell/native` + Qt's version |

Programs record theirs in `<name>.json` ("part"); parts in
`$XDG_STATE_HOME/tessera/parts.json`. A program kept as it is is recorded for
the new tree, its `.prev` made the same program, so going back leaves it be.
A part that can't be built here (no Hyprland headers, no qsb, no cmake) is
left alone instead of failing every update. Releases are still found by the
whole `native/` tree.

### The build cache

Built here, cargo works in `$XDG_CACHE_HOME/tessera/cargo/<x86-64-v3 |
generic | tuned>` (outside the checkout: it survives the checkout moving and
the staging checkout), with the `local` profile (thin LTO, 16 codegen units),
the same flags every time (RUSTFLAGS only the variant's target-cpu; other
flag and target variables dropped) and for the machine's own variant (a v3
machine builds v3, like its ready-made build). The cache is wiped when the
Rust toolchain changes and pruned to about 4.5 GB after each build: units the
last build didn't use first (build-progress.py records every unit cargo
named), then the other variants' folders. Settings → Software Update → Build
cache shows its size with Delete build cache.

Why 19 Nov's local update compiled every crate (about 1000): the laptop had
never built locally before (its programs came ready-made or from `<builder>`), so
`native/tessera-ui/target` was created that morning; and rust had gone from
1.99.1 to 1.100.0 the evening before, which makes any older cache stale; and
the release profile (fat LTO, one codegen unit) made the link alone take most
of an hour in Power Saver. Each is handled above: the cache outside the
checkout, a toolchain change wiping it at once instead of half-reusing it,
and the `local` profile.

## Bundles: the whole of a version, ready-made

A normal install no longer compiles anything when it updates. Each version
(every commit of `main`, `beta` and each tag) is built on the release
builder into one **bundle** per processor variant, signed on the laptop,
downloaded whole, checked and swapped in with one rename
(`tools/tessera-bundle.py`; the plan: `docs/UPDATE-PLAN.md`).

### What a bundle is

| File (in the channel's rolling release, or a tag's) | What it holds |
|---|---|
| `tessera-<commit>-x86-64-v3.bundle.tar.zst`, `…-generic.bundle.tar.zst` | the commit's files (less `native/`, `site/`, `tests/`), its built shaders (`.qsb`) and native helpers (`shell/native/build`), `bin/tessera-ui` and `bin/tessera-events` (that variant), and `plugin/tessera-glass.so` built against the Hyprland the lock holds |
| `tessera-<commit>.bundle.json` (+ `.minisig`) | the manifest: commit, channel, release, date; for each variant the archive's size and sha256 and **every file's** sha256, size and mode (and its links); the **package lock**; the settings files Software Update compares (Config.qml, Theme.qml, keymap.json, the Rust defaults, the renames) and the changelog's newest entries |
| `tessera-latest.bundle.json` (+ `.minisig`) | a rolling release only: the newest bundle's manifest, signed on its own: the channel's **pointer** |

Signatures are minisign, by the same key as the programs
(`tools/tessera-ui.pub`), the trusted comment `<file> commit=<commit>
channel=<channel>`. An install checks, before anything is unpacked: the
signature and its comment (this file, this commit), the manifest's format,
the archive's size and sha256; then unpacks exactly the files and links the
manifest lists (nothing else, no path with `..` or `.git`, no link that
leads out of the bundle, links made last), each file's sha256 as it's
written. Any of it failing and nothing is installed.

### Where it goes

```
~/.local/share/tessera/
  versions/<id>/            one version, unpacked (<id>: the commit's first 12; "-local" when built here)
  current  -> versions/<id> the one in use: swapped by renaming a new link over it
  previous -> versions/<id> the one before, kept for undo
  bin/tessera-ui -> ../current/bin/tessera-ui     (and tessera-events, and their .json records)
  tessera-glass.so -> current/plugin/tessera-glass.so   (where hypr/tessera/glass.lua loads it)
  source                    …/tessera/current
~/.config/quickshell/tessera -> ~/.local/share/tessera/current/shell
```

So the shell, its programs and the glass plugin change together, in the one
rename of `current`; undo (`tessera-bundle.py undo`, and again to go
forward) is the same rename back. A running shell keeps what it has open:
the old version's folder stays as `previous`, older ones are pruned after
an update. Settings and everything else of yours stay where they are and are
never part of a bundle; the Hyprland files in `~/.config/hypr` are merged
three ways as before (`tools/config-sync.py`: a clash keeps yours, the new
file beside it as `.new`).

### The package lock

Recorded by the builder from its own system (`pacman -Q`):

- **Held**, exactly: the Hyprland family the glass plugin's ABI depends on
  (`hyprland`, `aquamarine`, `hyprutils`, `hyprlang`, `hyprgraphics`,
  `hyprcursor`, `hyprwayland-scanner`) and `quickshell`. The root helper
  (`tessera-root update --lock`) puts each at the tested version, compared by
  its pkgver (a rebuild with another package release is the same), from the
  repositories when they have exactly that version, else the **Arch Linux
  Archive** (`https://archive.archlinux.org/packages/<l>/<name>/<name>-<version>-<arch>.pkg.tar.zst`,
  made by the helper from the checked name and version, never a URL from
  the lock), and holds them there: `IgnorePkg` in
  `/etc/pacman.d/tessera-hold.conf`, which `/etc/pacman.conf`'s `[options]`
  includes (one marked line; the file is kept once as
  `pacman.conf.pre-tessera`). The next Tessera version moves them.
  `quickshell` and `hyprwayland-scanner` are left alone where they aren't
  installed.
- **Minimum** (glibc, gcc-libs, Qt 6's modules, PipeWire, Wayland, mesa,
  OpenSSL, Python and python-cryptography): never pinned. Below one, the
  update's root step includes the system update (`pacman -Syu`, the held ones
  ignored), so security updates keep flowing.

Names must match `^[a-z0-9@_+][a-z0-9@._+-]*$`, versions
`[epoch:]pkgver-pkgrel`, architectures `x86_64` or `any`; only the family
above may be held. Both `tessera-bundle.py` and the root helper check this,
the root helper on its own (it never loads anything from your home).

### Dependencies on update

However Tessera is updated, the packages the **new** version needs are in
place, at versions it supports, before it runs. One step decides it,
`tools/tessera_deps.py`, from the new version's own `tools/packages.sh` and
`compat.json` (read as text, never run):

- **missing**: in `PACKAGES`, not installed (`tessera-packages.sh status <new ref or folder>`);
- **too old**: below its `MINIMUM=( "name>=version" … )` entry in
  `packages.sh`, or Hyprland's / Quickshell's `min` in `compat.json`
  (Tessera's own Quickshell build stands in for an older system one). It's
  upgraded (`pacman -S --needed`, to the repositories' version) with the
  missing ones; `tessera-packages.sh` lists it as `outdated` and in `missing`;
- **stops the update**: a needed package your repositories don't have (one
  the new version adds, or one with a minimum), or only at a version that
  doesn't fit (still too old, or above Hyprland's `max`). Nothing changes, and
  it says which package and what to do (update the system first, turn on the
  repository, or wait for a Tessera that supports it). A package already
  installed above a `max` is only a note;
- **AUR** ones (the pointer theme) are a note, never installed by an update;
  **dropped** ones are removed only when you choose (Software Update's
  option, or `tessera update`'s question).

Where each way of updating runs it (`tessera-update.py deps_needs`):

| Path | When | How |
|---|---|---|
| Software Update → Update Tessera | `stage`, before anything is downloaded into place (a bundle: after its download is checked, in the lock's run) | Settings installs the missing (and outdated) ones first, then `stage` checks again and installs anything left: the polkit dialog, one password |
| `tessera update` | the same `stage` | asked in the terminal (`Install them now (one password)? [Y/n]`); with nobody at the terminal it stops and says how |
| Restart shell now, the screen locking, the next login | `finish` | checked only (no password can be asked with the shell stopped): unmet, the update isn't installed, it's let go, and Software Update says why and offers it again |
| The older full update (`update-run.sh` without `finish`) | `apply` | checked only, the same way |
| `install.sh` (and `tessera update` in a developer's checkout) | after its `pacman -Syu --needed` | `tessera_deps.py check`: one still too old stops it, saying why |

### How a copy updates

`tessera-bundle.py mode`:

| Mode | Which copies | Updates |
|---|---|---|
| `bundle` | runs from `versions/` | bundles only; no git (the check reads the channel's signed pointer, and asks GitHub which commit the branch is at, `git ls-remote`) |
| `git` | `setup.sh`'s checkout (`~/.local/share/tessera/repo`), its shell copied (not `install.sh --dev`), following `main` or `beta`, with no edits or commits of its own | its next update is a bundle, and moves it to the layout above (what was there kept in `~/.local/share/tessera/backups/before-bundles`; the checkout itself stays). With no bundle for the new version, Build now updates it through git as before |
| `dev` | any other checkout (`~/tessera`, `install.sh --dev`, edits of your own), or `update.mode` `"dev"` in config.json | git, exactly as before (the rest of this file) |

`TESSERA_UPDATE_MODE=bundle|git|dev` decides for one run.

### Software Update

- **Check**: "Tessera 1a2b3c4d → 5e6f7a8b · 85 MB download · moves
  hyprland 0.57.1 → 0.57.2". The settings conflicts are worked out from the
  manifest's settings files before anything is downloaded.
- **No download yet** (the branch moved on, its bundle isn't published): the
  status says "Tessera 5e6f7a8b has no download yet", with **Wait for the
  download** (the default: nothing runs; the next check offers it) and
  **Build now** (here, gently: `tools/build-native.sh`'s idle priority,
  about ten minutes; the result is an unsigned bundle `versions/<id>-local`,
  swapped in the same way).
- **No download coming** (`download_coming` in `tools/tessera-update.py`):
  asked only while one is really on its way. When the channel has no release
  at all, when the version has been out for 3 hours without one, or when the
  download can't be used (damaged, or signed with a key this copy doesn't
  know), **Update builds it here** without asking, and says so. A build cut
  off by a dropped connection, by running out of memory or by a damaged
  build cache is tried once more by itself; a compiler's own error isn't.
- **Update** (the background job, `tessera-update.py stage`): downloads the
  bundle ("Downloading Tessera · 31 of 85 MB"), checks and unpacks it beside
  the current version, then, when held packages must move or a minimum isn't
  met, the root step: `sysupdate.py run --lock` from the version being
  installed (its own root helper, set up first when the installed one is
  older), one password ("Moving the held packages to their tested
  versions"). Then "Ready to restart".
- **Restart** (`finish`): your choices written to config.json and
  keybinds.json (backed up first), `current` swapped, the links and the hypr
  merge after it. A failure before the swap changes nothing; after it the
  previous version comes back. A new shell that doesn't stay up goes back to
  the previous version by itself (`launch-shell.sh` → `tessera-bundle.py
  rollback`), and that version isn't offered again.
- Going back to the previous Tessera doesn't move packages back; System's
  **Go back to before the last update** does that, from pacman's cache.

`tessera update` does the same in a terminal: on a terminal it asks "[W]ait
for the download, or [b]uild it here now", unattended it waits;
`--build-now` and `--wait` answer for it. With no download coming it builds
here, unattended too. The bundle is installed at the
next shell restart (`tessera repair`, or the next login).

```sh
tools/tessera-bundle.py status          # the versions here, current and previous
tools/tessera-bundle.py verify          # every file of the current version against its manifest
tools/tessera-bundle.py undo            # back to the previous version (again: forward)
tools/tessera-bundle.py plan --commit C --channel beta   # is there a bundle for C, how big, what it moves
tools/tessera-bundle.py lock-check F    # is F a valid package lock
```

### The builder's part

For each commit of `main`, `beta` and every tag (once its program set is
built, or found in `built/<tree>-<channel>`), `tessera-release` builds the commit's
shaders, native helpers and glass plugin in its clone (so `<builder>` needs
Hyprland's headers, qt6-shadertools, cmake and Qt's development files; a
plain Arch system, so the lock's versions are the Arch Linux Archive's),
packs both variants with that commit's own `tools/tessera-bundle.py`
(a commit without it gets none) and leaves the set in
`out/<release>/<commit>/` with a `READY` whose `type` is `bundle`. The
laptop's publisher checks, signs (and, for a rolling release, signs the
pointer) and publishes it like a program set: the archives, then the
manifest, then the pointer; three bundles kept per rolling release.
`TESSERA_RELEASE_NO_BUNDLE=1` skips bundles.

## Which build is this?

tessera-ui knows exactly what it is, and says it the same way everywhere:

```sh
$ tessera-ui --version
tessera-ui 0.1.0 (beta, 7baa48d, 2026-11-17, x86-64-v3, fast build, release build)
$ tessera-ui --version --json
{"name":"tessera-ui","version":"0.1.0","commit":"7baa48d…","short":"7baa48d","date":"2026-11-17","dirty":false,
 "branch":"","channel":"beta","variant":"x86-64-v3","profile":"local","kind":"release","line":"tessera-ui 0.1.0 (…)"}
```

The parts: the channel it was built for (`stable`, `beta`, `release` for a
`v*` tag, or `local build`), the commit it was built from (`-dirty` when
`native/tessera-ui` had uncommitted edits), that commit's date, the variant
(`x86-64-v3`, `generic`, or `native`: tuned for the computer that built it),
the profile when it isn't `release` (`fast build`: Beta's thin-LTO `local`
profile and the developer `fast` one; `dev profile`), and `release build`
(built by the release builder) or `built locally`. The binary never says
"signed": that is a label it was built with, not a check. Settings adds
it (`signed release build`) only when the installer verified the
signature of the very file that's running: its record beside the program
(`tessera-ui.json`) says `"signature": "verified"` (a ready-made download
or a signed bundle, checked before it was installed) and names the same
build. A local developer build looks like `tessera-ui 0.1.0 (local build,
7baa48d-dirty, 2026-11-17, generic, fast build, built locally)`.

Where it shows:

- **Settings → About → Version**: two lines (`Beta · 7baa48d · 17 November
  2026`, `x86-64-v3 · signed release build · fast build`) and **Copy** (the `--version` line,
  for a bug report).
- **Settings → Software Update → Channel → This build**: the same two lines,
  then, once checked, what the channel has (`Available on Beta: version
  5e6f7a8b, ready-made (v3)` or `The latest on Beta.`).
- Both say plainly when the build isn't from the channel Software Update
  follows (`update.channel`, else the branch the checkout follows): "This
  build is from Beta, but Software Update follows Stable. Check for updates
  to get Stable's version."; a local build off another branch says so; a
  build promoted from Beta to Stable unchanged says "Built on Beta and
  published to Stable unchanged." (`<builder>` packs beta's build again for main,
  so the binary still says beta). When a newer build was installed but the
  shell hasn't restarted yet, they say that too.
- `tools/native-install.py status`: what's installed, and the installed
  tessera-ui's `--version` line (kept in `tessera-ui.json` as `build`).

How it's decided (`native/tessera-ui/build.rs`, the rules in
`core/src/build_resolve.rs`): these variables first, else git, else unknown.

| Variable | Set by | Values |
|---|---|---|
| `TESSERA_BUILD_CHANNEL` | the release builder (the target's channel); native-install's local builds (only when the checkout follows `origin/main` or `origin/beta`) | `stable`, `beta`, `release`; unset: the branch (main: stable, beta: beta, else `local build`) |
| `TESSERA_BUILD_VARIANT` | the release builder; native-install (`generic`, or `native` for buildTuned) | unset: RUSTFLAGS' `-C target-cpu`, else `generic` |
| `TESSERA_BUILD_KIND` | the release builder (`release`); native-install (`local`) | anything but `release` is a local build |
| `TESSERA_BUILD_COMMIT` | the release builder | a full commit; unset: `git rev-parse HEAD` |
| `TESSERA_BUILD_DATE` | the release builder | `YYYY-MM-DD`; unset: the commit's date (`git log -1 --format=%cs`) |

It doesn't slow builds: the build script reruns only when one of these
variables changes, when HEAD moves (HEAD, the branch's ref, `packed-refs`), or
when a source in `native/tessera-ui` changes (then the binary recompiles
anyway); never on every build. Without git (a tarball) it watches only the
variables, and an unknown commit reads `unknown`. The release builder's
`--version` line is what the manifest records per variant
(`programs.tessera-ui.version`), and installs check the download says
exactly that.

## Update channels

Settings → Software Update → **Channel** says which Tessera to follow
(`update.channel` in `config.json`):

| Channel | Branch | Changes when |
|---|---|---|
| **Stable** (the default) | `main` | you promote a version (`git push origin beta:main`, or a merge into main). There's no schedule. |
| **Beta** | `beta` | every push to `beta`. |

Every branch carries both shells (QML, and Rust with the QML fallback), so the
channel only decides which branch the checkout follows. Until a channel is
chosen (`update.channel` empty), the branch the checkout already follows
decides: `main` is Stable, `beta` is Beta, and a developer's checkout on any
other branch keeps following that branch ("your branch"; choosing a channel
moves it to that channel's branch).

**Both channels always ask.** Nothing is installed on its own:

- *The notice.* While **Check automatically** is on (`update.autoCheck`, on by
  default), the shell runs `tools/tessera-update.py peek --mark` a few minutes
  after login and then every six hours. It fetches only the channel's branch
  and says whether to mention it: once per new version, and again a day later
  while it isn't installed (`$XDG_STATE_HOME/tessera/update-notice.json`). The
  notice reads "Update available" with **Update** and **Later**. Update opens
  Software Update and runs a full check; Later leaves it. Going back to an
  older version (below) is never a notice, only a choice in Settings.
- *The check and Update* are Software Update's, as before: what's new, every
  conflict to decide, then one Update for Tessera and the system.

**How the check and Update work per channel** (`tools/tessera-update.py`):

1. `check` fetches the channel's branch only
   (`git fetch origin +refs/heads/<branch>:refs/remotes/origin/<branch>`, so
   a copy cloned with one branch gets the other when it's chosen) and compares
   it with the checkout: *none* (up to date), *update* (the channel's version
   has everything this copy has, and more), or *switch* (it lacks some of this
   copy's commits). A commit no branch on the remote has is your own work:
   then nothing is applied automatically, as before.
2. A *switch* is going back to an older version (`"downgrade": true`), usually
   Beta to Stable. Software Update says so plainly: "Going back to Stable:
   this installs an older version of Tessera", how many changes it's behind,
   and which ones go away (`"leaving"`). Your settings and shortcuts are
   backed up first; switching back to Beta brings the changes back.
3. Update (`apply`, behind the update screen) checks out the channel's branch
   at its version (a fast-forward when it's newer on the same branch) and makes
   the checkout follow it, then installs that version's tessera-ui as below.
   On any failure everything goes back: the branch that was checked out, at
   the version it was, your edits, your settings, and the previous tessera-ui.

`tessera-update.py info` (no download) gives the channel, branch, version and
its date: the line next to the picker ("On Beta: version 1a2b3c4d, from 14
November 2026").

Going back after an update stays as it was: the system part has **Go back to
before the last update** (pacman's cache), tessera-ui keeps the previous
build as `.prev` (`native-install.py restore`), and a failed Tessera update
rolls back on its own. To return to the version you had before a channel
switch, switch back.

## Build channels

| Releases | When | Where | How long it stays |
|---|---|---|---|
| **Stable** | the release builder finds a new `native/` tree on `main` | the prerelease `tessera-ui-latest`, one asset set per tree | The **three newest** builds. Older ones are deleted, so an older commit's build is gone soon after main moves on. Installing or updating to such a commit builds locally: that's what the fallback is for. Updating right after a push, before the build is out (`<builder>` looks every 10 minutes and builds for about an hour; the laptop publishes within 2 minutes after), also builds locally, and the check says so. |
| **Beta** | the same, for `beta` | the prerelease `tessera-ui-beta`, the same way | The three newest builds of beta. |
| **Tags** | the release builder finds a `v*` tag without a build | that tag's own release | As long as the release exists. |

The installer looks in its channel's rolling release first, then the other's
(`native-install.py plan --channel beta` to ask for one). Promoting beta to
main pushes the same `native/` tree to main: `<builder>` then packs beta's build
again for main (no new build: it keeps the newest six trees it built), the
laptop signs and publishes it to `tessera-ui-latest`, and until that's done
the build is found in `tessera-ui-beta`.

Each set is `tessera-ui-<tree>-x86-64-v3.tar.zst`,
`tessera-ui-<tree>-generic.tar.zst` (both programs in each),
`tessera-ui-<tree>.manifest.json` (commit, tree, version, channel: stable,
beta or release, and each
variant's file, size and sha256, and each program's sha256 and version), and a
`.minisig` signature next to each file.

## The release builder

(Hosts, logins and key paths are placeholders here: `<builder>` is the build machine, `<user>@<builder>` its login, `<key file>` and `<password file>` the signing key and its password on the machine that signs, `<publisher>` the installed publisher. The operator keeps what they are in a private note, not in the repository.)

GitHub Actions can't run while the account is locked for billing, so two of
the user's machines make the releases instead, each doing one half:

| Machine | Does | Never does |
|---|---|---|
| **`<builder>`** (`tools/release-builder/tessera-release`, as `~/bin/tessera-release`; a systemd user timer on the tens: :00, :10, …) | builds both variants, packs them and writes the manifest, exactly like the workflow; leaves the set ready | sign (there is no key on `<builder>`) or publish |
| **the laptop** (`tools/release-builder/publish-release`, as `<publisher>`; a systemd user timer: 30 s after login, then every 2 minutes) | fetches each ready set, checks it, signs it, checks the signatures, publishes it with its own `gh`, marks it published on `<builder>` | build anything (light work only: ssh, scp, checksums, minisign, gh) |

What they make is exactly what `.github/workflows/tessera-ui.yml` made (same
names, archives, manifest and signatures), so `tools/native-install.py` can't
tell the difference. The workflow is kept, but it runs only by hand now (and
fails to start while Actions are locked): two publishers of the same tree
would upload different builds, and installs refuse a manifest that doesn't
match its archive. Turn its push trigger back on only after stopping both
timers.

Releases upload fine while Actions are locked: the lock stops workflows, not
the releases API (the first beta release went out this way on 17 November
2026).

### `<builder>`: building

For `main`, `beta` and every `v*` tag, each run:

1. Fetches them from GitHub (https, the public repository) into its own clean
   clone, `~/tessera-release/src` (never `~/tessera` or another checkout
   on that machine).
2. Names the build by `git rev-parse <commit>:native`. Nothing to do when the
   release already has that tree's manifest (GitHub, asked anonymously), or a
   set for it is ready or published here. A commit without
   `tools/tessera-ui.pub` is skipped (said once in the log): nothing built from
   it could be checked. That's why `main` is skipped until it has the key.
3. Builds both variants: `cargo build --locked` with the full `release`
   profile (LTO, one codegen unit: about 45 minutes) for `main` and tags,
   and the `local` profile (thin LTO, 16 codegen units: minutes) for `beta`;
   a tree built for beta is built again with the release profile before it's
   packed for main. mold links when it's installed (`-C
   link-arg=-fuse-ld=mold`). The two variants build at once only when
   MemTotal is 24 GB or more (two links at once); otherwise one after the
   other. For tessera-ui and tessera-events, `RUSTFLAGS="-C target-cpu=x86-64-v3"` and
   `RUSTFLAGS=""`, with `TESSERA_BUILD_CHANNEL` (the target's channel),
   `TESSERA_BUILD_VARIANT`, `TESSERA_BUILD_KIND=release`,
   `TESSERA_BUILD_COMMIT` and `TESSERA_BUILD_DATE` for tessera-ui (so its
   `--version` says what it is: "Which build is this?" above), each variant
   in its own target folder
   (`~/tessera-release/target/<variant>`). Every cargo goes through
   `~/bin/tbuild` (not urgent: a cgroup scope with CPU and IO weight 10 and
   capped memory, paused by tgovernor when memory runs short), so the
   machine's own work always comes first. The first beta build took 27 + 25
   minutes, sharing the machine with another build. Built variants are kept in
   `~/tessera-release/built/<tree>-<channel>` (the newest six; one per channel, never shared: the programs carry their channel and commit).
4. Packs and writes the manifest exactly like the workflow into
   `~/tessera-release/out/<release>/<tree>/` (both archives and the manifest,
   unsigned) and writes `READY` last: what the set is, and each file's size and
   sha256. The laptop's mark renames it `PUBLISHED`; the three newest
   published sets per release are kept.

```sh
tessera-release                     # what the timer runs: main, beta, v* tags
tessera-release --branch beta       # one branch (no tags)
tessera-release --build-only        # build and pack; no ready set
tessera-release --status            # the status JSON
tessera-release --list-ready        # the sets waiting for the laptop
systemctl --user start tessera-release            # a run now, as the timer would
systemctl --user disable --now tessera-release.timer   # stop building releases
bash tools/release-builder/install.sh             # install or update it (from a checkout on <builder>)
```

### The laptop: signing and publishing

Each run first checks what it needs: the key `<key file>`,
its password in `<password file>` (mode 600), minisign, and
`gh` logged in to an account that can publish to `monishbl/tessera`. When one is
missing it says what to do (once in the log, and in the status file),
fetches nothing, and the sets wait on `<builder>`. Then for each set
`tessera-release --list-ready` gives (over `ssh -o BatchMode=yes
<user>@<builder>`):

1. Copies it with scp into `~/.cache/tessera-publish/<release>/<tree>/`.
2. Checks it: exactly both archives and the manifest; each file's size and
   sha256 as `<builder>` listed them; the manifest's format, tree, commit and
   release, and both archives' size and sha256; and, when the checkout here
   has the commit, that its `native/` is that tree. A set that fails is
   neither signed nor published, and the log says why.
3. Signs each file with minisign (the password handed to minisign on its
   input, never written or logged anywhere else), the signed comment naming
   the file, the tree and the commit (what installs check), and checks every
   signature against `tools/tessera-ui.pub` of that commit: from the checkout
   here (`TESSERA_REPO`, which `install-publisher.sh` sets to the checkout it was installed from), else that
   commit's file on GitHub, never `<builder>`'s copy. A key and public key that
   don't belong together never get published.
4. Publishes with `gh` to its release (created the first time as the workflow
   did: a prerelease whose tag points at that commit for main and beta; a
   tag's own release for a tag): the archives first, the manifest last; a
   rolling release keeps its three newest builds. Then downloads the manifest
   back from GitHub and compares it.
5. When `~/.config/tessera/gitlab-token` exists here, copies the files to the
   GitLab mirror's package registry (skipped quietly without it; a failure
   there is only a warning).
6. Marks the set published on `<builder>` (`tessera-release --mark-published`),
   so it's never offered again.

```sh
<publisher>             # what the timer runs
<publisher> --dry-run   # fetch, check and sign into the staging folder; publish nothing
<publisher> --status    # the status JSON
systemctl --user start tessera-publish           # a run now, as the timer would
systemctl --user disable --now tessera-publish.timer   # stop publishing
bash tools/release-builder/install-publisher.sh  # install or update it (from this checkout)
```

### Faster, tested, watched (19 Nov)

- **Started by a push.** `tools/push-release beta` (or `main [REV]`) pushes
  and then starts `<builder>`'s build at once (`systemctl --user start --no-block
  tessera-release.service` over ssh); `tools/push-release --install-hook`
  does the same from a git pre-push hook after any push to main or beta. The
  10-minute timer stays as the fallback.
- **The tests pass first.** Before a set or a bundle is made ready,
  `<builder>` runs that commit's own tests, once per commit:
  `tools/run-python-tests.sh` (every Python test file, then the Node tests;
  no Node there counts as not passed) and `cargo test` (the dev profile at
  opt-level 1, never `--release`, through `~/bin/tbuild`) for tessera-ui's
  workspace and tessera-events. The result is kept in
  `~/tessera-release/tests/<commit>.json` and written into `READY`
  (`"tests"`: the commit, passed, when, each suite's summary), and the
  laptop's publisher refuses any set whose `READY` doesn't say its own
  commit's tests passed (and keeps that word with what it published). A
  commit whose tests failed is never made ready; it's tried again an hour
  later. A set made before this rule is made again.
- **Tested before it's offered.** After building, each variant runs in a
  hidden sandbox arena on `<builder>` (`tools/release-builder/pretest.sh`, as
  `~/bin/tessera-pretest`; site/tools/arena.sh): it must start, answer IPC
  within 30 s, draw ("shell ready": the wallpaper and the bar) and lock and
  unlock for real: `ipc call lock state` must answer `locked` (the
  compositor holds the session lock) within 10 s of the lock and `unlocked`
  within 10 s of the unlock (a build that can't say fails). The host's Wi-Fi and Bluetooth power must be the same afterwards. A
  failure leaves no ready set; the reason is in the log and the status
  (`failed: the generic build failed its test before publishing: …`). About
  2 minutes.
- **Patches** come with every set (see *Patches* above).
- **Signed soon after.** Signing stays on the laptop only. Its timer looks 30
  s after login and every 2 minutes (a monotonic timer, so within 2 minutes
  of waking): one ssh, `tessera-release --health` (the sets waiting and the
  builder's status). Nothing else runs unless a set waits; `<builder>` out of
  reach is quiet.
- **Retried.** GitHub fetches on `<builder>`, and scp, `gh` uploads and the
  download back on the laptop, are tried again after 5, 20 and 60 s when they
  fail for the network.
- **Watched.** The laptop's status has a `health` (the builder's state and
  last error, the sets waiting and since when). A notification on the laptop
  says, once each: a build or its test failed, a publish failed, a set has
  waited more than an hour. Settings → About → More options shows it as one
  line ("Everything is published · last published …", "The last build
  failed", "1 set waiting to be signed", "The build machine is out of
  reach"), only where the publisher is installed.

### Where to look

| What | Where |
|---|---|
| `<builder>`'s log | `~/.cache/tessera-release.log` (cargo's own output: `~/tessera-release/logs/<tree>-<variant>.log`) |
| `<builder>`'s status | `~/.cache/tessera-release.json`: `state` (`idle`, `building`, `ready`, `failed`), `target`, `tree`, `commit`, `step`, `progress` (`done` crates, `about` from the last build), `started` and `finished` (the last build), `checked` (the last look), `error`, `ready` (the sets waiting for the laptop), and `targets.<name>`: the last result per branch or tag (`ready`, `published`, `up-to-date`, `built`, `skipped` or `failed` with `why`) |
| the laptop's log | `~/.cache/tessera-publish.log` |
| the laptop's status | `~/.cache/tessera-publish.json`: `state` (`idle`, `fetching`, `checking`, `signing`, `publishing`, `failed`), `current`, `waiting`, `checked`, `error`, and `published.<release>`: the last set published (tree, commit, URLs, sizes, seconds) |
| the timers | `systemctl --user list-timers 'tessera-*'`, `journalctl --user -u tessera-release` (`<builder>`), `journalctl --user -u tessera-publish` (laptop) |

### What it needs, once

Nothing here needs sudo.

1. **On the laptop:** the signing key at `<key file>` (mode
   600) and its password in `<password file>` (mode 600, the
   password on one line):

   ```sh
   bash -c 'umask 077; read -rs -p "Key password: " pw && printf "%s\n" "$pw" > <password file>; echo'
   ```
2. **On the laptop:** minisign (`sudo pacman -S minisign`) and `gh` logged in
   as an account that can publish to `monishbl/tessera` (the active account; it
   checks before every publish and says so when it can't). ssh to
   `<user>@<builder>` with a key (BatchMode: it never asks for a password).
3. **On `<builder>`:** cargo, zstd, git, `~/bin/tbuild`, and for the test before publishing what the sandbox arena needs (Hyprland, the repo's sandbox/). No key, no password,
   no GitHub login.
4. **Optional, on the laptop:** the GitLab mirror's token in
   `~/.config/tessera/gitlab-token` (mode 600), and its project path in
   `~/.config/tessera/gitlab-project` when it isn't `monishbl/tessera`.

## The signing key

The key pair was made once (16 November 2026) with minisign:

```sh
mkdir -p <key folder>
minisign -G -E -p tools/tessera-ui.pub -s <key file> -c "Tessera tessera-ui release key"
```

(`-E`, from minisign 2 on: an Ed25519 key, the kind every install checks;
older ones make no other kind and don't know the option.)

The public half is committed as `tools/tessera-ui.pub`. The secret key and its
password live only on the user's laptop (`<key folder>`), where releases are
signed; never on the build machine. Back both up somewhere safe (a password
manager): without them nobody can sign again, and every install would need a
new public key. The publisher never copies or prints either, and refuses to
sign while the key or the password can be read by other users, or
`<key folder>` written by them.

**What the password does and doesn't protect.** It sits beside the key so the
publisher can sign unattended: any program running as the user on the laptop
can therefore sign. And the laptop signs what `<builder>` built: builds aren't
reproducible, so the checks compare `<builder>`'s own checksums and the tree, not
the bytes against a second build. `<builder>` is fully trusted: a compromised
`<builder>` gets its programs signed.

**If the key leaks:** make a new pair (as above), put its password beside it,
and commit the new `.pub` to main and beta. Copies of Tessera from before that
commit then refuse new builds and build locally until they update. Delete the
releases signed with the old key.

A bundle install has no checkout to update the `.pub` in: it checks every new
bundle against the `tools/tessera-ui.pub` of the version it runs, so after a
key change it can't take a newer bundle (only Build now, which makes a local,
unsigned one). Until there is a second key or a "next key" signed by the old
one (not yet: a decision for later), each bundle install needs the new `.pub`
by hand: running `setup.sh` again installs from the branch, which has it. The
old key also stays trusted by those installs until then: there is no
revocation.

## Checking a build by hand

```sh
tree=$(git rev-parse HEAD:native)
base=https://github.com/monishbl/tessera/releases/download/tessera-ui-latest   # or …/download/v1.2.3
curl -LO "$base/tessera-ui-$tree.manifest.json" -LO "$base/tessera-ui-$tree.manifest.json.minisig"
curl -LO "$base/tessera-ui-$tree-x86-64-v3.tar.zst" -LO "$base/tessera-ui-$tree-x86-64-v3.tar.zst.minisig"

# The signatures (each prints its signed comment: the file, tree= and commit=)
minisign -V -p tools/tessera-ui.pub -m "tessera-ui-$tree.manifest.json"
minisign -V -p tools/tessera-ui.pub -m "tessera-ui-$tree-x86-64-v3.tar.zst"

# The checksum the signed manifest gives
jq -r '.variants["x86-64-v3"].sha256' "tessera-ui-$tree.manifest.json"
sha256sum "tessera-ui-$tree-x86-64-v3.tar.zst"

# What's inside
tar --zstd -tvf "tessera-ui-$tree-x86-64-v3.tar.zst"
```

`tools/native-install.py fetch` does the same checks in a temporary folder
and installs nothing.

## Mirrors

Tessera's code and its ready-made builds come from an ordered list,
`tools/sources.txt` (one place; `TESSERA_MIRRORS="url url …"` overrides it
for one run, and `setup.sh` carries a copy, kept the same by
`tests/test_mirrors.py`):

| Order | Source | Used for |
|---|---|---|
| 1 | `https://github.com/monishbl/tessera.git` | everything (today's only source) |
| 2 | `https://gitlab.com/monishbl/tessera.git` | the code (git), and the builds from its generic package registry: `https://gitlab.com/api/v4/projects/monishbl%2Ftessera/packages/generic/tessera-ui/<tag>/<file>` |
| 3 | `https://codeload.github.com/monishbl/tessera/tar.gz/refs/heads/<branch>` | a fresh install only: the files without git history (Software Update can't update such a copy until `setup.sh` is run again) |

- **setup.sh** clones from the first that works; a source is looked at first
  (5 seconds to connect, `info/refs`), so a dead one, or a GitLab project that
  doesn't exist yet (it answers 401), is passed over in a second or two,
  never with a password prompt. A copy cloned from a mirror gets GitHub as its
  `origin`.
- **Software Update** (`tools/tessera-update.py`, and `tessera update` through
  its `fetch` command) fetches the channel's branch (`main` or `beta`) from
  `origin` only, the official GitHub repository (20 Nov, the user's choice:
  no other git source until a mirror really exists); your remote is never
  rewritten. A fork's checkout only uses its own remote.
- **Ready-made tessera-ui** (`tools/native-install.py`) looks in GitHub's
  releases, then the GitLab mirror's packages. Every source is checked
  exactly the same way: the signature against `tools/tessera-ui.pub`, the
  manifest's tree and commit, each checksum. A download refused anywhere is
  never installed; a mirror without the build just falls through.

### Pacman mirrors and the AUR

Before the first package is installed or updated (`install.sh`,
`tools/setup-tty.sh`, Software Update's system part), `tools/pac.sh` checks the
mirror lists pacman.conf uses, Arch's `mirrorlist` and CachyOS's
`cachyos*-mirrorlist`: fewer than 5 servers, or the first server (or 2 of the
first 3) behind or not answering, and they're re-ranked
(`cachyos-rate-mirrors` on CachyOS, else `reflector --latest 20 --protocol
https --sort rate`, installed first when missing), each old list kept once as
`<list>.tessera-backup`. The probes run side by side, 3 seconds each.
`--plan` and `--dry-run` show it as a "Mirrors" row and change nothing.
Manjaro's lists (pacman-mirrors) are left alone. Software Update asks
`tools/pac.sh mirrors-stale` as you; its root part re-ranks with fixed
commands only (`tessera-root update --mirrors`, which takes nothing but those
lists' paths).

When aur.archlinux.org doesn't answer, AUR packages (yay itself, the pointer
and emoji extras) come from Arch's GitHub mirror of the AUR, one branch per
package (`git clone --branch <pkg> --single-branch
https://github.com/archlinux/aur.git`), built with `makepkg -si`.

### One-time setup: the GitLab mirror

Until this is done, every source after GitHub is passed over quietly, and the
laptop's publisher skips the upload (quietly, never a failed publish).

1. On gitlab.com, create the project **monishbl/tessera** (empty, without a
   README), **public**, so installs need no login. (Another path: change it in
   `tools/sources.txt`, `setup.sh` and the README, and set the repository
   variable or secret `GITLAB_PROJECT` to it.)
2. In the project: Settings → Repository → Protected branches: allow force
   push on `main` (and `beta` once it exists) for Maintainers, since the
   mirror always follows GitHub.
3. Settings → Access tokens: a **project access token**, role Maintainer,
   scopes **write_repository** and **api**, with an expiry you'll remember.
4. For the builds: on the laptop that publishes, put the token in
   `~/.config/tessera/gitlab-token` (mode 600; the project path in
   `~/.config/tessera/gitlab-project` if it isn't `monishbl/tessera`). The
   publisher then uploads each new build and its signatures to the
   project's package registry (`tessera-ui/<tag>`), keeping the three newest
   builds of each rolling tag. Builds published before the token existed
   reach GitLab with the next change to `native/`.
5. For the code: on GitHub, Settings → Secrets and variables → Actions → New
   repository secret **`GITLAB_TOKEN`** with that token (optional:
   `GITLAB_PROJECT`), and run the **gitlab-mirror** workflow once by hand
   (Actions → gitlab-mirror → Run workflow); from then on every push to `main`
   or `beta` and every tag updates it. This one is still a GitHub workflow:
   while the account's Actions are locked it doesn't run, and the mirror's
   git copy stands still.

Renew the token before it expires: with an expired one the gitlab-mirror job fails at the
push and the publisher's GitLab step warns; the mirror stops moving (GitHub keeps working).
