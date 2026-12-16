use std::fs;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant, SystemTime};

use usage_core::quota::RawStatusLineSnapshot;
use usage_core::{
    SilentSyncOutcome, classify_auth_probe_failure, persist_captured_snapshot,
    write_merged_probe_settings,
};

use crate::macos::process_scan::{
    list_all_pids, read_proc_args, read_proc_path, read_proc_taskallinfo,
};
use crate::unix_common::{
    AGY_SYNC_WRAPPER_FLAG, SYNC_TEMP_DIR_PREFIX, build_posix_probe_env,
    collect_version_manager_agy_candidates, extract_sync_owner_pid, is_executable_file,
    is_pid_definitely_dead, remove_stale_sync_temp_dirs, set_cloexec, set_nonblocking,
};

/// Locates the official `agy` CLI binary on macOS without invoking a login shell.
pub fn locate_agy_binary() -> Option<PathBuf> {
    let mut candidates: Vec<PathBuf> = Vec::new();
    if let Ok(home) = std::env::var("HOME") {
        let home_path = PathBuf::from(&home);
        candidates.extend(collect_version_manager_agy_candidates(&home_path));
    }
    candidates.push(PathBuf::from("/opt/homebrew/bin/agy"));
    candidates.push(PathBuf::from("/usr/local/bin/agy"));
    candidates.push(PathBuf::from(
        "/Applications/Antigravity.app/Contents/Resources/app/bin/agy",
    ));
    if let Ok(path_env) = std::env::var("PATH") {
        for dir in std::env::split_paths(&path_env) {
            candidates.push(dir.join("agy"));
        }
    }

    candidates.into_iter().find(|p| is_executable_file(p))
}

/// Sweeps orphaned `agy` probe processes left behind by crashed runs (strictly identified by
/// `agy-silent-sync-` in argv and `ppid == 1` or dead owner PID) plus stale temp directories.
pub fn sweep_stale_sync_temp_dirs() {
    let self_pid = std::process::id() as i32;
    for pid in list_all_pids() {
        if pid == self_pid {
            continue;
        }
        let Some(path) = read_proc_path(pid) else {
            continue;
        };
        let is_agy = Path::new(&path)
            .file_name()
            .and_then(|s| s.to_str())
            .is_some_and(|n| n.eq_ignore_ascii_case("agy"));
        if !is_agy {
            continue;
        }
        let args = read_proc_args(pid);
        let joined = args.join(" ");
        if !joined.contains(SYNC_TEMP_DIR_PREFIX) {
            continue;
        }
        let ppid = read_proc_taskallinfo(pid)
            .map(|i| i.pbsd.pbi_ppid as i32)
            .unwrap_or(0);
        let owner_dead = extract_sync_owner_pid(&joined)
            .is_some_and(|owner| owner != self_pid && is_pid_definitely_dead(owner));
        if ppid == 1 || owner_dead {
            unsafe {
                let _ = libc::kill(pid, libc::SIGKILL);
            }
        }
    }

    remove_stale_sync_temp_dirs();
}

struct OwnedFd(libc::c_int);

impl Drop for OwnedFd {
    fn drop(&mut self) {
        if self.0 >= 0 {
            unsafe {
                let _ = libc::close(self.0);
            }
            self.0 = -1;
        }
    }
}

fn read_pid_line_with_timeout(fd: libc::c_int, timeout_ms: libc::c_int) -> Option<libc::pid_t> {
    let mut pfd = libc::pollfd {
        fd,
        events: libc::POLLIN,
        revents: 0,
    };
    let pr = unsafe { libc::poll(&mut pfd, 1, timeout_ms) };
    if pr <= 0 {
        return None;
    }
    let mut buf = [0u8; 64];
    let n = unsafe { libc::read(fd, buf.as_mut_ptr().cast(), buf.len()) };
    if n <= 0 {
        return None;
    }
    let s = String::from_utf8_lossy(&buf[..n as usize]);
    s.trim().parse::<libc::pid_t>().ok()
}

/// Runs `agy --settings <mergedTempSettings.json> --log-file <probe.log>` silently inside a
/// short-lived PTY (`openpty`) guarded by a self-hosted `kqueue` Pipe-EOF watchdog wrapper
/// (`--agy-sync-wrapper`), guaranteeing zero orphan `agy` processes even if the parent receives `SIGKILL`.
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
        "{SYNC_TEMP_DIR_PREFIX}{}-{}",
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

    let result = run_silent_sync_in_temp_dir(
        &agy_bin,
        snapshot_path,
        user_settings_path,
        app_executable,
        &temp_dir,
        timeout,
    );
    let _ = fs::remove_dir_all(&temp_dir);
    result
}

