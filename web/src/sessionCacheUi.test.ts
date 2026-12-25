import { contextRolloverCaption, type ContextRolloverView } from "./ContextRolloverSettings";
import { test } from "bun:test";
import { assert, assertEquals } from "../../tools/test-assert.ts";
import { baseResponse, makeTurn } from "./sessionCacheMetrics.fixture";
import {
  aggregateProviderCacheShare,
  buildTurnSparklineBars,
  deriveCacheGlanceCue,
  deriveCacheWindowState,
  deriveSessionCacheStrategyBadge,
  formatKeepaliveRuntimeMeta,
  formatTelemetryBadge,
} from "./sessionCacheUi";

test("strategy badge distinguishes default idle renewal, expiry, retained keepalive, host policy, and canary", () => {
  const warm = deriveSessionCacheStrategyBadge(baseResponse());
  assertEquals(warm.label, "Idle renewal · 1h");
  assertEquals(warm.tone, "success");
  assertEquals(warm.paid, false);
  assertEquals(warm.provenance, "Inherited from Provider default");
  assertEquals(warm.canJumpToDefaults, true);

  const expired = deriveSessionCacheStrategyBadge(
    baseResponse({
      strategy: {
        ...baseResponse().strategy,
        rollover: { ...baseResponse().strategy.rollover, due: true, inherited: false },
      },
    }),
  );
  assertEquals(expired.label, "Expired · Next send renews");
  assertEquals(expired.tone, "warning");
  assertEquals(expired.provenance, "Session override");

  const retained = deriveSessionCacheStrategyBadge(baseResponse(), {
    state: "protected",
    configuredEnabled: false,
    protected_tokens: 96_000,
  });
  assertEquals(retained.label, "Retained keepalive");
  assertEquals(retained.tone, "warning");
  assertEquals(retained.paid, true);

  const restricted = deriveSessionCacheStrategyBadge(
    baseResponse({
      capabilities: {
        ...baseResponse().capabilities,
        supports_idle_rollover: false,
        policy_restricted: true,
      },
      strategy: {
        ...baseResponse().strategy,
        rollover: {
          ...baseResponse().strategy.rollover,
          supported: false,
          policy_restricted: true,
          enabled: false,
          restriction: "Automatic context renewal is disabled by host policy",
        },
      },
    }),
  );
  assertEquals(restricted.label, "Manual only · Host policy");
  assertEquals(restricted.tone, "info");
  assertEquals(restricted.canJumpToDefaults, false);

  const codexCanary = deriveSessionCacheStrategyBadge(
    baseResponse({
      provider: "codex",
      strategy: {
        ...baseResponse().strategy,
        rollover: {
          ...baseResponse().strategy.rollover,
          enabled: false,
          idle_minutes: null,
          recommended_idle_minutes: 240,
        },
      },
    }),
  );
  assertEquals(codexCanary.label, "Off · Canary available");
  assertEquals(codexCanary.tone, "neutral");
});

test("live cache window computes Warm, Cooling, Expired, threshold met/unmet, and policy-restricted states", () => {
  const warm = deriveCacheWindowState(
    baseResponse({ idle_ms: 18 * 60_000, context_used: 112_000 }),
  );
  assertEquals(warm.kind, "rollover_window");
  assertEquals(warm.stateLabel, "Warm");
  assertEquals(warm.tone, "success");
  assertEquals(warm.progressPercent, 30);
  assertEquals(warm.thresholdMet, true);
  assert(warm.timingLabel?.includes("42m left") === true);

  const cooling = deriveCacheWindowState(
    baseResponse({ idle_ms: 48 * 60_000, context_used: 42_000 }),
  );
  assertEquals(cooling.stateLabel, "Cooling");
  assertEquals(cooling.tone, "info");
  assertEquals(cooling.progressPercent, 80);
  assertEquals(cooling.thresholdMet, false);
  assert(cooling.thresholdSummary?.includes("resumes directly") === true);

  const active = deriveCacheWindowState(baseResponse({ active_turn: true, model_idle_ms: 0 }));
  assertEquals(active.kind, "active_turn");
  assertEquals(active.progressPercent, null);

  const restricted = deriveCacheWindowState(
    baseResponse({
      capabilities: { ...baseResponse().capabilities, policy_restricted: true },
      idle_ms: 38 * 60_000,
    }),
  );
  assertEquals(restricted.kind, "policy_restricted");
  assertEquals(restricted.progressPercent, null);
  assertEquals(restricted.tone, "warning");
});

