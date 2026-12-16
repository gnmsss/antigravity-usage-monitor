use std::fs::{self, File, Metadata, OpenOptions};
use std::io::{ErrorKind, Read, Seek, SeekFrom, Write};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

static TEMP_NONCE: AtomicU64 = AtomicU64::new(1);

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum VersionedLoadResult<T> {
    Empty,
    Loaded(T),
    FutureVersion,
    Unreadable,
}

#[derive(Debug, Clone)]
pub struct ReadFileResult {
    pub data: Vec<u8>,
    pub mtime_ms: i64,
    pub len: u64,
}

pub fn metadata_is_symlink_or_reparse(meta: &Metadata) -> bool {
    if meta.file_type().is_symlink() {
        return true;
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0400;
        if (meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT) != 0 {
            return true;
        }
    }
    false
}

/// Checks whether `path` itself is a symlink or Windows directory junction without following it.
pub fn is_symlink(path: &Path) -> bool {
    fs::symlink_metadata(path)
        .map(|m| metadata_is_symlink_or_reparse(&m))
        .unwrap_or(false)
}

pub fn mtime_ms_from_metadata(meta: &Metadata) -> i64 {
    meta.modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

pub fn file_identity_token(meta: &Metadata) -> String {
    let mtime_ms = mtime_ms_from_metadata(meta);
    let len = meta.len();
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        format!("{}:{}:{}", meta.ino(), len, mtime_ms)
    }
    #[cfg(not(unix))]
    {
        format!("0:{len}:{mtime_ms}")
    }
}

pub fn file_inode_like(meta: &Metadata) -> u64 {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        meta.ino()
    }
    #[cfg(not(unix))]
    {
        // Windows std Metadata doesn't expose stable file index without extra handle calls;
        // rewrite detection relies on byteOffset + head FNV-1a fingerprint + mtime.
        let _ = meta;
        0
    }
}

/// Normalizes macOS root-owned `/var`, `/tmp`, `/etc` -> `/private/...` system symlinks.
pub fn normalize_darwin_system_prefix(path: &Path) -> PathBuf {
    #[cfg(target_os = "macos")]
    {
        use std::os::unix::fs::MetadataExt;
        let s = path.to_string_lossy();
        for prefix in ["/var", "/tmp", "/etc"] {
            if s == prefix || s.starts_with(&format!("{prefix}/")) {
                if let Ok(lst) = fs::symlink_metadata(prefix) {
                    if lst.file_type().is_symlink() && lst.uid() == 0 {
                        return PathBuf::from(format!("/private{s}"));
                    }
                }
            }
        }
    }
    path.to_path_buf()
}

fn absolutize_lexical(path: &Path) -> Option<PathBuf> {
    let joined = if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir().ok()?.join(path)
    };
    let mut out = PathBuf::new();
    for comp in joined.components() {
        match comp {
            Component::Prefix(p) => out.push(p.as_os_str()),
            Component::RootDir => out.push(comp.as_os_str()),
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            Component::Normal(seg) => out.push(seg),
        }
    }
    Some(out)
}

/// Verifies that every ancestor segment (and optionally the target itself) is free of symlinks
/// and Windows directory junctions/reparse points.
pub fn is_path_symlink_free(target_path: &Path, allow_missing: bool) -> bool {
    let Some(abs) = absolutize_lexical(target_path) else {
        return false;
    };
    let canonical = normalize_darwin_system_prefix(&abs);

    let mut current = PathBuf::new();
    for comp in canonical.components() {
        match comp {
            Component::Prefix(p) => {
                current.push(p.as_os_str());
            }
            Component::RootDir => {
                current.push(comp.as_os_str());
            }
            Component::Normal(seg) => {
                current.push(seg);
                match fs::symlink_metadata(&current) {
                    Ok(meta) => {
                        if metadata_is_symlink_or_reparse(&meta) {
                            return false;
                        }
                    }
                    Err(err) => {
                        if err.kind() == ErrorKind::NotFound && allow_missing {
                            return true;
                        }
                        return false;
                    }
                }
            }
            Component::CurDir | Component::ParentDir => {}
        }
    }
    true
}

