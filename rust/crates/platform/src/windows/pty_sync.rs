use std::ffi::c_void;
use std::fs;
use std::path::{Path, PathBuf};
use std::thread;
use std::time::{Duration, Instant, SystemTime};

use usage_core::quota::RawStatusLineSnapshot;
use usage_core::{
    SilentSyncOutcome, classify_auth_probe_failure, persist_captured_snapshot,
    write_merged_probe_settings,
};
use windows::Win32::Foundation::{CloseHandle, HANDLE, WAIT_OBJECT_0};
use windows::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
    JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation,
    SetInformationJobObject,
};
use windows::Win32::System::Threading::{
    CREATE_NEW_CONSOLE, CREATE_SUSPENDED, CREATE_UNICODE_ENVIRONMENT, CreateProcessW,
    PROCESS_INFORMATION, ResumeThread, STARTF_USESHOWWINDOW, STARTUPINFOW, WaitForSingleObject,
};
use windows::Win32::UI::WindowsAndMessaging::SW_HIDE;
use windows::core::{PCWSTR, PWSTR};

const TEMP_DIR_PREFIX: &str = "agy-silent-sync-";

/// Locates the official `agy.exe` (or `agy`) CLI binary on Windows without invoking any shell.
pub fn locate_agy_binary() -> Option<PathBuf> {
    let mut candidates: Vec<PathBuf> = Vec::new();

    if let Ok(local_app) = std::env::var("LOCALAPPDATA") {
        let base = PathBuf::from(&local_app);
        candidates.push(base.join("agy").join("bin").join("agy.exe"));
        candidates.push(
            base.join("Programs")
                .join("Antigravity")
                .join("resources")
                .join("app")
                .join("bin")
                .join("agy.exe"),
        );
    }
    if let Ok(profile) = std::env::var("USERPROFILE") {
        let base = PathBuf::from(&profile);
        candidates.push(base.join(".local").join("bin").join("agy.exe"));
        candidates.push(base.join("scoop").join("shims").join("agy.exe"));
    }
    if let Ok(appdata) = std::env::var("APPDATA") {
        let npm = PathBuf::from(&appdata).join("npm");
        candidates.push(npm.join("agy.exe"));
        candidates.push(npm.join("agy.cmd"));
    }
    if let Ok(path_env) = std::env::var("PATH") {
        for dir in std::env::split_paths(&path_env) {
            candidates.push(dir.join("agy.exe"));
            candidates.push(dir.join("agy.cmd"));
        }
    }

    for cand in candidates {
        if cand.is_file() {
            return Some(cand);
        }
    }
    None
}

/// Cleans stale `%TEMP%\agy-silent-sync-*` directories older than 1 hour.
pub fn sweep_stale_sync_temp_dirs() {
    let temp_root = std::env::temp_dir();
    let Ok(entries) = fs::read_dir(&temp_root) else {
        return;
    };
    let now = SystemTime::now();
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(name_str) = name.to_str() else {
            continue;
        };
        if !name_str.starts_with(TEMP_DIR_PREFIX) {
            continue;
        }
        let Ok(meta) = entry.metadata() else {
            continue;
        };
        if !meta.is_dir() {
            continue;
        }
        let is_old = meta
            .modified()
            .ok()
            .and_then(|m| now.duration_since(m).ok())
            .is_some_and(|age| age > Duration::from_secs(3600));
        if is_old {
            let _ = fs::remove_dir_all(entry.path());
        }
    }
}

fn quote_win_arg(s: &str) -> String {
    if !s.is_empty() && !s.contains([' ', '\t', '"']) {
        return s.to_string();
    }
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    let mut backslashes = 0usize;
    for ch in s.chars() {
        if ch == '\\' {
            backslashes += 1;
        } else if ch == '"' {
            for _ in 0..(backslashes * 2 + 1) {
                out.push('\\');
            }
            out.push('"');
            backslashes = 0;
        } else {
            for _ in 0..backslashes {
                out.push('\\');
            }
            backslashes = 0;
            out.push(ch);
        }
    }
    for _ in 0..(backslashes * 2) {
        out.push('\\');
    }
    out.push('"');
    out
}

