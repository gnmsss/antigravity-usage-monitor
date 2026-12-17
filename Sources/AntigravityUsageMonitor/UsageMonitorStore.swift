import AppKit
import Darwin
import Foundation
import SwiftUI
import UsageCore

struct MenuBarColumnItem: Identifiable, Equatable {
    var id: String { topLabel }
    let topLabel: String
    let value: String
    let valueHex: UInt32
}

enum UpdateInstallPhase: Equatable {
    case idle
    case checking
    case upToDate
    case available(AppUpdateInfo)
    case downloading(version: String, progress: Double)
    case installing(version: String)
    case failed(String)

    var isBusy: Bool {
        switch self {
        case .checking, .downloading, .installing:
            return true
        default:
            return false
        }
    }
}

private struct RefreshPayload: Sendable {
    let refreshGeneration: UInt64
    let agentGeneration: UInt64
    let sourceConfigGeneration: UInt64
    let bridgeStatus: BridgeStatus
    let cliBinaryPath: String?
    let officialReport: OfficialQuotaReport
    let localReport: LocalUsageReport
    let calibrationWeekGeminiCostUSD: Double?
    let weeklyCapacityEstimate: QuotaCapacityEstimate?
    let runningProcesses: [RunningProcessInfo]
    let runningAgents: RunningAgentSummary
    let sessionActivities: [String: SessionActivitySnapshot]
    let agentDBSignature: String
}

private struct AgentPollPayload: Sendable {
    let generation: UInt64
    let sourceConfigGeneration: UInt64
    let dbSignature: String
    let procs: [RunningProcessInfo]?
    let agents: RunningAgentSummary?
    let didDiscoverSources: Bool
}

@MainActor
@Observable
final class UsageMonitorStore {
    private let transcriptIndex: TranscriptIndex
    private let aggregator: UsageAggregator
    private let quotaEvaluator: QuotaEvaluator
    private let quotaEstimator: QuotaEstimator
    private let runningAgentDetector: RunningAgentDetector
    private let topologyStore: ConversationTopologyStore
    private let silentSyncer: SilentCLISyncer
    private let updateChecker: UpdateChecker
    let externalSourceStore: ExternalSourceStore
    let bridgeInstaller: StatusLineBridgeInstaller
    let pluginInstaller: AntigravityPluginInstaller
    let preferences: AppPreferences

    var localReport: LocalUsageReport = LocalUsageReport()
    var officialReport: OfficialQuotaReport = OfficialQuotaReport()
    var weeklyCapacityEstimate: QuotaCapacityEstimate? = nil
    var calibrationWeekGeminiCostUSD: Double? = nil
    var bridgeStatus: BridgeStatus = .notInstalled(existingCommand: nil)
    var pluginStatus: AntigravityPluginStatus
    var isManagingPlugin: Bool = false
    var pluginFeedback: String? = nil
    var pluginFeedbackIsError: Bool = false
    var externalSources: [ExternalSourceEntry] = []
    var isScanningExternalSources: Bool = false
    var externalScanFeedback: String? = nil
    var externalScanFeedbackIsError: Bool = false
    var manualInspectionResult: DirectoryInspectionResult? = nil
    var manualPickedPath: String? = nil
    var isInspectingManualDirectory: Bool = false
    var runningProcesses: [RunningProcessInfo] = []
    var runningAgents: RunningAgentSummary = .empty
    var sessionActivities: [String: SessionActivitySnapshot] = [:]
    var terminatingProcessIds: Set<Int32> = []
    var bridgeFeedback: String?
    var isRefreshing: Bool = false
    var isSyncingOfficial: Bool = false
    var officialAuthRequired: Bool = false
    var cliBinaryPath: String? = nil

    let currentAppVersion: String = {
        let raw = Bundle.main.infoDictionary?["CFBundleShortVersionString"] as? String ?? "0.1.0"
        return AppVersionComparator.normalize(raw)
    }()
    var availableUpdate: AppUpdateInfo? = nil
    var updatePhase: UpdateInstallPhase = .idle
    var isCheckingUpdates: Bool = false
    var updateStatusText: String? = nil
    var updateNotesVisible: Bool = false

    var visibleAvailableUpdate: AppUpdateInfo? {
        guard let info = availableUpdate else { return nil }
        if preferences.dismissedUpdateVersion == info.version {
            return nil
        }
        return info
    }

    var isUpdateDismissed: Bool {
        guard let info = availableUpdate else { return false }
        return preferences.dismissedUpdateVersion == info.version
    }

    var showsSettingsUpdateBadge: Bool {
        switch updatePhase {
        case .downloading, .installing:
            return true
        case .available:
            return visibleAvailableUpdate != nil
        default:
            return visibleAvailableUpdate != nil
        }
    }

    var updateDownloadFraction: Double? {
        if case .downloading(_, let progress) = updatePhase {
            return progress
        }
        return nil
    }

    var canInstallUpdateInPlace: Bool {
        guard let info = availableUpdate, info.zipURL != nil else { return false }
        return !updatePhase.isBusy
    }

    @ObservationIgnored var onMenuBarUpdate: (() -> Void)?
    @ObservationIgnored var onSyncStateChanged: ((Bool) -> Void)?

    @ObservationIgnored private var timer: Timer?
    @ObservationIgnored private var agentPollTimer: Timer?
    @ObservationIgnored private var agentPollTask: Task<Void, Never>?
    @ObservationIgnored private var isAgentPollInFlight: Bool = false
    @ObservationIgnored private var lastAgentDBSignature: String = ""
    @ObservationIgnored private var agentPollTick: Int = 0
    @ObservationIgnored private var loginTerminalWatchTask: Task<Void, Never>?
    @ObservationIgnored private var uninstallBridgeTask: Task<Void, Never>?
    @ObservationIgnored private var pluginActionTask: Task<Void, Never>?
    @ObservationIgnored private var pluginStatusTask: Task<Void, Never>?
    @ObservationIgnored private var directoryWatcher: (any DispatchSourceFileSystemObject)?
    @ObservationIgnored private var lastObservedSnapshotSignature: String? = nil
    @ObservationIgnored private var watcherProbeTask: Task<Void, Never>?
    @ObservationIgnored private var watcherDebounceTask: Task<Void, Never>?
    @ObservationIgnored private var refreshTask: Task<Void, Never>?
    @ObservationIgnored private var isRefreshInFlight: Bool = false
    @ObservationIgnored private var hasPendingRefresh: Bool = false
    @ObservationIgnored private var refreshGeneration: UInt64 = 0
    @ObservationIgnored private var appliedRefreshGeneration: UInt64 = 0
    @ObservationIgnored private var agentStateGeneration: UInt64 = 0
    @ObservationIgnored private var appliedAgentStateGeneration: UInt64 = 0
    @ObservationIgnored private var sourceConfigGeneration: UInt64 = 1
    @ObservationIgnored private var lastProcessDiscoveryAt: Date = .distantPast
    @ObservationIgnored private var externalScanTask: Task<Void, Never>?
    @ObservationIgnored private var manualInspectTask: Task<Void, Never>?
    @ObservationIgnored private var retrySyncTask: Task<Void, Never>?
    @ObservationIgnored private var startupSyncTask: Task<Void, Never>?
    @ObservationIgnored private var startupUpdateCheckTask: Task<Void, Never>?
    @ObservationIgnored private var wakeGraceUntil: Date = .distantPast
    @ObservationIgnored private var consecutiveAuthRequiredCount: Int = 0
    @ObservationIgnored private var transientRetryAttempt: Int = 0
    @ObservationIgnored private var wakeObserver: (any NSObjectProtocol)?
    @ObservationIgnored private var lastAutoSyncAttempt: Date = .distantPast
    @ObservationIgnored private var elapsedResetSyncEpoch: TimeInterval? = nil
    @ObservationIgnored private var elapsedResetSyncAttempts: Int = 0
    @ObservationIgnored private var elapsedResetFastSyncSuspended: Bool = false
    @ObservationIgnored private var lastUpdateCheckAt: Date = .distantPast
    @ObservationIgnored private var lastSyncedTotalTokens: Int? = nil
    @ObservationIgnored private var hasLoadedInitialReport: Bool = false

