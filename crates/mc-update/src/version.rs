//! Timestamp CalVer (`yyyy.MMdd.HHmmss`) and SemVer comparison helpers.
//!
//! Release builds inject `MC_RELEASE_VERSION` at compile time from the release workflow;
//! local builds fall back to `CARGO_PKG_VERSION`.

/// Returns the version compiled into this binary.
pub fn current_version() -> &'static str {
    resolve_version(option_env!("MC_RELEASE_VERSION"), env!("CARGO_PKG_VERSION"))
}

/// Resolves an optional injected release version, falling back to `fallback` when unset or blank.
pub fn resolve_version<'a>(override_version: Option<&'a str>, fallback: &'a str) -> &'a str {
    override_version
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .unwrap_or(fallback)
}

/// Numeric three-part version (`year.MMdd.HHmmss` for timestamp releases, or `major.minor.patch`).
///
/// Zero-padded `MMdd` and `HHmmss` keep `Ord` aligned with chronological order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Version {
    pub major: u64,
    pub minor: u64,
    pub patch: u64,
}

/// Parses `v2026.1229.221849`, `v0.1.0`, `1.2.3-beta`, or `1.2` into a [`Version`].
pub fn parse_version(raw: &str) -> Option<Version> {
    let trimmed = raw.trim().trim_start_matches(['v', 'V']);
    let core = trimmed.split(['-', '+']).next()?;
    let mut parts = core.split('.');
    let major = parts.next()?.parse().ok()?;
    let minor = parts.next().unwrap_or("0").parse().ok()?;
    let patch = parts.next().unwrap_or("0").parse().ok()?;
    Some(Version {
        major,
        minor,
        patch,
    })
}

/// Returns `true` when `candidate` is strictly newer than `current`.
pub fn is_newer_version(candidate: &str, current: &str) -> bool {
    matches!(
        (parse_version(candidate), parse_version(current)),
        (Some(candidate), Some(current)) if candidate > current
    )
}

/// Converts a timestamp version (`yyyy.MMdd.HHmmss`) into the four 16-bit fields
/// required by Windows PE `FILEVERSION`/`PRODUCTVERSION` (seconds are dropped so
/// every field fits in `0..=65535`).
pub fn windows_pe_version(version: &str) -> [u16; 4] {
    let mut parts = [0u32; 4];
    for (slot, piece) in parts
        .iter_mut()
        .zip(version.trim_start_matches(['v', 'V']).split('.'))
    {
        let digits: String = piece.chars().take_while(char::is_ascii_digit).collect();
        *slot = digits.parse().unwrap_or(0);
    }
    if parts[2] > u32::from(u16::MAX) {
        parts[2] /= 100;
        parts[3] = 0;
    }
    [
        parts[0].min(u32::from(u16::MAX)) as u16,
        parts[1].min(u32::from(u16::MAX)) as u16,
        parts[2].min(u32::from(u16::MAX)) as u16,
        parts[3].min(u32::from(u16::MAX)) as u16,
    ]
}

/// Parses an explicit four-field Windows PE version (`a.b.c.d`, each `0..=65535`).
pub fn parse_windows_pe_version(raw: &str) -> Option<[u16; 4]> {
    let trimmed = raw.trim().trim_start_matches(['v', 'V']);
    if trimmed.is_empty() {
        return None;
    }
    let mut parts = [0u16; 4];
    let mut count = 0usize;
    for piece in trimmed.split('.') {
        if count >= 4 || piece.is_empty() {
            return None;
        }
        parts[count] = piece.parse::<u16>().ok()?;
        count += 1;
    }
    if count == 4 {
        Some(parts)
    } else {
        None
    }
}

/// Resolves Windows PE version fields from `MC_WINDOWS_VERSION`, falling back to
/// `MC_RELEASE_VERSION` (via [`windows_pe_version`]) and finally `CARGO_PKG_VERSION`.
pub fn resolve_windows_pe_version(
    windows_version: Option<&str>,
    release_version: Option<&str>,
    pkg_version: &str,
) -> [u16; 4] {
    if let Some(parts) = windows_version.and_then(parse_windows_pe_version) {
        return parts;
    }
    if let Some(release) = release_version.map(str::trim).filter(|v| !v.is_empty()) {
        return windows_pe_version(release);
    }
    windows_pe_version(pkg_version)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_injected_or_fallback_version() {
        assert_eq!(
            resolve_version(Some("2027.0101.000000"), "0.1.0"),
            "2027.0101.000000"
        );
        assert_eq!(
            resolve_version(Some("  2027.0101.000000  "), "0.1.0"),
            "2027.0101.000000"
        );
        assert_eq!(resolve_version(Some(""), "0.1.0"), "0.1.0");
        assert_eq!(resolve_version(Some("   "), "0.1.0"), "0.1.0");
        assert_eq!(resolve_version(None, "0.1.0"), "0.1.0");
    }

    #[test]
    fn parses_calver_and_semver() {
        assert_eq!(
            parse_version("v2026.1229.221849"),
            Some(Version {
                major: 2026,
                minor: 1229,
                patch: 221849
            })
        );
        assert_eq!(
            parse_version("0.1.0-alpha.1"),
            Some(Version {
                major: 0,
                minor: 1,
                patch: 0
            })
        );
        assert_eq!(parse_version("not-a-version"), None);
    }

    #[test]
    fn orders_chronologically() {
        assert!(is_newer_version("2026.1229.221850", "2026.1229.221849"));
        assert!(is_newer_version("2027.0101.000000", "2026.1231.235959"));
        assert!(!is_newer_version("2026.1229.221849", "2026.1229.221849"));
        assert!(is_newer_version("0.2.0", "0.1.9"));
    }

    #[test]
    fn converts_pe_version_within_u16() {
        assert_eq!(
            windows_pe_version("2026.1229.221849"),
            [2026, 1229, 2218, 0]
        );
        assert_eq!(windows_pe_version("0.1.0"), [0, 1, 0, 0]);
    }

    #[test]
    fn parses_and_resolves_windows_pe_version_with_fallbacks() {
        assert_eq!(
            parse_windows_pe_version("2027.0101.0818.0"),
            Some([2027, 101, 818, 0])
        );
        assert_eq!(parse_windows_pe_version("2027.0101.0818"), None);
        assert_eq!(parse_windows_pe_version("2027.0101.70000.0"), None);
        assert_eq!(parse_windows_pe_version(""), None);

        assert_eq!(
            resolve_windows_pe_version(Some("2027.0101.0818.0"), Some("2026.1229.221849"), "0.1.0"),
            [2027, 101, 818, 0]
        );
        assert_eq!(
            resolve_windows_pe_version(None, Some("2027.0101.081826"), "0.1.0"),
            [2027, 101, 818, 0]
        );
        assert_eq!(
            resolve_windows_pe_version(Some("invalid"), Some("2027.0101.081826"), "0.1.0"),
            [2027, 101, 818, 0]
        );
        assert_eq!(
            resolve_windows_pe_version(None, None, "0.1.0"),
            [0, 1, 0, 0]
        );
        assert_eq!(
            resolve_windows_pe_version(Some(""), Some("  "), "0.1.0"),
            [0, 1, 0, 0]
        );
    }
}
