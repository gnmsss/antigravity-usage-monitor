use std::collections::{HashMap, HashSet};
use std::ffi::CStr;
use std::path::Path;
use std::thread;
use std::time::{Duration, Instant};

use usage_core::{
    AncestorProcess, LiveProcessInfo, ProcessKind, caller_label_from_ancestors,
    extract_conversation_uuid_from_open_path, is_headless_agy_arguments,
};

use crate::unix_common::SYNC_TEMP_DIR_PREFIX;

const PROC_PIDFDVNODEPATHINFO: libc::c_int = 2;

#[repr(C)]
struct ProcFileInfo {
    fi_openflags: u32,
    fi_status: u32,
    fi_offset: libc::off_t,
    fi_type: i32,
    fi_guardflags: u32,
}

#[repr(C)]
struct VnodeFdInfoWithPath {
    pfi: ProcFileInfo,
    pvip: libc::vnode_info_path,
}

struct RawMacProc {
    pid: i32,
    ppid: i32,
    comm: String,
    exe_path: Option<String>,
    rss_bytes: u64,
}

fn c_char_buf_to_string(buf: &[libc::c_char]) -> String {
    let bytes: Vec<u8> = buf
        .iter()
        .take_while(|&&c| c != 0)
        .map(|&c| c as u8)
        .collect();
    String::from_utf8_lossy(&bytes).into_owned()
}

pub(crate) fn list_all_pids() -> Vec<i32> {
    unsafe {
        let byte_estimate = libc::proc_listallpids(std::ptr::null_mut(), 0);
        if byte_estimate <= 0 {
            return Vec::new();
        }
        let capacity = (byte_estimate as usize / std::mem::size_of::<i32>()) + 128;
        let mut pids = vec![0i32; capacity];
        let byte_size = (pids.len() * std::mem::size_of::<i32>()) as libc::c_int;
        let count = libc::proc_listallpids(pids.as_mut_ptr().cast(), byte_size);
        if count <= 0 {
            return Vec::new();
        }
        let n = (count as usize).min(pids.len());
        pids.truncate(n);
        pids.retain(|&p| p > 0);
        pids
    }
}

pub(crate) fn read_proc_taskallinfo(pid: i32) -> Option<libc::proc_taskallinfo> {
    unsafe {
        let mut info: libc::proc_taskallinfo = std::mem::zeroed();
        let expected = std::mem::size_of::<libc::proc_taskallinfo>() as libc::c_int;
        let got = libc::proc_pidinfo(
            pid,
            libc::PROC_PIDTASKALLINFO,
            0,
            (&mut info as *mut libc::proc_taskallinfo).cast(),
            expected,
        );
        if got == expected {
            Some(info)
        } else {
            None
        }
    }
}

pub(crate) fn read_proc_path(pid: i32) -> Option<String> {
    unsafe {
        let mut buf = vec![0u8; libc::PROC_PIDPATHINFO_MAXSIZE as usize];
        let len = libc::proc_pidpath(pid, buf.as_mut_ptr().cast(), buf.len() as u32);
        if len <= 0 {
            return None;
        }
        let s = String::from_utf8_lossy(&buf[..len as usize]).into_owned();
        if s.is_empty() { None } else { Some(s) }
    }
}