    init(
        preferences: AppPreferences,
        brainDirectory: URL? = nil,
        cliConfigDirectory: URL = StatusLineBridgeInstaller.defaultCLIConfigDirectory,
        pluginInstaller: AntigravityPluginInstaller = AntigravityPluginInstaller(),
        externalSourcesURL: URL? = nil,
        topologyStoreURL: URL? = nil,
        runningAgentDetector: RunningAgentDetector? = nil
    ) {
        self.preferences = preferences
        let resolvedSourcesURL: URL
        if let externalSourcesURL {
            resolvedSourcesURL = externalSourcesURL
        } else if let brainDirectory {
            resolvedSourcesURL = brainDirectory.appendingPathComponent(".usage-monitor-sources-v1.json")
        } else {
            resolvedSourcesURL = ExternalSourceStore.defaultSourcesURL
        }
        let resolvedTopologyURL: URL
        if let topologyStoreURL {
            resolvedTopologyURL = topologyStoreURL
        } else if let brainDirectory {
            resolvedTopologyURL = brainDirectory.appendingPathComponent(".usage-monitor-topology-v1.json")
        } else {
            resolvedTopologyURL = ConversationTopologyStore.defaultTopologyURL
        }
        let sourceStore = ExternalSourceStore(fileURL: resolvedSourcesURL)
        self.externalSourceStore = sourceStore
        let initialSnapshot = sourceStore.snapshot()
        self.externalSources = initialSnapshot.sources
        // Store durable ledger, topology & quota calibration under ~/Library/Application Support/AntigravityUsageMonitor/
        // so writes never wake the cliConfigDirectory snapshot watcher; custom brainDirectory isolates all stores & DBs.
        let resolvedCalibrationURL: URL
        if let brainDirectory {
            let isolatedLedgerURL = brainDirectory.appendingPathComponent(".usage-monitor-ledger-v1.json")
            resolvedCalibrationURL = brainDirectory.appendingPathComponent(".usage-monitor-quota-calibration-v1.json")
            self.transcriptIndex = TranscriptIndex(
                brainDirectory: brainDirectory,
                ledgerURL: isolatedLedgerURL
            )
            self.runningAgentDetector = runningAgentDetector ?? RunningAgentDetector(
                desktopDatabaseURLs: [brainDirectory.appendingPathComponent(".isolated-desktop-summaries.db")],
                cliDatabaseURL: brainDirectory.appendingPathComponent(".isolated-cli-summaries.db")
            )
        } else {
            resolvedCalibrationURL = QuotaEstimator.defaultCalibrationURL
            let enabledExternal = initialSnapshot.sources
                .filter { $0.status == .enabled }
                .map { $0.toTranscriptSource() }
            self.transcriptIndex = TranscriptIndex(
                sources: TranscriptIndex.defaultSources + enabledExternal,
                ledgerURL: UsageLedger.defaultLedgerURL
            )
            self.runningAgentDetector = runningAgentDetector ?? RunningAgentDetector()
        }
        self.sourceConfigGeneration = self.transcriptIndex.sourceGeneration
        self.aggregator = UsageAggregator()
        self.quotaEvaluator = QuotaEvaluator()
        self.quotaEstimator = QuotaEstimator(fileURL: resolvedCalibrationURL)
        self.topologyStore = ConversationTopologyStore(fileURL: resolvedTopologyURL)
        self.bridgeInstaller = StatusLineBridgeInstaller(cliConfigDirectory: cliConfigDirectory)
        self.pluginInstaller = pluginInstaller
        self.pluginStatus = AntigravityPluginStatus(
            isInstalled: false,
            installedVersion: nil,
            bundledVersion: nil,
            isBundledAvailable: false,
            needsUpdate: false,
            nodeAvailable: true,
            installPath: pluginInstaller.installDirectory.path
        )
        self.silentSyncer = SilentCLISyncer(snapshotURL: bridgeInstaller.snapshotURL, evaluator: quotaEvaluator)
        self.updateChecker = UpdateChecker()

        ExchangeRates.shared.refreshIfStale()
        refreshNow()
        refreshPluginStatus(autoSyncIfInstalled: true)
        startTimer()
        startAgentPollTimer()
        startSnapshotWatcher()
        startWakeObserver()

        if brainDirectory == nil {
            scanExternalSourcesSilentlyOnStartup()
        }

        startupSyncTask = Task { [weak self] in
            await self?.syncOfficialInBackground(force: true)
        }
        startupUpdateCheckTask = Task { [weak self] in
            try? await Task.sleep(for: .seconds(2))
            guard !Task.isCancelled else { return }
            await self?.checkForUpdatesIfNeeded()
        }
    }

    func checkForUpdatesIfNeeded() async {
        guard preferences.autoCheckUpdates else { return }
        guard Date().timeIntervalSince(lastUpdateCheckAt) >= 4 * 3600 else { return }
        await checkForUpdates(manual: false)
    }

    func toggleUpdateNotes() {
        updateNotesVisible.toggle()
        if updateNotesVisible && availableUpdate == nil && !updatePhase.isBusy {
            Task { [weak self] in
                await self?.checkForUpdates(manual: true)
            }
        }
    }

    func showUpdateNotes() {
        updateNotesVisible = true
    }

    func checkForUpdates(manual: Bool) async {
        guard !updatePhase.isBusy else { return }
        isCheckingUpdates = true
        if manual || updatePhase == .idle {
            updatePhase = .checking
        }
        lastUpdateCheckAt = Date()
        let zh = preferences.language.isChinese
        if manual {
            updateStatusText = zh ? "正在检查更新…" : "Checking for updates…"
        }

        let result = await updateChecker.checkLatestRelease(currentVersion: currentAppVersion)
        isCheckingUpdates = false

        switch result {
        case .updateAvailable(let info):
            availableUpdate = info
            updatePhase = .available(info)
            if manual {
                preferences.dismissedUpdateVersion = ""
            }
            updateStatusText = isUpdateDismissed
                ? (zh ? "已忽略 v\(info.version)，仍可随时更新" : "Skipped v\(info.version). Still available.")
                : (zh ? "发现新版本 v\(info.version)" : "Version v\(info.version) is available")
            if !isUpdateDismissed {
                NotificationManager.shared.postUpdateAvailableIfNew(version: info.version, zh: zh)
            }
        case .upToDate(let current):
            availableUpdate = nil
            updatePhase = .upToDate
            if manual {
                updateStatusText = zh ? "已是最新版本 (v\(current))" : "Up to date (v\(current))"
            }
        case .failed(let reason):
            if manual {
                updatePhase = .failed(reason)
                updateStatusText = zh ? "检查失败：\(reason)" : "Check failed: \(reason)"
            } else if availableUpdate == nil {
                updatePhase = .idle
            }
        }
    }

    func installAvailableUpdate() async {
        guard let info = availableUpdate, let zipURL = info.zipURL else {
            openUpdateReleasePage()
            return
        }
        guard !updatePhase.isBusy else { return }

        let zh = preferences.language.isChinese
        let targetAppURL = Bundle.main.bundleURL
        guard targetAppURL.pathExtension == "app" else {
            let msg = zh ? "当前为开发运行态，请前往 GitHub 下载或在终端升级" : "Running outside .app bundle. Download from GitHub or use Homebrew."
            updatePhase = .failed(msg)
            updateStatusText = msg
            return
        }

        // Fail-closed: refuse to install if release metadata lacks checksums.
        guard let checksumsURL = info.checksumsURL, let zipName = info.zipFileName else {
            let msg = UpdateInstallError.missingChecksums.localizedMessage(zh: zh)
            updatePhase = .failed(msg)
            updateStatusText = msg
            return
        }

        updatePhase = .downloading(version: info.version, progress: 0)
        updateStatusText = zh ? "正在下载 v\(info.version)…" : "Downloading v\(info.version)…"

        do {
            let zipData = try await updateChecker.downloadData(from: zipURL) { [weak self] fraction in
                guard let self else { return }
                let clamped = fraction.isFinite ? max(0.0, min(1.0, fraction)) : 0.0
                self.updatePhase = .downloading(version: info.version, progress: clamped)
                let pct = Int((clamped * 100.0).rounded())
                self.updateStatusText = zh ? "正在下载 v\(info.version) (\(pct)%)" : "Downloading v\(info.version) (\(pct)%)"
            }

            let expectedHash = try await updateChecker.fetchExpectedSHA256(
                from: checksumsURL,
                matchingFileName: zipName
            )
            guard UpdateChecker.verifySHA256(data: zipData, expectedHex: expectedHash) else {
                throw UpdateInstallError.checksumMismatch
            }

            updatePhase = .installing(version: info.version)
            updateStatusText = zh ? "正在校验并安装 v\(info.version)，即将重启…" : "Verifying and installing v\(info.version), restarting…"

            let expectedBundleID = Bundle.main.bundleIdentifier
            let currentPID = ProcessInfo.processInfo.processIdentifier
            let extractedAppURL = try await Task.detached(priority: .userInitiated) {
                try UpdateInstaller.unpackAndVerifyUpdateZip(
                    zipData,
                    expectedBundleIdentifier: expectedBundleID
                )
            }.value

            try await Task.detached(priority: .userInitiated) {
                try UpdateInstaller.launchRelaunchScript(
                    replacing: targetAppURL,
                    with: extractedAppURL,
                    currentPID: currentPID
                )
            }.value

            NSApp.terminate(nil)
        } catch let installError as UpdateInstallError {
            let msg = installError.localizedMessage(zh: zh)
            updatePhase = .failed(msg)
            updateStatusText = msg
        } catch {
            let msg = zh ? "更新失败：\(error.localizedDescription)" : "Update failed: \(error.localizedDescription)"
            updatePhase = .failed(msg)
            updateStatusText = msg
        }
    }

