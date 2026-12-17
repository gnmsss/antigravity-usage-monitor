use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use usage_core::{
    AppUpdateInfo, CURRENT_APP_VERSION, DEFAULT_LATEST_RELEASE_API_URL, UpdateCheckResult,
    UpdateInstallKind, UpdateTarget, decode_github_release, is_trusted_api_url,
    is_trusted_redirect_url, is_trusted_release_url, normalize_version, parse_sha256,
    verify_sha256,
};

const MAX_REDIRECTS: usize = 6;
const MAX_API_BYTES: usize = 2 * 1024 * 1024;
const MAX_CHECKSUM_BYTES: usize = 512 * 1024;
const MAX_PACKAGE_BYTES: usize = 256 * 1024 * 1024;

#[cfg(target_os = "windows")]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// Opens an HTTPS URL in the OS default browser (rejects non-HTTPS schemes).
pub fn open_url_in_browser(url: &str) -> Result<(), String> {
    let trimmed = url.trim();
    if !trimmed.starts_with("https://")
        || trimmed.chars().any(|c| c.is_control() || c.is_whitespace())
    {
        return Err("仅允许打开安全的 HTTPS 链接".to_string());
    }

    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        Command::new("rundll32.exe")
            .args(["url.dll,FileProtocolHandler", trimmed])
            .creation_flags(CREATE_NO_WINDOW)
            .spawn()
            .map_err(|e| format!("无法打开浏览器：{e}"))?;
        Ok(())
    }

    #[cfg(target_os = "macos")]
    {
        Command::new("/usr/bin/open")
            .arg(trimmed)
            .spawn()
            .map_err(|e| format!("无法打开浏览器：{e}"))?;
        Ok(())
    }

    #[cfg(target_os = "linux")]
    {
        Command::new("xdg-open")
            .arg(trimmed)
            .spawn()
            .map_err(|e| format!("无法打开浏览器：{e}"))?;
        Ok(())
    }

    #[cfg(not(any(target_os = "windows", target_os = "macos", target_os = "linux")))]
    {
        Err("当前操作系统暂不支持打开浏览器".to_string())
    }
}

/// Detects the current OS, CPU architecture, and installation type so the online updater
/// downloads the exact matching artifact and chooses the safest upgrade strategy.
pub fn detect_update_target() -> UpdateTarget {
    let os = std::env::consts::OS;
    let arch = std::env::consts::ARCH;
    let install_kind = detect_install_kind();
    UpdateTarget::new(os, arch, install_kind)
}

fn detect_install_kind() -> UpdateInstallKind {
    let current_exe = std::env::current_exe().ok();

    #[cfg(target_os = "windows")]
    {
        if let Some(ref exe) = current_exe {
            if is_windows_msi_install(exe) {
                return UpdateInstallKind::WindowsMsiInstaller;
            }
            if is_windows_nsis_install(exe) {
                return UpdateInstallKind::WindowsNsisInstaller;
            }
            if let Some(dir) = exe.parent() {
                if is_dir_writable(dir) {
                    return UpdateInstallKind::WindowsPortableZip;
                }
            }
        }
        UpdateInstallKind::WindowsMsiInstaller
    }

    #[cfg(target_os = "macos")]
    {
        if let Some(ref exe) = current_exe {
            if enclosing_macos_app_bundle(exe).is_some() {
                return UpdateInstallKind::MacOsAppZip;
            }
        }
        UpdateInstallKind::ExternalManaged {
            hint_zh: "当前为开发运行态，请前往 GitHub Releases 下载或使用 Homebrew 升级".to_string(),
            hint_en: "Running outside .app bundle. Download from GitHub Releases or upgrade via Homebrew."
                .to_string(),
        }
    }

    #[cfg(target_os = "linux")]
    {
        if let Ok(appimage) = std::env::var("APPIMAGE") {
            let path = PathBuf::from(&appimage);
            if path.is_file() && path.parent().is_some_and(is_dir_writable) {
                return UpdateInstallKind::LinuxAppImage;
            }
        }
        if let Some(ref exe) = current_exe {
            let exe_str = exe.to_string_lossy();
            let in_system_prefix = exe_str.starts_with("/usr/") || exe_str.starts_with("/opt/");
            if !in_system_prefix && exe.parent().is_some_and(is_dir_writable) {
                return UpdateInstallKind::LinuxTarball;
            }
        }
        if Path::new("/etc/debian_version").exists() {
            return UpdateInstallKind::ExternalManaged {
                hint_zh: "当前为系统 .deb 包安装，请下载新版 .deb 并运行 sudo apt install ./AntigravityUsageMonitor-*.deb"
                    .to_string(),
                hint_en: "Installed as system .deb package. Download the new .deb and run sudo apt install ./AntigravityUsageMonitor-*.deb"
                    .to_string(),
            };
        }
        if Path::new("/etc/fedora-release").exists() || Path::new("/etc/redhat-release").exists() {
            return UpdateInstallKind::ExternalManaged {
                hint_zh: "当前为系统 .rpm 包安装，请下载新版 .rpm 并运行 sudo dnf install ./AntigravityUsageMonitor-*.rpm"
                    .to_string(),
                hint_en: "Installed as system .rpm package. Download the new .rpm and run sudo dnf install ./AntigravityUsageMonitor-*.rpm"
                    .to_string(),
            };
        }
        UpdateInstallKind::ExternalManaged {
            hint_zh: "当前程序位于只读系统目录，请通过发行版包管理器或 GitHub Releases 升级"
                .to_string(),
            hint_en: "Running from a read-only system directory. Upgrade via your package manager or GitHub Releases."
                .to_string(),
        }
    }

    #[cfg(not(any(target_os = "windows", target_os = "macos", target_os = "linux")))]
    {
        let _ = current_exe;
        UpdateInstallKind::ExternalManaged {
            hint_zh: "请前往 GitHub Releases 下载最新版本".to_string(),
            hint_en: "Please download the latest version from GitHub Releases.".to_string(),
        }
    }
}