pub fn is_directory_symlink_free(dir_path: &Path) -> bool {
    if !is_path_symlink_free(dir_path, false) {
        return false;
    }
    fs::symlink_metadata(dir_path)
        .map(|m| !metadata_is_symlink_or_reparse(&m) && m.is_dir())
        .unwrap_or(false)
}

pub fn is_missing_directory_symlink_free(dir_path: &Path) -> bool {
    if !is_path_symlink_free(dir_path, true) {
        return false;
    }
    match fs::symlink_metadata(dir_path) {
        Ok(_) => false,
        Err(err) => err.kind() == ErrorKind::NotFound,
    }
}

/// Computes a symlink-safe signature across `db_path` and SQLite sidecar files (`-wal`, `-shm`, `-journal`).
pub fn database_file_signature(db_path: &Path) -> Option<String> {
    if !is_path_symlink_free(db_path, false) {
        return None;
    }
    let main_meta = fs::symlink_metadata(db_path).ok()?;
    if metadata_is_symlink_or_reparse(&main_meta) || !main_meta.is_file() {
        return None;
    }
    let mut parts = vec![file_identity_token(&main_meta)];
    let base_str = db_path.as_os_str().to_os_string();
    for suffix in ["-wal", "-shm", "-journal"] {
        let mut sidecar = base_str.clone();
        sidecar.push(suffix);
        let sidecar_path = PathBuf::from(sidecar);
        match fs::symlink_metadata(&sidecar_path) {
            Ok(st) => {
                if metadata_is_symlink_or_reparse(&st) || !st.is_file() {
                    return None;
                }
                parts.push(file_identity_token(&st));
            }
            Err(err) if err.kind() == ErrorKind::NotFound => {
                parts.push("-".to_string());
            }
            Err(_) => return None,
        }
    }
    Some(parts.join("|"))
}

pub fn is_database_path_symlink_free(db_path: &Path) -> bool {
    database_file_signature(db_path).is_some()
}

pub fn open_regular_file_read_only(file_path: &Path) -> Option<(File, Metadata)> {
    if !is_path_symlink_free(file_path, false) {
        return None;
    }
    let lmeta = fs::symlink_metadata(file_path).ok()?;
    if metadata_is_symlink_or_reparse(&lmeta) || !lmeta.is_file() {
        return None;
    }

    let mut opts = OpenOptions::new();
    opts.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.custom_flags(libc::O_NOFOLLOW);
    }
    let file = opts.open(file_path).ok()?;
    let meta = file.metadata().ok()?;
    if !meta.is_file() {
        return None;
    }
    Some((file, meta))
}

pub fn pread_bytes(file: &mut File, offset: u64, max_count: usize) -> Option<Vec<u8>> {
    if max_count == 0 {
        return Some(Vec::new());
    }
    file.seek(SeekFrom::Start(offset)).ok()?;
    let mut buf = vec![0u8; max_count];
    let mut total = 0usize;
    while total < max_count {
        match file.read(&mut buf[total..]) {
            Ok(0) => break,
            Ok(n) => total += n,
            Err(err) if err.kind() == ErrorKind::Interrupted => continue,
            Err(_) => return None,
        }
    }
    buf.truncate(total);
    Some(buf)
}

pub fn read_regular_file_limited(file_path: &Path, max_bytes: usize) -> Option<ReadFileResult> {
    let (mut file, meta) = open_regular_file_read_only(file_path)?;
    if meta.len() > max_bytes as u64 {
        return None;
    }
    let mut data = Vec::with_capacity((meta.len() as usize).min(max_bytes));
    let mut chunk = [0u8; 16_384];
    loop {
        match file.read(&mut chunk) {
            Ok(0) => break,
            Ok(n) => {
                if data.len().saturating_add(n) > max_bytes {
                    return None;
                }
                data.extend_from_slice(&chunk[..n]);
            }
            Err(err) if err.kind() == ErrorKind::Interrupted => continue,
            Err(_) => return None,
        }
    }
    Some(ReadFileResult {
        data,
        mtime_ms: mtime_ms_from_metadata(&meta),
        len: meta.len(),
    })
}

