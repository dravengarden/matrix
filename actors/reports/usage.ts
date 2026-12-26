import {
  decodeAnswer,
  Refusal,
  type T_Answer,
  type T_Activity,
  type T_Summary,
  type T_Usage,
  type T_Totals,
  type T_Records,
} from "./contract.generated.ts";

const hour = 3600000,
  day = 24 * hour;
function measured(r: T_Usage) {
  return r.cache_observation === "explicit" || r.cache_observation === "derived";
}
function temperature(r: T_Usage) {
  if (r.cache_hit_tokens === undefined || r.cache_miss_tokens === undefined) return "unknown";
  const hit = BigInt(r.cache_hit_tokens),
    total = hit + BigInt(r.cache_miss_tokens);
  if (total === 0n) return "unknown";
  if (10n * hit < total) return "cold";
  return 10n * hit >= 9n * total ? "hot" : "warm";
}

function totals(rows: T_Records) {
  const t: Record<keyof T_Totals, number> = {
    requests: 0,
    errors: 0,
    blockingErrors: 0,
    transientErrors: 0,
    completedRequests: 0,
    completionObservations: 0,
    usageObservations: 0,
    inputTokens: 0,
    outputTokens: 0,
    reasoningTokens: 0,
    cacheHitTokens: 0,
    cacheMissTokens: 0,
    cacheObservations: 0,
    explicitCacheObservations: 0,
    derivedCacheObservations: 0,
    absentCacheObservations: 0,
    coldCacheRequests: 0,
    hotCacheRequests: 0,
    durationMs: 0,
    durationObservations: 0,
    requestBytes: 0,
    requestShapeObservations: 0,
    inputItemCount: 0,
    toolCount: 0,
    systemBlockCount: 0,
    previousResponseRequests: 0,
    compatibilityFixes: 0,
    streamingRequests: 0,
    cacheKeepaliveRequests: 0,
    cacheKeepaliveHits: 0,
    cacheKeepaliveMisses: 0,
    cacheKeepalivePartials: 0,
    cacheKeepaliveRetryableErrors: 0,
    cacheKeepaliveTerminalErrors: 0,
    cacheKeepalivePreemptions: 0,
    cacheKeepaliveUsageObservations: 0,
    cacheKeepaliveInputTokens: 0,
    cacheKeepaliveOutputTokens: 0,
    cacheKeepaliveReasoningTokens: 0,
    cacheKeepaliveHitTokens: 0,
    cacheKeepaliveMissTokens: 0,
    cacheKeepaliveDurationMs: 0,
    cacheKeepaliveDurationObservations: 0,
    cacheKeepaliveIntervalMs: 0,
    cacheKeepaliveIntervalObservations: 0,
    cacheKeepaliveSourceAgeMs: 0,
    cacheKeepaliveSourceAgeObservations: 0,
    searchRequests: 0,
    fetchRequests: 0,
  };
  for (const r of rows) {
    if (r.request_purpose === "cache_keepalive") {
      const outcome = r.cache_keepalive_outcome;
      t.cacheKeepaliveRequests++;
      t.cacheKeepaliveHits += Number(outcome === "hit");
      t.cacheKeepaliveMisses += Number(outcome === "miss");
      t.cacheKeepalivePartials += Number(outcome === "partial");
      t.cacheKeepaliveRetryableErrors += Number(outcome === "retryable_error");
      t.cacheKeepaliveTerminalErrors += Number(outcome === "terminal_error");
      t.cacheKeepalivePreemptions += Number(outcome === "preempted");
      t.cacheKeepaliveUsageObservations += Number(r.usage_observed === true);
      t.cacheKeepaliveInputTokens += r.input_tokens ?? 0;
      t.cacheKeepaliveOutputTokens += r.output_tokens ?? 0;
      t.cacheKeepaliveReasoningTokens += r.reasoning_tokens ?? 0;
      if (measured(r)) {
        t.cacheKeepaliveHitTokens += r.cache_hit_tokens ?? 0;
        t.cacheKeepaliveMissTokens += r.cache_miss_tokens ?? 0;
      }
      t.cacheKeepaliveDurationMs += r.duration_ms ?? 0;
      t.cacheKeepaliveDurationObservations += Number(r.duration_ms !== undefined);
      t.cacheKeepaliveIntervalMs += r.cache_keepalive_interval_ms ?? 0;
      t.cacheKeepaliveIntervalObservations += Number(r.cache_keepalive_interval_ms !== undefined);
      t.cacheKeepaliveSourceAgeMs += r.cache_keepalive_source_age_ms ?? 0;
      t.cacheKeepaliveSourceAgeObservations += Number(
        r.cache_keepalive_source_age_ms !== undefined,
      );
      continue;
    }
    t.requests++;
    if (r.status >= 400) {
      t.errors++;
      if ([408, 425, 429, 499].includes(r.status) || r.status >= 500) t.transientErrors++;
      else t.blockingErrors++;
    }
    t.completedRequests += Number(r.completed === true);
    t.completionObservations += Number(r.completed !== undefined);
    t.usageObservations += Number(r.usage_observed === true);
    t.inputTokens += r.input_tokens ?? 0;
    t.outputTokens += r.output_tokens ?? 0;
    t.reasoningTokens += r.reasoning_tokens ?? 0;
    if (measured(r)) {
      t.cacheHitTokens += r.cache_hit_tokens ?? 0;
      t.cacheMissTokens += r.cache_miss_tokens ?? 0;
      t.cacheObservations += Number(
        r.cache_hit_tokens !== undefined && r.cache_miss_tokens !== undefined,
      );
      const kind = temperature(r);
      t.coldCacheRequests += Number(kind === "cold");
      t.hotCacheRequests += Number(kind === "hot");
    }
    t.explicitCacheObservations += Number(r.cache_observation === "explicit");
    t.derivedCacheObservations += Number(r.cache_observation === "derived");
    t.absentCacheObservations += Number(r.cache_observation === "absent");
    t.durationMs += r.duration_ms ?? 0;
    t.durationObservations += Number(r.duration_ms !== undefined);
    t.requestBytes += r.request_bytes ?? 0;
    t.requestShapeObservations += Number(r.request_bytes !== undefined);
    t.inputItemCount += r.input_item_count ?? 0;
    t.toolCount += r.tool_count ?? 0;
    t.systemBlockCount += r.system_block_count ?? 0;
    t.previousResponseRequests += Number(r.has_previous_response_id === true);
    t.compatibilityFixes += r.compatibility_fixes ?? 0;
    t.streamingRequests += Number(r.streaming === true);
    t.searchRequests += r.search_requests ?? 0;
    t.fetchRequests += r.fetch_requests ?? 0;
  }
  return t;
}

