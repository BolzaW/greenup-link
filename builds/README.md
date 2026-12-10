# Build & Release

Quick reference for cross-compiling `greenup-link` on Linux (or WSL Ubuntu) and triggering GitHub releases.

For full toolchain setup instructions, see [`docs/ENV_COMPILATION_AARCH64_ARM7.md`](../docs/ENV_COMPILATION_AARCH64_ARM7.md).

---

## AArch64 (Raspberry Pi OS 64-bit)

Uses standard `cargo build` with `gcc-aarch64-linux-gnu`:

```bash
# Debug
cargo build -p greenup-link --target aarch64-unknown-linux-gnu

# Release
cargo build --release -p greenup-link --target aarch64-unknown-linux-gnu
```

Output binary: `target/aarch64-unknown-linux-gnu/<debug|release>/greenup-link`

---

## ARMv7 Legacy (32-bit Legrand Factory OS — glibc 2.24)

Uses `cargo-zigbuild` targeting glibc 2.24 for compatibility with Legrand's Debian 9 Stretch image:

```bash
# Debug
cargo zigbuild -p greenup-link --target armv7-unknown-linux-gnueabihf.2.24

# Release
cargo zigbuild --release -p greenup-link --target armv7-unknown-linux-gnueabihf.2.24
```

Output binary: `target/armv7-unknown-linux-gnueabihf/<debug|release>/greenup-link`

---

## Release Scripts

Interactive scripts to bump versions in `Cargo.toml` / `Cargo.lock`, tag, push to GitHub (triggering the CI release workflow), and bump to the next `-dev` version:

- **Linux / macOS / WSL**: `./builds/release.sh`
- **Windows (PowerShell)**: `.\builds\release.ps1`
