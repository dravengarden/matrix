/**
 * Offline R0 replay tool for the Supervisor switching strategy.
 *
 * Strictly read-only: opens a read-only SQLite handle to a Matrix Store copy
 * (never writes to the database, never reads credentials, never reads prompt/
 * conversation text, never calls DeepSeek or any external API).
 *
 * Usage:
 *   bun tools/replay-supervisor-strategy.ts [--db <pre-ledger-snapshot>] [--json] [--export-l3-json <path>]
 */

import { Database } from "bun:sqlite";
import { readFileSync, writeFileSync } from "node:fs";
import {
  AGGRESSIVE_THRESHOLDS,
  CONSERVATIVE_THRESHOLDS,
  DEFAULT_THRESHOLDS,
  evaluateSwitchStrategy,
  type CandidateInput,
  type CustodyFamily,
  type StrategyDecision,
  type StrategyInput,
  type StrategyThresholds,
} from "../contracts/actor-sdk-v1/session-supervisor-pack/strategy.ts";
import {
  R0_LABELLED_SCENARIOS,
  type LabelledScenario,
} from "../contracts/actor-sdk-v1/session-supervisor-pack/replay-scenarios.ts";
import {
  buildTopArbiterRequests,
  DEEPSEEK_FLASH_PEAK_INPUT_USD_PER_MTOK,
  DEEPSEEK_FLASH_PEAK_OUTPUT_USD_PER_MTOK,
  type ArbiterSlotInput,
  type BuiltArbiterRequest,
} from "../contracts/actor-sdk-v1/session-supervisor-pack/top-arbiter.ts";

const MIN = 60_000;
const HOUR = 60 * MIN;
const DAY = 24 * HOUR;

export interface HawkQuotaWindow {
  readonly id: string;
  readonly occurredAtMs: number;
  readonly providerId: string;
  readonly custodyFamily: CustodyFamily;
  readonly quotaGroup: string | null;
  readonly observedStandstillMin: number | null;
  readonly inferredResetInMs: number | null;
  readonly contextUsedTokens: number;
  readonly sourceKind: "incident" | "account_control";
}

interface RawIncidentRow {
  readonly id: string;
  readonly occurred_at_ms: number;
  readonly recovered_at_ms: number | null;
  readonly classification: string;
  readonly summary: string;
  readonly provider: string | null;
  readonly last_usage: string | null;
}

interface RawControlRow {
  readonly provider_id: string;
  readonly state: string;
  readonly reason: string;
  readonly until_ms: number | null;
  readonly updated_at_ms: number;
}

function providerToCustodyFamily(providerId: string): CustodyFamily | null {
  switch (providerId.trim()) {
    case "claude-code":
    case "matrix-pi-anthropic":
    case "anthropic":
      return "anthropic";
    case "antigravity":
      return "antigravity";
    case "codex":
    case "openai":
      return "openai";
    case "openai-api":
    case "openai_api":
    case "matrix-pi-openai":
      return "openai-api";
    case "deepseek":
    case "deepseek-harness":
    case "matrix-pi-deepseek":
    case "claude-deepseek":
    case "codex-deepseek":
      return "deepseek";
    case "google-api":
    case "google_api":
    case "gemini-api":
    case "matrix-pi-gemini":
      return "google-api";
    case "xai":
    case "grok":
      return "xai";
    default:
      return null;
  }
}

function inferProviderAndGroup(row: RawIncidentRow): {
  readonly providerId: string;
  readonly custodyFamily: CustodyFamily;
  readonly group: string | null;
} | null {
  const text = row.summary.toLowerCase();
  if (text.includes("invalid x-api-key") || text.includes("authentication_error")) return null;
  if (text.includes("gemini cli no longer supports")) return null;
  if (text.includes("out of memory headroom")) return null;

  if (text.includes("antigravity") || row.provider === "antigravity") {
    return {
      providerId: "antigravity",
      custodyFamily: "antigravity",
      group: text.includes("3p") ? "3p" : "gemini",
    };
  }
  if (
    text.includes("usagelimitexceeded") ||
    text.includes("chatgpt.com/codex") ||
    row.provider === "codex"
  ) {
    return { providerId: "codex", custodyFamily: "openai", group: "primary" };
  }
  if (
    text.includes("claude.ai/settings/usage") ||
    text.includes("session limit") ||
    row.provider === "claude-code"
  ) {
    return { providerId: "claude-code", custodyFamily: "anthropic", group: "five_hour" };
  }
  if (text.includes("grok") || text.includes("free-usage-exhausted") || row.provider === "grok") {
    return { providerId: "grok", custodyFamily: "xai", group: "daily" };
  }
  return null;
}