fn to_wide_null(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

struct OwnedHandle(HANDLE);

impl Drop for OwnedHandle {
    fn drop(&mut self) {
        if !self.0.is_invalid() && !self.0.0.is_null() {
            unsafe {
                let _ = CloseHandle(self.0);
            }
        }
    }
}

/// Runs `agy.exe --settings <tempMergedSettings> --log-file <tempLog>` inside a hidden
/// native Windows console (`CREATE_NEW_CONSOLE` + `SW_HIDE`) attached to a
/// `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE` Job Object.
///
/// Using a hidden native `conhost` console avoids ConPTY VT capability-query stalls
/// (`TERM=xterm` OSC 11 / DSR blocks) while remaining 100% invisible (zero window flash,
/// zero taskbar icon). Kernel Job Object guarantees zero orphan `agy.exe` or grandchild
/// processes even if the parent crashes. Never mutates the user's real `settings.json`.
pub fn run_silent_agy_sync(
    snapshot_path: &Path,
    user_settings_path: &Path,
    app_executable: &Path,
    timeout: Duration,
) -> SilentSyncOutcome {
    let Some(agy_bin) = locate_agy_binary() else {
        return SilentSyncOutcome::CliNotFound;
    };

    let unique = format!(
        "{TEMP_DIR_PREFIX}{}-{}",
        std::process::id(),
        SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0)
    );
    let temp_dir = std::env::temp_dir().join(unique);
    if let Err(err) = fs::create_dir_all(&temp_dir) {
        return SilentSyncOutcome::Failed(format!("无法创建临时同步目录：{err}"));
    }

    let debug_sync = std::env::var_os("AUM_SYNC_DEBUG").is_some();
    let result = run_silent_sync_in_temp_dir(
        &agy_bin,
        snapshot_path,
        user_settings_path,
        app_executable,
        &temp_dir,
        timeout,
        debug_sync,
    );

    if !debug_sync {
        let _ = fs::remove_dir_all(&temp_dir);
    } else {
        eprintln!("[AUM_SYNC_DEBUG] preserved temp_dir: {}", temp_dir.display());
    }
    result
}

