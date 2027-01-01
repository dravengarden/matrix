// What the sessions that one session started or asked are doing, and what they
// ask the person. The page reads it under the name of the old list of watches.
// An answer goes to the child itself, as from its own page.
import {
  array, decodeDelegated, decodeDelegatedAsk, fromService, record, Refusal,
  type T_DelegatedInput, type T_DelegatedWatch, type T_Summary,
} from "../crates/service/contract.generated.ts";
import { presets } from "./contextDisplay.ts";
import type { Route } from "./more.ts";
import type { Call } from "./service.ts";
import { shown, type Json } from "./wire.ts";

/** What a line knows about its list. */
export interface Family {
  readonly rows: readonly T_Summary[];
  readonly choice: unknown;
  readonly title: (row: T_Summary) => string;
  /** The link to a parent was cut by hand. */
  readonly detached: (session: string) => boolean;
  /** Both show in one folder, or the child was never put into one. */
  readonly together: (child: T_Summary, root: T_Summary) => boolean;
  /** Reached through the calls of its parent, never as a row. */
  readonly managed: (row: T_Summary) => boolean;
  /** What the worker of this session is set to. */
  readonly options: (row: T_Summary) => unknown;
}

const asks = (row: T_Summary): boolean => row.approvals + row.questions > 0;
const parentOf = (row: T_Summary): string | undefined =>
  row.parent !== undefined && row.parent !== row.session ? row.parent : row.forked?.session;
const relation = (row: T_Summary): "delegation" | "spawned" | "forked" =>
  row.call !== undefined && row.parent !== undefined ? "spawned"
    : row.parent !== undefined && row.parent !== row.session ? "delegation" : "forked";

/** The rows that the page folds below this one, by the rule of its sidebar. */
export function folded(family: Family, root: string): T_Summary[] {
  const rows = new Map<string, T_Summary>(family.rows
    .filter((row) => row.trashed_ms === undefined && row.automation === undefined && !family.managed(row))
    .map((row) => [row.session, row]));
  return [...rows.values()].filter((child) => {
    const seen = new Set<string>();
    let row = child;
    while (!family.detached(row.session)) {
      seen.add(row.session);
      const parent = rows.get(parentOf(row) ?? "");
      if (parent === undefined) break;
      if (seen.has(parent.session)) return false;
      row = parent;
    }
    return row !== child && row.session === root && family.together(child, row);
  });
}

const LINE = /[\r\n\u0085\u2028\u2029]/u;
const line = (text: string): string => Array.from((text.split(LINE)[0] ?? "").trim()).slice(0, 120).join("");
// The value of any other argument can be a file, an edit or a patch.
const VALUES = new Set(["command", "cmd", "description", "path", "file_path", "filePath", "cwd",
  "directory", "query", "pattern", "question", "action", "operation"]);

/** One request as the old server described it, see attention/input.rs. */
function input({ child, request, position, frame }: T_DelegatedInput): Json {
  const stored = frame === undefined ? undefined : shown(child, { position, frame });
  const asked = stored?.tag === "envelope" && stored.envelope.kind === "permission_request" ? stored.envelope : undefined;
  const tool = record(asked?.tool_call) ? asked.tool_call : {};
  const raw = record(tool["rawInput"]) ? tool["rawInput"] : {};
  const form = record(tool["_cowboy"]) ? tool["_cowboy"]["elicitation"] : undefined;
  const question = form !== undefined || (typeof raw["question"] === "string" && array(raw["options"]));
  const title = line(typeof tool["title"] === "string" ? tool["title"]
    : question ? "Question" : "Permission requested");
  const [first] = Object.entries(raw);
  const argument = first === undefined ? "" : line(first[0]) +
    (VALUES.has(first[0]) && typeof first[1] === "string" ? ": " + line(first[1]) : "");
  const summary = title + (argument === "" ? ""
    : "\n" + Array.from(argument).slice(0, 239 - Array.from(title).length).join(""));
  return {
    child,
    request_id: asked?.request_id ?? request,
    seq: position,
    kind: question ? "question" : "permission",
    title,
    summary,
    // A request that is too large to show has no invented choices.
    options: (array(asked?.options) ? asked.options : []).flatMap((option) =>
      record(option) && typeof option["optionId"] === "string" && typeof option["name"] === "string" &&
        typeof option["kind"] === "string"
        ? [{ id: option["optionId"], label: option["name"], kind: option["kind"] }] : []),
    ...(form === undefined ? {} : { elicitation: form }),
  };
}

const REMINDER_MS = 2 * 60 * 1000;
type Shown = { readonly since: number; readonly input: Json };

function reminder(watch: T_DelegatedWatch, kind: string | null, since: number | undefined, now: number): Json | null {
  const due = since === undefined ? Infinity : Math.max(since, watch.started) + REMINDER_MS;
  if (due <= now && (watch.idle_told ?? 0) < due) return { kind, at_ms: due };
  return watch.idle_told === undefined ? null : { kind: "idle", at_ms: watch.idle_told };
}