test("sparkline orders turns chronologically and flags long idle gaps & renewals", () => {
  const bars = buildTurnSparklineBars(baseResponse().recent_turns);
  assertEquals(
    bars.map((b) => b.seq),
    [10, 20],
  );
  assertEquals(bars[0]!.renewed, true);
  assertEquals(bars[0]!.longIdleGap, true);
  assertEquals(bars[0]!.tone, "warning");
  assertEquals(bars[1]!.tone, "success");
  assertEquals(bars[1]!.longIdleGap, false);
});

test("cache pill reads the current renewal window and the latest observed cache share", () => {
  const warm = deriveCacheGlanceCue(
    baseResponse({
      idle_ms: 60_000,
      recent_turns: [
        makeTurn({ turn_end_seq: 16880, cached_input_share: 0.768 }),
        makeTurn({ turn_end_seq: 15, cached_input_share: 0.02 }),
      ],
    }),
  );
  assertEquals(warm, {
    status: "Warm",
    tone: "success",
    shortLabel: "59m",
    cachedShare: "77%",
    strategy: "Idle renewal · 1h (Provider default)",
    window: "Idle 1m · 59m left",
    lastTurn: "#16880 · 76.8% cached",
    advisory: undefined,
  });
  const expiry = baseResponse({ idle_ms: 49 * 60_000 });
  assertEquals(deriveCacheGlanceCue(expiry)?.shortLabel, "11m");
  assertEquals(deriveCacheGlanceCue(expiry)?.tone, "success");
  const critical = deriveCacheGlanceCue(expiry, null, 0, false, 60_000);
  assertEquals(critical?.status, "Expiring");
  assertEquals(critical?.tone, "warning");
  assertEquals(critical?.shortLabel, "10m");
  assertEquals(deriveCacheGlanceCue(baseResponse({ idle_ms: 56 * 60_000 }))?.shortLabel, "4m");
  const elapsed = deriveCacheGlanceCue(expiry, null, 0, false, 11 * 60_000);
  assertEquals(elapsed?.status, "Cold");
  assertEquals(elapsed?.tone, "neutral");
  assertEquals(elapsed?.shortLabel, "Cold");
  assertEquals(elapsed?.cachedShare, undefined);
  assert(elapsed?.window.includes("Cache window elapsed"));
  assert(!elapsed?.window.includes("next send renews"));
  const due = baseResponse({
    strategy: {
      ...baseResponse().strategy,
      rollover: { ...baseResponse().strategy.rollover, due: true },
    },
  });
  const dueCue = deriveCacheGlanceCue(due);
  assertEquals(dueCue?.status, "Cold");
  assertEquals(dueCue?.tone, "neutral");
  assert(dueCue?.window.includes("next send renews"));
  const active = deriveCacheGlanceCue({ ...due, active_turn: true, model_idle_ms: 0 });
  assertEquals(active?.status, "Warm");
  assertEquals(active?.shortLabel, "Warm");
  assert(active?.window.includes("Turn active"));
});

test("cache pill never invents a countdown or a cold state when no measured window exists", () => {
  const off = baseResponse({
    idle_ms: 42 * 60_000,
    strategy: {
      ...baseResponse().strategy,
      rollover: { ...baseResponse().strategy.rollover, enabled: false, idle_minutes: null },
    },
  });
  assertEquals(deriveCacheGlanceCue(off)?.status, "Unknown");
  assertEquals(deriveCacheGlanceCue(off)?.shortLabel, "Unknown");
  const unsupported = baseResponse({
    ...off,
    idle_ms: null,
    recent_turns: [],
    capabilities: {
      ...off.capabilities,
      observed_cache_read: false,
      observed_cache_write: false,
      supports_idle_rollover: false,
    },
  });
  assertEquals(deriveCacheGlanceCue(null), null);
  assertEquals(deriveCacheGlanceCue(unsupported), null);
  const brandNew = baseResponse({
    idle_ms: 0,
    context_used: null,
    active_turn: false,
    recent_turns: [],
    totals: {
      ...baseResponse().totals,
      total_turns: 0,
      observed_cache_turns: 0,
      observed_cache_write_turns: 0,
    },
    capabilities: {
      ...baseResponse().capabilities,
      observed_cache_read: false,
      observed_cache_write: false,
    },
  });
  assertEquals(deriveCacheGlanceCue(brandNew), null);
  const missing = deriveCacheGlanceCue(baseResponse({ idle_ms: null, recent_turns: [] }));
  assertEquals(missing?.status, "Unknown");
  assert(missing?.window.includes("waiting for completed turn"));
  assert(!missing?.window.includes("Warm"));
  assertEquals(missing?.lastTurn, "No completed turns");
  assertEquals(missing?.cachedShare, undefined);
});