    func openUpdateReleasePage() {
        let url = availableUpdate?.releaseURL
            ?? URL(string: "https://github.com/gnmsss/antigravity-usage-monitor/releases/latest")!
        NSWorkspace.shared.open(url)
    }

    func dismissAvailableUpdate() {
        if let version = availableUpdate?.version {
            preferences.dismissedUpdateVersion = version
            let zh = preferences.language.isChinese
            updateStatusText = zh ? "已忽略 v\(version)，仍可随时更新" : "Skipped v\(version). Still available."
        }
    }

    /// Coalescing non-blocking refresh: never cancels an in-flight full scan or piles up detached tasks;
    /// captures DB/log signatures BEFORE scanning and guards state updates with monotonic generations.
    func refreshNow() {
        if isRefreshInFlight {
            hasPendingRefresh = true
            return
        }
        isRefreshInFlight = true
        hasPendingRefresh = false
        isRefreshing = true

        refreshGeneration &+= 1
        agentStateGeneration &+= 1
        let targetRefreshGen = refreshGeneration
        let targetAgentGen = agentStateGeneration
        let targetSourceGen = sourceConfigGeneration

        let index = transcriptIndex
        let agg = aggregator
        let evaluator = quotaEvaluator
        let estimator = quotaEstimator
        let agentDetector = runningAgentDetector
        let topoStore = topologyStore
        let installer = bridgeInstaller
        let sourceStore = externalSourceStore
        let billingDay = preferences.billingDay > 0 ? preferences.billingDay : nil
        let savedPriorCost = preferences.savedFullWeekCostUSD > 0 ? preferences.savedFullWeekCostUSD : nil
        let savedPriorTokens = preferences.savedFullWeekTokens > 0 ? preferences.savedFullWeekTokens : nil
        let selfPid = Int32(ProcessInfo.processInfo.processIdentifier)

        refreshTask = Task { [weak self] in
            let payload: RefreshPayload? = await Task.detached(priority: .utility) {
                let now = Date()
                let enabledExternal = sourceStore.enabledSources(now: now)
                let externalDBURLs = enabledExternal.map(\.summaryDatabaseURL)

                // Capture DB signature BEFORE scanning so writes arriving mid-scan are detected next tick.
                let preAgentDBSig = ProcessMonitor.agentDatabaseSignature(
                    detector: agentDetector,
                    additionalDatabaseURLs: externalDBURLs
                )

                let status = installer.status()
                let cliPath = SilentCLISyncer.locateAgyBinary()?.path
                let snapshot = evaluator.loadSnapshot(from: installer.snapshotURL)
                let official = evaluator.evaluate(snapshot: snapshot, now: now)
                guard let scan = index.refreshDetailed(expectedSourceGeneration: targetSourceGen, now: now) else {
                    return nil
                }
                let evidenceSnap = index.telemetryEvidenceSnapshot()
                let switchSignalsByConv = index.turnSwitchSignalsSnapshot()
                let topology = agentDetector.loadAndPersistTopology(
                    brainDirectories: index.brainDirectories,
                    additionalDatabaseURLs: externalDBURLs,
                    store: topoStore,
                    derivedParentByConversationId: index.derivedParentSnapshot(),
                    now: now
                )
                let procs = ProcessMonitor.detectRunningProcesses(excluding: selfPid)
                let desktopAlive = procs.contains { $0.name == "Antigravity" }
                let cliAlive = procs.contains { $0.name == "agy CLI" && $0.isolatedDataRoot == nil }
                let cliRunners = Self.cliRunnerDescriptors(from: procs)
                let externalSpecs: [ExternalAgentDatabaseSpec] = enabledExternal.map { entry in
                    let alive = procs.contains { $0.kind == "CLI" && $0.isolatedDataRoot == entry.rootPath }
                    return ExternalAgentDatabaseSpec(
                        sourceId: entry.id,
                        label: entry.label,
                        databaseURL: entry.summaryDatabaseURL,
                        processAlive: alive
                    )
                }
                let agents = agentDetector.detect(
                    desktopProcessAlive: desktopAlive,
                    cliProcessAlive: cliAlive,
                    externalSources: externalSpecs,
                    cliRunners: cliRunners,
                    now: now
                )
                var conversationTitles = agentDetector.loadKnownTitles(additionalDatabaseURLs: externalDBURLs)
                for agent in agents.allAgents where !agent.title.isEmpty {
                    if conversationTitles[agent.id] == nil {
                        conversationTitles[agent.id] = agent.title
                    }
                }
                let local = agg.aggregate(
                    records: scan.records,
                    conversationCount: scan.conversationCount,
                    now: now,
                    officialFiveHourResetTime: official.primaryFiveHour?.resetTime,
                    officialWeeklyResetTime: official.primaryWeekly?.resetTime,
                    billingDay: billingDay,
                    topology: topology,
                    evidenceByConversationId: evidenceSnap.byConversationId,
                    switchSignalsByConversationId: switchSignalsByConv,
                    evidenceRevision: evidenceSnap.revision,
                    conversationTitles: conversationTitles
                )
                let toolActivity = index.toolActivitySnapshot(now: now)
                let activities = agg.buildSessionActivities(
                    records: scan.records,
                    topology: topology,
                    toolActivityByConversation: toolActivity,
                    now: now,
                    sessionRoutingHealth: local.sessionRoutingHealth
                )
                let calibrationWeekGeminiCostUSD: Double = {
                    if scan.calibrationEligibleRecords.count == scan.records.count {
                        return local.week.geminiCostUSD
                    }
                    return agg.aggregate(
                        records: scan.calibrationEligibleRecords,
                        conversationCount: scan.conversationCount,
                        now: now,
                        officialFiveHourResetTime: official.primaryFiveHour?.resetTime,
                        officialWeeklyResetTime: official.primaryWeekly?.resetTime,
                        billingDay: billingDay,
                        includeRoutingAnalysis: false
                    ).week.geminiCostUSD
                }()
                let weeklyEstimate: QuotaCapacityEstimate? = {
                    guard let weekly = official.primaryWeekly, !weekly.isResetElapsed else {
                        return nil
                    }
                    // Align local spend strictly to official snapshot timestamp, quota model family,
                    // and calibration-eligible sources (excluding cross-account external sources).
                    let cutoff = official.snapshotCapturedAt ?? now
                    let weekStart = local.weekPeriod?.start ?? now.addingTimeInterval(-7 * 24 * 3600)
                    let isGeminiBucket = weekly.bucketId.lowercased().hasPrefix("gemini")
                    let alignedRecords = scan.calibrationEligibleRecords.filter { rec in
                        guard rec.timestamp >= weekStart && rec.timestamp <= cutoff else { return false }
                        if isGeminiBucket {
                            return PricingCatalog.isGeminiQuotaFamily(rec.model)
                        }
                        return true
                    }
                    let alignedSummary = agg.aggregate(
                        records: alignedRecords,
                        conversationCount: scan.conversationCount,
                        now: cutoff,
                        officialWeeklyResetTime: weekly.resetTime,
                        billingDay: billingDay,
                        includeRoutingAnalysis: false
                    ).week
                    return estimator.observeAndEstimateWeekly(
                        accountKey: official.email ?? "default",
                        resetTime: weekly.resetTime,
                        usedFraction: weekly.usedFraction,
                        spentCostUSD: alignedSummary.estimatedCostUSD,
                        spentTokens: alignedSummary.totalTokens,
                        requestCount: alignedSummary.requestCount,
                        recordObservation: !official.isStale && official.snapshotCapturedAt != nil,
                        fallbackPriorCostUSD: savedPriorCost,
                        fallbackPriorTokens: savedPriorTokens,
                        capturedAt: official.snapshotCapturedAt,
                        planTier: official.planTier
                    )
                }()
                return RefreshPayload(
                    refreshGeneration: targetRefreshGen,
                    agentGeneration: targetAgentGen,
                    sourceConfigGeneration: scan.sourceGeneration,
                    bridgeStatus: status,
                    cliBinaryPath: cliPath,
                    officialReport: official,
                    localReport: local,
                    calibrationWeekGeminiCostUSD: calibrationWeekGeminiCostUSD,
                    weeklyCapacityEstimate: weeklyEstimate,
                    runningProcesses: procs,
                    runningAgents: agents,
                    sessionActivities: activities,
                    agentDBSignature: preAgentDBSig
                )
            }.value

            guard let self else { return }
            self.isRefreshInFlight = false
            guard !Task.isCancelled else {
                self.isRefreshing = false
                return
            }
            guard let payload, payload.sourceConfigGeneration == self.sourceConfigGeneration else {
                // Sources changed while refresh was in flight: immediately rerun with latest sources.
                self.refreshNow()
                return
            }

            let now = Date()
            let previousPlanTier = self.officialReport.planTier?.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
            if payload.refreshGeneration >= self.appliedRefreshGeneration {
                self.appliedRefreshGeneration = payload.refreshGeneration
                self.bridgeStatus = payload.bridgeStatus
                self.cliBinaryPath = payload.cliBinaryPath

                let applyCoreReports = {
                    self.officialReport = payload.officialReport
                    self.localReport = payload.localReport
                    self.calibrationWeekGeminiCostUSD = payload.calibrationWeekGeminiCostUSD
                    self.weeklyCapacityEstimate = payload.weeklyCapacityEstimate
                    self.sessionActivities = payload.sessionActivities
                }

                if self.hasLoadedInitialReport && !NSWorkspace.shared.accessibilityDisplayShouldReduceMotion {
                    withAnimation(.smooth(duration: 0.5)) {
                        applyCoreReports()
                    }
                } else {
                    applyCoreReports()
                    self.hasLoadedInitialReport = true
                }
            }

            if payload.agentGeneration >= self.appliedAgentStateGeneration {
                self.appliedAgentStateGeneration = payload.agentGeneration
                self.runningProcesses = payload.runningProcesses
                self.runningAgents = payload.runningAgents
                self.lastAgentDBSignature = payload.agentDBSignature
            }

            ExchangeRates.shared.refreshIfStale()

            if payload.officialReport.hasSnapshot,
               (payload.officialReport.primaryFiveHour != nil || payload.officialReport.primaryWeekly != nil),
               let age = payload.officialReport.staleAgeSeconds, age < 120 {
                if self.officialAuthRequired {
                    self.officialAuthRequired = false
                    self.bridgeFeedback = nil
                }
            }

            let nextPlanTier = payload.officialReport.planTier?.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
            if let previousPlanTier, !previousPlanTier.isEmpty,
               let nextPlanTier, !nextPlanTier.isEmpty,
               previousPlanTier != nextPlanTier {
                self.preferences.savedFullWeekCostUSD = 0
                self.preferences.savedFullWeekTokens = 0
            }

            if let est = payload.weeklyCapacityEstimate,
               est.fullCostUSD > 0,
               est.fullCostUSD.isFinite {
                self.preferences.savedFullWeekCostUSD = est.fullCostUSD
                self.preferences.savedFullWeekTokens = est.fullTokens
            }

            let currentTokens = payload.localReport.week.totalTokens
            let tokensIncreasedSinceSync: Bool
            if let syncedTokens = self.lastSyncedTotalTokens {
                if currentTokens < syncedTokens {
                    // Weekly cycle rolled over: re-baseline token watermark.
                    self.lastSyncedTotalTokens = currentTokens
                    tokensIncreasedSinceSync = currentTokens > 0
                } else {
                    tokensIncreasedSinceSync = currentTokens > syncedTokens
                }
            } else {
                self.lastSyncedTotalTokens = currentTokens
                tokensIncreasedSinceSync = false
            }

            self.onMenuBarUpdate?()
            NotificationManager.shared.evaluateAlerts(
                official: payload.officialReport,
                local: payload.localReport,
                preferences: self.preferences
            )

            let age = payload.officialReport.staleAgeSeconds ?? .infinity
            let sinceLastAttempt = now.timeIntervalSince(self.lastAutoSyncAttempt)
            let weeklyResetElapsed = payload.officialReport.primaryWeekly?.isResetElapsed == true
            let weeklyResetEpoch = payload.officialReport.primaryWeekly?.resetTime?.timeIntervalSince1970
            if !weeklyResetElapsed {
                self.elapsedResetSyncEpoch = nil
                self.elapsedResetSyncAttempts = 0
                self.elapsedResetFastSyncSuspended = false
            } else if let epoch = weeklyResetEpoch, self.elapsedResetSyncEpoch != epoch {
                self.elapsedResetSyncEpoch = epoch
                self.elapsedResetSyncAttempts = 0
                self.elapsedResetFastSyncSuspended = false
            }

            let elapsedBackoffSchedule: [TimeInterval] = [30, 60, 120, 300]
            let elapsedInterval = elapsedBackoffSchedule[min(self.elapsedResetSyncAttempts, elapsedBackoffSchedule.count - 1)]

            if !self.isSyncingOfficial && now >= self.wakeGraceUntil {
                if weeklyResetElapsed
                    && !self.officialAuthRequired
                    && !self.elapsedResetFastSyncSuspended
                    && sinceLastAttempt >= elapsedInterval {
                    self.elapsedResetSyncAttempts += 1
                    Task { [weak self] in
                        await self?.syncOfficialInBackground(force: true)
                    }
                } else if sinceLastAttempt >= 60 {
                    let needsPeriodicSync = !payload.officialReport.hasSnapshot
                        || age >= 180
                        || (tokensIncreasedSinceSync && age >= 60)
                    let needsAuthSelfHeal = self.officialAuthRequired
                        && (payload.officialReport.email?.isEmpty == false)
                        && sinceLastAttempt >= 120
                    if needsPeriodicSync || needsAuthSelfHeal {
                        Task { [weak self] in
                            await self?.syncOfficialInBackground(force: false)
                        }
                    }
                }
            }

            if self.hasPendingRefresh {
                self.hasPendingRefresh = false
                self.refreshNow()
            } else {
                self.isRefreshing = false
            }
        }
    }

