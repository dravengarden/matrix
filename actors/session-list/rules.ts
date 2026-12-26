import {
  decodeRow,
  type T_Row,
  Refusal,
  type T_Command,
  type T_Answer,
  type T_Session,
} from "./contract.generated.ts";

const refusals = new Set([
  "an earlier worker of this session still runs on another Provider release",
  "the Machine cannot match this session's Provider release or account with its earlier worker",
  "the connection ended during a reload, and what it left cannot be told",
]);

function present(fields: Readonly<Record<string, unknown>>) {
  return Object.fromEntries(Object.entries(fields).filter(([, value]) => value !== undefined));
}

function wait(row: T_Session) {
  const last = row.last;
  if (
    row.resource_wait === undefined &&
    (row.status === "starting" || row.status === "exited") &&
    last?.status === row.status &&
    last.detail !== undefined &&
    refusals.has(last.detail)
  )
    return { resource_wait: last.detail, resource_wait_action: "reload" };
  return {
    resource_wait: row.resource_wait,
    resource_wait_kind: row.resource_wait_kind,
    resource_wait_action: row.resource_wait_action,
  };
}

function project(row: T_Session, now: number) {
  const offer = row.offer;
  const available =
    offer !== undefined && !row.updating && row.generation !== offer.digest
      ? present({
          version: offer.version,
          digest: offer.digest,
          when_idle: offer.when_idle || undefined,
          automatic_at_ms: offer.remaining_ms === undefined ? undefined : now + offer.remaining_ms,
          on_open: offer.on_open || undefined,
        })
      : undefined;
  return decodeRow(
    present({
      id: row.id,
      startup_failed: row.failed || undefined,
      history_unavailable: row.history ?? row.left_out_reason,
      title: row.title,
      status: row.status,
      paused: row.paused,
      worker_pinned: row.pinned || undefined,
      provider_update_available: available,
      ...wait(row),
      next_schedule_ms: row.schedules.length === 0 ? undefined : Math.min(...row.schedules),
    }),
  );
}

export function view(command: T_Command): T_Answer | Refusal {
  const fact = command.facts[0];
  if (fact === undefined) return { sessions: [] };
  const indexed = new Map(fact.sessions.map((row) => [row.id, row]));
  if (indexed.size !== fact.sessions.length) return new Refusal();
  // Repeated IDs in the display order can amplify a small input. Stop
  // before materializing an oversized answer, without returning a partial list.
  const sessions = [];
  const cached = new Map<string, { readonly row: T_Row; readonly bytes: number }>();
  let bytes = 0;
  for (const id of fact.order) {
    const source = indexed.get(id);
    if (source === undefined) continue;
    let entry = cached.get(id);
    if (entry === undefined) {
      const row = project(source, command.nowMs);
      if (row instanceof Refusal) return row;
      entry = { row, bytes: new TextEncoder().encode(JSON.stringify(row)).length };
      cached.set(id, entry);
    }
    bytes += entry.bytes;
    if (bytes > 1048576) return new Refusal();
    sessions.push(entry.row);
  }
  return { sessions: [...sessions, ...fact.left_out] };
}