/// Reads process argv via `sysctl(CTL_KERN, KERN_PROCARGS2, pid)` without invoking `/bin/ps`.
/// Strictly used for process classification (`agy-silent-sync-` exclusion and headless flag check);
/// never stores prompt text or environment variables.
pub(crate) fn read_proc_args(pid: i32) -> Vec<String> {
    unsafe {
        let mut mib: [libc::c_int; 3] = [libc::CTL_KERN, libc::KERN_PROCARGS2, pid];
        let mut size: libc::size_t = 0;
        if libc::sysctl(
            mib.as_mut_ptr(),
            3,
            std::ptr::null_mut(),
            &mut size,
            std::ptr::null_mut(),
            0,
        ) != 0
            || size <= std::mem::size_of::<i32>()
        {
            return Vec::new();
        }

        let mut buf = vec![0u8; size];
        if libc::sysctl(
            mib.as_mut_ptr(),
            3,
            buf.as_mut_ptr().cast(),
            &mut size,
            std::ptr::null_mut(),
            0,
        ) != 0
            || size <= std::mem::size_of::<i32>()
        {
            return Vec::new();
        }
        buf.truncate(size);

        let argc = i32::from_ne_bytes([buf[0], buf[1], buf[2], buf[3]]);
        if argc <= 0 || argc > 1024 {
            return Vec::new();
        }

        let mut idx = std::mem::size_of::<i32>();
        // Skip exec_path C-string
        while idx < buf.len() && buf[idx] != 0 {
            idx += 1;
        }
        // Skip trailing NUL padding after exec_path
        while idx < buf.len() && buf[idx] == 0 {
            idx += 1;
        }

        let mut args = Vec::with_capacity(argc as usize);
        while args.len() < argc as usize && idx < buf.len() {
            let start = idx;
            while idx < buf.len() && buf[idx] != 0 {
                idx += 1;
            }
            args.push(String::from_utf8_lossy(&buf[start..idx]).into_owned());
            idx += 1;
        }
        args
    }
}

