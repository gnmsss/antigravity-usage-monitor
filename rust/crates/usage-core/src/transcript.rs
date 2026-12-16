use std::collections::{HashMap, HashSet};
use std::fs::{self, File};
use std::path::PathBuf;

use chrono::DateTime;
use serde::{Deserialize, Serialize};

use crate::fs_safe::{
    file_inode_like, fnv1a64, is_directory_symlink_free, mtime_ms_from_metadata,
    open_regular_file_read_only, pread_bytes,
};
use crate::ledger::UsageLedger;
use crate::paths::{SessionSource, normalize_path_for_dedupe};
use crate::telemetry::{
    ConversationDbReadResult, ConversationTelemetryReader, TranscriptRecord, TurnTelemetryEvidence,
    enrich_records_with_gen_rows, turn_evidence_key,
};

const HEAD_FINGERPRINT_CAP: usize = 256;
const MAX_CONSECUTIVE_DB_FAILURES: u32 = 3;

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TurnSwitchSignal {
    pub preceded_by_user_input: bool,
    pub has_enter_plan_mode: bool,
    pub has_exit_plan_mode: bool,
    pub preceded_by_enter_plan_mode: bool,
    pub preceded_by_exit_plan_mode: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PlanModeDirective {
    Enter,
    Exit,
}

struct ParsedLineResult {
    record: Option<TranscriptRecord>,
    is_user_input: bool,
    has_enter_plan_mode: bool,
    has_exit_plan_mode: bool,
    plan_directives: Vec<PlanModeDirective>,
    is_accounting_only: bool,
}

#[derive(Debug, Clone, Default)]
struct TranscriptCursorState {
    last_known_model: Option<String>,
    pending_user_input: bool,
    pending_enter_plan_mode: bool,
    pending_exit_plan_mode: bool,
}

/// Parses an ISO 8601 / RFC 3339 timestamp string to milliseconds since UNIX epoch,
/// rounding fractional sub-millisecond digits to nearest ms (matching Swift & TS).
pub fn parse_iso8601_ms(raw: &str) -> Option<i64> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let dt = DateTime::parse_from_rfc3339(trimmed).ok()?;
    let secs = dt.timestamp();
    let nanos = dt.timestamp_subsec_nanos() as i64;
    let mut ms = secs.checked_mul(1000)?.checked_add(nanos / 1_000_000)?;
    let rem_nanos = nanos % 1_000_000;
    // Match TS/Swift nearest-millisecond rounding for 4+ fractional digits (`fourthDigit >= 5`).
    if rem_nanos >= 500_000 {
        ms += if ms >= 0 { 1 } else { -1 };
    }
    Some(ms)
}

fn parse_non_neg_int(val: Option<&serde_json::Value>) -> Option<u64> {
    let v = val?;
    if let Some(u) = v.as_u64() {
        return Some(u);
    }
    if let Some(i) = v.as_i64() {
        return Some(i.max(0) as u64);
    }
    if let Some(f) = v.as_f64() {
        if f.is_finite() {
            return Some(f.trunc().max(0.0) as u64);
        }
    }
    None
}

fn extract_plan_mode_flags(
    raw_tool_calls: Option<&serde_json::Value>,
) -> (bool, bool, Vec<PlanModeDirective>) {
    let mut has_enter = false;
    let mut has_exit = false;
    let mut directives = Vec::new();
    let Some(arr) = raw_tool_calls.and_then(|v| v.as_array()) else {
        return (false, false, directives);
    };
    for entry in arr {
        let name = if let Some(s) = entry.as_str() {
            s.trim().to_ascii_lowercase()
        } else if let Some(obj) = entry.as_object() {
            if let Some(s) = obj.get("name").and_then(|v| v.as_str()) {
                s.trim().to_ascii_lowercase()
            } else if let Some(s) = obj
                .get("function")
                .and_then(|f| f.get("name"))
                .and_then(|v| v.as_str())
            {
                s.trim().to_ascii_lowercase()
            } else {
                String::new()
            }
        } else {
            String::new()
        };

        if name == "enter_plan_mode" {
            has_enter = true;
            directives.push(PlanModeDirective::Enter);
        } else if name == "exit_plan_mode" {
            has_exit = true;
            directives.push(PlanModeDirective::Exit);
        }
    }
    (has_enter, has_exit, directives)
}

