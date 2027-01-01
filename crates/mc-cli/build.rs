fn main() {
    println!("cargo:rerun-if-env-changed=MC_WINDOWS_VERSION");
    println!("cargo:rerun-if-env-changed=MC_RELEASE_VERSION");

    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }

    let windows_version = std::env::var("MC_WINDOWS_VERSION").ok();
    let release_version = std::env::var("MC_RELEASE_VERSION").ok();
    let pkg_version = env!("CARGO_PKG_VERSION");

    let parts = resolve_windows_pe_version(
        windows_version.as_deref(),
        release_version.as_deref(),
        pkg_version,
    );
    let version_string = format!("{}.{}.{}.{}", parts[0], parts[1], parts[2], parts[3]);
    let packed = pack_pe_version(parts);

    #[cfg(windows)]
    {
        let mut res = winresource::WindowsResource::new();
        res.set_version_info(winresource::VersionInfo::FILEVERSION, packed);
        res.set_version_info(winresource::VersionInfo::PRODUCTVERSION, packed);
        res.set("FileVersion", &version_string);
        res.set("ProductVersion", &version_string);
        res.compile()
            .expect("failed to compile Windows PE version resources");
    }

    #[cfg(not(windows))]
    {
        let _ = (version_string, packed);
    }
}

fn parse_windows_pe_version(raw: &str) -> Option<[u16; 4]> {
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

fn derive_windows_pe_version(version: &str) -> [u16; 4] {
    let mut parts = [0u32; 4];
    for (slot, piece) in parts
        .iter_mut()
        .zip(version.trim().trim_start_matches(['v', 'V']).split('.'))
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

fn resolve_windows_pe_version(
    windows_version: Option<&str>,
    release_version: Option<&str>,
    pkg_version: &str,
) -> [u16; 4] {
    if let Some(parts) = windows_version.and_then(parse_windows_pe_version) {
        return parts;
    }
    if let Some(release) = release_version.map(str::trim).filter(|v| !v.is_empty()) {
        return derive_windows_pe_version(release);
    }
    derive_windows_pe_version(pkg_version)
}

fn pack_pe_version(parts: [u16; 4]) -> u64 {
    (u64::from(parts[0]) << 48)
        | (u64::from(parts[1]) << 32)
        | (u64::from(parts[2]) << 16)
        | u64::from(parts[3])
}
