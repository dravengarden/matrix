// Generated from contract.tsp. Do not edit.
export class Refusal {
  readonly refused: true = true;
  readonly field: string;
  readonly rule: string;
  readonly value: unknown;
  constructor(field: string = "", rule: string = "invalid type", value?: unknown) {
    this.field = field;
    this.rule = rule;
    this.value = value;
  }
  at(field: string): Refusal {
    return new Refusal(field + (this.field === "" ? "" : "." + this.field), this.rule, this.value);
  }
}
const refusal = new Refusal();
function record(raw: unknown): raw is Readonly<Record<string, unknown>> {
  return typeof raw === "object" && raw !== null && !Array.isArray(raw)
    && (Object.getPrototypeOf(raw) === Object.prototype || Object.getPrototypeOf(raw) === null);
}

function array(raw: unknown): raw is readonly unknown[] { return Array.isArray(raw); }

declare const brand: unique symbol;

export type T_Action = { readonly tag: T_ActionTag; readonly n: T_Count; readonly at: T_Time; readonly trace: T_Trace; readonly name: T_ActionName; readonly session?: T_Id; readonly ms: T_Ms; readonly outcome: T_Word; readonly reason?: T_Word; readonly source?: T_Word; readonly stages: T_Stages };

export function decodeAction(raw: unknown): T_Action | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "n", "at", "trace", "name", "session", "ms", "outcome", "reason", "source", "stages"];
  for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "tag")) return new Refusal("tag", "required");
  const v_tag = decodeActionTag(raw["tag"]);
  if (v_tag instanceof Refusal) return v_tag.at("tag");
  if (!Object.hasOwn(raw, "n")) return new Refusal("n", "required");
  const v_n = decodeCount(raw["n"]);
  if (v_n instanceof Refusal) return v_n.at("n");
  if (!Object.hasOwn(raw, "at")) return new Refusal("at", "required");
  const v_at = decodeTime(raw["at"]);
  if (v_at instanceof Refusal) return v_at.at("at");
  if (!Object.hasOwn(raw, "trace")) return new Refusal("trace", "required");
  const v_trace = decodeTrace(raw["trace"]);
  if (v_trace instanceof Refusal) return v_trace.at("trace");
  if (!Object.hasOwn(raw, "name")) return new Refusal("name", "required");
  const v_name = decodeActionName(raw["name"]);
  if (v_name instanceof Refusal) return v_name.at("name");
  const v_session = Object.hasOwn(raw, "session") ? decodeId(raw["session"]) : undefined;
  if (v_session instanceof Refusal) return v_session.at("session");
  if (!Object.hasOwn(raw, "ms")) return new Refusal("ms", "required");
  const v_ms = decodeMs(raw["ms"]);
  if (v_ms instanceof Refusal) return v_ms.at("ms");
  if (!Object.hasOwn(raw, "outcome")) return new Refusal("outcome", "required");
  const v_outcome = decodeWord(raw["outcome"]);
  if (v_outcome instanceof Refusal) return v_outcome.at("outcome");
  const v_reason = Object.hasOwn(raw, "reason") ? decodeWord(raw["reason"]) : undefined;
  if (v_reason instanceof Refusal) return v_reason.at("reason");
  const v_source = Object.hasOwn(raw, "source") ? decodeWord(raw["source"]) : undefined;
  if (v_source instanceof Refusal) return v_source.at("source");
  if (!Object.hasOwn(raw, "stages")) return new Refusal("stages", "required");
  const v_stages = decodeStages(raw["stages"]);
  if (v_stages instanceof Refusal) return v_stages.at("stages");
  return { tag: v_tag, n: v_n, at: v_at, trace: v_trace, name: v_name, ...(v_session === undefined ? {} : { session: v_session }), ms: v_ms, outcome: v_outcome, ...(v_reason === undefined ? {} : { reason: v_reason }), ...(v_source === undefined ? {} : { source: v_source }), stages: v_stages };
}

export type T_ActionName = "app_open" | "line_open" | "session_switch" | "scrollback";

export function decodeActionName(raw: unknown): T_ActionName | Refusal {
  return raw === "app_open" || raw === "line_open" || raw === "session_switch" || raw === "scrollback" ? raw : new Refusal("", "app_open | line_open | session_switch | scrollback", raw);
}

export type T_ActionTag = "action";

