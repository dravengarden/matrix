import {
  decodeAnswer,
  Refusal,
  type T_Command,
  type T_Answer,
  type T_Spend,
  type T_Names,
} from "./contract.generated.ts";
import { cache } from "./cache.ts";
import { experiment, index } from "./experiments.ts";
import { usage } from "./usage.ts";

function label(field: string, labels: T_Names, id: string | undefined) {
  return id !== undefined && Object.hasOwn(labels, id) ? { [field]: labels[id] } : {};
}
function spend(f: T_Spend) {
  const { accounts, providers, models, agents, buckets, ...metadata } = f;
  const spend_entries = buckets.map(
    ({ row_count, latest_recorded_at_ms, total_cost_usd_micros, ...b }, i) => ({
      ...b,
      receipt_id: "agg:" + String(i),
      contribution_key: "sql_rollup",
      entry_count: row_count,
      recorded_at_ms: latest_recorded_at_ms,
      cost_usd_micros: b.cost_provenance === "unknown" ? null : total_cost_usd_micros,
      ...label("account_label", accounts, b.account_id),
      ...label("provider_label", providers, b.provider_key),
      ...label("model_label", models, b.model_id),
      ...label("agent_label", agents, b.agent_id),
    }),
  );
  return decodeAnswer({ ...metadata, spend_entries });
}

export function view(command: T_Command): T_Answer | Refusal {
  const f = command.facts[0];
  if (command.facts.length !== 1 || f === undefined) return new Refusal();
  switch (f.tag) {
    case "summary":
    case "activity":
      return usage(f, command.nowMs);
    case "account_cache":
    case "session_cache":
      return cache(f);
    case "spend":
      return spend(f);
    case "index":
      return index(f);
    case "experiment":
      return experiment(f);
  }
}
