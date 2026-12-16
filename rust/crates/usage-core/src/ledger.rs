use std::collections::HashMap;
use std::fs;
use std::path::PathBuf;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::fs_safe::{
    VersionedLoadResult, file_identity_token, load_versioned_json, metadata_is_symlink_or_reparse,
    save_private_file_atomic,
};
use crate::telemetry::{MAX_TELEMETRY_DURATION_MS, TranscriptRecord, model_priority_level};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CompactEntry {
    /// Epoch seconds (millisecond precision), compatible with Swift & TS UsageLedger v1.
    pub t: f64,
    pub m: String,
    pub i: u64,
    pub c: u64,
    pub o: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub k: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub f: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub s: Option<u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct UsageLedgerFile {
    version: u32,
    updated_at: String,
    conversations: HashMap<String, Vec<CompactEntry>>,
}

fn normalize_epoch_sec(sec: f64) -> f64 {
    let scaled = (sec * 1000.0).round();
    if !scaled.is_finite() || scaled.abs() >= 9_000_000_000_000_000.0 {
        return 0.0;
    }
    scaled / 1000.0
}

fn sanitize_optional_thinking(raw: Option<u64>, output_tokens: u64) -> Option<u64> {
    raw.filter(|&v| v > 0 && v <= output_tokens)
}

fn sanitize_optional_ttft(raw: Option<u64>) -> Option<u64> {
    raw.filter(|&v| v <= MAX_TELEMETRY_DURATION_MS)
}

fn sanitize_optional_streaming(raw: Option<u64>) -> Option<u64> {
    raw.filter(|&v| v > 0 && v <= MAX_TELEMETRY_DURATION_MS)
}

fn to_compact(rec: &TranscriptRecord) -> CompactEntry {
    CompactEntry {
        t: normalize_epoch_sec(rec.timestamp_ms as f64 / 1000.0),
        m: rec.model.clone(),
        i: rec.input_tokens,
        c: rec.cache_read_tokens,
        o: rec.output_tokens,
        k: sanitize_optional_thinking(rec.thinking_tokens, rec.output_tokens),
        f: sanitize_optional_ttft(rec.ttft_ms),
        s: sanitize_optional_streaming(rec.streaming_ms),
    }
}

fn from_compact(entry: &CompactEntry, conversation_id: &str) -> TranscriptRecord {
    TranscriptRecord {
        timestamp_ms: (entry.t * 1000.0).round() as i64,
        model: entry.m.clone(),
        input_tokens: entry.i,
        cache_read_tokens: entry.c,
        output_tokens: entry.o,
        conversation_id: conversation_id.to_string(),
        thinking_tokens: sanitize_optional_thinking(entry.k, entry.o),
        ttft_ms: sanitize_optional_ttft(entry.f),
        streaming_ms: sanitize_optional_streaming(entry.s),
    }
}

fn parse_opt_u64_lenient(v: Option<&serde_json::Value>) -> Option<u64> {
    let val = v?;
    if let Some(u) = val.as_u64() {
        return Some(u);
    }
    if let Some(f) = val.as_f64() {
        if f.is_finite() && f >= 0.0 {
            return Some(f.round() as u64);
        }
    }
    None
}

fn validate_ledger_payload(raw: &serde_json::Value) -> Option<UsageLedgerFile> {
    let obj = raw.as_object()?;
    if obj.get("version")?.as_u64()? != 1 {
        return None;
    }
    let raw_convs = obj.get("conversations")?.as_object()?;
    let mut conversations = HashMap::new();

    for (conv_id, raw_list) in raw_convs {
        let arr = raw_list.as_array()?;
        let mut entries = Vec::with_capacity(arr.len());
        for item in arr {
            let e = item.as_object()?;
            let t = e.get("t")?.as_f64()?;
            if !t.is_finite() {
                return None;
            }
            let m = e.get("m")?.as_str()?.to_string();
            let i = parse_opt_u64_lenient(e.get("i"))?;
            let c = parse_opt_u64_lenient(e.get("c"))?;
            let o = parse_opt_u64_lenient(e.get("o"))?;
            entries.push(CompactEntry {
                t: normalize_epoch_sec(t),
                m,
                i,
                c,
                o,
                k: sanitize_optional_thinking(parse_opt_u64_lenient(e.get("k")), o),
                f: sanitize_optional_ttft(parse_opt_u64_lenient(e.get("f"))),
                s: sanitize_optional_streaming(parse_opt_u64_lenient(e.get("s"))),
            });
        }
        conversations.insert(conv_id.clone(), entries);
    }

    let updated_at = obj
        .get("updatedAt")
        .and_then(|v| v.as_str())
        .map(ToString::to_string)
        .unwrap_or_else(|| Utc::now().to_rfc3339());

    Some(UsageLedgerFile {
        version: 1,
        updated_at,
        conversations,
    })
}

fn same_identity(x: &CompactEntry, y: &CompactEntry) -> bool {
    (x.t * 1000.0).round() as i64 == (y.t * 1000.0).round() as i64
        && x.i == y.i
        && x.c == y.c
        && x.o == y.o
}

fn same_content(x: &CompactEntry, y: &CompactEntry) -> bool {
    same_identity(x, y) && x.m == y.m && x.k == y.k && x.f == y.f && x.s == y.s
}

fn entries_content_equal(a: Option<&[CompactEntry]>, b: &[CompactEntry]) -> bool {
    let Some(a) = a else {
        return false;
    };
    a.len() == b.len() && a.iter().zip(b.iter()).all(|(x, y)| same_content(x, y))
}

fn merge_monotonic_entry(existing: &CompactEntry, incoming: &CompactEntry) -> CompactEntry {
    let old_level = model_priority_level(&existing.m);
    let new_level = model_priority_level(&incoming.m);
    let merged_model = if new_level >= old_level {
        incoming.m.clone()
    } else {
        existing.m.clone()
    };
    CompactEntry {
        t: incoming.t,
        m: merged_model,
        i: incoming.i,
        c: incoming.c,
        o: incoming.o,
        k: incoming.k.or(existing.k),
        f: incoming.f.or(existing.f),
        s: incoming.s.or(existing.s),
    }
}

pub fn merge_conversation_entries(
    existing: Option<&[CompactEntry]>,
    incoming: &[CompactEntry],
) -> Vec<CompactEntry> {
    let Some(existing) = existing else {
        return incoming.to_vec();
    };
    if existing.is_empty() {
        return incoming.to_vec();
    }

    // Short-scan truncation guard: retain full existing length when incoming is a strict identity prefix.
    if incoming.len() < existing.len()
        && existing
            .iter()
            .zip(incoming.iter())
            .all(|(ex, inc)| same_identity(ex, inc))
    {
        let mut merged = existing.to_vec();
        for idx in 0..incoming.len() {
            merged[idx] = merge_monotonic_entry(&existing[idx], &incoming[idx]);
        }
        return merged;
    }

    let mut merged = incoming.to_vec();
    let prefix_len = existing.len().min(incoming.len());
    for idx in 0..prefix_len {
        if same_identity(&existing[idx], &incoming[idx]) {
            merged[idx] = merge_monotonic_entry(&existing[idx], &incoming[idx]);
        }
    }
    merged
}

fn merge_legacy_conversation_entries(
    existing: Option<&[CompactEntry]>,
    legacy: &[CompactEntry],
) -> Vec<CompactEntry> {
    let Some(existing) = existing else {
        return legacy.to_vec();
    };
    if existing.is_empty() {
        return legacy.to_vec();
    }
    if legacy.len() <= existing.len() {
        let is_prefix = existing
            .iter()
            .zip(legacy.iter())
            .all(|(ex, leg)| same_identity(ex, leg));
        if !is_prefix {
            return existing.to_vec();
        }
        let mut merged = existing.to_vec();
        for idx in 0..legacy.len() {
            merged[idx] = merge_monotonic_entry(&existing[idx], &legacy[idx]);
        }
        return merged;
    }
    merge_conversation_entries(Some(existing), legacy)
}

pub struct UsageLedger {
    pub file_path: PathBuf,
    legacy_read_only_path: Option<PathBuf>,
    conversations: HashMap<String, Vec<CompactEntry>>,
    cached_records: Vec<TranscriptRecord>,
    loaded: bool,
    read_only_future_version: bool,
    has_unflushed_changes: bool,
    last_flush_ms: i64,
    last_legacy_signature: Option<String>,
}

impl UsageLedger {
    pub fn new(file_path: PathBuf, legacy_read_only_path: Option<PathBuf>) -> Self {
        Self {
            file_path,
            legacy_read_only_path,
            conversations: HashMap::new(),
            cached_records: Vec::new(),
            loaded: false,
            read_only_future_version: false,
            has_unflushed_changes: false,
            last_flush_ms: 0,
            last_legacy_signature: None,
        }
    }

    pub fn is_read_only_future_version(&self) -> bool {
        self.read_only_future_version
    }

    pub fn merge_and_persist(
        &mut self,
        live_by_conversation: &HashMap<String, Vec<TranscriptRecord>>,
        now_ms: i64,
        force_flush: bool,
    ) -> (Vec<TranscriptRecord>, usize) {
        let can_persist = self.ensure_loaded(now_ms);
        let mut mutated = self.sync_from_legacy_read_only(now_ms);

        for (conv_id, live_records) in live_by_conversation {
            if live_records.is_empty() {
                continue;
            }
            let compact: Vec<CompactEntry> = live_records.iter().map(to_compact).collect();
            let existing = self.conversations.get(conv_id).map(Vec::as_slice);
            let merged = merge_conversation_entries(existing, &compact);
            if !entries_content_equal(existing, &merged) {
                self.conversations.insert(conv_id.clone(), merged);
                self.has_unflushed_changes = true;
                mutated = true;
            }
        }

        if mutated || (self.cached_records.is_empty() && !self.conversations.is_empty()) {
            self.rebuild_record_cache();
        }

        if can_persist
            && !self.read_only_future_version
            && self.has_unflushed_changes
            && (force_flush || now_ms.saturating_sub(self.last_flush_ms) >= 2000)
        {
            self.persist(now_ms);
        }

        (self.cached_records.clone(), self.conversations.len())
    }

    pub fn flush(&mut self, now_ms: i64) {
        if self.loaded && !self.read_only_future_version && self.has_unflushed_changes {
            self.persist(now_ms);
        }
    }

    fn ensure_loaded(&mut self, now_ms: i64) -> bool {
        if self.loaded {
            return !self.read_only_future_version;
        }
        match load_versioned_json(
            &self.file_path,
            1,
            validate_ledger_payload,
            now_ms,
            64 * 1024 * 1024,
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
        self.sync_from_legacy_read_only(now_ms);
        self.rebuild_record_cache();
        self.loaded = true;
        true
    }

    fn sync_from_legacy_read_only(&mut self, now_ms: i64) -> bool {
        let Some(ref legacy_path) = self.legacy_read_only_path else {
            return false;
        };
        if legacy_path == &self.file_path {
            return false;
        }
        let Ok(meta) = fs::symlink_metadata(legacy_path) else {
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

        let VersionedLoadResult::Loaded(legacy) = load_versioned_json(
            legacy_path,
            1,
            validate_ledger_payload,
            now_ms,
            64 * 1024 * 1024,
            true,
        ) else {
            return false;
        };

        let mut mutated = false;
        for (conv_id, legacy_entries) in legacy.conversations {
            if legacy_entries.is_empty() {
                continue;
            }
            let existing = self.conversations.get(&conv_id).map(Vec::as_slice);
            let merged = merge_legacy_conversation_entries(existing, &legacy_entries);
            if !entries_content_equal(existing, &merged) {
                self.conversations.insert(conv_id, merged);
                self.has_unflushed_changes = true;
                mutated = true;
            }
        }
        mutated
    }

    fn rebuild_record_cache(&mut self) {
        let mut rebuilt = Vec::new();
        for (conv_id, entries) in &self.conversations {
            for e in entries {
                rebuilt.push(from_compact(e, conv_id));
            }
        }
        self.cached_records = rebuilt;
    }

    fn persist(&mut self, now_ms: i64) {
        let dt = DateTime::<Utc>::from_timestamp_millis(now_ms).unwrap_or_else(Utc::now);
        let payload = UsageLedgerFile {
            version: 1,
            updated_at: dt.to_rfc3339(),
            conversations: self.conversations.clone(),
        };
        if let Ok(bytes) = serde_json::to_vec(&payload) {
            if save_private_file_atomic(&self.file_path, &bytes) {
                self.last_flush_ms = now_ms;
                self.has_unflushed_changes = false;
            }
        }
    }
}