    func restartTimer() {
        timer?.invalidate()
        timer = nil
        startTimer()
    }

    /// Cancels all watchers, timers, and background tasks and flushes throttled local ledgers (called on quit / SIGTERM).
    func flushPendingState() {
        timer?.invalidate()
        timer = nil
        agentPollTimer?.invalidate()
        agentPollTimer = nil
        directoryWatcher?.cancel()
        directoryWatcher = nil
        watcherProbeTask?.cancel()
        watcherProbeTask = nil
        watcherDebounceTask?.cancel()
        watcherDebounceTask = nil
        refreshTask?.cancel()
        refreshTask = nil
        hasPendingRefresh = false
        isRefreshInFlight = false
        agentPollTask?.cancel()
        agentPollTask = nil
        isAgentPollInFlight = false
        retrySyncTask?.cancel()
        retrySyncTask = nil
        startupSyncTask?.cancel()
        startupSyncTask = nil
        startupUpdateCheckTask?.cancel()
        startupUpdateCheckTask = nil
        loginTerminalWatchTask?.cancel()
        loginTerminalWatchTask = nil
        uninstallBridgeTask?.cancel()
        uninstallBridgeTask = nil
        pluginActionTask?.cancel()
        pluginActionTask = nil
        pluginStatusTask?.cancel()
        pluginStatusTask = nil
        externalScanTask?.cancel()
        externalScanTask = nil
        manualInspectTask?.cancel()
        manualInspectTask = nil
        if let wakeObserver {
            NSWorkspace.shared.notificationCenter.removeObserver(wakeObserver)
            self.wakeObserver = nil
        }
        transcriptIndex.flushLedger()
        topologyStore.closeAndFlush()
    }

    func syncOfficialOnPanelOpen() async {
        let age = officialReport.staleAgeSeconds ?? .infinity
        let sinceLastAttempt = Date().timeIntervalSince(lastAutoSyncAttempt)
        if (!officialReport.hasSnapshot || age >= 60) && sinceLastAttempt >= 15 {
            await syncOfficialInBackground(force: true)
        } else {
            await syncOfficialInBackground(force: false)
        }
    }

    func syncOfficialInBackground(force: Bool, userInitiated: Bool = false) async {
        guard !isSyncingOfficial else { return }
        if !force, Date().timeIntervalSince(lastAutoSyncAttempt) < 60 {
            return
        }
        retrySyncTask?.cancel()
        retrySyncTask = nil
        isSyncingOfficial = true
        onSyncStateChanged?(true)
        lastAutoSyncAttempt = Date()

        let result = await silentSyncer.sync(timeoutSeconds: 22.0)
        isSyncingOfficial = false
        onSyncStateChanged?(false)

        switch result {
        case .synced:
            consecutiveAuthRequiredCount = 0
            transientRetryAttempt = 0
            officialAuthRequired = false
            elapsedResetFastSyncSuspended = false
            bridgeFeedback = nil
            lastSyncedTotalTokens = localReport.week.totalTokens
            refreshNow()
        case .authRequired:
            let hasKnownAccount = officialReport.hasSnapshot && (officialReport.email?.isEmpty == false)
            if hasKnownAccount && consecutiveAuthRequiredCount == 0 && !userInitiated {
                // Guard against single-shot proxy/wake glitches on a previously signed-in account:
                // confirm once silently in 15s before surfacing the sign-in warning banner.
                consecutiveAuthRequiredCount = 1
                scheduleSilentRetry(afterSeconds: 15, force: true)
            } else {
                consecutiveAuthRequiredCount += 1
                officialAuthRequired = true
                bridgeFeedback = preferences.language.isChinese
                    ? "agy CLI 需要重新登录，点击下方按钮在终端完成登录后即可关闭终端。"
                    : "agy CLI requires sign-in. Complete login in Terminal once, then you can close Terminal."
            }
        case .cliNotFound:
            elapsedResetFastSyncSuspended = true
            bridgeFeedback = preferences.language.isChinese
                ? "未找到 agy CLI，请先安装 Antigravity CLI。"
                : "agy CLI not found. Please install Antigravity CLI first."
        case .failed(let msg):
            elapsedResetFastSyncSuspended = true
            if userInitiated {
                bridgeFeedback = msg
            }
            // Automatically self-heal transient network/proxy hiccups with bounded backoff (30s -> 60s -> 120s).
            let backoffSeconds = [30, 60, 120]
            if transientRetryAttempt < backoffSeconds.count {
                let delay = backoffSeconds[transientRetryAttempt]
                transientRetryAttempt += 1
                scheduleSilentRetry(afterSeconds: delay, force: true)
            }
        }
    }

