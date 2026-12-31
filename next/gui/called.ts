import { nonEmpty } from "./truth.ts";
// The calls a session made, in the shape the present views read. Each one is
// the session it runs in, so everything here comes from the list the page has
// already. Nothing stops or removes a call.
import { array, record, type T_RecordPage, type T_Summary } from "../crates/service/contract.generated.ts";
import { selectionResult } from "./selection.ts";
import type { Service } from "./service.ts";
import type { Json } from "./wire.ts";

const refuse = (status: number, reason: string): Response =>
  Response.json({ error: reason, code: null }, { status });

/** The two reads of the present views, for a new session. */
export function callRead(path: string): { session: string; call?: string } | undefined {
  const found = /^\/api\/sessions\/(n-[^/]+)\/calls(?:\/(?!approval$|dismiss$)([^/]+))?$/.exec(path);
  const session = found?.[1];
  const call = found?.[2];
  return session === undefined ? undefined : { session, ...(call === undefined ? {} : { call }) };
}

type Called = T_Summary & { readonly call: NonNullable<T_Summary["call"]> };

/** An outcome nobody knows and a call that waits for a person are both open. */
function state({ approvals, call, questions }: Called): string {
  switch (call.state) {
    case "open":
      return approvals + questions > 0 ? "waiting_input" : "running";
    case "finished":
      return "completed";
    case "stopped":
      return "cancelled";
    case "failed":
      return "failed";
    case "unclear":
    case "needs_person":
      return "waiting_input";
  }
}

function configuration({ options }: T_Summary): Json | null {
  const rows: readonly unknown[] = array(options) ? options : [];
  const now = (...ids: string[]): Json =>
    rows
      .filter(record)
      .find((option) => ids.some((id) => id === option["id"])) ?? {};
  const model = now("model")["currentValue"];
  const effort = now("reasoning_effort", "effort", "thought_level")["currentValue"];
  if (typeof model !== "string") return null;
  return { model, ...(typeof effort === "string" ? { reasoning_effort: effort } : {}) };
}

/** The Machine of a call and the name a person reads for it. */
export interface Placed {
  readonly id: string | undefined;
  readonly name: string | undefined;
  readonly account: string | undefined;
}

function shown(row: Called, { id: machine, name, account }: Placed): Json {
  const { call, session } = row;
  const { purpose } = call;
  return {
    call_id: call.id,
    request_id: call.id,
    provider: row.provider,
    ...(account === undefined ? {} : { provider_account_id: "bound-" + account }),
    purpose,
    ...((call.preset != null && call.preset !== "") ? {preset:call.preset} : {}),
    labels: { title: (nonEmpty(row.title) ?? session) + ((call.preset != null && call.preset !== "") ? " · " + call.preset : ""),
      ...(call.selection != null ? {review_task:call.selection.task, review_base:call.selection.captured.base} : {}) },
    ...(call.selection != null ? {input_files:[{path:call.selection.captured.path,blob:call.selection.captured.blob}]} : {}),
    placement: { parent_session_id: row.parent, machine_id: machine ?? "local", workspace_id: row.project ?? "" },
    child_session_id: session,
    state: state(row),
    created_at_ms: row.created_ms,
    updated_at_ms: row.changed_ms,
    configuration: configuration(row),
    // Its conversation can be read from the start on.
    input_revision: session,
    has_result: call.state === "finished",
    runtime_machine_id: machine ?? null,
    ...(name === undefined || name === machine ? {} : { machine_name: name }),
    provider_version: null,
    cancel_requested: false,
    error:
      call.state === "unclear"
        ? { code: "outcome_unclear", detail: "A person must look." }
        : null,
  };
}

/** What the text of a review does not say by itself: that it is cut, or not all. */
function unread(result: Json): string {
  const { text, earlier, truncated } = result;
  if (typeof text !== "string" || text.trim() === "") return "It ended without an answer.";
  const there = "in the conversation of the reviewer.";
  if (truncated === true)
    return `Its answer is too long to be read as findings. Only its first ${text.length} characters are shown. All of it is ${there}`;
  const more = typeof earlier === "number" ? ` ${earlier} earlier messages are not shown. They are ${there}` : "";
  return "Its answer could not be read as findings. It is shown as text." + more;
}

/** Answers one of the reads. `reply` reads the last answer of the session a call runs in. */
export async function answerCalls(
  asked: { readonly session: string; readonly call?: string },
  rows: readonly T_Summary[],
  reply: (session: string) => Promise<T_RecordPage>,
  service: Service,
  machine: (row: T_Summary) => Placed,
): Promise<Response> {
  const { call, session } = asked;
  if (rows.find((row) => row.session === session)?.calls !== true)
    return refuse(404, "Calls are not available here");
  const calls = rows.filter(
    (row): row is Called => row.call !== undefined && row.parent === session && row.session !== session,
  );
  if (call === undefined)
    return Response.json({
      calls: calls.sort((a, b) => b.created_ms - a.created_ms).map((row) => shown(row, machine(row))),
    });
  const row = calls.find((one) => one.call.id === call);
  if (row === undefined) return refuse(404, "This call is not in the list");
  if (row.call.selection != null && row.call.state === "finished") {
    try {
      const result = await selectionResult(service, session, row.call.id, row.call.selection.captured.path);
      // The person reads as text what cannot mark lines.
      const error = result["structured"] === undefined
        ? {error:{code:"review_incomplete",detail:unread(result)}} : {};
      return Response.json({call:{...shown(row, machine(row)),...error,result}});
    } catch {
      return refuse(503, "Review result unavailable");
    }
  }
  const done = row.call.state === "finished" ? await reply(row.session) : undefined;
  const last = done?.items.findLast((item) => item.state.tag === "delivered")?.state;
  return Response.json({
    call: { ...shown(row, machine(row)), result: last?.tag === "delivered" ? { text: last.reply } : null },
  });
}