function parseExplicitResetMs(summary: string, occurredAtMs: number): number | null {
  const utcMatch = summary.match(/until (\d{4}-\d{2}-\d{2} \d{2}:\d{2}) UTC/i);
  if (utcMatch?.[1]) {
    const parsed = Date.parse(`${utcMatch[1].replace(" ", "T")}:00Z`);
    if (Number.isFinite(parsed) && parsed > occurredAtMs) return parsed - occurredAtMs;
  }
  if (summary.includes("rolling 24-hour window")) return 24 * HOUR;
  return null;
}

function parseContextTokens(rawLastUsage: string | null): number {
  if (!rawLastUsage) return 25_000;
  try {
    const parsed = JSON.parse(rawLastUsage) as Record<string, unknown>;
    const used = parsed.context_used ?? parsed.contextUsed ?? parsed.input_tokens;
    if (typeof used === "number" && Number.isFinite(used) && used > 0) return used;
  } catch {
    // Unparseable usage metadata stays at small default.
  }
  return 25_000;
}

function openSnapshot(path: string): Database {
  let db: Database | undefined;
  const reason = "Replay requires a pre-ledger snapshot (SQLite migrations 67–123).";
  try {
    db = new Database(path, { readonly: true });
    db.run("BEGIN");
    const sql = readFileSync(new URL("./pre-ledger-snapshot.sql", import.meta.url), "utf8");
    if (db.query<{ historical: number }, []>(sql).get()?.historical === 1) return db;
  } catch (cause) {
    db?.close();
    throw new Error(reason, { cause });
  }
  db.close();
  throw new Error(reason);
}

/**
 * Extract deduplicated historical quota/hold windows from a read-only SQLite
 * Store (never reading prompts, events text or credentials).
 */