test("cache pill preserves paid keepalive, unknown protection, and host policy evidence", () => {
  const now = 3_600_000;
  const protectedStatus = {
    state: "protected" as const,
    configuredEnabled: true,
    protected_tokens: 96_000,
    next_attempt_at_ms: now + 5 * 60_000,
    expires_at_ms: now + 59 * 60_000,
  };
  const paidCue = deriveCacheGlanceCue(baseResponse(), protectedStatus, now);
  assertEquals(paidCue?.shortLabel, "59m");
  assertEquals(paidCue?.status, "Warm");
  assert(paidCue?.strategy.includes("Keepalive"));
  assert(paidCue?.window.includes("Next refresh in 5m"));
  assert(paidCue?.window.includes("cap 59m left"));
  const retained = deriveCacheGlanceCue(
    baseResponse(),
    { ...protectedStatus, configuredEnabled: false },
    now,
  );
  assertEquals(retained?.tone, "warning");
  assert(retained?.strategy.includes("Retained keepalive"));
  const stale = deriveCacheGlanceCue(
    baseResponse(),
    protectedStatus,
    protectedStatus.expires_at_ms,
  );
  assertEquals(stale?.status, "Unknown");
  assertEquals(stale?.tone, "warning");

  const unknown = deriveCacheGlanceCue(
    baseResponse({
      strategy: {
        ...baseResponse().strategy,
        gateway_keepalive: { supported: true, enabled: true },
      },
    }),
    null,
    now,
    true,
  );
  assertEquals(unknown?.status, "Unknown");
  assertEquals(unknown?.tone, "warning");
  assert(unknown?.window.includes("Keepalive status unavailable"));

  const restricted = deriveCacheGlanceCue(
    baseResponse({
      capabilities: {
        ...baseResponse().capabilities,
        policy_restricted: true,
      },
      strategy: {
        ...baseResponse().strategy,
        rollover: { ...baseResponse().strategy.rollover, supported: false },
      },
      idle_ms: 35 * 60_000,
    }),
  );
  assertEquals(restricted?.status, "Cold");
  assert(restricted?.advisory?.includes("automatic renewal is disabled by host policy"));
  assert(!restricted?.window.includes("next send renews"));

  const tel = formatTelemetryBadge({
    ...baseResponse().capabilities,
    observed_cache_write: false,
  });
  assertEquals(tel.label, "Reads metered · writes unmetered");
});

test("aggregateProviderCacheShare combines multi-account 7-day cache reads accurately", () => {
  assertEquals(aggregateProviderCacheShare([]), null);
  assertEquals(
    aggregateProviderCacheShare([
      {
        totals: { cached_read_tokens: 0, observed_cache_input_tokens: 0, observed_cache_turns: 0 },
      },
    ]),
    null,
  );
  const combined = aggregateProviderCacheShare([
    {
      totals: {
        cached_read_tokens: 90_000,
        observed_cache_input_tokens: 100_000,
        observed_cache_turns: 5,
      },
    },
    {
      totals: {
        cached_read_tokens: 270_000,
        observed_cache_input_tokens: 300_000,
        observed_cache_turns: 10,
      },
    },
  ]);
  assertEquals(combined, { cachedShare: 0.9, observedTurns: 15 });
});

