# Repository Guidelines (`media-conv-rs`)

This file documents the local verification commands and release conventions that match GitHub Actions CI (`.github/workflows/ci.yml`) and Release (`.github/workflows/release.yml`).

## Toolchain & Workspace Conventions

- **Workspace MSRV**: Rust `1.89` (`[workspace.package] rust-version = "1.89"` in `Cargo.toml`, inherited by all 9 workspace crates via `rust-version.workspace = true`).
- **Locked builds**: CI and Release run with `--locked`. Whenever dependencies change in any `Cargo.toml`, update and commit `Cargo.lock`.
- **Ignored FFmpeg tests**: Do not remove `#[ignore]` from the FFmpeg integration tests (`crates/mc-cli/tests/stream_selection.rs`, `crates/mc-queue/tests/delivery.rs`, `crates/mc-ui/src/worker.rs`, `crates/mc-ui/src/ux_tests.rs`), so contributors without FFmpeg can still run `cargo test --workspace --locked`.

## Standard Verification Commands (Match CI)

Run these commands from the repository root before opening or updating a pull request:

```bash
# 1. Formatting
cargo fmt --all -- --check

# 2. Linting (warnings are errors)
cargo clippy --workspace --all-targets --locked -- -D warnings

# 3. Unit and non-ignored integration tests
cargo test --workspace --locked
```

## FFmpeg Integration Tests

The `ffmpeg-integration` CI and Release jobs execute all ignored FFmpeg tests.

**Prerequisites**:
- `ffmpeg` and `ffprobe` available on `PATH`
- Encoders: `libx264`, `aac`, `libmp3lame`, `libwebp`
- Input format: `lavfi`

**Preflight check & test command**:

```bash
ffmpeg -version
ffprobe -version
ffmpeg -hide_banner -encoders | grep -E '\b(libx264|aac|libmp3lame|libwebp)\b'
ffmpeg -hide_banner -formats | grep -E '\blavfi\b'

cargo test --workspace --locked -- --ignored
```

## Dependency Vulnerability Audits

The `audit` CI job audits both Rust (`Cargo.lock`) and Python release signing dependencies (`scripts/requirements-release.txt`):

```bash
# Rust dependencies (requires cargo-audit)
cargo audit

# Python release signing dependencies (requires pip-audit)
pip-audit -r scripts/requirements-release.txt --no-deps --disable-pip
```

## Release Version & Windows PE Metadata Verification

Release builds inject `MC_RELEASE_VERSION` (CalVer `YYYY.MMDD.HHmmss`) and `MC_WINDOWS_VERSION` (`YYYY.MMDD.HHmm.0`) at compile time. Both `media-conv` (`crates/mc-cli`) and `media-conv-gui` (`crates/mc-ui`) report `mc_update::current_version()` and embed Windows PE `FILEVERSION` / `PRODUCTVERSION` / `FileVersion` / `ProductVersion` resources via their `build.rs` scripts on Windows targets.

**Linux / macOS (CLI version check)**:

```bash
MC_RELEASE_VERSION=2027.0101.081826 cargo run -q -p mc-cli -- version
# Expected output: media-conv 2027.0101.081826
```

**Windows PowerShell (CLI + PE `VersionInfo` check)**:

```powershell
$env:MC_RELEASE_VERSION = '2027.0101.081826'
$env:MC_WINDOWS_VERSION = '2027.0101.0818.0'
cargo build --release --workspace --locked

& 'target\release\media-conv.exe' version
# Expected output: media-conv 2027.0101.081826

foreach ($exe in @('target\release\media-conv.exe', 'target\release\media-conv-gui.exe')) {
    (Get-Item $exe).VersionInfo | Select-Object FileName, FileVersionRaw, ProductVersionRaw, FileVersion, ProductVersion
}
```
