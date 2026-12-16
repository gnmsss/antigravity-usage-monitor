import assert from 'node:assert/strict';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { test } from 'node:test';
import { fileURLToPath } from 'node:url';
import {
  ConversationTelemetryReader,
  decodeGenerationRow,
  enrichRecordsWithGenRows,
  isTrustedModelNameCandidate,
  KNOWN_MODEL_ENUMS,
  loadNodeSqliteSync,
  turnEvidenceKey,
  type SqliteDatabaseSyncCtor,
} from '../src/core/conversationTelemetry.ts';
import { UsageMonitorEngine } from '../src/core/engine.ts';
import { UsageLedger } from '../src/core/ledger.ts';
import {
  parseMacAppDefaultsObject,
  PreferencesStore,
} from '../src/core/preferences.ts';
import {
  analyzeSessionRouting,
  applySessionRoutingReadKeys,
  buildModelBaselineIndex,
  compareModelTier,
  detectFieldMismatch,
  parseStrictModelIdentity,
  routingEventKey,
  summarizeDashboardRouting,
} from '../src/core/routingAnomaly.ts';
import { TranscriptIndex } from '../src/core/transcript.ts';
import type {
  TelemetryMatchConfidence,
  ThinkingAccountingState,
  TranscriptRecord,
  TurnSwitchSignal,
  TurnTelemetryEvidence,
} from '../src/shared/types.ts';

const __filename = fileURLToPath(import.meta.url);
const __dirname = path.dirname(__filename);
const fixturesPath = path.resolve(__dirname, '../../shared/routing-anomaly-fixtures.json');

interface SharedFixtures {
  version: number;
  identityCases: Array<{
    input: string;
    family: string;
    effort: string;
    isOrchestratorWrapper: boolean;
    isReasoningModel: boolean;
    tierGroup: string | null;
  }>;
  tierCompareCases: Array<{
    from: string;
    to: string;
    expected: -1 | 0 | 1;
  }>;
  fieldMismatchCases: Array<{
    name: string;
    nominalModel: string;
    matchConfidence: 'exact_unique' | 'ambiguous' | 'unmatched';
    chatModelEnum?: number;
    usageModelEnum?: number;
    executionModelEnum?: number;
    rawModelId?: string;
    displayModelName?: string;
    expectConflict: boolean;
  }>;
  sessionCases: Array<{
    name: string;
    baselineCount: number;
    baselineInFuture?: boolean;
    turns: Array<{
      offsetSec: number;
      model: string;
      input: number;
      cache: number;
      output: number;
      thinking?: number;
      ttftMs?: number;
      streamingMs?: number;
      thinkingState?: ThinkingAccountingState;
      matchConfidence?: TelemetryMatchConfidence;
      precededByUserInput?: boolean;
      hasEnterPlanMode?: boolean;
      hasExitPlanMode?: boolean;
      precededByEnterPlanMode?: boolean;
      precededByExitPlanMode?: boolean;
    }>;
    expectStatus: 'ok' | 'suspected' | 'hard';
    expectKinds: string[];
    expectHardCount: number;
    expectSuspectedCount: number;
    expectSwitchCount: number;
    expectWithCacheCliff?: boolean;
    expectAnchorOffsetSec?: number;
  }>;
}

const fixtures = JSON.parse(fs.readFileSync(fixturesPath, 'utf8')) as SharedFixtures;

function encodeVarint(value: number | bigint): Buffer {
  let v = BigInt.asUintN(64, BigInt(value));
  const bytes: number[] = [];
  while (true) {
    const b = Number(v & 0x7fn);
    v >>= 7n;
    if (v !== 0n) bytes.push(b | 0x80);
    else {
      bytes.push(b);
      break;
    }
  }
  return Buffer.from(bytes);
}

function pbVarint(field: number, value: number | bigint): Buffer {
  return Buffer.concat([encodeVarint((BigInt(field) << 3n) | 0n), encodeVarint(value)]);
}

function pbBytes(field: number, payload: Buffer): Buffer {
  return Buffer.concat([
    encodeVarint((BigInt(field) << 3n) | 2n),
    encodeVarint(payload.length),
    payload,
  ]);
}

function pbDurationMs(ms: number): Buffer {
  const sec = Math.floor(ms / 1000);
  const nanos = Math.round((ms % 1000) * 1_000_000);
  const parts: Buffer[] = [];
  if (sec > 0) parts.push(pbVarint(1, sec));
  if (nanos > 0) parts.push(pbVarint(2, nanos));
  return Buffer.concat(parts);
}

function syntheticGenBlob(opts: {
  chatModelEnum?: number;
  usageModelEnum?: number;
  executionModelEnum?: number;
  rawModelId?: string;
  displayModelName?: string;
  input: number;
  cache: number;
  output: number;
  thinking?: number;
  reply?: number;
  ttftMs?: number;
  streamingMs?: number;
}): Buffer {
  const usageParts: Buffer[] = [];
  if (opts.usageModelEnum !== undefined) usageParts.push(pbVarint(1, opts.usageModelEnum));
  if (opts.input > 0) usageParts.push(pbVarint(2, opts.input));
  if (opts.output > 0) usageParts.push(pbVarint(3, opts.output));
  if (opts.cache > 0) usageParts.push(pbVarint(5, opts.cache));
  if (opts.thinking !== undefined) usageParts.push(pbVarint(9, opts.thinking));
  if (opts.reply !== undefined) usageParts.push(pbVarint(10, opts.reply));

  const chatParts: Buffer[] = [];
  if (opts.chatModelEnum !== undefined) chatParts.push(pbVarint(3, opts.chatModelEnum));
  chatParts.push(pbBytes(4, Buffer.concat(usageParts)));
  if (opts.ttftMs !== undefined) chatParts.push(pbBytes(11, pbDurationMs(opts.ttftMs)));
  if (opts.streamingMs !== undefined) chatParts.push(pbBytes(12, pbDurationMs(opts.streamingMs)));
  if (opts.rawModelId !== undefined) chatParts.push(pbBytes(19, Buffer.from(opts.rawModelId, 'utf8')));
  if (opts.displayModelName !== undefined) {
    chatParts.push(pbBytes(21, Buffer.from(opts.displayModelName, 'utf8')));
  }

  const genParts: Buffer[] = [pbBytes(1, Buffer.concat(chatParts))];
  if (opts.executionModelEnum !== undefined) {
    genParts.push(pbBytes(3, pbBytes(60, pbVarint(1, opts.executionModelEnum))));
  }
  return Buffer.concat(genParts);
}

function writeConvDb(DatabaseSync: SqliteDatabaseSyncCtor, dbPath: string, blobs: Buffer[]): void {
  fs.mkdirSync(path.dirname(dbPath), { recursive: true });
  const db = new DatabaseSync(dbPath);
  try {
    db.exec('CREATE TABLE IF NOT EXISTS gen_metadata (idx INTEGER PRIMARY KEY, data BLOB, size INTEGER);');
    db.exec('DELETE FROM gen_metadata;');
    const stmt = db.prepare('INSERT INTO gen_metadata (idx, data, size) VALUES (?, ?, ?);');
    blobs.forEach((blob, idx) => stmt.run(idx, blob, blob.length));
  } finally {
    db.close();
  }
}

test('T1 shared parity fixtures: strict ModelIdentity, tierCompare, and fieldMismatch cases', () => {
  for (const c of fixtures.identityCases) {
    const id = parseStrictModelIdentity(c.input);
    assert.equal(id.family, c.family, `family mismatch for "${c.input}"`);
    assert.equal(id.effort, c.effort, `effort mismatch for "${c.input}"`);
    assert.equal(id.isOrchestratorWrapper, c.isOrchestratorWrapper, `orch mismatch for "${c.input}"`);
    assert.equal(id.isReasoningModel, c.isReasoningModel, `reasoning mismatch for "${c.input}"`);
    assert.equal(id.tierGroup, c.tierGroup, `tierGroup mismatch for "${c.input}"`);
  }

  for (const c of fixtures.tierCompareCases) {
    const got = compareModelTier(
      parseStrictModelIdentity(c.from),
      parseStrictModelIdentity(c.to),
    );
    assert.equal(got, c.expected, `tier compare "${c.from}" vs "${c.to}"`);
  }

  for (const c of fixtures.fieldMismatchCases) {
    const ev: TurnTelemetryEvidence = {
      matchConfidence: c.matchConfidence,
      nominalModel: c.nominalModel,
      thinkingState: 'positive',
      chatModelEnum: c.chatModelEnum,
      usageModelEnum: c.usageModelEnum,
      executionModelEnum: c.executionModelEnum,
      rawModelId: c.rawModelId,
      displayModelName: c.displayModelName,
    };
    const match = detectFieldMismatch(ev, KNOWN_MODEL_ENUMS);
    assert.equal(Boolean(match), c.expectConflict, c.name);
  }

  // Strict privacy guard rejects ASCII prose containing a known model name
  const ts = Date.parse('2026-12-12T10:00:00Z');
  assert.equal(isTrustedModelNameCandidate('Please use Gemini 4 Neon today', ts), false);
  assert.equal(isTrustedModelNameCandidate('Gemini 4 Neon (XHigh)', ts), true);
  assert.equal(isTrustedModelNameCandidate('Gemini 4 Hydrogen (XHigh)', ts), true);
  assert.equal(KNOWN_MODEL_ENUMS.get(1531), 'Gemini 4 Hydrogen (XHigh)');
  assert.equal(KNOWN_MODEL_ENUMS.get(1667), 'Orchestrator (Carbon)');
});

