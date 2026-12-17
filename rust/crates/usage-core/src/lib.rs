pub mod aggregator;
pub mod bridge;
pub mod cli_runner;
pub mod engine;
pub mod external_sources;
pub mod formatting;
pub mod fs_safe;
pub mod hub;
pub mod ledger;
pub mod models;
pub mod notifications;
pub mod paths;
pub mod preferences;
pub mod pricing;
pub mod quota;
pub mod routing_anomaly;
pub mod running_agents;
pub mod session_details;
pub mod telemetry;
pub mod topology;
pub mod transcript;
pub mod updater;

pub use aggregator::{
    AggregationInput, AggregationResult, CollaborationModeSummary, DailyTrendPoint,
    ModelBreakdownItem, ModelSourceShare, OutputSpeedSample, PeriodKey, PeriodSummary,
    SessionChildItem, SessionOutputSpeed, SessionUsageItem, aggregate_usage,
    estimate_session_output_speed,
};
pub use bridge::{
    BridgeStatus, CHAIN_FROM_META_FLAG, STATUSLINE_BRIDGE_FLAG, SilentSyncOutcome,
    StatusLineBridgeInstaller, build_bridge_command, classify_auth_probe_failure,
    default_cli_config_dir, persist_captured_snapshot, run_statusline_bridge,
    write_merged_probe_settings,
};
pub use cli_runner::{
    AncestorProcess, LiveProcessInfo, ProcessKind, caller_label_from_ancestors,
    extract_conversation_uuid_from_open_path, is_headless_agy_arguments,
};
pub use engine::{DashboardReport, EngineOptions, UsageMonitorEngine, to_monitor_snapshot};
pub use external_sources::{
    ConversationAttributionEntry, DirectoryInspectionResult, DiscoveredExternalSource,
    ExternalSourceRecord, ExternalSourceStatus, ExternalSourceStore, SourceAttributionStore,
    discover_known_sources, inspect_directory, parse_agy_arguments,
};
pub use formatting::{
    format_compact_tokens, format_countdown_seconds, format_currency_compact, format_currency_usd,
    format_day_key, format_month_day, format_percent, format_period_date_time, format_relative_age,
};
pub use hub::{
    FAMILY_GUARD_FLAG, FAMILY_GUARD_HOOK_KEY, FamilyGuardHookInstaller, FamilyGuardHookStatus,
    HubAuditSummary, HubBucketEntry, HubConnectionConfig, HubConnectionRuntimeState, HubDeployHint,
    HubGroupMeta, HubGroupSnapshot, HubGuardCacheEntry, HubGuardCacheStore, HubGuardPolicy,
    HubInvitePayload, HubMemberProbeResponse, HubMemberSnapshot, HubOfficialQuotaSummary,
    HubPoolMode, HubProbeMember, HubRunMode, HubSettings, HubSettingsStore, HubSyncAck,
    HubSyncRequest, HubTotalsSnapshot, PreInvocationGuardDecision, account_matches_bound_email,
    aggregate_hub_daily_buckets, build_hub_sync_request, evaluate_pre_invocation_guard,
    extract_hook_model_name, parse_invite_code, summarize_official_quota_for_hub,
    validate_hub_server_url,
};
pub use ledger::{CompactEntry, UsageLedger};
pub use models::{
    ActiveAgentSummary, AllTimeSummary, BarColumnItem, BarPreviewValues, DailyUsagePoint,
    ModelSpendItem, MonitorSnapshot, OutputSpeedStats, QuotaBucket, QuotaLevel, QuotaSummary,
    RoutingAlertSummary, SessionOverviewItem, SpendPeriod, SpendSummary, TaskbarMetrics,
};
pub use notifications::{NotificationEvaluator, NotificationEvent, NotificationSeverity};
pub use paths::{
    ExternalSourceOrigin, PathResolverOptions, ResolvedExternalSource, ResolvedPaths,
    SessionSource, TranscriptSourcePaths, resolve_extra_sources, resolve_paths,
};
pub use preferences::{
    AppLanguage, AppPreferences, CurrencyCode, FloatingWidgetMode, PreferencesStore,
    SectionDensity, SnapEdge, ThemePreference,
};
pub use pricing::{
    ModelPrice, cache_savings_usd, cost_usd, display_name, effective_rates, is_gemini4_model,
    is_gemini_quota_family, known_model_enums, normalize_pricing_key, price_for,
};
pub use quota::{
    EvaluatedQuotaContext, OfficialQuotaPayload, QuotaBucketItem, QuotaEvaluator, QuotaWindowKind,
    classify_window, compute_safe_line,
};
pub use routing_anomaly::{
    DashboardRoutingSummary, ModelEffort, ModelIdentity, ReadAlertsStore, RoutingEvent,
    RoutingEventKind, RoutingHealthStatus, RoutingSeverity, SessionRoutingAnalysis,
    SessionRoutingHealth, analyze_session_routing, apply_session_routing_read_keys,
    build_model_baseline_index, compare_model_tier, detect_field_mismatch,
    parse_strict_model_identity, routing_event_key, summarize_dashboard_routing,
};
pub use running_agents::{
    AgentInspectionCache, AgentInspectionOptions, AgentInspectionResult, ConversationMeta,
    ExternalAgentDbSource, RunningAgentsPayload, inspect_running_agents,
};
pub use session_details::{
    CompactionEvent, SessionContextSummary, SessionDetailsBuildResult, SessionPeakRequestSummary,
    SessionRequestItem, build_session_request_items, context_window_for_model,
    detect_context_compactions,
};
pub use telemetry::{
    ConversationDbReadResult, ConversationGenMetadataRow, ConversationTelemetryReader,
    TelemetryMatchConfidence, ThinkingAccountingState, TranscriptRecord, TurnTelemetryEvidence,
    decode_derived_parent_cascade_id, decode_generation_row, enrich_records_with_gen_rows,
    turn_evidence_key,
};
pub use topology::{
    CollaborationMode, ConversationTopologyStore, PersistedTopologyEntry, RawTopologyInput,
    TopologyClassification, classify_conversation_topology, merge_mirror_topology,
    merge_raw_topology_rows, resolve_merged_topology,
};
pub use transcript::{
    TranscriptIndex, TranscriptScanResult, TranscriptSourceConfig, TurnSwitchSignal,
    parse_iso8601_ms, parse_transcript_line,
};
pub use updater::{
    AppUpdateInfo, CURRENT_APP_VERSION, DEFAULT_LATEST_RELEASE_API_URL, DEFAULT_RELEASES_PAGE_URL,
    UpdateCheckResult, UpdateInstallKind, UpdatePhase, UpdateTarget, decode_github_release,
    extract_localized_release_notes, is_newer_version, is_trusted_api_url, is_trusted_redirect_url,
    is_trusted_release_url, is_valid_sha256_hex, normalize_version, parse_sha256, sha256_hex,
    verify_sha256, version_components,
};