/// 64-bit FNV-1a fingerprint matching Swift `VersionedJSONFileStore.fnv1a64` and TS `fnv1a64`.
pub fn fnv1a64(bytes: &[u8]) -> u64 {
    let mut hash: u64 = 14_695_981_039_346_656_037;
    const PRIME: u64 = 1_099_511_628_211;
    for &b in bytes {
        hash ^= b as u64;
        hash = hash.wrapping_mul(PRIME);
    }
    hash
}

pub fn backup_corrupt_file(file_path: &Path, now_ms: i64) {
    let Ok(meta) = fs::symlink_metadata(file_path) else {
        return;
    };
    if metadata_is_symlink_or_reparse(&meta) || !meta.is_file() {
        return;
    }
    let ts = (now_ms / 1000).max(0);
    let mut primary_os = file_path.as_os_str().to_os_string();
    primary_os.push(format!(".corrupt-{ts}.bak"));
    let primary = PathBuf::from(primary_os);
    if !primary.exists() {
        let _ = fs::rename(file_path, &primary);
        return;
    }
    let nonce = TEMP_NONCE.fetch_add(1, Ordering::Relaxed);
    let mut alt_os = file_path.as_os_str().to_os_string();
    alt_os.push(format!(".corrupt-{ts}-{nonce:x}.bak"));
    let _ = fs::rename(file_path, PathBuf::from(alt_os));
}

/// Loads a versioned JSON file safely:
/// - Refuses symlinks & Windows junctions
/// - Detects `version > supported_version` -> `FutureVersion` (read-only downgrade)
/// - Backs up corrupt regular files unless `read_only` is true.
pub fn load_versioned_json<T, F>(
    file_path: &Path,
    supported_version: u32,
    validate: F,
    now_ms: i64,
    max_bytes: usize,
    read_only: bool,
) -> VersionedLoadResult<T>
where
    F: FnOnce(&serde_json::Value) -> Option<T>,
{
    match fs::symlink_metadata(file_path) {
        Ok(meta) => {
            if metadata_is_symlink_or_reparse(&meta) || !meta.is_file() {
                return VersionedLoadResult::Unreadable;
            }
        }
        Err(err) if err.kind() == ErrorKind::NotFound => return VersionedLoadResult::Empty,
        Err(_) => return VersionedLoadResult::Unreadable,
    }

    let Some(read) = read_regular_file_limited(file_path, max_bytes) else {
        return VersionedLoadResult::Unreadable;
    };

    let parsed: serde_json::Value = match serde_json::from_slice(&read.data) {
        Ok(v) => v,
        Err(_) => {
            if !read_only {
                backup_corrupt_file(file_path, now_ms);
            }
            return VersionedLoadResult::Empty;
        }
    };

    if let Some(ver) = parsed.get("version").and_then(|v| v.as_f64()) {
        if ver.is_finite() {
            if ver > supported_version as f64 {
                return VersionedLoadResult::FutureVersion;
            }
            if (ver - supported_version as f64).abs() < 1e-9 {
                if let Some(validated) = validate(&parsed) {
                    return VersionedLoadResult::Loaded(validated);
                }
            }
        }
    }

    if !read_only {
        backup_corrupt_file(file_path, now_ms);
    }
    VersionedLoadResult::Empty
}

