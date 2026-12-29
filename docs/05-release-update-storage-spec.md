# 05 — Release, Auto-Update, Versioning & Data Storage Spec

Derived from the read-only reference repository `D:\projects\download_manager\abdm-rs`, adapted for `media-conv` (CLI) + `media-conv-gui` (GUI) at target repository `https://github.com/ID-VerNe/media-conv-rs`.

## 1. Versioning Scheme

- **Release format**: UTC+8 timestamp CalVer `YYYY.MMDD.HHmmss` (e.g. `2026.1229.221849`), tagged as `vYYYY.MMDD.HHmmss`.
- **Uniqueness**: CI loops adding +1s if `git tag --list "v<version>"` already exists.
- **Compile-time injection**: `release.yml` sets `MC_RELEASE_VERSION=<version>`.
  - `mc_update::current_version()` reads `option_env!("MC_RELEASE_VERSION")` and falls back to `env!("CARGO_PKG_VERSION")` for local dev builds.
- **Ordering**: Zero-padded `MMdd` / `HHmmss` fields keep numeric `(major, minor, patch)` ordering chronological (`mc_update::parse_version`, `mc_update::is_newer_version`).
- **Windows PE version resource**: Windows `FILEVERSION` / `PRODUCTVERSION` requires four 16-bit integers (`<= 65535`). `mc_update::windows_pe_version()` and `release.yml` drop seconds: `YYYY.MMDD.HHmm.0`.

## 2. Data Storage Layout

Mirrors `abdm-rs`'s `StoragePaths` + `TransactionalFileSaver`.