test('T1 wire-level thinkingState distinguishes positive, explicit_zero (f9=0 or f10==f3), and unknown', () => {
  const pos = decodeGenerationRow(
    syntheticGenBlob({ chatModelEnum: 1535, usageModelEnum: 1535, input: 1000, cache: 5000, output: 300, thinking: 120, reply: 180 }),
    0,
  );
  assert.equal(pos?.thinkingState, 'positive');
  assert.equal(pos?.thinkingTokens, 120);
  assert.equal(pos?.usageModelEnum, 1535);
  assert.equal(pos?.idx, 0);

  const explicitZeroF9 = decodeGenerationRow(
    syntheticGenBlob({ chatModelEnum: 1535, usageModelEnum: 1535, input: 1000, cache: 5000, output: 300, thinking: 0, reply: 300 }),
    1,
  );
  assert.equal(explicitZeroF9?.thinkingState, 'explicit_zero');
  assert.equal(explicitZeroF9?.thinkingTokens, undefined);

  const explicitZeroProto3Omit = decodeGenerationRow(
    syntheticGenBlob({ chatModelEnum: 1535, usageModelEnum: 1535, input: 1000, cache: 5000, output: 300, reply: 300 }),
    2,
  );
  assert.equal(explicitZeroProto3Omit?.thinkingState, 'explicit_zero');

  const missingBoth = decodeGenerationRow(
    syntheticGenBlob({ chatModelEnum: 1535, usageModelEnum: 1535, input: 1000, cache: 5000, output: 300 }),
    3,
  );
  assert.equal(missingBoth?.thinkingState, 'unknown');

  const invalidOverflow = decodeGenerationRow(
    syntheticGenBlob({ chatModelEnum: 1535, usageModelEnum: 1535, input: 1000, cache: 5000, output: 100, thinking: 999 }),
    4,
  );
  assert.equal(invalidOverflow?.thinkingState, 'unknown');
});

test('T1 Tracer Bullet: non-persisted evidence overlay survives UsageLedger v1 rebuilds, DB-only updates, and clears on DB removal', () => {
  const DatabaseSync = loadNodeSqliteSync();
  assert.ok(DatabaseSync);
  const tmp = fs.mkdtempSync(path.join(os.tmpdir(), 'aum-t1-tracer-'));
  try {
    const brainDir = path.join(tmp, 'brain');
    const convDir = path.join(tmp, 'conversations');
    const ledgerPath = path.join(tmp, 'ledger.json');
    const cid = 'conv-t1-mismatch';
    const logsDir = path.join(brainDir, cid, '.system_generated', 'logs');
    fs.mkdirSync(logsDir, { recursive: true });
    fs.writeFileSync(
      path.join(logsDir, 'transcript.jsonl'),
      JSON.stringify({
        created_at: '2026-12-13T08:00:00.000Z',
        model: 'gemini-4-neon-xhigh',
        input_tokens: 4000,
        cache_read_tokens: 40000,
        output_tokens: 500,
      }) + '\n',
      'utf8',
    );

    const dbPath = path.join(convDir, `${cid}.db`);
    // Initial DB: clean Neon XHigh
    writeConvDb(DatabaseSync, dbPath, [
      syntheticGenBlob({
        chatModelEnum: 1535,
        usageModelEnum: 1535,
        rawModelId: 'gemini-4-neon',
        displayModelName: 'Gemini 4 Neon (XHigh)',
        input: 4000,
        cache: 40000,
        output: 500,
        thinking: 250,
        reply: 250,
      }),
    ]);

    const ledger = new UsageLedger(ledgerPath);
    const reader = new ConversationTelemetryReader(convDir, DatabaseSync);
    const index = new TranscriptIndex(brainDir, ledger, reader);

    // First scan (seeds ledger + builds evidence side-table)
    const scan1 = index.refresh({ now: new Date('2026-12-13T08:01:00.000Z') });
    assert.equal(scan1.records.length, 1);
    const key = turnEvidenceKey(scan1.records[0]!);
    const ev1 = scan1.evidenceByConversationId?.get(cid)?.get(key);
    assert.ok(ev1, 'Evidence must survive UsageLedger reconstruction');
    assert.equal(ev1.matchConfidence, 'exact_unique');
    assert.equal(ev1.thinkingState, 'positive');
    assert.equal(detectFieldMismatch(ev1, KNOWN_MODEL_ENUMS), null);

    // Verify UsageLedger v1 JSON on disk strictly preserves ONLY original fields (t,m,i,c,o,k,f,s)
    const rawLedger = JSON.parse(fs.readFileSync(ledgerPath, 'utf8')) as {
      version: number;
      conversations: Record<string, Array<Record<string, unknown>>>;
    };
    assert.equal(rawLedger.version, 1);
    const allowedKeys = new Set(['t', 'm', 'i', 'c', 'o', 'k', 'f', 's']);
    for (const k of Object.keys(rawLedger.conversations[cid]![0]!)) {
      assert.ok(allowedKeys.has(k), `Unexpected persisted ledger key: ${k}`);
    }

    // Second scan with no file changes: evidence must still be present & revision unchanged
    const rev1 = scan1.evidenceRevision ?? 0;
    const scan2 = index.refresh({ now: new Date('2026-12-13T08:01:05.000Z') });
    assert.equal(scan2.evidenceRevision, rev1);
    assert.ok(scan2.evidenceByConversationId?.get(cid)?.get(key));

    // DB-only update (transcript untouched): introduce chatEnum 1535 vs usageEnum 1533 mismatch!
    writeConvDb(DatabaseSync, dbPath, [
      syntheticGenBlob({
        chatModelEnum: 1535,
        usageModelEnum: 1533,
        rawModelId: 'gemini-4-neon',
        displayModelName: 'Gemini 4 Neon (XHigh)',
        input: 4000,
        cache: 40000,
        output: 500,
        thinking: 250,
        reply: 250,
      }),
    ]);
    // Bump mtime slightly to guarantee signature change on coarse filesystems
    const nextTime = new Date(Date.now() + 2000);
    fs.utimesSync(dbPath, nextTime, nextTime);

    const scan3 = index.refresh({ now: new Date('2026-12-13T08:01:10.000Z') });
    assert.ok((scan3.evidenceRevision ?? 0) > rev1, 'DB-only update must bump evidenceRevision');
    const ev3 = scan3.evidenceByConversationId?.get(cid)?.get(key);
    assert.ok(ev3);
    const conflict = detectFieldMismatch(ev3, KNOWN_MODEL_ENUMS);
    assert.ok(conflict, 'DB-only mismatch must be caught after ledger rebuild');
    assert.equal(conflict.leftSource, 'chatEnum');
    assert.equal(conflict.rightSource, 'usageEnum');

    // DB deletion clears evidence cleanly and bumps revision
    const rev3 = scan3.evidenceRevision ?? 0;
    fs.rmSync(dbPath, { force: true });
    const scan4 = index.refresh({ now: new Date('2026-12-13T08:01:15.000Z') });
    assert.ok((scan4.evidenceRevision ?? 0) > rev3, 'DB removal must bump evidenceRevision');
    assert.equal(scan4.evidenceByConversationId?.get(cid), undefined);
  } finally {
    fs.rmSync(tmp, { recursive: true, force: true });
  }
});

test('T2 shared parity fixtures: all 14 sessionCases match expected status, kinds, and counts', () => {
  const baseTs = Date.parse('2026-12-13T10:00:00.000Z');
  const nowMs = baseTs + 3600 * 1000;

  for (const c of fixtures.sessionCases) {
    const allRecords: TranscriptRecord[] = [];
    const allEvidence = new Map<string, Map<string, TurnTelemetryEvidence>>();

    // Synthesize baseline history from another conversation ("baseline-conv")
    if (c.baselineCount > 0) {
      const baseEvMap = new Map<string, TurnTelemetryEvidence>();
      for (let i = 0; i < c.baselineCount; i += 1) {
        const ts = c.baselineInFuture
          ? baseTs + (i + 1) * 60_000 + 300_000
          : baseTs - (c.baselineCount - i + 5) * 60_000;
        const rec: TranscriptRecord = {
          conversationId: 'baseline-conv',
          timestampMs: ts,
          model: 'gemini-4-neon-xhigh',
          inputTokens: 2000,
          cacheReadTokens: 45000,
          outputTokens: 300,
          thinkingTokens: 150,
          ttftMs: 5000,
          streamingMs: 1500, // 200 tok/s
        };
        allRecords.push(rec);
        baseEvMap.set(turnEvidenceKey(rec), {
          matchConfidence: 'exact_unique',
          nominalModel: rec.model,
          thinkingState: 'positive',
        });
      }
      allEvidence.set('baseline-conv', baseEvMap);
    }

    const sessionRecords: TranscriptRecord[] = [];
    const sessionEvMap = new Map<string, TurnTelemetryEvidence>();
    const sessionSwitchSignals = new Map<string, TurnSwitchSignal>();
    for (const t of c.turns) {
      const rec: TranscriptRecord = {
        conversationId: 'target-conv',
        timestampMs: baseTs + t.offsetSec * 1000,
        model: t.model,
        inputTokens: t.input,
        cacheReadTokens: t.cache,
        outputTokens: t.output,
        ...(t.thinking !== undefined ? { thinkingTokens: t.thinking } : {}),
        ...(t.ttftMs !== undefined ? { ttftMs: t.ttftMs } : {}),
        ...(t.streamingMs !== undefined ? { streamingMs: t.streamingMs } : {}),
      };
      sessionRecords.push(rec);
      allRecords.push(rec);
      const evKey = turnEvidenceKey(rec);
      sessionEvMap.set(evKey, {
        matchConfidence: t.matchConfidence ?? 'exact_unique',
        nominalModel: rec.model,
        thinkingState: t.thinkingState ?? 'unknown',
      });
      if (
        t.precededByUserInput ||
        t.hasEnterPlanMode ||
        t.hasExitPlanMode ||
        t.precededByEnterPlanMode ||
        t.precededByExitPlanMode
      ) {
        sessionSwitchSignals.set(evKey, {
          precededByUserInput: Boolean(t.precededByUserInput),
          hasEnterPlanMode: Boolean(t.hasEnterPlanMode),
          hasExitPlanMode: Boolean(t.hasExitPlanMode),
          precededByEnterPlanMode: Boolean(t.precededByEnterPlanMode),
          precededByExitPlanMode: Boolean(t.precededByExitPlanMode),
        });
      }
    }
    allEvidence.set('target-conv', sessionEvMap);

    const baselineIndex = buildModelBaselineIndex(
      allRecords,
      c.baselineInFuture ? nowMs + 10 * 3600 * 1000 : nowMs,
      allEvidence,
      KNOWN_MODEL_ENUMS,
    );
    const analysis = analyzeSessionRouting({
      conversationId: 'target-conv',
      records: sessionRecords,
      evidenceByKey: sessionEvMap,
      switchSignalsByKey: sessionSwitchSignals.size > 0 ? sessionSwitchSignals : undefined,
      baselineIndex,
      knownEnums: KNOWN_MODEL_ENUMS,
      evidenceRevision: 1,
    });

    assert.equal(analysis.health.status, c.expectStatus, `status mismatch: ${c.name}`);
    assert.equal(analysis.health.hardCount, c.expectHardCount, `hardCount mismatch: ${c.name}`);
    assert.equal(
      analysis.health.suspectedCount,
      c.expectSuspectedCount,
      `suspectedCount mismatch: ${c.name}`,
    );
    assert.equal(
      analysis.health.switchCount,
      c.expectSwitchCount,
      `switchCount mismatch: ${c.name}`,
    );
    assert.deepEqual(
      analysis.events.map((e) => e.kind),
      c.expectKinds,
      `event kinds mismatch: ${c.name}`,
    );
    if (c.expectWithCacheCliff !== undefined) {
      assert.equal(
        Boolean(analysis.events[0]?.withCacheCliff),
        c.expectWithCacheCliff,
        `withCacheCliff mismatch: ${c.name}`,
      );
    }
    if (c.expectAnchorOffsetSec !== undefined) {
      assert.equal(
        analysis.events[0]?.anchorTimestampMs,
        baseTs + c.expectAnchorOffsetSec * 1000,
        `anchorTimestampMs mismatch: ${c.name}`,
      );
    }
  }
});