export function decodeActionTag(raw: unknown): T_ActionTag | Refusal {
  return raw === "action" ? raw : refusal;
}

export type T_Asked = { readonly tag: T_AskedTag; readonly n: T_Count; readonly at: T_Time; readonly trace: T_Trace; readonly span: T_Span; readonly route: T_Route; readonly kind?: T_Word; readonly session?: T_Id; readonly operation?: T_Id; readonly attempt?: T_Count; readonly waited?: T_Ms; readonly stalled?: T_Ms; readonly connecting?: T_Ms; readonly first?: T_Ms; readonly ms: T_Ms; readonly bytes?: T_Bytes; readonly status?: T_Status; readonly outcome: T_Word; readonly reason?: T_Word; readonly purpose?: T_Word; readonly way?: T_Word };

export function decodeAsked(raw: unknown): T_Asked | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "n", "at", "trace", "span", "route", "kind", "session", "operation", "attempt", "waited", "stalled", "connecting", "first", "ms", "bytes", "status", "outcome", "reason", "purpose", "way"];
  for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "tag")) return new Refusal("tag", "required");
  const v_tag = decodeAskedTag(raw["tag"]);
  if (v_tag instanceof Refusal) return v_tag.at("tag");
  if (!Object.hasOwn(raw, "n")) return new Refusal("n", "required");
  const v_n = decodeCount(raw["n"]);
  if (v_n instanceof Refusal) return v_n.at("n");
  if (!Object.hasOwn(raw, "at")) return new Refusal("at", "required");
  const v_at = decodeTime(raw["at"]);
  if (v_at instanceof Refusal) return v_at.at("at");
  if (!Object.hasOwn(raw, "trace")) return new Refusal("trace", "required");
  const v_trace = decodeTrace(raw["trace"]);
  if (v_trace instanceof Refusal) return v_trace.at("trace");
  if (!Object.hasOwn(raw, "span")) return new Refusal("span", "required");
  const v_span = decodeSpan(raw["span"]);
  if (v_span instanceof Refusal) return v_span.at("span");
  if (!Object.hasOwn(raw, "route")) return new Refusal("route", "required");
  const v_route = decodeRoute(raw["route"]);
  if (v_route instanceof Refusal) return v_route.at("route");
  const v_kind = Object.hasOwn(raw, "kind") ? decodeWord(raw["kind"]) : undefined;
  if (v_kind instanceof Refusal) return v_kind.at("kind");
  const v_session = Object.hasOwn(raw, "session") ? decodeId(raw["session"]) : undefined;
  if (v_session instanceof Refusal) return v_session.at("session");
  const v_operation = Object.hasOwn(raw, "operation") ? decodeId(raw["operation"]) : undefined;
  if (v_operation instanceof Refusal) return v_operation.at("operation");
  const v_attempt = Object.hasOwn(raw, "attempt") ? decodeCount(raw["attempt"]) : undefined;
  if (v_attempt instanceof Refusal) return v_attempt.at("attempt");
  const v_waited = Object.hasOwn(raw, "waited") ? decodeMs(raw["waited"]) : undefined;
  if (v_waited instanceof Refusal) return v_waited.at("waited");
  const v_stalled = Object.hasOwn(raw, "stalled") ? decodeMs(raw["stalled"]) : undefined;
  if (v_stalled instanceof Refusal) return v_stalled.at("stalled");
  const v_connecting = Object.hasOwn(raw, "connecting") ? decodeMs(raw["connecting"]) : undefined;
  if (v_connecting instanceof Refusal) return v_connecting.at("connecting");
  const v_first = Object.hasOwn(raw, "first") ? decodeMs(raw["first"]) : undefined;
  if (v_first instanceof Refusal) return v_first.at("first");
  if (!Object.hasOwn(raw, "ms")) return new Refusal("ms", "required");
  const v_ms = decodeMs(raw["ms"]);
  if (v_ms instanceof Refusal) return v_ms.at("ms");
  const v_bytes = Object.hasOwn(raw, "bytes") ? decodeBytes(raw["bytes"]) : undefined;
  if (v_bytes instanceof Refusal) return v_bytes.at("bytes");
  const v_status = Object.hasOwn(raw, "status") ? decodeStatus(raw["status"]) : undefined;
  if (v_status instanceof Refusal) return v_status.at("status");
  if (!Object.hasOwn(raw, "outcome")) return new Refusal("outcome", "required");
  const v_outcome = decodeWord(raw["outcome"]);
  if (v_outcome instanceof Refusal) return v_outcome.at("outcome");
  const v_reason = Object.hasOwn(raw, "reason") ? decodeWord(raw["reason"]) : undefined;
  if (v_reason instanceof Refusal) return v_reason.at("reason");
  const v_purpose = Object.hasOwn(raw, "purpose") ? decodeWord(raw["purpose"]) : undefined;
  if (v_purpose instanceof Refusal) return v_purpose.at("purpose");
  const v_way = Object.hasOwn(raw, "way") ? decodeWord(raw["way"]) : undefined;
  if (v_way instanceof Refusal) return v_way.at("way");
  return { tag: v_tag, n: v_n, at: v_at, trace: v_trace, span: v_span, route: v_route, ...(v_kind === undefined ? {} : { kind: v_kind }), ...(v_session === undefined ? {} : { session: v_session }), ...(v_operation === undefined ? {} : { operation: v_operation }), ...(v_attempt === undefined ? {} : { attempt: v_attempt }), ...(v_waited === undefined ? {} : { waited: v_waited }), ...(v_stalled === undefined ? {} : { stalled: v_stalled }), ...(v_connecting === undefined ? {} : { connecting: v_connecting }), ...(v_first === undefined ? {} : { first: v_first }), ms: v_ms, ...(v_bytes === undefined ? {} : { bytes: v_bytes }), ...(v_status === undefined ? {} : { status: v_status }), outcome: v_outcome, ...(v_reason === undefined ? {} : { reason: v_reason }), ...(v_purpose === undefined ? {} : { purpose: v_purpose }), ...(v_way === undefined ? {} : { way: v_way }) };
}