    private func scheduleSilentRetry(afterSeconds seconds: Int, force: Bool) {
        retrySyncTask?.cancel()
        retrySyncTask = Task { [weak self] in
            try? await Task.sleep(for: .seconds(seconds))
            guard !Task.isCancelled, let self else { return }
            await self.syncOfficialInBackground(force: force, userInitiated: false)
        }
    }

    private func startWakeObserver() {
        wakeObserver = NSWorkspace.shared.notificationCenter.addObserver(
            forName: NSWorkspace.didWakeNotification,
            object: nil,
            queue: .main
        ) { [weak self] _ in
            Task { @MainActor [weak self] in
                guard let self else { return }
                // Wait 5 seconds after system wake for Wi-Fi / proxy to reconnect before syncing.
                self.wakeGraceUntil = Date().addingTimeInterval(5.0)
                self.transientRetryAttempt = 0
                self.scheduleSilentRetry(afterSeconds: 5, force: true)
            }
        }
    }

    func openTerminalToConnectCLI() {
        let isChinese = preferences.language.isChinese
        let snapshotPath = bridgeInstaller.snapshotURL.path
        let doneFileURL = FileManager.default.temporaryDirectory
            .appendingPathComponent("agy-login-done-\(UUID().uuidString)")

        func shQuote(_ value: String) -> String {
            "'" + value.replacingOccurrences(of: "'", with: "'\"'\"'") + "'"
        }

        let usingSupervisor: Bool
        let terminalCommand: String
        if let appExec = SilentCLISyncer.resolveAppExecutableURL() {
            usingSupervisor = true
            let langFlag = isChinese ? "zh" : "en"
            terminalCommand = "clear; exec \(shQuote(appExec.path)) \(CLILoginSupervisor.flag) --snapshot \(shQuote(snapshotPath)) --lang \(langFlag) --done-file \(shQuote(doneFileURL.path))"
        } else {
            usingSupervisor = false
            terminalCommand = "export PATH=\"$HOME/.local/bin:/opt/homebrew/bin:/usr/local/bin:$PATH\"; clear; agy"
        }

        // Pass command via `on run argv` so quotes, backslashes, or newlines can never inject AppleScript.
        let openAppleScript = """
        on run argv
            set targetCmd to item 1 of argv
            tell application "Terminal"
                activate
                do script targetCmd
                return id of front window
            end tell
        end run
        """

        bridgeFeedback = isChinese
            ? "正在打开终端启动 agy 登录监督器…"
            : "Opening Terminal with agy sign-in supervisor…"

        loginTerminalWatchTask?.cancel()
        loginTerminalWatchTask = Task { [weak self] in
            let launchResult: (windowId: Int?, errorMessage: String?) = await Task.detached(priority: .userInitiated) {
                try? FileManager.default.removeItem(at: doneFileURL)
                let process = Process()
                process.executableURL = URL(fileURLWithPath: "/usr/bin/osascript")
                process.arguments = ["-e", openAppleScript, "--", terminalCommand]
                let outPipe = Pipe()
                let errPipe = Pipe()
                process.standardOutput = outPipe
                process.standardError = errPipe

                do {
                    try process.run()
                    let outData = outPipe.fileHandleForReading.readDataToEndOfFile()
                    let errData = errPipe.fileHandleForReading.readDataToEndOfFile()
                    process.waitUntilExit()
                    if process.terminationStatus != 0 {
                        let stderrText = String(data: errData, encoding: .utf8)?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
                        let msg = isChinese
                            ? "无法自动打开终端（请检查「系统设置 → 隐私与安全性 → 自动化」中是否允许控制 Terminal）：\(stderrText)"
                            : "Failed to open Terminal (check System Settings → Privacy & Security → Automation): \(stderrText)"
                        return (nil, msg)
                    }
                    let outText = String(data: outData, encoding: .utf8)?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
                    return (Int(outText), nil)
                } catch {
                    let msg = isChinese
                        ? "启动 osascript 失败：\(error.localizedDescription)"
                        : "Failed to run osascript: \(error.localizedDescription)"
                    return (nil, msg)
                }
            }.value

            guard !Task.isCancelled, let self else { return }
            if let errorMessage = launchResult.errorMessage {
                self.bridgeFeedback = errorMessage
                return
            }

            self.bridgeFeedback = isChinese
                ? "已打开终端。完成登录后将自动同步并关闭窗口；中途关窗也不会残留后台进程。"
                : "Opened Terminal. Sign-in auto-syncs and closes the window; closing early leaves no orphan process."

            guard usingSupervisor, let windowId = launchResult.windowId else { return }

            // Poll doneFile entirely off @MainActor for up to 10 minutes; auto-close ONLY this exact Terminal window on success.
            let loginSucceeded: Bool = await Task.detached(priority: .utility) {
                let deadline = Date().addingTimeInterval(600)
                defer { try? FileManager.default.removeItem(at: doneFileURL) }

                while !Task.isCancelled && Date() < deadline {
                    if let raw = try? String(contentsOf: doneFileURL, encoding: .utf8) {
                        let status = raw.trimmingCharacters(in: .whitespacesAndNewlines)
                        try? FileManager.default.removeItem(at: doneFileURL)
                        if status == "ok" {
                            // Brief pause so user sees the green checkmark and helper process fully exits before closing window.
                            try? await Task.sleep(for: .milliseconds(800))
                            guard !Task.isCancelled else { return false }

                            let closeScript = """
                            on run argv
                                set targetId to (item 1 of argv) as integer
                                tell application "Terminal"
                                    repeat with w in windows
                                        if id of w is targetId then
                                            if (count of tabs of w) is 1 then
                                                close w saving no
                                            end if
                                            exit repeat
                                        end if
                                    end repeat
                                end tell
                            end run
                            """
                            let proc = Process()
                            proc.executableURL = URL(fileURLWithPath: "/usr/bin/osascript")
                            proc.arguments = ["-e", closeScript, "--", String(windowId)]
                            proc.standardOutput = FileHandle.nullDevice
                            proc.standardError = FileHandle.nullDevice
                            do {
                                try proc.run()
                                proc.waitUntilExit()
                            } catch {
                                // Ignore if osascript cannot be launched; never call waitUntilExit() after failed run().
                            }
                            return true
                        }
                        return false
                    }
                    try? await Task.sleep(for: .milliseconds(250))
                }
                return false
            }.value

            guard !Task.isCancelled, loginSucceeded else { return }
            self.officialAuthRequired = false
            self.bridgeFeedback = nil
            self.refreshNow()
        }
    }

    func terminateProcess(_ proc: RunningProcessInfo) {
        guard !terminatingProcessIds.contains(proc.id) else { return }
        terminatingProcessIds.insert(proc.id)
        let isDesktopApp = proc.kind == "App"
        let rootPID = proc.id
        let knownMembers = proc.memberPIDs

        Task { [weak self] in
            await Task.detached(priority: .userInitiated) {
                // 1) Re-sample live subtree so we don't miss freshly spawned helpers or kill stale PIDs.
                let liveSubtree = ProcessMonitor.collectLiveSubtreePIDs(rootPID: rootPID, seedMembers: knownMembers)
                let stampedTargets: [(pid: Int32, startSec: UInt64, startUsec: UInt64)] = liveSubtree.compactMap { pid in
                    guard let stamp = ProcessMonitor.processStartStamp(pid) else { return nil }
                    return (pid: pid, startSec: stamp.sec, startUsec: stamp.usec)
                }

                // 2) Graceful terminate first (NSRunningApplication for desktop app, SIGTERM for CLI).
                if isDesktopApp {
                    _ = await MainActor.run {
                        NSRunningApplication(processIdentifier: rootPID)?.terminate()
                    }
                } else {
                    _ = kill(rootPID, SIGTERM)
                }

                let waitBudget: TimeInterval = isDesktopApp ? 1.2 : 0.3
                let deadline = Date().addingTimeInterval(waitBudget)
                while Date() < deadline {
                    let anyAlive = stampedTargets.contains { target in
                        ProcessMonitor.isSameProcessAlive(pid: target.pid, startSec: target.startSec, startUsec: target.startUsec)
                    }
                    if !anyAlive { break }
                    try? await Task.sleep(for: .milliseconds(50))
                }

                // 3) Force-kill remaining subtree members only if start timestamp still matches (PID-reuse safe).
                for target in stampedTargets {
                    if ProcessMonitor.isSameProcessAlive(pid: target.pid, startSec: target.startSec, startUsec: target.startUsec) {
                        _ = kill(target.pid, SIGKILL)
                    }
                }

                try? await Task.sleep(for: .milliseconds(120))
            }.value

            guard let self else { return }
            self.terminatingProcessIds.remove(rootPID)
            self.refreshNow()
        }
    }

