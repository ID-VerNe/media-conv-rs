//! Lightweight GitHub Releases API checker using system `curl` (zero extra TLS deps).

use std::process::Command;

use serde::{Deserialize, Serialize};

use crate::manifest::{validate_release_download_url, validate_release_html_url};
use crate::version::is_newer_version;
use crate::{Result, UpdateError};

/// Asset entry returned by GitHub's `/releases/latest` endpoint.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReleaseAssetInfo {
    pub name: String,
    pub browser_download_url: String,
    #[serde(default)]
    pub size: u64,
}

/// Subset of GitHub's `/releases/latest` JSON payload needed for update notifications.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LatestReleaseInfo {
    pub tag_name: String,
    #[serde(default)]
    pub html_url: String,
    #[serde(default)]
    pub body: Option<String>,
    #[serde(default)]
    pub assets: Vec<ReleaseAssetInfo>,
    #[serde(default)]
    pub published_at: Option<String>,
}

/// Parses raw JSON bytes from `https://api.github.com/repos/{repo}/releases/latest`.
pub fn parse_github_release_json(bytes: &[u8]) -> Result<LatestReleaseInfo> {
    let mut info: LatestReleaseInfo = serde_json::from_slice(bytes)?;
    if info.tag_name.trim().is_empty() {
        return Err(UpdateError::InvalidManifest(
            "GitHub release payload is missing tag_name".to_string(),
        ));
    }
    if info.html_url.trim().is_empty() {
        info.html_url.clear();
    } else {
        info.html_url = validate_release_html_url(&info.html_url).ok_or_else(|| {
            UpdateError::InvalidManifest(format!("untrusted release html_url: {}", info.html_url))
        })?;
    }
    for asset in &mut info.assets {
        asset.browser_download_url = validate_release_download_url(&asset.browser_download_url)
            .ok_or_else(|| {
                UpdateError::InvalidManifest(format!(
                    "untrusted release asset download url: {}",
                    asset.browser_download_url
                ))
            })?;
    }
    Ok(info)
}

/// Downloads a validated release asset URL to `dest` via a temporary `.part` file.
pub fn download_release_asset(url: &str, dest: &std::path::Path) -> Result<()> {
    let validated = validate_release_download_url(url).ok_or_else(|| {
        UpdateError::InvalidManifest(format!("untrusted release asset download url: {url}"))
    })?;
    if let Some(parent) = dest.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let part = dest.with_extension(format!(
        "{}.part",
        dest.extension().and_then(|e| e.to_str()).unwrap_or("bin")
    ));
    let curl_bin = if cfg!(windows) { "curl.exe" } else { "curl" };
    let output = Command::new(curl_bin)
        .args([
            "-fsSL",
            "--max-time",
            "300",
            "-H",
            "User-Agent: media-conv-rs",
            "-o",
        ])
        .arg(&part)
        .arg(&validated)
        .output()?;
    if !output.status.success() {
        let _ = std::fs::remove_file(&part);
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(UpdateError::InvalidManifest(format!(
            "download failed for {validated}: {}",
            stderr.trim()
        )));
    }
    std::fs::rename(&part, dest)?;
    Ok(())
}

/// Fetches the latest GitHub Release for `repo` (e.g. `"ID-VerNe/media-conv-rs"`) via system `curl`.
pub fn check_latest_release(repo: &str) -> Result<LatestReleaseInfo> {
    let trimmed = repo.trim().trim_matches('/');
    if !trimmed.contains('/') || trimmed.chars().any(char::is_whitespace) {
        return Err(UpdateError::InvalidManifest(format!(
            "invalid GitHub repository slug: {repo}"
        )));
    }
    let url = format!("https://api.github.com/repos/{trimmed}/releases/latest");
    let curl_bin = if cfg!(windows) { "curl.exe" } else { "curl" };
    let output = Command::new(curl_bin)
        .args([
            "-fsSL",
            "--max-time",
            "15",
            "-H",
            "Accept: application/vnd.github+json",
            "-H",
            "User-Agent: media-conv-rs",
            &url,
        ])
        .output()?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(UpdateError::InvalidManifest(format!(
            "curl failed for {url}: {}",
            stderr.trim()
        )));
    }
    parse_github_release_json(&output.stdout)
}

