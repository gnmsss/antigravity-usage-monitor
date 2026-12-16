use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

use chrono::DateTime;
use rusqlite::Connection;
use usage_core::{
    ConversationTelemetryReader, EngineOptions, PathResolverOptions, PeriodKey, QuotaEvaluator,
    QuotaWindowKind, ReadAlertsStore, RoutingHealthStatus, SessionSource,
    TelemetryMatchConfidence, ThinkingAccountingState, TranscriptIndex, TranscriptSourceConfig,
    UsageLedger, UsageMonitorEngine, compute_safe_line, decode_generation_row,
    detect_field_mismatch, known_model_enums, to_monitor_snapshot, turn_evidence_key,
};

fn encode_varint(mut v: u64) -> Vec<u8> {
    let mut out = Vec::new();
    loop {
        let b = (v & 0x7f) as u8;
        v >>= 7;
        if v != 0 {
            out.push(b | 0x80);
        } else {
            out.push(b);
            break;
        }
    }
    out
}

fn pb_varint(field: u64, value: u64) -> Vec<u8> {
    let mut out = encode_varint(field << 3);
    out.extend(encode_varint(value));
    out
}

fn pb_bytes(field: u64, payload: &[u8]) -> Vec<u8> {
    let mut out = encode_varint((field << 3) | 2);
    out.extend(encode_varint(payload.len() as u64));
    out.extend_from_slice(payload);
    out
}

fn pb_duration_ms(ms: u64) -> Vec<u8> {
    let sec = ms / 1000;
    let nanos = (ms % 1000) * 1_000_000;
    let mut out = Vec::new();
    if sec > 0 {
        out.extend(pb_varint(1, sec));
    }
    if nanos > 0 {
        out.extend(pb_varint(2, nanos));
    }
    out
}

struct SyntheticGenBlobOpts<'a> {
    chat_model_enum: Option<u64>,
    usage_model_enum: Option<u64>,
    execution_model_enum: Option<u64>,
    raw_model_id: Option<&'a str>,
    display_model_name: Option<&'a str>,
    input: u64,
    cache: u64,
    output: u64,
    thinking: Option<u64>,
    reply: Option<u64>,
    ttft_ms: Option<u64>,
    streaming_ms: Option<u64>,
}

fn synthetic_gen_blob(opts: &SyntheticGenBlobOpts<'_>) -> Vec<u8> {
    let mut usage = Vec::new();
    if let Some(u) = opts.usage_model_enum {
        usage.extend(pb_varint(1, u));
    }
    if opts.input > 0 {
        usage.extend(pb_varint(2, opts.input));
    }
    if opts.output > 0 {
        usage.extend(pb_varint(3, opts.output));
    }
    if opts.cache > 0 {
        usage.extend(pb_varint(5, opts.cache));
    }
    if let Some(k) = opts.thinking {
        usage.extend(pb_varint(9, k));
    }
    if let Some(r) = opts.reply {
        usage.extend(pb_varint(10, r));
    }

    let mut chat = Vec::new();
    if let Some(c) = opts.chat_model_enum {
        chat.extend(pb_varint(3, c));
    }
    chat.extend(pb_bytes(4, &usage));
    if let Some(f) = opts.ttft_ms {
        chat.extend(pb_bytes(11, &pb_duration_ms(f)));
    }
    if let Some(s) = opts.streaming_ms {
        chat.extend(pb_bytes(12, &pb_duration_ms(s)));
    }
    if let Some(raw) = opts.raw_model_id {
        chat.extend(pb_bytes(19, raw.as_bytes()));
    }
    if let Some(disp) = opts.display_model_name {
        chat.extend(pb_bytes(21, disp.as_bytes()));
    }

    let mut payload = pb_bytes(1, &chat);
    if let Some(ex) = opts.execution_model_enum {
        payload.extend(pb_bytes(3, &pb_bytes(60, &pb_varint(1, ex))));
    }
    payload
}