function billingModel(r: T_Usage) {
  return r.resolved_model === null || r.resolved_model === "" ? (r.model ?? "") : r.resolved_model;
}
type Key = (r: T_Usage) => string;
function group(rows: T_Records, key: Key, inner?: Key) {
  return Object.fromEntries(
    Array.from(Map.groupBy(rows, key), ([label, part]) => [
      label,
      inner === undefined
        ? totals(part)
        : Object.fromEntries(Array.from(Map.groupBy(part, inner), ([k, v]) => [k, totals(v)])),
    ]),
  );
}
function primary(rows: T_Records) {
  const model: Key = (r) => r.model ?? "",
    family: Key = (r) => r.model_family,
    agent: Key = (r) => r.agent;
  return {
    summary: totals(rows),
    byModel: group(rows, model),
    byAgentModel: group(rows, agent, model),
    byBillingModel: group(rows, billingModel),
    byAgentBillingModel: group(rows, agent, billingModel),
    byModelFamily: group(rows, family),
    byAgentModelFamily: group(rows, agent, family),
  };
}
function breakdown(rows: T_Records) {
  return {
    ...primary(rows),
    byAgent: group(rows, (r) => r.agent),
    byMachine: group(rows, (r) => r.machine_id),
    byOperation: group(rows, (r) => r.operation),
    byResolvedModel: group(rows, (r) => r.resolved_model ?? ""),
    byModelRevision: group(rows, (r) => r.model_revision ?? ""),
    byRequestRole: group(rows, (r) => r.request_role),
    byProtocol: group(rows, (r) => r.protocol),
    byClientProtocol: group(rows, (r) => r.client_protocol),
    byUpstreamProtocol: group(rows, (r) => r.upstream_protocol),
    byTranslationMode: group(rows, (r) => r.translation_mode),
    byThinkingMode: group(rows, (r) => r.thinking_mode),
    byReasoningEffort: group(rows, (r) => r.reasoning_effort),
    bySessionAttribution: group(rows, (r) => r.session_attribution),
    byTrafficSource: group(rows, (r) => r.traffic_source),
    byGatewayBuild: group(rows, (r) => r.gateway_build ?? ""),
    bySchemaVersion: group(rows, (r) => String(r.schema_version)),
    byAgentOperation: group(
      rows,
      (r) => r.agent,
      (r) => r.operation,
    ),
    byAgentRequestRole: group(
      rows,
      (r) => r.agent,
      (r) => r.request_role,
    ),
  };
}