test("keepalive runtime meta and live window show refresh countdown, attempts, 26h cap, and rollover handoff", () => {
  const now = 1_700_000_000_000;
  const protectedStatus = {
    state: "protected" as const,
    configuredEnabled: true,
    protected_tokens: 96_000,
    base_interval_ms: 19_800_000,
    scheduled_interval_ms: 19_200_000,
    last_verified_at_ms: now - 9_600_000,
    next_attempt_at_ms: now + 9_600_000,
    expires_at_ms: now + 20 * 3_600_000,
    attempts: 2,
    maximum_attempts: 6,
  };
  const meta = formatKeepaliveRuntimeMeta(protectedStatus, now);
  assert(meta !== null);
  assertEquals(meta.intervalSummary, "Base 5h 30m · interval 5h 20m");
  assert(meta.scheduleSummary?.includes("Next refresh in 2h 40m") === true);
  assert(meta.scheduleSummary?.includes("2/6 refreshes") === true);
  assert(meta.scheduleSummary?.includes("cap 20h left") === true);

  const deepseekWithRollover = baseResponse({
    provider: "claude-deepseek",
    idle_ms: 7 * 3_600_000,
    strategy: {
      ...baseResponse().strategy,
      rollover: { ...baseResponse().strategy.rollover, idle_minutes: 360, due: true },
      gateway_keepalive: { supported: true, enabled: true, handoff_supported: true },
    },
  });
  const activeWin = deriveCacheWindowState(deepseekWithRollover, 0, protectedStatus, now);
  assertEquals(activeWin.kind, "keepalive_protected");
  assertEquals(activeWin.stateLabel, "Protected by keepalive");
  assertEquals(activeWin.tone, "success");
  assertEquals(activeWin.progressPercent, 50);
  assert(activeWin.thresholdSummary?.includes("Auto-handoff") === true);
  assert(activeWin.thresholdSummary?.includes("6h idle renewal") === true);

  // Live worker with confirmed inactive keepalive on protocol-55 Machine shows handoff waiting for hibernation.
  const handoffLive = deriveCacheWindowState(
    {
      ...deepseekWithRollover,
      dormant: false,
      strategy: {
        ...deepseekWithRollover.strategy,
        gateway_keepalive: { supported: true, enabled: true, handoff_supported: true },
      },
    },
    0,
    { keepaliveStatus: { state: "inactive", configuredEnabled: true }, nowMs: now },
  );
  assertEquals(handoffLive.kind, "rollover_window");
  assertEquals(handoffLive.stateLabel, "Handing off to renewal");
  assertEquals(handoffLive.tone, "warning");
  assert(handoffLive.timingLabel?.includes("waiting for hibernation") === true);

  // Live worker on pre-55 Machine never claims auto-handoff is in progress.
  const pre55Live = deriveCacheWindowState(
    {
      ...deepseekWithRollover,
      dormant: false,
      strategy: {
        ...deepseekWithRollover.strategy,
        gateway_keepalive: { supported: true, enabled: true, handoff_supported: false },
      },
    },
    0,
    { keepaliveStatus: { state: "inactive", configuredEnabled: true }, nowMs: now },
  );
  assertEquals(pre55Live.stateLabel, "Keepalive inactive · Manual renew");
  assert(pre55Live.timingLabel?.includes("auto-handoff unavailable") === true);

  // Dormant session with confirmed inactive keepalive is ready to renew on next send.
  const handoffDormant = deriveCacheWindowState({ ...deepseekWithRollover, dormant: true }, 0, {
    keepaliveStatus: { state: "inactive", configuredEnabled: true },
    nowMs: now,
  });
  assertEquals(handoffDormant.stateLabel, "Ready to renew");
  assert(handoffDormant.timingLabel?.includes("next send renews") === true);

  // Unknown dormancy uses conditional copy instead of promising immediate renewal.
  const unknownDormant = deriveCacheWindowState(
    { ...deepseekWithRollover, dormant: undefined },
    0,
    { keepaliveStatus: { state: "inactive", configuredEnabled: true }, nowMs: now },
  );
  assert(unknownDormant.timingLabel?.includes("renews once dormant") === true);

  // Below min_context_tokens (70K < 80K): never promise renewal or handoff.
  const belowThreshold = deriveCacheWindowState(
    baseResponse({
      provider: "claude-deepseek",
      context_used: 70_000,
      idle_ms: 7 * 3_600_000,
      strategy: {
        ...baseResponse().strategy,
        rollover: { ...baseResponse().strategy.rollover, idle_minutes: 360, due: false },
      },
    }),
    0,
    { keepaliveStatus: { state: "inactive", configuredEnabled: true }, nowMs: now },
  );
  assertEquals(belowThreshold.stateLabel, "Cache window elapsed");
  assertEquals(belowThreshold.tone, "info");
  assert(belowThreshold.timingLabel?.includes("next send renews") === false);

  // Failed keepalive status read fails closed and never promises renewal.
  const unavailable = deriveCacheWindowState(
    baseResponse({
      provider: "claude-deepseek",
      idle_ms: 7 * 3_600_000,
      strategy: {
        ...baseResponse().strategy,
        rollover: { ...baseResponse().strategy.rollover, idle_minutes: 360, due: true },
        gateway_keepalive: { supported: true, enabled: true },
      },
    }),
    0,
    { keepaliveStatus: null, keepaliveUnavailable: true, nowMs: now },
  );
  assertEquals(unavailable.kind, "keepalive_unavailable");
  assertEquals(unavailable.stateLabel, "Keepalive status unavailable");

  // Custom maximum_age_ms override flows into the UI copy instead of hardcoding 26h.
  const customCapWin = deriveCacheWindowState(
    deepseekWithRollover,
    0,
    { ...protectedStatus, maximum_age_ms: 12 * 3_600_000, maximum_attempts: 4 },
    now,
  );
  assert(customCapWin.thresholdSummary?.includes("4 refreshes / 12h cap") === true);
});

