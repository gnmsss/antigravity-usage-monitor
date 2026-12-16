use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use rusqlite::{Connection, OpenFlags};
use serde::{Deserialize, Serialize};

use crate::fs_safe::{
    is_database_path_symlink_free, metadata_is_symlink_or_reparse, mtime_ms_from_metadata,
};
use crate::pricing::{is_known_model_enum_value, known_model_enums, price_for};
use crate::routing_anomaly::parse_strict_model_identity;

pub const MAX_TELEMETRY_DURATION_MS: u64 = 86_400_000;
const MAX_PB_DEPTH: usize = 6;
const MAX_VARINT_BYTES: usize = 10;
const DERIVED_TRAJECTORY_TYPE: i64 = 22;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ThinkingAccountingState {
    Positive,
    ExplicitZero,
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TelemetryMatchConfidence {
    ExactUnique,
    Ambiguous,
    Unmatched,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TurnTelemetryEvidence {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub db_row_idx: Option<i64>,
    pub match_confidence: TelemetryMatchConfidence,
    pub nominal_model: String,
    pub thinking_state: ThinkingAccountingState,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub thinking_tokens: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub chat_model_enum: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub usage_model_enum: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub execution_model_enum: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub raw_model_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub display_model_name: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TranscriptRecord {
    pub timestamp_ms: i64,
    pub model: String,
    pub input_tokens: u64,
    pub cache_read_tokens: u64,
    pub output_tokens: u64,
    pub conversation_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub thinking_tokens: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ttft_ms: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub streaming_ms: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConversationGenMetadataRow {
    pub idx: Option<i64>,
    pub input_tokens: u64,
    pub cache_read_tokens: u64,
    pub output_tokens: u64,
    pub thinking_tokens: Option<u64>,
    pub thinking_state: ThinkingAccountingState,
    pub ttft_ms: Option<u64>,
    pub streaming_ms: Option<u64>,
    pub model_enum: Option<i64>,
    pub usage_model_enum: Option<i64>,
    pub model_name: Option<String>,
    pub raw_model_id: Option<String>,
    pub display_model_name: Option<String>,
    pub execution_model_enum: Option<i64>,
}

#[derive(Debug, Clone)]
pub enum ConversationDbReadResult {
    Loaded {
        rows: Vec<ConversationGenMetadataRow>,
        signature: String,
        derived_parent_id: Option<String>,
    },
    Missing {
        signature: String,
    },
    TransientFailure,
}

enum PbValue<'a> {
    Varint(u64),
    Bytes(&'a [u8]),
}

fn read_varint_at(buf: &[u8], mut pos: usize) -> Option<(u64, usize)> {
    let mut value: u64 = 0;
    let mut shift: u32 = 0;
    let mut bytes_read = 0usize;
    while pos < buf.len() && bytes_read < MAX_VARINT_BYTES {
        let b = buf[pos];
        pos += 1;
        bytes_read += 1;
        if bytes_read == MAX_VARINT_BYTES && (b & 0xfe) != 0 {
            return None;
        }
        value |= ((b & 0x7f) as u64) << shift;
        if (b & 0x80) == 0 {
            return Some((value, pos));
        }
        shift += 7;
    }
    None
}

fn find_first_bytes_slice(buf: &[u8], target_field: u64) -> Option<&[u8]> {
    let mut offset = 0usize;
    while offset < buf.len() {
        let (key, next) = read_varint_at(buf, offset)?;
        offset = next;
        let field_number = key >> 3;
        let wire_type = key & 7;
        if field_number == 0 {
            return None;
        }
        match wire_type {
            0 => {
                let (_, n) = read_varint_at(buf, offset)?;
                offset = n;
            }
            1 => {
                offset = offset.checked_add(8)?;
                if offset > buf.len() {
                    return None;
                }
            }
            2 => {
                let (len_u64, n) = read_varint_at(buf, offset)?;
                offset = n;
                let len = usize::try_from(len_u64).ok()?;
                let end = offset.checked_add(len)?;
                if end > buf.len() {
                    return None;
                }
                if field_number == target_field {
                    return Some(&buf[offset..end]);
                }
                offset = end;
            }
            5 => {
                offset = offset.checked_add(4)?;
                if offset > buf.len() {
                    return None;
                }
            }
            _ => return None,
        }
    }
    None
}

fn decode_protobuf_fields<'a>(
    buf: &'a [u8],
    depth: usize,
    wanted: &[u64],
) -> Option<HashMap<u64, Vec<PbValue<'a>>>> {
    if depth > MAX_PB_DEPTH {
        return None;
    }
    let mut result: HashMap<u64, Vec<PbValue<'a>>> = HashMap::new();
    let mut offset = 0usize;
    while offset < buf.len() {
        let (key, next) = read_varint_at(buf, offset)?;
        offset = next;
        let field_number = key >> 3;
        let wire_type = key & 7;
        if field_number == 0 {
            return None;
        }
        let keep = wanted.is_empty() || wanted.contains(&field_number);
        match wire_type {
            0 => {
                let (v, n) = read_varint_at(buf, offset)?;
                offset = n;
                if keep {
                    result
                        .entry(field_number)
                        .or_default()
                        .push(PbValue::Varint(v));
                }
            }
            1 => {
                offset = offset.checked_add(8)?;
                if offset > buf.len() {
                    return None;
                }
            }
            2 => {
                let (len_u64, n) = read_varint_at(buf, offset)?;
                offset = n;
                let len = usize::try_from(len_u64).ok()?;
                let end = offset.checked_add(len)?;
                if end > buf.len() {
                    return None;
                }
                if keep {
                    result
                        .entry(field_number)
                        .or_default()
                        .push(PbValue::Bytes(&buf[offset..end]));
                }
                offset = end;
            }
            5 => {
                offset = offset.checked_add(4)?;
                if offset > buf.len() {
                    return None;
                }
            }
            _ => return None,
        }
    }
    Some(result)
}

fn first_i64(fields: &HashMap<u64, Vec<PbValue<'_>>>, num: u64) -> Option<i64> {
    match fields.get(&num)?.first()? {
        PbValue::Varint(v) => Some(*v as i64),
        PbValue::Bytes(_) => None,
    }
}

fn first_bytes<'a>(fields: &HashMap<u64, Vec<PbValue<'a>>>, num: u64) -> Option<&'a [u8]> {
    match fields.get(&num)?.first()? {
        PbValue::Bytes(b) => Some(b),
        PbValue::Varint(_) => None,
    }
}

