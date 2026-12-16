use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::PathBuf;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::fs_safe::{
    VersionedLoadResult, file_identity_token, is_path_symlink_free, load_versioned_json,
    metadata_is_symlink_or_reparse, save_private_file_atomic,
};

const MAX_TOPOLOGY_CHAIN_DEPTH: usize = 16;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum CollaborationMode {
    Solo,
    Swarm,
    Teamwork,
    Subagent,
}

impl CollaborationMode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Solo => "solo",
            Self::Swarm => "swarm",
            Self::Teamwork => "teamwork",
            Self::Subagent => "subagent",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RawTopologyInput {
    pub conversation_id: String,
    #[serde(default)]
    pub parent_conversation_id: String,
    #[serde(default)]
    pub agent_name: String,
    #[serde(default)]
    pub nesting_depth: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PersistedTopologyEntry {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub parent_conversation_id: Option<String>,
    pub root_conversation_id: String,
    #[serde(default)]
    pub nesting_depth: u32,
    pub mode: CollaborationMode,
    #[serde(default, skip_serializing_if = "is_false")]
    pub is_builtin_subagent: bool,
}

fn is_false(b: &bool) -> bool {
    !*b
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TopologyClassification {
    pub conversation_id: String,
    pub parent_conversation_id: String,
    pub root_conversation_id: String,
    pub agent_name: String,
    pub nesting_depth: u32,
    pub mode: CollaborationMode,
    pub is_builtin_subagent: bool,
}

pub fn is_teamwork_agent_name(raw: &str) -> bool {
    let lower = raw.trim().to_ascii_lowercase();
    lower == "teamwork" || lower.starts_with("teamwork_")
}

pub fn is_builtin_subagent_name(raw: &str) -> bool {
    matches!(
        raw.trim().to_ascii_lowercase().as_str(),
        "browser" | "research" | "self" | "image-generator"
    )
}

pub fn is_non_trivial_topology_entry(entry: &PersistedTopologyEntry, conversation_id: &str) -> bool {
    entry.mode != CollaborationMode::Solo
        || entry
            .parent_conversation_id
            .as_deref()
            .is_some_and(|p| !p.trim().is_empty())
        || entry.root_conversation_id != conversation_id
        || entry.nesting_depth > 0
        || entry.is_builtin_subagent
}

fn should_prefer_raw_row(candidate: &RawTopologyInput, existing: &RawTopologyInput) -> bool {
    let cand_has_parent = !candidate.parent_conversation_id.is_empty();
    let exist_has_parent = !existing.parent_conversation_id.is_empty();
    if cand_has_parent != exist_has_parent {
        return cand_has_parent;
    }
    let cand_has_agent = !candidate.agent_name.is_empty();
    let exist_has_agent = !existing.agent_name.is_empty();
    if cand_has_agent != exist_has_agent {
        return cand_has_agent;
    }
    candidate.nesting_depth > existing.nesting_depth
}

/// Deterministically deduplicates raw topology rows across DBs in canonical DB order,
/// matching Swift & TS `mergeRawTopologyRows` 1-to-1.
pub fn merge_raw_topology_rows(db_row_lists: &[Vec<RawTopologyInput>]) -> Vec<RawTopologyInput> {
    let mut winner_by_id: HashMap<String, RawTopologyInput> = HashMap::new();
    let mut order: Vec<String> = Vec::new();

    for list in db_row_lists {
        for raw in list {
            let cid = raw.conversation_id.trim().to_string();
            if cid.is_empty() {
                continue;
            }
            let normalized = RawTopologyInput {
                conversation_id: cid.clone(),
                parent_conversation_id: raw.parent_conversation_id.trim().to_string(),
                agent_name: raw.agent_name.trim().to_string(),
                nesting_depth: raw.nesting_depth.max(0),
            };
            if let Some(existing) = winner_by_id.get_mut(&cid) {
                if should_prefer_raw_row(&normalized, existing) {
                    *existing = normalized;
                }
            } else {
                order.push(cid.clone());
                winner_by_id.insert(cid, normalized);
            }
        }
    }

    order
        .into_iter()
        .filter_map(|cid| winner_by_id.remove(&cid))
        .collect()
}

/// Graph-first root resolution + evidence-aware collaboration mode classification,
/// matching Swift `ConversationTopologyClassifier.resolveMerged` & TS `resolveMergedTopology` 1-to-1.
pub fn resolve_merged_topology(
    live_rows: &[RawTopologyInput],
    swarm_coordinator_ids: &HashSet<String>,
    persisted: &HashMap<String, PersistedTopologyEntry>,
) -> (
    HashMap<String, TopologyClassification>,
    HashMap<String, PersistedTopologyEntry>,
) {
    let deduped_live = merge_raw_topology_rows(&[live_rows.to_vec()]);
    let mut live_by_id: HashMap<String, RawTopologyInput> = HashMap::new();
    for row in deduped_live {
        live_by_id.insert(row.conversation_id.clone(), row);
    }

    let mut clean_persisted: HashMap<String, PersistedTopologyEntry> = HashMap::new();
    for (raw_cid, entry) in persisted {
        let cid = raw_cid.trim().to_string();
        if cid.is_empty() {
            continue;
        }
        let parent = entry
            .parent_conversation_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToString::to_string);
        let root = {
            let t = entry.root_conversation_id.trim();
            if t.is_empty() { cid.clone() } else { t.to_string() }
        };
        clean_persisted.insert(
            cid,
            PersistedTopologyEntry {
                parent_conversation_id: parent,
                root_conversation_id: root,
                nesting_depth: entry.nesting_depth,
                mode: entry.mode,
                is_builtin_subagent: entry.is_builtin_subagent,
            },
        );
    }

    let mut all_ids: HashSet<String> = HashSet::new();
    all_ids.extend(live_by_id.keys().cloned());
    all_ids.extend(clean_persisted.keys().cloned());
    if all_ids.is_empty() {
        return (HashMap::new(), HashMap::new());
    }

    // Pass 1: Unified parent-edge graph.
    let mut merged_parent: HashMap<String, Option<String>> = HashMap::new();
    let mut merged_depth: HashMap<String, u32> = HashMap::new();

    for cid in &all_ids {
        let live = live_by_id.get(cid);
        let prev = clean_persisted.get(cid);
        let live_parent = live
            .map(|r| r.parent_conversation_id.as_str())
            .filter(|s| !s.is_empty())
            .map(ToString::to_string);
        let prev_parent = prev.and_then(|p| p.parent_conversation_id.clone());

        let has_live_parent = live_parent.is_some();
        let resolved_parent = live_parent.or(prev_parent);
        merged_parent.insert(cid.clone(), resolved_parent);

        let depth = match (live, prev) {
            (Some(l), Some(p)) => {
                let ld = l.nesting_depth.max(0) as u32;
                if has_live_parent {
                    ld
                } else {
                    p.nesting_depth.max(ld)
                }
            }
            (Some(l), None) => l.nesting_depth.max(0) as u32,
            (None, Some(p)) => p.nesting_depth,
            (None, None) => 0,
        };
        merged_depth.insert(cid.clone(), depth);
    }

    // Pass 2: Resolve ancestor chains & root_conversation_id.
    let mut chains: HashMap<String, Vec<String>> = HashMap::new();
    let mut roots: HashMap<String, String> = HashMap::new();

    for cid in &all_ids {
        let mut chain = vec![cid.clone()];
        let mut visited = HashSet::new();
        visited.insert(cid.clone());
        let mut cursor = merged_parent.get(cid).and_then(|o| o.clone());
        let mut hops = 0usize;

        while let Some(next_id) = cursor {
            if hops >= MAX_TOPOLOGY_CHAIN_DEPTH || !visited.insert(next_id.clone()) {
                break;
            }
            chain.push(next_id.clone());
            hops += 1;
            cursor = merged_parent.get(&next_id).and_then(|o| o.clone());
        }

        let tail = chain.last().cloned().unwrap_or_else(|| cid.clone());
        let tail_has_parent = merged_parent.get(&tail).and_then(|o| o.as_ref()).is_some();
        if !live_by_id.contains_key(&tail) && !tail_has_parent {
            if let Some(tail_prev) = clean_persisted.get(&tail) {
                let fallback_root = &tail_prev.root_conversation_id;
                if !fallback_root.is_empty()
                    && fallback_root != &tail
                    && hops < MAX_TOPOLOGY_CHAIN_DEPTH
                    && !visited.contains(fallback_root)
                {
                    chain.push(fallback_root.clone());
                }
            }
        }

        let root_id = chain.last().cloned().unwrap_or_else(|| cid.clone());
        chains.insert(cid.clone(), chain);
        roots.insert(cid.clone(), root_id);
    }

    let is_same_tree = |id: &str| -> bool {
        let Some(prev) = clean_persisted.get(id) else {
            return false;
        };
        let cur_parent = merged_parent.get(id).and_then(|o| o.as_deref());
        let cur_root = roots.get(id).map(String::as_str).unwrap_or(id);
        if cur_parent != prev.parent_conversation_id.as_deref()
            || cur_root != prev.root_conversation_id
        {
            return false;
        }
        if let Some(chain) = chains.get(id) {
            for ancestor in chain.iter().skip(1) {
                if let Some(anc_prev) = clean_persisted.get(ancestor) {
                    let anc_parent = merged_parent.get(ancestor).and_then(|o| o.as_deref());
                    let anc_root = roots
                        .get(ancestor)
                        .map(String::as_str)
                        .unwrap_or(ancestor.as_str());
                    if anc_parent != anc_prev.parent_conversation_id.as_deref()
                        || anc_root != anc_prev.root_conversation_id
                    {
                        return false;
                    }
                }
            }
        }
        true
    };

    // Pass 3: Evidence-aware mode classification.
    let mut nodes = HashMap::new();
    let mut next_persisted = HashMap::new();

    for cid in &all_ids {
        let chain = chains.get(cid).map(Vec::as_slice).unwrap_or(&[]);
        let root_id = roots.get(cid).cloned().unwrap_or_else(|| cid.clone());
        let parent_id = merged_parent.get(cid).and_then(|o| o.clone());
        let depth = merged_depth.get(cid).copied().unwrap_or(0);
        let live = live_by_id.get(cid);
        let prev = clean_persisted.get(cid);

        let has_live_teamwork = chain.iter().any(|id| {
            live_by_id
                .get(id)
                .is_some_and(|r| !r.agent_name.is_empty() && is_teamwork_agent_name(&r.agent_name))
        });
        let has_persisted_teamwork = chain.iter().any(|id| {
            clean_persisted
                .get(id)
                .is_some_and(|p| p.mode == CollaborationMode::Teamwork && is_same_tree(id))
        });

        let is_builtin = if let Some(l) = live {
            if !l.agent_name.is_empty() {
                is_builtin_subagent_name(&l.agent_name)
            } else {
                prev.is_some_and(|p| {
                    p.is_builtin_subagent && parent_id == p.parent_conversation_id
                })
            }
        } else {
            prev.is_some_and(|p| p.is_builtin_subagent)
        };

        let has_live_swarm_ancestor = chain
            .iter()
            .skip(1)
            .any(|id| swarm_coordinator_ids.contains(id));
        let has_persisted_swarm_same_tree =
            prev.is_some_and(|p| p.mode == CollaborationMode::Swarm) && is_same_tree(cid);

        let mode = if has_live_teamwork || has_persisted_teamwork {
            CollaborationMode::Teamwork
        } else if parent_id.is_none() {
            CollaborationMode::Solo
        } else if is_builtin {
            CollaborationMode::Subagent
        } else if has_live_swarm_ancestor || has_persisted_swarm_same_tree {
            CollaborationMode::Swarm
        } else {
            CollaborationMode::Subagent
        };

        let effective_builtin = mode == CollaborationMode::Subagent && is_builtin;
        nodes.insert(
            cid.clone(),
            TopologyClassification {
                conversation_id: cid.clone(),
                parent_conversation_id: parent_id.clone().unwrap_or_default(),
                root_conversation_id: root_id.clone(),
                agent_name: live.map(|l| l.agent_name.clone()).unwrap_or_default(),
                nesting_depth: depth,
                mode,
                is_builtin_subagent: effective_builtin,
            },
        );

        let entry = PersistedTopologyEntry {
            parent_conversation_id: parent_id,
            root_conversation_id: root_id,
            nesting_depth: depth,
            mode,
            is_builtin_subagent: effective_builtin,
        };
        if is_non_trivial_topology_entry(&entry, cid) {
            next_persisted.insert(cid.clone(), entry);
        }
    }

    (nodes, next_persisted)
}

pub fn classify_conversation_topology(
    rows: &[RawTopologyInput],
    swarm_coordinator_ids: &HashSet<String>,
) -> HashMap<String, TopologyClassification> {
    resolve_merged_topology(rows, swarm_coordinator_ids, &HashMap::new()).0
}

/// Merges read-only mirror topology entries into local persisted topology under strict
/// precedence (`local > mirror` on conflicting non-empty parent or confirmed builtin subagent).
pub fn merge_mirror_topology(
    local: &HashMap<String, PersistedTopologyEntry>,
    mirror: &HashMap<String, PersistedTopologyEntry>,
) -> HashMap<String, PersistedTopologyEntry> {
    let mut all_ids = HashSet::new();
    all_ids.extend(local.keys().cloned());
    all_ids.extend(mirror.keys().cloned());
    if all_ids.is_empty() {
        return HashMap::new();
    }

    let mut interim_parent: HashMap<String, Option<String>> = HashMap::new();
    let mut interim_depth: HashMap<String, u32> = HashMap::new();
    let mut interim_mode: HashMap<String, CollaborationMode> = HashMap::new();
    let mut interim_builtin: HashMap<String, bool> = HashMap::new();
    let mut interim_fallback_root: HashMap<String, String> = HashMap::new();

    for raw_cid in all_ids {
        let cid = raw_cid.trim().to_string();
        if cid.is_empty() {
            continue;
        }
        let loc = local.get(&cid);
        let mir = mirror.get(&cid);

        match (loc, mir) {
            (Some(l), None) => {
                interim_parent.insert(
                    cid.clone(),
                    l.parent_conversation_id
                        .as_deref()
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(ToString::to_string),
                );
                interim_depth.insert(cid.clone(), l.nesting_depth);
                interim_mode.insert(cid.clone(), l.mode);
                interim_builtin.insert(cid.clone(), l.is_builtin_subagent);
                interim_fallback_root.insert(cid, l.root_conversation_id.clone());
            }
            (None, Some(m)) => {
                interim_parent.insert(
                    cid.clone(),
                    m.parent_conversation_id
                        .as_deref()
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(ToString::to_string),
                );
                interim_depth.insert(cid.clone(), m.nesting_depth);
                interim_mode.insert(cid.clone(), m.mode);
                interim_builtin.insert(cid.clone(), m.is_builtin_subagent);
                interim_fallback_root.insert(cid, m.root_conversation_id.clone());
            }
            (Some(l), Some(m)) => {
                let l_parent = l
                    .parent_conversation_id
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(ToString::to_string);
                let m_parent = m
                    .parent_conversation_id
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(ToString::to_string);

                if l_parent.is_some() && m_parent.is_some() && l_parent != m_parent {
                    interim_parent.insert(cid.clone(), l_parent);
                    interim_depth.insert(cid.clone(), l.nesting_depth);
                    interim_mode.insert(cid.clone(), l.mode);
                    interim_builtin.insert(cid.clone(), l.is_builtin_subagent);
                    interim_fallback_root.insert(cid, l.root_conversation_id.clone());
                } else {
                    let chosen_parent = l_parent.or(m_parent);
                    interim_depth.insert(cid.clone(), l.nesting_depth.max(m.nesting_depth));

                    let (resolved_mode, resolved_builtin) =
                        if l.mode == CollaborationMode::Teamwork || m.mode == CollaborationMode::Teamwork {
                            (CollaborationMode::Teamwork, false)
                        } else if l.is_builtin_subagent || m.is_builtin_subagent {
                            (CollaborationMode::Subagent, true)
                        } else if l.mode == CollaborationMode::Swarm || m.mode == CollaborationMode::Swarm {
                            (CollaborationMode::Swarm, false)
                        } else if l.mode == CollaborationMode::Subagent || m.mode == CollaborationMode::Subagent {
                            (CollaborationMode::Subagent, false)
                        } else {
                            (CollaborationMode::Solo, false)
                        };
                    interim_mode.insert(cid.clone(), resolved_mode);
                    interim_builtin.insert(cid.clone(), resolved_builtin);

                    let fallback_root = if !l.root_conversation_id.is_empty()
                        && l.root_conversation_id != cid
                        && Some(l.root_conversation_id.as_str()) != chosen_parent.as_deref()
                    {
                        l.root_conversation_id.clone()
                    } else if !m.root_conversation_id.is_empty()
                        && m.root_conversation_id != cid
                        && Some(m.root_conversation_id.as_str()) != chosen_parent.as_deref()
                    {
                        m.root_conversation_id.clone()
                    } else if !l.root_conversation_id.is_empty() {
                        l.root_conversation_id.clone()
                    } else if !m.root_conversation_id.is_empty() {
                        m.root_conversation_id.clone()
                    } else {
                        cid.clone()
                    };
                    interim_parent.insert(cid.clone(), chosen_parent);
                    interim_fallback_root.insert(cid, fallback_root);
                }
            }
            (None, None) => {}
        }
    }

    let mut result = HashMap::new();
    for cid in interim_parent.keys() {
        let mut visited = HashSet::new();
        visited.insert(cid.clone());
        let mut tail = cid.clone();
        let mut cursor = interim_parent.get(cid).and_then(|o| o.clone());
        let mut hops = 0usize;
        while let Some(next_id) = cursor {
            if hops >= MAX_TOPOLOGY_CHAIN_DEPTH || !visited.insert(next_id.clone()) {
                break;
            }
            tail = next_id.clone();
            hops += 1;
            cursor = interim_parent.get(&next_id).and_then(|o| o.clone());
        }
        let mut root_id = tail.clone();
        if interim_parent.get(&tail).and_then(|o| o.as_ref()).is_none() {
            if let Some(fallback) = interim_fallback_root.get(&tail) {
                if !fallback.is_empty()
                    && fallback != &tail
                    && hops < MAX_TOPOLOGY_CHAIN_DEPTH
                    && !visited.contains(fallback)
                {
                    root_id = fallback.clone();
                }
            }
        }

        let mode = interim_mode
            .get(cid)
            .copied()
            .unwrap_or(CollaborationMode::Solo);
        let is_builtin = mode == CollaborationMode::Subagent
            && interim_builtin.get(cid).copied().unwrap_or(false);
        let parent_id = interim_parent.get(cid).and_then(|o| o.clone());

        let entry = PersistedTopologyEntry {
            parent_conversation_id: parent_id,
            root_conversation_id: root_id,
            nesting_depth: interim_depth.get(cid).copied().unwrap_or(0),
            mode,
            is_builtin_subagent: is_builtin,
        };
        if is_non_trivial_topology_entry(&entry, cid) {
            result.insert(cid.clone(), entry);
        }
    }

    result
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct TopologyStorageFile {
    version: u32,
    updated_at: String,
    conversations: HashMap<String, PersistedTopologyEntry>,
}

fn validate_topology_file(raw: &serde_json::Value) -> Option<TopologyStorageFile> {
    let obj = raw.as_object()?;
    if obj.get("version")?.as_u64()? != 1 {
        return None;
    }
    let raw_convs = obj.get("conversations")?.as_object()?;
    let mut conversations = HashMap::new();
    for (raw_cid, val) in raw_convs {
        let cid = raw_cid.trim().to_string();
        if cid.is_empty() {
            continue;
        }
        if let Ok(mut entry) = serde_json::from_value::<PersistedTopologyEntry>(val.clone()) {
            entry.root_conversation_id = entry.root_conversation_id.trim().to_string();
            if entry.root_conversation_id.is_empty() {
                continue;
            }
            entry.parent_conversation_id = entry
                .parent_conversation_id
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty());
            if is_non_trivial_topology_entry(&entry, &cid) {
                conversations.insert(cid, entry);
            }
        }
    }
    let updated_at = obj
        .get("updatedAt")
        .and_then(|v| v.as_str())
        .map(ToString::to_string)
        .unwrap_or_else(|| Utc::now().to_rfc3339());
    Some(TopologyStorageFile {
        version: 1,
        updated_at,
        conversations,
    })
}

pub struct ConversationTopologyStore {
    pub file_path: PathBuf,
    legacy_read_only_path: Option<PathBuf>,
    conversations: HashMap<String, PersistedTopologyEntry>,
    loaded: bool,
    read_only_future_version: bool,
    has_unflushed_changes: bool,
    last_legacy_signature: Option<String>,
}

impl ConversationTopologyStore {
    pub fn new(file_path: PathBuf, legacy_read_only_path: Option<PathBuf>) -> Self {
        Self {
            file_path,
            legacy_read_only_path,
            conversations: HashMap::new(),
            loaded: false,
            read_only_future_version: false,
            has_unflushed_changes: false,
            last_legacy_signature: None,
        }
    }

    pub fn snapshot(&mut self, now_ms: i64) -> HashMap<String, PersistedTopologyEntry> {
        let can_persist = self.ensure_loaded(now_ms);
        if self.sync_from_legacy_read_only(now_ms) {
            self.has_unflushed_changes = true;
        }
        if self.has_unflushed_changes && can_persist && !self.read_only_future_version {
            self.persist(now_ms);
        }
        self.conversations.clone()
    }

    pub fn merge_and_persist(
        &mut self,
        live_rows: &[RawTopologyInput],
        swarm_coordinator_ids: &HashSet<String>,
        now_ms: i64,
    ) -> HashMap<String, TopologyClassification> {
        let can_persist = self.ensure_loaded(now_ms);
        if self.sync_from_legacy_read_only(now_ms) {
            self.has_unflushed_changes = true;
        }

        let (nodes, next_persisted) =
            resolve_merged_topology(live_rows, swarm_coordinator_ids, &self.conversations);
        if self.conversations != next_persisted {
            self.conversations = next_persisted;
            self.has_unflushed_changes = true;
        }
        if self.has_unflushed_changes && can_persist && !self.read_only_future_version {
            self.persist(now_ms);
        }
        nodes
    }

    fn ensure_loaded(&mut self, now_ms: i64) -> bool {
        if self.loaded {
            return !self.read_only_future_version;
        }
        match load_versioned_json(
            &self.file_path,
            1,
            validate_topology_file,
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

        match load_versioned_json(
            legacy,
            1,
            validate_topology_file,
            now_ms,
            16 * 1024 * 1024,
            true,
        ) {
            VersionedLoadResult::Unreadable => false,
            VersionedLoadResult::Empty => {
                self.last_legacy_signature = Some(sig);
                false
            }
            VersionedLoadResult::FutureVersion => false,
            VersionedLoadResult::Loaded(data) => {
                self.last_legacy_signature = Some(sig);
                let merged = merge_mirror_topology(&self.conversations, &data.conversations);
                if merged == self.conversations {
                    return false;
                }
                self.conversations = merged;
                true
            }
        }
    }

    fn persist(&mut self, now_ms: i64) {
        let dt = DateTime::<Utc>::from_timestamp_millis(now_ms).unwrap_or_else(Utc::now);
        let payload = TopologyStorageFile {
            version: 1,
            updated_at: dt.to_rfc3339(),
            conversations: self.conversations.clone(),
        };
        if let Ok(bytes) = serde_json::to_vec(&payload) {
            if save_private_file_atomic(&self.file_path, &bytes) {
                self.has_unflushed_changes = false;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SHARED_TOPOLOGY_FIXTURES: &str =
        include_str!("../../../../shared/topology-merge-fixtures.json");

    #[derive(Debug, Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct SharedTopologyFixtures {
        dedupe_cases: Vec<DedupeCase>,
        resolve_cases: Vec<ResolveCase>,
        mirror_cases: Vec<MirrorCase>,
    }

    #[derive(Debug, Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct DedupeCase {
        name: String,
        dbs: Vec<Vec<RawTopologyInput>>,
        expected: HashMap<String, ExpectedDedupe>,
    }

    #[derive(Debug, Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct ExpectedDedupe {
        parent_conversation_id: String,
        agent_name: String,
        nesting_depth: i64,
    }

    #[derive(Debug, Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct ResolveCase {
        name: String,
        live_rows: Vec<RawTopologyInput>,
        swarm_coordinator_ids: Vec<String>,
        persisted: HashMap<String, PersistedTopologyEntry>,
        expected: HashMap<String, ExpectedNode>,
    }

    #[derive(Debug, Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct MirrorCase {
        name: String,
        local: HashMap<String, PersistedTopologyEntry>,
        mirror: HashMap<String, PersistedTopologyEntry>,
        expected: HashMap<String, ExpectedNode>,
    }

    #[derive(Debug, Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct ExpectedNode {
        #[serde(default)]
        parent_conversation_id: String,
        root_conversation_id: String,
        nesting_depth: u32,
        mode: CollaborationMode,
        #[serde(default)]
        is_builtin_subagent: bool,
    }

    #[test]
    fn shared_topology_merge_fixtures_pass_100_percent() {
        let fixtures: SharedTopologyFixtures =
            serde_json::from_str(SHARED_TOPOLOGY_FIXTURES).expect("parse topology fixtures");

        for c in &fixtures.dedupe_cases {
            let merged = merge_raw_topology_rows(&c.dbs);
            let by_id: HashMap<String, RawTopologyInput> = merged
                .into_iter()
                .map(|r| (r.conversation_id.clone(), r))
                .collect();
            for (cid, exp) in &c.expected {
                let got = by_id
                    .get(cid)
                    .unwrap_or_else(|| panic!("dedupe case {} missing {}", c.name, cid));
                assert_eq!(got.parent_conversation_id, exp.parent_conversation_id, "{}", c.name);
                assert_eq!(got.agent_name, exp.agent_name, "{}", c.name);
                assert_eq!(got.nesting_depth, exp.nesting_depth, "{}", c.name);
            }
        }

        for c in &fixtures.resolve_cases {
            let swarm_set: HashSet<String> = c.swarm_coordinator_ids.iter().cloned().collect();
            let (nodes, _) = resolve_merged_topology(&c.live_rows, &swarm_set, &c.persisted);
            for (cid, exp) in &c.expected {
                let got = nodes
                    .get(cid)
                    .unwrap_or_else(|| panic!("resolve case {} missing {}", c.name, cid));
                assert_eq!(got.parent_conversation_id, exp.parent_conversation_id, "{} {}", c.name, cid);
                assert_eq!(got.root_conversation_id, exp.root_conversation_id, "{} {}", c.name, cid);
                assert_eq!(got.nesting_depth, exp.nesting_depth, "{} {}", c.name, cid);
                assert_eq!(got.mode, exp.mode, "{} {}", c.name, cid);
                assert_eq!(got.is_builtin_subagent, exp.is_builtin_subagent, "{} {}", c.name, cid);
            }
        }

        for c in &fixtures.mirror_cases {
            let merged = merge_mirror_topology(&c.local, &c.mirror);
            for (cid, exp) in &c.expected {
                let got = merged
                    .get(cid)
                    .unwrap_or_else(|| panic!("mirror case {} missing {}", c.name, cid));
                assert_eq!(
                    got.parent_conversation_id.as_deref().unwrap_or(""),
                    exp.parent_conversation_id,
                    "{} {}",
                    c.name,
                    cid
                );
                assert_eq!(got.root_conversation_id, exp.root_conversation_id, "{} {}", c.name, cid);
                assert_eq!(got.nesting_depth, exp.nesting_depth, "{} {}", c.name, cid);
                assert_eq!(got.mode, exp.mode, "{} {}", c.name, cid);
                assert_eq!(got.is_builtin_subagent, exp.is_builtin_subagent, "{} {}", c.name, cid);
            }
        }
    }
}