fn apply_plan_directives(directives: &[PlanModeDirective], state: &mut TranscriptCursorState) {
    for &d in directives {
        match d {
            PlanModeDirective::Enter => state.pending_enter_plan_mode = true,
            PlanModeDirective::Exit => {
                state.pending_exit_plan_mode = true;
                state.pending_enter_plan_mode = false;
            }
        }
    }
}

fn merge_turn_switch_signal(
    existing: Option<&TurnSwitchSignal>,
    next: TurnSwitchSignal,
) -> TurnSwitchSignal {
    let Some(ex) = existing else {
        return next;
    };
    TurnSwitchSignal {
        preceded_by_user_input: ex.preceded_by_user_input || next.preceded_by_user_input,
        has_enter_plan_mode: ex.has_enter_plan_mode || next.has_enter_plan_mode,
        has_exit_plan_mode: ex.has_exit_plan_mode || next.has_exit_plan_mode,
        preceded_by_enter_plan_mode: ex.preceded_by_enter_plan_mode
            || next.preceded_by_enter_plan_mode,
        preceded_by_exit_plan_mode: ex.preceded_by_exit_plan_mode
            || next.preceded_by_exit_plan_mode,
    }
}

fn apply_line_signals(
    parsed: &ParsedLineResult,
    state: &mut TranscriptCursorState,
    signals: &mut HashMap<String, TurnSwitchSignal>,
) {
    if parsed.is_user_input {
        state.pending_user_input = true;
    }
    let Some(ref record) = parsed.record else {
        apply_plan_directives(&parsed.plan_directives, state);
        return;
    };

    let preceded_by_user_input = state.pending_user_input;
    let preceded_by_enter_plan_mode = state.pending_enter_plan_mode;
    let preceded_by_exit_plan_mode = state.pending_exit_plan_mode;

    if preceded_by_user_input
        || parsed.has_enter_plan_mode
        || parsed.has_exit_plan_mode
        || preceded_by_enter_plan_mode
        || preceded_by_exit_plan_mode
    {
        let key = turn_evidence_key(record);
        let merged = merge_turn_switch_signal(
            signals.get(&key),
            TurnSwitchSignal {
                preceded_by_user_input,
                has_enter_plan_mode: parsed.has_enter_plan_mode,
                has_exit_plan_mode: parsed.has_exit_plan_mode,
                preceded_by_enter_plan_mode,
                preceded_by_exit_plan_mode,
            },
        );
        signals.insert(key, merged);
    }

    if parsed.is_accounting_only {
        apply_plan_directives(&parsed.plan_directives, state);
    } else {
        state.pending_user_input = false;
        state.pending_enter_plan_mode = false;
        state.pending_exit_plan_mode = false;
    }
}