    func uninstallBridge() {
        let installer = bridgeInstaller
        let zh = preferences.language.isChinese
        uninstallBridgeTask?.cancel()
        uninstallBridgeTask = Task { [weak self] in
            let outcome: Result<BridgeStatus, any Error> = await Task.detached(priority: .userInitiated) {
                do {
                    try installer.uninstall()
                    return .success(installer.status())
                } catch {
                    return .failure(error)
                }
            }.value

            guard !Task.isCancelled, let self else { return }
            switch outcome {
            case .success(let updatedStatus):
                self.bridgeStatus = updatedStatus
                self.bridgeFeedback = zh
                    ? "已移除桥接脚本并还原 settings.json。"
                    : "Removed statusLine bridge and restored settings.json."
                self.refreshNow()
            case .failure(let error):
                self.bridgeFeedback = zh
                    ? "卸载失败：\(error.localizedDescription)"
                    : "Uninstall failed: \(error.localizedDescription)"
            }
        }
    }

    @ObservationIgnored private var pendingPluginAutoSync: Bool = false

    func refreshPluginStatus(autoSyncIfInstalled: Bool = false) {
        if autoSyncIfInstalled {
            pendingPluginAutoSync = true
        }
        guard !isManagingPlugin else { return }
        let shouldConsiderAutoSync = pendingPluginAutoSync
        let installer = pluginInstaller
        pluginStatusTask?.cancel()
        pluginStatusTask = Task { [weak self] in
            let current = await Task.detached(priority: .utility) {
                installer.status()
            }.value
            guard !Task.isCancelled, let self else { return }
            self.pluginStatus = current
            self.pendingPluginAutoSync = false

            guard shouldConsiderAutoSync,
                  !self.isManagingPlugin,
                  current.isInstalled,
                  current.isBundledAvailable else {
                return
            }

            let isInstalledNewerThanBundled: Bool = {
                guard let installed = current.installedVersion,
                      let bundled = current.bundledVersion,
                      !installed.isEmpty,
                      !bundled.isEmpty else {
                    return false
                }
                return AppVersionComparator.isNewer(installed, than: bundled)
            }()

            let shouldAutoSync = current.needsUpdate
                || (current.configuredNodeBroken && !isInstalledNewerThanBundled)
            guard shouldAutoSync else { return }

            self.isManagingPlugin = true
            let zh = self.preferences.language.isChinese
            let (synced, autoReload) = await Task.detached(priority: .utility) { () -> (AntigravityPluginStatus, AntigravityPluginReloadResult?) in
                do {
                    try installer.installOrUpdate()
                    let reload = installer.reloadPluginViaCLI(wasInstalled: true)
                    return (installer.status(), reload)
                } catch {
                    return (installer.status(), nil)
                }
            }.value
            self.isManagingPlugin = false
            self.pluginStatus = synced
            if case .disabledPendingReenable(let detail) = autoReload {
                let versionSuffix = synced.installedVersion.map { " v\($0)" } ?? ""
                self.pluginFeedbackIsError = true
                self.pluginFeedback = zh
                    ? "插件文件已自动更新至\(versionSuffix)，但重新启用失败（\(detail)）。请在 Antigravity 中手动重新启用，或执行 agy plugin enable antigravity-usage-monitor。"
                    : "Plugin files updated to\(versionSuffix), but automatic re-enable failed (\(detail)). Re-enable it in Antigravity or run agy plugin enable antigravity-usage-monitor."
            }
        }
    }

    func installOrUpdatePlugin() {
        guard !isManagingPlugin else { return }
        isManagingPlugin = true
        pluginFeedback = nil
        pluginFeedbackIsError = false
        let installer = pluginInstaller
        let zh = preferences.language.isChinese
        let wasInstalled = pluginStatus.isInstalled

        pluginActionTask?.cancel()
        pluginActionTask = Task { [weak self] in
            let outcome: Result<(AntigravityPluginStatus, AntigravityPluginReloadResult), any Error> = await Task.detached(priority: .userInitiated) {
                do {
                    try installer.installOrUpdate()
                    let reloadResult = installer.reloadPluginViaCLI(wasInstalled: wasInstalled)
                    return .success((installer.status(), reloadResult))
                } catch {
                    return .failure(error)
                }
            }.value

            guard !Task.isCancelled, let self else { return }
            self.isManagingPlugin = false
            switch outcome {
            case .success(let (updated, reloadResult)):
                self.pluginStatus = updated
                self.pluginFeedbackIsError = false
                let versionSuffix = updated.installedVersion.map { " v\($0)" } ?? ""
                let isAntigravityOpen = self.runningProcesses.contains(where: { $0.name == "Antigravity" })
                switch reloadResult {
                case .reloaded:
                    self.pluginFeedback = isAntigravityOpen
                        ? (zh
                            ? "插件已更新至\(versionSuffix) 并自动热重载（若侧边栏正开着旧面板，关掉重开即可刷新界面）。"
                            : "Plugin updated to\(versionSuffix) and hot-reloaded (reopen the panel if an older view is still open).")
                        : (zh
                            ? "插件已更新至\(versionSuffix) 并完成重载。"
                            : "Plugin updated to\(versionSuffix) and reloaded.")
                case .enabled:
                    self.pluginFeedback = wasInstalled
                        ? (zh
                            ? "插件已更新至\(versionSuffix) 并已启用。"
                            : "Plugin updated to\(versionSuffix) and enabled.")
                        : (zh
                            ? "插件\(versionSuffix) 已安装并自动启用。"
                            : "Plugin\(versionSuffix) installed and enabled.")
                case .skippedDisabled:
                    self.pluginFeedback = zh
                        ? "插件文件已更新至\(versionSuffix)（当前在 Antigravity 中处于停用状态，已保留停用设置）。"
                        : "Plugin files updated to\(versionSuffix) (kept disabled to preserve your Antigravity setting)."
                case .disabledPendingReenable(let detail):
                    self.pluginFeedbackIsError = true
                    self.pluginFeedback = zh
                        ? "插件文件已更新至\(versionSuffix)，但自动重新启用失败（\(detail)）。请在 Antigravity 中手动重新启用，或执行 agy plugin enable antigravity-usage-monitor。"
                        : "Plugin files updated to\(versionSuffix), but automatic re-enable failed (\(detail)). Re-enable it in Antigravity or run agy plugin enable antigravity-usage-monitor."
                case .cliUnavailable, .failed:
                    if wasInstalled {
                        self.pluginFeedback = isAntigravityOpen
                            ? (zh
                                ? "插件已更新至\(versionSuffix)。在 Antigravity 中按 ⌘R（View → Reload）或在 MCP Servers 点 ⋮ → Restart 加载最新版本。"
                                : "Plugin updated to\(versionSuffix). Press ⌘R (View → Reload) or choose ⋮ → Restart in MCP Servers.")
                            : (zh
                                ? "插件已更新至\(versionSuffix)。"
                                : "Plugin updated to\(versionSuffix).")
                    } else {
                        self.pluginFeedback = isAntigravityOpen
                            ? (zh
                                ? "插件\(versionSuffix) 已安装。对话工具下一轮生效；在 Antigravity 中按 ⌘R（View → Reload）即可显示侧边栏入口。"
                                : "Plugin\(versionSuffix) installed. Tools activate next turn; press ⌘R (View → Reload) in Antigravity to show the sidebar entry.")
                            : (zh
                                ? "插件\(versionSuffix) 已安装，下次启动 Antigravity 自动生效。"
                                : "Plugin\(versionSuffix) installed and ready for Antigravity.")
                    }
                }
            case .failure(let error):
                self.pluginFeedbackIsError = true
                let detail: String
                if let pluginError = error as? AntigravityPluginInstallerError {
                    detail = pluginError.localizedMessage(zh: zh)
                } else {
                    detail = error.localizedDescription
                }
                self.pluginFeedback = zh
                    ? "安装失败：\(detail)"
                    : "Installation failed: \(detail)"
            }
        }
    }

    func uninstallPlugin() {
        guard !isManagingPlugin else { return }
        isManagingPlugin = true
        pluginFeedback = nil
        pluginFeedbackIsError = false
        let installer = pluginInstaller
        let zh = preferences.language.isChinese

        pluginActionTask?.cancel()
        pluginActionTask = Task { [weak self] in
            let outcome: Result<AntigravityPluginStatus, any Error> = await Task.detached(priority: .userInitiated) {
                do {
                    try installer.uninstall()
                    return .success(installer.status())
                } catch {
                    return .failure(error)
                }
            }.value

            guard !Task.isCancelled, let self else { return }
            self.isManagingPlugin = false
            switch outcome {
            case .success(let updated):
                self.pluginStatus = updated
                self.pluginFeedbackIsError = false
                let isAntigravityOpen = self.runningProcesses.contains(where: { $0.name == "Antigravity" })
                if isAntigravityOpen {
                    self.pluginFeedback = zh
                        ? "已卸载插件并清空本地缓存。检测到 Antigravity 正在运行，在窗口内按 ⌘R（View → Reload）或重启 Antigravity 即可清除侧边栏残留图标。"
                        : "Uninstalled plugin and cleared local cache. Press ⌘R (View → Reload) or restart Antigravity to clear the cached sidebar icon."
                } else {
                    self.pluginFeedback = zh
                        ? "已卸载插件并清空本地缓存。"
                        : "Uninstalled plugin and cleared local cache."
                }
            case .failure(let error):
                self.pluginFeedbackIsError = true
                let detail: String
                if let pluginError = error as? AntigravityPluginInstallerError {
                    detail = pluginError.localizedMessage(zh: zh)
                } else {
                    detail = error.localizedDescription
                }
                self.pluginFeedback = zh
                    ? "卸载失败：\(detail)"
                    : "Uninstall failed: \(detail)"
            }
        }
    }

