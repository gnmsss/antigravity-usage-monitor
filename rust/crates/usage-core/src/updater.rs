use serde::Deserialize;
use sha2::{Digest, Sha256};

pub const DEFAULT_LATEST_RELEASE_API_URL: &str =
    "https://api.github.com/repos/gnmsss/antigravity-usage-monitor/releases/latest";
pub const DEFAULT_RELEASES_PAGE_URL: &str =
    "https://github.com/gnmsss/antigravity-usage-monitor/releases/latest";
pub const CURRENT_APP_VERSION: &str = env!("CARGO_PKG_VERSION");

/// Describes how the currently running binary was installed, so the online updater
/// picks the safest matching release artifact and replacement strategy.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UpdateInstallKind {
    /// Writable Windows portable directory: atomic `.exe` swap from `-portable.zip`.
    WindowsPortableZip,
    /// Per-user Windows NSIS installation: silent `-setup.exe /S` upgrade + relaunch.
    WindowsNsisInstaller,
    /// Windows MSI installation or non-writable folder: launch verified `.msi` installer.
    WindowsMsiInstaller,
    /// macOS `.app` bundle: verify code signature & Bundle ID, atomic `.app` swap + `open`.
    MacOsAppZip,
    /// Linux AppImage (`$APPIMAGE` is set & writable): atomic single-file `.AppImage` swap.
    LinuxAppImage,
    /// Writable Linux standalone binary (e.g. `~/.local/bin`): atomic binary swap from `.tar.gz`.
    LinuxTarball,
    /// Read-only system package (e.g. `/usr/bin` from `.deb`/`.rpm`/AUR or dev cargo run):
    /// guide the user to upgrade cleanly via package manager or browser release page.
    ExternalManaged { hint_zh: String, hint_en: String },
}