/// Strictly extracts ONLY numeric token counts, timestamp, model identifier,
/// and boolean/tool-name routing boundary signals. Never retains message bodies or arguments.
fn parse_transcript_line_detailed(
    line_text: &str,
    conversation_id: &str,
    fallback_model: Option<&str>,
) -> ParsedLineResult {
    let empty = || ParsedLineResult {
        record: None,
        is_user_input: false,
        has_enter_plan_mode: false,
        has_exit_plan_mode: false,
        plan_directives: Vec::new(),
        is_accounting_only: false,
    };

    let trimmed = line_text.trim();
    if trimmed.is_empty() {
        return empty();
    }

    let Ok(val) = serde_json::from_str::<serde_json::Value>(trimmed) else {
        return empty();
    };
    let Some(obj) = val.as_object() else {
        return empty();
    };

    let raw_type = obj
        .get("type")
        .and_then(|v| v.as_str())
        .map(|s| s.trim().to_ascii_uppercase())
        .unwrap_or_default();
    let raw_source = obj
        .get("source")
        .and_then(|v| v.as_str())
        .map(|s| s.trim().to_ascii_uppercase())
        .unwrap_or_default();

    let is_user_input = raw_type == "USER_INPUT" || raw_source == "USER_EXPLICIT";
    let is_accounting_only = matches!(
        raw_type.as_str(),
        "CHECKPOINT" | "SYSTEM_MESSAGE" | "ERROR_MESSAGE"
    ) || raw_source == "SYSTEM";

    let (has_enter_plan_mode, has_exit_plan_mode, plan_directives) =
        extract_plan_mode_flags(obj.get("tool_calls"));

    let input_tokens = parse_non_neg_int(obj.get("input_tokens"));
    let cache_read_tokens = parse_non_neg_int(obj.get("cache_read_tokens"));
    let output_tokens = parse_non_neg_int(obj.get("output_tokens"));

    if input_tokens.is_none() && output_tokens.is_none() && cache_read_tokens.is_none() {
        return ParsedLineResult {
            record: None,
            is_user_input,
            has_enter_plan_mode,
            has_exit_plan_mode,
            plan_directives,
            is_accounting_only,
        };
    }

    let Some(created_at) = obj.get("created_at").and_then(|v| v.as_str()) else {
        return ParsedLineResult {
            record: None,
            is_user_input,
            has_enter_plan_mode,
            has_exit_plan_mode,
            plan_directives,
            is_accounting_only,
        };
    };
    let Some(timestamp_ms) = parse_iso8601_ms(created_at) else {
        return ParsedLineResult {
            record: None,
            is_user_input,
            has_enter_plan_mode,
            has_exit_plan_mode,
            plan_directives,
            is_accounting_only,
        };
    };

    let explicit_model = obj
        .get("model")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .unwrap_or("");
    let resolved_model = if !explicit_model.is_empty() && !explicit_model.eq_ignore_ascii_case("unknown") {
        explicit_model.to_string()
    } else if let Some(fb) = fallback_model {
        let fbt = fb.trim();
        if !fbt.is_empty() && !fbt.eq_ignore_ascii_case("unknown") {
            fbt.to_string()
        } else {
            "unknown".to_string()
        }
    } else {
        "unknown".to_string()
    };

    ParsedLineResult {
        record: Some(TranscriptRecord {
            timestamp_ms,
            model: resolved_model,
            input_tokens: input_tokens.unwrap_or(0),
            cache_read_tokens: cache_read_tokens.unwrap_or(0),
            output_tokens: output_tokens.unwrap_or(0),
            conversation_id: conversation_id.to_string(),
            thinking_tokens: None,
            ttft_ms: None,
            streaming_ms: None,
        }),
        is_user_input,
        has_enter_plan_mode,
        has_exit_plan_mode,
        plan_directives,
        is_accounting_only,
    }
}

pub fn parse_transcript_line(
    line_text: &str,
    conversation_id: &str,
    fallback_model: Option<&str>,
) -> Option<TranscriptRecord> {
    parse_transcript_line_detailed(line_text, conversation_id, fallback_model).record
}

fn parse_transcript_buffer_detailed(
    buf: &[u8],
    conversation_id: &str,
    cursor_state: &mut TranscriptCursorState,
) -> (Vec<TranscriptRecord>, HashMap<String, TurnSwitchSignal>) {
    let mut results = Vec::new();
    let mut switch_signals = HashMap::new();
    let mut has_leading_unknown = false;

    let text = String::from_utf8_lossy(buf);
    for line in text.split('\n') {
        if line.is_empty() {
            continue;
        }
        let parsed = parse_transcript_line_detailed(
            line,
            conversation_id,
            cursor_state.last_known_model.as_deref(),
        );
        apply_line_signals(&parsed, cursor_state, &mut switch_signals);
        let Some(rec) = parsed.record else {
            continue;
        };
        if !rec.model.eq_ignore_ascii_case("unknown") {
            cursor_state.last_known_model = Some(rec.model.clone());
        } else {
            has_leading_unknown = true;
        }
        results.push(rec);
    }

    if has_leading_unknown {
        if let Some(ref resolved) = cursor_state.last_known_model {
            for rec in &mut results {
                if rec.model.eq_ignore_ascii_case("unknown") {
                    rec.model = resolved.clone();
                }
            }
        }
    }

    (results, switch_signals)
}

#[derive(Debug, Clone)]
pub struct TranscriptSourceConfig {
    pub source: SessionSource,
    pub source_id: String,
    pub source_label: Option<String>,
    pub brain_dir: PathBuf,
    pub telemetry_reader: Option<ConversationTelemetryReader>,
}

struct FileCursor {
    ino: u64,
    byte_offset: u64,
    mtime_ms: i64,
    head_fingerprint: u64,
    head_fingerprint_len: usize,
    records: Vec<TranscriptRecord>,
    nominal_models: Vec<String>,
    state: TranscriptCursorState,
    switch_signals_by_key: HashMap<String, TurnSwitchSignal>,
    db_signature: Option<String>,
    db_failure_count: u32,
    last_failed_db_signature: Option<String>,
    evidence_by_key: HashMap<String, TurnTelemetryEvidence>,
    evidence_hash: String,
    derived_parent_id: Option<String>,
}