export type T_AskedTag = "asked";

export function decodeAskedTag(raw: unknown): T_AskedTag | Refusal {
  return raw === "asked" ? raw : refusal;
}

export type T_Batch = { readonly page: T_Span; readonly sent: T_Time; readonly build: T_Build; readonly engine: T_Engine; readonly platform: T_Platform; readonly dropped: T_Count; readonly events: T_Events };

export function decodeBatch(raw: unknown): T_Batch | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["page", "sent", "build", "engine", "platform", "dropped", "events"];
  for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "page")) return new Refusal("page", "required");
  const v_page = decodeSpan(raw["page"]);
  if (v_page instanceof Refusal) return v_page.at("page");
  if (!Object.hasOwn(raw, "sent")) return new Refusal("sent", "required");
  const v_sent = decodeTime(raw["sent"]);
  if (v_sent instanceof Refusal) return v_sent.at("sent");
  if (!Object.hasOwn(raw, "build")) return new Refusal("build", "required");
  const v_build = decodeBuild(raw["build"]);
  if (v_build instanceof Refusal) return v_build.at("build");
  if (!Object.hasOwn(raw, "engine")) return new Refusal("engine", "required");
  const v_engine = decodeEngine(raw["engine"]);
  if (v_engine instanceof Refusal) return v_engine.at("engine");
  if (!Object.hasOwn(raw, "platform")) return new Refusal("platform", "required");
  const v_platform = decodePlatform(raw["platform"]);
  if (v_platform instanceof Refusal) return v_platform.at("platform");
  if (!Object.hasOwn(raw, "dropped")) return new Refusal("dropped", "required");
  const v_dropped = decodeCount(raw["dropped"]);
  if (v_dropped instanceof Refusal) return v_dropped.at("dropped");
  if (!Object.hasOwn(raw, "events")) return new Refusal("events", "required");
  const v_events = decodeEvents(raw["events"]);
  if (v_events instanceof Refusal) return v_events.at("events");
  return { page: v_page, sent: v_sent, build: v_build, engine: v_engine, platform: v_platform, dropped: v_dropped, events: v_events };
}

export type T_Build = string & { readonly [brand]: "Timings.Build" };

export function isBuild(raw: unknown): raw is T_Build {
  return typeof raw === "string" && raw.length > 0 && raw.length <= 64 && "abcdefghijklmnopqrstuvwxyz0123456789".includes(raw.charAt(0)) && Array.from(raw.slice(1)).every(c => "abcdefghijklmnopqrstuvwxyz0123456789.-".includes(c));
}
export function makeBuild(raw: unknown): T_Build | Refusal {
  return isBuild(raw) ? raw : new Refusal("", "Build", raw);
}