#[cfg(any(target_os = "windows", target_os = "linux"))]
fn is_dir_writable(dir: &Path) -> bool {
    let probe = dir.join(format!(".aum-write-probe-{}", std::process::id()));
    match std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&probe)
    {
        Ok(_) => {
            let _ = std::fs::remove_file(&probe);
            true
        }
        Err(_) => false,
    }
}

#[cfg(target_os = "windows")]
fn read_hkcu_string(subkey: &str, value_name: &str) -> Option<String> {
    use windows::Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_SZ, RegGetValueW};
    use windows::core::PCWSTR;

    let mut subkey_w: Vec<u16> = subkey.encode_utf16().collect();
    subkey_w.push(0);
    let mut name_w: Vec<u16> = value_name.encode_utf16().collect();
    name_w.push(0);

    let mut size: u32 = 0;
    let status = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            PCWSTR(subkey_w.as_ptr()),
            PCWSTR(name_w.as_ptr()),
            RRF_RT_REG_SZ,
            None,
            None,
            Some(&mut size),
        )
    };
    if status.0 != 0 || size < 2 {
        return None;
    }
    let mut buf = vec![0u16; (size as usize).div_ceil(2)];
    let status = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            PCWSTR(subkey_w.as_ptr()),
            PCWSTR(name_w.as_ptr()),
            RRF_RT_REG_SZ,
            None,
            Some(buf.as_mut_ptr() as *mut _),
            Some(&mut size),
        )
    };
    if status.0 != 0 {
        return None;
    }
    let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    let s = String::from_utf16_lossy(&buf[..end]).trim().to_string();
    if s.is_empty() { None } else { Some(s) }
}

#[cfg(target_os = "windows")]
fn read_hkcu_dword(subkey: &str, value_name: &str) -> Option<u32> {
    use windows::Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_DWORD, RegGetValueW};
    use windows::core::PCWSTR;

    let mut subkey_w: Vec<u16> = subkey.encode_utf16().collect();
    subkey_w.push(0);
    let mut name_w: Vec<u16> = value_name.encode_utf16().collect();
    name_w.push(0);

    let mut val: u32 = 0;
    let mut size: u32 = std::mem::size_of::<u32>() as u32;
    let status = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            PCWSTR(subkey_w.as_ptr()),
            PCWSTR(name_w.as_ptr()),
            RRF_RT_REG_DWORD,
            None,
            Some((&mut val as *mut u32).cast()),
            Some(&mut size),
        )
    };
    if status.0 == 0 { Some(val) } else { None }
}

#[cfg(target_os = "windows")]
fn paths_equal_windows(a: &Path, b: &Path) -> bool {
    let norm = |p: &Path| {
        p.to_string_lossy()
            .trim_end_matches(['\\', '/'])
            .to_ascii_lowercase()
    };
    norm(a) == norm(b)
}

#[cfg(target_os = "windows")]
fn is_windows_msi_install(exe: &Path) -> bool {
    if read_hkcu_dword(r"Software\AntigravityUsageMonitor\MSI", "installed") != Some(1) {
        return false;
    }
    let Some(local_app_data) = std::env::var_os("LOCALAPPDATA") else {
        return false;
    };
    let expected_dir = PathBuf::from(local_app_data).join("AntigravityUsageMonitor");
    exe.parent()
        .is_some_and(|dir| paths_equal_windows(dir, &expected_dir))
}

#[cfg(target_os = "windows")]
fn is_windows_nsis_install(exe: &Path) -> bool {
    let Some(install_loc) = read_hkcu_string(
        r"Software\Microsoft\Windows\CurrentVersion\Uninstall\AntigravityUsageMonitor",
        "InstallLocation",
    ) else {
        return false;
    };
    let expected_dir = PathBuf::from(install_loc);
    exe.parent()
        .is_some_and(|dir| paths_equal_windows(dir, &expected_dir))
}

#[cfg(target_os = "macos")]
fn enclosing_macos_app_bundle(exe: &Path) -> Option<PathBuf> {
    let macos_dir = exe.parent()?;
    if macos_dir.file_name()?.to_str()? != "MacOS" {
        return None;
    }
    let contents_dir = macos_dir.parent()?;
    if contents_dir.file_name()?.to_str()? != "Contents" {
        return None;
    }
    let app_dir = contents_dir.parent()?;
    if app_dir.extension()?.to_str()? != "app" {
        return None;
    }
    Some(app_dir.to_path_buf())
}