fn first_utf8(fields: &HashMap<u64, Vec<PbValue<'_>>>, num: u64) -> Option<String> {
    let bytes = first_bytes(fields, num)?;
    if bytes.is_empty() {
        return None;
    }
    let text = String::from_utf8_lossy(bytes).trim().to_string();
    if text.is_empty() { None } else { Some(text) }
}

fn decode_duration_ms(bytes: Option<&[u8]>, depth: usize) -> Option<u64> {
    let bytes = bytes?;
    if bytes.is_empty() {
        return None;
    }
    let fields = decode_protobuf_fields(bytes, depth + 1, &[1, 2])?;
    let sec = first_i64(&fields, 1).unwrap_or(0);
    let nanos = first_i64(&fields, 2).unwrap_or(0);
    if sec < 0 || nanos < 0 || nanos >= 1_000_000_000 {
        return None;
    }
    let total = (sec as f64) * 1000.0 + (nanos as f64) / 1e6;
    if !total.is_finite() || total < 0.0 || total > MAX_TELEMETRY_DURATION_MS as f64 {
        return None;
    }
    Some(total.round() as u64)
}

pub fn decode_generation_row(raw: &[u8], idx: Option<i64>) -> Option<ConversationGenMetadataRow> {
    let chat_slice = find_first_bytes_slice(raw, 1)?;
    let chat = decode_protobuf_fields(chat_slice, 1, &[3, 4, 11, 12, 19, 21])?;
    let usage_bytes = first_bytes(&chat, 4)?;
    let usage = decode_protobuf_fields(usage_bytes, 2, &[1, 2, 3, 5, 9, 10])?;

    let usage_model_enum = first_i64(&usage, 1).filter(|&v| v > 0);
    let input_tokens = first_i64(&usage, 2).unwrap_or(0).max(0) as u64;
    let output_tokens = first_i64(&usage, 3).unwrap_or(0).max(0) as u64;
    let cache_read_tokens = first_i64(&usage, 5).unwrap_or(0).max(0) as u64;
    let raw_thinking = first_i64(&usage, 9);
    let raw_reply = first_i64(&usage, 10);

    let mut thinking_tokens = None;
    let mut thinking_state = ThinkingAccountingState::Unknown;
    if let Some(t) = raw_thinking {
        if t > 0 && (t as u64) <= output_tokens {
            thinking_tokens = Some(t as u64);
            thinking_state = ThinkingAccountingState::Positive;
        } else if t == 0 && output_tokens > 0 {
            thinking_state = ThinkingAccountingState::ExplicitZero;
        }
    } else if output_tokens > 0 && raw_reply.is_some_and(|r| r >= 0 && r as u64 == output_tokens) {
        thinking_state = ThinkingAccountingState::ExplicitZero;
    }

    let model_enum = first_i64(&chat, 3).filter(|&v| v > 0);
    let raw_model_id = first_utf8(&chat, 19);
    let display_model_name = first_utf8(&chat, 21);
    let model_name = display_model_name.clone().or_else(|| raw_model_id.clone());

    let ttft_ms = decode_duration_ms(first_bytes(&chat, 11), 1);
    let streaming_ms = decode_duration_ms(first_bytes(&chat, 12), 1).filter(|&v| v > 0);

    let mut execution_model_enum = None;
    if let Some(pc_slice) = find_first_bytes_slice(raw, 3) {
        if let Some(pe_slice) = find_first_bytes_slice(pc_slice, 60) {
            if let Some(pe_fields) = decode_protobuf_fields(pe_slice, 2, &[1]) {
                execution_model_enum = first_i64(&pe_fields, 1).filter(|&v| v > 0);
            }
        }
    }

    Some(ConversationGenMetadataRow {
        idx,
        input_tokens,
        cache_read_tokens,
        output_tokens,
        thinking_tokens,
        thinking_state,
        ttft_ms,
        streaming_ms,
        model_enum,
        usage_model_enum,
        model_name,
        raw_model_id,
        display_model_name,
        execution_model_enum,
    })
}

