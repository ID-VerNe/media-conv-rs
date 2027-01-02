//! Signed `update.json` manifest schema, `SHA256SUMS` parser, and verification seam.

use std::collections::HashMap;

use serde::{Deserialize, Serialize};

use crate::version::is_newer_version;
use crate::{Result, UpdateError};

/// GitHub repository hosting releases for `media-conv-rs`.
pub const GITHUB_REPO: &str = "ID-VerNe/media-conv-rs";

/// Context prefix signed together with the version and `SHA256SUMS`.
pub const SIGNING_CONTEXT: &str = "media-conv release ";

/// Default URLs used for update discovery against GitHub Releases.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UpdateEndpoints {
    pub manifest_url: String,
    pub api_url: String,
    pub releases_page: String,
}

impl Default for UpdateEndpoints {
    fn default() -> Self {
        Self {
            manifest_url: format!(
                "https://github.com/{GITHUB_REPO}/releases/latest/download/update.json"
            ),
            api_url: format!("https://api.github.com/repos/{GITHUB_REPO}/releases/latest"),
            releases_page: format!("https://github.com/{GITHUB_REPO}/releases"),
        }
    }
}

fn percent_decode_segment(seg: &str) -> String {
    let bytes = seg.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            let hi = (bytes[i + 1] as char).to_digit(16);
            let lo = (bytes[i + 2] as char).to_digit(16);
            if let (Some(h), Some(l)) = (hi, lo) {
                out.push(((h << 4) | l) as u8);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn has_unsafe_path_segment(path: &str) -> bool {
    for raw_seg in path.split('/') {
        if matches!(raw_seg, "." | "..") {
            return true;
        }
        let decoded = percent_decode_segment(raw_seg);
        if matches!(decoded.as_str(), "." | "..")
            || decoded.contains('/')
            || decoded.contains('\\')
            || decoded.chars().any(|c| c == '\0' || c.is_control())
        {
            return true;
        }
    }
    false
}

fn sanitize_https_url_base(raw: &str) -> Option<(&str, &str)> {
    if raw.chars().any(char::is_control) {
        return None;
    }
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed
            .chars()
            .any(|c| c.is_ascii_whitespace() || c == '\\' || c == '@')
    {
        return None;
    }
    let without_fragment = trimmed.split('#').next().unwrap_or(trimmed);
    let base = without_fragment
        .split('?')
        .next()
        .unwrap_or(without_fragment);
    Some((trimmed, base))
}

/// Validates that a release HTML URL points strictly to HTTPS
/// `github.com/ID-VerNe/media-conv-rs/releases` (or a subpath under it)
/// with no traversal segments, userinfo, backslashes, or whitespace/control chars.
pub fn validate_release_html_url(raw: &str) -> Option<String> {
    let (trimmed, base) = sanitize_https_url_base(raw)?;
    let releases_root = format!("https://github.com/{GITHUB_REPO}/releases");
    let releases_prefix = format!("{releases_root}/");
    if base == releases_root {
        return Some(trimmed.to_string());
    }
    let rest = base.strip_prefix(&releases_prefix)?;
    if has_unsafe_path_segment(rest) {
        return None;
    }
    Some(trimmed.to_string())
}

/// Validates that a release asset download URL points strictly to HTTPS
/// `github.com/ID-VerNe/media-conv-rs/releases/download/...` or
/// `objects.githubusercontent.com/...` with no traversal segments, userinfo,
/// backslashes, or whitespace/control chars.
pub fn validate_release_download_url(raw: &str) -> Option<String> {
    let (trimmed, base) = sanitize_https_url_base(raw)?;
    let gh_download_prefix = format!("https://github.com/{GITHUB_REPO}/releases/download/");
    let objects_prefix = "https://objects.githubusercontent.com/";
    let rest = base
        .strip_prefix(&gh_download_prefix)
        .or_else(|| base.strip_prefix(objects_prefix))?;
    if rest.is_empty() || has_unsafe_path_segment(rest) {
        return None;
    }
    Some(trimmed.to_string())
}

/// Trait seam for Ed25519 signature verification (e.g. `ed25519-dalek` adapter).
pub trait SignatureVerifier {
    fn verify(&self, message: &[u8], signature_b64: &str) -> Result<()>;
}

/// Deserialized `update.json` (schema v1).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UpdateManifest {
    #[serde(default)]
    pub schema: u32,
    pub version: String,
    #[serde(default)]
    pub tag: String,
    #[serde(default)]
    pub published_at: String,
    #[serde(default)]
    pub html_url: String,
    #[serde(default)]
    pub notes: String,
    #[serde(default)]
    pub installer: Option<ManifestAsset>,
    #[serde(default)]
    pub portable: Option<ManifestAsset>,
    #[serde(default)]
    pub signed: Option<SignedBlock>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ManifestAsset {
    pub name: String,
    pub url: String,
    #[serde(default)]
    pub size: u64,
    #[serde(default)]
    pub sha256: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SignedBlock {
    pub sums: String,
    pub sig: String,
}

/// Verified information about a newer available release.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UpdateInfo {
    pub version: String,
    pub html_url: String,
    pub download_url: Option<String>,
    pub asset_name: Option<String>,
    pub asset_size: Option<u64>,
    pub sha256: Option<String>,
    pub is_portable_asset: bool,
    pub notes: String,
}

/// Parses `SHA256SUMS` (`<64-hex>  <filename>` per line) into a filename -> lowercase hex map.
pub fn parse_sha256sums(sums: &str) -> Result<HashMap<String, String>> {
    let mut map = HashMap::new();
    for (index, raw_line) in sums.lines().enumerate() {
        let line = raw_line.trim();
        if line.is_empty() {
            continue;
        }
        let mut parts = line.split_whitespace();
        let (Some(hash), Some(name), None) = (parts.next(), parts.next(), parts.next()) else {
            return Err(UpdateError::InvalidManifest(format!(
                "malformed SHA256SUMS line {}",
                index + 1
            )));
        };
        if hash.len() != 64 || !hash.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(UpdateError::InvalidManifest(format!(
                "invalid SHA-256 digest on line {}",
                index + 1
            )));
        }
        let name = name.trim_start_matches('*');
        if name.is_empty() {
            return Err(UpdateError::InvalidManifest(format!(
                "missing filename on line {}",
                index + 1
            )));
        }
        map.insert(name.to_string(), hash.to_ascii_lowercase());
    }
    if map.is_empty() {
        return Err(UpdateError::InvalidManifest(
            "SHA256SUMS is empty".to_string(),
        ));
    }
    Ok(map)
}

/// Restricts an asset filename to a safe single path segment.
pub fn sanitize_asset_name(name: &str) -> String {
    let cleaned: String = name
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_'))
        .collect();
    let trimmed = cleaned.trim_matches('.');
    if trimmed.is_empty() {
        "media-conv-update.bin".to_string()
    } else {
        trimmed.to_string()
    }
}

/// Evaluates a signed `update.json` payload against `current`.
///
/// Prefers `installer` when `prefer_portable` is false; otherwise prefers `portable`.
pub fn evaluate_update_manifest(
    json: &str,
    current: &str,
    prefer_portable: bool,
    verifier: &dyn SignatureVerifier,
) -> Result<Option<UpdateInfo>> {
    let manifest: UpdateManifest = serde_json::from_str(json)?;
    let version = manifest
        .version
        .trim()
        .trim_start_matches(['v', 'V'])
        .to_string();
    if version.is_empty() || !is_newer_version(&version, current) {
        return Ok(None);
    }
    let signed = manifest.signed.ok_or_else(|| {
        UpdateError::InvalidManifest("update manifest is missing signed checksums".to_string())
    })?;
    let message = format!("{SIGNING_CONTEXT}{version}\n{}", signed.sums);
    verifier.verify(message.as_bytes(), &signed.sig)?;

    let sums = parse_sha256sums(&signed.sums)?;
    let chosen = if prefer_portable {
        manifest
            .portable
            .as_ref()
            .map(|a| (a, true))
            .or_else(|| manifest.installer.as_ref().map(|a| (a, false)))
    } else {
        manifest
            .installer
            .as_ref()
            .map(|a| (a, false))
            .or_else(|| manifest.portable.as_ref().map(|a| (a, true)))
    };

    let html_url = if manifest.html_url.trim().is_empty() {
        UpdateEndpoints::default().releases_page
    } else {
        validate_release_html_url(&manifest.html_url).ok_or_else(|| {
            UpdateError::InvalidManifest(format!(
                "untrusted release html_url: {}",
                manifest.html_url
            ))
        })?
    };

    let (download_url, asset_name, asset_size, sha256, is_portable_asset) = match chosen {
        None => (None, None, None, None, prefer_portable),
        Some((asset, is_portable)) => {
            let name = asset.name.trim().to_string();
            let raw_url = asset.url.trim();
            if name.is_empty() || raw_url.is_empty() {
                return Err(UpdateError::InvalidManifest(
                    "update manifest asset entry is incomplete".to_string(),
                ));
            }
            let url = validate_release_download_url(raw_url).ok_or_else(|| {
                UpdateError::InvalidManifest(format!("untrusted release download url: {raw_url}"))
            })?;
            let hash = sums.get(&name).cloned().ok_or_else(|| {
                UpdateError::InvalidManifest(format!(
                    "asset {name} is missing from signed SHA256SUMS"
                ))
            })?;
            if !asset.sha256.trim().is_empty() && !asset.sha256.trim().eq_ignore_ascii_case(&hash) {
                return Err(UpdateError::InvalidManifest(
                    "manifest asset sha256 does not match signed SHA256SUMS".to_string(),
                ));
            }
            (
                Some(url),
                Some(sanitize_asset_name(&name)),
                (asset.size > 0).then_some(asset.size),
                Some(hash),
                is_portable,
            )
        }
    };

    Ok(Some(UpdateInfo {
        version,
        html_url,
        download_url,
        asset_name,
        asset_size,
        sha256,
        is_portable_asset,
        notes: manifest.notes,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    struct AcceptTestVerifier;
    impl SignatureVerifier for AcceptTestVerifier {
        fn verify(&self, _message: &[u8], signature_b64: &str) -> Result<()> {
            if signature_b64 == "VALID" {
                Ok(())
            } else {
                Err(UpdateError::SignatureInvalid("bad sig".to_string()))
            }
        }
    }

    #[test]
    fn evaluates_valid_signed_manifest() {
        let hash = "a".repeat(64);
        let manifest = serde_json::json!({
            "schema": 1,
            "version": "2026.1229.221849",
            "html_url": "https://github.com/ID-VerNe/media-conv-rs/releases/tag/v2026.1229.221849",
            "notes": "- test",
            "portable": {
                "name": "media-conv-2026.1229.221849-portable-x64.zip",
                "size": 1024,
                "sha256": hash,
                "url": "https://github.com/ID-VerNe/media-conv-rs/releases/download/v2026.1229.221849/media-conv-2026.1229.221849-portable-x64.zip"
            },
            "signed": {
                "sums": format!("{hash}  media-conv-2026.1229.221849-portable-x64.zip\n"),
                "sig": "VALID"
            }
        });
        let info =
            evaluate_update_manifest(&manifest.to_string(), "0.1.0", true, &AcceptTestVerifier)
                .unwrap()
                .expect("should report newer release");
        assert_eq!(info.version, "2026.1229.221849");
        assert!(info.is_portable_asset);
        assert_eq!(info.sha256.as_deref(), Some(hash.as_str()));
    }

    #[test]
    fn empty_html_url_falls_back_to_releases_page() {
        let hash = "a".repeat(64);
        let manifest = serde_json::json!({
            "schema": 1,
            "version": "2026.1229.221849",
            "html_url": "",
            "portable": {
                "name": "media-conv-2026.1229.221849-portable-x64.zip",
                "size": 1024,
                "sha256": hash,
                "url": "https://objects.githubusercontent.com/github-production-release-asset/12345/app.zip?X-Amz-Signature=abc"
            },
            "signed": {
                "sums": format!("{hash}  media-conv-2026.1229.221849-portable-x64.zip\n"),
                "sig": "VALID"
            }
        });
        let info =
            evaluate_update_manifest(&manifest.to_string(), "0.1.0", true, &AcceptTestVerifier)
                .unwrap()
                .expect("should report newer release");
        assert_eq!(info.html_url, UpdateEndpoints::default().releases_page);
    }

    #[test]
    fn rejects_untrusted_manifest_urls() {
        let hash = "a".repeat(64);
        let bad_html = serde_json::json!({
            "schema": 1,
            "version": "2026.1229.221849",
            "html_url": "https://evil.example/phish",
            "signed": {
                "sums": format!("{hash}  app.zip\n"),
                "sig": "VALID"
            }
        });
        assert!(matches!(
            evaluate_update_manifest(&bad_html.to_string(), "0.1.0", true, &AcceptTestVerifier),
            Err(UpdateError::InvalidManifest(_))
        ));

        let bad_download = serde_json::json!({
            "schema": 1,
            "version": "2026.1229.221849",
            "html_url": "https://github.com/ID-VerNe/media-conv-rs/releases/tag/v1",
            "portable": {
                "name": "app.zip",
                "size": 10,
                "sha256": hash,
                "url": "https://github.com/ID-VerNe/media-conv-rs/releases/download/v1/../../../evil.exe"
            },
            "signed": {
                "sums": format!("{hash}  app.zip\n"),
                "sig": "VALID"
            }
        });
        assert!(matches!(
            evaluate_update_manifest(
                &bad_download.to_string(),
                "0.1.0",
                true,
                &AcceptTestVerifier
            ),
            Err(UpdateError::InvalidManifest(_))
        ));
    }

    #[test]
    fn validates_html_and_download_urls_strictly() {
        assert!(
            validate_release_html_url("https://github.com/ID-VerNe/media-conv-rs/releases")
                .is_some()
        );
        assert!(validate_release_html_url(
            "https://github.com/ID-VerNe/media-conv-rs/releases/tag/v1.0.0"
        )
        .is_some());
        assert!(validate_release_html_url(
            "https://github.com/ID-VerNe/media-conv-rs/releases/tag/v1.0.0?foo=bar#top"
        )
        .is_some());

        for bad in [
            "",
            "http://github.com/ID-VerNe/media-conv-rs/releases/tag/v1",
            "https://github.com/other/repo/releases/tag/v1",
            "https://github.com/ID-VerNe/media-conv-rs/issues/1",
            "https://github.com/ID-VerNe/media-conv-rs/releases/../issues/1",
            "https://github.com/ID-VerNe/media-conv-rs/releases/%2e%2e/issues/1",
            "https://github.com/ID-VerNe/media-conv-rs/releases/%2E%2E/issues/1",
            "https://github.com/ID-VerNe/media-conv-rs/releases/tag/v1%2f..%2fbad",
            "https://github.com/ID-VerNe/media-conv-rs/releases/./tag/v1",
            "https://github.com/ID-VerNe/media-conv-rs/releases/tag/v1 evil",
            "https://github.com/ID-VerNe/media-conv-rs/releases/tag/v1\\evil",
            "https://user@github.com/ID-VerNe/media-conv-rs/releases/tag/v1",
            "https://github.com/ID-VerNe/media-conv-rs/releases/tag/v1\n",
            "javascript:alert(1)",
        ] {
            assert!(
                validate_release_html_url(bad).is_none(),
                "expected html url rejection for: {bad:?}"
            );
        }

        assert!(validate_release_download_url(
            "https://github.com/ID-VerNe/media-conv-rs/releases/download/v1.0.0/setup.exe"
        )
        .is_some());
        assert!(validate_release_download_url(
            "https://objects.githubusercontent.com/github-production-release-asset/123/setup.exe?sig=ok"
        )
        .is_some());

        for bad in [
            "",
            "https://github.com/ID-VerNe/media-conv-rs/releases/tag/v1.0.0",
            "https://github.com/ID-VerNe/media-conv-rs/releases/download/",
            "https://objects.githubusercontent.com/",
            "https://github.com/ID-VerNe/media-conv-rs/releases/download/v1/../../evil.exe",
            "https://github.com/ID-VerNe/media-conv-rs/releases/download/v1/%2e%2e/evil.exe",
            "https://objects.githubusercontent.com/a/../b",
            "https://objects.githubusercontent.com/a@b/c",
            "https://evil.com/setup.exe",
        ] {
            assert!(
                validate_release_download_url(bad).is_none(),
                "expected download url rejection for: {bad:?}"
            );
        }
    }

    #[test]
    fn rejects_invalid_signature() {
        let hash = "b".repeat(64);
        let manifest = serde_json::json!({
            "schema": 1,
            "version": "2026.1229.221849",
            "signed": {
                "sums": format!("{hash}  media-conv-2026.1229.221849-portable-x64.zip\n"),
                "sig": "INVALID"
            }
        });
        let err =
            evaluate_update_manifest(&manifest.to_string(), "0.1.0", true, &AcceptTestVerifier)
                .unwrap_err();
        assert!(matches!(err, UpdateError::SignatureInvalid(_)));
    }
}