export function decodeBuild(raw: unknown): T_Build | Refusal {
  return makeBuild(raw);
}

export type T_Bytes = number & { readonly [brand]: "Timings.Bytes" };

export function isBytes(raw: unknown): raw is T_Bytes {
  return typeof raw === "number" && Number.isSafeInteger(raw) && raw >= 0 && raw <= 1073741824;
}
export function makeBytes(raw: unknown): T_Bytes | Refusal {
  return isBytes(raw) ? raw : new Refusal("", "Bytes", raw);
}

export function decodeBytes(raw: unknown): T_Bytes | Refusal {
  return makeBytes(raw);
}

export type T_Change = { readonly tag: T_ChangeTag; readonly n: T_Count; readonly at: T_Time; readonly trace: T_Trace; readonly name: T_ChangeName; readonly reason?: T_Word; readonly ms?: T_Ms };

export function decodeChange(raw: unknown): T_Change | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "n", "at", "trace", "name", "reason", "ms"];
  for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "tag")) return new Refusal("tag", "required");
  const v_tag = decodeChangeTag(raw["tag"]);
  if (v_tag instanceof Refusal) return v_tag.at("tag");
  if (!Object.hasOwn(raw, "n")) return new Refusal("n", "required");
  const v_n = decodeCount(raw["n"]);
  if (v_n instanceof Refusal) return v_n.at("n");
  if (!Object.hasOwn(raw, "at")) return new Refusal("at", "required");
  const v_at = decodeTime(raw["at"]);
  if (v_at instanceof Refusal) return v_at.at("at");
  if (!Object.hasOwn(raw, "trace")) return new Refusal("trace", "required");
  const v_trace = decodeTrace(raw["trace"]);
  if (v_trace instanceof Refusal) return v_trace.at("trace");
  if (!Object.hasOwn(raw, "name")) return new Refusal("name", "required");
  const v_name = decodeChangeName(raw["name"]);
  if (v_name instanceof Refusal) return v_name.at("name");
  const v_reason = Object.hasOwn(raw, "reason") ? decodeWord(raw["reason"]) : undefined;
  if (v_reason instanceof Refusal) return v_reason.at("reason");
  const v_ms = Object.hasOwn(raw, "ms") ? decodeMs(raw["ms"]) : undefined;
  if (v_ms instanceof Refusal) return v_ms.at("ms");
  return { tag: v_tag, n: v_n, at: v_at, trace: v_trace, name: v_name, ...(v_reason === undefined ? {} : { reason: v_reason }), ...(v_ms === undefined ? {} : { ms: v_ms }) };
}

export type T_ChangeName = "line_closed" | "hidden" | "shown" | "online" | "offline";

export function decodeChangeName(raw: unknown): T_ChangeName | Refusal {
  return raw === "line_closed" || raw === "hidden" || raw === "shown" || raw === "online" || raw === "offline" ? raw : new Refusal("", "line_closed | hidden | shown | online | offline", raw);
}

export type T_ChangeTag = "change";

export function decodeChangeTag(raw: unknown): T_ChangeTag | Refusal {
  return raw === "change" ? raw : refusal;
}

export type T_Code = string & { readonly [brand]: "Timings.Code" };

export function isCode(raw: unknown): raw is T_Code {
  return typeof raw === "string" && raw.length > 0 && raw.length <= 64 && "abcdefghijklmnopqrstuvwxyz".includes(raw.charAt(0)) && Array.from(raw.slice(1)).every(c => "abcdefghijklmnopqrstuvwxyz0123456789_.".includes(c));
}
export function makeCode(raw: unknown): T_Code | Refusal {
  return isCode(raw) ? raw : new Refusal("", "Code", raw);
}

export function decodeCode(raw: unknown): T_Code | Refusal {
  return makeCode(raw);
}

export type T_Contract = { readonly command: T_Batch };

export function decodeContract(raw: unknown): T_Contract | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["command"];
  for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "command")) return new Refusal("command", "required");
  const v_command = decodeBatch(raw["command"]);
  if (v_command instanceof Refusal) return v_command.at("command");
  return { command: v_command };
}

export type T_Count = number & { readonly [brand]: "Timings.Count" };