test("pre-capability Machine, pending-work blocks, and rollover captions stay aligned", () => {
  const now = 1_700_000_000_000;
  const protectedStatus = {
    state: "protected" as const,
    configuredEnabled: true,
    protected_tokens: 96_000,
    base_interval_ms: 19_800_000,
    scheduled_interval_ms: 19_200_000,
    last_verified_at_ms: now - 9_600_000,
    next_attempt_at_ms: now + 9_600_000,
    expires_at_ms: now + 20 * 3_600_000,
    attempts: 2,
    maximum_attempts: 6,
  };
  const preCapDeepseek = baseResponse({
    provider: "claude-deepseek",
    idle_ms: 7 * 3_600_000,
    dormant: false,
    strategy: {
      ...baseResponse().strategy,
      rollover: { ...baseResponse().strategy.rollover, idle_minutes: 360, due: true },
      gateway_keepalive: { supported: true, enabled: true, handoff_supported: false },
    },
  });
  const preCapProtected = deriveCacheWindowState(preCapDeepseek, 0, protectedStatus, now);
  assert(preCapProtected.thresholdSummary?.includes("Auto-handoff") === false);
  assert(preCapProtected.thresholdSummary?.includes("manual hibernate or Clear") === true);

  // Paused / queued pending work blocks hibernation instead of claiming handoff in progress.
  const blockedKeepalive = deriveCacheWindowState(
    {
      ...preCapDeepseek,
      pending_work: true,
      strategy: {
        ...preCapDeepseek.strategy,
        gateway_keepalive: { supported: true, enabled: true, handoff_supported: true },
      },
    },
    0,
    { keepaliveStatus: { state: "inactive", configuredEnabled: true }, nowMs: now },
  );
  assertEquals(blockedKeepalive.stateLabel, "Keepalive inactive · Hibernation blocked");
  assert(blockedKeepalive.timingLabel?.includes("blocks hibernation") === true);

  const blockedCue = deriveCacheGlanceCue(
    {
      ...preCapDeepseek,
      pending_work: true,
      strategy: {
        ...preCapDeepseek.strategy,
        gateway_keepalive: { supported: true, enabled: true, handoff_supported: true },
      },
    },
    { state: "inactive", configuredEnabled: true },
    now,
  );
  assertEquals(blockedCue?.shortLabel, "Cold");
  assert(blockedCue?.window.includes("Hibernation blocked"));

  // Session renewal caption respects dormancy, keepalive protection, handoff capability, and pending work.
  const rolloverView: ContextRolloverView = {
    policy: {
      enabled: true,
      session_override: null,
      idle_minutes: 360,
      min_context_tokens: 80_000,
    },
    context_used: 120_000,
    idle_ms: 7 * 3_600_000,
    due: true,
    dormant: false,
    keepalive_handoff_supported: false,
  };
  assert(
    contextRolloverCaption(rolloverView, {
      keepaliveStatus: { state: "inactive", configuredEnabled: true },
    }).includes("predates automatic keepalive handoff"),
  );
  assert(
    contextRolloverCaption(rolloverView, {
      keepaliveStatus: protectedStatus,
    }).includes("Gateway keepalive is active"),
  );
  assert(
    contextRolloverCaption({
      ...rolloverView,
      pending_work: true,
      keepalive_handoff_supported: true,
    }).includes("blocking hibernation"),
  );
  assert(
    contextRolloverCaption({ ...rolloverView, dormant: true }).includes(
      "The prompt cache has expired: your next message starts a fresh context",
    ),
  );
});