test('T2 negative boundaries: ambiguous duplicate triplets, compaction break, 24h summary, and large history speed', () => {
  const baseTs = Date.parse('2026-12-13T10:00:00.000Z');

  // 1. Duplicate (input, cache, output) triplets -> matchConfidence = 'ambiguous' skips transcript-vs-db cross mismatch
  const dupRecords: TranscriptRecord[] = [
    {
      conversationId: 'dup-conv',
      timestampMs: baseTs,
      model: 'gemini-4-neon-xhigh',
      inputTokens: 1000,
      cacheReadTokens: 10000,
      outputTokens: 300,
    },
    {
      conversationId: 'dup-conv',
      timestampMs: baseTs + 10_000,
      model: 'gemini-4-neon-xhigh',
      inputTokens: 1000,
      cacheReadTokens: 10000,
      outputTokens: 300,
    },
  ];
  const enrichedDup = enrichRecordsWithGenRows(
    dupRecords,
    [
      {
        idx: 0,
        inputTokens: 1000,
        cacheReadTokens: 10000,
        outputTokens: 300,
        thinkingTokens: 120,
        thinkingState: 'positive',
        modelEnum: 1530,
        usageModelEnum: 1530,
        rawModelId: 'gemini-4-hydrogen-tiered-high',
        displayModelName: 'Gemini 4 Hydrogen (High)',
      },
      {
        idx: 1,
        inputTokens: 1000,
        cacheReadTokens: 10000,
        outputTokens: 300,
        thinkingTokens: 120,
        thinkingState: 'positive',
        modelEnum: 1530,
        usageModelEnum: 1530,
        rawModelId: 'gemini-4-hydrogen-tiered-high',
        displayModelName: 'Gemini 4 Hydrogen (High)',
      },
    ],
    8,
    dupRecords.map((r) => r.model),
  );
  for (const ev of enrichedDup.evidenceByKey.values()) {
    assert.equal(ev.matchConfidence, 'ambiguous');
    assert.equal(detectFieldMismatch(ev, KNOWN_MODEL_ENUMS), null);
  }

  // 2. Context compaction breaks contiguous telemetry_drift chain
  const baselineRecords: TranscriptRecord[] = [];
  const allEv = new Map<string, Map<string, TurnTelemetryEvidence>>();
  const baseEv = new Map<string, TurnTelemetryEvidence>();
  for (let i = 0; i < 25; i += 1) {
    const rec: TranscriptRecord = {
      conversationId: 'base',
      timestampMs: baseTs - (30 - i) * 60_000,
      model: 'gemini-4-neon-xhigh',
      inputTokens: 2000,
      cacheReadTokens: 80000,
      outputTokens: 300,
      thinkingTokens: 150,
      ttftMs: 5000,
      streamingMs: 1500,
    };
    baselineRecords.push(rec);
    baseEv.set(turnEvidenceKey(rec), {
      matchConfidence: 'exact_unique',
      nominalModel: rec.model,
      thinkingState: 'positive',
    });
  }
  allEv.set('base', baseEv);

  const compactedTurns: TranscriptRecord[] = [
    { conversationId: 'cmp', timestampMs: baseTs, model: 'gemini-4-neon-xhigh', inputTokens: 2000, cacheReadTokens: 118000, outputTokens: 360, thinkingTokens: 25, ttftMs: 1500, streamingMs: 1000 },
    { conversationId: 'cmp', timestampMs: baseTs + 30_000, model: 'gemini-4-neon-xhigh', inputTokens: 2000, cacheReadTokens: 120000, outputTokens: 360, thinkingTokens: 25, ttftMs: 1500, streamingMs: 1000 },
    // Compaction drop: 122k -> 42k (>35k drop, <=70%) breaks chain before 3rd turn
    { conversationId: 'cmp', timestampMs: baseTs + 60_000, model: 'gemini-4-neon-xhigh', inputTokens: 2000, cacheReadTokens: 40000, outputTokens: 360, thinkingTokens: 25, ttftMs: 1500, streamingMs: 1000 },
  ];
  const cmpEv = new Map<string, TurnTelemetryEvidence>();
  for (const r of compactedTurns) {
    cmpEv.set(turnEvidenceKey(r), {
      matchConfidence: 'exact_unique',
      nominalModel: r.model,
      thinkingState: 'positive',
    });
  }
  allEv.set('cmp', cmpEv);
  const cmpBaseline = buildModelBaselineIndex(
    [...baselineRecords, ...compactedTurns],
    baseTs + 120_000,
    allEv,
    KNOWN_MODEL_ENUMS,
  );
  const cmpAnalysis = analyzeSessionRouting({
    conversationId: 'cmp',
    records: compactedTurns,
    evidenceByKey: cmpEv,
    baselineIndex: cmpBaseline,
    knownEnums: KNOWN_MODEL_ENUMS,
  });
  assert.equal(cmpAnalysis.health.status, 'ok');
  assert.equal(cmpAnalysis.health.suspectedCount, 0);

  // 3. summarizeDashboardRouting filters to 24h recent sessions and prioritizes hard > suspected
  const summary = summarizeDashboardRouting(
    [
      {
        conversationId: 'old-hard',
        title: 'Old Hard',
        lastUpdatedMs: baseTs - 25 * 3600 * 1000,
        health: {
          status: 'hard',
          hardCount: 2,
          suspectedCount: 0,
          switchCount: 0,
          evidenceRevision: '1',
          latestAnomaly: {
            severity: 'hard',
            kind: 'thinking_dropped',
            turnIndex: 1,
            affectedTurns: [1],
            anchorTimestampMs: baseTs - 25 * 3600 * 1000,
            modelKey: 'gemini-4-neon:xhigh',
            summaryZh: 'old',
            summaryEn: 'old',
          },
        },
      },
      {
        conversationId: 'recent-suspected',
        title: 'Recent Suspected',
        lastUpdatedMs: baseTs - 1000,
        health: {
          status: 'suspected',
          hardCount: 0,
          suspectedCount: 1,
          switchCount: 0,
          evidenceRevision: '1',
          latestAnomaly: {
            severity: 'suspected',
            kind: 'telemetry_drift',
            turnIndex: 3,
            affectedTurns: [3, 4, 5],
            anchorTimestampMs: baseTs - 1000,
            modelKey: 'gemini-4-neon:xhigh',
            summaryZh: 'suspected',
            summaryEn: 'suspected',
          },
        },
      },
      {
        conversationId: 'recent-hard',
        title: 'Recent Hard',
        lastUpdatedMs: baseTs - 60_000,
        health: {
          status: 'hard',
          hardCount: 1,
          suspectedCount: 0,
          switchCount: 0,
          evidenceRevision: '1',
          latestAnomaly: {
            severity: 'hard',
            kind: 'model_field_mismatch',
            turnIndex: 2,
            affectedTurns: [2],
            anchorTimestampMs: baseTs - 60_000,
            modelKey: 'gemini-4-neon:xhigh',
            summaryZh: 'hard',
            summaryEn: 'hard',
          },
        },
      },
    ],
    baseTs,
  );
  assert.equal(summary.status, 'hard');
  assert.equal(summary.hardCount, 1);
  assert.equal(summary.suspectedCount, 1);
  assert.equal(summary.affectedSessionCount, 2);
  assert.equal(summary.latestSessionId, 'recent-hard');

  // 4. Performance check: 25,000 low-thinking turns across 25 sessions (every window queries baseline!) must stay fast
  const perfRecords: TranscriptRecord[] = [];
  for (let s = 0; s < 25; s += 1) {
    for (let t = 0; t < 1000; t += 1) {
      perfRecords.push({
        conversationId: `perf-${s}`,
        timestampMs: baseTs - (25000 - (s * 1000 + t)) * 1000,
        model: 'gemini-4-neon-xhigh',
        inputTokens: 2000,
        cacheReadTokens: 40000,
        outputTokens: 300,
        thinkingTokens: 30, // 10% < 20% forces baseline lookup on every sliding window
        ttftMs: 4500,
        streamingMs: 1400,
      });
    }
  }
  const t0 = performance.now();
  const perfBaseline = buildModelBaselineIndex(perfRecords, baseTs + 1000, undefined, KNOWN_MODEL_ENUMS);
  for (let s = 0; s < 25; s += 1) {
    analyzeSessionRouting({
      conversationId: `perf-${s}`,
      records: perfRecords.slice(s * 1000, (s + 1) * 1000),
      baselineIndex: perfBaseline,
      knownEnums: KNOWN_MODEL_ENUMS,
    });
  }
  const elapsedMs = performance.now() - t0;
  const maxElapsedMs = process.env.CI ? 1500 : 350;
  assert.ok(
    elapsedMs < maxElapsedMs,
    `25000-turn low-thinking analysis took ${elapsedMs.toFixed(1)}ms (>${maxElapsedMs}ms)`,
  );

  // 5. >500 recent samples from the current conversation must NOT evict earlier external baseline samples
  const selfHeavyRecords: TranscriptRecord[] = [];
  const selfHeavyEv = new Map<string, Map<string, TurnTelemetryEvidence>>();
  const extEv = new Map<string, TurnTelemetryEvidence>();
  for (let i = 0; i < 25; i += 1) {
    const rec: TranscriptRecord = {
      conversationId: 'ext-base',
      timestampMs: baseTs - (700 - i) * 60_000,
      model: 'gemini-4-neon-xhigh',
      inputTokens: 2000,
      cacheReadTokens: 45000,
      outputTokens: 300,
      thinkingTokens: 150,
      ttftMs: 5000,
      streamingMs: 1500,
    };
    selfHeavyRecords.push(rec);
    extEv.set(turnEvidenceKey(rec), {
      matchConfidence: 'exact_unique',
      nominalModel: rec.model,
      thinkingState: 'positive',
    });
  }
  selfHeavyEv.set('ext-base', extEv);

  const longSelfTurns: TranscriptRecord[] = [];
  const longSelfEv = new Map<string, TurnTelemetryEvidence>();
  for (let i = 0; i < 550; i += 1) {
    const rec: TranscriptRecord = {
      conversationId: 'long-self',
      timestampMs: baseTs - (560 - i) * 30_000,
      model: 'gemini-4-neon-xhigh',
      inputTokens: 2000,
      cacheReadTokens: 50000,
      outputTokens: 300,
      thinkingTokens: 150,
      ttftMs: 5000,
      streamingMs: 1500,
    };
    longSelfTurns.push(rec);
    selfHeavyRecords.push(rec);
    longSelfEv.set(turnEvidenceKey(rec), {
      matchConfidence: 'exact_unique',
      nominalModel: rec.model,
      thinkingState: 'positive',
    });
  }
  for (let i = 0; i < 3; i += 1) {
    const rec: TranscriptRecord = {
      conversationId: 'long-self',
      timestampMs: baseTs + i * 30_000,
      model: 'gemini-4-neon-xhigh',
      inputTokens: 2000,
      cacheReadTokens: 50000,
      outputTokens: 360,
      thinkingTokens: 24,
      ttftMs: 1500,
      streamingMs: 1000,
    };
    longSelfTurns.push(rec);
    selfHeavyRecords.push(rec);
    longSelfEv.set(turnEvidenceKey(rec), {
      matchConfidence: 'exact_unique',
      nominalModel: rec.model,
      thinkingState: 'positive',
    });
  }
  selfHeavyEv.set('long-self', longSelfEv);

  const selfHeavyBaseline = buildModelBaselineIndex(
    selfHeavyRecords,
    baseTs + 120_000,
    selfHeavyEv,
    KNOWN_MODEL_ENUMS,
  );
  const selfHeavyAnalysis = analyzeSessionRouting({
    conversationId: 'long-self',
    records: longSelfTurns,
    evidenceByKey: longSelfEv,
    baselineIndex: selfHeavyBaseline,
    knownEnums: KNOWN_MODEL_ENUMS,
  });
  assert.equal(selfHeavyAnalysis.health.status, 'suspected');
  assert.equal(selfHeavyAnalysis.health.suspectedCount, 1);
});