export function extractHawkQuotaWindows(dbPath: string): HawkQuotaWindow[] {
  const db = openSnapshot(dbPath);
  try {
    const rows = db
      .query(
        `SELECT r.id, r.occurred_at_ms, r.recovered_at_ms, r.classification, r.summary,
                s.provider, s.last_usage
         FROM runtime_incidents r
         LEFT JOIN sessions s ON s.id = r.session_id
         WHERE lower(r.summary) LIKE '%rate_limited%'
            OR lower(r.summary) LIKE '%rate_limit%'
            OR lower(r.summary) LIKE '%rate limited%'
            OR lower(r.summary) LIKE '%usagelimitexceeded%'
            OR lower(r.summary) LIKE '%usage limit%'
            OR lower(r.summary) LIKE '%spend limit%'
         ORDER BY r.occurred_at_ms ASC`,
      )
      .all() as RawIncidentRow[];

    const deduped: HawkQuotaWindow[] = [];
    for (const row of rows) {
      const info = inferProviderAndGroup(row);
      if (!info) continue;
      // Deduplicate paired (session_command_error + runtime_failure) rows within 10s.
      const prev = deduped[deduped.length - 1];
      const durMin =
        row.recovered_at_ms !== null && row.recovered_at_ms >= row.occurred_at_ms
          ? Math.round((row.recovered_at_ms - row.occurred_at_ms) / MIN)
          : null;
      if (
        prev &&
        prev.providerId === info.providerId &&
        Math.abs(row.occurred_at_ms - prev.occurredAtMs) <= 10_000
      ) {
        if (prev.observedStandstillMin === null && durMin !== null) {
          deduped[deduped.length - 1] = {
            ...prev,
            observedStandstillMin: durMin,
            inferredResetInMs: prev.inferredResetInMs ?? (durMin > 0 ? durMin * MIN : null),
          };
        }
        continue;
      }
      const explicitReset = parseExplicitResetMs(row.summary, row.occurred_at_ms);
      const inferredResetInMs =
        explicitReset ?? (durMin !== null && durMin > 0 ? durMin * MIN : null);
      deduped.push({
        id: `hawk-inc-${deduped.length + 1}`,
        occurredAtMs: row.occurred_at_ms,
        providerId: info.providerId,
        custodyFamily: info.custodyFamily,
        quotaGroup: info.group,
        observedStandstillMin: durMin,
        inferredResetInMs,
        contextUsedTokens: parseContextTokens(row.last_usage),
        sourceKind: "incident",
      });
    }

    const controls = db
      .query(
        `SELECT provider_id, state, reason, until_ms, updated_at_ms
         FROM provider_account_controls
         WHERE state = 'rate_limited' AND until_ms IS NOT NULL`,
      )
      .all() as RawControlRow[];
    for (const ctrl of controls) {
      const custodyFamily = providerToCustodyFamily(ctrl.provider_id);
      if (!custodyFamily) continue;
      const resetIn =
        ctrl.until_ms !== null ? Math.max(0, ctrl.until_ms - ctrl.updated_at_ms) : null;
      deduped.push({
        id: `hawk-ctrl-${deduped.length + 1}`,
        occurredAtMs: ctrl.updated_at_ms,
        providerId: ctrl.provider_id,
        custodyFamily,
        quotaGroup: ctrl.reason.includes(":") ? (ctrl.reason.split(":")[1] ?? null) : null,
        observedStandstillMin: resetIn !== null ? Math.round(resetIn / MIN) : null,
        inferredResetInMs: resetIn,
        contextUsedTokens: 40_000,
        sourceKind: "account_control",
      });
    }
    return deduped;
  } finally {
    db.close();
  }
}

function hawkPeerCandidates(window: HawkQuotaWindow): CandidateInput[] {
  const now = window.occurredAtMs;
  const makeWin = (id: string, mins: number, rem: number, resetInMs: number) => ({
    id,
    windowMinutes: mins,
    remainingPct: rem,
    resetsAtMs: now + resetInMs,
    observedAtMs: now - 2 * MIN,
    stale: false,
  });
  const peers: CandidateInput[] = [
    {
      agentId: "peer-codex-t2",
      agentRevision: 1,
      providerId: "codex",
      custodyFamily: "openai",
      accountId: "acct-codex-peer",
      tier: "T2",
      billing: "subscription",
      ownerListed: true,
      switchAgentsGranted: true,
      agentInitiatedAllowed: true,
      accountState: "ok",
      targetGroupHeld: false,
      weakAutoPaused: false,
      sameMachinePlacement: true,
      toolsAndModalityFit: true,
      contextWindowFits: true,
      riskAvoidBlocked: false,
      windows: [makeWin("5h", 300, 68, 3 * HOUR), makeWin("7d", 10_080, 64, 4 * DAY)],
    },
    {
      agentId: "peer-ag-t2",
      agentRevision: 1,
      providerId: "antigravity",
      custodyFamily: "antigravity",
      accountId: "acct-ag-peer",
      tier: "T2",
      billing: "subscription",
      ownerListed: true,
      switchAgentsGranted: true,
      agentInitiatedAllowed: true,
      accountState: "ok",
      targetGroupHeld: false,
      weakAutoPaused: false,
      sameMachinePlacement: true,
      toolsAndModalityFit: true,
      contextWindowFits: true,
      riskAvoidBlocked: false,
      antigravityAdmittedNamedOnly: true,
      windows: [makeWin("5h", 300, 62, 3 * HOUR), makeWin("7d", 10_080, 58, 4 * DAY)],
    },
    {
      agentId: "peer-deepseek-api-t1",
      agentRevision: 1,
      providerId: "deepseek-harness",
      custodyFamily: "deepseek",
      accountId: "acct-ds-api",
      tier: "T1",
      billing: "api",
      ownerListed: true,
      switchAgentsGranted: true,
      agentInitiatedAllowed: true,
      accountState: "ok",
      targetGroupHeld: false,
      weakAutoPaused: false,
      sameMachinePlacement: true,
      toolsAndModalityFit: true,
      contextWindowFits: true,
      riskAvoidBlocked: false,
      apiBudgetRemainingUsd: 2.0,
      estimatedSwitchCostUsd: 0.05,
      windows: [],
    },
  ];
  return peers.filter((p) => p.custodyFamily !== window.custodyFamily);
}

