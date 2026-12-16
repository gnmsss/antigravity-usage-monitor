use std::collections::{HashMap, HashSet};

use usage_core::{AncestorProcess, LiveProcessInfo, ProcessKind, caller_label_from_ancestors};
use windows::Win32::Foundation::CloseHandle;
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
};
use windows::Win32::System::ProcessStatus::{K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS};
use windows::Win32::System::Threading::{
    GetCurrentProcessId, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_TERMINATE,
    TerminateProcess,
};

struct RawProcEntry {
    pid: u32,
    parent_pid: u32,
    exe_name: String,
}

fn utf16_cstr_to_string(buf: &[u16]) -> String {
    let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    String::from_utf16_lossy(&buf[..end])
}

fn read_process_rss_mb(pid: u32) -> u32 {
    unsafe {
        let Ok(handle) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) else {
            return 0;
        };
        let mut counters = PROCESS_MEMORY_COUNTERS::default();
        let cb = std::mem::size_of::<PROCESS_MEMORY_COUNTERS>() as u32;
        let ok = K32GetProcessMemoryInfo(handle, &mut counters, cb).as_bool();
        let _ = CloseHandle(handle);
        if ok {
            (counters.WorkingSetSize / (1024 * 1024)) as u32
        } else {
            0
        }
    }
}

fn classify_process_kind(exe_name: &str) -> Option<ProcessKind> {
    let lower = exe_name.trim().to_ascii_lowercase();
    if lower == "agy.exe" || lower == "agy" {
        Some(ProcessKind::AgyCli)
    } else if lower == "antigravity.exe" {
        Some(ProcessKind::AntigravityApp)
    } else if lower == "t3 code.exe" || lower == "t3.exe" || lower == "t3-code.exe" {
        Some(ProcessKind::T3Code)
    } else {
        None
    }
}

/// Scans live Antigravity / `agy` CLI / T3 Code processes on Windows using read-only
/// `CreateToolhelp32Snapshot` + `K32GetProcessMemoryInfo`.
/// Strictly collects only PID, process basename, working-set RSS MB, and parent host label —
/// never reads command-line prompt payloads or environment variables.
pub fn scan_live_processes() -> Vec<LiveProcessInfo> {
    let mut entries: Vec<RawProcEntry> = Vec::new();

    unsafe {
        let Ok(snap) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else {
            return Vec::new();
        };
        let mut pe = PROCESSENTRY32W {
            dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32,
            ..Default::default()
        };
        if Process32FirstW(snap, &mut pe).is_ok() {
            loop {
                entries.push(RawProcEntry {
                    pid: pe.th32ProcessID,
                    parent_pid: pe.th32ParentProcessID,
                    exe_name: utf16_cstr_to_string(&pe.szExeFile),
                });
                if Process32NextW(snap, &mut pe).is_err() {
                    break;
                }
            }
        }
        let _ = CloseHandle(snap);
    }

    let by_pid: HashMap<u32, &RawProcEntry> = entries.iter().map(|e| (e.pid, e)).collect();

    let mut out = Vec::new();
    for entry in &entries {
        let Some(kind) = classify_process_kind(&entry.exe_name) else {
            continue;
        };

        // Walk ancestor chain (bounded 8 hops, cycle-safe) for host/caller label.
        let mut ancestors = Vec::new();
        let mut cur_ppid = entry.parent_pid;
        let mut seen = HashSet::new();
        seen.insert(entry.pid);
        for _ in 0..8 {
            if cur_ppid == 0 || !seen.insert(cur_ppid) {
                break;
            }
            let Some(parent) = by_pid.get(&cur_ppid) else {
                break;
            };
            ancestors.push(AncestorProcess {
                executable_name: parent.exe_name.clone(),
            });
            cur_ppid = parent.parent_pid;
        }

        let caller_label = caller_label_from_ancestors(&ancestors);
        let rss_mb = read_process_rss_mb(entry.pid);
        let is_headless = kind == ProcessKind::AgyCli
            && caller_label
                .as_deref()
                .is_some_and(|l| l.eq_ignore_ascii_case("T3 Code"));

        out.push(LiveProcessInfo {
            pid: entry.pid,
            kind,
            name: entry.exe_name.clone(),
            rss_mb,
            caller_label,
            is_headless,
        });
    }

    out.sort_by(|a, b| b.rss_mb.cmp(&a.rss_mb).then_with(|| a.pid.cmp(&b.pid)));
    out
}

/// Safely terminates a live Antigravity / `agy` CLI / T3 Code process after re-verifying its
/// executable classification so a recycled PID can never terminate an unrelated OS process.
pub fn terminate_live_process(pid: u32) -> Result<(), String> {
    if pid == 0 {
        return Err("无效的进程 PID".to_string());
    }
    let self_pid = unsafe { GetCurrentProcessId() };
    if pid == self_pid {
        return Err("不能结束监控程序自身进程".to_string());
    }

    let verified = scan_live_processes().iter().any(|p| p.pid == pid);
    if !verified {
        return Err(format!("进程 PID {pid} 已退出或不属于受监控进程"));
    }

    unsafe {
        let handle = OpenProcess(PROCESS_TERMINATE, false, pid)
            .map_err(|e| format!("无法打开进程 PID {pid}：{e}"))?;
        let res = TerminateProcess(handle, 1);
        let _ = CloseHandle(handle);
        res.map_err(|e| format!("结束进程 PID {pid} 失败：{e}"))
    }
}