test('T2 UsageMonitorEngine buildPayload and getSessionRequests share identical routing results', async () => {
  const DatabaseSync = loadNodeSqliteSync();
  assert.ok(DatabaseSync);
  const tmp = fs.mkdtempSync(path.join(os.tmpdir(), 'aum-t2-engine-'));
  try {
    const brainDir = path.join(tmp, 'brain');
    const convDir = path.join(tmp, 'conversations');
    const cid = 'conv-engine-parity';
    const logsDir = path.join(brainDir, cid, '.system_generated', 'logs');
    fs.mkdirSync(logsDir, { recursive: true });
    fs.writeFileSync(
      path.join(logsDir, 'transcript.jsonl'),
      [
        JSON.stringify({
          created_at: '2026-12-13T09:00:00.000Z',
          model: 'gemini-4-neon-xhigh',
          input_tokens: 3000,
          cache_read_tokens: 30000,
          output_tokens: 300,
        }),
        JSON.stringify({
          created_at: '2026-12-13T09:01:00.000Z',
          model: 'gemini-4-neon-xhigh',
          input_tokens: 3100,
          cache_read_tokens: 31000,
          output_tokens: 260,
        }),
      ].join('\n') + '\n',
      'utf8',
    );
    writeConvDb(DatabaseSync, path.join(convDir, `${cid}.db`), [
      syntheticGenBlob({
        chatModelEnum: 1535,
        usageModelEnum: 1535,
        rawModelId: 'gemini-4-neon',
        displayModelName: 'Gemini 4 Neon (XHigh)',
        input: 3000,
        cache: 30000,
        output: 300,
        thinking: 150,
        reply: 150,
      }),
      syntheticGenBlob({
        chatModelEnum: 1535,
        usageModelEnum: 1535,
        rawModelId: 'gemini-4-neon',
        displayModelName: 'Gemini 4 Neon (XHigh)',
        input: 3100,
        cache: 31000,
        output: 260,
        reply: 260, // explicit_zero via proto3 omit (f10 == f3) on long output >= 200
      }),
    ]);

    const engine = new UsageMonitorEngine({
      homeDir: tmp,
      env: {
        AUM_BRAIN_DIR: brainDir,
        AUM_CONVERSATIONS_DIR: convDir,
        AUM_DATA_DIR: path.join(tmp, 'data'),
      },
      platform: 'darwin',
    });

    const now = new Date('2026-12-13T09:05:00.000Z');
    const dash = await engine.buildPayload({ viewMode: 'dashboard', now });
    const reqs = await engine.getSessionRequests({ conversationId: cid, now });

    assert.equal(dash.routingSummary?.status, 'hard');
    assert.equal(dash.routingSummary?.hardCount, 1);
    assert.equal(dash.activeSession?.routingHealth?.status, 'hard');
    assert.deepEqual(reqs.routingSummary, dash.activeSession?.routingHealth);
    assert.equal(reqs.requests[0]?.routingEvent, undefined);
    assert.equal(reqs.requests[1]?.routingEvent?.kind, 'thinking_dropped');
    assert.equal(reqs.requests[1]?.routingEvent?.severity, 'hard');
  } finally {
    fs.rmSync(tmp, { recursive: true, force: true });
  }
});

