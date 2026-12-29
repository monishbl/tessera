# TinyASR, vendored

Speech recognition: https://github.com/dkaraush/tinyasr (Apache-2.0, LICENSE),
commit c2e03f26442ab2e4b9e14c3919a85eede2f86d84 of 2026-12-29. The crate on
crates.io (0.1.0) is older and reads older model files, and the repository
carries every model (over a gigabyte), so its `src/` is here instead. Left out:
the C interface (`ffi.rs`, `lid/ffi.rs`: the `c-api` feature, never on here).
The rest is as it came.

Used by `tessera-ui --listen` alone (host/desktop/src/screen/listen.rs). The
models it reads are pinned in shell/assets/scripts/dictate.py: a newer source
and newer models go together.