export function isCount(raw: unknown): raw is T_Count {
  return typeof raw === "number" && Number.isSafeInteger(raw) && raw >= 0 && raw <= 1000000;
}
export function makeCount(raw: unknown): T_Count | Refusal {
  return isCount(raw) ? raw : new Refusal("", "Count", raw);
}

export function decodeCount(raw: unknown): T_Count | Refusal {
  return makeCount(raw);
}

export type T_Engine = "blink" | "webkit" | "gecko" | "other";

export function decodeEngine(raw: unknown): T_Engine | Refusal {
  return raw === "blink" || raw === "webkit" || raw === "gecko" || raw === "other" ? raw : new Refusal("", "blink | webkit | gecko | other", raw);
}

export type T_Event = T_Asked | T_Action | T_Change | T_Fault | T_Smooth;

export function decodeEvent(raw: unknown): T_Event | Refusal {
  if (!record(raw) || !Object.hasOwn(raw, "tag")) return refusal;
  switch (raw["tag"]) {
    case "asked": return decodeAsked(raw);
    case "action": return decodeAction(raw);
    case "change": return decodeChange(raw);
    case "fault": return decodeFault(raw);
    case "smooth": return decodeSmooth(raw);
    default: return new Refusal("tag", "known variant", raw["tag"]);
  }
}

export type T_Events = readonly T_Event[];

export function decodeEvents(raw: unknown): T_Events | Refusal {
  if (!array(raw)) return new Refusal("", "array", raw);
  if (raw.length > 64) return new Refusal("", "length <= 64", raw.length);
  const values = new Array<T_Event>();
  for (const item of raw) {
    const value = decodeEvent(item);
    if (value instanceof Refusal) return value.at(String(values.length));
    values.push(value);
  }
  return values;
}

export type T_Fault = { readonly tag: T_FaultTag; readonly n: T_Count; readonly at: T_Time; readonly trace: T_Trace; readonly code: T_Code; readonly level: T_Word; readonly count: T_Count };

export function decodeFault(raw: unknown): T_Fault | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "n", "at", "trace", "code", "level", "count"];
  for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "tag")) return new Refusal("tag", "required");
  const v_tag = decodeFaultTag(raw["tag"]);
  if (v_tag instanceof Refusal) return v_tag.at("tag");
  if (!Object.hasOwn(raw, "n")) return new Refusal("n", "required");
  const v_n = decodeCount(raw["n"]);
  if (v_n instanceof Refusal) return v_n.at("n");
  if (!Object.hasOwn(raw, "at")) return new Refusal("at", "required");
  const v_at = decodeTime(raw["at"]);
  if (v_at instanceof Refusal) return v_at.at("at");
  if (!Object.hasOwn(raw, "trace")) return new Refusal("trace", "required");
  const v_trace = decodeTrace(raw["trace"]);
  if (v_trace instanceof Refusal) return v_trace.at("trace");
  if (!Object.hasOwn(raw, "code")) return new Refusal("code", "required");
  const v_code = decodeCode(raw["code"]);
  if (v_code instanceof Refusal) return v_code.at("code");
  if (!Object.hasOwn(raw, "level")) return new Refusal("level", "required");
  const v_level = decodeWord(raw["level"]);
  if (v_level instanceof Refusal) return v_level.at("level");
  if (!Object.hasOwn(raw, "count")) return new Refusal("count", "required");
  const v_count = decodeCount(raw["count"]);
  if (v_count instanceof Refusal) return v_count.at("count");
  return { tag: v_tag, n: v_n, at: v_at, trace: v_trace, code: v_code, level: v_level, count: v_count };
}

export type T_FaultTag = "fault";

export function decodeFaultTag(raw: unknown): T_FaultTag | Refusal {
  return raw === "fault" ? raw : refusal;
}

export type T_Id = string & { readonly [brand]: "Timings.Id" };

export function isId(raw: unknown): raw is T_Id {
  return typeof raw === "string" && raw.length > 0 && raw.length <= 128 && "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".includes(raw.charAt(0)) && Array.from(raw.slice(1)).every(c => "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".includes(c));
}
export function makeId(raw: unknown): T_Id | Refusal {
  return isId(raw) ? raw : new Refusal("", "Id", raw);
}

export function decodeId(raw: unknown): T_Id | Refusal {
  return makeId(raw);
}

export type T_Ms = number & { readonly [brand]: "Timings.Ms" };

