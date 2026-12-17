use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::PathBuf;

use chrono::Utc;
use serde::{Deserialize, Serialize};

use crate::aggregator::{
    AggregationInput, CollaborationModeSummary, DailyTrendPoint, ModelBreakdownItem, PeriodKey,
    PeriodSummary, SessionUsageItem, aggregate_usage,
};
use crate::external_sources::{
    ConversationAttributionEntry, SourceAttributionStore, discover_known_sources,
};
use crate::formatting::format_currency_compact;
use crate::fs_safe::{file_identity_token, metadata_is_symlink_or_reparse};
use crate::hub::{HubBucketEntry, aggregate_hub_daily_buckets};
use crate::ledger::UsageLedger;
use crate::models::{
    ActiveAgentSummary, DailyUsagePoint, ModelSpendItem, MonitorSnapshot, OutputSpeedStats,
    QuotaBucket, QuotaSummary, RoutingAlertSummary, SpendSummary,
};
use crate::paths::{
    PathResolverOptions, ResolvedExternalSource, ResolvedPaths, SessionSource, resolve_extra_sources,
    resolve_paths,
};
use crate::pricing::known_model_enums;
use crate::quota::{OfficialQuotaPayload, QuotaEvaluator, QuotaWindowKind};
use crate::routing_anomaly::{
    AnalyzeSessionRoutingParams, DashboardRoutingSummary, ReadAlertsStore, RoutingHealthStatus,
    analyze_session_routing, build_model_baseline_index,
};
use crate::running_agents::{
    AgentInspectionCache, AgentInspectionOptions, AgentInspectionResult, ConversationMeta,
    DEFAULT_MAX_STALE_MS, ExternalAgentDbSource, RunningAgentsPayload, inspect_running_agents,
};
use crate::session_details::{SessionDetailsBuildResult, build_session_request_items};
use crate::telemetry::{ConversationTelemetryReader, TranscriptRecord};
use crate::topology::{CollaborationMode, ConversationTopologyStore};
use crate::transcript::{TranscriptIndex, TranscriptScanResult, TranscriptSourceConfig};

#[derive(Debug, Clone)]
pub struct EngineOptions {
    pub path_options: PathResolverOptions,
    /// When true, silently probes known third-party Antigravity ACP directories
    /// (such as T3 Code `~/.t3/userdata/providers/antigravity/<hash>/antigravity-acp`).
    pub enable_auto_discovery: bool,
    /// Billing cycle start day (`1..=31`), or `0` for rolling 30-day window.
    pub billing_day: i32,
    pub session_limit: usize,
}

