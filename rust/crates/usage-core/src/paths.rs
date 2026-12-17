use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::fs_safe::{
    VersionedLoadResult, is_directory_symlink_free, is_missing_directory_symlink_free,
    is_path_symlink_free, load_versioned_json, normalize_darwin_system_prefix,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SessionSource {
    Desktop,
    Cli,
    External,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TranscriptSourcePaths {
    pub source: SessionSource,
    pub source_id: String,
    pub source_label: Option<String>,
    pub brain_dir: PathBuf,
    pub conversations_dir: Option<PathBuf>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedExternalSource {
    pub id: String,
    pub label: String,
    pub root_path: PathBuf,
    pub brain_dir: PathBuf,
    pub conversations_dir: Option<PathBuf>,
    pub summary_db_path: PathBuf,
    pub include_in_quota_calibration: bool,
    pub origin: ExternalSourceOrigin,
    pub alias_ids: Vec<String>,
    pub can_scan_filesystem: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExternalSourceOrigin {
    Config,
    Env,
    Discovered,
}

#[derive(Debug, Clone)]
pub struct ResolvedPaths {
    pub home_dir: PathBuf,
    /// Primary persistent data directory for the desktop app (or custom override).
    pub data_dir: PathBuf,
    pub brain_dir: PathBuf,
    pub conversations_dir: Option<PathBuf>,
    pub cli_brain_dir: Option<PathBuf>,
    pub cli_conversations_dir: Option<PathBuf>,
    pub transcript_sources: Vec<TranscriptSourcePaths>,
    pub snapshot_path: PathBuf,
    pub desktop_db_candidates: Vec<PathBuf>,
    pub cli_db_path: Option<PathBuf>,
    pub ledger_path: PathBuf,
    pub legacy_ledger_path: Option<PathBuf>,
    pub sources_path: PathBuf,
    pub attribution_path: PathBuf,
    pub legacy_attribution_path: Option<PathBuf>,
    pub topology_path: PathBuf,
    pub legacy_topology_path: Option<PathBuf>,
    pub read_alerts_path: PathBuf,
    pub preferences_path: PathBuf,
    pub hub_settings_path: PathBuf,
    pub hub_guard_cache_path: PathBuf,
    pub sources_config_candidates: Vec<PathBuf>,
    pub extra_data_dirs_env_raw: String,
    pub is_custom_brain_dir: bool,
}

#[derive(Debug, Clone, Default)]
pub struct PathResolverOptions {
    pub home_dir: Option<PathBuf>,
    pub data_dir: Option<PathBuf>,
    pub env_overrides: HashMap<String, String>,
    /// When true, uses plugin's dataDir (`~/.gemini/antigravity/plugin-data/antigravity-usage-monitor`)
    /// instead of OS AppData directory (used for 1:1 TS plugin parity verification).
    pub use_plugin_data_dir: bool,
}

pub fn sha256_hex_16(input: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(input.as_bytes());
    let digest = hasher.finalize();
    let mut out = String::with_capacity(16);
    for b in &digest[..8] {
        use std::fmt::Write;
        let _ = write!(&mut out, "{b:02x}");
    }
    out
}

pub fn normalize_path_for_dedupe(raw_path: &Path) -> String {
    let raw = raw_path.to_string_lossy().trim().to_string();
    if cfg!(windows) {
        let unified = raw.replace('/', "\\");
        let trimmed = unified.trim_end_matches('\\');
        if trimmed.is_empty() {
            unified.to_ascii_lowercase()
        } else {
            trimmed.to_ascii_lowercase()
        }
    } else {
        let trimmed = if raw.len() > 1 {
            raw.trim_end_matches('/')
        } else {
            raw.as_str()
        };
        trimmed.to_string()
    }
}

pub fn infer_external_source_label(root_path: &Path) -> String {
    let lower = root_path.to_string_lossy().to_ascii_lowercase();
    if lower.contains("/.t3/")
        || lower.contains("\\.t3\\")
        || lower.contains("/t3code/")
        || lower.contains("\\t3code\\")
    {
        return "T3 Code".to_string();
    }
    if lower.contains("/.paseo/") || lower.contains("\\.paseo\\") {
        return "Paseo".to_string();
    }
    let generic = [
        "antigravity-acp",
        "antigravity-cli",
        "antigravity",
        "data",
        ".gemini",
    ];
    if let Some(leaf) = root_path.file_name().and_then(|s| s.to_str()) {
        let leaf_trimmed = leaf.trim();
        if !leaf_trimmed.is_empty() && !generic.contains(&leaf_trimmed.to_ascii_lowercase().as_str())
        {
            return leaf_trimmed.chars().take(40).collect();
        }
    }
    if let Some(parent) = root_path
        .parent()
        .and_then(|p| p.file_name())
        .and_then(|s| s.to_str())
    {
        let parent_trimmed = parent.trim();
        if !parent_trimmed.is_empty()
            && parent_trimmed != "."
            && !generic.contains(&parent_trimmed.to_ascii_lowercase().as_str())
        {
            return parent_trimmed.chars().take(40).collect();
        }
    }
    "agy ACP".to_string()
}

pub fn parse_extra_data_dir_env(raw_env: &str, home_dir: &Path) -> Vec<(PathBuf, String)> {
    if raw_env.trim().is_empty() {
        return Vec::new();
    }
    let delimiter = if cfg!(windows) { ';' } else { ':' };
    let mut seen = HashSet::new();
    let mut results = Vec::new();

    for part in raw_env.split(delimiter) {
        let mut candidate = part.trim().to_string();
        if candidate.is_empty() {
            continue;
        }
        if (candidate.starts_with('"') && candidate.ends_with('"') && candidate.len() >= 2)
            || (candidate.starts_with('\'') && candidate.ends_with('\'') && candidate.len() >= 2)
        {
            candidate = candidate[1..candidate.len() - 1].trim().to_string();
        }
        if candidate.is_empty() {
            continue;
        }
        let path_buf = if let Some(rest) = candidate
            .strip_prefix("~/")
            .or_else(|| if cfg!(windows) { candidate.strip_prefix("~\\") } else { None })
        {
            home_dir.join(rest)
        } else {
            PathBuf::from(&candidate)
        };
        if !path_buf.is_absolute() {
            continue;
        }
        let key = normalize_path_for_dedupe(&path_buf);
        if seen.insert(key) {
            let label = infer_external_source_label(&path_buf);
            results.push((path_buf, label));
        }
    }
    results
}

fn dedupe_paths(items: Vec<PathBuf>) -> Vec<PathBuf> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for item in items {
        let s = item.to_string_lossy();
        if s.trim().is_empty() {
            continue;
        }
        let key = normalize_path_for_dedupe(&item);
        if seen.insert(key) {
            out.push(item);
        }
    }
    out
}

fn env_get(opts: &PathResolverOptions, key: &str) -> Option<String> {
    if let Some(val) = opts.env_overrides.get(key) {
        let t = val.trim();
        return if t.is_empty() { None } else { Some(t.to_string()) };
    }
    std::env::var(key).ok().and_then(|v| {
        let t = v.trim();
        if t.is_empty() { None } else { Some(t.to_string()) }
    })
}

pub fn default_home_dir() -> PathBuf {
    #[cfg(windows)]
    {
        if let Ok(p) = std::env::var("USERPROFILE") {
            if !p.trim().is_empty() {
                return PathBuf::from(p);
            }
        }
    }
    if let Ok(p) = std::env::var("HOME") {
        if !p.trim().is_empty() {
            return PathBuf::from(p);
        }
    }
    PathBuf::from(".")
}

pub fn default_desktop_data_dir(home_dir: &Path, opts: &PathResolverOptions) -> PathBuf {
    #[cfg(target_os = "macos")]
    {
        let _ = opts;
        home_dir
            .join("Library")
            .join("Application Support")
            .join("AntigravityUsageMonitor")
    }
    #[cfg(windows)]
    {
        if let Some(local_app_data) = env_get(opts, "LOCALAPPDATA") {
            return PathBuf::from(local_app_data).join("AntigravityUsageMonitor");
        }
        home_dir
            .join("AppData")
            .join("Local")
            .join("AntigravityUsageMonitor")
    }
    #[cfg(all(not(target_os = "macos"), not(windows)))]
    {
        if let Some(xdg) = env_get(opts, "XDG_DATA_HOME") {
            return PathBuf::from(xdg).join("antigravity-usage-monitor");
        }
        home_dir
            .join(".local")
            .join("share")
            .join("antigravity-usage-monitor")
    }
}

pub fn resolve_paths(options: &PathResolverOptions) -> ResolvedPaths {
    let home_dir = options.home_dir.clone().unwrap_or_else(default_home_dir);

    let plugin_data_dir = home_dir
        .join(".gemini")
        .join("antigravity")
        .join("plugin-data")
        .join("antigravity-usage-monitor");

    let desktop_data_dir = default_desktop_data_dir(&home_dir, options);

    let data_dir = options
        .data_dir
        .clone()
        .or_else(|| env_get(options, "AUM_DATA_DIR").map(PathBuf::from))
        .unwrap_or_else(|| {
            if options.use_plugin_data_dir {
                plugin_data_dir.clone()
            } else {
                desktop_data_dir.clone()
            }
        });

    let default_brain_dir = home_dir.join(".gemini").join("antigravity").join("brain");
    let explicit_brain = env_get(options, "AUM_BRAIN_DIR").map(PathBuf::from);
    let brain_dir = explicit_brain
        .clone()
        .unwrap_or_else(|| default_brain_dir.clone());
    let is_custom_brain_dir = explicit_brain.is_some()
        && normalize_path_for_dedupe(&brain_dir) != normalize_path_for_dedupe(&default_brain_dir);

    let conversations_dir = env_get(options, "AUM_CONVERSATIONS_DIR")
        .map(PathBuf::from)
        .or_else(|| {
            if !is_custom_brain_dir {
                Some(
                    home_dir
                        .join(".gemini")
                        .join("antigravity")
                        .join("conversations"),
                )
            } else {
                None
            }
        });

    let default_cli_brain = home_dir
        .join(".gemini")
        .join("antigravity-cli")
        .join("brain");
    let cli_brain_dir = env_get(options, "AUM_CLI_BRAIN_DIR")
        .map(PathBuf::from)
        .or_else(|| {
            if !is_custom_brain_dir {
                Some(default_cli_brain.clone())
            } else {
                None
            }
        });

    let cli_conversations_dir = cli_brain_dir.as_ref().and_then(|cli_b| {
        env_get(options, "AUM_CLI_CONVERSATIONS_DIR")
            .map(PathBuf::from)
            .or_else(|| {
                if normalize_path_for_dedupe(cli_b) == normalize_path_for_dedupe(&default_cli_brain)
                {
                    Some(
                        home_dir
                            .join(".gemini")
                            .join("antigravity-cli")
                            .join("conversations"),
                    )
                } else {
                    None
                }
            })
    });

    let mut transcript_sources = vec![TranscriptSourcePaths {
        source: SessionSource::Desktop,
        source_id: "desktop".to_string(),
        source_label: None,
        brain_dir: brain_dir.clone(),
        conversations_dir: conversations_dir.clone(),
    }];

    if let Some(ref cli_b) = cli_brain_dir {
        if normalize_path_for_dedupe(cli_b) != normalize_path_for_dedupe(&brain_dir) {
            transcript_sources.push(TranscriptSourcePaths {
                source: SessionSource::Cli,
                source_id: "cli".to_string(),
                source_label: None,
                brain_dir: cli_b.clone(),
                conversations_dir: cli_conversations_dir.clone(),
            });
        }
    }

    let snapshot_path = env_get(options, "AUM_SNAPSHOT_PATH")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            home_dir
                .join(".gemini")
                .join("antigravity-cli")
                .join("usage-monitor-snapshot.json")
        });

    let cli_db_path = env_get(options, "AUM_CLI_DB_PATH")
        .map(PathBuf::from)
        .or_else(|| {
            if !is_custom_brain_dir {
                Some(
                    home_dir
                        .join(".gemini")
                        .join("antigravity-cli")
                        .join("conversation_summaries.db"),
                )
            } else {
                None
            }
        });

    let gemini_desktop_db = home_dir
        .join(".gemini")
        .join("antigravity")
        .join("conversation_summaries.db");

    let default_desktop_dbs = {
        #[cfg(target_os = "macos")]
        {
            vec![
                home_dir
                    .join("Library")
                    .join("Application Support")
                    .join("Antigravity")
                    .join("conversation_summaries.db"),
                gemini_desktop_db,
            ]
        }
        #[cfg(windows)]
        {
            let app_data = env_get(options, "APPDATA")
                .map(PathBuf::from)
                .unwrap_or_else(|| home_dir.join("AppData").join("Roaming"));
            vec![
                app_data.join("Antigravity").join("conversation_summaries.db"),
                gemini_desktop_db,
            ]
        }
        #[cfg(all(not(target_os = "macos"), not(windows)))]
        {
            let xdg_cfg = env_get(options, "XDG_CONFIG_HOME")
                .map(PathBuf::from)
                .unwrap_or_else(|| home_dir.join(".config"));
            vec![
                xdg_cfg.join("Antigravity").join("conversation_summaries.db"),
                gemini_desktop_db,
            ]
        }
    };

    let desktop_db_candidates = if let Some(explicit) = env_get(options, "AUM_DESKTOP_DB_PATH") {
        dedupe_paths(vec![PathBuf::from(explicit)])
    } else if is_custom_brain_dir {
        Vec::new()
    } else {
        dedupe_paths(default_desktop_dbs)
    };

    // Read-only mirror path: if running in desktop dataDir, optionally mirror plugin-data;
    // if running in plugin-data, optionally mirror desktop dataDir.
    let mirror_dir = if let Some(explicit_legacy) = env_get(options, "AUM_LEGACY_MAC_DIR") {
        Some(PathBuf::from(explicit_legacy))
    } else if !is_custom_brain_dir {
        if normalize_path_for_dedupe(&data_dir) == normalize_path_for_dedupe(&plugin_data_dir) {
            Some(desktop_data_dir.clone())
        } else {
            Some(plugin_data_dir.clone())
        }
    } else {
        None
    };

    let sources_path = data_dir.join("usage-monitor-sources-v1.json");
    let sources_config_candidates = if let Some(explicit) = env_get(options, "AUM_SOURCES_PATH") {
        dedupe_paths(vec![PathBuf::from(explicit)])
    } else if is_custom_brain_dir {
        Vec::new()
    } else {
        let mut cands = vec![sources_path.clone()];
        if let Some(ref m) = mirror_dir {
            cands.push(m.join("usage-monitor-sources-v1.json"));
        }
        dedupe_paths(cands)
    };

    ResolvedPaths {
        home_dir,
        ledger_path: data_dir.join("usage-monitor-ledger-v1.json"),
        legacy_ledger_path: mirror_dir
            .as_ref()
            .map(|d| d.join("usage-monitor-ledger-v1.json")),
        sources_path,
        attribution_path: data_dir.join("usage-monitor-attribution-v1.json"),
        legacy_attribution_path: mirror_dir
            .as_ref()
            .map(|d| d.join("usage-monitor-attribution-v1.json")),
        topology_path: data_dir.join("usage-monitor-topology-v1.json"),
        legacy_topology_path: mirror_dir
            .as_ref()
            .map(|d| d.join("usage-monitor-topology-v1.json")),
        read_alerts_path: data_dir.join("usage-monitor-read-alerts-v1.json"),
        preferences_path: data_dir.join("usage-monitor-preferences-v1.json"),
        hub_settings_path: data_dir.join("usage-monitor-hub-v1.json"),
        hub_guard_cache_path: data_dir.join("usage-monitor-hub-guard-v1.json"),
        data_dir,
        brain_dir,
        conversations_dir,
        cli_brain_dir,
        cli_conversations_dir,
        transcript_sources,
        snapshot_path,
        desktop_db_candidates,
        cli_db_path,
        sources_config_candidates,
        extra_data_dirs_env_raw: env_get(options, "AUM_EXTRA_DATA_DIRS").unwrap_or_default(),
        is_custom_brain_dir,
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawExternalSourceEntry {
    id: String,
    label: String,
    root_path: String,
    status: String,
    #[serde(default)]
    include_in_quota_calibration: bool,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ExternalSourcesConfigFile {
    #[allow(dead_code)]
    version: u32,
    sources: Vec<RawExternalSourceEntry>,
    #[serde(default)]
    retired_ids_by_path: HashMap<String, String>,
    #[serde(default)]
    ignored_paths: Vec<String>,
}

fn validate_external_sources_config(raw: &serde_json::Value) -> Option<ExternalSourcesConfigFile> {
    let parsed: ExternalSourcesConfigFile = serde_json::from_value(raw.clone()).ok()?;
    if parsed.version != 1 {
        return None;
    }
    Some(parsed)
}

fn canonical_lookup_key(path: &Path) -> String {
    let canon = normalize_darwin_system_prefix(path);
    normalize_path_for_dedupe(&canon)
}

fn compute_root_alias_ids(
    root_path: &Path,
    lookup_key: &str,
    retired_id: Option<&str>,
    primary_id: &str,
) -> Vec<String> {
    let mut candidates = HashSet::new();
    let mut add_hashes = |v: &str| {
        let hex = sha256_hex_16(v);
        candidates.insert(format!("env-{hex}"));
        candidates.insert(format!("ext-{hex}"));
    };
    add_hashes(lookup_key);
    let raw_str = root_path.to_string_lossy();
    if !raw_str.is_empty() && raw_str.as_ref() != lookup_key {
        add_hashes(&raw_str);
    }
    if let Some(r) = retired_id {
        candidates.insert(r.to_string());
    }
    candidates.remove(primary_id);
    candidates.into_iter().collect()
}

fn evaluate_root_access(root_path: &Path, skip_fs_validation: bool) -> (bool, bool) {
    if skip_fs_validation {
        return (true, true);
    }
    let brain_dir = root_path.join("brain");
    if is_directory_symlink_free(root_path) && is_path_symlink_free(&brain_dir, true) {
        return (true, true);
    }
    if is_missing_directory_symlink_free(root_path) && is_path_symlink_free(&brain_dir, true) {
        return (true, false);
    }
    (false, false)
}

pub fn resolve_extra_sources(
    paths: &ResolvedPaths,
    discovered_roots: &[(PathBuf, String)],
    skip_fs_validation: bool,
) -> Vec<ResolvedExternalSource> {
    let mut excluded_keys = HashSet::new();
    if let Some(parent) = paths.brain_dir.parent() {
        excluded_keys.insert(canonical_lookup_key(parent));
    }
    excluded_keys.insert(canonical_lookup_key(&paths.brain_dir));
    if let Some(ref cli_brain) = paths.cli_brain_dir {
        if let Some(parent) = cli_brain.parent() {
            excluded_keys.insert(canonical_lookup_key(parent));
        }
        excluded_keys.insert(canonical_lookup_key(cli_brain));
    }

    let mut config_by_key: HashMap<String, RawExternalSourceEntry> = HashMap::new();
    let mut retired_by_key: HashMap<String, String> = HashMap::new();
    let mut ignored_keys: HashSet<String> = HashSet::new();

    for cfg_path in &paths.sources_config_candidates {
        let loaded = load_versioned_json(
            cfg_path,
            1,
            validate_external_sources_config,
            0,
            4 * 1024 * 1024,
            true,
        );
        let VersionedLoadResult::Loaded(cfg) = loaded else {
            continue;
        };
        for entry in cfg.sources {
            let p = PathBuf::from(entry.root_path.trim());
            if !p.is_absolute() {
                continue;
            }
            let key = canonical_lookup_key(&p);
            config_by_key.entry(key).or_insert(entry);
        }
        for (raw_p, retired_id) in cfg.retired_ids_by_path {
            let p = PathBuf::from(raw_p.trim());
            if p.is_absolute() && !retired_id.trim().is_empty() {
                retired_by_key
                    .entry(canonical_lookup_key(&p))
                    .or_insert_with(|| retired_id.trim().to_string());
            }
        }
        for raw_ign in cfg.ignored_paths {
            let p = PathBuf::from(raw_ign.trim());
            if p.is_absolute() {
                ignored_keys.insert(canonical_lookup_key(&p));
            }
        }
    }

    let mut out = Vec::new();
    let mut seen_roots = HashSet::new();

    // 1. Explicit env authorization (`AUM_EXTRA_DATA_DIRS`) overrides config disabled/ignored states.
    for (root_path, inferred_label) in
        parse_extra_data_dir_env(&paths.extra_data_dirs_env_raw, &paths.home_dir)
    {
        let lookup_key = canonical_lookup_key(&root_path);
        if excluded_keys.contains(&lookup_key) || !seen_roots.insert(lookup_key.clone()) {
            continue;
        }
        let (allowed, can_scan) = evaluate_root_access(&root_path, skip_fs_validation);
        if !allowed {
            continue;
        }
        let matching = config_by_key.get(&lookup_key);
        let retired = retired_by_key.get(&lookup_key).map(String::as_str);
        let raw_key = normalize_path_for_dedupe(&root_path);
        let primary_id = matching
            .map(|m| m.id.trim().to_string())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| format!("env-{}", sha256_hex_16(&raw_key)));
        let label = matching
            .map(|m| m.label.trim().to_string())
            .filter(|s| !s.is_empty())
            .unwrap_or(inferred_label);
        let conv_dir = root_path.join("conversations");
        let has_conv = can_scan && (skip_fs_validation || is_directory_symlink_free(&conv_dir));
        let alias_ids = compute_root_alias_ids(&root_path, &lookup_key, retired, &primary_id);
        out.push(ResolvedExternalSource {
            id: primary_id,
            label,
            brain_dir: root_path.join("brain"),
            conversations_dir: if has_conv { Some(conv_dir) } else { None },
            summary_db_path: root_path.join("conversation_summaries.db"),
            include_in_quota_calibration: matching
                .is_some_and(|m| m.include_in_quota_calibration),
            origin: ExternalSourceOrigin::Env,
            alias_ids,
            can_scan_filesystem: can_scan,
            root_path,
        });
    }

    // 2. Shared config files (`usage-monitor-sources-v1.json`) — strictly only `status == "enabled"`.
    for (lookup_key, entry) in &config_by_key {
        if entry.status != "enabled" {
            continue;
        }
        if excluded_keys.contains(lookup_key) || !seen_roots.insert(lookup_key.clone()) {
            continue;
        }
        let root_path = PathBuf::from(entry.root_path.trim());
        let (allowed, can_scan) = evaluate_root_access(&root_path, skip_fs_validation);
        if !allowed {
            continue;
        }
        let retired = retired_by_key.get(lookup_key).map(String::as_str);
        let conv_dir = root_path.join("conversations");
        let has_conv = can_scan && (skip_fs_validation || is_directory_symlink_free(&conv_dir));
        let primary_id = entry.id.trim().to_string();
        let label = {
            let trimmed = entry.label.trim();
            if trimmed.is_empty() {
                infer_external_source_label(&root_path)
            } else {
                trimmed.chars().take(40).collect()
            }
        };
        let alias_ids = compute_root_alias_ids(&root_path, lookup_key, retired, &primary_id);
        out.push(ResolvedExternalSource {
            id: primary_id,
            label,
            brain_dir: root_path.join("brain"),
            conversations_dir: if has_conv { Some(conv_dir) } else { None },
            summary_db_path: root_path.join("conversation_summaries.db"),
            include_in_quota_calibration: entry.include_in_quota_calibration,
            origin: ExternalSourceOrigin::Config,
            alias_ids,
            can_scan_filesystem: can_scan,
            root_path,
        });
    }

    // 3. Silently discovered local harness roots (e.g., T3 Code) unless explicitly disabled/ignored.
    for (root_path, inferred_label) in discovered_roots {
        if !root_path.is_absolute() {
            continue;
        }
        let lookup_key = canonical_lookup_key(root_path);
        if excluded_keys.contains(&lookup_key)
            || ignored_keys.contains(&lookup_key)
            || seen_roots.contains(&lookup_key)
        {
            continue;
        }
        if let Some(cfg) = config_by_key.get(&lookup_key) {
            if cfg.status == "disabled" {
                continue;
            }
        }
        let (allowed, can_scan) = evaluate_root_access(root_path, skip_fs_validation);
        if !allowed || !can_scan {
            continue;
        }
        seen_roots.insert(lookup_key.clone());
        let raw_key = normalize_path_for_dedupe(root_path);
        let primary_id = format!("ext-{}", sha256_hex_16(&raw_key));
        let retired = retired_by_key.get(&lookup_key).map(String::as_str);
        let conv_dir = root_path.join("conversations");
        let has_conv = skip_fs_validation || is_directory_symlink_free(&conv_dir);
        let alias_ids = compute_root_alias_ids(root_path, &lookup_key, retired, &primary_id);
        out.push(ResolvedExternalSource {
            id: primary_id,
            label: inferred_label.clone(),
            brain_dir: root_path.join("brain"),
            conversations_dir: if has_conv { Some(conv_dir) } else { None },
            summary_db_path: root_path.join("conversation_summaries.db"),
            include_in_quota_calibration: false,
            origin: ExternalSourceOrigin::Discovered,
            alias_ids,
            can_scan_filesystem: can_scan,
            root_path: root_path.clone(),
        });
    }

    out
}