/// Returns `true` when `release.tag_name` is strictly newer than `current_ver`.
pub fn is_release_newer(current_ver: &str, release: &LatestReleaseInfo) -> bool {
    is_newer_version(&release.tag_name, current_ver)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_github_release_payload() {
        let raw = serde_json::json!({
            "tag_name": "v2026.1229.223312",
            "html_url": "https://github.com/ID-VerNe/media-conv-rs/releases/tag/v2026.1229.223312",
            "body": "Initial release",
            "published_at": "2026-12-29T14:33:12Z",
            "assets": [
                {
                    "name": "media-conv-2026.1229.223312-portable-x64.zip",
                    "browser_download_url": "https://github.com/ID-VerNe/media-conv-rs/releases/download/v2026.1229.223312/media-conv-2026.1229.223312-portable-x64.zip",
                    "size": 123456
                }
            ]
        });
        let info = parse_github_release_json(raw.to_string().as_bytes()).unwrap();
        assert_eq!(info.tag_name, "v2026.1229.223312");
        assert_eq!(info.body.as_deref(), Some("Initial release"));
        assert_eq!(info.published_at.as_deref(), Some("2026-12-29T14:33:12Z"));
        assert_eq!(info.assets.len(), 1);
        assert_eq!(info.assets[0].size, 123456);
    }

    #[test]
    fn compares_release_version_against_current() {
        let release = LatestReleaseInfo {
            tag_name: "v2026.1229.223312".to_string(),
            html_url: String::new(),
            body: None,
            assets: Vec::new(),
            published_at: None,
        };
        assert!(is_release_newer("0.1.0", &release));
        assert!(is_release_newer("2026.1229.223311", &release));
        assert!(!is_release_newer("2026.1229.223312", &release));
        assert!(!is_release_newer("2026.1230.000000", &release));
    }

    #[test]
    fn rejects_missing_tag_name() {
        let err = parse_github_release_json(br#"{"tag_name": "  "}"#).unwrap_err();
        assert!(matches!(err, UpdateError::InvalidManifest(_)));
    }

    #[test]
    fn preserves_empty_html_url_and_rejects_untrusted_urls() {
        let ok_empty = serde_json::json!({
            "tag_name": "v2026.1229.223312",
            "html_url": "",
            "assets": [
                {
                    "name": "media-conv-setup.exe",
                    "browser_download_url": "https://objects.githubusercontent.com/github-production-release-asset/1234/setup.exe?sig=ok",
                    "size": 100
                }
            ]
        });
        let parsed = parse_github_release_json(ok_empty.to_string().as_bytes()).unwrap();
        assert_eq!(parsed.html_url, "");
        assert_eq!(parsed.assets.len(), 1);

        let bad_html = serde_json::json!({
            "tag_name": "v2026.1229.223312",
            "html_url": "https://evil.example/releases/v1",
            "assets": []
        });
        assert!(matches!(
            parse_github_release_json(bad_html.to_string().as_bytes()),
            Err(UpdateError::InvalidManifest(_))
        ));

        let bad_asset = serde_json::json!({
            "tag_name": "v2026.1229.223312",
            "html_url": "https://github.com/ID-VerNe/media-conv-rs/releases/tag/v2026.1229.223312",
            "assets": [
                {
                    "name": "evil.exe",
                    "browser_download_url": "https://evil.example/evil.exe",
                    "size": 10
                }
            ]
        });
        assert!(matches!(
            parse_github_release_json(bad_asset.to_string().as_bytes()),
            Err(UpdateError::InvalidManifest(_))
        ));
    }
}