test('T4 intentional USER_INPUT and Plan Mode switch suppression works incrementally in TranscriptIndex and UsageMonitorEngine without DB', async () => {
  const tmp = fs.mkdtempSync(path.join(os.tmpdir(), 'aum-t4-guard-'));
  try {
    const brainDir = path.join(tmp, 'brain');
    const convDir = path.join(tmp, 'conversations');
    const cid = 'conv-plan-manual-guard';
    const logsDir = path.join(brainDir, cid, '.system_generated', 'logs');
    fs.mkdirSync(logsDir, { recursive: true });
    fs.mkdirSync(convDir, { recursive: true });
    const transcriptPath = path.join(logsDir, 'transcript.jsonl');

    // Poll 1: turn 1 + USER_INPUT marker ending with newline so pendingUserInput carries into next poll
    fs.writeFileSync(
      transcriptPath,
      [
        JSON.stringify({
          created_at: '2026-12-13T10:00:00.000Z',
          model: 'gemini-4-neon-high',
          input_tokens: 3000,
          cache_read_tokens: 30000,
          output_tokens: 300,
        }),
        JSON.stringify({
          type: 'USER_INPUT',
          source: 'USER_EXPLICIT',
          created_at: '2026-12-13T10:00:15.000Z',
        }),
      ].join('\n') + '\n',
      'utf8',
    );

    const engine = new UsageMonitorEngine({
      homeDir: tmp,
      env: {
        AUM_BRAIN_DIR: brainDir,
        AUM_CONVERSATIONS_DIR: convDir,
        AUM_DATA_DIR: path.join(tmp, 'data'),
      },
      platform: 'darwin',
    });

    const dash1 = await engine.buildPayload({
      viewMode: 'dashboard',
      now: new Date('2026-12-13T10:00:16.000Z'),
    });
    assert.equal(dash1.routingSummary?.status, 'ok');
    assert.equal(dash1.activeSession?.turnCount, 1);

    // Poll 2: user-triggered switch return + Plan Mode enter/exit + SYSTEM_MESSAGE return
    fs.appendFileSync(
      transcriptPath,
      [
        JSON.stringify({
          created_at: '2026-12-13T10:00:20.000Z',
          model: 'gemini-4-carbon-high',
          input_tokens: 35000,
          cache_read_tokens: 0,
          output_tokens: 280,
        }),
        JSON.stringify({
          type: 'USER_INPUT',
          source: 'USER_EXPLICIT',
          created_at: '2026-12-13T10:00:35.000Z',
        }),
        JSON.stringify({
          created_at: '2026-12-13T10:00:40.000Z',
          model: 'gemini-4-neon-high',
          input_tokens: 38000,
          cache_read_tokens: 0,
          output_tokens: 310,
        }),
        JSON.stringify({
          created_at: '2026-12-13T10:01:00.000Z',
          model: 'gemini-4-neon-high',
          input_tokens: 2000,
          cache_read_tokens: 37000,
          output_tokens: 260,
          tool_calls: ['enter_plan_mode'],
        }),
        JSON.stringify({
          created_at: '2026-12-13T10:01:20.000Z',
          model: 'gemini-4-carbon-high',
          input_tokens: 40000,
          cache_read_tokens: 0,
          output_tokens: 240,
        }),
        JSON.stringify({
          created_at: '2026-12-13T10:01:40.000Z',
          model: 'gemini-4-carbon-high',
          input_tokens: 2100,
          cache_read_tokens: 39000,
          output_tokens: 220,
          tool_calls: [{ name: 'exit_plan_mode' }],
        }),
        JSON.stringify({
          type: 'SYSTEM_MESSAGE',
          source: 'SYSTEM',
          created_at: '2026-12-13T10:01:55.000Z',
        }),
        JSON.stringify({
          created_at: '2026-12-13T10:02:00.000Z',
          model: 'gemini-4-neon-high',
          input_tokens: 41000,
          cache_read_tokens: 0,
          output_tokens: 320,
        }),
      ].join('\n') + '\n',
      'utf8',
    );

    const now2 = new Date('2026-12-13T10:02:10.000Z');
    const dash2 = await engine.buildPayload({ viewMode: 'dashboard', now: now2 });
    const reqs2 = await engine.getSessionRequests({ conversationId: cid, now: now2 });
    assert.equal(dash2.routingSummary?.status, 'ok');
    assert.equal(dash2.routingSummary?.hardCount, 0);
    assert.equal(dash2.activeSession?.routingHealth?.status, 'ok');
    assert.equal(dash2.activeSession?.routingHealth?.switchCount, 4);
    assert.deepEqual(reqs2.routingSummary, dash2.activeSession?.routingHealth);
    const events2 = reqs2.requests.map((r) => r.routingEvent).filter((e) => e !== undefined);
    assert.equal(events2.length, 4);
    assert.ok(events2.every((e) => e?.kind === 'model_switch'));

    // Also verify evidenceByConversationId stays strictly DB-only (undefined without <cid>.db)
    const idx = new TranscriptIndex(brainDir, null, null);
    const scanCheck = idx.refresh();
    assert.equal(scanCheck.evidenceByConversationId?.get(cid), undefined);
    assert.equal(scanCheck.switchSignalsByConversationId?.get(cid)?.size, 4);

    // Poll 3: silent 1-turn dip without USER_INPUT or exit_plan_mode -> still hard alert
    fs.appendFileSync(
      transcriptPath,
      [
        JSON.stringify({
          created_at: '2026-12-13T10:02:20.000Z',
          model: 'gemini-4-carbon-high',
          input_tokens: 42000,
          cache_read_tokens: 0,
          output_tokens: 250,
        }),
        JSON.stringify({
          created_at: '2026-12-13T10:02:40.000Z',
          model: 'gemini-4-neon-high',
          input_tokens: 43000,
          cache_read_tokens: 0,
          output_tokens: 310,
        }),
      ].join('\n') + '\n',
      'utf8',
    );

    const now3 = new Date('2026-12-13T10:02:50.000Z');
    const dash3 = await engine.buildPayload({ viewMode: 'dashboard', now: now3 });
    const reqs3 = await engine.getSessionRequests({ conversationId: cid, now: now3 });
    assert.equal(dash3.routingSummary?.status, 'hard');
    assert.equal(dash3.routingSummary?.hardCount, 1);
    assert.equal(reqs3.routingSummary?.status, 'hard');
    assert.equal(reqs3.routingSummary?.hardCount, 1);
    assert.ok(
      reqs3.requests.some((r) => r.routingEvent?.kind === 'transient_downgrade_dip'),
    );

    // Poll 4 (new session): tool-only Plan Mode lines (with & without created_at) spanning incremental refreshes
    const toolCid = 'conv-tool-only-plan-mode';
    const toolLogsDir = path.join(brainDir, toolCid, '.system_generated', 'logs');
    fs.mkdirSync(toolLogsDir, { recursive: true });
    const toolTranscriptPath = path.join(toolLogsDir, 'transcript.jsonl');
    fs.writeFileSync(
      toolTranscriptPath,
      [
        JSON.stringify({
          created_at: '2026-12-13T11:00:00.000Z',
          model: 'gemini-4-neon-high',
          input_tokens: 3000,
          cache_read_tokens: 30000,
          output_tokens: 300,
        }),
        JSON.stringify({
          type: 'TOOL_USE',
          tool_calls: [{ name: 'enter_plan_mode' }],
        }),
      ].join('\n') + '\n',
      'utf8',
    );
    await engine.buildPayload({
      viewMode: 'dashboard',
      now: new Date('2026-12-13T11:00:10.000Z'),
    });

    fs.appendFileSync(
      toolTranscriptPath,
      [
        JSON.stringify({
          created_at: '2026-12-13T11:00:20.000Z',
          model: 'gemini-4-carbon-high',
          input_tokens: 35000,
          cache_read_tokens: 0,
          output_tokens: 280,
        }),
        JSON.stringify({
          type: 'TOOL_USE',
          created_at: '2026-12-13T11:00:35.000Z',
          tool_calls: [{ name: 'exit_plan_mode' }],
        }),
      ].join('\n') + '\n',
      'utf8',
    );
    await engine.buildPayload({
      viewMode: 'dashboard',
      now: new Date('2026-12-13T11:00:40.000Z'),
    });

    fs.appendFileSync(
      toolTranscriptPath,
      JSON.stringify({
        created_at: '2026-12-13T11:00:50.000Z',
        model: 'gemini-4-neon-high',
        input_tokens: 39000,
        cache_read_tokens: 0,
        output_tokens: 320,
      }) + '\n',
      'utf8',
    );
    const toolNow = new Date('2026-12-13T11:01:00.000Z');
    const toolDash = await engine.buildPayload({ viewMode: 'dashboard', now: toolNow });
    const toolReqs = await engine.getSessionRequests({ conversationId: toolCid, now: toolNow });
    const toolSess = toolDash.sessions.find((s) => s.conversationId === toolCid);
    assert.equal(toolSess?.routingHealth?.status, 'ok');
    assert.equal(toolSess?.routingHealth?.hardCount, 0);
    assert.equal(toolSess?.routingHealth?.switchCount, 2);
    assert.deepEqual(toolReqs.routingSummary, toolSess?.routingHealth);
    assert.equal(
      toolReqs.requests.filter((r) => r.routingEvent?.kind === 'model_switch').length,
      2,
    );

    // Poll 5 (new session): token-bearing CHECKPOINT records preserve pending USER_INPUT across incremental polls
    const ckptCid = 'conv-checkpoint-user-switch';
    const ckptLogsDir = path.join(brainDir, ckptCid, '.system_generated', 'logs');
    fs.mkdirSync(ckptLogsDir, { recursive: true });
    const ckptTranscriptPath = path.join(ckptLogsDir, 'transcript.jsonl');
    fs.writeFileSync(
      ckptTranscriptPath,
      [
        JSON.stringify({
          created_at: '2026-12-13T11:10:00.000Z',
          type: 'PLANNER_RESPONSE',
          source: 'MODEL',
          model: 'gemini-4-neon-high',
          input_tokens: 3000,
          cache_read_tokens: 30000,
          output_tokens: 300,
        }),
        JSON.stringify({
          type: 'USER_INPUT',
          source: 'USER_EXPLICIT',
          created_at: '2026-12-13T11:10:10.000Z',
        }),
      ].join('\n') + '\n',
      'utf8',
    );
    await engine.buildPayload({
      viewMode: 'dashboard',
      now: new Date('2026-12-13T11:10:15.000Z'),
    });

    fs.appendFileSync(
      ckptTranscriptPath,
      [
        JSON.stringify({
          created_at: '2026-12-13T11:10:20.000Z',
          type: 'CHECKPOINT',
          source: 'SYSTEM',
          input_tokens: 500,
          cache_read_tokens: 4500,
          output_tokens: 150,
        }),
        JSON.stringify({
          created_at: '2026-12-13T11:10:30.000Z',
          type: 'PLANNER_RESPONSE',
          source: 'MODEL',
          model: 'gemini-4-carbon-high',
          input_tokens: 35000,
          cache_read_tokens: 0,
          output_tokens: 280,
        }),
        JSON.stringify({
          type: 'USER_INPUT',
          source: 'USER_EXPLICIT',
          created_at: '2026-12-13T11:10:40.000Z',
        }),
        JSON.stringify({
          created_at: '2026-12-13T11:10:50.000Z',
          type: 'CHECKPOINT',
          source: 'SYSTEM',
          input_tokens: 400,
          cache_read_tokens: 5000,
          output_tokens: 120,
        }),
        JSON.stringify({
          created_at: '2026-12-13T11:11:00.000Z',
          type: 'PLANNER_RESPONSE',
          source: 'MODEL',
          model: 'gemini-4-neon-high',
          input_tokens: 39000,
          cache_read_tokens: 0,
          output_tokens: 320,
        }),
      ].join('\n') + '\n',
      'utf8',
    );
    const ckptNow = new Date('2026-12-13T11:11:10.000Z');
    const ckptDash = await engine.buildPayload({ viewMode: 'dashboard', now: ckptNow });
    const ckptReqs = await engine.getSessionRequests({ conversationId: ckptCid, now: ckptNow });
    const ckptSess = ckptDash.sessions.find((s) => s.conversationId === ckptCid);
    assert.equal(ckptSess?.turnCount, 5);
    assert.equal(ckptSess?.routingHealth?.status, 'ok');
    assert.equal(ckptSess?.routingHealth?.hardCount, 0);
    assert.equal(ckptSess?.routingHealth?.switchCount, 2);
    assert.deepEqual(ckptReqs.routingSummary, ckptSess?.routingHealth);

    // Poll 6: Round 2 Codex cases — CHECKPOINT naming new model + ordered exit_plan_mode -> enter_plan_mode
    const ckptNamedCid = 'conv-checkpoint-named-model';
    const ckptNamedLogs = path.join(brainDir, ckptNamedCid, '.system_generated', 'logs');
    fs.mkdirSync(ckptNamedLogs, { recursive: true });
    fs.writeFileSync(
      path.join(ckptNamedLogs, 'transcript.jsonl'),
      [
        JSON.stringify({
          created_at: '2026-12-13T11:20:00.000Z',
          type: 'PLANNER_RESPONSE',
          source: 'MODEL',
          model: 'gemini-4-neon-high',
          input_tokens: 3000,
          cache_read_tokens: 30000,
          output_tokens: 300,
        }),
        JSON.stringify({
          type: 'USER_INPUT',
          source: 'USER_EXPLICIT',
          created_at: '2026-12-13T11:20:10.000Z',
        }),
        JSON.stringify({
          created_at: '2026-12-13T11:20:20.000Z',
          type: 'CHECKPOINT',
          source: 'SYSTEM',
          model: 'gemini-4-carbon-high',
          input_tokens: 500,
          cache_read_tokens: 4500,
          output_tokens: 150,
        }),
        JSON.stringify({
          created_at: '2026-12-13T11:20:30.000Z',
          type: 'PLANNER_RESPONSE',
          source: 'MODEL',
          model: 'gemini-4-carbon-high',
          input_tokens: 35000,
          cache_read_tokens: 0,
          output_tokens: 280,
        }),
        JSON.stringify({
          type: 'USER_INPUT',
          source: 'USER_EXPLICIT',
          created_at: '2026-12-13T11:20:40.000Z',
        }),
        JSON.stringify({
          created_at: '2026-12-13T11:20:50.000Z',
          type: 'CHECKPOINT',
          source: 'SYSTEM',
          model: 'gemini-4-neon-high',
          input_tokens: 400,
          cache_read_tokens: 5000,
          output_tokens: 120,
        }),
        JSON.stringify({
          created_at: '2026-12-13T11:21:00.000Z',
          type: 'PLANNER_RESPONSE',
          source: 'MODEL',
          model: 'gemini-4-neon-high',
          input_tokens: 39000,
          cache_read_tokens: 0,
          output_tokens: 320,
        }),
      ].join('\n') + '\n',
      'utf8',
    );

    const orderedPlanCid = 'conv-ordered-exit-then-enter';
    const orderedPlanLogs = path.join(brainDir, orderedPlanCid, '.system_generated', 'logs');
    fs.mkdirSync(orderedPlanLogs, { recursive: true });
    fs.writeFileSync(
      path.join(orderedPlanLogs, 'transcript.jsonl'),
      [
        JSON.stringify({ type: 'TOOL_USE', tool_calls: [{ name: 'exit_plan_mode' }] }),
        JSON.stringify({ type: 'TOOL_USE', tool_calls: [{ name: 'enter_plan_mode' }] }),
        JSON.stringify({
          created_at: '2026-12-13T11:25:00.000Z',
          model: 'gemini-4-neon-high',
          input_tokens: 3000,
          cache_read_tokens: 30000,
          output_tokens: 300,
        }),
        JSON.stringify({
          created_at: '2026-12-13T11:25:20.000Z',
          model: 'gemini-4-carbon-high',
          input_tokens: 35000,
          cache_read_tokens: 0,
          output_tokens: 280,
          tool_calls: [{ name: 'exit_plan_mode' }],
        }),
        JSON.stringify({
          created_at: '2026-12-13T11:25:40.000Z',
          model: 'gemini-4-neon-high',
          input_tokens: 39000,
          cache_read_tokens: 0,
          output_tokens: 320,
        }),
      ].join('\n') + '\n',
      'utf8',
    );

    const orderedCancelCid = 'conv-ordered-enter-then-exit';
    const orderedCancelLogs = path.join(brainDir, orderedCancelCid, '.system_generated', 'logs');
    fs.mkdirSync(orderedCancelLogs, { recursive: true });
    fs.writeFileSync(
      path.join(orderedCancelLogs, 'transcript.jsonl'),
      [
        JSON.stringify({ type: 'TOOL_USE', tool_calls: [{ name: 'enter_plan_mode' }] }),
        JSON.stringify({ type: 'TOOL_USE', tool_calls: [{ name: 'exit_plan_mode' }] }),
        JSON.stringify({
          created_at: '2026-12-13T11:26:00.000Z',
          model: 'gemini-4-neon-high',
          input_tokens: 3000,
          cache_read_tokens: 30000,
          output_tokens: 300,
        }),
        JSON.stringify({
          created_at: '2026-12-13T11:26:20.000Z',
          model: 'gemini-4-carbon-high',
          input_tokens: 35000,
          cache_read_tokens: 0,
          output_tokens: 280,
          tool_calls: [{ name: 'exit_plan_mode' }],
        }),
        JSON.stringify({
          created_at: '2026-12-13T11:26:40.000Z',
          model: 'gemini-4-neon-high',
          input_tokens: 39000,
          cache_read_tokens: 0,
          output_tokens: 320,
        }),
      ].join('\n') + '\n',
      'utf8',
    );

    const r2Now = new Date('2026-12-13T11:27:00.000Z');
    const r2Dash = await engine.buildPayload({ viewMode: 'dashboard', now: r2Now });
    const ckptNamedSess = r2Dash.sessions.find((s) => s.conversationId === ckptNamedCid);
    assert.equal(ckptNamedSess?.routingHealth?.status, 'ok');
    assert.equal(ckptNamedSess?.routingHealth?.hardCount, 0);
    assert.equal(ckptNamedSess?.routingHealth?.switchCount, 2);

    const orderedPlanSess = r2Dash.sessions.find((s) => s.conversationId === orderedPlanCid);
    assert.equal(orderedPlanSess?.routingHealth?.status, 'ok');
    assert.equal(orderedPlanSess?.routingHealth?.hardCount, 0);
    assert.equal(orderedPlanSess?.routingHealth?.switchCount, 2);

    const orderedCancelSess = r2Dash.sessions.find((s) => s.conversationId === orderedCancelCid);
    assert.equal(orderedCancelSess?.routingHealth?.status, 'hard');
    assert.equal(orderedCancelSess?.routingHealth?.hardCount, 1);

    // Poll 7: Round 3 Codex cases — tool-only exit before final B turn & cancelled response enter before B
    const tebCid = 'conv-tool-only-exit-before-final-b';
    const tebLogs = path.join(brainDir, tebCid, '.system_generated', 'logs');
    fs.mkdirSync(tebLogs, { recursive: true });
    fs.writeFileSync(
      path.join(tebLogs, 'transcript.jsonl'),
      [
        JSON.stringify({
          created_at: '2026-12-13T11:30:00.000Z',
          model: 'gemini-4-neon-high',
          input_tokens: 3000,
          cache_read_tokens: 30000,
          output_tokens: 300,
          tool_calls: [{ name: 'enter_plan_mode' }],
        }),
        JSON.stringify({
          created_at: '2026-12-13T11:30:10.000Z',
          model: 'gemini-4-carbon-high',
          input_tokens: 35000,
          cache_read_tokens: 0,
          output_tokens: 280,
        }),
        JSON.stringify({ type: 'TOOL_USE', tool_calls: [{ name: 'exit_plan_mode' }] }),
        JSON.stringify({
          created_at: '2026-12-13T11:30:20.000Z',
          model: 'gemini-4-carbon-high',
          input_tokens: 2000,
          cache_read_tokens: 36000,
          output_tokens: 240,
        }),
        JSON.stringify({
          created_at: '2026-12-13T11:30:30.000Z',
          model: 'gemini-4-neon-high',
          input_tokens: 39000,
          cache_read_tokens: 0,
          output_tokens: 320,
        }),
      ].join('\n') + '\n',
      'utf8',
    );

    const cpeCid = 'conv-prev-enter-cancelled-by-tool-exit';
    const cpeLogs = path.join(brainDir, cpeCid, '.system_generated', 'logs');
    fs.mkdirSync(cpeLogs, { recursive: true });
    fs.writeFileSync(
      path.join(cpeLogs, 'transcript.jsonl'),
      [
        JSON.stringify({
          created_at: '2026-12-13T11:31:00.000Z',
          model: 'gemini-4-neon-high',
          input_tokens: 3000,
          cache_read_tokens: 30000,
          output_tokens: 300,
          tool_calls: [{ name: 'enter_plan_mode' }],
        }),
        JSON.stringify({ type: 'TOOL_USE', tool_calls: [{ name: 'exit_plan_mode' }] }),
        JSON.stringify({
          created_at: '2026-12-13T11:31:10.000Z',
          model: 'gemini-4-carbon-high',
          input_tokens: 35000,
          cache_read_tokens: 0,
          output_tokens: 280,
        }),
        JSON.stringify({ type: 'USER_INPUT', source: 'USER_EXPLICIT' }),
        JSON.stringify({
          created_at: '2026-12-13T11:31:20.000Z',
          model: 'gemini-4-neon-high',
          input_tokens: 39000,
          cache_read_tokens: 0,
          output_tokens: 320,
        }),
      ].join('\n') + '\n',
      'utf8',
    );

    const r3Now = new Date('2026-12-13T11:32:00.000Z');
    const r3Dash = await engine.buildPayload({ viewMode: 'dashboard', now: r3Now });
    const tebSess = r3Dash.sessions.find((s) => s.conversationId === tebCid);
    assert.equal(tebSess?.routingHealth?.status, 'ok');
    assert.equal(tebSess?.routingHealth?.hardCount, 0);
    assert.equal(tebSess?.routingHealth?.switchCount, 2);

    const cpeSess = r3Dash.sessions.find((s) => s.conversationId === cpeCid);
    assert.equal(cpeSess?.routingHealth?.status, 'hard');
    assert.equal(cpeSess?.routingHealth?.hardCount, 1);
  } finally {
    fs.rmSync(tmp, { recursive: true, force: true });
  }
});