/// Ensures `dir_path` exists and no ancestor or leaf is a symlink / junction.
pub fn ensure_private_dir(dir_path: &Path) -> bool {
    let Some(resolved_target) = absolutize_lexical(dir_path) else {
        return false;
    };
    let mut missing = Vec::new();
    let mut current = resolved_target.clone();

    loop {
        match fs::symlink_metadata(&current) {
            Ok(meta) => {
                if metadata_is_symlink_or_reparse(&meta) || !meta.is_dir() {
                    return false;
                }
                break;
            }
            Err(err) if err.kind() == ErrorKind::NotFound => {
                missing.push(current.clone());
                let Some(parent) = current.parent() else {
                    return false;
                };
                if parent == current {
                    return false;
                }
                current = parent.to_path_buf();
            }
            Err(_) => return false,
        }
    }

    for seg in missing.into_iter().rev() {
        match fs::symlink_metadata(&seg) {
            Ok(meta) => {
                if metadata_is_symlink_or_reparse(&meta) || !meta.is_dir() {
                    return false;
                }
            }
            Err(err) if err.kind() == ErrorKind::NotFound => {
                #[cfg(unix)]
                {
                    use std::os::unix::fs::DirBuilderExt;
                    if fs::DirBuilder::new().mode(0o700).create(&seg).is_err() {
                        return false;
                    }
                }
                #[cfg(not(unix))]
                {
                    if fs::create_dir(&seg).is_err() {
                        return false;
                    }
                }
            }
            Err(_) => return false,
        }
    }

    let Ok(final_meta) = fs::symlink_metadata(&resolved_target) else {
        return false;
    };
    if metadata_is_symlink_or_reparse(&final_meta) || !final_meta.is_dir() {
        return false;
    }

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(&resolved_target, fs::Permissions::from_mode(0o700));
    }

    true
}

/// Atomically writes `data` to `file_path` via a same-directory exclusive temp file
/// (mode `0o600` on POSIX) and atomic rename, refusing symlink targets.
pub fn save_private_file_atomic(file_path: &Path, data: &[u8]) -> bool {
    let Some(dir) = file_path.parent() else {
        return false;
    };
    if !ensure_private_dir(dir) || is_symlink(file_path) {
        return false;
    }

    let base_name = file_path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("state.json");
    let pid = std::process::id();

    let mut opened: Option<(File, PathBuf)> = None;
    for _ in 0..4 {
        let nonce = TEMP_NONCE.fetch_add(1, Ordering::Relaxed);
        let ts = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let candidate = dir.join(format!(".{base_name}.tmp-{pid}-{ts:x}-{nonce:x}"));
        let mut opts = OpenOptions::new();
        opts.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
            opts.mode(0o600).custom_flags(libc::O_NOFOLLOW);
            let _ = PermissionsExt::from_mode;
        }
        match opts.open(&candidate) {
            Ok(f) => {
                opened = Some((f, candidate));
                break;
            }
            Err(err) if err.kind() == ErrorKind::AlreadyExists => continue,
            Err(_) => return false,
        }
    }

    let Some((mut file, tmp_path)) = opened else {
        return false;
    };

    let write_ok = (|| -> std::io::Result<()> {
        file.write_all(data)?;
        file.sync_all()?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = file.set_permissions(fs::Permissions::from_mode(0o600));
        }
        Ok(())
    })();

    drop(file);

    if write_ok.is_err() || is_symlink(file_path) {
        let _ = fs::remove_file(&tmp_path);
        return false;
    }

    if fs::rename(&tmp_path, file_path).is_err() {
        let _ = fs::remove_file(&tmp_path);
        return false;
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fnv1a64_matches_reference_vectors() {
        assert_eq!(fnv1a64(b""), 14_695_981_039_346_656_037);
        assert_eq!(fnv1a64(b"hello"), 0xa430_d846_80aa_bd0b);
    }

    #[test]
    fn versioned_json_detects_future_version_and_writes_atomically() {
        let dir = std::env::temp_dir().join(format!(
            "aum-fs-safe-test-{}-{}",
            std::process::id(),
            TEMP_NONCE.fetch_add(1, Ordering::Relaxed)
        ));
        let path = dir.join("state.json");

        assert!(save_private_file_atomic(
            &path,
            br#"{"version": 2, "future": true}"#
        ));
        let res = load_versioned_json(&path, 1, |_| Some(()), 1_700_000_000_000, 1024, false);
        assert_eq!(res, VersionedLoadResult::FutureVersion);

        // File must NOT have been backed up or modified on futureVersion.
        assert!(path.exists());
        let _ = fs::remove_dir_all(&dir);
    }
}