/// Inspects open vnode file descriptors of `pids` via Darwin `PROC_PIDLISTFDS` +
/// `PROC_PIDFDVNODEPATHINFO` to detect a unique open conversation UUID
/// (`presence/<uuid>.lock` or `conversations/<uuid>.db*`). Never reads file contents.
pub fn detect_unique_open_conversation_id(pids: &[i32]) -> Option<String> {
    let mut found = HashSet::new();
    for &pid in pids {
        unsafe {
            let buf_size = libc::proc_pidinfo(pid, libc::PROC_PIDLISTFDS, 0, std::ptr::null_mut(), 0);
            if buf_size <= 0 {
                continue;
            }
            let stride = std::mem::size_of::<libc::proc_fdinfo>();
            let count = ((buf_size as usize) / stride + 16).min(2048);
            let mut fds: Vec<libc::proc_fdinfo> = vec![std::mem::zeroed(); count];
            let actual = libc::proc_pidinfo(
                pid,
                libc::PROC_PIDLISTFDS,
                0,
                fds.as_mut_ptr().cast(),
                (fds.len() * stride) as libc::c_int,
            );
            if actual <= 0 {
                continue;
            }
            let actual_count = ((actual as usize) / stride).min(fds.len());
            for fd_info in &fds[..actual_count] {
                if fd_info.proc_fdtype != libc::PROX_FDTYPE_VNODE as u32 {
                    continue;
                }
                let mut vinfo: VnodeFdInfoWithPath = std::mem::zeroed();
                let v_size = std::mem::size_of::<VnodeFdInfoWithPath>() as libc::c_int;
                let got = libc::proc_pidfdinfo(
                    pid,
                    fd_info.proc_fd,
                    PROC_PIDFDVNODEPATHINFO,
                    (&mut vinfo as *mut VnodeFdInfoWithPath).cast(),
                    v_size,
                );
                if got != v_size {
                    continue;
                }
                let path = CStr::from_ptr(vinfo.pvip.vip_path.as_ptr().cast::<libc::c_char>())
                    .to_string_lossy()
                    .into_owned();
                if let Some(cid) = extract_conversation_uuid_from_open_path(&path) {
                    found.insert(cid);
                    if found.len() > 1 {
                        return None;
                    }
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
enum MacClassified {
    AntigravityDesktop { is_main: bool },
    AgyCli { is_headless: bool },
    T3Code,
}

fn classify_mac_process(proc: &RawMacProc) -> Option<MacClassified> {
    let comm_lower = proc.comm.to_ascii_lowercase();
    if comm_lower.starts_with("antigravityusage") || comm_lower.starts_with("antigravity-usage") {
        return None;
    }

    if let Some(ref path) = proc.exe_path {
        let lower = path.to_ascii_lowercase();
        if lower.contains("antigravityusagemonitor")
            || lower.contains("antigravity usage monitor")
            || lower.contains("antigravity-usage-monitor")
        {
            return None;
        }
        if lower.contains("/antigravity.app/") {
            let is_main = lower.ends_with("/antigravity.app/contents/macos/antigravity");
            return Some(MacClassified::AntigravityDesktop { is_main });
        }
        if lower.contains("/t3 code.app/") || lower.contains("/t3.app/") {
            if lower.ends_with("/contents/macos/t3 code") || lower.ends_with("/contents/macos/t3") {
                return Some(MacClassified::T3Code);
            }
            return None;
        }
        let base = Path::new(path)
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        if base == "agy" {
            let args = read_proc_args(proc.pid);
            if args.iter().any(|a| a.contains(SYNC_TEMP_DIR_PREFIX)) {
                return None;
            }
            return Some(MacClassified::AgyCli {
                is_headless: is_headless_agy_arguments(&args),
            });
        }
        return None;
    }

    if comm_lower == "agy" {
        let args = read_proc_args(proc.pid);
        if args.iter().any(|a| a.contains(SYNC_TEMP_DIR_PREFIX)) {
            return None;
        }
        return Some(MacClassified::AgyCli {
            is_headless: is_headless_agy_arguments(&args),
        });
    }
    None
}

/// Scans live Antigravity Desktop / `agy` CLI / T3 Code processes on macOS via pure Darwin
/// `libproc` + `sysctl` (zero `/bin/ps` subprocess overhead).
pub fn scan_live_processes() -> Vec<LiveProcessInfo> {
    let self_pid = std::process::id() as i32;
    let all_pids = list_all_pids();

    let mut procs: Vec<RawMacProc> = Vec::with_capacity(all_pids.len());
    let mut children_by_ppid: HashMap<i32, Vec<i32>> = HashMap::new();

    for pid in all_pids {
        let Some(info) = read_proc_taskallinfo(pid) else {
            continue;
        };
        let ppid = info.pbsd.pbi_ppid as i32;
        let comm = {
            let name = c_char_buf_to_string(&info.pbsd.pbi_name);
            if !name.is_empty() {
                name
            } else {
                c_char_buf_to_string(&info.pbsd.pbi_comm)
            }
        };
        let exe_path = read_proc_path(pid);
        let rss_bytes = info.ptinfo.pti_resident_size;
        if ppid != pid {
            children_by_ppid.entry(ppid).or_default().push(pid);
        }
        procs.push(RawMacProc {
            pid,
            ppid,
            comm,
            exe_path,
            rss_bytes,
        });
    }

    // Exclude our own monitor process AND its entire descendant subtree (e.g. silent sync probes).
    let mut excluded: HashSet<i32> = HashSet::new();
    let mut stack = vec![self_pid];
    while let Some(cur) = stack.pop() {
        if excluded.insert(cur) {
            if let Some(kids) = children_by_ppid.get(&cur) {
                stack.extend(kids.iter().copied());
            }
        }
    }

    let by_pid: HashMap<i32, &RawMacProc> = procs.iter().map(|p| (p.pid, p)).collect();

    let mut desktop_main_pid: Option<i32> = None;
    let mut desktop_min_pid: Option<i32> = None;
    let mut desktop_rss_bytes: u64 = 0;

    let mut out: Vec<LiveProcessInfo> = Vec::new();

    for proc in &procs {
        if excluded.contains(&proc.pid) {
            continue;
        }
        let Some(class) = classify_mac_process(proc) else {
            continue;
        };

        match class {
            MacClassified::AntigravityDesktop { is_main } => {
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
            MacClassified::AgyCli { is_headless } => {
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
                let rss_mb = (proc.rss_bytes / (1024 * 1024)) as u32;
                out.push(LiveProcessInfo {
                    pid: proc.pid as u32,
                    kind: ProcessKind::AgyCli,
                    name: "agy CLI".to_string(),
                    rss_mb,
                    caller_label,
                    is_headless,
                });
            }
            MacClassified::T3Code => {
                let rss_mb = (proc.rss_bytes / (1024 * 1024)) as u32;
                out.push(LiveProcessInfo {
                    pid: proc.pid as u32,
                    kind: ProcessKind::T3Code,
                    name: "T3 Code".to_string(),
                    rss_mb,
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

/// Safely terminates a verified monitored process via `SIGTERM`, escalating to `SIGKILL`
/// after 400ms if still alive.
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
