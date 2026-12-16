use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use chrono::DateTime;
use rusqlite::{Connection, OpenFlags};
use serde::{Deserialize, Serialize};

use crate::fs_safe::{database_file_signature, is_path_symlink_free, metadata_is_symlink_or_reparse};
use crate::paths::{SessionSource, normalize_path_for_dedupe};
use crate::topology::{
    CollaborationMode, PersistedTopologyEntry, RawTopologyInput, merge_raw_topology_rows,
    resolve_merged_topology,
};

pub const DEFAULT_MAX_STALE_MS: i64 = 6 * 3600 * 1000;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RunningAgentsPayload {
    pub available: bool,
    pub total_count: usize,
    pub desktop_count: usize,
    pub cli_count: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub external_count: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub external_labels: Option<Vec<String>>,
}

#[derive(Debug, Clone)]
pub struct ConversationMeta {
    pub conversation_id: String,
    pub title: String,
    pub source: Option<SessionSource>,
    pub source_label: Option<String>,
    pub is_running: bool,
    pub subagent_count: usize,
    pub last_modified_ms: Option<i64>,
    pub nesting_depth: u32,
    pub parent_conversation_id: String,
    pub agent_name: String,
    pub root_conversation_id: String,
    pub collaboration_mode: CollaborationMode,
    pub is_builtin_subagent: bool,
}

#[derive(Debug, Clone)]
pub struct ExternalAgentDbSource {
    pub source_id: String,
    pub label: String,
    pub db_path: PathBuf,
    pub brain_dir: Option<PathBuf>,
}