test("active cache follows model activity rather than tool progress", () => {
  const active = baseResponse({ active_turn: true, idle_ms: 0, model_idle_ms: 4 * 60_000 });
  const restricted = {
    ...active,
    capabilities: { ...active.capabilities, policy_restricted: true },
  };
  assertEquals(deriveCacheGlanceCue(restricted)?.status, "Warm");
  const stale = deriveCacheGlanceCue(restricted, null, 0, false, 60_000);
  assertEquals(stale?.status, "Unknown");
  assertEquals(stale?.tone, "neutral");
  assert(stale?.window.includes("Turn active"));
  assertEquals(deriveCacheGlanceCue(active, null, 0, false, 60_000)?.shortLabel, "55m");
  assertEquals(deriveCacheGlanceCue(active, null, 0, false, 46 * 60_000)?.status, "Expiring");
  assertEquals(deriveCacheGlanceCue(active, null, 0, false, 56 * 60_000)?.status, "Cold");
});

test("cache cue follows renewal, first output, a long tool call and turn end", () => {
  const idle = baseResponse({ idle_ms: 61 * 60_000 });
  assertEquals(deriveCacheGlanceCue(idle)?.status, "Cold");
  const busy = {
    ...idle,
    active_turn: true,
    idle_ms: 0,
    model_idle_ms: idle.idle_ms,
    modelActivityInTurn: false,
  };
  const waiting = deriveCacheGlanceCue(busy);
  assertEquals(waiting?.shortLabel, "Active");
  assertEquals(waiting?.status, "Unknown");
  assertEquals(waiting?.window, "Turn active · Waiting for model activity");
  assertEquals(waiting?.advisory, undefined);
  assertEquals(deriveCacheWindowState(busy).progressPercent, null);
  const due = {
    ...busy,
    strategy: { ...busy.strategy, rollover: { ...busy.strategy.rollover, due: true } },
  };
  assertEquals(deriveCacheGlanceCue(due)?.shortLabel, "Active");
  const answered = { ...due, modelActivityInTurn: true, model_idle_ms: 0 };
  assertEquals(deriveCacheGlanceCue(answered)?.status, "Warm");
  const tool = deriveCacheGlanceCue(answered, null, 0, false, 6 * 60_000);
  assertEquals(tool?.shortLabel, "54m");
  assert(!tool?.window.includes("next send"));
  assertEquals(deriveCacheGlanceCue(answered, null, 0, false, 61 * 60_000)?.status, "Cold");
  assertEquals(deriveCacheGlanceCue(baseResponse({ idle_ms: 0 }))?.status, "Warm");
});

test("inside-window prompts wait for evidence and idle restarts retain their clock", () => {
  const idle = baseResponse({ idle_ms: 120_000, model_idle_ms: null });
  assertEquals(deriveCacheGlanceCue(idle)?.shortLabel, "58m");
  const busy = { ...idle, active_turn: true, modelActivityInTurn: false, model_idle_ms: 120_000 };
  assertEquals(deriveCacheGlanceCue(busy)?.shortLabel, "Active");
  assertEquals(deriveCacheGlanceCue({ ...idle, active_turn: true })?.shortLabel, "Active");
  assertEquals(deriveCacheGlanceCue({ ...idle, idle_ms: null })?.status, "Unknown");
});