export function isMs(raw: unknown): raw is T_Ms {
  return typeof raw === "number" && Number.isSafeInteger(raw) && raw >= 0 && raw <= 86400000;
}
export function makeMs(raw: unknown): T_Ms | Refusal {
  return isMs(raw) ? raw : new Refusal("", "Ms", raw);
}

export function decodeMs(raw: unknown): T_Ms | Refusal {
  return makeMs(raw);
}

export type T_Platform = "ios" | "macos" | "web";

export function decodePlatform(raw: unknown): T_Platform | Refusal {
  return raw === "ios" || raw === "macos" || raw === "web" ? raw : new Refusal("", "ios | macos | web", raw);
}

export type T_Route = string & { readonly [brand]: "Timings.Route" };

export function isRoute(raw: unknown): raw is T_Route {
  return typeof raw === "string" && raw.length > 0 && raw.length <= 48 && "abcdefghijklmnopqrstuvwxyz".includes(raw.charAt(0)) && Array.from(raw.slice(1)).every(c => "abcdefghijklmnopqrstuvwxyz/-_".includes(c));
}
export function makeRoute(raw: unknown): T_Route | Refusal {
  return isRoute(raw) ? raw : new Refusal("", "Route", raw);
}

export function decodeRoute(raw: unknown): T_Route | Refusal {
  return makeRoute(raw);
}

export type T_Smooth = { readonly tag: T_SmoothTag; readonly n: T_Count; readonly at: T_Time; readonly trace: T_Trace; readonly during: T_Word; readonly ms: T_Ms; readonly tasks?: T_Count; readonly blocked?: T_Ms; readonly worst: T_Ms; readonly frames?: T_Count; readonly late?: T_Count; readonly input?: T_Ms };

export function decodeSmooth(raw: unknown): T_Smooth | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "n", "at", "trace", "during", "ms", "tasks", "blocked", "worst", "frames", "late", "input"];
  for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "tag")) return new Refusal("tag", "required");
  const v_tag = decodeSmoothTag(raw["tag"]);
  if (v_tag instanceof Refusal) return v_tag.at("tag");
  if (!Object.hasOwn(raw, "n")) return new Refusal("n", "required");
  const v_n = decodeCount(raw["n"]);
  if (v_n instanceof Refusal) return v_n.at("n");
  if (!Object.hasOwn(raw, "at")) return new Refusal("at", "required");
  const v_at = decodeTime(raw["at"]);
  if (v_at instanceof Refusal) return v_at.at("at");
  if (!Object.hasOwn(raw, "trace")) return new Refusal("trace", "required");
  const v_trace = decodeTrace(raw["trace"]);
  if (v_trace instanceof Refusal) return v_trace.at("trace");
  if (!Object.hasOwn(raw, "during")) return new Refusal("during", "required");
  const v_during = decodeWord(raw["during"]);
  if (v_during instanceof Refusal) return v_during.at("during");
  if (!Object.hasOwn(raw, "ms")) return new Refusal("ms", "required");
  const v_ms = decodeMs(raw["ms"]);
  if (v_ms instanceof Refusal) return v_ms.at("ms");
  const v_tasks = Object.hasOwn(raw, "tasks") ? decodeCount(raw["tasks"]) : undefined;
  if (v_tasks instanceof Refusal) return v_tasks.at("tasks");
  const v_blocked = Object.hasOwn(raw, "blocked") ? decodeMs(raw["blocked"]) : undefined;
  if (v_blocked instanceof Refusal) return v_blocked.at("blocked");
  if (!Object.hasOwn(raw, "worst")) return new Refusal("worst", "required");
  const v_worst = decodeMs(raw["worst"]);
  if (v_worst instanceof Refusal) return v_worst.at("worst");
  const v_frames = Object.hasOwn(raw, "frames") ? decodeCount(raw["frames"]) : undefined;
  if (v_frames instanceof Refusal) return v_frames.at("frames");
  const v_late = Object.hasOwn(raw, "late") ? decodeCount(raw["late"]) : undefined;
  if (v_late instanceof Refusal) return v_late.at("late");
  const v_input = Object.hasOwn(raw, "input") ? decodeMs(raw["input"]) : undefined;
  if (v_input instanceof Refusal) return v_input.at("input");
  return { tag: v_tag, n: v_n, at: v_at, trace: v_trace, during: v_during, ms: v_ms, ...(v_tasks === undefined ? {} : { tasks: v_tasks }), ...(v_blocked === undefined ? {} : { blocked: v_blocked }), worst: v_worst, ...(v_frames === undefined ? {} : { frames: v_frames }), ...(v_late === undefined ? {} : { late: v_late }), ...(v_input === undefined ? {} : { input: v_input }) };
}