function cause(r: T_Usage, p: T_Usage | undefined) {
  if (r.schema_version < 3) return "legacy_unattributed";
  if (r.lineage === null)
    return r.has_previous_response_id === true ? "session_lineage_unavailable" : "unattributed";
  if (r.session_attribution === "prefix_root") return "prefix_lineage_ambiguous";
  if (p === undefined) return "first_session_observation";
  if (r.operation === "compact") return "client_compaction";
  if (r.occurred_at_ms - p.occurred_at_ms >= 6 * hour && temperature(p) === "hot")
    return "probable_cache_eviction";
  if (r.gateway_build !== p.gateway_build) return "gateway_build_changed";
  if (r.boot !== p.boot) return "post_gateway_restart";
  if (r.model_family !== p.model_family) return "model_changed";
  if (r.model_revision !== p.model_revision) return "model_revision_changed";
  if (r.request_role !== p.request_role) return "request_role_changed";
  if (r.upstream_protocol !== p.upstream_protocol) return "protocol_changed";
  if (r.translation_mode !== p.translation_mode) return "translation_changed";
  if (r.thinking_mode !== p.thinking_mode || r.reasoning_effort !== p.reasoning_effort)
    return "reasoning_configuration_changed";
  if ((r.compatibility_fixes ?? 0) > 0) return "compatibility_rewrite";
  if (r.static_prefix !== p.static_prefix) return "static_prefix_changed";
  if (
    r.has_previous_response_id !== true &&
    r.input_item_count !== undefined &&
    p.input_item_count !== undefined &&
    r.input_item_count < p.input_item_count
  )
    return "history_rewrite";
  if (
    r.request_prefix !== null &&
    r.request_prefix === p.request_prefix &&
    temperature(p) === "hot"
  )
    return "unexpected_exact_prefix_miss";
  return "unexplained_low_hit";
}

function lowHit(records: T_Records, from: number, family: string | undefined) {
  const previous = new Map<number, T_Usage>();
  const causes = new Map<T_Usage, string>();
  for (const r of records) {
    if (r.request_purpose !== "interactive" || r.occurred_at_ms < from - 6 * hour) continue;
    if (
      r.occurred_at_ms >= from &&
      (family === undefined || r.model_family === family) &&
      measured(r) &&
      (r.input_tokens ?? 0) >= 8000 &&
      temperature(r) === "cold"
    ) {
      causes.set(r, cause(r, r.lineage === null ? undefined : previous.get(r.lineage)));
    }
    if (r.lineage !== null) previous.set(r.lineage, r);
  }
  const rows = [...causes.keys()];
  const key: Key = (r) => causes.get(r) ?? "";
  return {
    definition: { minimumInputTokens: 8000, maximumHitRatePercent: 10 },
    summary: totals(rows),
    byCause: group(rows, key),
    byCauseModel: group(rows, key, billingModel),
  };
}