test('T5 suspected target model: matches lower-tier envelope, collapses cross-family effort, and stays silent on mismatch/ambiguity/future', () => {
  const baseTs = Date.parse('2026-12-10T00:00:00Z');
  const eventTs = Date.parse('2026-12-12T10:00:00Z');
  const makeRec = (
    cid: string,
    tsMs: number,
    model: string,
    outputTokens: number,
    thinkingTokens: number,
    tps: number,
    ttftMs: number,
  ): TranscriptRecord => ({
    conversationId: cid,
    timestampMs: tsMs,
    model,
    inputTokens: 2000,
    cacheReadTokens: 48000,
    outputTokens,
    thinkingTokens,
    streamingMs: Math.round((outputTokens / tps) * 1000),
    ttftMs,
  });

  // 1. Cross-family match: Neon XHigh drifts into Hydrogen (both High & XHigh present -> collapses to "Gemini 4 Hydrogen")
  const hist1: TranscriptRecord[] = [];
  for (let i = 0; i < 25; i += 1) {
    const jitter = (i % 5) - 2; // -2..2
    hist1.push(makeRec('hist-neon', baseTs + i * 60_000, 'gemini-4-neon-xhigh', 400, 200, 180 + jitter * 8, 6000 + jitter * 200));
    hist1.push(makeRec('hist-h-hi', baseTs + i * 60_000, 'gemini-4-hydrogen-high', 400, 160, 360 + jitter * 15, 4000 + jitter * 150));
    hist1.push(makeRec('hist-h-xh', baseTs + i * 60_000, 'gemini-4-hydrogen-xhigh', 400, 180, 355 + jitter * 15, 3900 + jitter * 150));
  }
  const idx1 = buildModelBaselineIndex(hist1, eventTs + 3600_000, undefined, KNOWN_MODEL_ENUMS);

  const hitTurns = [0, 1, 2].map((k) =>
    makeRec('target-hit', eventTs + k * 30_000, 'gemini-4-neon-xhigh', 400, 32, 360, 4100),
  );
  const hitRes = analyzeSessionRouting({
    conversationId: 'target-hit',
    records: hitTurns,
    baselineIndex: idx1,
    knownEnums: KNOWN_MODEL_ENUMS,
  });
  assert.equal(hitRes.events.length, 1);
  assert.equal(hitRes.events[0]?.kind, 'telemetry_drift');
  assert.equal(hitRes.events[0]?.suspectedTargetModel, 'Gemini 4 Hydrogen');
  assert.match(hitRes.events[0]?.summaryZh ?? '', /Gemini 4 Neon \(XHigh\) 连续 3 轮表现接近 Gemini 4 Hydrogen/);
  assert.match(hitRes.events[0]?.summaryEn ?? '', /Gemini 4 Neon \(XHigh\) behaved like Gemini 4 Hydrogen for 3 turns/);

  // 2a. Out-of-envelope speed (1200 tok/s with sustained >= 1000ms stream >> Hydrogen P90) -> must stay silent
  const overshootTurns = [0, 1, 2].map((k) =>
    makeRec('target-over', eventTs + k * 30_000, 'gemini-4-neon-xhigh', 1500, 90, 1200, 4100),
  );
  const overshootRes = analyzeSessionRouting({
    conversationId: 'target-over',
    records: overshootTurns,
    baselineIndex: idx1,
    knownEnums: KNOWN_MODEL_ENUMS,
  });
  assert.equal(overshootRes.events.length, 1);
  assert.equal(overshootRes.events[0]?.suspectedTargetModel, undefined);
  assert.match(overshootRes.events[0]?.summaryZh ?? '', /平时表现不符/);

  // 2b. Contradictory TTFT (25s >> Hydrogen P90 * 1.25) -> must stay silent
  const slowTtftTurns = [0, 1, 2].map((k) =>
    makeRec('target-slow-ttft', eventTs + k * 30_000, 'gemini-4-neon-xhigh', 400, 32, 360, 25_000),
  );
  const slowTtftRes = analyzeSessionRouting({
    conversationId: 'target-slow-ttft',
    records: slowTtftTurns,
    baselineIndex: idx1,
    knownEnums: KNOWN_MODEL_ENUMS,
  });
  assert.equal(slowTtftRes.events.length, 1);
  assert.equal(slowTtftRes.events[0]?.suspectedTargetModel, undefined);

  // 3. Future-only lower-tier samples & cross-tier (Claude) must not match
  const histFuture: TranscriptRecord[] = [];
  for (let i = 0; i < 25; i += 1) {
    histFuture.push(makeRec('hist-neon', baseTs + i * 60_000, 'gemini-4-neon-xhigh', 400, 200, 180, 6000));
    histFuture.push(makeRec('hist-claude', baseTs + i * 60_000, 'claude-haiku-4.5', 400, 40, 360, 4000));
    // Hydrogen samples appear AFTER eventTs -> must be invisible due to beforeTimestampMs guard
    histFuture.push(makeRec('hist-h-future', eventTs + 3600_000 + i * 60_000, 'gemini-4-hydrogen-high', 400, 160, 360, 4000));
  }
  const idxFuture = buildModelBaselineIndex(histFuture, eventTs + 7200_000, undefined, KNOWN_MODEL_ENUMS);
  const futureRes = analyzeSessionRouting({
    conversationId: 'target-future',
    records: hitTurns.map((r) => ({ ...r, conversationId: 'target-future' })),
    baselineIndex: idxFuture,
    knownEnums: KNOWN_MODEL_ENUMS,
  });
  assert.equal(futureRes.events.length, 1);
  assert.equal(futureRes.events[0]?.suspectedTargetModel, undefined);

  // 4. Ambiguous tie between two distinct lower-tier families -> must stay silent
  const histTie: TranscriptRecord[] = [];
  for (let i = 0; i < 25; i += 1) {
    const jitter = (i % 5) - 2;
    histTie.push(makeRec('hist-neon', baseTs + i * 60_000, 'gemini-4-neon-xhigh', 400, 200, 180 + jitter * 8, 6000 + jitter * 200));
    histTie.push(makeRec('hist-h', baseTs + i * 60_000, 'gemini-4-hydrogen-high', 400, 60, 360 + jitter * 10, 4000 + jitter * 120));
    histTie.push(makeRec('hist-f', baseTs + i * 60_000, 'gemini-3.5-flash', 400, 60, 362 + jitter * 10, 4020 + jitter * 120));
  }
  const idxTie = buildModelBaselineIndex(histTie, eventTs + 3600_000, undefined, KNOWN_MODEL_ENUMS);
  const tieRes = analyzeSessionRouting({
    conversationId: 'target-tie',
    records: hitTurns.map((r) => ({ ...r, conversationId: 'target-tie' })),
    baselineIndex: idxTie,
    knownEnums: KNOWN_MODEL_ENUMS,
  });
  assert.equal(tieRes.events.length, 1);
  assert.equal(tieRes.events[0]?.suspectedTargetModel, undefined);

  // 5. Same-family lower effort keeps explicit effort label ("Gemini 4 Neon (Low)")
  const histEffort: TranscriptRecord[] = [];
  for (let i = 0; i < 25; i += 1) {
    const jitter = (i % 5) - 2;
    histEffort.push(makeRec('hist-neon-xh', baseTs + i * 60_000, 'gemini-4-neon-xhigh', 400, 200, 180 + jitter * 8, 6000 + jitter * 200));
    histEffort.push(makeRec('hist-neon-lo', baseTs + i * 60_000, 'gemini-4-neon-low', 400, 40, 340 + jitter * 12, 3200 + jitter * 120));
  }
  const idxEffort = buildModelBaselineIndex(histEffort, eventTs + 3600_000, undefined, KNOWN_MODEL_ENUMS);
  const effortTurns = [0, 1, 2].map((k) =>
    makeRec('target-effort', eventTs + k * 30_000, 'gemini-4-neon-xhigh', 400, 32, 340, 3300),
  );
  const effortRes = analyzeSessionRouting({
    conversationId: 'target-effort',
    records: effortTurns,
    baselineIndex: idxEffort,
    knownEnums: KNOWN_MODEL_ENUMS,
  });
  assert.equal(effortRes.events.length, 1);
  assert.equal(effortRes.events[0]?.suspectedTargetModel, 'Gemini 4 Neon (Low)');
  assert.match(effortRes.events[0]?.summaryZh ?? '', /表现接近 Gemini 4 Neon \(Low\)/);
});

