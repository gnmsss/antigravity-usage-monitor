use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::Path;
use std::thread;
use std::time::{Duration, Instant};

use usage_core::{
    AncestorProcess, LiveProcessInfo, ProcessKind, caller_label_from_ancestors,
    extract_conversation_uuid_from_open_path, is_headless_agy_arguments,
};

use crate::unix_common::SYNC_TEMP_DIR_PREFIX;

struct RawLinuxProc {
    pid: i32,
    ppid: i32,
    comm: String,
    exe_path: Option<String>,
    rss_bytes: u64,
}

fn page_size_bytes() -> u64 {
    let sz = unsafe { libc::sysconf(libc::_SC_PAGESIZE) };
    if sz > 0 { sz as u64 } else { 4096 }
}

/// Parses `(comm, ppid, rss_pages)` from `/proc/<pid>/stat`, safely handling process names
/// containing spaces or parentheses by locating the last `')'`.
pub(crate) fn parse_proc_stat(content: &str) -> Option<(String, i32, u64)> {
    let lparen = content.find('(')?;
    let rparen = content.rfind(')')?;
    if rparen <= lparen {
        return None;
    }
    let comm = content[lparen + 1..rparen].to_string();
    let rest = content.get(rparen + 2..)?;
    let fields: Vec<&str> = rest.split_whitespace().collect();
    // After ") ": field[0]=state, field[1]=ppid, ..., field[21]=rss (pages)
    let ppid = fields.get(1)?.parse::<i32>().ok()?;
    let rss_pages = fields
        .get(21)
        .and_then(|s| s.parse::<u64>().ok())
        .unwrap_or(0);
    Some((comm, ppid, rss_pages))
}

pub(crate) fn read_proc_cmdline(pid: i32) -> Vec<String> {
    let Ok(raw) = fs::read(format!("/proc/{pid}/cmdline")) else {
        return Vec::new();
    };
    if raw.is_empty() {
        return Vec::new();
    }
    raw.split(|&b| b == 0)
        .filter(|seg| !seg.is_empty())
        .map(|seg| String::from_utf8_lossy(seg).into_owned())
        .collect()
}