    func menuBarColumns() -> [MenuBarColumnItem] {
        var columns: [MenuBarColumnItem] = []

        if preferences.showFiveHourInMenuBar {
            if let fiveHour = officialReport.primaryFiveHour {
                let hex = Palette.levelHex(for: fiveHour.usedFraction, overPace: fiveHour.isOverPace)
                columns.append(MenuBarColumnItem(
                    topLabel: "5H",
                    value: "\(fiveHour.usedPercentageInt)%",
                    valueHex: hex
                ))
            } else {
                columns.append(MenuBarColumnItem(topLabel: "5H", value: "--", valueHex: 0x9A9A9A))
            }
        }

        if preferences.showWeeklyInMenuBar {
            if let weekly = officialReport.primaryWeekly {
                let hex = Palette.levelHex(for: weekly.usedFraction, overPace: weekly.isOverPace)
                columns.append(MenuBarColumnItem(
                    topLabel: "WEEK",
                    value: "\(weekly.usedPercentageInt)%",
                    valueHex: hex
                ))
            } else {
                columns.append(MenuBarColumnItem(topLabel: "WEEK", value: "--", valueHex: 0x9A9A9A))
            }
        }

        if preferences.showCacheRateInMenuBar {
            let value = localReport.today.totalInputTokens > 0
                ? UsageFormatter.percentage(localReport.today.cacheHitRate)
                : "--"
            columns.append(MenuBarColumnItem(
                topLabel: "CACHE",
                value: value,
                valueHex: localReport.today.totalInputTokens > 0 ? Palette.accentHex : 0x9A9A9A
            ))
        }

        if preferences.showTodayCostInMenuBar {
            let formatted = preferences.formatMoneyCompact(localReport.today.estimatedCostUSD)
            columns.append(MenuBarColumnItem(
                topLabel: "TODAY",
                value: formatted,
                valueHex: 0xECECEC
            ))
        }

        if preferences.showContextInMenuBar {
            if let used = officialReport.contextWindow?.usedPercentage, used.isFinite {
                let clampedPct = max(0.0, min(100.0, used))
                let frac = clampedPct / 100.0
                columns.append(MenuBarColumnItem(
                    topLabel: "CTX",
                    value: "\(Int(clampedPct.rounded()))%",
                    valueHex: Palette.levelHex(for: frac)
                ))
            } else {
                columns.append(MenuBarColumnItem(topLabel: "CTX", value: "--", valueHex: 0x9A9A9A))
            }
        }

        return columns
    }

    private func startTimer() {
        let interval = TimeInterval(max(10, preferences.refreshIntervalSeconds))
        let newTimer = Timer.scheduledTimer(withTimeInterval: interval, repeats: true) { [weak self] _ in
            Task { @MainActor in
                self?.refreshNow()
            }
        }
        newTimer.tolerance = min(interval * 0.2, 10.0)
        timer = newTimer
    }

    /// Lightweight 3-second check whose `lstat` probes run asynchronously off `@MainActor`
    /// so the menu bar breathing indicator reacts quickly without touching disk on the main thread.
    private func startAgentPollTimer() {
        agentPollTimer?.invalidate()
        let newTimer = Timer.scheduledTimer(withTimeInterval: 3.0, repeats: true) { [weak self] _ in
            Task { @MainActor in
                self?.pollRunningAgentsIfNeeded()
            }
        }
        newTimer.tolerance = 0.6
        agentPollTimer = newTimer
    }

    private func pollRunningAgentsIfNeeded() {
        agentPollTick &+= 1

        guard !isAgentPollInFlight else { return }
        isAgentPollInFlight = true
        agentStateGeneration &+= 1
        let targetGen = agentStateGeneration
        let targetSourceGen = sourceConfigGeneration

        let detector = runningAgentDetector
        let sourceStore = externalSourceStore
        let previousSig = lastAgentDBSignature
        let periodicLiveness = (agentPollTick % 2 == 0)
        let now = Date()
        let shouldDiscoverProcesses = now.timeIntervalSince(lastProcessDiscoveryAt) >= 15.0
        if shouldDiscoverProcesses {
            lastProcessDiscoveryAt = now
        }
        let selfPid = Int32(ProcessInfo.processInfo.processIdentifier)

        agentPollTask = Task { [weak self] in
            let payload: AgentPollPayload = await Task.detached(priority: .utility) {
                let enabledExternal = sourceStore.enabledSources(now: now)
                let currentSig = ProcessMonitor.agentDatabaseSignature(
                    detector: detector,
                    additionalDatabaseURLs: enabledExternal.map(\.summaryDatabaseURL)
                )
                let dbChanged = currentSig != previousSig
                guard dbChanged || periodicLiveness || shouldDiscoverProcesses else {
                    return AgentPollPayload(
                        generation: targetGen,
                        sourceConfigGeneration: targetSourceGen,
                        dbSignature: currentSig,
                        procs: nil,
                        agents: nil,
                        didDiscoverSources: false
                    )
                }
                let procs = ProcessMonitor.detectRunningProcesses(excluding: selfPid)
                let desktopAlive = procs.contains { $0.name == "Antigravity" }
                let cliAlive = procs.contains { $0.name == "agy CLI" && $0.isolatedDataRoot == nil }
                let cliRunners = Self.cliRunnerDescriptors(from: procs)
                let externalSpecs: [ExternalAgentDatabaseSpec] = enabledExternal.map { entry in
                    let alive = procs.contains { $0.kind == "CLI" && $0.isolatedDataRoot == entry.rootPath }
                    return ExternalAgentDatabaseSpec(
                        sourceId: entry.id,
                        label: entry.label,
                        databaseURL: entry.summaryDatabaseURL,
                        processAlive: alive
                    )
                }
                let agents = detector.detect(
                    desktopProcessAlive: desktopAlive,
                    cliProcessAlive: cliAlive,
                    externalSources: externalSpecs,
                    cliRunners: cliRunners,
                    now: now
                )

                var discoveredAny = false
                if shouldDiscoverProcesses {
                    discoveredAny = Self.registerDiscoveredSourcesFromProcsAndKnownPaths(
                        procs: procs,
                        sourceStore: sourceStore,
                        now: now
                    )
                }
                return AgentPollPayload(
                    generation: targetGen,
                    sourceConfigGeneration: targetSourceGen,
                    dbSignature: currentSig,
                    procs: procs,
                    agents: agents,
                    didDiscoverSources: discoveredAny
                )
            }.value

            guard let self else { return }
            self.isAgentPollInFlight = false
            guard !Task.isCancelled else { return }

            if payload.didDiscoverSources {
                self.applyExternalSourceStoreUpdate()
                return
            }

            guard payload.sourceConfigGeneration == self.sourceConfigGeneration else { return }
            guard payload.generation >= self.appliedAgentStateGeneration else { return }
            self.appliedAgentStateGeneration = payload.generation
            self.lastAgentDBSignature = payload.dbSignature

            guard let procs = payload.procs, let agents = payload.agents else { return }
            let countChanged = self.runningAgents.totalCount != agents.totalCount
            if self.runningAgents != agents {
                self.runningAgents = agents
            }
            if self.runningProcesses != procs {
                self.runningProcesses = procs
            }
            if countChanged {
                self.onMenuBarUpdate?()
            }
        }
    }

    // MARK: - External Scan Sources Management

    private nonisolated static func cliRunnerDescriptors(from procs: [RunningProcessInfo]) -> [ActiveCLIRunnerDescriptor] {
        procs.compactMap { proc in
            guard proc.kind == "CLI" else { return nil }
            let startedAt: Date? = proc.startSec > 0
                ? Date(timeIntervalSince1970: Double(proc.startSec) + Double(proc.startUsec) / 1_000_000.0)
                : nil
            return ActiveCLIRunnerDescriptor(
                pid: proc.id,
                isolatedDataRoot: proc.isolatedDataRoot,
                callerLabel: proc.isolatedSourceLabel ?? proc.callerLabel,
                workingDirectory: proc.detail,
                conversationId: proc.conversationId,
                isHeadlessRunner: proc.isHeadlessRunner,
                startedAt: startedAt
            )
        }
    }

