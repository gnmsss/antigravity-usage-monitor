use std::process::Command;
use std::time::Duration;

use usage_core::{
    CURRENT_APP_VERSION, HubConnectionConfig, HubGroupSnapshot, HubGuardPolicy,
    HubMemberProbeResponse, HubSyncRequest, normalize_version, sha256_hex, validate_hub_server_url,
};

#[cfg(target_os = "windows")]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// Stable privacy-safe device fingerprint (`dev_<16 hex>`), derived from OS/user/host via SHA-256.
/// Never transmits raw hostnames or OS usernames.
pub fn stable_device_id() -> String {
    let host = std::env::var("COMPUTERNAME")
        .or_else(|_| std::env::var("HOSTNAME"))
        .unwrap_or_else(|_| "host".to_string());
    let user = std::env::var("USERNAME")
        .or_else(|_| std::env::var("USER"))
        .unwrap_or_else(|_| "user".to_string());
    let seed = format!(
        "aum-device-v1|{}|{}|{}|{}",
        std::env::consts::OS,
        std::env::consts::ARCH,
        host.trim().to_ascii_lowercase(),
        user.trim().to_ascii_lowercase()
    );
    let hex = sha256_hex(seed.as_bytes());
    format!("dev_{}", &hex[..16])
}

fn is_local_or_lan_url(url: &str) -> bool {
    let stripped = url
        .trim()
        .strip_prefix("https://")
        .or_else(|| url.trim().strip_prefix("http://"))
        .unwrap_or("");
    let host = stripped
        .split(['/', '?', '#'])
        .next()
        .unwrap_or("")
        .split(':')
        .next()
        .unwrap_or("")
        .to_ascii_lowercase();
    if host == "localhost"
        || host == "127.0.0.1"
        || host == "::1"
        || host.ends_with(".local")
        || host.ends_with(".lan")
    {
        return true;
    }
    let parts: Vec<u8> = host
        .split('.')
        .filter_map(|p| p.parse::<u8>().ok())
        .collect();
    if parts.len() == 4 {
        return parts[0] == 10
            || parts[0] == 127
            || (parts[0] == 192 && parts[1] == 168)
            || (parts[0] == 172 && (16..=31).contains(&parts[1]));
    }
    false
}

fn build_hub_http_agent(server_url: &str, timeout: Duration) -> Result<ureq::Agent, String> {
    let tls_connector = native_tls::TlsConnector::new()
        .map_err(|e| format!("初始化系统 TLS 失败：{e}"))?;
    let mut builder = ureq::AgentBuilder::new()
        .tls_connector(std::sync::Arc::new(tls_connector))
        .timeout_connect(Duration::from_secs(10))
        .timeout_read(timeout)
        .redirects(3);

    // Bypass system proxy for localhost / LAN NAS deployments so local Docker hubs work
    // seamlessly even when Clash / V2Ray system proxy is enabled.
    if !is_local_or_lan_url(server_url) {
        if let Some(proxy_spec) = crate::updater::detect_system_https_proxy() {
            if let Ok(proxy) = ureq::Proxy::new(&proxy_spec) {
                builder = builder.proxy(proxy);
            }
        }
    }

    Ok(builder.build())
}

fn extract_http_error(err: ureq::Error) -> String {
    match err {
        ureq::Error::Status(code, resp) => {
            if let Ok(text) = resp.into_string() {
                if let Ok(val) = serde_json::from_str::<serde_json::Value>(&text) {
                    if let Some(msg) = val.get("error").and_then(|v| v.as_str()) {
                        return format!("HTTP {code}：{msg}");
                    }
                }
            }
            format!("HTTP {code}")
        }
        ureq::Error::Transport(t) => format!("连接 Hub 失败：{t}"),
    }
}

/// Probes `GET /api/v1/member/me` to verify server reachability, bearer token, group mode, and
/// fetch the initial group snapshot.
pub fn probe_hub_member(server_url: &str, token: &str) -> Result<HubMemberProbeResponse, String> {
    let clean_url = validate_hub_server_url(server_url)?;
    let clean_token = token.trim();
    if clean_token.is_empty() {
        return Err("访问密钥（Token）不能为空".to_string());
    }
    let endpoint = format!("{clean_url}/api/v1/member/me");
    let agent = build_hub_http_agent(&clean_url, Duration::from_secs(15))?;
    let ua = format!(
        "AntigravityUsageMonitor/{}",
        normalize_version(CURRENT_APP_VERSION)
    );

    let resp = agent
        .get(&endpoint)
        .set("User-Agent", &ua)
        .set("Authorization", &format!("Bearer {clean_token}"))
        .call()
        .map_err(extract_http_error)?;

    let body = resp
        .into_string()
        .map_err(|e| format!("读取 Hub 响应失败：{e}"))?;
    serde_json::from_str::<HubMemberProbeResponse>(&body)
        .map_err(|e| format!("解析 Hub 成员响应失败：{e}"))
}