/// Pure read-only `/proc/<pid>/fd/*` symlink inspection (zero file content reads) to detect
/// a unique open conversation UUID (`presence/<uuid>.lock` or `conversations/<uuid>.db*`).
pub fn detect_unique_open_conversation_id(pids: &[i32]) -> Option<String> {
    let mut found = HashSet::new();
    for &pid in pids {
        let Ok(entries) = fs::read_dir(format!("/proc/{pid}/fd")) else {
            continue;
        };
        for entry in entries.flatten().take(2048) {
            let Ok(target) = fs::read_link(entry.path()) else {
                continue;
            };
            let target_str = target.to_string_lossy();
            if let Some(cid) = extract_conversation_uuid_from_open_path(&target_str) {
                found.insert(cid);
                if found.len() > 1 {
                    return None;
                }
            }
        }
    }
    if found.len() == 1 {
        found.into_iter().next()
    } else {
        None
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LinuxClassified {
    AntigravityDesktop { is_main: bool },
    AgyCli { is_headless: bool },
    T3Code,
}

fn classify_linux_process(proc: &RawLinuxProc) -> Option<LinuxClassified> {
    let comm_lower = proc.comm.to_ascii_lowercase();
    if comm_lower.starts_with("antigravity-usa") || comm_lower.starts_with("antigravityusa") {
        return None;
    }

    let exe_base = proc
        .exe_path
        .as_deref()
        .and_then(|p| Path::new(p).file_name().and_then(|s| s.to_str()))
        .map(|s| s.to_ascii_lowercase());

    if let Some(ref exe) = proc.exe_path {
        let lower = exe.to_ascii_lowercase();
        if lower.contains("antigravity-usage-monitor") || lower.contains("antigravityusagemonitor")
        {
            return None;
        }
    }

    if exe_base.as_deref() == Some("agy") || comm_lower == "agy" {
        let args = read_proc_cmdline(proc.pid);
        if args.iter().any(|a| a.contains(SYNC_TEMP_DIR_PREFIX)) {
            return None;
        }
        return Some(LinuxClassified::AgyCli {
            is_headless: is_headless_agy_arguments(&args),
        });
    }

    if exe_base.as_deref() == Some("antigravity") || comm_lower == "antigravity" {
        let args = read_proc_cmdline(proc.pid);
        let is_helper = args.iter().any(|a| a.starts_with("--type="));
        return Some(LinuxClassified::AntigravityDesktop {
            is_main: !is_helper,
        });
    }

    if matches!(
        exe_base.as_deref(),
        Some("t3-code") | Some("t3code") | Some("t3") | Some("t3 code")
    ) || matches!(comm_lower.as_str(), "t3-code" | "t3code" | "t3 code")
    {
        let args = read_proc_cmdline(proc.pid);
        let is_helper = args.iter().any(|a| a.starts_with("--type="));
        if !is_helper {
            return Some(LinuxClassified::T3Code);
        }
    }

    None
}

/// Scans live Antigravity / `agy` CLI / T3 Code processes on Linux by reading `/proc/<pid>`
/// directly (zero external `ps` subprocesses).
pub fn scan_live_processes() -> Vec<LiveProcessInfo> {
    let self_pid = std::process::id() as i32;
    let page_bytes = page_size_bytes();

    let Ok(proc_dir) = fs::read_dir("/proc") else {
        return Vec::new();
    };

    let mut procs = Vec::new();
    let mut children_by_ppid: HashMap<i32, Vec<i32>> = HashMap::new();

    for entry in proc_dir.flatten() {
        let name = entry.file_name();
        let Some(name_str) = name.to_str() else {
            continue;
        };
        let Ok(pid) = name_str.parse::<i32>() else {
            continue;
        };
        if pid <= 0 {
            continue;
        }
        let Ok(stat_text) = fs::read_to_string(format!("/proc/{pid}/stat")) else {
            continue;
        };
        let Some((comm, ppid, rss_pages)) = parse_proc_stat(&stat_text) else {
            continue;
        };
        let exe_path = fs::read_link(format!("/proc/{pid}/exe"))
            .ok()
            .map(|p| p.to_string_lossy().into_owned());
        if ppid != pid {
            children_by_ppid.entry(ppid).or_default().push(pid);
        }
        procs.push(RawLinuxProc {
            pid,
            ppid,
            comm,
            exe_path,
            rss_bytes: rss_pages.saturating_mul(page_bytes),
        });
    }

    // Exclude our own monitor process and all descendants (e.g. silent PTY sync probes).
    let mut excluded: HashSet<i32> = HashSet::new();
    let mut stack = vec![self_pid];
    while let Some(cur) = stack.pop() {
        if excluded.insert(cur) {
            if let Some(kids) = children_by_ppid.get(&cur) {
                stack.extend(kids.iter().copied());
            }
        }
    }

    let by_pid: HashMap<i32, &RawLinuxProc> = procs.iter().map(|p| (p.pid, p)).collect();

    let mut desktop_main_pid: Option<i32> = None;
    let mut desktop_min_pid: Option<i32> = None;
    let mut desktop_rss_bytes: u64 = 0;

    let mut out = Vec::new();

    for proc in &procs {
        if excluded.contains(&proc.pid) {
            continue;
        }
        let Some(class) = classify_linux_process(proc) else {
            continue;
        };

        match class {
            LinuxClassified::AntigravityDesktop { is_main } => {
                desktop_rss_bytes = desktop_rss_bytes.saturating_add(proc.rss_bytes);
                if is_main {
                    desktop_main_pid = Some(proc.pid);
                }
                desktop_min_pid = Some(
                    desktop_min_pid
                        .map(|m| m.min(proc.pid))
                        .unwrap_or(proc.pid),
                );
            }
            LinuxClassified::AgyCli { is_headless } => {
                let mut ancestors = Vec::new();
                let mut cur_ppid = proc.ppid;
                let mut seen = HashSet::new();
                seen.insert(proc.pid);
                for _ in 0..8 {
                    if cur_ppid <= 1 || !seen.insert(cur_ppid) {
                        break;
                    }
                    let Some(parent) = by_pid.get(&cur_ppid) else {
                        break;
                    };
                    let name = parent
                        .exe_path
                        .as_deref()
                        .and_then(|p| Path::new(p).file_name().and_then(|s| s.to_str()))
                        .unwrap_or(&parent.comm);
                    ancestors.push(AncestorProcess {
                        executable_name: name.to_string(),
                    });
                    cur_ppid = parent.ppid;
                }
                let caller_label = caller_label_from_ancestors(&ancestors);
                let _open_conv = detect_unique_open_conversation_id(&[proc.pid]);
                out.push(LiveProcessInfo {
                    pid: proc.pid as u32,
                    kind: ProcessKind::AgyCli,
                    name: "agy CLI".to_string(),
                    rss_mb: (proc.rss_bytes / (1024 * 1024)) as u32,
                    caller_label,
                    is_headless,
                });
            }
            LinuxClassified::T3Code => {
                out.push(LiveProcessInfo {
                    pid: proc.pid as u32,
                    kind: ProcessKind::T3Code,
                    name: "T3 Code".to_string(),
                    rss_mb: (proc.rss_bytes / (1024 * 1024)) as u32,
                    caller_label: None,
                    is_headless: false,
                });
            }
        }
    }

    if let Some(pid) = desktop_main_pid.or(desktop_min_pid) {
        out.push(LiveProcessInfo {
            pid: pid as u32,
            kind: ProcessKind::AntigravityApp,
            name: "Antigravity".to_string(),
            rss_mb: (desktop_rss_bytes / (1024 * 1024)) as u32,
            caller_label: None,
            is_headless: false,
        });
    }

    out.sort_by(|a, b| b.rss_mb.cmp(&a.rss_mb).then_with(|| a.pid.cmp(&b.pid)));
    out
}

pub fn terminate_live_process(pid: u32) -> Result<(), String> {
    if pid == 0 {
        return Err("无效的进程 PID".to_string());
    }
    if pid == std::process::id() {
        return Err("不能结束监控程序自身进程".to_string());
    }
    let verified = scan_live_processes().iter().any(|p| p.pid == pid);
    if !verified {
        return Err(format!("进程 PID {pid} 已退出或不属于受监控进程"));
    }

    let cpid = pid as libc::pid_t;
    unsafe {
        if libc::kill(cpid, libc::SIGTERM) != 0 {
            let err = std::io::Error::last_os_error();
            if err.raw_os_error() == Some(libc::ESRCH) {
                return Ok(());
            }
            return Err(format!("无法向进程 PID {pid} 发送终止信号：{err}"));
        }
    }

    let deadline = Instant::now() + Duration::from_millis(400);
    while Instant::now() < deadline {
        if unsafe { libc::kill(cpid, 0) } != 0 {
            return Ok(());
        }
        thread::sleep(Duration::from_millis(25));
    }

    unsafe {
        let _ = libc::kill(cpid, libc::SIGKILL);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_linux_proc_stat_with_spaces_and_parens_in_comm() {
        let line = "4210 (Web Content (1)) S 1234 4210 1234 0 -1 4194304 100 0 0 0 5 2 0 0 20 0 4 0 12345 1000000 5120 18446744073709551615 0 0 0 0 0 0 0 0 0 0 0 0 17 0 0 0 0 0 0";
        let (comm, ppid, rss_pages) = parse_proc_stat(line).expect("parse stat");
        assert_eq!(comm, "Web Content (1)");
        assert_eq!(ppid, 1234);
        assert_eq!(rss_pages, 5120);
    }
}
