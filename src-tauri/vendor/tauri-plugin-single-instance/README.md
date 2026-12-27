# Calltrix copy of tauri-plugin-single-instance 2.4.3

This directory contains the Rust sources, normalized manifest, VCS metadata
and license files from [the published crate](https://crates.io/crates/tauri-plugin-single-instance/2.4.3).
The archive SHA-256 is `b3214becf9ef5783c0ae99a3bb25adf5353a7a16ebf53e74b909e29205735c6c`.
See [the upstream revision](https://github.com/tauri-apps/plugins-workspace/tree/cad301fcc1f3ebad1eaef552c886b0bc8580c3fe/plugins/single-instance)
and the included [MIT](LICENSE_MIT) and [Apache 2.0](LICENSE_APACHE-2.0) licenses.

Calltrix updates the Linux dependency to zbus 6.9.0 or newer in the 6.x
series for [RUSTSEC-2026-0724](https://rustsec.org/advisories/RUSTSEC-2026-0724.html).
The Linux backend uses the zbus 6 builder and `block_on` for registration,
forwarding a second launch and releasing the bus name. The Windows, macOS
and shared Rust sources are unchanged.

When a compatible upstream release supports the fixed zbus version, return
to the registry dependency, refresh the lockfile and notices, and retest
startup, second launch and shutdown on each affected desktop platform.