function view(session: string, watch: T_DelegatedWatch, row: T_Summary, asked: readonly Shown[], family: Family, now: number): Json {
  const values = new Map<unknown, unknown>();
  const options = family.options(row);
  for (const option of array(options) ? options : [])
    if (record(option)) values.set(option["id"], option["currentValue"]);
  const text = (...ids: string[]): string | null => {
    for (const id of ids) {
      const value = values.get(id);
      if (typeof value === "string") return value;
    }
    return null;
  };
  const preset = presets(row.provider, family.choice).find((p) => {
    const wanted = record(p) && record(p["values"]) ? Object.entries(p["values"]) : [];
    return wanted.length > 0 && wanted.every(([id, value]) => values.get(id) === value);
  });
  const first = (kind: string): Shown | undefined => asked.find((a) => a.input["kind"] === kind);
  const open = first("permission") ?? first("question");
  const attention = watch.offline ? "offline" : first("permission") !== undefined || (open === undefined && row.approvals > 0)
    ? "approval" : open !== undefined || row.questions > 0 ? "question" : null;
  return {
    sender: session,
    target: watch.child,
    prompt: watch.prompt,
    kind: watch.created ? "create" : "submit",
    task_id: watch.task ?? null,
    started_at_ms: watch.started,
    state: watch.running ? "running" : "queued",
    attention,
    ...(attention === null || attention === "offline" || open === undefined ? {} : { attention_since_ms: open.since }),
    last_reminder: reminder(watch, attention, attention === "offline" ? undefined : open?.since, now),
    preset: record(preset) && typeof preset["name"] === "string" ? preset["name"] : null,
    provider: row.provider,
    model: text("model"),
    reasoning: text("reasoning_effort", "effort", "thought_level"),
    // Another session that was only asked something shows its state. Its
    // requests are answered there.
    inputs: watch.task !== undefined || relation(row) === "delegation" ? asked.map((a) => a.input) : [],
  };
}

export class Watches {
  /** Who was watched from the sessions that the page reads. */
  readonly #read = new Map<string, ReadonlySet<string>>();
  readonly #last = new Map<string, string>();

  async read(call: Call, session: string, family: Family, signal: AbortSignal): Promise<Response> {
    const children = folded(family, session).filter(asks).slice(0, 128);
    const ask = decodeDelegatedAsk({ session, children: children.map((row) => row.session) });
    if (ask instanceof Refusal) return new Response(null, { status: 404 });
    const reply = await call("/v1/delegated", {
      method: "POST", headers: { "content-type": "application/json" }, body: JSON.stringify(ask), signal,
    });
    if (!reply.ok) return reply;
    const body: unknown = await reply.json();
    const answer = fromService(() => decodeDelegated(body));
    if (answer instanceof Refusal) return new Response(null, { status: 502 });
    const rows = new Map<string, T_Summary>(family.rows.map((row) => [row.session, row]));
    const inputs = new Map<string, Shown[]>();
    for (const asked of answer.inputs)
      inputs.set(asked.child, [...inputs.get(asked.child) ?? [], { since: asked.since, input: input(asked) }]);
    if (this.#read.size >= 64) this.#read.clear();
    this.#read.set(session, new Set(answer.watches.map((w) => w.child)));
    const now = Date.now();
    const tasks = new Map<string, string>(answer.watches.flatMap((w) => w.task === undefined ? [] : [[w.child, w.task]]));
    return Response.json({
      watches: answer.watches.flatMap((watch) => {
        const row = rows.get(watch.child);
        return row === undefined ? [] : [view(session, watch, row, inputs.get(watch.child) ?? [], family, now)];
      }),
      child_inputs: children.flatMap((row) => (inputs.get(row.session) ?? []).map((asked) => ({
        child: row.session, task: tasks.get(row.session) ?? family.title(row), relation: relation(row), input: asked.input,
      }))),
    });
  }

  /** The sessions whose answer is out of date after this row. */
  changed(row: T_Summary): string[] {
    const { session } = row;
    const state = JSON.stringify([row.watching, row.activity, row.queued, row.approvals, row.questions,
      asks(row) ? row.order ?? row.changed_ms : 0]);
    const before = this.#last.get(session);
    if (before === state) return [];
    this.#last.set(session, state);
    return [...this.#read].filter(([parent, children]) =>
      parent === session || children.has(session) || asks(row)).map(([parent]) => parent);
  }
}

/** `GET /api/sessions/{id}/watches` */
export const watches: Route = ({ req, url, app, ready }) => {
  const session = /^\/api\/sessions\/(n-[A-Za-z0-9_.:-]+)\/watches$/u.exec(url.pathname)?.[1];
  if (session === undefined || req.method !== "GET" || url.search !== "") return undefined;
  return (async () => {
    await ready();
    const matrix = app.active?.connected();
    if (matrix === undefined) return app.no("Not connected.", 503);
    // An older service does not tell. The page then shows none.
    if (!record(app.choice) || app.choice["delegated"] !== true) return new Response(null, { status: 404 });
    return matrix.watches.read(app.call, session, matrix.family(), req.signal);
  })();
};
