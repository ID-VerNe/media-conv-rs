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

/// Validates that a release HTML URL points to HTTPS `github.com/ID-VerNe/media-conv-rs/...`.
pub fn validate_release_html_url(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.chars().any(char::is_control) {
        return None;
    }
    let expected_prefix = format!("https://github.com/{GITHUB_REPO}/");
    trimmed.starts_with(&expected_prefix).then(|| trimmed.to_string())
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

    let (download_url, asset_name, asset_size, sha256, is_portable_asset) = match chosen {
        None => (None, None, None, None, prefer_portable),
        Some((asset, is_portable)) => {
            let name = asset.name.trim().to_string();
            let url = asset.url.trim().to_string();
            if name.is_empty() || url.is_empty() {
                return Err(UpdateError::InvalidManifest(
                    "update manifest asset entry is incomplete".to_string(),
                ));
            }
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
        html_url: manifest.html_url,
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
            "html_url": "https://github.com/org/media-conv/releases/tag/v2026.1229.221849",
            "notes": "- test",
            "portable": {
                "name": "media-conv-2026.1229.221849-portable-x64.zip",
                "size": 1024,
                "sha256": hash,
                "url": "https://github.com/org/media-conv/releases/download/v2026.1229.221849/media-conv-2026.1229.221849-portable-x64.zip"
            },
            "signed": {
                "sums": format!("{hash}  media-conv-2026.1229.221849-portable-x64.zip\n"),
                "sig": "VALID"
            }
        });
        let info = evaluate_update_manifest(
            &manifest.to_string(),
            "0.1.0",
            true,
            &AcceptTestVerifier,
        )
        .unwrap()
        .expect("should report newer release");
        assert_eq!(info.version, "2026.1229.221849");
        assert!(info.is_portable_asset);
        assert_eq!(info.sha256.as_deref(), Some(hash.as_str()));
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
        let err = evaluate_update_manifest(
            &manifest.to_string(),
            "0.1.0",
            true,
            &AcceptTestVerifier,
        )
        .unwrap_err();
        assert!(matches!(err, UpdateError::SignatureInvalid(_)));
    }
}