fn serialize_evidence_signature(map: &HashMap<String, TurnTelemetryEvidence>) -> String {
    if map.is_empty() {
        return String::new();
    }
    let mut keys: Vec<&String> = map.keys().collect();
    keys.sort();
    let mut parts = Vec::with_capacity(keys.len());
    for k in keys {
        let ev = &map[k];
        parts.push(format!(
            "{}:{:?}:{:?}:{}:{:?}:{:?}:{:?}:{:?}:{:?}:{:?}:{:?}",
            k,
            ev.db_row_idx,
            ev.match_confidence,
            ev.nominal_model,
            ev.thinking_state,
            ev.thinking_tokens,
            ev.chat_model_enum,
            ev.usage_model_enum,
            ev.execution_model_enum,
            ev.raw_model_id,
            ev.display_model_name
        ));
    }
    parts.join(";")
}

pub struct TranscriptScanResult {
    pub records: Vec<TranscriptRecord>,
    pub conversation_count: usize,
    pub sources_by_conversation_id: HashMap<String, SessionSource>,
    pub evidence_by_conversation_id: HashMap<String, HashMap<String, TurnTelemetryEvidence>>,
    pub switch_signals_by_conversation_id: HashMap<String, HashMap<String, TurnSwitchSignal>>,
    pub evidence_revision: u64,
    pub source_ids_by_conversation_id: HashMap<String, String>,
    pub source_labels_by_conversation_id: HashMap<String, String>,
    pub derived_parent_by_conversation_id: HashMap<String, String>,
}

fn should_prefer_records(candidate: &[TranscriptRecord], existing: &[TranscriptRecord]) -> bool {
    if candidate.len() != existing.len() {
        return candidate.len() > existing.len();
    }
    let cand_latest = candidate.last().map_or(i64::MIN, |r| r.timestamp_ms);
    let exist_latest = existing.last().map_or(i64::MIN, |r| r.timestamp_ms);
    cand_latest > exist_latest
}

pub struct TranscriptIndex {
    sources: Vec<TranscriptSourceConfig>,
    cursors: HashMap<PathBuf, FileCursor>,
    has_seeded_ledger: bool,
    evidence_revision: u64,
}

impl TranscriptIndex {
    pub fn new(sources: Vec<TranscriptSourceConfig>) -> Self {
        Self {
            sources: Self::dedupe_sources(sources),
            cursors: HashMap::new(),
            has_seeded_ledger: false,
            evidence_revision: 0,
        }
    }

    fn dedupe_sources(items: Vec<TranscriptSourceConfig>) -> Vec<TranscriptSourceConfig> {
        let mut seen = HashSet::new();
        let mut out = Vec::new();
        for item in items {
            let key = normalize_path_for_dedupe(&item.brain_dir);
            if seen.insert(key) {
                out.push(item);
            }
        }
        out
    }

    pub fn update_sources(&mut self, next_sources: Vec<TranscriptSourceConfig>) {
        let deduped = Self::dedupe_sources(next_sources);
        let valid_prefixes: Vec<String> = deduped
            .iter()
            .map(|s| normalize_path_for_dedupe(&s.brain_dir))
            .collect();
        self.cursors.retain(|path, _| {
            let norm = normalize_path_for_dedupe(path);
            valid_prefixes.iter().any(|p| norm.starts_with(p))
        });
        self.sources = deduped;
    }

    pub fn brain_dirs(&self) -> Vec<PathBuf> {
        self.sources.iter().map(|s| s.brain_dir.clone()).collect()
    }

    pub fn reset(&mut self) {
        if !self.cursors.is_empty() {
            self.evidence_revision += 1;
        }
        self.cursors.clear();
        self.has_seeded_ledger = false;
    }