impl Default for EngineOptions {
    fn default() -> Self {
        Self {
            path_options: PathResolverOptions::default(),
            enable_auto_discovery: true,
            billing_day: 0,
            session_limit: 80,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DashboardReport {
    pub schema_version: u32,
    pub generated_at_ms: i64,
    pub official_quota: OfficialQuotaPayload,
    pub periods: HashMap<PeriodKey, PeriodSummary>,
    pub models_by_period: HashMap<PeriodKey, Vec<ModelBreakdownItem>>,
    pub collaboration_by_period: HashMap<PeriodKey, Vec<CollaborationModeSummary>>,
    pub daily_trend: Vec<DailyTrendPoint>,
    pub active_session: Option<SessionUsageItem>,
    #[serde(default)]
    pub active_session_explicit: bool,
    pub sessions: Vec<SessionUsageItem>,
    pub running_agents: RunningAgentsPayload,
    pub routing_summary: DashboardRoutingSummary,
    pub unread_routing_hard_count: usize,
    pub unread_routing_suspected_count: usize,
    pub unread_routing_event_keys: Vec<String>,
    pub external_source_labels: Vec<String>,
    pub baseline_revision: String,
    #[serde(default)]
    pub hub_daily_buckets: Vec<HubBucketEntry>,
}

pub struct UsageMonitorEngine {
    pub paths: ResolvedPaths,
    enable_auto_discovery: bool,
    billing_day: i32,
    session_limit: usize,
    ledger: UsageLedger,
    attribution_store: SourceAttributionStore,
    topology_store: ConversationTopologyStore,
    read_alerts_store: ReadAlertsStore,
    agent_cache: AgentInspectionCache,
    transcript_index: TranscriptIndex,
    quota_evaluator: QuotaEvaluator,
    last_sources_signature: Option<String>,
    active_extra_sources: Vec<ResolvedExternalSource>,
}

impl UsageMonitorEngine {
    pub fn new(options: EngineOptions) -> Self {
        let paths = resolve_paths(&options.path_options);
        let ledger = UsageLedger::new(paths.ledger_path.clone(), paths.legacy_ledger_path.clone());
        let attribution_store = SourceAttributionStore::new(
            paths.attribution_path.clone(),
            paths.legacy_attribution_path.clone(),
        );
        let topology_store = ConversationTopologyStore::new(
            paths.topology_path.clone(),
            paths.legacy_topology_path.clone(),
        );
        let read_alerts_store = ReadAlertsStore::new(paths.read_alerts_path.clone());
        let base_sources = build_transcript_source_configs(&paths, &[]);
        let transcript_index = TranscriptIndex::new(base_sources);

        Self {
            paths,
            enable_auto_discovery: options.enable_auto_discovery,
            billing_day: options.billing_day,
            session_limit: options.session_limit.max(1),
            ledger,
            attribution_store,
            topology_store,
            read_alerts_store,
            agent_cache: AgentInspectionCache::default(),
            transcript_index,
            quota_evaluator: QuotaEvaluator::default(),
            last_sources_signature: None,
            active_extra_sources: Vec::new(),
        }
    }

    pub fn set_billing_day(&mut self, billing_day: i32) {
        self.billing_day = billing_day;
    }

    pub fn mark_routing_alerts_read(&mut self, keys: &[String], now_ms: i64) {
        let _ = self.read_alerts_store.mark_read(keys, now_ms);
    }

    pub fn refresh_now(&mut self, force_rescan: bool) -> DashboardReport {
        self.refresh(Utc::now().timestamp_millis(), force_rescan)
    }

    pub fn refresh(&mut self, now_ms: i64, force_rescan: bool) -> DashboardReport {
        self.sync_external_sources(force_rescan);

        let quota_ctx = self
            .quota_evaluator
            .load_and_evaluate(&self.paths.snapshot_path, now_ms);
        let scan_result = self
            .transcript_index
            .refresh(Some(&mut self.ledger), now_ms, force_rescan);

        let (visible_records, merged_sources, merged_labels, calibration_excluded) =
            self.reconcile_attribution_and_visibility(&scan_result, now_ms);

        let agent_info =
            self.inspect_agents_with_topology(now_ms, &scan_result.derived_parent_by_conversation_id);

        let read_event_keys = self.read_alerts_store.snapshot(now_ms);
        let read_keys_ref = if read_event_keys.is_empty() {
            None
        } else {
            Some(&read_event_keys)
        };

        let agg = aggregate_usage(&AggregationInput {
            records: &visible_records,
            now_ms,
            official_five_hour_reset_ms: quota_ctx.primary_five_hour_reset_ms,
            official_weekly_reset_ms: quota_ctx.primary_weekly_reset_ms,
            official_weekly_used_fraction: quota_ctx.primary_weekly_used_fraction,
            official_quota_is_stale: quota_ctx.payload.is_stale,
            official_weekly_reset_elapsed: quota_ctx.primary_weekly_reset_elapsed,
            billing_day: self.billing_day,
            saved_full_week_cost_usd: None,
            saved_full_week_tokens: None,
            conversations_by_id: &agent_info.conversations_by_id,
            sources_by_conversation_id: &merged_sources,
            source_labels_by_conversation_id: &merged_labels,
            snapshot_conversation_id: quota_ctx.snapshot_conversation_id.as_deref(),
            snapshot_conversation_title: quota_ctx.snapshot_conversation_title.as_deref(),
            session_limit: self.session_limit,
            focus_conversation_id: None,
            evidence_by_conversation_id: Some(&scan_result.evidence_by_conversation_id),
            switch_signals_by_conversation_id: Some(&scan_result.switch_signals_by_conversation_id),
            evidence_revision: scan_result.evidence_revision,
            calibration_excluded_conversation_ids: if calibration_excluded.is_empty() {
                None
            } else {
                Some(&calibration_excluded)
            },
            routing_read_event_keys: read_keys_ref,
        });

        let (unread_hard, unread_suspected, unread_keys) =
            collect_recent_unread_routing(&agg.sessions, now_ms);

        let mut ext_labels: Vec<String> = self
            .active_extra_sources
            .iter()
            .map(|s| s.label.clone())
            .filter(|l| !l.is_empty())
            .collect();
        ext_labels.sort();
        ext_labels.dedup();

        let hub_daily_buckets = aggregate_hub_daily_buckets(&visible_records, now_ms, 30);

        DashboardReport {
            schema_version: 1,
            generated_at_ms: now_ms,
            official_quota: quota_ctx.payload,
            periods: agg.periods,
            models_by_period: agg.models_by_period,
            collaboration_by_period: agg.collaboration_by_period,
            daily_trend: agg.daily_trend,
            active_session: agg.active_session,
            active_session_explicit: agg.active_session_explicit,
            sessions: agg.sessions,
            running_agents: agent_info.running_agents,
            routing_summary: agg.routing_summary,
            unread_routing_hard_count: unread_hard,
            unread_routing_suspected_count: unread_suspected,
            unread_routing_event_keys: unread_keys,
            external_source_labels: ext_labels,
            baseline_revision: agg.baseline_revision,
            hub_daily_buckets,
        }
    }

    pub fn get_session_requests(
        &mut self,
        conversation_id: &str,
        now_ms: i64,
        force_rescan: bool,
    ) -> SessionDetailsBuildResult {
        self.sync_external_sources(force_rescan);
        let scan_result = self
            .transcript_index
            .refresh(Some(&mut self.ledger), now_ms, force_rescan);
        let (visible_records, _, _, _) =
            self.reconcile_attribution_and_visibility(&scan_result, now_ms);

        let needle = conversation_id
            .trim()
            .strip_prefix("conversation://")
            .or_else(|| conversation_id.trim().strip_prefix("CONVERSATION://"))
            .unwrap_or(conversation_id.trim())
            .to_ascii_lowercase();

        let mut by_conv: HashMap<String, Vec<TranscriptRecord>> = HashMap::new();
        for rec in visible_records {
            by_conv
                .entry(rec.conversation_id.clone())
                .or_default()
                .push(rec);
        }

        let resolved_id = if needle.is_empty() {
            None
        } else if by_conv.contains_key(conversation_id.trim()) {
            Some(conversation_id.trim().to_string())
        } else {
            by_conv
                .keys()
                .find(|cid| cid.to_ascii_lowercase() == needle)
                .cloned()
                .or_else(|| {
                    let matches: Vec<&String> = by_conv
                        .keys()
                        .filter(|cid| cid.to_ascii_lowercase().starts_with(&needle))
                        .collect();
                    if matches.len() == 1 {
                        Some(matches[0].clone())
                    } else {
                        None
                    }
                })
        };

        let Some(cid) = resolved_id else {
            return build_session_request_items(&[], None);
        };
        let conv_records = by_conv.get(&cid).map(Vec::as_slice).unwrap_or(&[]);
        let baseline_index = build_model_baseline_index(
            &scan_result.records,
            now_ms,
            Some(&scan_result.evidence_by_conversation_id),
            known_model_enums(),
        );
        let analysis = analyze_session_routing(AnalyzeSessionRoutingParams {
            conversation_id: &cid,
            records: conv_records,
            evidence_by_key: scan_result.evidence_by_conversation_id.get(&cid),
            switch_signals_by_key: scan_result.switch_signals_by_conversation_id.get(&cid),
            baseline_index: Some(&baseline_index),
            known_enums: known_model_enums(),
            evidence_revision: scan_result.evidence_revision,
        });
        build_session_request_items(conv_records, Some(&analysis))
    }

    fn compute_sources_watch_signature(&self) -> String {
        let mut parts = vec![
            format!("env={}", self.paths.extra_data_dirs_env_raw),
            format!("auto={}", self.enable_auto_discovery),
        ];
        for cfg in &self.paths.sources_config_candidates {
            let sig = fs::symlink_metadata(cfg)
                .ok()
                .filter(|m| !metadata_is_symlink_or_reparse(m) && m.is_file())
                .map(|m| file_identity_token(&m))
                .unwrap_or_else(|| "missing".to_string());
            parts.push(format!("{}:{sig}", cfg.to_string_lossy()));
        }
        if self.enable_auto_discovery {
            let t3_dir = self
                .paths
                .home_dir
                .join(".t3")
                .join("userdata")
                .join("providers")
                .join("antigravity");
            let sig = fs::symlink_metadata(&t3_dir)
                .ok()
                .filter(|m| !metadata_is_symlink_or_reparse(m) && m.is_dir())
                .map(|m| file_identity_token(&m))
                .unwrap_or_else(|| "missing".to_string());
            parts.push(format!("t3:{sig}"));
        }
        parts.join("|")
    }

    fn sync_external_sources(&mut self, force: bool) {
        let sig = self.compute_sources_watch_signature();
        if !force && self.last_sources_signature.as_deref() == Some(sig.as_str()) {
            return;
        }
        self.last_sources_signature = Some(sig);

        let discovered: Vec<(PathBuf, String)> = if self.enable_auto_discovery {
            let mut excluded = Vec::new();
            if let Some(p) = self.paths.brain_dir.parent() {
                excluded.push(p.to_path_buf());
            }
            if let Some(ref cli_b) = self.paths.cli_brain_dir {
                if let Some(p) = cli_b.parent() {
                    excluded.push(p.to_path_buf());
                }
            }
            discover_known_sources(&self.paths.home_dir, &excluded)
                .into_iter()
                .map(|d| (d.root_path, d.label))
                .collect()
        } else {
            Vec::new()
        };

        self.active_extra_sources = resolve_extra_sources(&self.paths, &discovered, false);
        let configs = build_transcript_source_configs(&self.paths, &self.active_extra_sources);
        self.transcript_index.update_sources(configs);
    }

    fn reconcile_attribution_and_visibility(
        &mut self,
        scan_result: &TranscriptScanResult,
        now_ms: i64,
    ) -> (
        Vec<TranscriptRecord>,
        HashMap<String, SessionSource>,
        HashMap<String, String>,
        HashSet<String>,
    ) {
        let mut live_updates: HashMap<String, ConversationAttributionEntry> = HashMap::new();
        for (cid, &kind) in &scan_result.sources_by_conversation_id {
            let source_id = scan_result
                .source_ids_by_conversation_id
                .get(cid)
                .cloned()
                .unwrap_or_else(|| format!("{kind:?}").to_ascii_lowercase());
            let label = scan_result.source_labels_by_conversation_id.get(cid).cloned();
            live_updates.insert(
                cid.clone(),
                ConversationAttributionEntry {
                    source_id,
                    kind,
                    label,
                },
            );
        }

        let mut persisted = self.attribution_store.merge_and_persist(&live_updates, now_ms);
        let active_lookup = build_active_external_lookup(&self.active_extra_sources);

        let mut alias_migrations: HashMap<String, ConversationAttributionEntry> = HashMap::new();
        for (cid, attr) in &persisted {
            if attr.kind != SessionSource::External || live_updates.contains_key(cid) {
                continue;
            }
            if let Some(matched) = active_lookup.get(&attr.source_id) {
                if matched.id != attr.source_id {
                    alias_migrations.insert(
                        cid.clone(),
                        ConversationAttributionEntry {
                            source_id: matched.id.clone(),
                            kind: SessionSource::External,
                            label: Some(matched.label.clone()),
                        },
                    );
                }
            }
        }
        if !alias_migrations.is_empty() {
            persisted = self
                .attribution_store
                .merge_and_persist(&alias_migrations, now_ms);
        }

        let mut merged_sources: HashMap<String, SessionSource> = HashMap::new();
        let mut merged_labels: HashMap<String, String> = HashMap::new();
        let mut excluded_external: HashSet<String> = HashSet::new();
        let mut calibration_excluded: HashSet<String> = HashSet::new();

        for (cid, attr) in &persisted {
            if attr.kind == SessionSource::External {
                let Some(matched) = active_lookup.get(&attr.source_id) else {
                    excluded_external.insert(cid.clone());
                    continue;
                };
                merged_sources.insert(cid.clone(), SessionSource::External);
                let label = if !matched.label.is_empty() {
                    matched.label.clone()
                } else {
                    attr.label.clone().unwrap_or_else(|| "External".to_string())
                };
                merged_labels.insert(cid.clone(), label);
                if !matched.include_in_quota_calibration {
                    calibration_excluded.insert(cid.clone());
                }
            } else {
                merged_sources.insert(cid.clone(), attr.kind);
                if let Some(ref lbl) = attr.label {
                    merged_labels.insert(cid.clone(), lbl.clone());
                }
            }
        }

        for (cid, &kind) in &scan_result.sources_by_conversation_id {
            if excluded_external.contains(cid) {
                continue;
            }
            merged_sources.insert(cid.clone(), kind);
            if kind == SessionSource::External {
                let sid = scan_result
                    .source_ids_by_conversation_id
                    .get(cid)
                    .map(String::as_str)
                    .unwrap_or("");
                let matched = active_lookup.get(sid);
                if matched.is_none_or(|m| !m.include_in_quota_calibration) {
                    calibration_excluded.insert(cid.clone());
                }
            }
        }
        for (cid, label) in &scan_result.source_labels_by_conversation_id {
            if !excluded_external.contains(cid) {
                merged_labels.insert(cid.clone(), label.clone());
            }
        }

        let visible_records = if excluded_external.is_empty() {
            scan_result.records.clone()
        } else {
            scan_result
                .records
                .iter()
                .filter(|r| !excluded_external.contains(&r.conversation_id))
                .cloned()
                .collect()
        };

        (
            visible_records,
            merged_sources,
            merged_labels,
            calibration_excluded,
        )
    }

    fn inspect_agents_with_topology(
        &mut self,
        now_ms: i64,
        derived_parents: &HashMap<String, String>,
    ) -> AgentInspectionResult {
        let persisted = self.topology_store.snapshot(now_ms);
        let ext_db_sources: Vec<ExternalAgentDbSource> = self
            .active_extra_sources
            .iter()
            .filter(|s| s.can_scan_filesystem)
            .map(|s| ExternalAgentDbSource {
                source_id: s.id.clone(),
                label: s.label.clone(),
                db_path: s.summary_db_path.clone(),
                brain_dir: Some(s.brain_dir.clone()),
            })
            .collect();
        let brain_dirs = self.transcript_index.brain_dirs();

        let mut agent_info = inspect_running_agents(
            &AgentInspectionOptions {
                desktop_db_candidates: &self.paths.desktop_db_candidates,
                cli_db_path: self.paths.cli_db_path.as_deref(),
                external_sources: &ext_db_sources,
                brain_dirs: &brain_dirs,
                now_ms,
                max_stale_ms: DEFAULT_MAX_STALE_MS,
                persisted_topology: &persisted,
                derived_parent_by_conversation_id: derived_parents,
            },
            Some(&mut self.agent_cache),
        );

        let merged_nodes = self.topology_store.merge_and_persist(
            &agent_info.live_topology_rows,
            &agent_info.swarm_coordinator_ids,
            now_ms,
        );

        for (cid, node) in merged_nodes {
            if let Some(existing) = agent_info.conversations_by_id.get_mut(&cid) {
                existing.parent_conversation_id = node.parent_conversation_id;
                existing.root_conversation_id = node.root_conversation_id;
                existing.nesting_depth = node.nesting_depth;
                existing.collaboration_mode = node.mode;
                existing.is_builtin_subagent = node.is_builtin_subagent;
                if !node.agent_name.is_empty() {
                    existing.agent_name = node.agent_name;
                }
            } else {
                agent_info.conversations_by_id.insert(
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
                        agent_name: String::new(),
                        root_conversation_id: node.root_conversation_id,
                        collaboration_mode: node.mode,
                        is_builtin_subagent: node.is_builtin_subagent,
                    },
                );
            }
        }

        agent_info
    }
}

fn build_active_external_lookup(
    extra_sources: &[ResolvedExternalSource],
) -> HashMap<String, &ResolvedExternalSource> {
    let mut lookup = HashMap::new();
    for src in extra_sources {
        lookup.insert(src.id.clone(), src);
    }
    for src in extra_sources {
        for alias in &src.alias_ids {
            lookup.entry(alias.clone()).or_insert(src);
        }
    }
    lookup
}

fn build_transcript_source_configs(
    paths: &ResolvedPaths,
    extra_sources: &[ResolvedExternalSource],
) -> Vec<TranscriptSourceConfig> {
    let mut configs: Vec<TranscriptSourceConfig> = paths
        .transcript_sources
        .iter()
        .map(|src| TranscriptSourceConfig {
            source: src.source,
            source_id: src.source_id.clone(),
            source_label: src.source_label.clone(),
            brain_dir: src.brain_dir.clone(),
            telemetry_reader: src
                .conversations_dir
                .as_ref()
                .map(|dir| ConversationTelemetryReader::new(dir.clone())),
        })
        .collect();

    for ext in extra_sources {
        if !ext.can_scan_filesystem {
            continue;
        }
        configs.push(TranscriptSourceConfig {
            source: SessionSource::External,
            source_id: ext.id.clone(),
            source_label: Some(ext.label.clone()),
            brain_dir: ext.brain_dir.clone(),
            telemetry_reader: ext
                .conversations_dir
                .as_ref()
                .map(|dir| ConversationTelemetryReader::new(dir.clone())),
        });
    }

    configs
}

fn collect_recent_unread_routing(
    sessions: &[SessionUsageItem],
    now_ms: i64,
) -> (usize, usize, Vec<String>) {
    let cutoff = now_ms - 24 * 3600 * 1000;
    let mut hard = 0usize;
    let mut suspected = 0usize;
    let mut keys = Vec::new();
    let mut seen = HashSet::new();

    for s in sessions {
        let updated_ms = chrono::DateTime::parse_from_rfc3339(&s.last_updated_at)
            .ok()
            .map(|dt| dt.timestamp_millis())
            .unwrap_or(0);
        if updated_ms < cutoff {
            continue;
        }
        let Some(ref h) = s.routing_health else {
            continue;
        };
        if h.status == RoutingHealthStatus::Ok {
            continue;
        }
        hard += h.unread_hard_count.unwrap_or(h.hard_count);
        suspected += h.unread_suspected_count.unwrap_or(h.suspected_count);
        let session_keys = h
            .unread_event_keys
            .as_ref()
            .or(h.anomaly_event_keys.as_ref());
        if let Some(list) = session_keys {
            for k in list {
                if seen.insert(k.clone()) {
                    keys.push(k.clone());
                }
            }
        }
    }

    (hard, suspected, keys)
}

fn short_bucket_label(bucket_id: &str, kind: QuotaWindowKind) -> String {
    let lower = bucket_id.to_ascii_lowercase();
    let is_3p = lower.contains("3p")
        || lower.contains("third")
        || lower.contains("claude")
        || lower.contains("gpt")
        || lower.contains("openai");
    match kind {
        QuotaWindowKind::FiveHour => {
            if is_3p {
                "3P".to_string()
            } else {
                "5H".to_string()
            }
        }
        QuotaWindowKind::Weekly => {
            if is_3p {
                "3W".to_string()
            } else {
                "WK".to_string()
            }
        }
        QuotaWindowKind::Other => {
            if is_3p {
                "3P".to_string()
            } else {
                "Q".to_string()
            }
        }
    }
}

fn format_mode_tag(mode: CollaborationMode) -> Option<String> {
    match mode {
        CollaborationMode::Solo => None,
        CollaborationMode::Swarm => Some("Swarm".to_string()),
        CollaborationMode::Teamwork => Some("Teamwork".to_string()),
        CollaborationMode::Subagent => Some("Subagent".to_string()),
    }
}

fn map_period_to_spend(
    period: PeriodKey,
    report: &DashboardReport,
    today_cost_usd: f64,
    daily_points: &[DailyUsagePoint],
) -> SpendSummary {
    let summary = report.periods.get(&period);
    let models_raw = report
        .models_by_period
        .get(&period)
        .map(Vec::as_slice)
        .unwrap_or(&[]);

    let models: Vec<ModelSpendItem> = models_raw
        .iter()
        .take(5)
        .map(|m| {
            let source_tag = if m.has_non_solo_sources {
                m.source_breakdown
                    .iter()
                    .find(|s| s.mode != CollaborationMode::Solo)
                    .and_then(|s| format_mode_tag(s.mode))
                    .map(|tag| format!("含 {tag}"))
            } else {
                None
            };
            ModelSpendItem {
                model_name: m.display_name.clone(),
                share_fraction: m.share,
                estimated_cost_usd: m.cost_usd,
                thinking_fraction: m.thinking_share,
                source_tag,
            }
        })
        .collect();

    let collaboration = report
        .collaboration_by_period
        .get(&period)
        .cloned()
        .unwrap_or_default();

    let Some(s) = summary else {
        return SpendSummary {
            period_range_label: "—".to_string(),
            cycle_progress_label: "本地只读统计".to_string(),
            estimated_cost_usd: 0.0,
            projected_cost_usd: None,
            today_cost_usd,
            total_tokens: 0,
            request_count: 0,
            input_tokens: 0,
            output_tokens: 0,
            cache_read_tokens: 0,
            cache_hit_rate: 0.0,
            cache_saved_usd: 0.0,
            thinking_fraction: None,
            has_unpriced_models: false,
            daily_points: daily_points.to_vec(),
            models,
            collaboration,
        };
    };

    let cycle_progress_label = match period {
        PeriodKey::Today => "今日累计 · 含缓存省钱估算".to_string(),
        PeriodKey::Week => {
            if let Some(rem) = s.projected_remaining_cost_usd.filter(|&v| v > 0.01) {
                format!(
                    "第 {} / {} 天 · 预计还剩 {}",
                    s.elapsed_days,
                    s.total_days,
                    format_currency_compact(rem)
                )
            } else {
                format!("第 {} / {} 天 · 周度窗口", s.elapsed_days, s.total_days)
            }
        }
        PeriodKey::Month => {
            if s.label_zh == "近 30 天" {
                "滚动近 30 天 · 本地对话统计".to_string()
            } else {
                format!("第 {} / {} 天 · 月度账单周期", s.elapsed_days, s.total_days)
            }
        }
        _ => format!("第 {} / {} 天", s.elapsed_days, s.total_days),
    };

    SpendSummary {
        period_range_label: s.period_range_zh.clone(),
        cycle_progress_label,
        estimated_cost_usd: s.estimated_cost_usd,
        projected_cost_usd: s.projected_cost_usd,
        today_cost_usd,
        total_tokens: s.total_tokens,
        request_count: s.request_count as u64,
        input_tokens: s.uncached_input_tokens,
        output_tokens: s.output_tokens,
        cache_read_tokens: s.cache_read_tokens,
        cache_hit_rate: s.cache_hit_rate,
        cache_saved_usd: s.cache_savings_usd,
        thinking_fraction: s.thinking_share,
        has_unpriced_models: s.has_unpriced_models,
        daily_points: daily_points.to_vec(),
        models,
        collaboration,
    }
}

fn runner_label_for_session(s: &SessionUsageItem) -> String {
    match s.source {
        Some(SessionSource::External) => s
            .source_label
            .clone()
            .filter(|l| !l.is_empty())
            .unwrap_or_else(|| "External".to_string()),
        Some(SessionSource::Cli) => s
            .source_label
            .clone()
            .filter(|l| !l.is_empty())
            .unwrap_or_else(|| "agy CLI".to_string()),
        Some(SessionSource::Desktop) | None => "Antigravity".to_string(),
    }
}

/// Converts a full `DashboardReport` from `UsageMonitorEngine` into the compact
/// `MonitorSnapshot` consumed by the GPUI frosted panel, floating widget, and taskbar dock.
pub fn to_monitor_snapshot(report: &DashboardReport, revision: u64) -> MonitorSnapshot {
    let quota_buckets: Vec<QuotaBucket> = report
        .official_quota
        .buckets
        .iter()
        .map(|b| QuotaBucket {
            id: b.bucket_id.clone(),
            label: b.display_name_zh.clone(),
            short_label: short_bucket_label(&b.bucket_id, b.window_kind),
            used_fraction: b.used_fraction,
            used_percentage_int: Some(b.used_percentage_int),
            safe_line_fraction: b.safe_line_fraction,
            resets_in_seconds: b
                .remaining_seconds_until_reset
                .map(|s| s.max(0.0).round() as u64)
                .unwrap_or(0),
            reset_label: Some(b.reset_in_zh.clone()),
            is_over_pace_flag: Some(b.is_over_pace),
        })
        .collect();

    let plan_tier = report
        .official_quota
        .plan_tier
        .clone()
        .filter(|s| !s.is_empty())
        .map(|s| s.to_ascii_uppercase())
        .unwrap_or_else(|| {
            if report.official_quota.has_snapshot {
                "OFFICIAL".to_string()
            } else {
                "LOCAL".to_string()
            }
        });

    let quota = QuotaSummary {
        plan_tier,
        email: report.official_quota.email.clone(),
        is_syncing: false,
        is_official_bridge_ready: report.official_quota.has_snapshot,
        is_stale: report.official_quota.is_stale,
        synced_age_label: if report.official_quota.has_snapshot {
            format!("同步于 {}", report.official_quota.synced_age_zh)
        } else {
            "未配置官方 statusLine 桥接".to_string()
        },
        setup_hint_command: report.official_quota.setup_hint_command.clone(),
        buckets: quota_buckets,
    };

    let speed_session = report
        .active_session
        .as_ref()
        .filter(|s| s.output_speed.is_some())
        .or_else(|| report.sessions.iter().find(|s| s.output_speed.is_some()));

    let context_session = report
        .active_session
        .as_ref()
        .filter(|s| s.context_summary.is_some())
        .or(speed_session);

    let (context_used_fraction, context_current_tokens, context_window_tokens) = context_session
        .and_then(|s| s.context_summary.as_ref())
        .map(|ctx| {
            let win = ctx.context_window_tokens.max(1);
            (
                (ctx.current_tokens as f64 / win as f64).clamp(0.0, 1.0),
                ctx.current_tokens,
                ctx.context_window_tokens,
            )
        })
        .unwrap_or((0.0, 0, 1_000_000));

    let speed = if let Some(sp) = speed_session.and_then(|s| s.output_speed.as_ref()) {
        let mut spark: Vec<f64> = sp
            .samples
            .iter()
            .rev()
            .take(18)
            .map(|x| x.tokens_per_sec)
            .collect();
        spark.reverse();
        let cutoff_1h = report.generated_at_ms - 3_600_000;
        let recent_1h_samples: Vec<crate::aggregator::OutputSpeedSample> = sp
            .samples
            .iter()
            .filter(|s| s.timestamp_ms >= cutoff_1h)
            .cloned()
            .collect();
        let recent_1h_reply_count = recent_1h_samples.len();
        let recent_1h_tok_per_sec = if recent_1h_samples.is_empty() {
            sp.session_tok_per_sec
        } else {
            let mut sum_tok = 0.0f64;
            let mut sum_sec = 0.0f64;
            for s in &recent_1h_samples {
                if s.tokens_per_sec > 0.0 && s.output_tokens > 0 {
                    sum_tok += s.output_tokens as f64;
                    sum_sec += s.output_tokens as f64 / s.tokens_per_sec;
                }
            }
            if sum_sec > 0.0 {
                Some(sum_tok / sum_sec)
            } else {
                sp.session_tok_per_sec
            }
        };
        OutputSpeedStats {
            has_data: true,
            tokens_per_sec: sp.display_tok_per_sec.unwrap_or(0.0),
            is_exact_streaming: sp.is_exact,
            mean_ttft_ms: sp.average_ttft_ms.map(|v| v.max(0.0).round() as u32),
            active_model: sp.latest_model_name.clone(),
            is_active: sp.is_recently_active,
            seconds_since_last_reply: sp.last_response_age_seconds.max(0.0).round() as u64,
            context_used_fraction,
            context_current_tokens,
            context_window_tokens,
            sparkline_samples: spark,
            recent_1h_samples,
            recent_1h_tok_per_sec,
            recent_1h_reply_count,
        }
    } else {
        OutputSpeedStats {
            has_data: false,
            tokens_per_sec: 0.0,
            is_exact_streaming: false,
            mean_ttft_ms: None,
            active_model: report
                .active_session
                .as_ref()
                .map(|s| s.display_model.clone())
                .unwrap_or_else(|| "暂无记录".to_string()),
            is_active: false,
            seconds_since_last_reply: 0,
            context_used_fraction,
            context_current_tokens,
            context_window_tokens,
            sparkline_samples: Vec::new(),
            recent_1h_samples: Vec::new(),
            recent_1h_tok_per_sec: None,
            recent_1h_reply_count: 0,
        }
    };

    let daily_points: Vec<DailyUsagePoint> = report
        .daily_trend
        .iter()
        .map(|d| DailyUsagePoint {
            day_label: d.day_key.get(5..).unwrap_or(&d.day_key).to_string(),
            total_tokens: d.total_tokens,
            estimated_cost_usd: d.cost_usd,
        })
        .collect();

    let today_cost_usd = report
        .periods
        .get(&PeriodKey::Today)
        .map_or(0.0, |p| p.estimated_cost_usd);

    let spend_month = map_period_to_spend(PeriodKey::Month, report, today_cost_usd, &daily_points);
    let spend_week = map_period_to_spend(PeriodKey::Week, report, today_cost_usd, &daily_points);
    let spend_day = map_period_to_spend(PeriodKey::Today, report, today_cost_usd, &daily_points);
    let all_time = report
        .periods
        .get(&PeriodKey::All)
        .map(|s| crate::models::AllTimeSummary {
            estimated_cost_usd: s.estimated_cost_usd,
            cache_saved_usd: s.cache_savings_usd,
            total_tokens: s.total_tokens,
            request_count: s.request_count as u64,
            session_count: report.sessions.len() as u64,
            input_tokens: s.uncached_input_tokens,
            output_tokens: s.output_tokens,
            cache_read_tokens: s.cache_read_tokens,
            cache_hit_rate: s.cache_hit_rate,
            since_label: s.period_range_zh.clone(),
        })
        .unwrap_or_default();

    let mut active_agents: Vec<ActiveAgentSummary> = Vec::new();
    for s in &report.sessions {
        let subtree_running = s.is_running
            || s.child_sessions
                .as_ref()
                .is_some_and(|cs| cs.iter().any(|c| c.is_running));
        if subtree_running {
            let tag = s
                .dominant_child_mode
                .and_then(format_mode_tag)
                .or_else(|| format_mode_tag(s.collaboration_mode));
            active_agents.push(ActiveAgentSummary {
                conversation_id: s.conversation_id.clone(),
                title: s.title.clone(),
                runner: runner_label_for_session(s),
                model: s.display_model.clone(),
                memory_mb: None,
                estimated_cost_usd: s.subtree_estimated_cost_usd.unwrap_or(s.estimated_cost_usd),
                turn_count: s.subtree_turn_count.unwrap_or(s.turn_count) as u32,
                is_running: true,
                collaboration_tag: tag,
            });
        }
    }
    if active_agents.is_empty() {
        for s in report.sessions.iter().take(3) {
            let tag = s
                .dominant_child_mode
                .and_then(format_mode_tag)
                .or_else(|| format_mode_tag(s.collaboration_mode));
            active_agents.push(ActiveAgentSummary {
                conversation_id: s.conversation_id.clone(),
                title: s.title.clone(),
                runner: runner_label_for_session(s),
                model: s.display_model.clone(),
                memory_mb: None,
                estimated_cost_usd: s.subtree_estimated_cost_usd.unwrap_or(s.estimated_cost_usd),
                turn_count: s.subtree_turn_count.unwrap_or(s.turn_count) as u32,
                is_running: false,
                collaboration_tag: tag,
            });
        }
    }

    let recent_sessions: Vec<crate::models::SessionOverviewItem> = report
        .sessions
        .iter()
        .take(25)
        .map(|s| {
            let tag = s
                .dominant_child_mode
                .and_then(format_mode_tag)
                .or_else(|| format_mode_tag(s.collaboration_mode));
            let last_ts_str = s
                .subtree_last_updated_at
                .as_deref()
                .unwrap_or(&s.last_updated_at);
            let age_secs = crate::transcript::parse_iso8601_ms(last_ts_str)
                .map(|ms| ((report.generated_at_ms - ms).max(0) as f64) / 1000.0)
                .unwrap_or(0.0);
            let routing_status = s
                .routing_health
                .as_ref()
                .map(|r| r.status)
                .unwrap_or(crate::routing_anomaly::RoutingHealthStatus::Ok);
            let routing_summary = s
                .routing_health
                .as_ref()
                .and_then(|r| r.latest_anomaly.as_ref())
                .map(|e| e.summary_zh.clone());
            let (ctx_frac, ctx_cur, compactions) = s
                .context_summary
                .as_ref()
                .map(|c| {
                    let win = c.context_window_tokens.max(1);
                    (
                        Some((c.current_tokens as f64 / win as f64).clamp(0.0, 1.0)),
                        Some(c.current_tokens),
                        c.compaction_count as u32,
                    )
                })
                .unwrap_or((None, None, 0));

            crate::models::SessionOverviewItem {
                conversation_id: s.conversation_id.clone(),
                title: s.title.clone(),
                runner: runner_label_for_session(s),
                model: s.display_model.clone(),
                estimated_cost_usd: s.subtree_estimated_cost_usd.unwrap_or(s.estimated_cost_usd),
                total_tokens: s.subtree_total_tokens.unwrap_or(s.total_tokens),
                turn_count: s.subtree_turn_count.unwrap_or(s.turn_count) as u32,
                is_running: s.is_running
                    || s.child_sessions
                        .as_ref()
                        .is_some_and(|cs| cs.iter().any(|c| c.is_running)),
                last_active_age: crate::formatting::format_relative_age(age_secs, true),
                collaboration_tag: tag,
                child_count: s.subagent_count as u32,
                routing_status,
                routing_summary,
                context_used_fraction: ctx_frac,
                context_current_tokens: ctx_cur,
                compaction_count: compactions,
            }
        })
        .collect();

    let routing_alerts = RoutingAlertSummary {
        status: report.routing_summary.status,
        hard_count: report.routing_summary.hard_count,
        suspected_count: report.routing_summary.suspected_count,
        unread_hard_count: report.unread_routing_hard_count,
        unread_suspected_count: report.unread_routing_suspected_count,
        affected_session_count: report.routing_summary.affected_session_count,
        latest_session_id: report.routing_summary.latest_session_id.clone(),
        latest_summary: report
            .routing_summary
            .latest_anomaly
            .as_ref()
            .map(|a| a.summary_zh.clone()),
        latest_detail: report
            .routing_summary
            .latest_anomaly
            .as_ref()
            .and_then(|a| a.detail_zh.clone()),
        unread_event_keys: report.unread_routing_event_keys.clone(),
    };

    MonitorSnapshot {
        is_demo_data: false,
        revision,
        quota,
        speed,
        spend_month,
        spend_week,
        spend_day,
        all_time,
        active_agents,
        recent_sessions,
        sessions: report.sessions.clone(),
        active_session_id: report
            .active_session
            .as_ref()
            .map(|s| s.conversation_id.clone()),
        active_session_explicit: report.active_session_explicit,
        generated_at_ms: report.generated_at_ms,
        running_agent_count: report.running_agents.total_count as u32,
        routing_alerts,
        external_source_labels: report.external_source_labels.clone(),
    }
}