/// Single-request bidirectional sync (`POST /api/v1/sync`): uploads pure numeric buckets +
/// official quota summary, and receives the updated full group snapshot in the same response.
/// Returns `(snapshot, pretty_sent_payload_json)` so users can audit the exact JSON sent.
pub fn sync_hub_connection(
    conn: &HubConnectionConfig,
    req: &HubSyncRequest,
) -> Result<(HubGroupSnapshot, String), String> {
    let clean_url = validate_hub_server_url(&conn.server_url)?;
    let endpoint = format!("{clean_url}/api/v1/sync");
    let agent = build_hub_http_agent(&clean_url, Duration::from_secs(18))?;
    let ua = format!(
        "AntigravityUsageMonitor/{}",
        normalize_version(CURRENT_APP_VERSION)
    );

    let pretty_payload =
        serde_json::to_string_pretty(req).map_err(|e| format!("序列化上报数据失败：{e}"))?;
    let wire_payload =
        serde_json::to_string(req).map_err(|e| format!("序列化上报数据失败：{e}"))?;

    let resp = agent
        .post(&endpoint)
        .set("User-Agent", &ua)
        .set("Content-Type", "application/json; charset=utf-8")
        .set("Authorization", &format!("Bearer {}", conn.token.trim()))
        .send_string(&wire_payload)
        .map_err(extract_http_error)?;

    let body = resp
        .into_string()
        .map_err(|e| format!("读取 Hub 同步结果失败：{e}"))?;
    let snapshot: HubGroupSnapshot =
        serde_json::from_str(&body).map_err(|e| format!("解析 Hub 群组快照失败：{e}"))?;
    Ok((snapshot, pretty_payload))
}

/// Fast live guard policy check (`POST /api/v1/guard`, 2.5s timeout) used by `--family-guard`
/// so an admin unlock or quota adjustment takes effect immediately on the very next message.
pub fn fetch_hub_guard_policy(conn: &HubConnectionConfig) -> Result<Option<HubGuardPolicy>, String> {
    let clean_url = validate_hub_server_url(&conn.server_url)?;
    let endpoint = format!("{clean_url}/api/v1/guard");
    let agent = build_hub_http_agent(&clean_url, Duration::from_millis(2500))?;
    let ua = format!(
        "AntigravityUsageMonitor/{}",
        normalize_version(CURRENT_APP_VERSION)
    );
    let resp = agent
        .post(&endpoint)
        .set("User-Agent", &ua)
        .set("Content-Type", "application/json; charset=utf-8")
        .set("Authorization", &format!("Bearer {}", conn.token.trim()))
        .send_string("{}")
        .map_err(extract_http_error)?;
    let body = resp
        .into_string()
        .map_err(|e| format!("读取拦截策略失败：{e}"))?;
    let val: serde_json::Value =
        serde_json::from_str(&body).map_err(|e| format!("解析拦截策略失败：{e}"))?;
    let Some(gp) = val.get("guardPolicy") else {
        return Ok(None);
    };
    if gp.is_null() {
        return Ok(None);
    }
    serde_json::from_value::<HubGuardPolicy>(gp.clone())
        .map(Some)
        .map_err(|e| format!("解析拦截策略失败：{e}"))
}

/// Opens a validated Hub Web Dashboard URL (supports `https://` and local/LAN `http://`).
pub fn open_hub_dashboard_url(server_url: &str) -> Result<(), String> {
    let clean = validate_hub_server_url(server_url)?;

    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        Command::new("rundll32.exe")
            .args(["url.dll,FileProtocolHandler", &clean])
            .creation_flags(CREATE_NO_WINDOW)
            .spawn()
            .map_err(|e| format!("无法打开浏览器：{e}"))?;
        Ok(())
    }

    #[cfg(target_os = "macos")]
    {
        Command::new("/usr/bin/open")
            .arg(&clean)
            .spawn()
            .map_err(|e| format!("无法打开浏览器：{e}"))?;
        Ok(())
    }

    #[cfg(target_os = "linux")]
    {
        Command::new("xdg-open")
            .arg(&clean)
            .spawn()
            .map_err(|e| format!("无法打开浏览器：{e}"))?;
        Ok(())
    }

    #[cfg(not(any(target_os = "windows", target_os = "macos", target_os = "linux")))]
    {
        let _ = clean;
        Err("当前系统暂不支持打开浏览器".to_string())
    }
}