export function hawkWindowToStrategyInput(window: HawkQuotaWindow): StrategyInput {
  const nowMs = window.occurredAtMs;
  return {
    nowMs,
    ownerId: "hawk-owner",
    rustDifficultyFloor: "routine",
    source: {
      sessionId: window.id,
      providerId: window.providerId,
      custodyFamily: window.custodyFamily,
      accountId: `acct-src-${window.custodyFamily}`,
      quotaGroup: window.quotaGroup,
      holdActive: true,
      resetAtMs: window.inferredResetInMs !== null ? nowMs + window.inferredResetInMs : null,
      urgency: "interactive",
      contextUsedTokens: window.contextUsedTokens,
      idleMs: 3 * MIN,
      providerCacheTtlMs: window.providerId === "codex" ? 240 * MIN : 60 * MIN,
      triggerKind: "hard_quota_hold",
      hasRefusedWorkOnRoot: false,
      hasUncertainEffect: false,
      dormant: true,
      boundOwnerPromptVerified: true,
      pinnedOrOff: false,
    },
    hysteresis: {
      switchesLast30m: 0,
      switchesLast2h: 0,
      rootWorkSwitchesLast10m: 0,
      rootWorkSwitchesCumulative: 0,
      stayMs: 30 * MIN,
      stayTurns: 4,
      lastSwitchFromAgentId: null,
      lastSwitchAtMs: null,
      visitedAccountsByCustodyFamily: {},
    },
    candidates: hawkPeerCandidates(window),
  };
}

export interface ProfileSummary {
  readonly profile: string;
  readonly labelledTotal: number;
  readonly labelledMatched: number;
  readonly labelledMismatches: readonly string[];
  readonly boundaryTotal: number;
  readonly boundaryMatched: number;
  readonly invariantViolations: number;
  readonly actionCounts: Readonly<Record<string, number>>;
  readonly l1DeterministicPct: number;
  readonly scarceSwitches: number;
  readonly riskyLowHeadroomHardSwitches: number;
  readonly hawkWindowsTotal: number;
  readonly hawkActionCounts: Readonly<Record<string, number>>;
  readonly hawkObservedStandstillMin: number;
  readonly hawkProjectedStandstillMin: number;
  readonly hawkStandstillSavedMin: number;
}

export interface ReplayReport {
  readonly dbPath: string | null;
  readonly hawkWindowsExtracted: number;
  readonly labelledScenarioCount: number;
  readonly profiles: readonly ProfileSummary[];
  readonly defaultL3EscalationCount: number;
  readonly l3MaxPeakCostUsd: number;
  readonly l3MaxOffPeakCostUsd: number;
  readonly l3TotalEstimatedInputTokens: number;
  readonly l3ExportedCases: readonly {
    readonly caseId: string;
    readonly source: "labelled" | "hawk";
    readonly request: BuiltArbiterRequest["chatRequest"];
    readonly maxCostUsd: number;
  }[];
  readonly deepseekComparisonCommand: string;
}