test('T6 routing read state: confirmation-anchored event keys, late-confirmed drift stays unread, PreferencesStore persistence & macOS inheritance', () => {
  const baseTs = Date.parse('2026-12-10T00:00:00Z');
  const t1 = Date.parse('2026-12-12T10:00:00Z');
  const t2 = Date.parse('2026-12-12T10:10:00Z');
  const makeRec = (
    cid: string,
    tsMs: number,
    model: string,
    outputTokens: number,
    thinkingTokens: number,
    tps: number,
    ttftMs: number,
  ): TranscriptRecord => ({
    conversationId: cid,
    timestampMs: tsMs,
    model,
    inputTokens: 2000,
    cacheReadTokens: 48000,
    outputTokens,
    thinkingTokens,
    streamingMs: Math.round((outputTokens / tps) * 1000),
    ttftMs,
  });

  const hist: TranscriptRecord[] = [];
  for (let i = 0; i < 25; i += 1) {
    hist.push(makeRec('hist-neon', baseTs + i * 60_000, 'gemini-4-neon-xhigh', 400, 200, 180, 6000));
  }
  const idx = buildModelBaselineIndex(hist, t2 + 3600_000, undefined, KNOWN_MODEL_ENUMS);

  // Reproduce Finding 1: user acknowledges a hard anomaly occurring between turn 2 and turn 3 of a drift run.
  // Drift turns are at t2, t2+30s, t2+90s; hard anomaly is at t2+60s (after turn 2, before turn 3 confirms drift).
  const driftTurn1 = makeRec('sess-mix', t2, 'gemini-4-neon-xhigh', 500, 35, 420, 2000);
  const driftTurn2 = makeRec('sess-mix', t2 + 30_000, 'gemini-4-neon-xhigh', 500, 35, 420, 2000);
  const driftTurn3 = makeRec('sess-mix', t2 + 90_000, 'gemini-4-neon-xhigh', 500, 35, 420, 2000);
  const recHardEarly = makeRec('sess-mix', t1, 'gemini-4-neon-xhigh', 300, 0, 180, 6000);
  const evMap = new Map<string, TurnTelemetryEvidence>();
  evMap.set(turnEvidenceKey(recHardEarly), {
    matchConfidence: 'exact_unique',
    nominalModel: 'gemini-4-neon-xhigh',
    thinkingState: 'explicit_zero',
    thinkingTokens: 0,
  });
  for (const r of [driftTurn1, driftTurn2, driftTurn3]) {
    evMap.set(turnEvidenceKey(r), {
      matchConfidence: 'exact_unique',
      nominalModel: 'gemini-4-neon-xhigh',
      thinkingState: 'positive',
      thinkingTokens: r.thinkingTokens,
    });
  }

  // Before turn 3 arrives, only hard anomaly exists; user acknowledges it
  const beforeTurn3 = analyzeSessionRouting({
    conversationId: 'sess-mix',
    records: [recHardEarly, driftTurn1, driftTurn2],
    evidenceByKey: evMap,
    baselineIndex: idx,
    knownEnums: KNOWN_MODEL_ENUMS,
  });
  assert.equal(beforeTurn3.events.length, 1);
  const hardKey = routingEventKey('sess-mix', beforeTurn3.events[0]!);
  assert.deepEqual(beforeTurn3.health.anomalyEventKeys, [hardKey]);

  // Turn 3 arrives -> drift is now confirmed with anchor at turn 3 (t2 + 90s)
  const afterTurn3 = analyzeSessionRouting({
    conversationId: 'sess-mix',
    records: [recHardEarly, driftTurn1, driftTurn2, driftTurn3],
    evidenceByKey: evMap,
    baselineIndex: idx,
    knownEnums: KNOWN_MODEL_ENUMS,
  });
  assert.equal(afterTurn3.health.status, 'hard');
  assert.equal(afterTurn3.health.hardCount, 1);
  assert.equal(afterTurn3.health.suspectedCount, 1);
  const driftEv = afterTurn3.events.find((e) => e.kind === 'telemetry_drift')!;
  assert.equal(driftEv.anchorTimestampMs, t2 + 90_000);
  const driftKey = routingEventKey('sess-mix', driftEv);

  // Extending the same drift run with a 4th turn keeps the exact same stable anchor & eventKey
  const driftTurn4 = makeRec('sess-mix', t2 + 120_000, 'gemini-4-neon-xhigh', 500, 35, 420, 2000);
  evMap.set(turnEvidenceKey(driftTurn4), {
    matchConfidence: 'exact_unique',
    nominalModel: 'gemini-4-neon-xhigh',
    thinkingState: 'positive',
    thinkingTokens: driftTurn4.thinkingTokens,
  });
  const afterTurn4 = analyzeSessionRouting({
    conversationId: 'sess-mix',
    records: [recHardEarly, driftTurn1, driftTurn2, driftTurn3, driftTurn4],
    evidenceByKey: evMap,
    baselineIndex: idx,
    knownEnums: KNOWN_MODEL_ENUMS,
  });
  const extendedDriftEv = afterTurn4.events.find((e) => e.kind === 'telemetry_drift')!;
  assert.equal(routingEventKey('sess-mix', extendedDriftEv), driftKey);

  // With only hardKey acknowledged, newly confirmed drift stays unread (and raw totals stay intact)
  const afterHardRead = applySessionRoutingReadKeys('sess-mix', afterTurn3, new Set([hardKey]));
  assert.equal(afterHardRead.status, 'hard');
  assert.equal(afterHardRead.hardCount, 1);
  assert.equal(afterHardRead.unreadStatus, 'suspected');
  assert.equal(afterHardRead.unreadHardCount, 0);
  assert.equal(afterHardRead.unreadSuspectedCount, 1);
  assert.equal(afterHardRead.unreadLatestAnomaly?.kind, 'telemetry_drift');
  assert.deepEqual(afterHardRead.unreadEventKeys, [driftKey]);

  // Acknowledging driftKey as well marks everything read (even when extended to 4 turns)
  const afterBothRead = applySessionRoutingReadKeys('sess-mix', afterTurn4, new Set([hardKey, driftKey]));
  assert.equal(afterBothRead.unreadStatus, 'ok');
  assert.equal(afterBothRead.unreadHardCount, 0);
  assert.equal(afterBothRead.unreadSuspectedCount, 0);
  assert.deepEqual(afterBothRead.unreadEventKeys, []);

  // PreferencesStore persistence, prototype guard, 300-entry cap, and macOS readEventKeys inheritance
  const tmp = fs.mkdtempSync(path.join(os.tmpdir(), 'aum-routing-read-'));
  try {
    const now = new Date('2026-12-12T12:00:00Z');
    const prefsPath = path.join(tmp, 'preferences.json');
    const parsedMac = parseMacAppDefaultsObject({
      'routing.readEventKeys': { [hardKey]: Math.floor(now.getTime() / 1000) - 60 },
    });
    assert.ok(parsedMac?.routingReadEventKeys?.[hardKey]);

    const store = new PreferencesStore(prefsPath, {
      platform: 'darwin',
      macDefaultsReader: () => parsedMac,
    });
    let prefs = store.update({ markRoutingReadKeys: [driftKey, '__proto__'] }, now);
    assert.ok(prefs.routingReadEventKeys?.includes(driftKey));
    assert.ok(prefs.routingReadEventKeys?.includes(hardKey));
    assert.equal(prefs.routingReadEventKeys?.includes('__proto__'), false);

    // Reload from disk preserves persisted keys and merges macOS keys
    const reloaded = new PreferencesStore(prefsPath, {
      platform: 'darwin',
      macDefaultsReader: () => parsedMac,
    }).load(now);
    assert.ok(reloaded.routingReadEventKeys?.includes(driftKey));
    assert.ok(reloaded.routingReadEventKeys?.includes(hardKey));

    // Cap at 300 entries keeping the newest acknowledgements
    for (let i = 0; i < 310; i += 1) {
      store.update(
        { markRoutingReadKeys: [`v1|cap-${i}|telemetry_drift|${baseTs + i * 1000}|gemini-4-neon:xhigh`] },
        new Date(now.getTime() + (i + 1) * 1000),
      );
    }
    const cappedKeys = store.load(new Date(now.getTime() + 320_000)).routingReadEventKeys ?? [];
    assert.equal(cappedKeys.length, 300);
    assert.equal(cappedKeys.includes(`v1|cap-0|telemetry_drift|${baseTs}|gemini-4-neon:xhigh`), false);
    assert.equal(
      cappedKeys.includes(`v1|cap-309|telemetry_drift|${baseTs + 309_000}|gemini-4-neon:xhigh`),
      true,
    );
  } finally {
    fs.rmSync(tmp, { recursive: true, force: true });
  }
});