impl UpdateInstallKind {
    pub fn supports_in_place_install(&self) -> bool {
        !matches!(self, Self::ExternalManaged { .. })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UpdateTarget {
    pub os: String,
    pub arch: String,
    pub install_kind: UpdateInstallKind,
}

impl UpdateTarget {
    pub fn new(os: impl Into<String>, arch: impl Into<String>, install_kind: UpdateInstallKind) -> Self {
        Self {
            os: os.into(),
            arch: arch.into(),
            install_kind,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppUpdateInfo {
    pub version: String,
    pub tag_name: String,
    pub release_url: String,
    pub download_url: Option<String>,
    pub asset_name: Option<String>,
    pub checksums_url: Option<String>,
    pub release_notes: String,
    pub published_at: Option<String>,
    pub install_kind: UpdateInstallKind,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UpdateCheckResult {
    UpToDate { current: String },
    UpdateAvailable(AppUpdateInfo),
    Failed(String),
}

#[derive(Debug, Clone, PartialEq)]
pub enum UpdatePhase {
    Idle,
    Checking,
    UpToDate { current: String },
    Available(AppUpdateInfo),
    Downloading { version: String, progress: f32 },
    Installing { version: String },
    Failed(String),
}

impl UpdatePhase {
    pub fn is_busy(&self) -> bool {
        matches!(
            self,
            Self::Checking | Self::Downloading { .. } | Self::Installing { .. }
        )
    }

    pub fn download_fraction(&self) -> Option<f32> {
        match self {
            Self::Downloading { progress, .. } => Some(progress.clamp(0.0, 1.0)),
            _ => None,
        }
    }
}

#[derive(Debug, Deserialize)]
struct GitHubReleaseAsset {
    name: String,
    browser_download_url: String,
}

#[derive(Debug, Deserialize)]
struct GitHubReleaseResponse {
    tag_name: String,
    html_url: String,
    body: Option<String>,
    published_at: Option<String>,
    draft: Option<bool>,
    prerelease: Option<bool>,
    assets: Option<Vec<GitHubReleaseAsset>>,
}

/// Normalizes a version string (`v0.7.1-rc.1` -> `0.7.1`).
pub fn normalize_version(raw: &str) -> String {
    let mut s = raw.trim();
    if let Some(stripped) = s.strip_prefix('v').or_else(|| s.strip_prefix('V')) {
        s = stripped;
    }
    if let Some((head, _)) = s.split_once('-') {
        s = head;
    }
    if let Some((head, _)) = s.split_once('+') {
        s = head;
    }
    s.trim().to_string()
}

pub fn version_components(raw: &str) -> Vec<u64> {
    normalize_version(raw)
        .split('.')
        .filter(|part| !part.is_empty())
        .map(|part| part.parse::<u64>().unwrap_or(0))
        .collect()
}

pub fn is_newer_version(remote: &str, current: &str) -> bool {
    let r = version_components(remote);
    let c = version_components(current);
    let count = r.len().max(c.len());
    if count == 0 {
        return false;
    }
    for i in 0..count {
        let rv = r.get(i).copied().unwrap_or(0);
        let cv = c.get(i).copied().unwrap_or(0);
        if rv != cv {
            return rv > cv;
        }
    }
    false
}

fn parse_https_host_and_port(url: &str) -> Option<(String, Option<u16>)> {
    let trimmed = url.trim();
    if trimmed.is_empty()
        || trimmed.chars().any(|c| c.is_control() || c.is_whitespace())
        || trimmed.contains('\\')
    {
        return None;
    }
    let rest = trimmed
        .strip_prefix("https://")
        .or_else(|| {
            if trimmed.len() >= 8 && trimmed[..8].eq_ignore_ascii_case("https://") {
                Some(&trimmed[8..])
            } else {
                None
            }
        })?;
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    if authority.is_empty() || authority.contains('@') {
        return None;
    }
    let (host, port) = if let Some((h, p)) = authority.rsplit_once(':') {
        let parsed_port = p.parse::<u16>().ok()?;
        (h, Some(parsed_port))
    } else {
        (authority, None)
    };
    if host.is_empty() {
        return None;
    }
    Some((host.to_ascii_lowercase(), port))
}

/// Fail-closed URL allowlist for GitHub release pages and download assets.
pub fn is_trusted_release_url(url: &str) -> bool {
    let Some((host, port)) = parse_https_host_and_port(url) else {
        return false;
    };
    if matches!(port, Some(p) if p != 443) {
        return false;
    }
    matches!(
        host.as_str(),
        "github.com" | "objects.githubusercontent.com" | "release-assets.githubusercontent.com"
    )
}

/// Fail-closed URL allowlist for HTTP redirects during asset/checksum download
/// (matches Swift's `UpdateDownloadDelegate` policy).
pub fn is_trusted_redirect_url(url: &str) -> bool {
    let Some((host, port)) = parse_https_host_and_port(url) else {
        return false;
    };
    if matches!(port, Some(p) if p != 443) {
        return false;
    }
    host == "github.com" || host.ends_with(".githubusercontent.com")
}

/// Fail-closed URL allowlist for the GitHub Releases API check endpoint.
pub fn is_trusted_api_url(url: &str) -> bool {
    let Some((host, port)) = parse_https_host_and_port(url) else {
        return false;
    };
    if matches!(port, Some(p) if p != 443) {
        return false;
    }
    host == "api.github.com"
}

pub fn is_valid_sha256_hex(candidate: &str) -> bool {
    let trimmed = candidate.trim();
    trimmed.len() == 64 && trimmed.bytes().all(|b| b.is_ascii_hexdigit())
}

pub fn sha256_hex(data: &[u8]) -> String {
    let digest = Sha256::digest(data);
    let mut out = String::with_capacity(64);
    for byte in digest {
        use std::fmt::Write as _;
        let _ = write!(&mut out, "{byte:02x}");
    }
    out
}

pub fn verify_sha256(data: &[u8], expected_hex: &str) -> bool {
    let normalized = expected_hex.trim().to_ascii_lowercase();
    if !is_valid_sha256_hex(&normalized) {
        return false;
    }
    sha256_hex(data) == normalized
}

/// Parses a `SHA256SUMS.txt` (or single-hash `.sha256`) file for an exact filename match.
pub fn parse_sha256(
    checksum_text: &str,
    matching_file_name: &str,
    require_file_name_match: bool,
) -> Option<String> {
    let target = matching_file_name.trim();
    let non_empty_lines: Vec<&str> = checksum_text
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect();

    for line in &non_empty_lines {
        let mut parts = line.split_whitespace();
        let raw_hash = parts.next()?;
        if !is_valid_sha256_hex(raw_hash) {
            continue;
        }
        let rest: Vec<&str> = parts.collect();
        if rest.is_empty() {
            if !require_file_name_match && non_empty_lines.len() == 1 {
                return Some(raw_hash.to_ascii_lowercase());
            }
            continue;
        }
        if target.is_empty() {
            continue;
        }
        let joined = rest.join(" ");
        let file_part = joined.trim_start_matches(['*', ' ']).trim();
        if file_part == target || file_part.ends_with(&format!("/{target}")) {
            return Some(raw_hash.to_ascii_lowercase());
        }
    }
    None
}

fn select_matching_asset<'a>(
    assets: &'a [GitHubReleaseAsset],
    target: &UpdateTarget,
) -> Option<&'a GitHubReleaseAsset> {
    let os = target.os.to_ascii_lowercase();
    let arch = target.arch.to_ascii_lowercase();

    match os.as_str() {
        "windows" => {
            let arch_tag = if arch == "aarch64" || arch == "arm64" {
                "win-arm64"
            } else {
                "win64"
            };
            let preferred_suffix = match &target.install_kind {
                UpdateInstallKind::WindowsMsiInstaller => format!("-{arch_tag}.msi"),
                UpdateInstallKind::WindowsNsisInstaller => format!("-{arch_tag}-setup.exe"),
                _ => format!("-{arch_tag}-portable.zip"),
            };
            assets
                .iter()
                .find(|a| a.name.to_ascii_lowercase().ends_with(&preferred_suffix))
                .or_else(|| {
                    let fallback = format!("-{arch_tag}-portable.zip");
                    assets
                        .iter()
                        .find(|a| a.name.to_ascii_lowercase().ends_with(&fallback))
                })
        }
        "macos" => {
            let arch_tag = if arch == "x86_64" || arch == "x64" {
                "x64"
            } else {
                "arm64"
            };
            let suffix = format!("-macos-{arch_tag}.zip");
            assets.iter().find(|a| {
                let lower = a.name.to_ascii_lowercase();
                lower.contains("rust") && lower.ends_with(&suffix)
            })
        }
        "linux" => {
            let arch_tag = if arch == "aarch64" || arch == "arm64" {
                "aarch64"
            } else {
                "x86_64"
            };
            let suffix = match &target.install_kind {
                UpdateInstallKind::LinuxAppImage => format!("-linux-{arch_tag}.appimage"),
                UpdateInstallKind::LinuxTarball => format!("-linux-{arch_tag}.tar.gz"),
                UpdateInstallKind::ExternalManaged { hint_en, .. } => {
                    let lower_hint = hint_en.to_ascii_lowercase();
                    if lower_hint.contains(".deb") {
                        format!("-linux-{arch_tag}.deb")
                    } else if lower_hint.contains(".rpm") {
                        format!("-linux-{arch_tag}.rpm")
                    } else {
                        format!("-linux-{arch_tag}.tar.gz")
                    }
                }
                _ => format!("-linux-{arch_tag}.tar.gz"),
            };
            assets
                .iter()
                .find(|a| a.name.to_ascii_lowercase().ends_with(&suffix))
                .or_else(|| {
                    let fallback = format!("-linux-{arch_tag}.tar.gz");
                    assets
                        .iter()
                        .find(|a| a.name.to_ascii_lowercase().ends_with(&fallback))
                })
        }
        _ => None,
    }
}

/// Decodes a GitHub `/releases/latest` JSON payload, enforces trusted HTTPS hosts,
/// and picks the exact artifact for the current OS/arch/install mode.
pub fn decode_github_release(
    json_bytes: &[u8],
    current_version: &str,
    target: &UpdateTarget,
) -> Result<UpdateCheckResult, String> {
    let release: GitHubReleaseResponse =
        serde_json::from_slice(json_bytes).map_err(|e| format!("解析发布信息失败：{e}"))?;

    let local_version = normalize_version(current_version);
    if release.draft == Some(true) || release.prerelease == Some(true) {
        return Ok(UpdateCheckResult::UpToDate {
            current: local_version,
        });
    }

    let remote_version = normalize_version(&release.tag_name);
    if !is_newer_version(&remote_version, &local_version) {
        return Ok(UpdateCheckResult::UpToDate {
            current: local_version,
        });
    }

    if !is_trusted_release_url(&release.html_url) {
        return Err(format!("不受信任的发布页面地址：{}", release.html_url));
    }

    let assets = release.assets.unwrap_or_default();
    let matched_asset = select_matching_asset(&assets, target);
    let checksum_asset = assets
        .iter()
        .find(|a| a.name == "SHA256SUMS.txt")
        .or_else(|| {
            matched_asset.and_then(|m| {
                let single_name = format!("{}.sha256", m.name);
                assets.iter().find(|a| a.name == single_name)
            })
        });

    let download_url = if let Some(asset) = matched_asset {
        if !is_trusted_release_url(&asset.browser_download_url) {
            return Err(format!("不受信任的安装包下载地址：{}", asset.browser_download_url));
        }
        Some(asset.browser_download_url.clone())
    } else {
        None
    };

    let checksums_url = if let Some(cs) = checksum_asset {
        if !is_trusted_release_url(&cs.browser_download_url) {
            return Err(format!("不受信任的校验和地址：{}", cs.browser_download_url));
        }
        Some(cs.browser_download_url.clone())
    } else {
        None
    };

    Ok(UpdateCheckResult::UpdateAvailable(AppUpdateInfo {
        version: remote_version,
        tag_name: release.tag_name,
        release_url: release.html_url,
        download_url,
        asset_name: matched_asset.map(|a| a.name.clone()),
        checksums_url,
        release_notes: release.body.unwrap_or_default().trim().to_string(),
        published_at: release.published_at,
        install_kind: target.install_kind.clone(),
    }))
}

/// Extracts concise localized bullet lines from bilingual GitHub release notes for Settings UI.
pub fn extract_localized_release_notes(markdown: &str, prefer_chinese: bool) -> Vec<String> {
    let mut lines: Vec<String> = Vec::new();
    let target_heading = if prefer_chinese {
        "## 更新内容"
    } else {
        "## What's New"
    };

    let mut in_target = false;
    let mut saw_target = false;

    for raw in markdown.lines() {
        let trimmed = raw.trim();
        if trimmed.starts_with("## ") {
            if trimmed.eq_ignore_ascii_case(target_heading) || trimmed == target_heading {
                in_target = true;
                saw_target = true;
                continue;
            }
            if in_target {
                break;
            }
            continue;
        }
        if !in_target {
            continue;
        }
        if trimmed == "---" || trimmed.is_empty() {
            continue;
        }
        let cleaned = trimmed
            .trim_start_matches("### ")
            .trim_start_matches("- ")
            .replace("**", "")
            .replace('`', "");
        if !cleaned.is_empty() {
            lines.push(cleaned);
        }
        if lines.len() >= 12 {
            break;
        }
    }

    if !saw_target {
        for raw in markdown.lines() {
            let trimmed = raw.trim();
            if trimmed.starts_with("### SHA-256") || trimmed.starts_with("## 下载与安装") {
                break;
            }
            if trimmed.is_empty() || trimmed == "---" {
                continue;
            }
            let cleaned = trimmed
                .trim_start_matches("## ")
                .trim_start_matches("### ")
                .trim_start_matches("- ")
                .replace("**", "")
                .replace('`', "");
            if !cleaned.is_empty() {
                lines.push(cleaned);
            }
            if lines.len() >= 10 {
                break;
            }
        }
    }

    lines
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn version_comparison_handles_prefixes_and_prerelease() {
        assert!(is_newer_version("v0.7.1", "0.7.0"));
        assert!(is_newer_version("0.8.0", "0.7.9"));
        assert!(is_newer_version("1.0.0", "0.9.9"));
        assert!(!is_newer_version("v0.7.0", "0.7.0"));
        assert!(!is_newer_version("0.6.9", "0.7.0"));
        assert!(is_newer_version("v0.7.1-beta.1", "0.7.0"));
    }

    #[test]
    fn trusted_url_validation_is_fail_closed() {
        assert!(is_trusted_release_url(
            "https://github.com/gnmsss/antigravity-usage-monitor/releases/tag/v0.7.1"
        ));
        assert!(is_trusted_release_url(
            "https://objects.githubusercontent.com/app.zip"
        ));
        assert!(is_trusted_release_url(
            "https://release-assets.githubusercontent.com/SHA256SUMS.txt"
        ));
        assert!(is_trusted_api_url(DEFAULT_LATEST_RELEASE_API_URL));

        assert!(!is_trusted_release_url("http://github.com/app.zip"));
        assert!(!is_trusted_release_url("https://github.com.evil.tld/app.zip"));
        assert!(!is_trusted_release_url("https://user@github.com/app.zip"));
        assert!(!is_trusted_release_url("https://github.com:8443/app.zip"));
        assert!(!is_trusted_release_url("https://evil.example.com/app.zip"));
    }

    #[test]
    fn sha256_parsing_and_verification_are_strict() {
        let payload = b"antigravity-release-payload";
        let expected = sha256_hex(payload);
        let sums = format!(
            "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa  other.zip\n{}  *dist/AntigravityUsageMonitor-v0.7.1-win64-portable.zip\n",
            expected.to_uppercase()
        );
        assert_eq!(
            parse_sha256(
                &sums,
                "AntigravityUsageMonitor-v0.7.1-win64-portable.zip",
                true
            ),
            Some(expected.clone())
        );
        assert_eq!(parse_sha256(&sums, "missing.zip", true), None);
        assert_eq!(parse_sha256(&expected, "app.zip", true), None);
        assert_eq!(parse_sha256(&expected, "app.zip", false), Some(expected.clone()));
        assert!(verify_sha256(payload, &expected));
        assert!(!verify_sha256(b"tampered", &expected));
        assert!(!verify_sha256(payload, "not-a-valid-hex"));
    }

    #[test]
    fn decode_selects_exact_platform_and_arch_assets() {
        let json = r###"{
          "tag_name": "v0.7.1",
          "html_url": "https://github.com/gnmsss/antigravity-usage-monitor/releases/tag/v0.7.1",
          "body": "## 更新内容\n- 在线更新\n## What's New\n- Online updater",
          "assets": [
            {"name": "AntigravityUsageMonitor-0.7.1-macOS-arm64.zip", "browser_download_url": "https://github.com/gnmsss/antigravity-usage-monitor/releases/download/v0.7.1/swift.zip"},
            {"name": "AntigravityUsageMonitor-Rust-v0.7.1-macOS-arm64.zip", "browser_download_url": "https://github.com/gnmsss/antigravity-usage-monitor/releases/download/v0.7.1/rust-arm64.zip"},
            {"name": "AntigravityUsageMonitor-Rust-v0.7.1-macOS-x64.zip", "browser_download_url": "https://github.com/gnmsss/antigravity-usage-monitor/releases/download/v0.7.1/rust-x64.zip"},
            {"name": "AntigravityUsageMonitor-v0.7.1-win64-portable.zip", "browser_download_url": "https://github.com/gnmsss/antigravity-usage-monitor/releases/download/v0.7.1/win64.zip"},
            {"name": "AntigravityUsageMonitor-v0.7.1-win-arm64.msi", "browser_download_url": "https://github.com/gnmsss/antigravity-usage-monitor/releases/download/v0.7.1/win-arm64.msi"},
            {"name": "AntigravityUsageMonitor-v0.7.1-linux-aarch64.AppImage", "browser_download_url": "https://github.com/gnmsss/antigravity-usage-monitor/releases/download/v0.7.1/linux-arm64.AppImage"},
            {"name": "SHA256SUMS.txt", "browser_download_url": "https://release-assets.githubusercontent.com/SHA256SUMS.txt"}
          ]
        }"###;

        let win64 = decode_github_release(
            json.as_bytes(),
            "0.7.0",
            &UpdateTarget::new("windows", "x86_64", UpdateInstallKind::WindowsPortableZip),
        )
        .unwrap();
        let UpdateCheckResult::UpdateAvailable(info) = win64 else {
            panic!("expected update");
        };
        assert_eq!(
            info.asset_name.as_deref(),
            Some("AntigravityUsageMonitor-v0.7.1-win64-portable.zip")
        );

        let win_arm_msi = decode_github_release(
            json.as_bytes(),
            "0.7.0",
            &UpdateTarget::new("windows", "aarch64", UpdateInstallKind::WindowsMsiInstaller),
        )
        .unwrap();
        let UpdateCheckResult::UpdateAvailable(info) = win_arm_msi else {
            panic!("expected update");
        };
        assert_eq!(
            info.asset_name.as_deref(),
            Some("AntigravityUsageMonitor-v0.7.1-win-arm64.msi")
        );

        let mac_x64 = decode_github_release(
            json.as_bytes(),
            "0.7.0",
            &UpdateTarget::new("macos", "x86_64", UpdateInstallKind::MacOsAppZip),
        )
        .unwrap();
        let UpdateCheckResult::UpdateAvailable(info) = mac_x64 else {
            panic!("expected update");
        };
        assert_eq!(
            info.asset_name.as_deref(),
            Some("AntigravityUsageMonitor-Rust-v0.7.1-macOS-x64.zip")
        );

        let linux_arm_appimage = decode_github_release(
            json.as_bytes(),
            "0.7.0",
            &UpdateTarget::new("linux", "aarch64", UpdateInstallKind::LinuxAppImage),
        )
        .unwrap();
        let UpdateCheckResult::UpdateAvailable(info) = linux_arm_appimage else {
            panic!("expected update");
        };
        assert_eq!(
            info.asset_name.as_deref(),
            Some("AntigravityUsageMonitor-v0.7.1-linux-aarch64.AppImage")
        );

        // Untrusted host must fail closed
        let evil = json.replace(
            "https://release-assets.githubusercontent.com/SHA256SUMS.txt",
            "https://evil.example.com/SHA256SUMS.txt",
        );
        assert!(decode_github_release(
            evil.as_bytes(),
            "0.7.0",
            &UpdateTarget::new("windows", "x86_64", UpdateInstallKind::WindowsPortableZip),
        )
        .is_err());
    }
}