- **Portable mode**: If a `.portable` marker file exists next to the running executable (included in the portable zip), data is stored in `<exe_dir>/data/`.
- **Installed / default mode**:
  - Windows: `%LOCALAPPDATA%\media-conv\` (fallback `%APPDATA%\media-conv\`, then `.`)
  - Unix: `$XDG_DATA_HOME/media-conv/` (fallback `$HOME/.local/share/media-conv/`, then `.`)
- **Directory layout** (`mc_update::StoragePaths`):
  ```text
  <data_dir>/
  ├── config.json          # AppConfig (theme, lang, tool paths, defaults)
  ├── hw-probe.json        # Cached hardware encoder probe result
  ├── update-state.json    # Updater throttling, dismissal, retry state
  ├── presets/             # User-defined preset TOML/JSON files
  ├── queues/              # Persisted batch queue state JSON
  ├── updates/             # Staged update packages (cleaned up after upgrade)
  └── logs/
      └── media-conv.log   # Diagnostic log file
  ```
- **Atomic writes** (`mc_update::TransactionalFileSaver`):
  1. Ensure parent directory exists.
  2. Write full payload to `<filename>.<uuid>.tmp` in the same directory.
  3. Call `flush()` and `sync_all()`.
  4. `fs::rename(&tmp, &dest)` with bounded Windows AV/indexer retry backoff `[20, 40, 80, 120, 200] ms`.
  5. Remove `.tmp` file if any step fails.

## 3. GitHub Actions Auto-Release Workflow

Files created in this repo:
- `.gitignore` — ignores `/target`, `/dist`, `/outputs`, `**/*.rs.bk`, `*.tmp`, `*.part`, `/lcov.info`.
- `.github/dependabot.yml` — weekly `github-actions` updates.
- `.github/workflows/ci.yml` — `cargo fmt --check`, `cargo clippy --workspace --all-targets --locked -- -D warnings`, `cargo test --workspace --locked` on `windows-latest`.
- `.github/workflows/release.yml` — triggered on `push` to `main` and `workflow_dispatch`:
  1. Computes next UTC+8 CalVer tag and PE version.
  2. Runs fmt, clippy, tests.
  3. Builds release binaries (`media-conv.exe`, `media-conv-gui.exe`) with `MC_RELEASE_VERSION`.
  4. Stages portable zip `media-conv-<version>-portable-x64.zip` containing both binaries, `README.md`, optional `LICENSE`, and `.portable` marker file.
  5. Installs hash-pinned Python signing deps (`scripts/requirements-release.txt`) and runs `scripts/generate_update_manifest.py` using `secrets.UPDATE_SIGNING_KEY` (PKCS#8 PEM Ed25519 private key).
  6. Attests build provenance (`actions/attest-build-provenance@v2`) and publishes GitHub Release (`softprops/action-gh-release@v2`) with:
     - `media-conv-<version>-portable-x64.zip`
     - `SHA256SUMS`
     - `SHA256SUMS.sig`
     - `update.json`
- Optional future installer: once `installer/media-conv.iss` is added, `generate_update_manifest.py` automatically includes `media-conv-<version>-setup.exe` in `SHA256SUMS` and `update.json` (`"installer"` key) when present in `dist/`.

### Signing Key Rotation Checklist
1. Generate an Ed25519 key pair (PKCS#8 PEM private key + raw 32-byte base64 public key).
2. Store the private key as GitHub Actions secret `UPDATE_SIGNING_KEY` on `ID-VerNe/media-conv-rs`.
3. Embed the matching public key constant when wiring the `ed25519-dalek` adapter for `mc_update::SignatureVerifier`.
4. Rotate secret and embedded public key together in the same release cycle.

## 4. Auto-Update Flow (`crates/mc-update`)

Modeled after `abdm-rs`'s `crates/abdm-app/src/updater/`.

- **Discovery endpoints** (`UpdateEndpoints::default()`):
  - Manifest: `https://github.com/ID-VerNe/media-conv-rs/releases/latest/download/update.json`
  - Fallback API: `https://api.github.com/repos/ID-VerNe/media-conv-rs/releases/latest`
  - Releases page: `https://github.com/ID-VerNe/media-conv-rs/releases`
- **Verification**:
  - Signing context: `"media-conv release {version}\n{sums}"`.
  - `evaluate_update_manifest(json, current, prefer_portable, verifier)` checks `is_newer_version()`, requires `signed.{sums, sig}`, verifies signature via `SignatureVerifier`, parses `SHA256SUMS`, and cross-checks the chosen asset's `sha256` against the signed checksums.
  - `mc-update` intentionally depends only on workspace crates (`serde`, `serde_json`, `thiserror`, `uuid`). Adding `reqwest` + `ed25519-dalek` + `base64` + `sha2` later implements `SignatureVerifier` and HTTP download without changing manifest or state types.
- **Scheduling & throttling** (`PersistedUpdateState` in `update-state.json`):
  - Background check interval: 6 hours (`CHECK_INTERVAL_SECS`)
  - Auto-download throttle: 24 hours (`DOWNLOAD_THROTTLE_SECS`)
  - Failed download single retry delay: 30 minutes (`RETRY_DELAY_SECS`)
  - Banner dismiss duration: 72 hours (`DISMISS_SECS`)
- **Artifact cleanup** (`cleanup_old_installers`):
  - Removes stale `*.part` files and older `media-conv-*-setup.exe` / `media-conv-*-portable-x64.zip` files `<= current_version`, preserving an optional `keep` path.
- **Install / replace**:
  - Installer mode (Windows): `mc_update::launch_installer()` spawns the installer with `/VERYSILENT /SP- /CLOSEAPPLICATIONS /RESTARTAPPLICATIONS /NORESTART` and `CREATE_NO_WINDOW`; caller exits cleanly.
  - Portable mode: verify the zip's SHA-256 and extract next to the executable (or open the release URL); do not attempt to overwrite a running `.exe` in place on Windows.

## 5. Integration Instructions

- **`@ui-app`**:
  - Add `"crates/mc-update"` to `[workspace].members` in root `Cargo.toml`.
  - Add `mc-update = { path = "../mc-update" }` to `crates/mc-ui/Cargo.toml` if surfacing version/storage/update banner in Settings/top bar.
  - Display `mc_update::current_version()` in the window title / Settings About section and use `mc_update::StoragePaths::default_paths()` for `config.json`, `hw-probe.json`, and `queues/`.
- **`@cli-eng`**:
  - Add `mc-update = { path = "../mc-update" }` to `crates/mc-cli/Cargo.toml`.
  - Expose `media-conv version` (prints `mc_update::current_version()`, data dir from `StoragePaths::default_paths().base_dir`, and portable flag) and `media-conv update` (checks/prints `UpdateEndpoints::default().releases_page` or consumes a manifest file).
- **`@core-presets`**:
  - No breaking changes required; existing `PresetCatalog` / `AppConfig` can be persisted via `mc_update::TransactionalFileSaver` into `StoragePaths::default_paths().presets_dir()` and `config_file()`.
- **`@spec-auditor`**:
  - Verify `.github/workflows/{ci,release}.yml`, `scripts/generate_update_manifest.py`, `crates/mc-update/`, and this spec match `ID-VerNe/media-conv-rs` and contain no leftover `abdm-rs` repo URLs, keys, or brand names.