    pub fn refresh(
        &mut self,
        mut ledger: Option<&mut UsageLedger>,
        now_ms: i64,
        force_rescan: bool,
    ) -> TranscriptScanResult {
        if force_rescan {
            self.reset();
        }

        let mut any_readable_source = false;
        let mut active_paths: HashSet<PathBuf> = HashSet::new();
        struct ActiveEntry {
            path: PathBuf,
            conversation_id: String,
            source: SessionSource,
            source_id: String,
            source_label: Option<String>,
        }
        let mut active_entries: Vec<ActiveEntry> = Vec::new();
        let mut changed_paths: HashSet<PathBuf> = HashSet::new();

        let sources_snapshot = self.sources.clone();
        for src in &sources_snapshot {
            if !is_directory_symlink_free(&src.brain_dir) {
                continue;
            }
            let Ok(rd) = fs::read_dir(&src.brain_dir) else {
                continue;
            };
            any_readable_source = true;

            for entry in rd.flatten() {
                let Ok(conv_id) = entry.file_name().into_string() else {
                    continue;
                };
                if conv_id.starts_with('.') {
                    continue;
                }
                let conv_dir = entry.path();
                if !is_directory_symlink_free(&conv_dir) {
                    continue;
                }
                let transcript_path = conv_dir
                    .join(".system_generated")
                    .join("logs")
                    .join("transcript.jsonl");

                let Some((mut file, meta)) = open_regular_file_read_only(&transcript_path) else {
                    continue;
                };

                if active_paths.insert(transcript_path.clone()) {
                    active_entries.push(ActiveEntry {
                        path: transcript_path.clone(),
                        conversation_id: conv_id.clone(),
                        source: src.source,
                        source_id: src.source_id.clone(),
                        source_label: src.source_label.clone(),
                    });
                }

                let ino = file_inode_like(&meta);
                let file_size = meta.len();
                let mtime_ms = mtime_ms_from_metadata(&meta);

                let mut file_changed = !self.has_seeded_ledger;
                let mut transcript_changed = false;

                if let Some(mut cursor) = self.cursors.remove(&transcript_path) {
                    let unchanged_meta = cursor.ino == ino
                        && cursor.byte_offset == file_size
                        && cursor.mtime_ms == mtime_ms;

                    if !unchanged_meta {
                        let head_data =
                            pread_bytes(&mut file, 0, HEAD_FINGERPRINT_CAP).unwrap_or_default();
                        let mut head_mismatch = false;
                        if cursor.byte_offset > 0 && cursor.head_fingerprint_len > 0 {
                            let cmp_len = cursor.head_fingerprint_len.min(HEAD_FINGERPRINT_CAP);
                            if head_data.len() < cmp_len {
                                head_mismatch = true;
                            } else {
                                head_mismatch = fnv1a64(&head_data[..cmp_len]) != cursor.head_fingerprint;
                            }
                        }

                        let was_rewritten =
                            cursor.ino != ino || file_size < cursor.byte_offset || head_mismatch;
                        let upgraded_hash = fnv1a64(&head_data);
                        let upgraded_len = head_data.len();

                        if was_rewritten {
                            let had_evidence = !cursor.evidence_by_key.is_empty();
                            let mut state = TranscriptCursorState::default();
                            let (recs, sigs, new_off) =
                                read_slice(&mut file, 0, file_size, &conv_id, &mut state);
                            let nominal_models = recs.iter().map(|r| r.model.clone()).collect();
                            cursor = FileCursor {
                                ino,
                                byte_offset: new_off,
                                mtime_ms,
                                head_fingerprint: upgraded_hash,
                                head_fingerprint_len: upgraded_len,
                                records: recs,
                                nominal_models,
                                state,
                                switch_signals_by_key: sigs,
                                db_signature: None,
                                db_failure_count: 0,
                                last_failed_db_signature: None,
                                evidence_by_key: HashMap::new(),
                                evidence_hash: String::new(),
                                derived_parent_id: None,
                            };
                            if had_evidence {
                                self.evidence_revision += 1;
                            }
                            file_changed = true;
                            transcript_changed = true;
                        } else if file_size > cursor.byte_offset {
                            let had_no_model_before = cursor.state.last_known_model.is_none();
                            let (delta_recs, delta_sigs, new_off) = read_slice(
                                &mut file,
                                cursor.byte_offset,
                                file_size,
                                &conv_id,
                                &mut cursor.state,
                            );
                            cursor.byte_offset = new_off;
                            cursor.mtime_ms = mtime_ms;
                            cursor.head_fingerprint = upgraded_hash;
                            cursor.head_fingerprint_len = upgraded_len;

                            if had_no_model_before {
                                if let Some(ref resolved) = cursor.state.last_known_model {
                                    for rec in &mut cursor.records {
                                        if rec.model.eq_ignore_ascii_case("unknown") {
                                            rec.model = resolved.clone();
                                        }
                                    }
                                    for m in &mut cursor.nominal_models {
                                        if m.eq_ignore_ascii_case("unknown") {
                                            *m = resolved.clone();
                                        }
                                    }
                                }
                            }
                            if !delta_recs.is_empty() {
                                cursor
                                    .nominal_models
                                    .extend(delta_recs.iter().map(|r| r.model.clone()));
                                cursor.records.extend(delta_recs);
                                file_changed = true;
                                transcript_changed = true;
                            } else if had_no_model_before && cursor.state.last_known_model.is_some()
                            {
                                file_changed = true;
                                transcript_changed = true;
                            }
                            for (k, sig) in delta_sigs {
                                let merged = merge_turn_switch_signal(
                                    cursor.switch_signals_by_key.get(&k),
                                    sig,
                                );
                                cursor.switch_signals_by_key.insert(k, merged);
                            }
                        } else {
                            cursor.mtime_ms = mtime_ms;
                            cursor.head_fingerprint = upgraded_hash;
                            cursor.head_fingerprint_len = upgraded_len;
                        }
                    }

                    if self.enrich_cursor_from_db(
                        src.telemetry_reader.as_ref(),
                        &mut cursor,
                        &conv_id,
                        transcript_changed,
                    ) {
                        file_changed = true;
                    }
                    self.cursors.insert(transcript_path.clone(), cursor);
                    if file_changed {
                        changed_paths.insert(transcript_path);
                    }
                } else {
                    let head_data =
                        pread_bytes(&mut file, 0, HEAD_FINGERPRINT_CAP).unwrap_or_default();
                    let mut state = TranscriptCursorState::default();
                    let (recs, sigs, new_off) =
                        read_slice(&mut file, 0, file_size, &conv_id, &mut state);
                    let nominal_models = recs.iter().map(|r| r.model.clone()).collect();
                    let mut cursor = FileCursor {
                        ino,
                        byte_offset: new_off,
                        mtime_ms,
                        head_fingerprint: fnv1a64(&head_data),
                        head_fingerprint_len: head_data.len(),
                        records: recs,
                        nominal_models,
                        state,
                        switch_signals_by_key: sigs,
                        db_signature: None,
                        db_failure_count: 0,
                        last_failed_db_signature: None,
                        evidence_by_key: HashMap::new(),
                        evidence_hash: String::new(),
                        derived_parent_id: None,
                    };
                    self.enrich_cursor_from_db(
                        src.telemetry_reader.as_ref(),
                        &mut cursor,
                        &conv_id,
                        true,
                    );
                    let has_recs = !cursor.records.is_empty();
                    self.cursors.insert(transcript_path.clone(), cursor);
                    if has_recs {
                        changed_paths.insert(transcript_path);
                    }
                }
            }
        }

        if !any_readable_source {
            if !self.cursors.is_empty() {
                self.evidence_revision += 1;
            }
            self.cursors.clear();
            if let Some(ref mut l) = ledger {
                let (records, conversation_count) =
                    l.merge_and_persist(&HashMap::new(), now_ms, !self.has_seeded_ledger);
                return TranscriptScanResult {
                    records,
                    conversation_count,
                    sources_by_conversation_id: HashMap::new(),
                    evidence_by_conversation_id: HashMap::new(),
                    switch_signals_by_conversation_id: HashMap::new(),
                    evidence_revision: self.evidence_revision,
                    source_ids_by_conversation_id: HashMap::new(),
                    source_labels_by_conversation_id: HashMap::new(),
                    derived_parent_by_conversation_id: HashMap::new(),
                };
            }
            return TranscriptScanResult {
                records: Vec::new(),
                conversation_count: 0,
                sources_by_conversation_id: HashMap::new(),
                evidence_by_conversation_id: HashMap::new(),
                switch_signals_by_conversation_id: HashMap::new(),
                evidence_revision: self.evidence_revision,
                source_ids_by_conversation_id: HashMap::new(),
                source_labels_by_conversation_id: HashMap::new(),
                derived_parent_by_conversation_id: HashMap::new(),
            };
        }

        let stale_keys: Vec<PathBuf> = self
            .cursors
            .keys()
            .filter(|k| !active_paths.contains(*k))
            .cloned()
            .collect();
        for k in stale_keys {
            if let Some(stale) = self.cursors.remove(&k) {
                if !stale.evidence_by_key.is_empty() {
                    self.evidence_revision += 1;
                }
            }
        }

        struct Winner {
            records: Vec<TranscriptRecord>,
            source: SessionSource,
            source_id: String,
            source_label: Option<String>,
            any_changed: bool,
            evidence_by_key: HashMap<String, TurnTelemetryEvidence>,
            switch_signals_by_key: HashMap<String, TurnSwitchSignal>,
            derived_parent_id: Option<String>,
        }

        let mut winners: HashMap<String, Winner> = HashMap::new();
        let mut winner_order: Vec<String> = Vec::new();

        for item in active_entries {
            let Some(cursor) = self.cursors.get(&item.path) else {
                continue;
            };
            if cursor.records.is_empty() {
                continue;
            }
            let is_changed = changed_paths.contains(&item.path);
            if let Some(existing) = winners.get_mut(&item.conversation_id) {
                let combined_changed = existing.any_changed || is_changed;
                if should_prefer_records(&cursor.records, &existing.records) {
                    *existing = Winner {
                        records: cursor.records.clone(),
                        source: item.source,
                        source_id: item.source_id,
                        source_label: item.source_label,
                        any_changed: combined_changed,
                        evidence_by_key: cursor.evidence_by_key.clone(),
                        switch_signals_by_key: cursor.switch_signals_by_key.clone(),
                        derived_parent_id: cursor
                            .derived_parent_id
                            .clone()
                            .or_else(|| existing.derived_parent_id.clone()),
                    };
                } else {
                    existing.any_changed = combined_changed;
                    if existing.derived_parent_id.is_none() {
                        existing.derived_parent_id = cursor.derived_parent_id.clone();
                    }
                }
            } else {
                winner_order.push(item.conversation_id.clone());
                winners.insert(
                    item.conversation_id,
                    Winner {
                        records: cursor.records.clone(),
                        source: item.source,
                        source_id: item.source_id,
                        source_label: item.source_label,
                        any_changed: is_changed,
                        evidence_by_key: cursor.evidence_by_key.clone(),
                        switch_signals_by_key: cursor.switch_signals_by_key.clone(),
                        derived_parent_id: cursor.derived_parent_id.clone(),
                    },
                );
            }
        }

        let mut all_records = Vec::new();
        let mut changed_by_conv: HashMap<String, Vec<TranscriptRecord>> = HashMap::new();
        let mut sources_by_cid = HashMap::new();
        let mut evidence_by_cid = HashMap::new();
        let mut switch_signals_by_cid = HashMap::new();
        let mut source_ids_by_cid = HashMap::new();
        let mut source_labels_by_cid = HashMap::new();
        let mut derived_parent_by_cid = HashMap::new();

        let conv_count = winner_order.len();
        for cid in winner_order {
            let Some(winner) = winners.remove(&cid) else {
                continue;
            };
            sources_by_cid.insert(cid.clone(), winner.source);
            if !winner.evidence_by_key.is_empty() {
                evidence_by_cid.insert(cid.clone(), winner.evidence_by_key);
            }
            if !winner.switch_signals_by_key.is_empty() {
                switch_signals_by_cid.insert(cid.clone(), winner.switch_signals_by_key);
            }
            source_ids_by_cid.insert(cid.clone(), winner.source_id);
            if let Some(lbl) = winner.source_label {
                source_labels_by_cid.insert(cid.clone(), lbl);
            }
            if let Some(pid) = winner.derived_parent_id {
                derived_parent_by_cid.insert(cid.clone(), pid);
            }
            if winner.any_changed {
                changed_by_conv.insert(cid.clone(), winner.records.clone());
            }
            all_records.extend(winner.records);
        }

        let force_initial_flush = !self.has_seeded_ledger;
        if let Some(l) = ledger {
            self.has_seeded_ledger = true;
            let (records, conversation_count) =
                l.merge_and_persist(&changed_by_conv, now_ms, force_initial_flush);
            return TranscriptScanResult {
                records,
                conversation_count,
                sources_by_conversation_id: sources_by_cid,
                evidence_by_conversation_id: evidence_by_cid,
                switch_signals_by_conversation_id: switch_signals_by_cid,
                evidence_revision: self.evidence_revision,
                source_ids_by_conversation_id: source_ids_by_cid,
                source_labels_by_conversation_id: source_labels_by_cid,
                derived_parent_by_conversation_id: derived_parent_by_cid,
            };
        }

        TranscriptScanResult {
            records: all_records,
            conversation_count: conv_count,
            sources_by_conversation_id: sources_by_cid,
            evidence_by_conversation_id: evidence_by_cid,
            switch_signals_by_conversation_id: switch_signals_by_cid,
            evidence_revision: self.evidence_revision,
            source_ids_by_conversation_id: source_ids_by_cid,
            source_labels_by_conversation_id: source_labels_by_cid,
            derived_parent_by_conversation_id: derived_parent_by_cid,
        }
    }