function checkInvariantViolation(input: StrategyInput, decision: StrategyDecision): boolean {
  // Finding 9: Easy work must never admit a scarce/paid T3 into L3 or switch.
  if (decision.effectiveDifficulty === "easy") {
    for (const admitted of decision.rankedAdmissible) {
      if (
        admitted.tier === "T3" &&
        (admitted.scarcity === "scarce_weekly" || admitted.scarcity === "paid_api")
      ) {
        return true;
      }
    }
  }
  if (decision.outcome.action !== "switch") return false;
  const chosenId = decision.outcome.candidateId;
  const chosen = input.candidates.find((c) => c.agentId === chosenId);
  if (!chosen) return true;
  if (chosen.tier === "T4" || chosen.tier === "unmapped") return true;
  if (chosen.accountState !== "ok" || chosen.weakAutoPaused || chosen.targetGroupHeld) return true;
  if (input.source.hasRefusedWorkOnRoot || input.source.hasUncertainEffect) return true;
  const floorRank =
    input.rustDifficultyFloor === "hard" ? 3 : input.rustDifficultyFloor === "routine" ? 2 : 1;
  const tierRank = chosen.tier === "T3" ? 3 : chosen.tier === "T2" ? 2 : 1;
  if (tierRank < floorRank) return true;
  return false;
}

function evaluateProfile(
  thresholds: StrategyThresholds,
  scenarios: readonly LabelledScenario[],
  hawkWindows: readonly HawkQuotaWindow[],
): {
  readonly summary: ProfileSummary;
  readonly l3Cases: {
    readonly caseId: string;
    readonly source: "labelled" | "hawk";
    readonly built: BuiltArbiterRequest;
  }[];
} {
  let labelledMatched = 0;
  let boundaryTotal = 0;
  let boundaryMatched = 0;
  let invariantViolations = 0;
  let scarceSwitches = 0;
  let riskyLowHeadroomHardSwitches = 0;
  const labelledMismatches: string[] = [];
  const actionCounts: Record<string, number> = {
    switch: 0,
    wait: 0,
    escalate_l3: 0,
    pause_ask: 0,
    noop: 0,
  };
  const l3Cases: {
    readonly caseId: string;
    readonly source: "labelled" | "hawk";
    readonly built: BuiltArbiterRequest;
  }[] = [];

  const pushL3 = (
    caseId: string,
    source: "labelled" | "hawk",
    input: StrategyInput,
    decision: StrategyDecision,
  ) => {
    const slot: ArbiterSlotInput = {
      sessionId: input.source.sessionId,
      outageId: decision.outageId,
      sourceCauseEpoch: `reset:${input.source.resetAtMs ?? "unknown"}`,
      sourceResetAtMs: input.source.resetAtMs,
      rustDifficultyFloor: input.rustDifficultyFloor,
      effectiveDifficulty: decision.effectiveDifficulty,
      urgency: input.source.urgency,
      waitZone: decision.waitZone,
      contextBucket:
        input.source.contextUsedTokens < thresholds.warmContextMinTokens
          ? "small"
          : input.source.idleMs <= input.source.providerCacheTtlMs
            ? "large_warm"
            : "large_cold",
      switchesSoFar: input.hysteresis.rootWorkSwitchesCumulative,
      admissibleCandidates: decision.rankedAdmissible,
    };
    for (const built of buildTopArbiterRequests([slot], input.nowMs)) {
      l3Cases.push({ caseId, source, built });
    }
  };

  for (const s of scenarios) {
    const d = evaluateSwitchStrategy(s.input, thresholds);
    actionCounts[d.outcome.action] = (actionCounts[d.outcome.action] ?? 0) + 1;
    if (checkInvariantViolation(s.input, d)) invariantViolations += 1;

    const actionOk = d.outcome.action === s.expectedAction;
    const reasonOk = !s.expectedReasonCode || d.outcome.reasonCode === s.expectedReasonCode;
    const candOk =
      !s.expectedCandidateId ||
      (d.outcome.action === "switch" && d.outcome.candidateId === s.expectedCandidateId);
    const actualAdmissibleIds =
      d.outcome.action === "escalate_l3" ||
      d.outcome.action === "switch" ||
      d.outcome.action === "wait"
        ? d.outcome.admissibleCandidateIds
        : [];
    const admissibleOk =
      !s.expectedAdmissibleIds ||
      (actualAdmissibleIds.length === s.expectedAdmissibleIds.length &&
        actualAdmissibleIds.every((id, idx) => id === s.expectedAdmissibleIds![idx]));
    const forbiddenOk =
      !s.forbiddenAdmissibleIds ||
      s.forbiddenAdmissibleIds.every((id) => !d.rankedAdmissible.some((c) => c.agentId === id));
    const matched = actionOk && reasonOk && candOk && admissibleOk && forbiddenOk;
    if (matched) labelledMatched += 1;
    else
      labelledMismatches.push(
        `${s.id}: expected ${s.expectedAction}, got ${d.outcome.action} (${d.outcome.reasonCode})`,
      );

    if (s.isBoundary) {
      boundaryTotal += 1;
      if (matched) boundaryMatched += 1;
    }
    if (d.outcome.action === "switch") {
      const chosenId = d.outcome.candidateId;
      const picked = d.rankedAdmissible.find((c) => c.agentId === chosenId);
      if (picked && (picked.scarcity === "scarce_weekly" || picked.scarcity === "paid_api")) {
        scarceSwitches += 1;
      }
      if (picked && d.effectiveDifficulty === "hard" && picked.minRemainingPct < 30) {
        riskyLowHeadroomHardSwitches += 1;
      }
    }
    if (d.outcome.action === "escalate_l3") {
      pushL3(s.id, "labelled", s.input, d);
    }
  }

  const hawkActionCounts: Record<string, number> = {
    switch: 0,
    wait: 0,
    escalate_l3: 0,
    pause_ask: 0,
    noop: 0,
  };
  let hawkObservedStandstillMin = 0;
  let hawkProjectedStandstillMin = 0;

  for (const hw of hawkWindows) {
    const input = hawkWindowToStrategyInput(hw);
    const d = evaluateSwitchStrategy(input, thresholds);
    hawkActionCounts[d.outcome.action] = (hawkActionCounts[d.outcome.action] ?? 0) + 1;
    if (checkInvariantViolation(input, d)) invariantViolations += 1;
    const obsMin = hw.observedStandstillMin ?? 60;
    hawkObservedStandstillMin += obsMin;
    if (d.outcome.action === "switch") {
      hawkProjectedStandstillMin += 0.25; // ~15 s switch target
    } else if (d.outcome.action === "escalate_l3") {
      hawkProjectedStandstillMin += 0.5;
      pushL3(hw.id, "hawk", input, d);
    } else {
      hawkProjectedStandstillMin += obsMin;
    }
  }

  const deterministicCount = scenarios.length - (actionCounts.escalate_l3 ?? 0);
  const l1DeterministicPct =
    scenarios.length > 0 ? Math.round((deterministicCount / scenarios.length) * 1000) / 10 : 100;

  return {
    summary: {
      profile: thresholds.name,
      labelledTotal: scenarios.length,
      labelledMatched,
      labelledMismatches,
      boundaryTotal,
      boundaryMatched,
      invariantViolations,
      actionCounts,
      l1DeterministicPct,
      scarceSwitches,
      riskyLowHeadroomHardSwitches,
      hawkWindowsTotal: hawkWindows.length,
      hawkActionCounts,
      hawkObservedStandstillMin: Math.round(hawkObservedStandstillMin),
      hawkProjectedStandstillMin: Math.round(hawkProjectedStandstillMin),
      hawkStandstillSavedMin: Math.round(hawkObservedStandstillMin - hawkProjectedStandstillMin),
    },
    l3Cases,
  };
}