fn run_silent_sync_in_temp_dir(
    agy_bin: &Path,
    snapshot_path: &Path,
    user_settings_path: &Path,
    app_executable: &Path,
    temp_dir: &Path,
    timeout: Duration,
    debug_sync: bool,
) -> SilentSyncOutcome {
    let probe_json_path = temp_dir.join("probe.json");
    let probe_log_path = temp_dir.join("probe.log");

    let merged_settings_path = match write_merged_probe_settings(
        user_settings_path,
        &probe_json_path,
        app_executable,
        temp_dir,
    ) {
        Ok(p) => p,
        Err(err) => return SilentSyncOutcome::Failed(err),
    };

    // 1. Create Job Object with KILL_ON_JOB_CLOSE so closing it tears down the entire process tree
    //    (agy.exe + hidden conhost.exe + probe.cmd + any grandchildren) atomically.
    let job = unsafe {
        let Ok(hjob) = CreateJobObjectW(None, PCWSTR::null()) else {
            return SilentSyncOutcome::Failed("创建 Win32 Job Object 失败".to_string());
        };
        let mut info = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
        info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        if SetInformationJobObject(
            hjob,
            JobObjectExtendedLimitInformation,
            &info as *const _ as *const c_void,
            std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
        )
        .is_err()
        {
            let _ = CloseHandle(hjob);
            return SilentSyncOutcome::Failed("配置 Job Object 失败".to_string());
        }
        OwnedHandle(hjob)
    };

    let cmdline = if agy_bin
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("cmd") || ext.eq_ignore_ascii_case("bat"))
    {
        format!(
            "cmd.exe /C {} --settings {} --log-file {}",
            quote_win_arg(&agy_bin.to_string_lossy()),
            quote_win_arg(&merged_settings_path.to_string_lossy()),
            quote_win_arg(&probe_log_path.to_string_lossy())
        )
    } else {
        format!(
            "{} --settings {} --log-file {}",
            quote_win_arg(&agy_bin.to_string_lossy()),
            quote_win_arg(&merged_settings_path.to_string_lossy()),
            quote_win_arg(&probe_log_path.to_string_lossy())
        )
    };
    let mut cmdline_w = to_wide_null(&cmdline);
    let cwd_w = to_wide_null(&temp_dir.to_string_lossy());

    // 2. Configure hidden native console startup info (zero visible window, zero taskbar flash).
    let mut si = STARTUPINFOW::default();
    si.cb = std::mem::size_of::<STARTUPINFOW>() as u32;
    si.dwFlags = STARTF_USESHOWWINDOW;
    si.wShowWindow = SW_HIDE.0 as u16;

    // 3. Build a clean Unicode environment block:
    //    - Omit `TERM` so `agy.exe` detects native `conhost` and skips blocking VT queries.
    //    - Omit synthetic loopback `SSH_CONNECTION=127.0.0.1 0 127.0.0.1 0` injected by some
    //      IDE/agent subshells so local Windows Credential Manager auth stays enabled.
    //    - Omit hidden Win32 per-drive `=C:` pseudo-variables.
    let is_synthetic_loopback_ssh = std::env::var("SSH_CONNECTION")
        .ok()
        .is_some_and(|v| v.trim() == "127.0.0.1 0 127.0.0.1 0");
    let mut env_pairs: Vec<(String, String)> = std::env::vars()
        .filter(|(k, _)| {
            if k.is_empty() || k.starts_with('=') {
                return false;
            }
            if k.eq_ignore_ascii_case("TERM") {
                return false;
            }
            if is_synthetic_loopback_ssh
                && (k.eq_ignore_ascii_case("SSH_CONNECTION")
                    || k.eq_ignore_ascii_case("SSH_CLIENT")
                    || k.eq_ignore_ascii_case("SSH_TTY"))
            {
                return false;
            }
            true
        })
        .collect();
    env_pairs.sort_by(|a, b| a.0.to_ascii_uppercase().cmp(&b.0.to_ascii_uppercase()));
    let mut env_block: Vec<u16> = Vec::new();
    for (k, v) in env_pairs {
        env_block.extend(k.encode_utf16());
        env_block.push(b'=' as u16);
        env_block.extend(v.encode_utf16());
        env_block.push(0);
    }
    env_block.push(0);

    let mut pi = PROCESS_INFORMATION::default();
    let create_res = unsafe {
        CreateProcessW(
            PCWSTR::null(),
            Some(PWSTR(cmdline_w.as_mut_ptr())),
            None,
            None,
            false,
            CREATE_NEW_CONSOLE | CREATE_SUSPENDED | CREATE_UNICODE_ENVIRONMENT,
            Some(env_block.as_ptr() as *const c_void),
            PCWSTR(cwd_w.as_ptr()),
            &si,
            &mut pi,
        )
    };

    if let Err(err) = create_res {
        return SilentSyncOutcome::Failed(format!("启动 agy 同步进程失败：{err}"));
    }

    let proc_handle = OwnedHandle(pi.hProcess);
    let thread_handle = OwnedHandle(pi.hThread);

    // 4. Assign suspended process to Job Object BEFORE resuming (atomic orphan protection).
    unsafe {
        let _ = AssignProcessToJobObject(job.0, proc_handle.0);
        let _ = ResumeThread(thread_handle.0);
    }

    // 5. Poll `probe.json` until quota (and optionally plan_tier) arrives or timeout.
    let deadline = Instant::now() + timeout;
    let mut first_quota_at: Option<Instant> = None;
    let mut first_auth_at: Option<Instant> = None;
    let mut latest_raw_bytes: Option<Vec<u8>> = None;
    let mut latest_has_quota = false;
    let mut saw_auth_required = false;
    let mut exited_early = false;

    while Instant::now() < deadline {
        if let Ok(bytes) = fs::read(&probe_json_path) {
            if let Ok(parsed) = serde_json::from_slice::<RawStatusLineSnapshot>(&bytes) {
                let has_quota = parsed.quota.as_ref().is_some_and(|q| !q.is_empty());
                if has_quota {
                    latest_raw_bytes = Some(bytes);
                    latest_has_quota = true;
                    first_auth_at = None;
                    let has_plan = parsed
                        .plan_tier
                        .as_deref()
                        .is_some_and(|s| !s.trim().is_empty());
                    if has_plan {
                        break;
                    }
                    match first_quota_at {
                        None => first_quota_at = Some(Instant::now()),
                        Some(t) if t.elapsed() >= Duration::from_millis(1800) => break,
                        _ => {}
                    }
                } else if parsed.agent_state.as_deref() == Some("authenticating")
                    && parsed
                        .email
                        .as_deref()
                        .is_none_or(|e| e.trim().is_empty())
                {
                    match first_auth_at {
                        None => first_auth_at = Some(Instant::now()),
                        Some(t) if t.elapsed() >= Duration::from_millis(7500) => {
                            saw_auth_required = true;
                            break;
                        }
                        _ => {}
                    }
                } else {
                    first_auth_at = None;
                }
            }
        }

        let exited = unsafe { WaitForSingleObject(proc_handle.0, 0) == WAIT_OBJECT_0 };
        if exited {
            exited_early = true;
            break;
        }

        thread::sleep(Duration::from_millis(150));
    }

    // 6. Tear down Job Object immediately (kills agy + hidden conhost + any child scripts).
    drop(job);
    drop(thread_handle);
    drop(proc_handle);

    if debug_sync {
        eprintln!("[AUM_SYNC_DEBUG] cmdline: {cmdline}");
        eprintln!(
            "[AUM_SYNC_DEBUG] exited_early={exited_early} probe_json={} probe_log={}",
            probe_json_path.exists(),
            probe_log_path.exists()
        );
        if let Ok(raw) = fs::read_to_string(&probe_json_path) {
            eprintln!("[AUM_SYNC_DEBUG] probe.json: {raw}");
        }
        if let Ok(log) = fs::read_to_string(&probe_log_path) {
            let tail: String = log.chars().rev().take(2000).collect::<String>().chars().rev().collect();
            eprintln!("[AUM_SYNC_DEBUG] probe.log tail ({} bytes total):\n{tail}", log.len());
        }
    }

    if latest_has_quota {
        if let Some(raw) = latest_raw_bytes {
            return match persist_captured_snapshot(&raw, snapshot_path) {
                Ok(()) => SilentSyncOutcome::Synced,
                Err(err) => SilentSyncOutcome::Failed(format!("保存官方快照失败：{err}")),
            };
        }
    }

    let log_text = fs::read_to_string(&probe_log_path).unwrap_or_default();
    classify_auth_probe_failure(&log_text, saw_auth_required)
}