export type T_SmoothTag = "smooth";

export function decodeSmoothTag(raw: unknown): T_SmoothTag | Refusal {
  return raw === "smooth" ? raw : refusal;
}

export type T_Span = string & { readonly [brand]: "Timings.Span" };

export function isSpan(raw: unknown): raw is T_Span {
  return typeof raw === "string" && raw.length > 0 && raw.length <= 16 && "0123456789abcdef".includes(raw.charAt(0)) && Array.from(raw.slice(1)).every(c => "0123456789abcdef".includes(c));
}
export function makeSpan(raw: unknown): T_Span | Refusal {
  return isSpan(raw) ? raw : new Refusal("", "Span", raw);
}

export function decodeSpan(raw: unknown): T_Span | Refusal {
  return makeSpan(raw);
}

export type T_Stage = { readonly name: T_Word; readonly ms: T_Ms };

export function decodeStage(raw: unknown): T_Stage | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["name", "ms"];
  for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "name")) return new Refusal("name", "required");
  const v_name = decodeWord(raw["name"]);
  if (v_name instanceof Refusal) return v_name.at("name");
  if (!Object.hasOwn(raw, "ms")) return new Refusal("ms", "required");
  const v_ms = decodeMs(raw["ms"]);
  if (v_ms instanceof Refusal) return v_ms.at("ms");
  return { name: v_name, ms: v_ms };
}

export type T_Stages = readonly T_Stage[];

export function decodeStages(raw: unknown): T_Stages | Refusal {
  if (!array(raw)) return new Refusal("", "array", raw);
  if (raw.length > 16) return new Refusal("", "length <= 16", raw.length);
  const values = new Array<T_Stage>();
  for (const item of raw) {
    const value = decodeStage(item);
    if (value instanceof Refusal) return value.at(String(values.length));
    values.push(value);
  }
  return values;
}

export type T_Status = number & { readonly [brand]: "Timings.Status" };

export function isStatus(raw: unknown): raw is T_Status {
  return typeof raw === "number" && Number.isSafeInteger(raw) && raw >= 100 && raw <= 599;
}
export function makeStatus(raw: unknown): T_Status | Refusal {
  return isStatus(raw) ? raw : new Refusal("", "Status", raw);
}

export function decodeStatus(raw: unknown): T_Status | Refusal {
  return makeStatus(raw);
}

export type T_Time = number & { readonly [brand]: "Timings.Time" };

export function isTime(raw: unknown): raw is T_Time {
  return typeof raw === "number" && Number.isSafeInteger(raw) && raw >= 0 && raw <= 9007199254740991;
}
export function makeTime(raw: unknown): T_Time | Refusal {
  return isTime(raw) ? raw : new Refusal("", "Time", raw);
}

export function decodeTime(raw: unknown): T_Time | Refusal {
  return makeTime(raw);
}

export type T_Trace = string & { readonly [brand]: "Timings.Trace" };

export function isTrace(raw: unknown): raw is T_Trace {
  return typeof raw === "string" && raw.length > 0 && raw.length <= 32 && "0123456789abcdef".includes(raw.charAt(0)) && Array.from(raw.slice(1)).every(c => "0123456789abcdef".includes(c));
}
export function makeTrace(raw: unknown): T_Trace | Refusal {
  return isTrace(raw) ? raw : new Refusal("", "Trace", raw);
}

export function decodeTrace(raw: unknown): T_Trace | Refusal {
  return makeTrace(raw);
}

export type T_Word = string & { readonly [brand]: "Timings.Word" };

export function isWord(raw: unknown): raw is T_Word {
  return typeof raw === "string" && raw.length > 0 && raw.length <= 32 && "abcdefghijklmnopqrstuvwxyz".includes(raw.charAt(0)) && Array.from(raw.slice(1)).every(c => "abcdefghijklmnopqrstuvwxyz_".includes(c));
}
export function makeWord(raw: unknown): T_Word | Refusal {
  return isWord(raw) ? raw : new Refusal("", "Word", raw);
}

export function decodeWord(raw: unknown): T_Word | Refusal {
  return makeWord(raw);
}