fn write_conv_db(db_path: &Path, blobs: &[Vec<u8>]) {
    if let Some(parent) = db_path.parent() {
        fs::create_dir_all(parent).unwrap();
    }
    let conn = Connection::open(db_path).unwrap();
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS gen_metadata (idx INTEGER PRIMARY KEY, data BLOB, size INTEGER);
         DELETE FROM gen_metadata;",
    )
    .unwrap();
    let mut stmt = conn
        .prepare("INSERT INTO gen_metadata (idx, data, size) VALUES (?1, ?2, ?3)")
        .unwrap();
    for (idx, blob) in blobs.iter().enumerate() {
        stmt.execute((idx as i64, blob.as_slice(), blob.len() as i64))
            .unwrap();
    }
}

fn make_temp_dir(tag: &str) -> PathBuf {
    let unique = format!(
        "aum-rust-test-{tag}-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    );
    let dir = std::env::temp_dir().join(unique);
    fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn wire_level_thinking_state_and_ledger_evidence_overlay() {
    let pos = decode_generation_row(
        &synthetic_gen_blob(&SyntheticGenBlobOpts {
            chat_model_enum: Some(1535),
            usage_model_enum: Some(1535),
            execution_model_enum: None,
            raw_model_id: None,
            display_model_name: None,
            input: 1000,
            cache: 5000,
            output: 300,
            thinking: Some(120),
            reply: Some(180),
            ttft_ms: Some(900),
            streaming_ms: Some(2500),
        }),
        Some(0),
    )
    .unwrap();
    assert_eq!(pos.thinking_state, ThinkingAccountingState::Positive);
    assert_eq!(pos.thinking_tokens, Some(120));
    assert_eq!(pos.ttft_ms, Some(900));
    assert_eq!(pos.streaming_ms, Some(2500));

    let explicit_zero_f9 = decode_generation_row(
        &synthetic_gen_blob(&SyntheticGenBlobOpts {
            chat_model_enum: Some(1535),
            usage_model_enum: Some(1535),
            execution_model_enum: None,
            raw_model_id: None,
            display_model_name: None,
            input: 1000,
            cache: 5000,
            output: 300,
            thinking: Some(0),
            reply: Some(300),
            ttft_ms: None,
            streaming_ms: None,
        }),
        Some(1),
    )
    .unwrap();
    assert_eq!(
        explicit_zero_f9.thinking_state,
        ThinkingAccountingState::ExplicitZero
    );
    assert_eq!(explicit_zero_f9.thinking_tokens, None);

    let proto3_omitted = decode_generation_row(
        &synthetic_gen_blob(&SyntheticGenBlobOpts {
            chat_model_enum: Some(1535),
            usage_model_enum: Some(1535),
            execution_model_enum: None,
            raw_model_id: None,
            display_model_name: None,
            input: 1000,
            cache: 5000,
            output: 300,
            thinking: None,
            reply: Some(300),
            ttft_ms: None,
            streaming_ms: None,
        }),
        Some(2),
    )
    .unwrap();
    assert_eq!(
        proto3_omitted.thinking_state,
        ThinkingAccountingState::ExplicitZero
    );

    let tmp = make_temp_dir("tracer");
    let brain_dir = tmp.join("brain");
    let conv_dir = tmp.join("conversations");
    let ledger_path = tmp.join("usage-monitor-ledger-v1.json");
    let cid = "conv-rust-tracer";
    let logs_dir = brain_dir.join(cid).join(".system_generated").join("logs");
    fs::create_dir_all(&logs_dir).unwrap();
    fs::write(
        logs_dir.join("transcript.jsonl"),
        "{\"created_at\":\"2026-12-13T08:00:00.000Z\",\"model\":\"gemini-4-neon-xhigh\",\"input_tokens\":4000,\"cache_read_tokens\":40000,\"output_tokens\":500}\n",
    )
    .unwrap();

    let db_path = conv_dir.join(format!("{cid}.db"));
    write_conv_db(
        &db_path,
        &[synthetic_gen_blob(&SyntheticGenBlobOpts {
            chat_model_enum: Some(1535),
            usage_model_enum: Some(1535),
            execution_model_enum: None,
            raw_model_id: Some("gemini-4-neon"),
            display_model_name: Some("Gemini 4 Neon (XHigh)"),
            input: 4000,
            cache: 40000,
            output: 500,
            thinking: Some(250),
            reply: Some(250),
            ttft_ms: Some(1200),
            streaming_ms: Some(3200),
        })],
    );

    let mut ledger = UsageLedger::new(ledger_path.clone(), None);
    let mut index = TranscriptIndex::new(vec![TranscriptSourceConfig {
        source: SessionSource::Desktop,
        source_id: "desktop".to_string(),
        source_label: None,
        brain_dir: brain_dir.clone(),
        telemetry_reader: Some(ConversationTelemetryReader::new(conv_dir.clone())),
    }]);

    let now_ms = DateTime::parse_from_rfc3339("2026-12-13T08:01:00Z")
        .unwrap()
        .timestamp_millis();
    let scan1 = index.refresh(Some(&mut ledger), now_ms, false);
    assert_eq!(scan1.records.len(), 1);
    let key = turn_evidence_key(&scan1.records[0]);
    let ev1 = scan1
        .evidence_by_conversation_id
        .get(cid)
        .and_then(|m| m.get(&key))
        .expect("evidence must survive ledger merge");
    assert_eq!(ev1.match_confidence, TelemetryMatchConfidence::ExactUnique);
    assert_eq!(ev1.thinking_state, ThinkingAccountingState::Positive);
    assert!(detect_field_mismatch(ev1, known_model_enums()).is_none());

    // UsageLedger v1 JSON strictly persists only allowed keys (t,m,i,c,o,k,f,s)
    let raw_ledger: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&ledger_path).unwrap()).unwrap();
    assert_eq!(raw_ledger["version"], 1);
    let allowed: HashSet<&str> = ["t", "m", "i", "c", "o", "k", "f", "s"].into_iter().collect();
    let entry_obj = raw_ledger["conversations"][cid][0].as_object().unwrap();
    for k in entry_obj.keys() {
        assert!(allowed.contains(k.as_str()), "unexpected ledger key {k}");
    }

    // DB-only mutation introduces chatEnum 1535 vs usageEnum 1533 mismatch
    let rev1 = scan1.evidence_revision;
    write_conv_db(
        &db_path,
        &[synthetic_gen_blob(&SyntheticGenBlobOpts {
            chat_model_enum: Some(1535),
            usage_model_enum: Some(1533),
            execution_model_enum: None,
            raw_model_id: Some("gemini-4-neon"),
            display_model_name: Some("Gemini 4 Neon (XHigh)"),
            input: 4000,
            cache: 40000,
            output: 500,
            thinking: Some(250),
            reply: Some(250),
            ttft_ms: Some(1200),
            streaming_ms: Some(3200),
        })],
    );
    // Force full rescan or size/mtime change to guarantee signature update on fast Windows ticks
    let scan2 = index.refresh(Some(&mut ledger), now_ms + 5000, true);
    assert!(scan2.evidence_revision > rev1);
    let ev2 = scan2
        .evidence_by_conversation_id
        .get(cid)
        .and_then(|m| m.get(&key))
        .unwrap();
    let mismatch = detect_field_mismatch(ev2, known_model_enums()).expect("mismatch expected");
    assert_eq!(mismatch.left_source, "chatEnum");
    assert_eq!(mismatch.right_source, "usageEnum");

    // DB deletion clears evidence cleanly
    fs::remove_file(&db_path).unwrap();
    let scan3 = index.refresh(Some(&mut ledger), now_ms + 10_000, false);
    assert!(scan3.evidence_by_conversation_id.get(cid).is_none());

    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn engine_end_to_end_with_t3_discovery_quota_and_read_alerts() {
    let tmp = make_temp_dir("engine-e2e");
    let home = tmp.join("home");
    let data_dir = tmp.join("app-data");

    // 1. Desktop brain + conversation DB (with hard mismatch anomaly)
    let desktop_root = home.join(".gemini").join("antigravity");
    let cid_desktop = "11111111-1111-1111-1111-111111111111";
    let d_logs = desktop_root
        .join("brain")
        .join(cid_desktop)
        .join(".system_generated")
        .join("logs");
    fs::create_dir_all(&d_logs).unwrap();
    fs::write(
        d_logs.join("transcript.jsonl"),
        "{\"created_at\":\"2026-12-16T09:00:00.000Z\",\"model\":\"gemini-4-neon-xhigh\",\"input_tokens\":5000,\"cache_read_tokens\":45000,\"output_tokens\":400}\n",
    )
    .unwrap();
    write_conv_db(
        &desktop_root
            .join("conversations")
            .join(format!("{cid_desktop}.db")),
        &[synthetic_gen_blob(&SyntheticGenBlobOpts {
            chat_model_enum: Some(1535),
            usage_model_enum: Some(1533),
            execution_model_enum: None,
            raw_model_id: Some("gemini-4-neon"),
            display_model_name: Some("Gemini 4 Neon (XHigh)"),
            input: 5000,
            cache: 45000,
            output: 400,
            thinking: Some(180),
            reply: Some(220),
            ttft_ms: Some(1100),
            streaming_ms: Some(2000),
        })],
    );

    // 2. T3 Code silently discovered isolated directory
    let t3_root = home
        .join(".t3")
        .join("userdata")
        .join("providers")
        .join("antigravity")
        .join("abcdef123456")
        .join("antigravity-acp");
    let cid_t3 = "22222222-2222-2222-2222-222222222222";
    let t3_logs = t3_root
        .join("brain")
        .join(cid_t3)
        .join(".system_generated")
        .join("logs");
    fs::create_dir_all(&t3_logs).unwrap();
    fs::write(
        t3_logs.join("transcript.jsonl"),
        "{\"created_at\":\"2026-12-16T09:05:00.000Z\",\"model\":\"claude-sonnet-4-5\",\"input_tokens\":2000,\"cache_read_tokens\":18000,\"output_tokens\":300}\n",
    )
    .unwrap();

    // 3. Official CLI statusLine snapshot
    let cli_dir = home.join(".gemini").join("antigravity-cli");
    fs::create_dir_all(&cli_dir).unwrap();
    let now_ms = DateTime::parse_from_rfc3339("2026-12-16T09:10:00Z")
        .unwrap()
        .timestamp_millis();
    fs::write(
        cli_dir.join("usage-monitor-snapshot.json"),
        serde_json::json!({
            "plan_tier": "ULTRA",
            "email": "dev@example.com",
            "_captured_at": (now_ms - 15_000) / 1000,
            "quota": {
                "gemini_5h": {
                    "remaining_fraction": 0.62,
                    "reset_time": "2026-12-16T12:10:00Z"
                },
                "gemini_weekly": {
                    "remaining_fraction": 0.71,
                    "reset_time": "2026-12-20T09:10:00Z"
                }
            }
        })
        .to_string(),
    )
    .unwrap();

    let mut engine = UsageMonitorEngine::new(EngineOptions {
        path_options: PathResolverOptions {
            home_dir: Some(home.clone()),
            data_dir: Some(data_dir.clone()),
            env_overrides: HashMap::new(),
            use_plugin_data_dir: false,
        },
        enable_auto_discovery: true,
        billing_day: 0,
        session_limit: 30,
    });

    let report1 = engine.refresh(now_ms, false);
    assert!(report1.official_quota.has_snapshot);
    assert_eq!(report1.official_quota.plan_tier.as_deref(), Some("ULTRA"));
    assert_eq!(report1.official_quota.buckets.len(), 2);
    assert_eq!(report1.external_source_labels, vec!["T3 Code".to_string()]);
    assert_eq!(report1.periods[&PeriodKey::All].request_count, 2);
    assert_eq!(report1.routing_summary.status, RoutingHealthStatus::Hard);
    assert_eq!(report1.unread_routing_hard_count, 1);
    assert!(!report1.unread_routing_event_keys.is_empty());

    // Mark routing alerts as read -> unread count drops to 0 while raw history remains
    engine.mark_routing_alerts_read(&report1.unread_routing_event_keys, now_ms + 1000);
    let report2 = engine.refresh(now_ms + 1000, false);
    assert_eq!(report2.routing_summary.status, RoutingHealthStatus::Hard);
    assert_eq!(report2.unread_routing_hard_count, 0);
    assert!(report2.unread_routing_event_keys.is_empty());

    let snap = to_monitor_snapshot(&report2, 1);
    assert!(!snap.is_demo_data);
    assert!(snap.quota.is_official_bridge_ready);
    assert_eq!(snap.quota.plan_tier, "ULTRA");
    assert_eq!(snap.taskbar_metrics().top_value, "38%");
    assert_eq!(snap.taskbar_metrics().bottom_value, "29%");

    // Verify futureVersion read-only protection on ReadAlertsStore
    let future_alerts = tmp.join("future-alerts.json");
    let future_raw = r#"{"version":99,"updatedAt":"2099-01-01T00:00:00Z","readKeys":{"k1":1}}"#;
    fs::write(&future_alerts, future_raw).unwrap();
    let mut store = ReadAlertsStore::new(future_alerts.clone());
    store.mark_read(&["k2".to_string()], now_ms);
    assert_eq!(fs::read_to_string(&future_alerts).unwrap(), future_raw);

    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn quota_safe_line_and_reset_elapsed_match_contract() {
    let now_ms = DateTime::parse_from_rfc3339("2026-12-16T12:00:00Z")
        .unwrap()
        .timestamp_millis();

    // 5h window: 2.5h remaining -> 50% elapsed -> safe_line = 0.50, settling = false
    let (safe_5h, settling_5h) = compute_safe_line(
        QuotaWindowKind::FiveHour,
        Some(now_ms + (2.5 * 3600.0 * 1000.0) as i64),
        now_ms,
        false,
    )
    .unwrap();
    assert!((safe_5h - 0.50).abs() < 1e-6);
    assert!(!settling_5h);

    // 5h window in first 10% (15m elapsed, 4h45m remaining) -> settling = true
    let (safe_5h_early, settling_early) = compute_safe_line(
        QuotaWindowKind::FiveHour,
        Some(now_ms + (4.75 * 3600.0 * 1000.0) as i64),
        now_ms,
        false,
    )
    .unwrap();
    assert!((safe_5h_early - 0.05).abs() < 1e-6);
    assert!(settling_early);

    // Weekly window: 3.5 days remaining -> day 4 of 7 -> 4/7
    let (safe_wk, settling_wk) = compute_safe_line(
        QuotaWindowKind::Weekly,
        Some(now_ms + (3.5 * 86_400.0 * 1000.0) as i64),
        now_ms,
        false,
    )
    .unwrap();
    assert!((safe_wk - (4.0 / 7.0)).abs() < 1e-6);
    assert!(!settling_wk);

    let evaluator = QuotaEvaluator::default();
    let raw: usage_core::quota::RawStatusLineSnapshot = serde_json::from_value(serde_json::json!({
        "_captured_at": (now_ms - 10_000) / 1000,
        "quota": {
            "gemini_5h": {
                "remaining_fraction": 0.10,
                "reset_time": "2026-12-16T11:55:00Z"
            }
        }
    }))
    .unwrap();
    let evaluated = evaluator.evaluate(&raw, now_ms - 10_000, now_ms);
    assert_eq!(evaluated.payload.buckets.len(), 1);
    assert!(evaluated.payload.buckets[0].is_reset_elapsed);
    assert_eq!(evaluated.payload.buckets[0].used_fraction, 0.0);
    assert_eq!(evaluated.payload.buckets[0].remaining_percentage_int, 100);
}