#[derive(Debug, Clone)]
pub struct AgentInspectionResult {
    pub running_agents: RunningAgentsPayload,
    pub conversations_by_id: HashMap<String, ConversationMeta>,
    pub live_topology_rows: Vec<RawTopologyInput>,
    pub swarm_coordinator_ids: HashSet<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct PreciseTimestamp {
    ms: i64,
    epoch_sec: i64,
    nanos: u32,
}

#[derive(Debug, Clone)]
struct RawSummaryRow {
    id: String,
    title: String,
    status: String,
    killed: i64,
    nesting_depth: u32,
    parent_id: String,
    agent_name: String,
    raw_source: String,
    last_modified_ms: Option<i64>,
    last_modified_precise: Option<PreciseTimestamp>,
}

fn parse_sqlite_timestamp_precise(val: rusqlite::types::ValueRef<'_>) -> Option<PreciseTimestamp> {
    match val {
        rusqlite::types::ValueRef::Integer(i) => {
            if i > 1_000_000_000_000 {
                let sec = i.div_euclid(1000);
                let rem_ms = i.rem_euclid(1000) as u32;
                Some(PreciseTimestamp {
                    ms: i,
                    epoch_sec: sec,
                    nanos: rem_ms * 1_000_000,
                })
            } else {
                Some(PreciseTimestamp {
                    ms: i.saturating_mul(1000),
                    epoch_sec: i,
                    nanos: 0,
                })
            }
        }
        rusqlite::types::ValueRef::Real(f) => {
            if !f.is_finite() {
                return None;
            }
            if f > 1e12 {
                let sec = (f / 1000.0).floor() as i64;
                let nanos = (((f - sec as f64 * 1000.0) * 1e6).round() as i64)
                    .clamp(0, 999_999_999) as u32;
                Some(PreciseTimestamp {
                    ms: f.round() as i64,
                    epoch_sec: sec,
                    nanos,
                })
            } else {
                let sec = f.floor() as i64;
                let nanos = (((f - sec as f64) * 1e9).round() as i64)
                    .clamp(0, 999_999_999) as u32;
                Some(PreciseTimestamp {
                    ms: (f * 1000.0).round() as i64,
                    epoch_sec: sec,
                    nanos,
                })
            }
        }
        rusqlite::types::ValueRef::Text(bytes) => {
            let s = std::str::from_utf8(bytes).ok()?;
            parse_sqlite_timestamp_str(s)
        }
        _ => None,
    }
}

pub fn parse_sqlite_timestamp_ms(raw: &str) -> Option<i64> {
    parse_sqlite_timestamp_str(raw).map(|p| p.ms)
}

fn parse_sqlite_timestamp_str(raw: &str) -> Option<PreciseTimestamp> {
    let mut normalized = raw.trim().to_string();
    if normalized.is_empty() {
        return None;
    }
    if normalized.len() > 10 && normalized.as_bytes()[10] == b' ' {
        normalized.replace_range(10..11, "T");
    }

    let mut nanos: u32 = 0;
    let search_start = normalized.find('T').map_or(0, |i| i + 1);
    if let Some(rel_dot) = normalized[search_start..].find('.') {
        let dot_idx = search_start + rel_dot;
        let mut end_idx = dot_idx + 1;
        while end_idx < normalized.len() && normalized.as_bytes()[end_idx].is_ascii_digit() {
            end_idx += 1;
        }
        let frac = &normalized[dot_idx + 1..end_idx];
        if !frac.is_empty() {
            let mut padded = frac.chars().take(9).collect::<String>();
            while padded.len() < 9 {
                padded.push('0');
            }
            nanos = padded.parse::<u32>().unwrap_or(0);
        }
        normalized = format!("{}{}", &normalized[..dot_idx], &normalized[end_idx..]);
    }

    if let Some(t_idx) = normalized.find('T') {
        let time_part = &normalized[t_idx + 1..];
        let has_tz = time_part.contains('Z')
            || time_part.contains('z')
            || time_part.contains('+')
            || time_part.contains('-');
        if !has_tz {
            normalized.push('Z');
        }
    }

    let dt = DateTime::parse_from_rfc3339(&normalized).ok()?;
    let epoch_sec = dt.timestamp();
    let ms = epoch_sec.saturating_mul(1000) + (nanos / 1_000_000) as i64;
    Some(PreciseTimestamp {
        ms,
        epoch_sec,
        nanos,
    })
}

fn is_newer_precise(incoming: Option<PreciseTimestamp>, existing: Option<PreciseTimestamp>) -> bool {
    match (incoming, existing) {
        (None, _) => false,
        (Some(_), None) => true,
        (Some(a), Some(b)) => {
            if a.epoch_sec != b.epoch_sec {
                a.epoch_sec > b.epoch_sec
            } else {
                a.nanos > b.nanos
            }
        }
    }
}

struct CachedDbRows {
    signature: Option<String>,
    rows: Vec<RawSummaryRow>,
}

#[derive(Default)]
pub struct AgentInspectionCache {
    by_path: HashMap<String, CachedDbRows>,
}

enum RawDbReadResult {
    Success(Vec<RawSummaryRow>),
    Busy,
    Unavailable,
}

fn read_raw_rows_from_database(db_path: &Path) -> RawDbReadResult {
    let conn = match Connection::open_with_flags(
        db_path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    ) {
        Ok(c) => c,
        Err(err) => {
            if is_sqlite_busy(&err) {
                return RawDbReadResult::Busy;
            }
            return RawDbReadResult::Unavailable;
        }
    };
    let _ = conn.busy_timeout(Duration::from_millis(500));

    let mut col_names = HashSet::new();
    match conn.prepare("PRAGMA table_info(conversation_summaries)") {
        Ok(mut stmt) => {
            let Ok(iter) = stmt.query_map([], |row| row.get::<_, String>(1)) else {
                return RawDbReadResult::Unavailable;
            };
            for col in iter.flatten() {
                let t = col.trim();
                if !t.is_empty() {
                    col_names.insert(t.to_string());
                }
            }
        }
        Err(err) => {
            if is_sqlite_busy(&err) {
                return RawDbReadResult::Busy;
            }
            return RawDbReadResult::Unavailable;
        }
    }

    if !col_names.contains("conversation_id")
        || !col_names.contains("parent_conversation_id")
        || !col_names.contains("nesting_depth")
    {
        return RawDbReadResult::Unavailable;
    }

    let has_agent_name = col_names.contains("agent_name");
    let has_source = col_names.contains("source");
    let agent_expr = if has_agent_name { "agent_name" } else { "''" };
    let source_expr = if has_source { "source" } else { "''" };

    let sql = format!(
        "SELECT conversation_id, title, status, killed, nesting_depth, parent_conversation_id, {agent_expr}, {source_expr}, last_modified_time \
         FROM conversation_summaries ORDER BY last_modified_time DESC"
    );

    let mut stmt = match conn.prepare(&sql) {
        Ok(s) => s,
        Err(err) => {
            return if is_sqlite_busy(&err) {
                RawDbReadResult::Busy
            } else {
                RawDbReadResult::Unavailable
            };
        }
    };

    let mut rows = Vec::new();
    let iter = match stmt.query_map([], |row| {
        let id: String = row.get::<_, Option<String>>(0)?.unwrap_or_default();
        let title: String = row.get::<_, Option<String>>(1)?.unwrap_or_default();
        let status: String = row.get::<_, Option<String>>(2)?.unwrap_or_default();
        let killed: i64 = row.get::<_, Option<i64>>(3)?.unwrap_or(0);
        let depth: i64 = row.get::<_, Option<i64>>(4)?.unwrap_or(0);
        let parent_id: String = row.get::<_, Option<String>>(5)?.unwrap_or_default();
        let agent_name: String = row.get::<_, Option<String>>(6)?.unwrap_or_default();
        let raw_source: String = row.get::<_, Option<String>>(7)?.unwrap_or_default();
        let ts = row
            .get_ref(8)
            .ok()
            .and_then(parse_sqlite_timestamp_precise);
        Ok(RawSummaryRow {
            id: id.trim().to_string(),
            title: title.trim().to_string(),
            status,
            killed,
            nesting_depth: depth.max(0) as u32,
            parent_id: parent_id.trim().to_string(),
            agent_name: agent_name.trim().to_string(),
            raw_source: raw_source.trim().to_string(),
            last_modified_ms: ts.map(|t| t.ms),
            last_modified_precise: ts,
        })
    }) {
        Ok(it) => it,
        Err(err) => {
            return if is_sqlite_busy(&err) {
                RawDbReadResult::Busy
            } else {
                RawDbReadResult::Unavailable
            };
        }
    };

    for item in iter {
        match item {
            Ok(r) if !r.id.is_empty() => rows.push(r),
            Ok(_) => {}
            Err(err) => {
                return if is_sqlite_busy(&err) {
                    RawDbReadResult::Busy
                } else {
                    RawDbReadResult::Unavailable
                };
            }
        }
    }

    RawDbReadResult::Success(rows)
}

fn is_sqlite_busy(err: &rusqlite::Error) -> bool {
    match err {
        rusqlite::Error::SqliteFailure(code, _) => matches!(
            code.code,
            rusqlite::ErrorCode::DatabaseBusy | rusqlite::ErrorCode::DatabaseLocked
        ),
        _ => {
            let msg = err.to_string().to_ascii_lowercase();
            msg.contains("busy") || msg.contains("locked")
        }
    }
}

fn load_raw_rows_with_cache(
    db_path: &Path,
    cache: Option<&mut AgentInspectionCache>,
) -> Option<Vec<RawSummaryRow>> {
    let norm_key = normalize_path_for_dedupe(db_path);
    let pre_sig = database_file_signature(db_path);
    let Some(pre_sig) = pre_sig else {
        if let Some(c) = cache {
            c.by_path.remove(&norm_key);
        }
        return None;
    };

    if let Some(ref c) = cache {
        if let Some(entry) = c.by_path.get(&norm_key) {
            if entry.signature.as_deref() == Some(pre_sig.as_str()) {
                return Some(entry.rows.clone());
            }
        }
    }

    match read_raw_rows_from_database(db_path) {
        RawDbReadResult::Success(rows) => {
            let post_sig = database_file_signature(db_path)?;
            if let Some(c) = cache {
                c.by_path.insert(
                    norm_key,
                    CachedDbRows {
                        signature: if post_sig == pre_sig {
                            Some(pre_sig)
                        } else {
                            None
                        },
                        rows: rows.clone(),
                    },
                );
            }
            Some(rows)
        }
        RawDbReadResult::Busy => cache
            .and_then(|c| c.by_path.get(&norm_key))
            .map(|e| e.rows.clone()),
        RawDbReadResult::Unavailable => {
            if let Some(c) = cache {
                c.by_path.remove(&norm_key);
            }
            None
        }
    }
}

fn reconcile_duplicate_raw_rows(per_db_rows: &[Vec<RawSummaryRow>]) -> Vec<RawSummaryRow> {
    let mut by_id: HashMap<String, RawSummaryRow> = HashMap::new();
    for rows in per_db_rows {
        for row in rows {
            if let Some(existing) = by_id.get_mut(&row.id) {
                if is_newer_precise(row.last_modified_precise, existing.last_modified_precise) {
                    let fallback_title = existing.title.clone();
                    let fallback_source = existing.raw_source.clone();
                    let mut next = row.clone();
                    if next.title.is_empty() {
                        next.title = fallback_title;
                    }
                    if next.raw_source.is_empty() {
                        next.raw_source = fallback_source;
                    }
                    *existing = next;
                } else if existing.title.is_empty() && !row.title.is_empty() {
                    existing.title = row.title.clone();
                    if existing.raw_source.is_empty() {
                        existing.raw_source = row.raw_source.clone();
                    }
                }
            } else {
                by_id.insert(row.id.clone(), row.clone());
            }
        }
    }
    by_id.into_values().collect()
}

fn summarize_source_rows(
    rows: &[RawSummaryRow],
    cutoff_ms: i64,
    source: SessionSource,
    source_label: Option<&str>,
) -> (HashSet<String>, HashMap<String, ConversationMeta>) {
    let is_mirrored_cli =
        |r: &RawSummaryRow| source == SessionSource::Desktop && r.raw_source == "CORTEX_TRAJECTORY_SOURCE_CLI";

    let active_running: Vec<&RawSummaryRow> = rows
        .iter()
        .filter(|r| {
            !is_mirrored_cli(r)
                && r.status == "CASCADE_RUN_STATUS_RUNNING"
                && r.killed == 0
                && r.last_modified_ms.is_some_and(|ms| ms >= cutoff_ms)
        })
        .collect();

    let top_level_ids: HashSet<String> = active_running
        .iter()
        .filter(|r| r.nesting_depth == 0)
        .map(|r| r.id.clone())
        .collect();

    let mut parent_by_id: HashMap<&str, &str> = HashMap::new();
    for r in &active_running {
        if !r.parent_id.is_empty() {
            parent_by_id.insert(r.id.as_str(), r.parent_id.as_str());
        }
    }

    let mut subagent_counts: HashMap<String, usize> = HashMap::new();
    for r in &active_running {
        if r.nesting_depth == 0 {
            continue;
        }
        let mut cursor = r.parent_id.as_str();
        let mut visited = HashSet::new();
        visited.insert(r.id.as_str());
        while !cursor.is_empty() && visited.insert(cursor) {
            if top_level_ids.contains(cursor) {
                *subagent_counts.entry(cursor.to_string()).or_insert(0) += 1;
                break;
            }
            cursor = parent_by_id.get(cursor).copied().unwrap_or("");
        }
    }

    let mut meta_by_id = HashMap::new();
    for r in rows {
        let mirrored = is_mirrored_cli(r);
        let effective_source = if mirrored {
            SessionSource::Cli
        } else {
            source
        };
        let is_running = !mirrored && top_level_ids.contains(&r.id);
        meta_by_id.insert(
            r.id.clone(),
            ConversationMeta {
                conversation_id: r.id.clone(),
                title: r.title.clone(),
                source: Some(effective_source),
                source_label: if !mirrored {
                    source_label.map(ToString::to_string)
                } else {
                    None
                },
                is_running,
                subagent_count: subagent_counts.get(&r.id).copied().unwrap_or(0),
                last_modified_ms: r.last_modified_ms,
                nesting_depth: r.nesting_depth,
                parent_conversation_id: r.parent_id.clone(),
                agent_name: r.agent_name.clone(),
                root_conversation_id: r.id.clone(),
                collaboration_mode: CollaborationMode::Solo,
                is_builtin_subagent: false,
            },
        );
    }

    (top_level_ids, meta_by_id)
}

fn has_regular_swarm_marker(brain_dirs: &[PathBuf], conversation_id: &str) -> bool {
    for brain_dir in brain_dirs {
        let marker = brain_dir
            .join(conversation_id)
            .join(".system_generated")
            .join("swarm")
            .join("swarm.json");
        if !is_path_symlink_free(&marker, false) {
            continue;
        }
        if let Ok(meta) = fs::symlink_metadata(&marker) {
            if !metadata_is_symlink_or_reparse(&meta) && meta.is_file() {
                return true;
            }
        }
    }
    false
}

pub struct AgentInspectionOptions<'a> {
    pub desktop_db_candidates: &'a [PathBuf],
    pub cli_db_path: Option<&'a Path>,
    pub external_sources: &'a [ExternalAgentDbSource],
    pub brain_dirs: &'a [PathBuf],
    pub now_ms: i64,
    pub max_stale_ms: i64,
    pub persisted_topology: &'a HashMap<String, PersistedTopologyEntry>,
    pub derived_parent_by_conversation_id: &'a HashMap<String, String>,
}

