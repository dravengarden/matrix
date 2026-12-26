import {
  decodeRows,
  decodeStatus,
  Refusal,
  type T_Task,
  type T_Tasks,
  type T_Status,
} from "./contract.generated.ts";

function active(status: T_Status) {
  return ["queued", "starting", "running", "waiting_input", "stopping"].includes(status);
}

function statusOf(t: T_Task): T_Status | Refusal {
  const value = t.state;
  switch (t.source) {
    case "managed_call":
      if (value === "cancelled") return "stopped";
      if (value === "completed") return "done";
      if (!["queued", "starting", "running", "waiting_input", "stopping", "failed"].includes(value))
        return new Refusal();
      break;
    case "tier_b_durable":
      if (value === "running" && ["requested", "accepted", "queued"].includes(t.cancel_state ?? ""))
        return "stopping";
      if (value === "completed") return "done";
      if (!["starting", "running", "stopped", "failed"].includes(value)) return new Refusal();
      break;
    case "target_bg_command":
      if (value === "completed") return "done";
      if (
        ![
          "starting",
          "running",
          "stopping",
          "failed",
          "expired",
          "stopped",
          "interrupted",
        ].includes(value)
      )
        return new Refusal();
      break;
    case "native_acp":
    case "tier_a_subagent":
    case "remote_claude_keeper":
    case "direct_native_observed": {
      const status = decodeStatus(value);
      if (status instanceof Refusal) return status;
      return t.exited && active(status) ? "interrupted" : status;
    }
  }
  return decodeStatus(value);
}

function delivery(t: T_Task) {
  if (t.delivery === "accepted" || t.delivery === "consumed") return "delivered";
  if (
    t.delivery === "unknown" &&
    (t.reason === "parent_unavailable" || t.reason === "turn_not_completed")
  )
    return "undeliverable";
  return "unknown";
}

function project(t: T_Task, status: T_Status) {
  const call = t.source === "managed_call";
  const command = t.source === "target_bg_command";
  const durable = t.source === "tier_b_durable";
  const native = !call && !command;
  const interrupted = durable && t.unavailable && active(status);
  const stale = active(status) && ((!call && !durable && !t.live) || (native && t.unavailable));
  const missing =
    t.source === "direct_native_observed" && !active(status) && t.detail === undefined;
  const kind = call
    ? "call"
    : command
      ? "command"
      : durable || t.entity === "subagent"
        ? "subagent"
        : t.source === "remote_claude_keeper"
          ? "command"
          : "tool";
  const title = t.title ?? (call && t.provider !== undefined ? t.provider + " call" : undefined);
  const shown: T_Status = interrupted ? "interrupted" : status;
  return {
    id: t.id,
    kind,
    title,
    status: shown,
    needs_user_action: status === "waiting_input" && !(native && t.unavailable),
    result_delivery: native ? (t.unavailable ? "unknown" : "delivered") : delivery(t),
    reporting_freshness: interrupted || missing ? "unreported" : stale ? "stale" : "live",
    outcome_detail: t.detail ?? (missing || interrupted ? "ended (exit status unknown)" : null),
  };
}

export function tasks(input: T_Tasks): ReturnType<typeof decodeRows> {
  const rows = [];
  for (const item of input.items) {
    const status = statusOf(item);
    if (status instanceof Refusal) return status;
    rows.push({ row: project(item, status), updated: item.updated });
  }
  rows.sort((a, b) =>
    active(b.row.status) === active(a.row.status)
      ? b.updated - a.updated
      : active(b.row.status)
        ? 1
        : -1,
  );
  return decodeRows({ tag: input.tag, rows: rows.map(({ row }) => row) });
}