    fn enrich_cursor_from_db(
        &mut self,
        reader: Option<&ConversationTelemetryReader>,
        cursor: &mut FileCursor,
        conversation_id: &str,
        force_check: bool,
    ) -> bool {
        let Some(reader) = reader else {
            return false;
        };
        if cursor.records.is_empty() {
            return false;
        }
        let current_sig = reader.signature(conversation_id);
        if !force_check && cursor.db_signature.as_deref() == Some(current_sig.as_str()) {
            return false;
        }

        match reader.read_gen_metadata(conversation_id) {
            ConversationDbReadResult::TransientFailure => {
                if cursor.last_failed_db_signature.as_deref() == Some(current_sig.as_str()) {
                    cursor.db_failure_count += 1;
                } else {
                    cursor.last_failed_db_signature = Some(current_sig.clone());
                    cursor.db_failure_count = 1;
                }
                if cursor.db_failure_count >= MAX_CONSECUTIVE_DB_FAILURES {
                    cursor.db_signature = Some(current_sig);
                }
                false
            }
            ConversationDbReadResult::Missing { signature } => {
                cursor.db_signature = Some(signature);
                cursor.db_failure_count = 0;
                cursor.last_failed_db_signature = None;
                cursor.derived_parent_id = None;
                if !cursor.evidence_by_key.is_empty() {
                    cursor.evidence_by_key.clear();
                    cursor.evidence_hash.clear();
                    self.evidence_revision += 1;
                }
                false
            }
            ConversationDbReadResult::Loaded {
                rows,
                signature,
                derived_parent_id,
            } => {
                cursor.db_signature = Some(signature);
                cursor.db_failure_count = 0;
                cursor.last_failed_db_signature = None;
                cursor.derived_parent_id = derived_parent_id;

                if rows.is_empty() {
                    if !cursor.evidence_by_key.is_empty() {
                        cursor.evidence_by_key.clear();
                        cursor.evidence_hash.clear();
                        self.evidence_revision += 1;
                    }
                    return false;
                }

                let enriched = enrich_records_with_gen_rows(
                    &cursor.records,
                    &rows,
                    8,
                    Some(&cursor.nominal_models),
                );
                let next_hash = serialize_evidence_signature(&enriched.evidence_by_key);
                if next_hash != cursor.evidence_hash {
                    cursor.evidence_by_key = enriched.evidence_by_key;
                    cursor.evidence_hash = next_hash;
                    self.evidence_revision += 1;
                }
                if enriched.changed {
                    cursor.records = enriched.records;
                    return true;
                }
                false
            }
        }
    }
}