fn is_canonical_uuid(s: &str) -> bool {
    let b = s.as_bytes();
    if b.len() != 36 {
        return false;
    }
    for (i, &ch) in b.iter().enumerate() {
        if matches!(i, 8 | 13 | 18 | 23) {
            if ch != b'-' {
                return false;
            }
        } else if !ch.is_ascii_hexdigit() {
            return false;
        }
    }
    true
}

/// Decodes parent `cascade_id` UUID from `parent_references.data` protobuf field 6.
pub fn decode_derived_parent_cascade_id(raw: &[u8]) -> Option<String> {
    let fields = decode_protobuf_fields(raw, 1, &[6])?;
    let candidate = first_utf8(&fields, 6)?;
    if is_canonical_uuid(&candidate) {
        Some(candidate)
    } else {
        None
    }
}

/// Model priority tier matching Swift & TS:
/// - Level 3: concrete non-unknown, non-Orchestrator model
/// - Level 2: Orchestrator family
/// - Level 1: `unknown` or empty
pub fn model_priority_level(raw_model: &str) -> u8 {
    let trimmed = raw_model.trim().to_ascii_lowercase();
    if trimmed.is_empty() || trimmed == "unknown" {
        return 1;
    }
    if trimmed == "orchestrator"
        || trimmed.starts_with("orchestrator ")
        || trimmed.starts_with("orchestrator(")
        || trimmed.starts_with("orchestrator-")
        || trimmed.starts_with("orchestrator_")
    {
        return 2;
    }
    3
}

fn is_safe_model_name(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 64
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b' ' | b'.' | b'(' | b')' | b'_' | b'-'))
}