    private nonisolated static func registerDiscoveredSourcesFromProcsAndKnownPaths(
        procs: [RunningProcessInfo],
        sourceStore: ExternalSourceStore,
        now: Date
    ) -> Bool {
        var added = false
        for proc in procs where proc.kind == "CLI" {
            if let root = proc.isolatedDataRoot,
               let label = proc.isolatedSourceLabel {
                if sourceStore.registerDiscovered(
                    rootPath: root,
                    label: label,
                    discoveredBy: "agy-process",
                    now: now
                ) != nil {
                    added = true
                }
            }
        }
        for candidate in ExternalSourceDiscovery.discoverKnownSources() {
            if sourceStore.registerDiscovered(
                rootPath: candidate.rootPath,
                label: candidate.label,
                discoveredBy: candidate.discoveredBy,
                now: now
            ) != nil {
                added = true
            }
        }
        return added
    }

    private func scanExternalSourcesSilentlyOnStartup() {
        let storeRef = externalSourceStore
        let selfPid = Int32(ProcessInfo.processInfo.processIdentifier)
        lastProcessDiscoveryAt = Date()
        Task.detached(priority: .utility) { [weak self] in
            let now = Date()
            let procs = ProcessMonitor.detectRunningProcesses(excluding: selfPid)
            let added = Self.registerDiscoveredSourcesFromProcsAndKnownPaths(
                procs: procs,
                sourceStore: storeRef,
                now: now
            )
            if added {
                await MainActor.run { [weak self] in
                    self?.applyExternalSourceStoreUpdate()
                }
            }
        }
    }

    func scanExternalSourcesNow() {
        guard !isScanningExternalSources else { return }
        isScanningExternalSources = true
        externalScanFeedback = nil
        externalScanFeedbackIsError = false
        let storeRef = externalSourceStore
        let selfPid = Int32(ProcessInfo.processInfo.processIdentifier)
        let zh = preferences.language.isChinese
        lastProcessDiscoveryAt = Date()

        externalScanTask?.cancel()
        externalScanTask = Task { [weak self] in
            let result: (addedCount: Int, ignoredCount: Int) = await Task.detached(priority: .userInitiated) {
                let now = Date()
                let beforeIds = Set(storeRef.snapshot(now: now).sources.map(\.id))
                let procs = ProcessMonitor.detectRunningProcesses(excluding: selfPid)
                _ = Self.registerDiscoveredSourcesFromProcsAndKnownPaths(
                    procs: procs,
                    sourceStore: storeRef,
                    now: now
                )
                let snap = storeRef.snapshot(now: now)
                let afterIds = Set(snap.sources.map(\.id))
                let newlyAdded = afterIds.subtracting(beforeIds).count
                return (newlyAdded, snap.ignoredPaths.count)
            }.value

            guard !Task.isCancelled, let self else { return }
            self.isScanningExternalSources = false
            self.externalScanFeedbackIsError = false

            if result.addedCount > 0 {
                self.applyExternalSourceStoreUpdate()
                self.externalScanFeedback = zh
                    ? "已自动加入 \(result.addedCount) 个外部工具数据目录，可在下方单独关闭或移除。"
                    : "Added \(result.addedCount) external data directory(s). Disable or remove individually below."
            } else {
                self.syncExternalSourceSnapshotsOnly()
                if result.ignoredCount > 0 {
                    self.externalScanFeedback = zh
                        ? "暂未发现新的第三方目录（已移除的 \(result.ignoredCount) 处目录需通过「添加目录…」重新加入）。"
                        : "No new folders found (\(result.ignoredCount) previously removed path(s) require Add folder… to restore)."
                } else {
                    self.externalScanFeedback = zh
                        ? "暂未发现新的第三方数据目录。不确定路径时，可先在外部工具里发起一次对话，再点击此处重扫。"
                        : "No new external directories found. Tip: start a conversation in your external tool first, then scan again."
                }
            }
        }
    }

    func inspectManualDirectory(atPath path: String) {
        manualPickedPath = path
        isInspectingManualDirectory = true
        manualInspectionResult = nil
        externalScanFeedback = nil
        externalScanFeedbackIsError = false

        manualInspectTask?.cancel()
        manualInspectTask = Task { [weak self] in
            let result = await Task.detached(priority: .userInitiated) {
                ExternalSourceDiscovery.inspectDirectory(atPath: path)
            }.value
            guard !Task.isCancelled, let self else { return }
            self.isInspectingManualDirectory = false
            self.manualInspectionResult = result
        }
    }

    func clearManualInspection() {
        manualInspectTask?.cancel()
        manualInspectTask = nil
        isInspectingManualDirectory = false
        manualInspectionResult = nil
        manualPickedPath = nil
    }

    @discardableResult
    func addManualExternalSource(
        rootPath: String,
        label: String,
        includeInQuotaCalibration: Bool = false
    ) -> ExternalSourceMutationResult {
        let zh = preferences.language.isChinese
        let res = externalSourceStore.addOrUpdateManual(
            rootPath: rootPath,
            label: label,
            includeInQuotaCalibration: includeInQuotaCalibration
        )
        switch res {
        case .added(let entry):
            externalScanFeedbackIsError = false
            externalScanFeedback = zh
                ? "已添加「\(entry.label)」并纳入本地统计。"
                : "Added \"\(entry.label)\" to local usage tracking."
            applyExternalSourceStoreUpdate()
        case .reactivated(let entry):
            externalScanFeedbackIsError = false
            externalScanFeedback = zh
                ? "已更新并重新启用「\(entry.label)」。"
                : "Updated and re-enabled \"\(entry.label)\"."
            applyExternalSourceStoreUpdate()
        case .rejected(let reason):
            externalScanFeedbackIsError = true
            externalScanFeedback = reason
        }
        return res
    }

    func setExternalSourceEnabled(id: String, enabled: Bool) {
        if externalSourceStore.setEnabled(id: id, enabled: enabled) {
            applyExternalSourceStoreUpdate()
        }
    }

    func setExternalSourceQuotaCalibration(id: String, included: Bool) {
        if externalSourceStore.setQuotaCalibration(id: id, included: included) {
            applyExternalSourceStoreUpdate()
        }
    }

    func renameExternalSource(id: String, label: String) {
        if externalSourceStore.rename(id: id, label: label) {
            applyExternalSourceStoreUpdate()
        }
    }

    func removeExternalSource(id: String) {
        if externalSourceStore.remove(id: id, suppressRediscovery: true) {
            applyExternalSourceStoreUpdate()
        }
    }

    private func syncExternalSourceSnapshotsOnly() {
        let snap = externalSourceStore.snapshot()
        externalSources = snap.sources
    }

    private func applyExternalSourceStoreUpdate() {
        let snap = externalSourceStore.snapshot()
        externalSources = snap.sources

        let activeSources = TranscriptIndex.defaultSources + snap.sources
            .filter { $0.status == .enabled }
            .map { $0.toTranscriptSource() }

        let newGen = transcriptIndex.updateSources(activeSources)
        sourceConfigGeneration = newGen
        lastAgentDBSignature = ""

        if isRefreshInFlight {
            hasPendingRefresh = true
        } else {
            refreshNow()
        }
    }

    private func startSnapshotWatcher() {
        directoryWatcher?.cancel()
        directoryWatcher = nil

        let dirURL = bridgeInstaller.cliConfigDirectory
        let dirPath = dirURL.path
        if !FileManager.default.fileExists(atPath: dirPath) {
            try? FileManager.default.createDirectory(
                at: dirURL,
                withIntermediateDirectories: true,
                attributes: [.posixPermissions: 0o700]
            )
        }
        guard FileManager.default.fileExists(atPath: dirPath) else { return }

        let snapshotPath = bridgeInstaller.snapshotURL.path
        lastObservedSnapshotSignature = ProcessMonitor.fileSignature(atPath: snapshotPath)

        let fd = open(dirPath, O_EVTONLY | O_CLOEXEC)
        guard fd >= 0 else { return }

        let source = DispatchSource.makeFileSystemObjectSource(
            fileDescriptor: fd,
            eventMask: [.write, .rename, .extend],
            queue: .main
        )
        source.setCancelHandler {
            Darwin.close(fd)
        }
        source.setEventHandler { [weak self] in
            Task { @MainActor in
                guard let self else { return }
                self.watcherProbeTask?.cancel()
                self.watcherProbeTask = Task { [weak self] in
                    let currentSignature = await Task.detached(priority: .utility) {
                        ProcessMonitor.fileSignature(atPath: snapshotPath)
                    }.value
                    guard !Task.isCancelled, let self else { return }
                    guard currentSignature != self.lastObservedSnapshotSignature else { return }
                    self.lastObservedSnapshotSignature = currentSignature
                    self.watcherDebounceTask?.cancel()
                    self.watcherDebounceTask = Task { [weak self] in
                        try? await Task.sleep(for: .milliseconds(300))
                        guard !Task.isCancelled else { return }
                        self?.refreshNow()
                    }
                }
            }
        }
        source.resume()
        directoryWatcher = source
    }
}