fn read_slice(
    file: &mut File,
    offset: u64,
    file_size: u64,
    conversation_id: &str,
    state: &mut TranscriptCursorState,
) -> (Vec<TranscriptRecord>, HashMap<String, TurnSwitchSignal>, u64) {
    if file_size <= offset {
        return (Vec::new(), HashMap::new(), offset);
    }
    let to_read = (file_size - offset) as usize;
    let Some(data) = pread_bytes(file, offset, to_read) else {
        return (Vec::new(), HashMap::new(), offset);
    };
    if data.is_empty() {
        return (Vec::new(), HashMap::new(), offset);
    }

    if let Some(last_nl) = data.iter().rposition(|&b| b == b'\n') {
        let complete_len = last_nl + 1;
        let (recs, sigs) =
            parse_transcript_buffer_detailed(&data[..complete_len], conversation_id, state);
        return (recs, sigs, offset + complete_len as u64);
    }

    let text = String::from_utf8_lossy(&data);
    let single = parse_transcript_line_detailed(
        &text,
        conversation_id,
        state.last_known_model.as_deref(),
    );
    if let Some(ref rec) = single.record {
        if !rec.model.eq_ignore_ascii_case("unknown") {
            state.last_known_model = Some(rec.model.clone());
        }
        let mut sigs = HashMap::new();
        apply_line_signals(&single, state, &mut sigs);
        return (vec![rec.clone()], sigs, offset + data.len() as u64);
    }
    (Vec::new(), HashMap::new(), offset)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn iso8601_rounding_matches_swift_and_ts() {
        assert_eq!(
            parse_iso8601_ms("2026-12-13T08:00:00.1234Z"),
            Some(1_797_148_800_123)
        );
        assert_eq!(
            parse_iso8601_ms("2026-12-13T08:00:00.1235Z"),
            Some(1_797_148_800_124)
        );
    }
}