pub(crate) fn detect_system_https_proxy() -> Option<String> {
    for var in ["HTTPS_PROXY", "https_proxy", "ALL_PROXY", "all_proxy"] {
        if let Ok(val) = std::env::var(var) {
            let trimmed = val.trim();
            if !trimmed.is_empty() {
                return Some(normalize_proxy_spec(trimmed));
            }
        }
    }

    #[cfg(target_os = "windows")]
    {
        if read_hkcu_dword(
            r"Software\Microsoft\Windows\CurrentVersion\Internet Settings",
            "ProxyEnable",
        ) == Some(1)
        {
            if let Some(raw) = read_hkcu_string(
                r"Software\Microsoft\Windows\CurrentVersion\Internet Settings",
                "ProxyServer",
            ) {
                if let Some(selected) = parse_windows_proxy_server(&raw) {
                    return Some(selected);
                }
            }
        }
    }

    #[cfg(target_os = "macos")]
    {
        if let Ok(output) = Command::new("/usr/sbin/scutil").arg("--proxy").output() {
            if output.status.success() {
                let text = String::from_utf8_lossy(&output.stdout);
                if let Some(proxy) = parse_macos_scutil_proxy(&text) {
                    return Some(proxy);
                }
            }
        }
    }

    None
}

fn normalize_proxy_spec(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.contains("://") {
        trimmed.to_string()
    } else {
        format!("http://{trimmed}")
    }
}

#[cfg(any(target_os = "windows", test))]
fn parse_windows_proxy_server(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    if !trimmed.contains('=') {
        return Some(normalize_proxy_spec(trimmed));
    }
    let mut https_entry: Option<&str> = None;
    let mut http_entry: Option<&str> = None;
    let mut socks_entry: Option<&str> = None;
    for part in trimmed.split(';') {
        let Some((scheme, addr)) = part.split_once('=') else {
            continue;
        };
        let addr = addr.trim();
        if addr.is_empty() {
            continue;
        }
        match scheme.trim().to_ascii_lowercase().as_str() {
            "https" => https_entry = Some(addr),
            "http" => http_entry = Some(addr),
            "socks" => socks_entry = Some(addr),
            _ => {}
        }
    }
    if let Some(addr) = https_entry.or(http_entry) {
        return Some(normalize_proxy_spec(addr));
    }
    socks_entry.map(|addr| {
        if addr.contains("://") {
            addr.to_string()
        } else {
            format!("socks5://{addr}")
        }
    })
}

#[cfg(any(target_os = "macos", test))]
fn parse_macos_scutil_proxy(text: &str) -> Option<String> {
    let mut https_enable = false;
    let mut https_host: Option<String> = None;
    let mut https_port: Option<String> = None;
    let mut http_enable = false;
    let mut http_host: Option<String> = None;
    let mut http_port: Option<String> = None;

    for line in text.lines() {
        let Some((k, v)) = line.split_once(':') else {
            continue;
        };
        let key = k.trim();
        let val = v.trim();
        match key {
            "HTTPSEnable" => https_enable = val == "1",
            "HTTPSProxy" => https_host = Some(val.to_string()),
            "HTTPSPort" => https_port = Some(val.to_string()),
            "HTTPEnable" => http_enable = val == "1",
            "HTTPProxy" => http_host = Some(val.to_string()),
            "HTTPPort" => http_port = Some(val.to_string()),
            _ => {}
        }
    }

    if https_enable {
        if let (Some(h), Some(p)) = (https_host, https_port) {
            return Some(format!("http://{h}:{p}"));
        }
    }
    if http_enable {
        if let (Some(h), Some(p)) = (http_host, http_port) {
            return Some(format!("http://{h}:{p}"));
        }
    }
    None
}

fn build_http_agent(timeout: Duration) -> Result<ureq::Agent, String> {
    let tls_connector = native_tls::TlsConnector::new()
        .map_err(|e| format!("初始化系统 TLS 组件失败：{e}"))?;
    let mut builder = ureq::AgentBuilder::new()
        .tls_connector(std::sync::Arc::new(tls_connector))
        .timeout_connect(Duration::from_secs(12))
        .timeout_read(timeout)
        .redirects(0);
    if let Some(proxy_spec) = detect_system_https_proxy() {
        if let Ok(proxy) = ureq::Proxy::new(&proxy_spec) {
            builder = builder.proxy(proxy);
        }
    }
    Ok(builder.build())
}