fn run_silent_sync_in_temp_dir(
    agy_bin: &Path,
    snapshot_path: &Path,
    user_settings_path: &Path,
    app_executable: &Path,
    temp_dir: &Path,
    timeout: Duration,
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

    let mut master_fd: libc::c_int = -1;
    let mut slave_fd: libc::c_int = -1;
    let mut winsize = libc::winsize {
        ws_row: 30,
        ws_col: 120,
        ws_xpixel: 0,
        ws_ypixel: 0,
    };
    if unsafe {
        libc::openpty(
            &mut master_fd,
            &mut slave_fd,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            &mut winsize,
        )
    } != 0
    {
        return SilentSyncOutcome::Failed("无法分配后台伪终端 (openpty)".to_string());
    }
    set_cloexec(master_fd);
    set_cloexec(slave_fd);
    set_nonblocking(master_fd);
    let master_guard = OwnedFd(master_fd);
    let slave_guard = OwnedFd(slave_fd);

    let mut wd_pipe = [-1 as libc::c_int; 2];
    if unsafe { libc::pipe(wd_pipe.as_mut_ptr()) } != 0 {
        return SilentSyncOutcome::Failed("无法创建看门狗管道".to_string());
    }
    set_cloexec(wd_pipe[0]);
    set_cloexec(wd_pipe[1]);
    let wd_read_guard = OwnedFd(wd_pipe[0]);
    let wd_write_guard = OwnedFd(wd_pipe[1]);

    let mut pid_pipe = [-1 as libc::c_int; 2];
    if unsafe { libc::pipe(pid_pipe.as_mut_ptr()) } != 0 {
        return SilentSyncOutcome::Failed("无法创建 PID 通道".to_string());
    }
    set_cloexec(pid_pipe[0]);
    set_cloexec(pid_pipe[1]);
    let pid_read_guard = OwnedFd(pid_pipe[0]);
    let pid_write_guard = OwnedFd(pid_pipe[1]);

    let slave_raw = slave_guard.0;
    let wd_read_raw = wd_read_guard.0;
    let pid_write_raw = pid_write_guard.0;

    let mut cmd = Command::new(app_executable);
    cmd.args([
        AGY_SYNC_WRAPPER_FLAG,
        "--agy",
        &agy_bin.to_string_lossy(),
        "--settings",
        &merged_settings_path.to_string_lossy(),
        "--log-file",
        &probe_log_path.to_string_lossy(),
        "--cwd",
        &temp_dir.to_string_lossy(),
        "--timeout",
        &format!("{:.1}", timeout.as_secs_f64()),
        "--watchdog-fd",
        "3",
        "--pid-fd",
        "4",
    ]);
    cmd.env_clear();
    for (k, v) in build_posix_probe_env() {
        cmd.env(k, v);
    }
    cmd.stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());

    unsafe {
        cmd.pre_exec(move || {
            let _ = libc::setpgid(0, 0);
            if libc::dup2(slave_raw, libc::STDIN_FILENO) < 0
                || libc::dup2(slave_raw, libc::STDOUT_FILENO) < 0
                || libc::dup2(slave_raw, libc::STDERR_FILENO) < 0
                || libc::dup2(wd_read_raw, 3) < 0
                || libc::dup2(pid_write_raw, 4) < 0
            {
                return Err(std::io::Error::last_os_error());
            }
            // Clear FD_CLOEXEC on inherited fds 0,1,2,3,4
            for fd in [0, 1, 2, 3, 4] {
                let flags = libc::fcntl(fd, libc::F_GETFD);
                if flags >= 0 {
                    let _ = libc::fcntl(fd, libc::F_SETFD, flags & !libc::FD_CLOEXEC);
                }
            }
            Ok(())
        });
    }

    let mut wrapper_child = match cmd.spawn() {
        Ok(c) => c,
        Err(err) => {
            return SilentSyncOutcome::Failed(format!("启动 kqueue 同步监督器失败：{err}"));
        }
    };

    // Close parent's copies of child-side descriptors immediately.
    drop(slave_guard);
    drop(wd_read_guard);
    drop(pid_write_guard);

    let agy_pid = read_pid_line_with_timeout(pid_read_guard.0, 2000).unwrap_or(-1);
    drop(pid_read_guard);

    let deadline = Instant::now() + timeout;
    let mut first_quota_at: Option<Instant> = None;
    let mut first_auth_at: Option<Instant> = None;
    let mut latest_raw_bytes: Option<Vec<u8>> = None;
    let mut latest_has_quota = false;
    let mut saw_auth_required = false;
    let mut drain_buf = [0u8; 4096];

    while Instant::now() < deadline {
        // Continuously drain PTY output so `agy` never blocks on stdout buffer full.
        while unsafe { libc::read(master_guard.0, drain_buf.as_mut_ptr().cast(), drain_buf.len()) }
            > 0
        {}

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
                        Some(t) if t.elapsed() >= Duration::from_millis(1200) => break,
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

        if matches!(wrapper_child.try_wait(), Ok(Some(_))) {
            break;
        }
        thread::sleep(Duration::from_millis(150));
    }

    // Signal graceful shutdown ('G') and close watchdog pipe.
    if wd_write_guard.0 >= 0 {
        let marker = b'G';
        unsafe {
            let _ = libc::write(wd_write_guard.0, (&marker as *const u8).cast(), 1);
        }
        drop(wd_write_guard);
    }

    // Wait briefly for clean reap; escalate to SIGKILL on process group if stubborn.
    let reap_deadline = Instant::now() + Duration::from_millis(400);
    let mut reaped = false;
    while Instant::now() < reap_deadline {
        if matches!(wrapper_child.try_wait(), Ok(Some(_))) {
            reaped = true;
            break;
        }
        thread::sleep(Duration::from_millis(20));
    }
    if !reaped {
        if agy_pid > 0 {
            unsafe {
                let _ = libc::kill(-agy_pid, libc::SIGKILL);
            }
        }
        let _ = wrapper_child.kill();
        let _ = wrapper_child.wait();
    } else if agy_pid > 0 {
        unsafe {
            let _ = libc::kill(-agy_pid, libc::SIGKILL);
        }
    }
    drop(master_guard);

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