test('T7 short streamingMs (< 1000ms) is excluded from TPS baseline so burst inflation cannot mask genuine drift', () => {
  const baseTs = Date.parse('2026-12-10T00:00:00Z');
  const eventTs = Date.parse('2026-12-12T10:00:00Z');

  const hist: TranscriptRecord[] = [];
  for (let i = 0; i < 25; i += 1) {
    const t = baseTs + i * 120_000;
    hist.push({
      conversationId: 'h-clean',
      timestampMs: t,
      model: 'gemini-4-neon-xhigh',
      inputTokens: 2000,
      cacheReadTokens: 48_000,
      outputTokens: 400,
      thinkingTokens: 200,
      ttftMs: 5000,
      streamingMs: 2000, // 200 tok/s
    });
    hist.push({
      conversationId: 'h-short-burst',
      timestampMs: t + 30_000,
      model: 'gemini-4-neon-xhigh',
      inputTokens: 2000,
      cacheReadTokens: 48_000,
      outputTokens: 300,
      thinkingTokens: 150,
      ttftMs: 5000,
      streamingMs: 500, // 600 tok/s short-stream burst -> must be excluded from TPS baseline
    });
  }

  const idx = buildModelBaselineIndex(hist, eventTs + 3600_000, undefined, KNOWN_MODEL_ENUMS);
  const queried = idx.query('gemini-4-neon:xhigh', 's-tps-only', eventTs);
  assert.equal(queried.tpsCount, 25);
  assert.equal(queried.tpsP75, 200);
  assert.equal(queried.thinkCount, 50);

  const driftTurns: TranscriptRecord[] = [0, 30_000, 60_000].map((off) => ({
    conversationId: 's-tps-only',
    timestampMs: eventTs + off,
    model: 'gemini-4-neon-xhigh',
    inputTokens: 2000,
    cacheReadTokens: 48_000,
    outputTokens: 400,
    thinkingTokens: 28,
    ttftMs: 4900,
    streamingMs: 1111, // ~360 tok/s > 200 * 1.35 = 270
  }));
  const res = analyzeSessionRouting({
    conversationId: 's-tps-only',
    records: driftTurns,
    baselineIndex: idx,
    knownEnums: KNOWN_MODEL_ENUMS,
  });
  assert.equal(res.events.length, 1);
  assert.equal(res.events[0]?.kind, 'telemetry_drift');
});