fn fetch_bytes_with_trusted_redirects(
    initial_url: &str,
    allow_api_host: bool,
    accept_header: Option<&str>,
    timeout: Duration,
    max_bytes: usize,
    mut on_progress: Option<&mut dyn FnMut(f32)>,
) -> Result<Vec<u8>, String> {
    let initial_allowed = if allow_api_host {
        is_trusted_api_url(initial_url)
    } else {
        is_trusted_release_url(initial_url)
    };
    if !initial_allowed {
        return Err(format!("不受信任的更新地址：{initial_url}"));
    }

    let agent = build_http_agent(timeout)?;
    let user_agent = format!(
        "AntigravityUsageMonitor/{}",
        normalize_version(CURRENT_APP_VERSION)
    );
    let mut current_url = initial_url.to_string();

    for hop in 0..=MAX_REDIRECTS {
        let mut req = agent.get(&current_url).set("User-Agent", &user_agent);
        if let Some(accept) = accept_header {
            req = req.set("Accept", accept);
        }
        let resp = match req.call() {
            Ok(r) => r,
            Err(ureq::Error::Status(code, _)) => {
                return Err(format!("HTTP {code}"));
            }
            Err(ureq::Error::Transport(t)) => {
                return Err(format!("网络请求失败：{t}"));
            }
        };

        let status = resp.status();
        if matches!(status, 301 | 302 | 303 | 307 | 308) {
            if hop >= MAX_REDIRECTS {
                return Err("重定向次数过多".to_string());
            }
            let Some(location) = resp.header("location") else {
                return Err("服务器重定向响应缺少 Location".to_string());
            };
            if !is_trusted_redirect_url(location) {
                return Err(format!("已拦截不受信任的重定向地址：{location}"));
            }
            current_url = location.to_string();
            continue;
        }

        if !(200..300).contains(&status) {
            return Err(format!("HTTP {status}"));
        }

        let content_length = resp
            .header("content-length")
            .and_then(|v| v.parse::<u64>().ok())
            .filter(|&len| len > 0);
        if let Some(len) = content_length {
            if len as usize > max_bytes {
                return Err("更新文件体积超出安全上限".to_string());
            }
        }

        let mut reader = resp.into_reader();
        let mut out = Vec::with_capacity(
            content_length
                .map(|v| (v as usize).min(16 * 1024 * 1024))
                .unwrap_or(64 * 1024),
        );
        let mut buf = [0u8; 32 * 1024];
        let mut last_reported: f32 = -1.0;

        loop {
            let n = reader
                .read(&mut buf)
                .map_err(|e| format!("读取下载流失败：{e}"))?;
            if n == 0 {
                break;
            }
            if out.len().saturating_add(n) > max_bytes {
                return Err("更新文件体积超出安全上限".to_string());
            }
            out.extend_from_slice(&buf[..n]);
            if let (Some(total), Some(cb)) = (content_length, on_progress.as_deref_mut()) {
                let frac = (out.len() as f32 / total as f32).clamp(0.0, 1.0);
                if (frac - last_reported).abs() >= 0.015 || frac >= 0.999 {
                    last_reported = frac;
                    cb(frac);
                }
            }
        }

        if let Some(cb) = on_progress.as_deref_mut() {
            cb(1.0);
        }
        return Ok(out);
    }

    Err("重定向次数过多".to_string())
}

/// Checks GitHub Releases `/releases/latest` for a newer release matching the running platform.
pub fn check_latest_release() -> UpdateCheckResult {
    let target = detect_update_target();
    match fetch_bytes_with_trusted_redirects(
        DEFAULT_LATEST_RELEASE_API_URL,
        true,
        Some("application/vnd.github+json"),
        Duration::from_secs(18),
        MAX_API_BYTES,
        None,
    ) {
        Ok(bytes) => match decode_github_release(&bytes, CURRENT_APP_VERSION, &target) {
            Ok(result) => result,
            Err(err) => UpdateCheckResult::Failed(err),
        },
        Err(err) => UpdateCheckResult::Failed(err),
    }
}

fn make_staging_dir() -> Result<PathBuf, String> {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!("aum-update-{}-{nanos}", std::process::id()));
    std::fs::create_dir_all(&dir).map_err(|e| format!("创建临时目录失败：{e}"))?;
    Ok(dir)
}

/// Downloads the verified release asset, checks SHA-256 against `SHA256SUMS.txt` (fail-closed),
/// stages and validates the payload, and launches the detached OS-native swap/installer script.
/// On `Ok(())`, the caller MUST cleanly shut down background services and quit the current process.
pub fn download_verify_and_launch_update(
    info: &AppUpdateInfo,
    mut on_progress: impl FnMut(f32),
    mut on_installing: impl FnMut(),
) -> Result<(), String> {
    if !info.install_kind.supports_in_place_install() {
        return match &info.install_kind {
            UpdateInstallKind::ExternalManaged { hint_zh, .. } => Err(hint_zh.clone()),
            _ => Err("当前运行方式不支持原地更新，请前往 GitHub Releases 手动升级".to_string()),
        };
    }

    let Some(download_url) = info.download_url.as_deref() else {
        return Err("发布资产中未找到匹配当前平台架构的安装包".to_string());
    };
    let Some(asset_name) = info.asset_name.as_deref() else {
        return Err("缺少安装包文件名".to_string());
    };
    let Some(checksums_url) = info.checksums_url.as_deref() else {
        return Err("未找到有效的 SHA-256 校验和，已中止更新".to_string());
    };

    // 1. Download payload with streaming progress reporting.
    let payload = fetch_bytes_with_trusted_redirects(
        download_url,
        false,
        None,
        Duration::from_secs(180),
        MAX_PACKAGE_BYTES,
        Some(&mut on_progress),
    )?;
    if payload.is_empty() {
        return Err("下载的安装包为空".to_string());
    }

    // 2. Fetch SHA256SUMS.txt and verify fail-closed.
    let checksum_bytes = fetch_bytes_with_trusted_redirects(
        checksums_url,
        false,
        None,
        Duration::from_secs(20),
        MAX_CHECKSUM_BYTES,
        None,
    )?;
    let checksum_text = String::from_utf8(checksum_bytes)
        .map_err(|_| "校验和文件编码无效（非 UTF-8）".to_string())?;
    let require_name_match = !checksums_url.to_ascii_lowercase().ends_with(".sha256");
    let expected_sha = parse_sha256(&checksum_text, asset_name, require_name_match)
        .ok_or_else(|| format!("校验和文件中未找到 {asset_name} 的合法 SHA-256"))?;
    if !verify_sha256(&payload, &expected_sha) {
        return Err("安装包 SHA-256 校验失败，已中止更新".to_string());
    }

    on_installing();

    // 3. Dispatch platform-specific verification & detached relaunch swap.
    let staging_dir = make_staging_dir()?;
    let res = install_verified_payload(&staging_dir, &payload, asset_name, &info.install_kind);
    if res.is_err() {
        let _ = std::fs::remove_dir_all(&staging_dir);
    }
    res
}