/// Self-hosted `kqueue` Pipe-EOF watchdog entry point (`--agy-sync-wrapper`).
/// Equivalent to Swift `AgySyncWrapper`: monitors `watchdog_fd` via `EVFILT_READ` (detecting
/// parent `SIGKILL` instantly via `EV_EOF`), child exit via `EVFILT_PROC`, termination signals
/// via `EVFILT_SIGNAL`, and hard timeout via `EVFILT_TIMER`, killing `-child_pid` immediately.
pub fn run_agy_sync_wrapper(args: &[String]) -> i32 {
    let mut agy_path: Option<String> = None;
    let mut settings_path: Option<String> = None;
    let mut log_file_path: Option<String> = None;
    let mut cwd_path: Option<String> = None;
    let mut timeout_secs: f64 = 14.0;
    let mut watchdog_fd: libc::c_int = 3;
    let mut pid_fd: libc::c_int = 4;

    let mut i = 0;
    while i < args.len() {
        let next = args.get(i + 1).cloned();
        match args[i].as_str() {
            "--agy" => {
                agy_path = next;
                i += 2;
            }
            "--settings" => {
                settings_path = next;
                i += 2;
            }
            "--log-file" => {
                log_file_path = next;
                i += 2;
            }
            "--cwd" => {
                cwd_path = next;
                i += 2;
            }
            "--timeout" => {
                if let Some(v) = next.and_then(|s| s.parse::<f64>().ok()) {
                    timeout_secs = v;
                }
                i += 2;
            }
            "--watchdog-fd" => {
                if let Some(v) = next.and_then(|s| s.parse::<libc::c_int>().ok()) {
                    watchdog_fd = v;
                }
                i += 2;
            }
            "--pid-fd" => {
                if let Some(v) = next.and_then(|s| s.parse::<libc::c_int>().ok()) {
                    pid_fd = v;
                }
                i += 2;
            }
            _ => i += 1,
        }
    }

    let (Some(agy), Some(settings)) = (agy_path, settings_path) else {
        return 2;
    };

    if let Some(ref cwd) = cwd_path {
        let _ = std::env::set_current_dir(cwd);
    }

    unsafe {
        libc::signal(libc::SIGTERM, libc::SIG_IGN);
        libc::signal(libc::SIGHUP, libc::SIG_IGN);
        libc::signal(libc::SIGINT, libc::SIG_IGN);
        libc::signal(libc::SIGPIPE, libc::SIG_IGN);
    }

    let mut agy_cmd = Command::new(&agy);
    agy_cmd.args(["--settings", &settings]);
    if let Some(ref log_file) = log_file_path {
        if !log_file.is_empty() {
            agy_cmd.args(["--log-file", log_file]);
        }
    }
    agy_cmd.env_clear();
    for (k, v) in build_posix_probe_env() {
        agy_cmd.env(k, v);
    }
    agy_cmd
        .stdin(Stdio::inherit())
        .stdout(Stdio::inherit())
        .stderr(Stdio::inherit());

    unsafe {
        agy_cmd.pre_exec(move || {
            let _ = libc::setsid();
            let _ = libc::setpgid(0, 0);
            let _ = libc::ioctl(libc::STDIN_FILENO, libc::TIOCSCTTY as _, 0);
            libc::signal(libc::SIGTERM, libc::SIG_DFL);
            libc::signal(libc::SIGHUP, libc::SIG_DFL);
            libc::signal(libc::SIGINT, libc::SIG_DFL);
            libc::signal(libc::SIGPIPE, libc::SIG_DFL);
            if watchdog_fd >= 0 {
                let _ = libc::close(watchdog_fd);
            }
            if pid_fd >= 0 {
                let _ = libc::close(pid_fd);
            }
            Ok(())
        });
    }

    let child = match agy_cmd.spawn() {
        Ok(c) => c,
        Err(_) => {
            unsafe {
                let _ = libc::close(pid_fd);
                let _ = libc::close(watchdog_fd);
            }
            return 3;
        }
    };
    let child_pid = child.id() as libc::pid_t;

    let pid_line = format!("{child_pid}\n");
    unsafe {
        let _ = libc::write(pid_fd, pid_line.as_ptr().cast(), pid_line.len());
        let _ = libc::close(pid_fd);
    }

    set_nonblocking(watchdog_fd);

    let kq = unsafe { libc::kqueue() };
    if kq < 0 {
        reap_process_group(child_pid, false);
        unsafe {
            let _ = libc::close(watchdog_fd);
        }
        return 4;
    }

    let hard_timeout_ms = ((timeout_secs + 4.0) * 1000.0).max(2000.0) as isize;
    let changes = [
        libc::kevent {
            ident: watchdog_fd as usize,
            filter: libc::EVFILT_READ,
            flags: libc::EV_ADD | libc::EV_ENABLE | libc::EV_RECEIPT,
            fflags: 0,
            data: 0,
            udata: std::ptr::null_mut(),
        },
        libc::kevent {
            ident: child_pid as usize,
            filter: libc::EVFILT_PROC,
            flags: libc::EV_ADD | libc::EV_ENABLE | libc::EV_ONESHOT | libc::EV_RECEIPT,
            fflags: libc::NOTE_EXIT,
            data: 0,
            udata: std::ptr::null_mut(),
        },
        libc::kevent {
            ident: libc::SIGTERM as usize,
            filter: libc::EVFILT_SIGNAL,
            flags: libc::EV_ADD | libc::EV_ENABLE | libc::EV_RECEIPT,
            fflags: 0,
            data: 0,
            udata: std::ptr::null_mut(),
        },
        libc::kevent {
            ident: libc::SIGHUP as usize,
            filter: libc::EVFILT_SIGNAL,
            flags: libc::EV_ADD | libc::EV_ENABLE | libc::EV_RECEIPT,
            fflags: 0,
            data: 0,
            udata: std::ptr::null_mut(),
        },
        libc::kevent {
            ident: libc::SIGINT as usize,
            filter: libc::EVFILT_SIGNAL,
            flags: libc::EV_ADD | libc::EV_ENABLE | libc::EV_RECEIPT,
            fflags: 0,
            data: 0,
            udata: std::ptr::null_mut(),
        },
        libc::kevent {
            ident: 1,
            filter: libc::EVFILT_TIMER,
            flags: libc::EV_ADD | libc::EV_ENABLE | libc::EV_ONESHOT | libc::EV_RECEIPT,
            fflags: 0,
            data: hard_timeout_ms,
            udata: std::ptr::null_mut(),
        },
    ];

    let mut receipts: [libc::kevent; 6] = unsafe { std::mem::zeroed() };
    let reg_n = unsafe {
        libc::kevent(
            kq,
            changes.as_ptr(),
            changes.len() as libc::c_int,
            receipts.as_mut_ptr(),
            receipts.len() as libc::c_int,
            std::ptr::null(),
        )
    };
    if reg_n < 0 {
        reap_process_group(child_pid, false);
        unsafe {
            let _ = libc::close(kq);
            let _ = libc::close(watchdog_fd);
        }
        return 4;
    }

    for r in &receipts[..(reg_n as usize).min(receipts.len())] {
        if (r.flags & libc::EV_ERROR) != 0 && r.data != 0 {
            if (r.filter == libc::EVFILT_PROC && r.data as libc::c_int == libc::ESRCH)
                || r.filter == libc::EVFILT_READ
            {
                reap_process_group(child_pid, false);
                unsafe {
                    let _ = libc::close(kq);
                    let _ = libc::close(watchdog_fd);
                }
                return 0;
            }
        }
    }

    // Event loop waiting on parent EOF, child exit, signal, or hard timeout.
    let mut ev: libc::kevent = unsafe { std::mem::zeroed() };
    loop {
        let n = unsafe {
            libc::kevent(
                kq,
                std::ptr::null(),
                0,
                &mut ev,
                1,
                std::ptr::null(),
            )
        };
        if n < 0 {
            if std::io::Error::last_os_error().raw_os_error() == Some(libc::EINTR) {
                continue;
            }
            reap_process_group(child_pid, false);
            break;
        }
        if n == 0 {
            continue;
        }

        match ev.filter {
            libc::EVFILT_PROC => {
                reap_process_group(child_pid, false);
                break;
            }
            libc::EVFILT_READ => {
                let mut buf = [0u8; 16];
                let mut saw_graceful = false;
                let mut is_eof = (ev.flags & libc::EV_EOF) != 0;
                loop {
                    let read_n =
                        unsafe { libc::read(watchdog_fd, buf.as_mut_ptr().cast(), buf.len()) };
                    if read_n > 0 {
                        if buf[..read_n as usize].contains(&b'G') {
                            saw_graceful = true;
                            break;
                        }
                        continue;
                    }
                    if read_n == 0 {
                        is_eof = true;
                        break;
                    }
                    let err = std::io::Error::last_os_error().raw_os_error().unwrap_or(0);
                    if err == libc::EINTR {
                        continue;
                    }
                    if err == libc::EAGAIN || err == libc::EWOULDBLOCK {
                        break;
                    }
                    is_eof = true;
                    break;
                }
                if saw_graceful {
                    reap_process_group(child_pid, true);
                    break;
                }
                if is_eof {
                    reap_process_group(child_pid, false);
                    break;
                }
            }
            libc::EVFILT_SIGNAL | libc::EVFILT_TIMER => {
                reap_process_group(child_pid, false);
                break;
            }
            _ => {}
        }
    }

    unsafe {
        let _ = libc::close(kq);
        let _ = libc::close(watchdog_fd);
    }
    0
}

fn reap_process_group(child_pid: libc::pid_t, graceful: bool) {
    let mut st: libc::c_int = 0;
    let initial = unsafe { libc::waitpid(child_pid, &mut st, libc::WNOHANG) };
    if initial == child_pid
        || (initial < 0 && std::io::Error::last_os_error().raw_os_error() == Some(libc::ECHILD))
    {
        unsafe {
            let _ = libc::kill(-child_pid, libc::SIGKILL);
        }
        return;
    }

    if graceful {
        unsafe {
            let _ = libc::kill(child_pid, libc::SIGTERM);
        }
        let deadline = Instant::now() + Duration::from_millis(120);
        while Instant::now() < deadline {
            let w = unsafe { libc::waitpid(child_pid, &mut st, libc::WNOHANG) };
            if w == child_pid
                || (w < 0 && std::io::Error::last_os_error().raw_os_error() == Some(libc::ECHILD))
            {
                unsafe {
                    let _ = libc::kill(-child_pid, libc::SIGKILL);
                }
                return;
            }
            thread::sleep(Duration::from_millis(15));
        }
    }

    unsafe {
        let _ = libc::kill(-child_pid, libc::SIGKILL);
        let _ = libc::waitpid(child_pid, &mut st, 0);
    }
}