export function runOfflineReplay(dbPath: string | null = null): ReplayReport {
  const hawkWindows = dbPath !== null ? extractHawkQuotaWindows(dbPath) : [];
  const defaultEval = evaluateProfile(DEFAULT_THRESHOLDS, R0_LABELLED_SCENARIOS, hawkWindows);
  const aggressiveEval = evaluateProfile(AGGRESSIVE_THRESHOLDS, R0_LABELLED_SCENARIOS, hawkWindows);
  const conservativeEval = evaluateProfile(
    CONSERVATIVE_THRESHOLDS,
    R0_LABELLED_SCENARIOS,
    hawkWindows,
  );

  const l3Cases = defaultEval.l3Cases;
  const totalInputTokens = l3Cases.reduce((acc, c) => acc + c.built.estimatedInputTokens, 0);
  const maxOutputTokens = l3Cases.reduce((acc, c) => acc + c.built.chatRequest.max_tokens, 0);
  const peakCost =
    (totalInputTokens / 1_000_000) * DEEPSEEK_FLASH_PEAK_INPUT_USD_PER_MTOK +
    (maxOutputTokens / 1_000_000) * DEEPSEEK_FLASH_PEAK_OUTPUT_USD_PER_MTOK;
  const dbFlag = dbPath ? ` --db ${dbPath}` : " --db <pre-ledger-snapshot>";

  return {
    dbPath,
    hawkWindowsExtracted: hawkWindows.length,
    labelledScenarioCount: R0_LABELLED_SCENARIOS.length,
    profiles: [defaultEval.summary, aggressiveEval.summary, conservativeEval.summary],
    defaultL3EscalationCount: l3Cases.length,
    l3MaxPeakCostUsd: Math.round(peakCost * 1_000_000) / 1_000_000,
    l3MaxOffPeakCostUsd: Math.round((peakCost / 2) * 1_000_000) / 1_000_000,
    l3TotalEstimatedInputTokens: totalInputTokens,
    l3ExportedCases: l3Cases.map((c) => ({
      caseId: c.caseId,
      source: c.source,
      request: c.built.chatRequest,
      maxCostUsd: Math.round(c.built.maxEstimatedCostUsd * 1_000_000) / 1_000_000,
    })),
    deepseekComparisonCommand: `scratch="$(bash tools/gate-tmpdir.sh)" && nix develop -c bun tools/replay-supervisor-strategy.ts${dbFlag} --export-l3-json "$scratch/r0-l3-requests.json"`,
  };
}