#[cfg(target_os = "windows")]
fn ps_single_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "''"))
}

#[cfg(target_os = "windows")]
fn install_verified_payload(
    staging_dir: &Path,
    payload: &[u8],
    asset_name: &str,
    kind: &UpdateInstallKind,
) -> Result<(), String> {
    use std::os::windows::process::CommandExt;

    let current_exe =
        std::env::current_exe().map_err(|e| format!("无法获取当前程序路径：{e}"))?;
    let current_pid = std::process::id();
    let payload_path = staging_dir.join(asset_name);
    std::fs::write(&payload_path, payload).map_err(|e| format!("写入临时更新包失败：{e}"))?;

    let script_path = staging_dir.join("aum-apply-update.ps1");
    let script_body = match kind {
        UpdateInstallKind::WindowsPortableZip => {
            let unpack_dir = staging_dir.join("unpacked");
            std::fs::create_dir_all(&unpack_dir)
                .map_err(|e| format!("创建解压目录失败：{e}"))?;

            let tar_ok = Command::new("tar.exe")
                .args([
                    "-xf",
                    &payload_path.to_string_lossy(),
                    "-C",
                    &unpack_dir.to_string_lossy(),
                ])
                .creation_flags(CREATE_NO_WINDOW)
                .status()
                .is_ok_and(|s| s.success());

            if !tar_ok {
                let ps_expand = format!(
                    "Expand-Archive -LiteralPath {} -DestinationPath {} -Force",
                    ps_single_quote(&payload_path.to_string_lossy()),
                    ps_single_quote(&unpack_dir.to_string_lossy())
                );
                let ok = Command::new("powershell.exe")
                    .args(["-NoProfile", "-NonInteractive", "-Command", &ps_expand])
                    .creation_flags(CREATE_NO_WINDOW)
                    .status()
                    .is_ok_and(|s| s.success());
                if !ok {
                    return Err("解压便携更新包失败".to_string());
                }
            }

            let new_exe = find_file_recursive(&unpack_dir, "antigravity-usage-monitor.exe")
                .ok_or_else(|| "更新包内未找到 antigravity-usage-monitor.exe".to_string())?;
            let meta = std::fs::symlink_metadata(&new_exe)
                .map_err(|e| format!("读取更新文件属性失败：{e}"))?;
            if !meta.file_type().is_file() {
                return Err("更新包结构异常（检测到非法链接），已中止更新".to_string());
            }
            let header = std::fs::read(&new_exe)
                .map_err(|e| format!("读取新版可执行文件失败：{e}"))?;
            if header.len() < 64 || &header[0..2] != b"MZ" {
                return Err("更新包内可执行文件格式无效，已中止更新".to_string());
            }

            let backup_exe = current_exe.with_extension("exe.bak");
            format!(
                r#"$ErrorActionPreference = 'Stop'
$pidToWait = {current_pid}
$target = {target}
$source = {source}
$backup = {backup}
$staging = {staging}

for ($i = 0; $i -lt 150; $i++) {{
    if (-not (Get-Process -Id $pidToWait -ErrorAction SilentlyContinue)) {{ break }}
    Start-Sleep -Milliseconds 200
}}
Start-Sleep -Milliseconds 300

try {{
    if (Test-Path -LiteralPath $backup) {{ Remove-Item -LiteralPath $backup -Force -ErrorAction SilentlyContinue }}
    Move-Item -LiteralPath $target -Destination $backup -Force
    Copy-Item -LiteralPath $source -Destination $target -Force
    Remove-Item -LiteralPath $backup -Force -ErrorAction SilentlyContinue
}} catch {{
    if ((Test-Path -LiteralPath $backup) -and (-not (Test-Path -LiteralPath $target))) {{
        Move-Item -LiteralPath $backup -Destination $target -Force -ErrorAction SilentlyContinue
    }}
    exit 1
}}

Start-Process -FilePath $target
Start-Sleep -Milliseconds 500
Remove-Item -LiteralPath $staging -Recurse -Force -ErrorAction SilentlyContinue
"#,
                target = ps_single_quote(&current_exe.to_string_lossy()),
                source = ps_single_quote(&new_exe.to_string_lossy()),
                backup = ps_single_quote(&backup_exe.to_string_lossy()),
                staging = ps_single_quote(&staging_dir.to_string_lossy()),
            )
        }
        UpdateInstallKind::WindowsNsisInstaller => {
            if payload.len() < 64 || &payload[0..2] != b"MZ" {
                return Err("NSIS 安装包格式无效，已中止更新".to_string());
            }
            format!(
                r#"$ErrorActionPreference = 'SilentlyContinue'
$pidToWait = {current_pid}
$installer = {installer}
$target = {target}
$staging = {staging}

for ($i = 0; $i -lt 150; $i++) {{
    if (-not (Get-Process -Id $pidToWait -ErrorAction SilentlyContinue)) {{ break }}
    Start-Sleep -Milliseconds 200
}}
Start-Sleep -Milliseconds 300

Start-Process -FilePath $installer -ArgumentList '/S' -Wait
if (Test-Path -LiteralPath $target) {{
    Start-Process -FilePath $target
}}
Start-Sleep -Milliseconds 500
Remove-Item -LiteralPath $staging -Recurse -Force -ErrorAction SilentlyContinue
"#,
                installer = ps_single_quote(&payload_path.to_string_lossy()),
                target = ps_single_quote(&current_exe.to_string_lossy()),
                staging = ps_single_quote(&staging_dir.to_string_lossy()),
            )
        }
        UpdateInstallKind::WindowsMsiInstaller => {
            let default_msi_exe = std::env::var_os("LOCALAPPDATA")
                .map(|d| PathBuf::from(d).join("AntigravityUsageMonitor").join("antigravity-usage-monitor.exe"))
                .unwrap_or_else(|| current_exe.clone());
            format!(
                r#"$ErrorActionPreference = 'SilentlyContinue'
$pidToWait = {current_pid}
$msi = {msi}
$target = {target}
$staging = {staging}

for ($i = 0; $i -lt 150; $i++) {{
    if (-not (Get-Process -Id $pidToWait -ErrorAction SilentlyContinue)) {{ break }}
    Start-Sleep -Milliseconds 200
}}
Start-Sleep -Milliseconds 300

Start-Process -FilePath 'msiexec.exe' -ArgumentList '/i', "`"$msi`"", '/qb!' -Wait
if (Test-Path -LiteralPath $target) {{
    Start-Process -FilePath $target
}}
Start-Sleep -Milliseconds 500
Remove-Item -LiteralPath $staging -Recurse -Force -ErrorAction SilentlyContinue
"#,
                msi = ps_single_quote(&payload_path.to_string_lossy()),
                target = ps_single_quote(&default_msi_exe.to_string_lossy()),
                staging = ps_single_quote(&staging_dir.to_string_lossy()),
            )
        }
        _ => return Err("当前安装形态不支持 Windows 自动更新".to_string()),
    };

    std::fs::write(&script_path, script_body.as_bytes())
        .map_err(|e| format!("写入更新脚本失败：{e}"))?;

    Command::new("powershell.exe")
        .args([
            "-NoProfile",
            "-NonInteractive",
            "-ExecutionPolicy",
            "Bypass",
            "-WindowStyle",
            "Hidden",
            "-File",
            &script_path.to_string_lossy(),
        ])
        .creation_flags(CREATE_NO_WINDOW)
        .spawn()
        .map_err(|e| format!("启动更新重启脚本失败：{e}"))?;

    Ok(())
}

#[cfg(target_os = "macos")]
fn sh_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
}

#[cfg(target_os = "macos")]
fn install_verified_payload(
    staging_dir: &Path,
    payload: &[u8],
    asset_name: &str,
    _kind: &UpdateInstallKind,
) -> Result<(), String> {
    use std::os::unix::fs::PermissionsExt;

    let current_exe =
        std::env::current_exe().map_err(|e| format!("无法获取当前程序路径：{e}"))?;
    let target_app = enclosing_macos_app_bundle(&current_exe)
        .ok_or_else(|| "当前非 .app 应用包运行态，请前往 GitHub 下载或使用 Homebrew 升级".to_string())?;
    let zip_path = staging_dir.join(asset_name);
    std::fs::write(&zip_path, payload).map_err(|e| format!("写入更新压缩包失败：{e}"))?;

    let unpack_dir = staging_dir.join("unpacked");
    std::fs::create_dir_all(&unpack_dir).map_err(|e| format!("创建解压目录失败：{e}"))?;

    let ditto = Command::new("/usr/bin/ditto")
        .args([
            "-x",
            "-k",
            &zip_path.to_string_lossy(),
            &unpack_dir.to_string_lossy(),
        ])
        .status()
        .map_err(|e| format!("调用 ditto 解压失败：{e}"))?;
    if !ditto.success() {
        return Err(format!("解压安装包失败（退出码 {:?}）", ditto.code()));
    }

    let entries =
        std::fs::read_dir(&unpack_dir).map_err(|e| format!("读取解压目录失败：{e}"))?;
    let mut found_app: Option<PathBuf> = None;
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().and_then(|s| s.to_str()) == Some("app") {
            found_app = Some(path);
            break;
        }
    }
    let app_bundle = found_app.ok_or_else(|| "安装包内未找到 .app 文件".to_string())?;

    // Reject symlinks on .app, Contents, and Contents/Info.plist (parity with UpdateInstaller.swift).
    let app_meta = std::fs::symlink_metadata(&app_bundle)
        .map_err(|_| "安装包结构异常，已中止更新".to_string())?;
    if !app_meta.file_type().is_dir() {
        return Err("安装包结构异常（检测到非法符号链接），已中止更新".to_string());
    }
    let contents_dir = app_bundle.join("Contents");
    let contents_meta = std::fs::symlink_metadata(&contents_dir)
        .map_err(|_| "安装包结构异常，已中止更新".to_string())?;
    if !contents_meta.file_type().is_dir() {
        return Err("安装包结构异常（检测到非法符号链接），已中止更新".to_string());
    }
    let plist_path = contents_dir.join("Info.plist");
    let plist_meta = std::fs::symlink_metadata(&plist_path)
        .map_err(|_| "安装包缺少 Info.plist，已中止更新".to_string())?;
    if !plist_meta.file_type().is_file() {
        return Err("安装包结构异常（Info.plist 非普通文件），已中止更新".to_string());
    }
    let plist_text =
        std::fs::read_to_string(&plist_path).map_err(|_| "无法读取安装包 Info.plist".to_string())?;
    if !plist_text.contains("com.cassian.antigravity-usage-monitor") {
        return Err("安装包 Bundle Identifier 不匹配，已中止更新".to_string());
    }

    let codesign = Command::new("/usr/bin/codesign")
        .args(["--verify", "--deep", "--strict", &app_bundle.to_string_lossy()])
        .output()
        .map_err(|e| format!("执行 codesign 校验失败：{e}"))?;
    if !codesign.status.success() {
        let detail = String::from_utf8_lossy(&codesign.stderr).trim().to_string();
        return Err(format!("安装包代码签名校验未通过：{detail}"));
    }

    let pid = std::process::id();
    let token = format!(
        "{}-{}",
        pid,
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis()
    );
    let target_str = target_app.to_string_lossy().to_string();
    let new_target = format!("{target_str}.new-{token}");
    let bak_target = format!("{target_str}.bak-{token}");

    let script = format!(
        r#"#!/bin/zsh
set -euo pipefail
PID={pid}
TARGET={target}
SOURCE={source}
STAGING_ROOT={staging}
NEW_TARGET={new_target}
BAK_TARGET={bak_target}

rollback_and_cleanup() {{
  if [[ -e "$BAK_TARGET" && ! -e "$TARGET" ]]; then
    /bin/mv "$BAK_TARGET" "$TARGET" || true
  fi
  /bin/rm -rf "$NEW_TARGET" "$STAGING_ROOT" || true
  /bin/rm -f "$0" || true
}}
trap rollback_and_cleanup ERR

WAITED=0
while /bin/kill -0 "$PID" 2>/dev/null; do
  if (( WAITED >= 150 )); then
    /bin/rm -rf "$STAGING_ROOT" || true
    /bin/rm -f "$0" || true
    exit 1
  fi
  /bin/sleep 0.2
  WAITED=$((WAITED + 1))
done

/bin/rm -rf "$NEW_TARGET" "$BAK_TARGET"
/usr/bin/ditto "$SOURCE" "$NEW_TARGET"
/usr/bin/xattr -dr com.apple.quarantine "$NEW_TARGET" 2>/dev/null || true

/bin/mv "$TARGET" "$BAK_TARGET"
/bin/mv "$NEW_TARGET" "$TARGET"

trap - ERR
/bin/rm -rf "$BAK_TARGET" "$STAGING_ROOT" || true
/usr/bin/open "$TARGET" || true
/bin/rm -f "$0" || true
"#,
        target = sh_quote(&target_str),
        source = sh_quote(&app_bundle.to_string_lossy()),
        staging = sh_quote(&staging_dir.to_string_lossy()),
        new_target = sh_quote(&new_target),
        bak_target = sh_quote(&bak_target),
    );

    let script_path = std::env::temp_dir().join(format!("aum-relaunch-{token}.zsh"));
    std::fs::write(&script_path, script.as_bytes())
        .map_err(|e| format!("写入重启脚本失败：{e}"))?;
    let _ = std::fs::set_permissions(&script_path, std::fs::Permissions::from_mode(0o700));

    let runner = Command::new("/bin/zsh")
        .args([
            "-c",
            &format!("nohup /bin/zsh {} >/dev/null 2>&1 &", sh_quote(&script_path.to_string_lossy())),
        ])
        .status()
        .map_err(|e| format!("启动重启脚本失败：{e}"))?;
    if !runner.success() {
        let _ = std::fs::remove_file(&script_path);
        return Err("启动安装重启脚本失败".to_string());
    }
    Ok(())
}

#[cfg(target_os = "linux")]
fn sh_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
}

#[cfg(target_os = "linux")]
fn install_verified_payload(
    staging_dir: &Path,
    payload: &[u8],
    asset_name: &str,
    kind: &UpdateInstallKind,
) -> Result<(), String> {
    use std::os::unix::fs::PermissionsExt;

    let payload_path = staging_dir.join(asset_name);
    std::fs::write(&payload_path, payload).map_err(|e| format!("写入更新包失败：{e}"))?;

    let (target_path, source_bin) = match kind {
        UpdateInstallKind::LinuxAppImage => {
            let appimage_env = std::env::var("APPIMAGE")
                .map_err(|_| "未检测到 APPIMAGE 运行路径".to_string())?;
            if payload.len() < 4 || &payload[0..4] != b"\x7fELF" {
                return Err("AppImage 文件头校验失败，已中止更新".to_string());
            }
            std::fs::set_permissions(&payload_path, std::fs::Permissions::from_mode(0o755))
                .map_err(|e| format!("设置 AppImage 可执行权限失败：{e}"))?;
            (PathBuf::from(appimage_env), payload_path)
        }
        UpdateInstallKind::LinuxTarball => {
            let target_exe =
                std::env::current_exe().map_err(|e| format!("无法获取当前程序路径：{e}"))?;
            let unpack_dir = staging_dir.join("unpacked");
            std::fs::create_dir_all(&unpack_dir)
                .map_err(|e| format!("创建解压目录失败：{e}"))?;
            let status = Command::new("tar")
                .args([
                    "-xzf",
                    &payload_path.to_string_lossy(),
                    "-C",
                    &unpack_dir.to_string_lossy(),
                ])
                .status()
                .map_err(|e| format!("调用 tar 解压失败：{e}"))?;
            if !status.success() {
                return Err(format!("解压 .tar.gz 失败（退出码 {:?}）", status.code()));
            }
            let bin = find_file_recursive(&unpack_dir, "antigravity-usage-monitor")
                .ok_or_else(|| "更新包内未找到 antigravity-usage-monitor 可执行文件".to_string())?;
            let meta = std::fs::symlink_metadata(&bin)
                .map_err(|e| format!("读取更新文件属性失败：{e}"))?;
            if !meta.file_type().is_file() {
                return Err("更新包结构异常（检测到非法符号链接），已中止更新".to_string());
            }
            let bytes = std::fs::read(&bin).map_err(|e| format!("读取新版可执行文件失败：{e}"))?;
            if bytes.len() < 4 || &bytes[0..4] != b"\x7fELF" {
                return Err("更新包内可执行文件格式无效（非 ELF），已中止更新".to_string());
            }
            std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755))
                .map_err(|e| format!("设置可执行权限失败：{e}"))?;
            (target_exe, bin)
        }
        _ => return Err("当前 Linux 安装方式不支持原地替换".to_string()),
    };

    let pid = std::process::id();
    let token = format!(
        "{}-{}",
        pid,
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis()
    );
    let target_str = target_path.to_string_lossy().to_string();
    let new_target = format!("{target_str}.new-{token}");
    let bak_target = format!("{target_str}.bak-{token}");

    let script = format!(
        r#"#!/bin/sh
set -eu
PID={pid}
TARGET={target}
SOURCE={source}
STAGING_ROOT={staging}
NEW_TARGET={new_target}
BAK_TARGET={bak_target}

WAITED=0
while kill -0 "$PID" 2>/dev/null; do
  if [ "$WAITED" -ge 150 ]; then
    rm -rf "$STAGING_ROOT" "$0" || true
    exit 1
  fi
  sleep 0.2
  WAITED=$((WAITED + 1))
done

rm -f "$NEW_TARGET" "$BAK_TARGET"
cp -f "$SOURCE" "$NEW_TARGET"
chmod 755 "$NEW_TARGET"
mv -f "$TARGET" "$BAK_TARGET"
if ! mv -f "$NEW_TARGET" "$TARGET"; then
  mv -f "$BAK_TARGET" "$TARGET" || true
  rm -rf "$NEW_TARGET" "$STAGING_ROOT" "$0" || true
  exit 1
fi

rm -rf "$BAK_TARGET" "$STAGING_ROOT" || true
nohup "$TARGET" >/dev/null 2>&1 &
rm -f "$0" || true
"#,
        target = sh_quote(&target_str),
        source = sh_quote(&source_bin.to_string_lossy()),
        staging = sh_quote(&staging_dir.to_string_lossy()),
        new_target = sh_quote(&new_target),
        bak_target = sh_quote(&bak_target),
    );

    let script_path = std::env::temp_dir().join(format!("aum-relaunch-{token}.sh"));
    std::fs::write(&script_path, script.as_bytes())
        .map_err(|e| format!("写入更新脚本失败：{e}"))?;
    let _ = std::fs::set_permissions(&script_path, std::fs::Permissions::from_mode(0o700));

    let runner = Command::new("/bin/sh")
        .args([
            "-c",
            &format!("nohup /bin/sh {} >/dev/null 2>&1 &", sh_quote(&script_path.to_string_lossy())),
        ])
        .status()
        .map_err(|e| format!("启动更新重启脚本失败：{e}"))?;
    if !runner.success() {
        let _ = std::fs::remove_file(&script_path);
        return Err("启动安装重启脚本失败".to_string());
    }
    Ok(())
}

#[cfg(not(any(target_os = "windows", target_os = "macos", target_os = "linux")))]
fn install_verified_payload(
    _staging_dir: &Path,
    _payload: &[u8],
    _asset_name: &str,
    _kind: &UpdateInstallKind,
) -> Result<(), String> {
    Err("当前操作系统暂不支持自动安装更新".to_string())
}

#[cfg(any(target_os = "windows", target_os = "linux"))]
fn find_file_recursive(root: &Path, expected_name: &str) -> Option<PathBuf> {
    let entries = std::fs::read_dir(root).ok()?;
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_file()
            && path
                .file_name()
                .and_then(|s| s.to_str())
                .is_some_and(|n| n.eq_ignore_ascii_case(expected_name))
        {
            return Some(path);
        }
        if path.is_dir() {
            if let Some(found) = find_file_recursive(&path, expected_name) {
                return Some(found);
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_proxy_parser_handles_plain_and_scheme_lists() {
        assert_eq!(
            parse_windows_proxy_server("127.0.0.1:7890"),
            Some("http://127.0.0.1:7890".to_string())
        );
        assert_eq!(
            parse_windows_proxy_server("http=127.0.0.1:8080;https=127.0.0.1:7890"),
            Some("http://127.0.0.1:7890".to_string())
        );
        assert_eq!(
            parse_windows_proxy_server("socks=127.0.0.1:1080"),
            Some("socks5://127.0.0.1:1080".to_string())
        );
        assert_eq!(parse_windows_proxy_server("   "), None);
    }

    #[test]
    fn macos_scutil_proxy_parser_handles_https_and_http() {
        let sample = r#"
<dictionary> {
  HTTPEnable : 1
  HTTPPort : 7890
  HTTPProxy : 127.0.0.1
  HTTPSEnable : 1
  HTTPSPort : 7891
  HTTPSProxy : 127.0.0.1
}
"#;
        assert_eq!(
            parse_macos_scutil_proxy(sample),
            Some("http://127.0.0.1:7891".to_string())
        );
    }
}