pub fn is_trusted_model_name_candidate(raw: &str, timestamp_ms: i64) -> bool {
    let trimmed = raw.trim();
    if !is_safe_model_name(trimmed) || model_priority_level(trimmed) != 3 {
        return false;
    }
    if is_known_model_enum_value(trimmed) {
        return true;
    }
    let parsed = parse_strict_model_identity(trimmed);
    if parsed.family == "unknown" || parsed.is_orchestrator_wrapper {
        return false;
    }
    price_for(trimmed, timestamp_ms).is_some()
}

pub fn resolve_enriched_model(
    transcript_model: &str,
    timestamp_ms: i64,
    gen_row: &ConversationGenMetadataRow,
) -> String {
    if model_priority_level(transcript_model) > 2 {
        return transcript_model.to_string();
    }

    let enums = known_model_enums();
    let mut candidate: Option<String> = None;

    if let Some(ref name) = gen_row.model_name {
        if is_trusted_model_name_candidate(name, timestamp_ms) {
            candidate = Some(name.trim().to_string());
        }
    }
    if candidate.is_none() {
        if let Some(m_enum) = gen_row.model_enum {
            if let Some(mapped) = enums.get(&m_enum) {
                if model_priority_level(mapped) == 3 {
                    candidate = Some(mapped.clone());
                }
            }
        }
    }
    if candidate.is_none() {
        if let (Some(exec_enum), Some(m_enum)) = (gen_row.execution_model_enum, gen_row.model_enum) {
            if exec_enum == m_enum {
                if let Some(mapped) = enums.get(&exec_enum) {
                    if model_priority_level(mapped) == 3 {
                        candidate = Some(mapped.clone());
                    }
                }
            }
        }
    }

    let Some(cand) = candidate else {
        return transcript_model.to_string();
    };

    if price_for(transcript_model, timestamp_ms).is_some()
        && price_for(&cand, timestamp_ms).is_none()
    {
        return transcript_model.to_string();
    }
    cand
}

pub fn turn_evidence_key(rec: &TranscriptRecord) -> String {
    format!(
        "{}|{}|{}|{}",
        rec.timestamp_ms, rec.input_tokens, rec.cache_read_tokens, rec.output_tokens
    )
}

pub struct EnrichmentOutcome {
    pub records: Vec<TranscriptRecord>,
    pub matched_count: usize,
    pub changed: bool,
    pub evidence_by_key: HashMap<String, TurnTelemetryEvidence>,
}