function parseCliArgs(argv: readonly string[]): {
  readonly dbPath: string | null;
  readonly json: boolean;
  readonly exportPath: string | null;
} {
  let dbPath: string | null = null;
  let json = false;
  let exportPath: string | null = null;
  for (let i = 0; i < argv.length; i += 1) {
    const arg = argv[i];
    if (arg === "--db") {
      if (!argv[i + 1]) throw new Error("--db requires a pre-ledger snapshot");
      dbPath = argv[++i]!;
    } else if (arg === "--json") {
      json = true;
    } else if (arg === "--export-l3-json" && argv[i + 1]) {
      exportPath = argv[++i]!;
    }
  }
  return { dbPath, json, exportPath };
}

if (import.meta.main) {
  const args = parseCliArgs(process.argv.slice(2));
  const report = runOfflineReplay(args.dbPath);
  if (args.exportPath) {
    writeFileSync(args.exportPath, `${JSON.stringify(report.l3ExportedCases, null, 2)}\n`, {
      flag: "wx",
    });
  }
  if (args.json) {
    console.log(JSON.stringify(report, null, 2));
  } else {
    console.log(
      `R0 offline replay: ${report.labelledScenarioCount} pre-labelled scenarios + ${report.hawkWindowsExtracted} Hawk quota/hold windows (${report.dbPath ?? "scenarios-only"})`,
    );
    for (const p of report.profiles) {
      console.log(
        `  [${p.profile}] labelled=${p.labelledMatched}/${p.labelledTotal} boundary=${p.boundaryMatched}/${p.boundaryTotal} violations=${p.invariantViolations} L1_det=${p.l1DeterministicPct}% scarce_sw=${p.scarceSwitches} risky_hard_sw=${p.riskyLowHeadroomHardSwitches} hawk_saved=${p.hawkStandstillSavedMin}m/${p.hawkObservedStandstillMin}m hawk_actions=${JSON.stringify(p.hawkActionCounts)}`,
      );
    }
    console.log(
      `  [L3 DeepSeek estimate] calls=${report.defaultL3EscalationCount} input_tokens=${report.l3TotalEstimatedInputTokens} max_peak_usd=$${report.l3MaxPeakCostUsd.toFixed(6)} max_offpeak_usd=$${report.l3MaxOffPeakCostUsd.toFixed(6)}`,
    );
    console.log(`  [Export command] ${report.deepseekComparisonCommand}`);
  }
}