// Civil date from UTC epoch days. March starts each year of a Gregorian 400-year cycle.
function utcDay(ms: number) {
  const z = Math.floor(ms / day) + 719468;
  const era = Math.floor(z / 146097),
    d = z - era * 146097;
  const y = Math.floor(
    (d - Math.floor(d / 1460) + Math.floor(d / 36524) - Math.floor(d / 146096)) / 365,
  );
  const ordinal = d - (365 * y + Math.floor(y / 4) - Math.floor(y / 100));
  const m = Math.floor((5 * ordinal + 2) / 153);
  const date = ordinal - Math.floor((153 * m + 2) / 5) + 1;
  const month = m < 10 ? m + 3 : m - 9;
  const year = y + era * 400 + Number(month <= 2);
  if (year > 262142) return "1970-01-01";
  return (
    (year > 9999 ? "+" : "") +
    String(year) +
    "-" +
    String(month).padStart(2, "0") +
    "-" +
    String(date).padStart(2, "0")
  );
}
export function usage(f: T_Summary | T_Activity, now: number): T_Answer | Refusal {
  const shared = {
    tag: f.tag,
    source: f.source,
    windowField: "occurred_at",
    coverage: { producers: f.producers },
  };
  if (f.tag === "summary") {
    const all = f.records.filter((r) => r.occurred_at_ms <= now);
    const rows = all.filter((r) => r.occurred_at_ms >= now - f.windowDays * day);
    const days = Map.groupBy(rows, (r) => utcDay(r.occurred_at_ms));
    const daily = [...days.keys()]
      .sort()
      .map((day) => ({ day, totals: totals(days.get(day) ?? []) }));
    return decodeAnswer({
      ...shared,
      windowDays: f.windowDays,
      retentionDays: f.retentionDays,
      availableAgents: [...new Set(f.availableAgents)].sort(),
      ...breakdown(rows),
      daily,
      last24Hours: primary(all.filter((r) => r.occurred_at_ms >= now - day)),
    });
  }
  const { fromMs, toMs, filters } = f;
  const windowSeconds = Math.floor((toMs - fromMs) / 1000);
  if (toMs - fromMs < 60000 || toMs - fromMs > 30 * day) return new Refusal();
  const bucket = windowSeconds <= 86400 ? "hour" : "day",
    width = bucket === "hour" ? hour : day;
  const agent = filters.agents.length === 1 ? filters.agents[0] : undefined;
  const family = filters.modelFamilies.length === 1 ? filters.modelFamilies[0] : undefined;
  const history = f.records
    .filter((r) => r.occurred_at_ms <= toMs && (agent === undefined || r.agent === agent))
    .sort((a, b) =>
      a.occurred_at_ms === b.occurred_at_ms
        ? a.sequence - b.sequence
        : a.occurred_at_ms - b.occurred_at_ms,
    );
  const rows = history.filter(
    (r) => r.occurred_at_ms >= fromMs && (family === undefined || r.model_family === family),
  );
  const timeline = Array.from(
    Map.groupBy(rows, (r) => Math.floor(r.occurred_at_ms / width) * width),
    ([startMs, part]) => ({ startMs, totals: totals(part) }),
  );
  return decodeAnswer({
    ...shared,
    retentionDays: 30,
    windowSeconds,
    fromMs,
    toMs,
    bucket,
    filters,
    ...breakdown(rows),
    timeline,
    lowHit: lowHit(history, fromMs, family),
  });
}