pub fn enrich_records_with_gen_rows(
    records: &[TranscriptRecord],
    gen_rows: &[ConversationGenMetadataRow],
    lookahead: usize,
    nominal_models: Option<&[String]>,
) -> EnrichmentOutcome {
    let mut evidence_by_key = HashMap::new();
    if records.is_empty() || gen_rows.is_empty() {
        return EnrichmentOutcome {
            records: records.to_vec(),
            matched_count: 0,
            changed: false,
            evidence_by_key,
        };
    }

    let mut out = records.to_vec();
    let mut gen_cursor = 0usize;
    let mut matched_count = 0usize;
    let mut changed = false;
    let window = lookahead.max(1);

    for i in 0..out.len() {
        let rec = &out[i];
        let upper = gen_rows.len().min(gen_cursor + window);
        let mut found: Option<usize> = None;
        let mut triplet_matches = 0usize;

        for (j, g) in gen_rows.iter().enumerate().take(upper).skip(gen_cursor) {
            if g.input_tokens == rec.input_tokens
                && g.cache_read_tokens == rec.cache_read_tokens
                && g.output_tokens == rec.output_tokens
            {
                if found.is_none() {
                    found = Some(j);
                }
                triplet_matches += 1;
            }
        }

        let Some(found_idx) = found else {
            continue;
        };
        let g = &gen_rows[found_idx];
        gen_cursor = found_idx + 1;
        matched_count += 1;

        let mut duplicate_rec_triplet = false;
        let rec_lower = i.saturating_sub(window - 1);
        let rec_upper = out.len().min(i + window);
        for (r, other) in out.iter().enumerate().take(rec_upper).skip(rec_lower) {
            if r == i {
                continue;
            }
            if other.input_tokens == rec.input_tokens
                && other.cache_read_tokens == rec.cache_read_tokens
                && other.output_tokens == rec.output_tokens
            {
                duplicate_rec_triplet = true;
                break;
            }
        }

        let match_confidence = if triplet_matches == 1 && !duplicate_rec_triplet {
            TelemetryMatchConfidence::ExactUnique
        } else {
            TelemetryMatchConfidence::Ambiguous
        };
        let nominal_model = nominal_models
            .and_then(|n| n.get(i))
            .cloned()
            .unwrap_or_else(|| rec.model.clone());

        evidence_by_key.insert(
            turn_evidence_key(rec),
            TurnTelemetryEvidence {
                db_row_idx: g.idx,
                match_confidence,
                nominal_model,
                thinking_state: g.thinking_state,
                thinking_tokens: g.thinking_tokens,
                chat_model_enum: g.model_enum,
                usage_model_enum: g.usage_model_enum,
                execution_model_enum: g.execution_model_enum,
                raw_model_id: g.raw_model_id.clone(),
                display_model_name: g.display_model_name.clone(),
            },
        );

        let merged_model = resolve_enriched_model(&rec.model, rec.timestamp_ms, g);
        let merged_thinking = g.thinking_tokens.or(rec.thinking_tokens);
        let merged_ttft = g.ttft_ms.or(rec.ttft_ms);
        let merged_streaming = g.streaming_ms.or(rec.streaming_ms);

        if merged_model != rec.model
            || merged_thinking != rec.thinking_tokens
            || merged_ttft != rec.ttft_ms
            || merged_streaming != rec.streaming_ms
        {
            changed = true;
            let mut next = rec.clone();
            next.model = merged_model;
            next.thinking_tokens = merged_thinking;
            next.ttft_ms = merged_ttft;
            next.streaming_ms = merged_streaming;
            out[i] = next;
        }
    }

    EnrichmentOutcome {
        records: out,
        matched_count,
        changed,
        evidence_by_key,
    }
}

fn is_valid_conversation_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 128
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

fn stat_regular_file(path: &Path) -> Option<(String, u64)> {
    let meta = fs::symlink_metadata(path).ok()?;
    if metadata_is_symlink_or_reparse(&meta) || !meta.is_file() {
        return None;
    }
    Some((
        format!("{}:{}", mtime_ms_from_metadata(&meta), meta.len()),
        meta.len(),
    ))
}

fn encode_sqlite_immutable_uri(db_path: &Path) -> String {
    let raw = db_path.to_string_lossy();
    let mut encoded = String::with_capacity(raw.len() + 32);
    if cfg!(windows) {
        encoded.push_str("file:///");
    } else {
        encoded.push_str("file:");
    }
    let normalized = raw.replace('\\', "/");
    for (idx, seg) in normalized.split('/').enumerate() {
        if idx > 0 {
            encoded.push('/');
        }
        // Keep Windows drive colon (e.g. `C:`) unencoded in first segment.
        if cfg!(windows) && idx == 0 && seg.len() == 2 && seg.as_bytes()[1] == b':' {
            encoded.push_str(seg);
        } else {
            for b in seg.bytes() {
                if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
                    encoded.push(b as char);
                } else {
                    use std::fmt::Write;
                    let _ = write!(&mut encoded, "%{b:02X}");
                }
            }
        }
    }
    encoded.push_str("?mode=ro&immutable=1");
    encoded
}

#[derive(Debug, Clone)]
pub struct ConversationTelemetryReader {
    pub conversations_dir: PathBuf,
}

impl ConversationTelemetryReader {
    pub fn new(conversations_dir: PathBuf) -> Self {
        Self { conversations_dir }
    }

    pub fn database_path(&self, conversation_id: &str) -> Option<PathBuf> {
        if !is_valid_conversation_id(conversation_id) {
            return None;
        }
        Some(self.conversations_dir.join(format!("{conversation_id}.db")))
    }