pub fn inspect_running_agents(
    options: &AgentInspectionOptions<'_>,
    mut cache: Option<&mut AgentInspectionCache>,
) -> AgentInspectionResult {
    let mut brain_dirs: Vec<PathBuf> = options.brain_dirs.to_vec();
    for ext in options.external_sources {
        if let Some(ref bd) = ext.brain_dir {
            if !brain_dirs.contains(bd) {
                brain_dirs.push(bd.clone());
            }
        }
    }

    let cutoff_ms = options.now_ms - options.max_stale_ms;
    let mut any_available = false;
    let mut desktop_running_ids: HashSet<String> = HashSet::new();
    let mut cli_running_ids: HashSet<String> = HashSet::new();
    let mut external_running_ids: HashSet<String> = HashSet::new();
    let mut external_labels: HashSet<String> = HashSet::new();
    let mut conversations_by_id: HashMap<String, ConversationMeta> = HashMap::new();
    let mut per_db_topology_rows: Vec<Vec<RawTopologyInput>> = Vec::new();
    let mut seen_dbs: HashSet<String> = HashSet::new();

    let merge_display = |conversations_by_id: &mut HashMap<String, ConversationMeta>,
                         meta_by_id: HashMap<String, ConversationMeta>| {
        for (id, meta) in meta_by_id {
            if let Some(existing) = conversations_by_id.get_mut(&id) {
                let incoming_ts = meta.last_modified_ms.unwrap_or(i64::MIN);
                let existing_ts = existing.last_modified_ms.unwrap_or(i64::MIN);
                let prefer_incoming = (meta.is_running && !existing.is_running)
                    || (meta.is_running == existing.is_running && incoming_ts > existing_ts);
                if prefer_incoming {
                    let prev_title = existing.title.clone();
                    let prev_label = existing.source_label.clone();
                    let mut next = meta;
                    if next.title.is_empty() {
                        next.title = prev_title;
                    }
                    if next.source_label.is_none() {
                        next.source_label = prev_label;
                    }
                    *existing = next;
                } else {
                    if existing.title.is_empty() && !meta.title.is_empty() {
                        existing.title = meta.title;
                    }
                    if existing.source_label.is_none() && meta.source_label.is_some() {
                        existing.source_label = meta.source_label;
                    }
                }
            } else {
                conversations_by_id.insert(id, meta);
            }
        }
    };

    let mut load_db = |db_path: &Path| -> Option<Vec<RawSummaryRow>> {
        let norm = normalize_path_for_dedupe(db_path);
        if norm.is_empty() || !seen_dbs.insert(norm) {
            return None;
        }
        let rows = load_raw_rows_with_cache(db_path, cache.as_deref_mut())?;
        any_available = true;
        per_db_topology_rows.push(
            rows.iter()
                .map(|r| RawTopologyInput {
                    conversation_id: r.id.clone(),
                    parent_conversation_id: r.parent_id.clone(),
                    agent_name: r.agent_name.clone(),
                    nesting_depth: r.nesting_depth as i64,
                })
                .collect(),
        );
        Some(rows)
    };

    let mut desktop_groups = Vec::new();
    for cand in options.desktop_db_candidates {
        if let Some(rows) = load_db(cand) {
            desktop_groups.push(rows);
        }
    }
    if !desktop_groups.is_empty() {
        let reconciled = reconcile_duplicate_raw_rows(&desktop_groups);
        let (running, metas) = summarize_source_rows(&reconciled, cutoff_ms, SessionSource::Desktop, None);
        desktop_running_ids.extend(running);
        merge_display(&mut conversations_by_id, metas);
    }

    if let Some(cli_db) = options.cli_db_path {
        if let Some(rows) = load_db(cli_db) {
            let (running, metas) = summarize_source_rows(&rows, cutoff_ms, SessionSource::Cli, None);
            cli_running_ids.extend(running);
            merge_display(&mut conversations_by_id, metas);
        }
    }

    for ext in options.external_sources {
        if let Some(rows) = load_db(&ext.db_path) {
            let (running, metas) = summarize_source_rows(
                &rows,
                cutoff_ms,
                SessionSource::External,
                Some(ext.label.as_str()),
            );
            if !running.is_empty() && !ext.label.is_empty() {
                external_labels.insert(ext.label.clone());
            }
            external_running_ids.extend(running);
            merge_display(&mut conversations_by_id, metas);
        }
    }

    let mut live_topology_rows = merge_raw_topology_rows(&per_db_topology_rows);
    if !options.derived_parent_by_conversation_id.is_empty() {
        let mut idx_by_id: HashMap<String, usize> = HashMap::new();
        for (i, r) in live_topology_rows.iter().enumerate() {
            idx_by_id.entry(r.conversation_id.clone()).or_insert(i);
        }
        for (cid, parent_id) in options.derived_parent_by_conversation_id {
            if cid.is_empty() || parent_id.is_empty() || cid.eq_ignore_ascii_case(parent_id) {
                continue;
            }
            if let Some(&idx) = idx_by_id.get(cid) {
                if live_topology_rows[idx].parent_conversation_id.is_empty() {
                    live_topology_rows[idx].parent_conversation_id = parent_id.clone();
                    live_topology_rows[idx].nesting_depth =
                        live_topology_rows[idx].nesting_depth.max(1);
                }
            } else {
                idx_by_id.insert(cid.clone(), live_topology_rows.len());
                live_topology_rows.push(RawTopologyInput {
                    conversation_id: cid.clone(),
                    parent_conversation_id: parent_id.clone(),
                    agent_name: String::new(),
                    nesting_depth: 1,
                });
            }
        }
    }

    let mut candidate_parents = HashSet::new();
    for r in &live_topology_rows {
        if !r.parent_conversation_id.is_empty() {
            candidate_parents.insert(r.parent_conversation_id.clone());
        }
    }
    for entry in options.persisted_topology.values() {
        if let Some(ref p) = entry.parent_conversation_id {
            candidate_parents.insert(p.clone());
        }
    }

    let mut swarm_coordinator_ids = HashSet::new();
    if !brain_dirs.is_empty() {
        for pid in candidate_parents {
            if has_regular_swarm_marker(&brain_dirs, &pid) {
                swarm_coordinator_ids.insert(pid);
            }
        }
    }

    let (nodes, _) = resolve_merged_topology(
        &live_topology_rows,
        &swarm_coordinator_ids,
        options.persisted_topology,
    );

    for (cid, node) in nodes {
        if let Some(existing) = conversations_by_id.get_mut(&cid) {
            existing.parent_conversation_id = node.parent_conversation_id;
            existing.root_conversation_id = node.root_conversation_id;
            existing.nesting_depth = node.nesting_depth;
            existing.collaboration_mode = node.mode;
            existing.is_builtin_subagent = node.is_builtin_subagent;
            if !node.agent_name.is_empty() {
                existing.agent_name = node.agent_name;
            }
        } else {
            conversations_by_id.insert(
                cid.clone(),
                ConversationMeta {
                    conversation_id: cid,
                    title: String::new(),
                    source: None,
                    source_label: None,
                    is_running: false,
                    subagent_count: 0,
                    last_modified_ms: None,
                    nesting_depth: node.nesting_depth,
                    parent_conversation_id: node.parent_conversation_id,
                    agent_name: node.agent_name,
                    root_conversation_id: node.root_conversation_id,
                    collaboration_mode: node.mode,
                    is_builtin_subagent: node.is_builtin_subagent,
                },
            );
        }
    }

    let desktop_count = desktop_running_ids.len();
    let cli_count = cli_running_ids.len();
    let external_count = external_running_ids.len();
    let mut labels_vec: Vec<String> = external_labels.into_iter().collect();
    labels_vec.sort();

    AgentInspectionResult {
        running_agents: RunningAgentsPayload {
            available: any_available,
            total_count: desktop_count + cli_count + external_count,
            desktop_count,
            cli_count,
            external_count: if external_count > 0 {
                Some(external_count)
            } else {
                None
            },
            external_labels: if !labels_vec.is_empty() {
                Some(labels_vec)
            } else {
                None
            },
        },
        conversations_by_id,
        live_topology_rows,
        swarm_coordinator_ids,
    }
}
