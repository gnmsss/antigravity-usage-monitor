use std::collections::{HashMap, HashSet, VecDeque};
use std::fs;
use std::path::{Path, PathBuf};

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::fs_safe::{
    VersionedLoadResult, file_identity_token, is_directory_symlink_free, is_path_symlink_free,
    load_versioned_json, metadata_is_symlink_or_reparse, save_private_file_atomic,
};
use crate::paths::{SessionSource, infer_external_source_label, normalize_path_for_dedupe};

pub const DEFAULT_MAX_DEPTH: usize = 4;
pub const DEFAULT_MAX_VISITED_DIRECTORIES: usize = 300;

const SKIPPED_DIR_NAMES: &[&str] = &[
    ".git",
    "node_modules",
    ".Trash",
    "Caches",
    ".build",
    "DerivedData",
    "__pycache__",
    ".venv",
    "venv",
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiscoveredExternalSource {
    pub root_path: PathBuf,
    pub label: String,
    pub discovered_by: String,
    pub transcript_count: usize,
    pub has_conversations_dir: bool,
    pub has_summary_db: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DirectoryInspectionResult {
    FoundWithData {
        candidates: Vec<DiscoveredExternalSource>,
        hit_limit: bool,
    },
    FoundEmptyStructure {
        candidates: Vec<DiscoveredExternalSource>,
        hit_limit: bool,
    },
    ScanLimitReached {
        visited_count: usize,
        max_depth: usize,
    },
    NotDataDirectory,
    SymlinkRejected,
}

/// Silently probes known third-party Antigravity ACP storage directories (such as T3 Code)
/// without following symlinks or junctions and without reading any conversation content.
pub fn discover_known_sources(
    home_dir: &Path,
    excluded_default_roots: &[PathBuf],
) -> Vec<DiscoveredExternalSource> {
    let mut found = Vec::new();
    let mut seen: HashSet<String> = excluded_default_roots
        .iter()
        .map(|p| normalize_path_for_dedupe(p))
        .collect();

    let t3_base = home_dir
        .join(".t3")
        .join("userdata")
        .join("providers")
        .join("antigravity");

    if is_directory_symlink_free(&t3_base) {
        if let Ok(entries) = fs::read_dir(&t3_base) {
            let mut names: Vec<String> = entries
                .flatten()
                .filter_map(|e| e.file_name().into_string().ok())
                .filter(|n| !n.starts_with('.'))
                .collect();
            names.sort();

            for hash_name in names {
                let hash_dir = t3_base.join(&hash_name);
                if !is_directory_symlink_free(&hash_dir) {
                    continue;
                }
                let acp_dir = hash_dir.join("antigravity-acp");
                if !is_directory_symlink_free(&acp_dir) {
                    continue;
                }
                let key = normalize_path_for_dedupe(&acp_dir);
                if seen.contains(&key) {
                    continue;
                }
                if let Some(evaluated) =
                    evaluate_data_root(&acp_dir, Some("T3 Code"), Some("t3code"))
                {
                    seen.insert(key);
                    found.push(evaluated);
                }
            }
        }
    }

    found
}

/// Parses an `agy` process argv list to detect isolated `--gemini-dir` / `--app-data-dir` roots.
pub fn parse_agy_arguments(
    args: &[String],
    home_dir: &Path,
    excluded_default_roots: &[PathBuf],
) -> Option<DiscoveredExternalSource> {
    if args.is_empty() || args.iter().any(|a| a.contains("agy-silent-sync-")) {
        return None;
    }

    let mut gemini_dir_raw: Option<String> = None;
    let mut app_data_dir_raw: Option<String> = None;
    let mut saw_gemini = false;
    let mut saw_app_data = false;
    let mut invalid_empty = false;

    let mut idx = 1usize;
    while idx < args.len() {
        let arg = &args[idx];
        if arg == "--" {
            break;
        }
        if let Some(val) = arg
            .strip_prefix("--gemini-dir=")
            .or_else(|| arg.strip_prefix("--gemini_dir="))
        {
            saw_gemini = true;
            let t = val.trim();
            if t.is_empty() {
                invalid_empty = true;
            } else {
                gemini_dir_raw = Some(t.to_string());
            }
            idx += 1;
            continue;
        }
        if arg == "--gemini-dir" || arg == "--gemini_dir" {
            saw_gemini = true;
            if let Some(next) = args.get(idx + 1) {
                let t = next.trim();
                if next == "--" || t.is_empty() {
                    invalid_empty = true;
                    idx += 1;
                } else {
                    gemini_dir_raw = Some(t.to_string());
                    idx += 2;
                }
            } else {
                invalid_empty = true;
                idx += 1;
            }
            continue;
        }
        if let Some(val) = arg
            .strip_prefix("--app-data-dir=")
            .or_else(|| arg.strip_prefix("--app_data_dir="))
        {
            saw_app_data = true;
            let t = val.trim();
            if t.is_empty() {
                invalid_empty = true;
            } else {
                app_data_dir_raw = Some(t.to_string());
            }
            idx += 1;
            continue;
        }
        if arg == "--app-data-dir" || arg == "--app_data_dir" {
            saw_app_data = true;
            if let Some(next) = args.get(idx + 1) {
                let t = next.trim();
                if next == "--" || t.is_empty() {
                    invalid_empty = true;
                    idx += 1;
                } else {
                    app_data_dir_raw = Some(t.to_string());
                    idx += 2;
                }
            } else {
                invalid_empty = true;
                idx += 1;
            }
            continue;
        }
        idx += 1;
    }

    if invalid_empty || (!saw_gemini && !saw_app_data) {
        return None;
    }

    let effective_gemini = gemini_dir_raw.unwrap_or_else(|| ".gemini".to_string());
    let gemini_path = {
        let p = PathBuf::from(&effective_gemini);
        if p.is_absolute() {
            p
        } else {
            home_dir.join(p)
        }
    };

    let effective_app_data = app_data_dir_raw.unwrap_or_else(|| "antigravity-cli".to_string());
    let rel = effective_app_data.trim_start_matches(['/', '\\']);
    let combined = if rel.is_empty() {
        gemini_path
    } else {
        gemini_path.join(rel)
    };

    let combined_key = normalize_path_for_dedupe(&combined);
    if excluded_default_roots
        .iter()
        .any(|ex| normalize_path_for_dedupe(ex) == combined_key)
    {
        return None;
    }

    let label = infer_external_source_label(&combined);
    let discovered_by = if label == "T3 Code" {
        "t3code"
    } else if label == "Paseo" {
        "paseo"
    } else {
        "agy-process"
    };

    Some(DiscoveredExternalSource {
        root_path: combined,
        label,
        discovered_by: discovered_by.to_string(),
        transcript_count: 0,
        has_conversations_dir: false,
        has_summary_db: false,
    })
}

/// Inspects a user-chosen directory with bounded symlink-free BFS (4-state pre-check).
pub fn inspect_directory(
    dir_path: &Path,
    max_depth: usize,
    max_visited: usize,
) -> DirectoryInspectionResult {
    match fs::symlink_metadata(dir_path) {
        Ok(meta) => {
            if metadata_is_symlink_or_reparse(&meta) || !is_path_symlink_free(dir_path, false) {
                return DirectoryInspectionResult::SymlinkRejected;
            }
            if !meta.is_dir() {
                return DirectoryInspectionResult::NotDataDirectory;
            }
        }
        Err(_) => return DirectoryInspectionResult::NotDataDirectory,
    }

    // If the user selected `.../brain` directly, lift to its parent root when valid.
    if dir_path.file_name().and_then(|s| s.to_str()) == Some("brain") {
        if let Some(parent) = dir_path.parent() {
            if is_directory_symlink_free(parent) {
                if let Some(cand) = evaluate_data_root(parent, None, None) {
                    return if cand.transcript_count > 0 {
                        DirectoryInspectionResult::FoundWithData {
                            candidates: vec![cand],
                            hit_limit: false,
                        }
                    } else {
                        DirectoryInspectionResult::FoundEmptyStructure {
                            candidates: vec![cand],
                            hit_limit: false,
                        }
                    };
                }
            }
        }
    }

    if let Some(direct) = evaluate_data_root(dir_path, None, None) {
        return if direct.transcript_count > 0 {
            DirectoryInspectionResult::FoundWithData {
                candidates: vec![direct],
                hit_limit: false,
            }
        } else {
            DirectoryInspectionResult::FoundEmptyStructure {
                candidates: vec![direct],
                hit_limit: false,
            }
        };
    }

    let mut queue: VecDeque<(PathBuf, usize)> = VecDeque::new();
    let mut visited = 0usize;
    let mut hit_limit = false;
    let mut candidates = Vec::new();

    for child_name in sorted_child_dir_names(dir_path) {
        if SKIPPED_DIR_NAMES.contains(&child_name.as_str()) {
            continue;
        }
        if max_depth < 1 {
            hit_limit = true;
            break;
        }
        queue.push_back((dir_path.join(child_name), 1));
    }

    while let Some((node_path, depth)) = queue.pop_front() {
        if visited >= max_visited {
            hit_limit = true;
            break;
        }
        if !is_directory_symlink_free(&node_path) {
            continue;
        }
        visited += 1;

        if let Some(cand) = evaluate_data_root(&node_path, None, None) {
            candidates.push(cand);
            continue;
        }

        let children = sorted_child_dir_names(&node_path);
        if depth >= max_depth {
            if children
                .iter()
                .any(|c| !SKIPPED_DIR_NAMES.contains(&c.as_str()))
            {
                hit_limit = true;
            }
            continue;
        }

        for name in children {
            if SKIPPED_DIR_NAMES.contains(&name.as_str()) {
                continue;
            }
            if visited + queue.len() >= max_visited {
                hit_limit = true;
                break;
            }
            queue.push_back((node_path.join(name), depth + 1));
        }
    }

    if candidates.is_empty() {
        return if hit_limit {
            DirectoryInspectionResult::ScanLimitReached {
                visited_count: visited,
                max_depth,
            }
        } else {
            DirectoryInspectionResult::NotDataDirectory
        };
    }

    candidates.sort_by(|a, b| {
        b.transcript_count
            .cmp(&a.transcript_count)
            .then_with(|| a.root_path.cmp(&b.root_path))
    });

    if candidates.iter().any(|c| c.transcript_count > 0) {
        DirectoryInspectionResult::FoundWithData {
            candidates,
            hit_limit,
        }
    } else {
        DirectoryInspectionResult::FoundEmptyStructure {
            candidates,
            hit_limit,
        }
    }
}

fn sorted_child_dir_names(dir_path: &Path) -> Vec<String> {
    let Ok(rd) = fs::read_dir(dir_path) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for entry in rd.flatten() {
        let Ok(meta) = fs::symlink_metadata(entry.path()) else {
            continue;
        };
        if metadata_is_symlink_or_reparse(&meta) || !meta.is_dir() {
            continue;
        }
        if let Ok(name) = entry.file_name().into_string() {
            if !name.is_empty() {
                out.push(name);
            }
        }
    }
    out.sort();
    out
}

fn evaluate_data_root(
    root_path: &Path,
    override_label: Option<&str>,
    override_discoverer: Option<&str>,
) -> Option<DiscoveredExternalSource> {
    let brain_dir = root_path.join("brain");
    if !is_directory_symlink_free(&brain_dir) {
        return None;
    }

    let has_conversations_dir = is_directory_symlink_free(&root_path.join("conversations"));
    let summary_db = root_path.join("conversation_summaries.db");
    let has_summary_db = is_path_symlink_free(&summary_db, false)
        && fs::symlink_metadata(&summary_db)
            .map(|m| !metadata_is_symlink_or_reparse(&m) && m.is_file())
            .unwrap_or(false);

    let transcript_count = count_valid_transcripts(&brain_dir);
    if transcript_count == 0 && !has_conversations_dir && !has_summary_db {
        return None;
    }

    let label = override_label
        .map(ToString::to_string)
        .unwrap_or_else(|| infer_external_source_label(root_path));
    let discovered_by = override_discoverer.unwrap_or("directory").to_string();

    Some(DiscoveredExternalSource {
        root_path: root_path.to_path_buf(),
        label,
        discovered_by,
        transcript_count,
        has_conversations_dir,
        has_summary_db,
    })
}

fn count_valid_transcripts(brain_dir: &Path) -> usize {
    let Ok(rd) = fs::read_dir(brain_dir) else {
        return 0;
    };
    let mut count = 0usize;
    for entry in rd.flatten() {
        let name = entry.file_name();
        if name.to_string_lossy().starts_with('.') {
            continue;
        }
        let conv_dir = entry.path();
        if !is_directory_symlink_free(&conv_dir) {
            continue;
        }
        let transcript = conv_dir
            .join(".system_generated")
            .join("logs")
            .join("transcript.jsonl");
        if is_path_symlink_free(&transcript, false)
            && fs::symlink_metadata(&transcript)
                .map(|m| !metadata_is_symlink_or_reparse(&m) && m.is_file())
                .unwrap_or(false)
        {
            count += 1;
        }
    }
    count
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConversationAttributionEntry {
    pub source_id: String,
    pub kind: SessionSource,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct AttributionStorageFile {
    version: u32,
    updated_at: String,
    conversations: HashMap<String, ConversationAttributionEntry>,
}

fn validate_attribution_file(raw: &serde_json::Value) -> Option<AttributionStorageFile> {
    let obj = raw.as_object()?;
    if obj.get("version")?.as_u64()? != 1 {
        return None;
    }
    let raw_convs = obj.get("conversations")?.as_object()?;
    let mut conversations = HashMap::new();
    for (cid, val) in raw_convs {
        if cid.is_empty() {
            continue;
        }
        if let Ok(mut entry) = serde_json::from_value::<ConversationAttributionEntry>(val.clone()) {
            entry.label = entry
                .label
                .map(|s| s.trim().chars().take(40).collect::<String>())
                .filter(|s| !s.is_empty());
            conversations.insert(cid.clone(), entry);
        }
    }
    let updated_at = obj
        .get("updatedAt")
        .and_then(|v| v.as_str())
        .map(ToString::to_string)
        .unwrap_or_else(|| Utc::now().to_rfc3339());
    Some(AttributionStorageFile {
        version: 1,
        updated_at,
        conversations,
    })
}

pub struct SourceAttributionStore {
    pub file_path: PathBuf,
    legacy_read_only_path: Option<PathBuf>,
    conversations: HashMap<String, ConversationAttributionEntry>,
    loaded: bool,
    read_only_future_version: bool,
    last_legacy_signature: Option<String>,
}

impl SourceAttributionStore {
    pub fn new(file_path: PathBuf, legacy_read_only_path: Option<PathBuf>) -> Self {
        Self {
            file_path,
            legacy_read_only_path,
            conversations: HashMap::new(),
            loaded: false,
            read_only_future_version: false,
            last_legacy_signature: None,
        }
    }

    pub fn merge_and_persist(
        &mut self,
        updates: &HashMap<String, ConversationAttributionEntry>,
        now_ms: i64,
    ) -> HashMap<String, ConversationAttributionEntry> {
        let can_persist = self.ensure_loaded(now_ms);
        let mut dirty = self.sync_from_legacy_read_only(now_ms);

        for (cid, entry) in updates {
            if cid.is_empty() {
                continue;
            }
            if self.conversations.get(cid) != Some(entry) {
                self.conversations.insert(cid.clone(), entry.clone());
                dirty = true;
            }
        }

        if dirty && can_persist && !self.read_only_future_version {
            self.persist(now_ms);
        }

        self.conversations.clone()
    }

    fn ensure_loaded(&mut self, now_ms: i64) -> bool {
        if self.loaded {
            return !self.read_only_future_version;
        }
        match load_versioned_json(
            &self.file_path,
            1,
            validate_attribution_file,
            now_ms,
            16 * 1024 * 1024,
            false,
        ) {
            VersionedLoadResult::Unreadable => return false,
            VersionedLoadResult::FutureVersion => {
                self.read_only_future_version = true;
                self.loaded = true;
                return false;
            }
            VersionedLoadResult::Loaded(data) => {
                self.conversations = data.conversations;
            }
            VersionedLoadResult::Empty => {}
        }
        self.loaded = true;
        true
    }

    fn sync_from_legacy_read_only(&mut self, now_ms: i64) -> bool {
        let Some(ref legacy) = self.legacy_read_only_path else {
            return false;
        };
        if legacy == &self.file_path || !is_path_symlink_free(legacy, false) {
            return false;
        }
        let Ok(meta) = fs::symlink_metadata(legacy) else {
            return false;
        };
        if metadata_is_symlink_or_reparse(&meta) || !meta.is_file() {
            return false;
        }
        let sig = file_identity_token(&meta);
        if self.last_legacy_signature.as_deref() == Some(sig.as_str()) {
            return false;
        }
        self.last_legacy_signature = Some(sig);

        let VersionedLoadResult::Loaded(data) = load_versioned_json(
            legacy,
            1,
            validate_attribution_file,
            now_ms,
            16 * 1024 * 1024,
            true,
        ) else {
            return false;
        };

        let mut mutated = false;
        for (cid, entry) in data.conversations {
            if !self.conversations.contains_key(&cid) {
                self.conversations.insert(cid, entry);
                mutated = true;
            }
        }
        mutated
    }

    fn persist(&self, now_ms: i64) {
        let dt = DateTime::<Utc>::from_timestamp_millis(now_ms).unwrap_or_else(Utc::now);
        let payload = AttributionStorageFile {
            version: 1,
            updated_at: dt.to_rfc3339(),
            conversations: self.conversations.clone(),
        };
        if let Ok(bytes) = serde_json::to_vec(&payload) {
            let _ = save_private_file_atomic(&self.file_path, &bytes);
        }
    }
}


// =========================================================================
// ExternalSourceStore (`usage-monitor-sources-v1.json`)
// =========================================================================

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ExternalSourceStatus {
    Pending,
    Enabled,
    Disabled,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExternalSourceRecord {
    pub id: String,
    pub label: String,
    pub root_path: String,
    pub status: ExternalSourceStatus,
    pub origin: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub discovered_by: Option<String>,
    #[serde(default)]
    pub include_in_quota_calibration: bool,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SourcesStorageFile {
    version: u32,
    updated_at: String,
    sources: Vec<ExternalSourceRecord>,
    #[serde(default)]
    ignored_paths: Vec<String>,
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    retired_ids_by_path: HashMap<String, String>,
}

fn validate_sources_storage_file(raw: &serde_json::Value) -> Option<SourcesStorageFile> {
    let parsed: SourcesStorageFile = serde_json::from_value(raw.clone()).ok()?;
    if parsed.version != 1 {
        return None;
    }
    Some(parsed)
}

pub struct ExternalSourceStore {
    pub file_path: PathBuf,
    sources: Vec<ExternalSourceRecord>,
    ignored_paths: Vec<String>,
    retired_ids_by_path: HashMap<String, String>,
    loaded: bool,
    read_only_future_version: bool,
}

impl ExternalSourceStore {
    pub fn new(file_path: PathBuf) -> Self {
        Self {
            file_path,
            sources: Vec::new(),
            ignored_paths: Vec::new(),
            retired_ids_by_path: HashMap::new(),
            loaded: false,
            read_only_future_version: false,
        }
    }

    pub fn list(&mut self, now_ms: i64) -> Vec<ExternalSourceRecord> {
        self.ensure_loaded(now_ms);
        self.sources.clone()
    }

    pub fn register_discovered(
        &mut self,
        root_path: &Path,
        label: &str,
        discovered_by: &str,
        now_ms: i64,
    ) -> Option<ExternalSourceRecord> {
        if !root_path.is_absolute() || !is_directory_symlink_free(root_path) {
            return None;
        }
        if !self.ensure_loaded(now_ms) || self.read_only_future_version {
            return None;
        }
        let norm = normalize_path_for_dedupe(root_path);
        if self
            .ignored_paths
            .iter()
            .any(|p| normalize_path_for_dedupe(Path::new(p)) == norm)
        {
            return None;
        }
        if self
            .sources
            .iter()
            .any(|s| normalize_path_for_dedupe(Path::new(&s.root_path)) == norm)
        {
            return None;
        }

        let dt = DateTime::<Utc>::from_timestamp_millis(now_ms)
            .unwrap_or_else(Utc::now)
            .to_rfc3339();
        let id = self
            .retired_ids_by_path
            .remove(&norm)
            .unwrap_or_else(|| format!("ext-{}", crate::paths::sha256_hex_16(&norm)));
        let clean_label: String = label.trim().chars().take(40).collect();
        let entry = ExternalSourceRecord {
            id,
            label: if clean_label.is_empty() {
                infer_external_source_label(root_path)
            } else {
                clean_label
            },
            root_path: root_path.to_string_lossy().to_string(),
            status: ExternalSourceStatus::Enabled,
            origin: "discovered".to_string(),
            discovered_by: Some(discovered_by.to_string()),
            include_in_quota_calibration: false,
            created_at: dt.clone(),
            updated_at: dt,
        };
        self.sources.push(entry.clone());
        self.persist(now_ms);
        Some(entry)
    }

    pub fn add_manual_directory(
        &mut self,
        dir_path: &Path,
        now_ms: i64,
    ) -> Result<Vec<ExternalSourceRecord>, String> {
        if !self.ensure_loaded(now_ms) {
            return Err("数据源配置文件版本高于当前客户端，处于只读保护状态".to_string());
        }
        if self.read_only_future_version {
            return Err("数据源配置文件版本高于当前客户端，处于只读保护状态".to_string());
        }

        let candidates = match inspect_directory(dir_path, 4, 200) {
            DirectoryInspectionResult::FoundWithData { candidates, .. }
            | DirectoryInspectionResult::FoundEmptyStructure { candidates, .. } => candidates,
            DirectoryInspectionResult::NotDataDirectory => {
                return Err("该目录下未发现包含 brain/ 的 Antigravity 数据结构".to_string());
            }
            DirectoryInspectionResult::ScanLimitReached { max_depth, .. } => {
                return Err(format!(
                    "已超出目录最大探测深度（{max_depth} 层），请直接选择更接近 brain/ 的目录"
                ));
            }
            DirectoryInspectionResult::SymlinkRejected => {
                return Err("出于安全策略，拒绝添加符号链接或目录联接（Junction）".to_string());
            }
        };

        let dt = DateTime::<Utc>::from_timestamp_millis(now_ms)
            .unwrap_or_else(Utc::now)
            .to_rfc3339();
        let mut added = Vec::new();
        let mut changed = false;

        for cand in candidates {
            let norm = normalize_path_for_dedupe(&cand.root_path);
            let prev_len = self.ignored_paths.len();
            self.ignored_paths
                .retain(|p| normalize_path_for_dedupe(Path::new(p)) != norm);
            if self.ignored_paths.len() != prev_len {
                changed = true;
            }

            if let Some(existing) = self
                .sources
                .iter_mut()
                .find(|s| normalize_path_for_dedupe(Path::new(&s.root_path)) == norm)
            {
                if existing.status != ExternalSourceStatus::Enabled {
                    existing.status = ExternalSourceStatus::Enabled;
                    existing.updated_at = dt.clone();
                    changed = true;
                }
                added.push(existing.clone());
                continue;
            }

            let id = self
                .retired_ids_by_path
                .remove(&norm)
                .unwrap_or_else(|| format!("ext-{}", crate::paths::sha256_hex_16(&norm)));
            let clean_label: String = cand.label.trim().chars().take(40).collect();
            let entry = ExternalSourceRecord {
                id,
                label: if clean_label.is_empty() {
                    infer_external_source_label(&cand.root_path)
                } else {
                    clean_label
                },
                root_path: cand.root_path.to_string_lossy().to_string(),
                status: ExternalSourceStatus::Enabled,
                origin: "manual".to_string(),
                discovered_by: None,
                include_in_quota_calibration: false,
                created_at: dt.clone(),
                updated_at: dt.clone(),
            };
            self.sources.push(entry.clone());
            added.push(entry);
            changed = true;
        }

        if changed {
            self.persist(now_ms);
        }
        Ok(added)
    }

    pub fn remove(&mut self, id: &str, now_ms: i64) -> bool {
        if !self.ensure_loaded(now_ms) || self.read_only_future_version {
            return false;
        }
        let Some(pos) = self.sources.iter().position(|s| s.id == id) else {
            return false;
        };
        let removed = self.sources.remove(pos);
        let norm = normalize_path_for_dedupe(Path::new(&removed.root_path));
        self.retired_ids_by_path.insert(norm.clone(), removed.id);
        if removed.origin == "discovered"
            && !self
                .ignored_paths
                .iter()
                .any(|p| normalize_path_for_dedupe(Path::new(p)) == norm)
        {
            self.ignored_paths.push(removed.root_path);
        }
        self.persist(now_ms);
        true
    }

    pub fn set_enabled(&mut self, id: &str, enabled: bool, now_ms: i64) -> bool {
        if !self.ensure_loaded(now_ms) || self.read_only_future_version {
            return false;
        }
        let next = if enabled {
            ExternalSourceStatus::Enabled
        } else {
            ExternalSourceStatus::Disabled
        };
        let dt = DateTime::<Utc>::from_timestamp_millis(now_ms)
            .unwrap_or_else(Utc::now)
            .to_rfc3339();
        for entry in &mut self.sources {
            if entry.id == id {
                if entry.status == next {
                    return false;
                }
                entry.status = next;
                entry.updated_at = dt;
                self.persist(now_ms);
                return true;
            }
        }
        false
    }

    fn ensure_loaded(&mut self, now_ms: i64) -> bool {
        if self.loaded {
            return !self.read_only_future_version;
        }
        match load_versioned_json(
            &self.file_path,
            1,
            validate_sources_storage_file,
            now_ms,
            4 * 1024 * 1024,
            false,
        ) {
            VersionedLoadResult::Unreadable => return false,
            VersionedLoadResult::FutureVersion => {
                self.read_only_future_version = true;
                self.loaded = true;
                return false;
            }
            VersionedLoadResult::Loaded(data) => {
                self.sources = data.sources;
                self.ignored_paths = data.ignored_paths;
                self.retired_ids_by_path = data.retired_ids_by_path;
            }
            VersionedLoadResult::Empty => {}
        }
        self.loaded = true;
        true
    }

    fn persist(&self, now_ms: i64) {
        let dt = DateTime::<Utc>::from_timestamp_millis(now_ms)
            .unwrap_or_else(Utc::now)
            .to_rfc3339();
        let payload = SourcesStorageFile {
            version: 1,
            updated_at: dt,
            sources: self.sources.clone(),
            ignored_paths: self.ignored_paths.clone(),
            retired_ids_by_path: self.retired_ids_by_path.clone(),
        };
        if let Ok(bytes) = serde_json::to_vec_pretty(&payload) {
            let _ = save_private_file_atomic(&self.file_path, &bytes);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn manual_add_and_remove_directory_persists_cleanly() {
        let base = std::env::temp_dir().join(format!(
            "aum-ext-store-test-{}-{}",
            std::process::id(),
            Utc::now().timestamp_nanos_opt().unwrap_or(0)
        ));
        let empty_dir = base.join("not-a-data-dir");
        let valid_root = base.join("custom-client").join("antigravity-acp");
        let brain_conv = valid_root
            .join("brain")
            .join("conv-1")
            .join(".system_generated")
            .join("logs");
        fs::create_dir_all(&empty_dir).unwrap();
        fs::create_dir_all(&brain_conv).unwrap();
        fs::write(brain_conv.join("transcript.jsonl"), "{}\n").unwrap();

        let store_path = base.join("usage-monitor-sources-v1.json");
        let mut store = ExternalSourceStore::new(store_path.clone());
        let now_ms = 1_760_000_000_000;

        // Non-data directory should be rejected with a clear message.
        assert!(store.add_manual_directory(&empty_dir, now_ms).is_err());

        // Parent directory containing nested `antigravity-acp/brain` should succeed.
        let added = store
            .add_manual_directory(&base.join("custom-client"), now_ms)
            .unwrap();
        assert_eq!(added.len(), 1);
        assert_eq!(added[0].origin, "manual");
        assert_eq!(added[0].status, ExternalSourceStatus::Enabled);

        // Reload from disk and verify persistence + removal.
        let mut reloaded = ExternalSourceStore::new(store_path);
        let list = reloaded.list(now_ms);
        assert_eq!(list.len(), 1);
        assert!(reloaded.remove(&list[0].id, now_ms + 1000));
        assert!(reloaded.list(now_ms + 2000).is_empty());

        let _ = fs::remove_dir_all(&base);
    }
}