    pub fn signature(&self, conversation_id: &str) -> String {
        let Some(db_path) = self.database_path(conversation_id) else {
            return "missing".to_string();
        };
        if !is_database_path_symlink_free(&db_path) {
            return "missing".to_string();
        }
        let Some((main_sig, _)) = stat_regular_file(&db_path) else {
            return "missing".to_string();
        };
        let mut wal_os = db_path.as_os_str().to_os_string();
        wal_os.push("-wal");
        let wal_sig = stat_regular_file(&PathBuf::from(wal_os))
            .map(|(s, _)| s)
            .unwrap_or_default();
        format!("{main_sig}|{wal_sig}")
    }

    pub fn read_gen_metadata(&self, conversation_id: &str) -> ConversationDbReadResult {
        let Some(db_path) = self.database_path(conversation_id) else {
            return ConversationDbReadResult::Missing {
                signature: "missing".to_string(),
            };
        };
        if !is_database_path_symlink_free(&db_path) {
            return ConversationDbReadResult::Missing {
                signature: "missing".to_string(),
            };
        }
        let Some((main_sig, _)) = stat_regular_file(&db_path) else {
            return ConversationDbReadResult::Missing {
                signature: "missing".to_string(),
            };
        };
        let mut wal_os = db_path.as_os_str().to_os_string();
        wal_os.push("-wal");
        let wal_stat = stat_regular_file(&PathBuf::from(wal_os));
        let sig = format!(
            "{main_sig}|{}",
            wal_stat.as_ref().map(|(s, _)| s.as_str()).unwrap_or("")
        );
        let has_active_wal = wal_stat.as_ref().is_some_and(|(_, sz)| *sz > 0);

        let conn_res = if has_active_wal {
            Connection::open_with_flags(
                &db_path,
                OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
            )
        } else {
            let uri = encode_sqlite_immutable_uri(&db_path);
            Connection::open_with_flags(
                uri,
                OpenFlags::SQLITE_OPEN_READ_ONLY
                    | OpenFlags::SQLITE_OPEN_NO_MUTEX
                    | OpenFlags::SQLITE_OPEN_URI,
            )
        };

        let Ok(conn) = conn_res else {
            return ConversationDbReadResult::TransientFailure;
        };
        let _ = conn.busy_timeout(Duration::from_millis(150));

        let mut stmt = match conn.prepare("SELECT idx, data FROM gen_metadata ORDER BY idx ASC") {
            Ok(s) => s,
            Err(err) => {
                let msg = err.to_string().to_ascii_lowercase();
                if msg.contains("no such table") {
                    return ConversationDbReadResult::Loaded {
                        rows: Vec::new(),
                        signature: sig,
                        derived_parent_id: None,
                    };
                }
                return ConversationDbReadResult::TransientFailure;
            }
        };

        let mut rows = Vec::new();
        let query_iter = stmt.query_map([], |row| {
            let idx: Option<i64> = row.get(0).ok();
            let blob: Vec<u8> = row.get(1)?;
            Ok((idx, blob))
        });

        let Ok(iter) = query_iter else {
            return ConversationDbReadResult::TransientFailure;
        };

        for item in iter {
            match item {
                Ok((idx, blob)) if !blob.is_empty() => {
                    if let Some(decoded) = decode_generation_row(&blob, idx) {
                        rows.push(decoded);
                    }
                }
                Ok(_) => {}
                Err(_) => return ConversationDbReadResult::TransientFailure,
            }
        }

        let derived_parent_id = read_derived_parent_id(&conn, conversation_id);
        ConversationDbReadResult::Loaded {
            rows,
            signature: sig,
            derived_parent_id,
        }
    }
}

fn read_derived_parent_id(conn: &Connection, conversation_id: &str) -> Option<String> {
    let traj_type: i64 = conn
        .query_row("SELECT trajectory_type FROM trajectory_meta LIMIT 1", [], |r| {
            r.get(0)
        })
        .ok()?;
    if traj_type != DERIVED_TRAJECTORY_TYPE {
        return None;
    }
    let blob: Vec<u8> = conn
        .query_row(
            "SELECT data FROM parent_references ORDER BY idx ASC LIMIT 1",
            [],
            |r| r.get(0),
        )
        .ok()?;
    let parent_id = decode_derived_parent_cascade_id(&blob)?;
    if parent_id.eq_ignore_ascii_case(conversation_id) {
        return None;
    }
    Some(parent_id)
}
