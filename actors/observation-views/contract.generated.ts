// Generated from contract.tsp. Do not edit.
export class Refusal {
  readonly refused: true = true;
}
const refusal = new Refusal();
function record(raw: unknown): raw is Readonly<Record<string, unknown>> {
  return typeof raw === "object" && raw !== null && !Array.isArray(raw)
    && (Object.getPrototypeOf(raw) === Object.prototype || Object.getPrototypeOf(raw) === null);
}

function array(raw: unknown): raw is readonly unknown[] { return Array.isArray(raw); }

declare const brand: unique symbol;

export type T_Accounts = readonly T_Summary[];

export function decodeAccounts(raw: unknown): T_Accounts | Refusal {
  if (!array(raw) || raw.length > 100) return refusal;
  const values = new Array<T_Summary>();
  for (const item of raw) {
    const value = decodeSummary(item);
    if (value instanceof Refusal) return refusal;
    values.push(value);
  }
  return values;
}

export type T_Answer = T_Selected | T_Listed | T_ReadAnswer | T_Problem;

export function decodeAnswer(raw: unknown): T_Answer | Refusal {
  if (!record(raw) || !Object.hasOwn(raw, "tag")) return refusal;
  switch (raw["tag"]) {
    case "page": return decodeSelected(raw);
    case "list": return decodeListed(raw);
    case "read": return decodeReadAnswer(raw);
    case "error": return decodeProblem(raw);
    default: return refusal;
  }
}

export type T_Binding = { readonly account: T_Label; readonly label: T_Label };

export function decodeBinding(raw: unknown): T_Binding | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["account", "label"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "account")) return refusal;
  const v_account = decodeLabel(raw["account"]);
  if (v_account instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "label")) return refusal;
  const v_label = decodeLabel(raw["label"]);
  if (v_label instanceof Refusal) return refusal;
  return { account: v_account, label: v_label };
}

export type T_Bindings = readonly T_Binding[];

export function decodeBindings(raw: unknown): T_Bindings | Refusal {
  if (!array(raw) || raw.length > 4096) return refusal;
  const values = new Array<T_Binding>();
  for (const item of raw) {
    const value = decodeBinding(item);
    if (value instanceof Refusal) return refusal;
    values.push(value);
  }
  return values;
}

export type T_BoolArg = T_Flag | null;

export function decodeBoolArg(raw: unknown): T_BoolArg | Refusal {
  return raw === null ? null : decodeFlag(raw);
}

export type T_Command = { readonly nowMs: T_Time; readonly facts: T_Facts };

export function decodeCommand(raw: unknown): T_Command | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["nowMs", "facts"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "nowMs")) return refusal;
  const v_nowMs = decodeTime(raw["nowMs"]);
  if (v_nowMs instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "facts")) return refusal;
  const v_facts = decodeFacts(raw["facts"]);
  if (v_facts instanceof Refusal) return refusal;
  return { nowMs: v_nowMs, facts: v_facts };
}

export type T_Contract = { readonly command: T_Command };

export function decodeContract(raw: unknown): T_Contract | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["command"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "command")) return refusal;
  const v_command = decodeCommand(raw["command"]);
  if (v_command instanceof Refusal) return refusal;
  return { command: v_command };
}

export type T_Detail = { readonly account: T_Label; readonly label: T_Label; readonly status: T_Label; readonly source: T_Maybe; readonly observed_at_ms: T_Position; readonly refresh: T_MaybeRefresh; readonly refreshing: T_Flag; readonly error: T_Maybe; readonly section: T_Section; readonly available: T_Flag; readonly page: T_Selection };

export function decodeDetail(raw: unknown): T_Detail | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["account", "label", "status", "source", "observed_at_ms", "refresh", "refreshing", "error", "section", "available", "page"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "account")) return refusal;
  const v_account = decodeLabel(raw["account"]);
  if (v_account instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "label")) return refusal;
  const v_label = decodeLabel(raw["label"]);
  if (v_label instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "status")) return refusal;
  const v_status = decodeLabel(raw["status"]);
  if (v_status instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "source")) return refusal;
  const v_source = decodeMaybe(raw["source"]);
  if (v_source instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "observed_at_ms")) return refusal;
  const v_observed_at_ms = decodePosition(raw["observed_at_ms"]);
  if (v_observed_at_ms instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "refresh")) return refusal;
  const v_refresh = decodeMaybeRefresh(raw["refresh"]);
  if (v_refresh instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "refreshing")) return refusal;
  const v_refreshing = decodeFlag(raw["refreshing"]);
  if (v_refreshing instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "error")) return refusal;
  const v_error = decodeMaybe(raw["error"]);
  if (v_error instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "section")) return refusal;
  const v_section = decodeSection(raw["section"]);
  if (v_section instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "available")) return refusal;
  const v_available = decodeFlag(raw["available"]);
  if (v_available instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "page")) return refusal;
  const v_page = decodeSelection(raw["page"]);
  if (v_page instanceof Refusal) return refusal;
  return { account: v_account, label: v_label, status: v_status, source: v_source, observed_at_ms: v_observed_at_ms, refresh: v_refresh, refreshing: v_refreshing, error: v_error, section: v_section, available: v_available, page: v_page };
}

export type T_ErrorTag = "error";

export function decodeErrorTag(raw: unknown): T_ErrorTag | Refusal {
  return raw === "error" ? raw : refusal;
}

export type T_Fact = T_Select | T_Page | T_Listing | T_Read;

export function decodeFact(raw: unknown): T_Fact | Refusal {
  if (!record(raw) || !Object.hasOwn(raw, "tag")) return refusal;
  switch (raw["tag"]) {
    case "select": return decodeSelect(raw);
    case "page": return decodePage(raw);
    case "list": return decodeListing(raw);
    case "read": return decodeRead(raw);
    default: return refusal;
  }
}

export type T_Facts = readonly T_Fact[];

export function decodeFacts(raw: unknown): T_Facts | Refusal {
  if (!array(raw) || raw.length > 1) return refusal;
  const values = new Array<T_Fact>();
  for (const item of raw) {
    const value = decodeFact(item);
    if (value instanceof Refusal) return refusal;
    values.push(value);
  }
  return values;
}

export type T_Flag = boolean;

export function decodeFlag(raw: unknown): T_Flag | Refusal {
  return typeof raw === "boolean" ? raw : refusal;
}

export type T_JsonText = string & { readonly [brand]: "ObservationViews.JsonText" };

export function isJsonText(raw: unknown): raw is T_JsonText {
  return typeof raw === "string" && raw.isWellFormed() && Array.from(raw).length <= 1048576;
}
export function makeJsonText(raw: unknown): T_JsonText | Refusal {
  return isJsonText(raw) ? raw : refusal;
}

export function decodeJsonText(raw: unknown): T_JsonText | Refusal {
  return makeJsonText(raw);
}

export type T_Kind = "array" | "object" | "value" | "string";

export function decodeKind(raw: unknown): T_Kind | Refusal {
  return raw === "array" || raw === "object" || raw === "value" || raw === "string" ? raw : refusal;
}

export type T_Label = string & { readonly [brand]: "ObservationViews.Label" };

export function isLabel(raw: unknown): raw is T_Label {
  return typeof raw === "string" && raw.isWellFormed() && Array.from(raw).length <= 65536;
}
export function makeLabel(raw: unknown): T_Label | Refusal {
  return isLabel(raw) ? raw : refusal;
}

export function decodeLabel(raw: unknown): T_Label | Refusal {
  return makeLabel(raw);
}

export type T_Labels = readonly T_Label[];

export function decodeLabels(raw: unknown): T_Labels | Refusal {
  if (!array(raw) || raw.length > 4096) return refusal;
  const values = new Array<T_Label>();
  for (const item of raw) {
    const value = decodeLabel(item);
    if (value instanceof Refusal) return refusal;
    values.push(value);
  }
  return values;
}

export type T_ListArgs = { readonly after?: T_Maybe; readonly limit?: T_NumberArg };

export function decodeListArgs(raw: unknown): T_ListArgs | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["after", "limit"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  const v_after = Object.hasOwn(raw, "after") ? decodeMaybe(raw["after"]) : undefined;
  if (v_after instanceof Refusal) return refusal;
  const v_limit = Object.hasOwn(raw, "limit") ? decodeNumberArg(raw["limit"]) : undefined;
  if (v_limit instanceof Refusal) return refusal;
  return { ...(v_after === undefined ? {} : { after: v_after }), ...(v_limit === undefined ? {} : { limit: v_limit }) };
}

export type T_ListTag = "list";

export function decodeListTag(raw: unknown): T_ListTag | Refusal {
  return raw === "list" ? raw : refusal;
}

export type T_ListValue = { readonly accounts: T_Accounts; readonly next: T_Maybe; readonly next_refresh_at_ms: T_Signed; readonly refresh_interval_ms: T_Time };

export function decodeListValue(raw: unknown): T_ListValue | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["accounts", "next", "next_refresh_at_ms", "refresh_interval_ms"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "accounts")) return refusal;
  const v_accounts = decodeAccounts(raw["accounts"]);
  if (v_accounts instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "next")) return refusal;
  const v_next = decodeMaybe(raw["next"]);
  if (v_next instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "next_refresh_at_ms")) return refusal;
  const v_next_refresh_at_ms = decodeSigned(raw["next_refresh_at_ms"]);
  if (v_next_refresh_at_ms instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "refresh_interval_ms")) return refusal;
  const v_refresh_interval_ms = decodeTime(raw["refresh_interval_ms"]);
  if (v_refresh_interval_ms instanceof Refusal) return refusal;
  return { accounts: v_accounts, next: v_next, next_refresh_at_ms: v_next_refresh_at_ms, refresh_interval_ms: v_refresh_interval_ms };
}

export type T_Listed = { readonly tag: T_ListTag; readonly value: T_ListValue };

export function decodeListed(raw: unknown): T_Listed | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "value"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "tag")) return refusal;
  const v_tag = decodeListTag(raw["tag"]);
  if (v_tag instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "value")) return refusal;
  const v_value = decodeListValue(raw["value"]);
  if (v_value instanceof Refusal) return refusal;
  return { tag: v_tag, value: v_value };
}

export type T_Listing = { readonly tag: T_ListTag; readonly args: T_ListArgs; readonly bindings: T_Bindings; readonly observations: T_Observations; readonly refreshing: T_Labels; readonly nextRefresh: T_Signed; readonly interval: T_Time };

export function decodeListing(raw: unknown): T_Listing | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "args", "bindings", "observations", "refreshing", "nextRefresh", "interval"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "tag")) return refusal;
  const v_tag = decodeListTag(raw["tag"]);
  if (v_tag instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "args")) return refusal;
  const v_args = decodeListArgs(raw["args"]);
  if (v_args instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "bindings")) return refusal;
  const v_bindings = decodeBindings(raw["bindings"]);
  if (v_bindings instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "observations")) return refusal;
  const v_observations = decodeObservations(raw["observations"]);
  if (v_observations instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "refreshing")) return refusal;
  const v_refreshing = decodeLabels(raw["refreshing"]);
  if (v_refreshing instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "nextRefresh")) return refusal;
  const v_nextRefresh = decodeSigned(raw["nextRefresh"]);
  if (v_nextRefresh instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "interval")) return refusal;
  const v_interval = decodeTime(raw["interval"]);
  if (v_interval instanceof Refusal) return refusal;
  return { tag: v_tag, args: v_args, bindings: v_bindings, observations: v_observations, refreshing: v_refreshing, nextRefresh: v_nextRefresh, interval: v_interval };
}

export type T_Maybe = T_Label | null;

export function decodeMaybe(raw: unknown): T_Maybe | Refusal {
  return raw === null ? null : decodeLabel(raw);
}

export type T_MaybeJson = T_JsonText | null;

export function decodeMaybeJson(raw: unknown): T_MaybeJson | Refusal {
  return raw === null ? null : decodeJsonText(raw);
}

export type T_MaybeRefresh = T_Refresh | null;

export function decodeMaybeRefresh(raw: unknown): T_MaybeRefresh | Refusal {
  return raw === null ? null : decodeRefresh(raw);
}

export type T_NumberArg = T_Signed | null;

export function decodeNumberArg(raw: unknown): T_NumberArg | Refusal {
  return raw === null ? null : decodeSigned(raw);
}

export type T_Observation = { readonly account: T_Label; readonly status: T_Label; readonly source: T_Label; readonly observed: T_Signed; readonly refresh: T_MaybeRefresh; readonly error: T_Maybe; readonly profile: T_MaybeJson; readonly quota: T_MaybeJson; readonly activity: T_MaybeJson };

export function decodeObservation(raw: unknown): T_Observation | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["account", "status", "source", "observed", "refresh", "error", "profile", "quota", "activity"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "account")) return refusal;
  const v_account = decodeLabel(raw["account"]);
  if (v_account instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "status")) return refusal;
  const v_status = decodeLabel(raw["status"]);
  if (v_status instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "source")) return refusal;
  const v_source = decodeLabel(raw["source"]);
  if (v_source instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "observed")) return refusal;
  const v_observed = decodeSigned(raw["observed"]);
  if (v_observed instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "refresh")) return refusal;
  const v_refresh = decodeMaybeRefresh(raw["refresh"]);
  if (v_refresh instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "error")) return refusal;
  const v_error = decodeMaybe(raw["error"]);
  if (v_error instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "profile")) return refusal;
  const v_profile = decodeMaybeJson(raw["profile"]);
  if (v_profile instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "quota")) return refusal;
  const v_quota = decodeMaybeJson(raw["quota"]);
  if (v_quota instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "activity")) return refusal;
  const v_activity = decodeMaybeJson(raw["activity"]);
  if (v_activity instanceof Refusal) return refusal;
  return { account: v_account, status: v_status, source: v_source, observed: v_observed, refresh: v_refresh, error: v_error, profile: v_profile, quota: v_quota, activity: v_activity };
}

export type T_Observations = readonly T_Observation[];

export function decodeObservations(raw: unknown): T_Observations | Refusal {
  if (!array(raw) || raw.length > 4096) return refusal;
  const values = new Array<T_Observation>();
  for (const item of raw) {
    const value = decodeObservation(item);
    if (value instanceof Refusal) return refusal;
    values.push(value);
  }
  return values;
}

export type T_Options = { readonly path?: T_Maybe; readonly limit?: T_NumberArg; readonly offset?: T_NumberArg; readonly chars?: T_NumberArg; readonly describe?: T_BoolArg };

export function decodeOptions(raw: unknown): T_Options | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["path", "limit", "offset", "chars", "describe"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  const v_path = Object.hasOwn(raw, "path") ? decodeMaybe(raw["path"]) : undefined;
  if (v_path instanceof Refusal) return refusal;
  const v_limit = Object.hasOwn(raw, "limit") ? decodeNumberArg(raw["limit"]) : undefined;
  if (v_limit instanceof Refusal) return refusal;
  const v_offset = Object.hasOwn(raw, "offset") ? decodeNumberArg(raw["offset"]) : undefined;
  if (v_offset instanceof Refusal) return refusal;
  const v_chars = Object.hasOwn(raw, "chars") ? decodeNumberArg(raw["chars"]) : undefined;
  if (v_chars instanceof Refusal) return refusal;
  const v_describe = Object.hasOwn(raw, "describe") ? decodeBoolArg(raw["describe"]) : undefined;
  if (v_describe instanceof Refusal) return refusal;
  return { ...(v_path === undefined ? {} : { path: v_path }), ...(v_limit === undefined ? {} : { limit: v_limit }), ...(v_offset === undefined ? {} : { offset: v_offset }), ...(v_chars === undefined ? {} : { chars: v_chars }), ...(v_describe === undefined ? {} : { describe: v_describe }) };
}

export type T_Page = { readonly tag: T_PageTag; readonly data: T_JsonText; readonly args: T_Options };

export function decodePage(raw: unknown): T_Page | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "data", "args"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "tag")) return refusal;
  const v_tag = decodePageTag(raw["tag"]);
  if (v_tag instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "data")) return refusal;
  const v_data = decodeJsonText(raw["data"]);
  if (v_data instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "args")) return refusal;
  const v_args = decodeOptions(raw["args"]);
  if (v_args instanceof Refusal) return refusal;
  return { tag: v_tag, data: v_data, args: v_args };
}

export type T_PageTag = "page";

export function decodePageTag(raw: unknown): T_PageTag | Refusal {
  return raw === "page" ? raw : refusal;
}

export type T_Position = T_Time | null;

export function decodePosition(raw: unknown): T_Position | Refusal {
  return raw === null ? null : decodeTime(raw);
}

export type T_Problem = { readonly tag: T_ErrorTag; readonly error: T_Label };

export function decodeProblem(raw: unknown): T_Problem | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "error"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "tag")) return refusal;
  const v_tag = decodeErrorTag(raw["tag"]);
  if (v_tag instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "error")) return refusal;
  const v_error = decodeLabel(raw["error"]);
  if (v_error instanceof Refusal) return refusal;
  return { tag: v_tag, error: v_error };
}

export type T_Range = { readonly offset: T_Time; readonly next: T_Position; readonly total: T_Time };

export function decodeRange(raw: unknown): T_Range | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["offset", "next", "total"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "offset")) return refusal;
  const v_offset = decodeTime(raw["offset"]);
  if (v_offset instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "next")) return refusal;
  const v_next = decodePosition(raw["next"]);
  if (v_next instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "total")) return refusal;
  const v_total = decodeTime(raw["total"]);
  if (v_total instanceof Refusal) return refusal;
  return { offset: v_offset, next: v_next, total: v_total };
}

export type T_Read = { readonly tag: T_ReadTag; readonly args: T_ReadArgs; readonly bindings: T_Bindings; readonly observations: T_Observations; readonly refreshing: T_Labels; readonly nextRefresh: T_Signed; readonly interval: T_Time };

export function decodeRead(raw: unknown): T_Read | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "args", "bindings", "observations", "refreshing", "nextRefresh", "interval"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "tag")) return refusal;
  const v_tag = decodeReadTag(raw["tag"]);
  if (v_tag instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "args")) return refusal;
  const v_args = decodeReadArgs(raw["args"]);
  if (v_args instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "bindings")) return refusal;
  const v_bindings = decodeBindings(raw["bindings"]);
  if (v_bindings instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "observations")) return refusal;
  const v_observations = decodeObservations(raw["observations"]);
  if (v_observations instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "refreshing")) return refusal;
  const v_refreshing = decodeLabels(raw["refreshing"]);
  if (v_refreshing instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "nextRefresh")) return refusal;
  const v_nextRefresh = decodeSigned(raw["nextRefresh"]);
  if (v_nextRefresh instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "interval")) return refusal;
  const v_interval = decodeTime(raw["interval"]);
  if (v_interval instanceof Refusal) return refusal;
  return { tag: v_tag, args: v_args, bindings: v_bindings, observations: v_observations, refreshing: v_refreshing, nextRefresh: v_nextRefresh, interval: v_interval };
}

export type T_ReadAnswer = { readonly tag: T_ReadTag; readonly value: T_Detail };

export function decodeReadAnswer(raw: unknown): T_ReadAnswer | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "value"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "tag")) return refusal;
  const v_tag = decodeReadTag(raw["tag"]);
  if (v_tag instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "value")) return refusal;
  const v_value = decodeDetail(raw["value"]);
  if (v_value instanceof Refusal) return refusal;
  return { tag: v_tag, value: v_value };
}

export type T_ReadArgs = { readonly account?: T_Maybe; readonly section?: T_Maybe; readonly path?: T_Maybe; readonly limit?: T_NumberArg; readonly offset?: T_NumberArg; readonly describe?: T_BoolArg };

export function decodeReadArgs(raw: unknown): T_ReadArgs | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["account", "section", "path", "limit", "offset", "describe"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  const v_account = Object.hasOwn(raw, "account") ? decodeMaybe(raw["account"]) : undefined;
  if (v_account instanceof Refusal) return refusal;
  const v_section = Object.hasOwn(raw, "section") ? decodeMaybe(raw["section"]) : undefined;
  if (v_section instanceof Refusal) return refusal;
  const v_path = Object.hasOwn(raw, "path") ? decodeMaybe(raw["path"]) : undefined;
  if (v_path instanceof Refusal) return refusal;
  const v_limit = Object.hasOwn(raw, "limit") ? decodeNumberArg(raw["limit"]) : undefined;
  if (v_limit instanceof Refusal) return refusal;
  const v_offset = Object.hasOwn(raw, "offset") ? decodeNumberArg(raw["offset"]) : undefined;
  if (v_offset instanceof Refusal) return refusal;
  const v_describe = Object.hasOwn(raw, "describe") ? decodeBoolArg(raw["describe"]) : undefined;
  if (v_describe instanceof Refusal) return refusal;
  return { ...(v_account === undefined ? {} : { account: v_account }), ...(v_section === undefined ? {} : { section: v_section }), ...(v_path === undefined ? {} : { path: v_path }), ...(v_limit === undefined ? {} : { limit: v_limit }), ...(v_offset === undefined ? {} : { offset: v_offset }), ...(v_describe === undefined ? {} : { describe: v_describe }) };
}

export type T_ReadTag = "read";

export function decodeReadTag(raw: unknown): T_ReadTag | Refusal {
  return raw === "read" ? raw : refusal;
}

export type T_Refresh = { readonly last_attempt_at_ms: T_Signed; readonly manual_refresh_after_ms: T_Signed; readonly next_auto_refresh_at_ms: T_Signed; readonly stale: T_Flag; readonly failures?: T_Time };

export function decodeRefresh(raw: unknown): T_Refresh | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["last_attempt_at_ms", "manual_refresh_after_ms", "next_auto_refresh_at_ms", "stale", "failures"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "last_attempt_at_ms")) return refusal;
  const v_last_attempt_at_ms = decodeSigned(raw["last_attempt_at_ms"]);
  if (v_last_attempt_at_ms instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "manual_refresh_after_ms")) return refusal;
  const v_manual_refresh_after_ms = decodeSigned(raw["manual_refresh_after_ms"]);
  if (v_manual_refresh_after_ms instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "next_auto_refresh_at_ms")) return refusal;
  const v_next_auto_refresh_at_ms = decodeSigned(raw["next_auto_refresh_at_ms"]);
  if (v_next_auto_refresh_at_ms instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "stale")) return refusal;
  const v_stale = decodeFlag(raw["stale"]);
  if (v_stale instanceof Refusal) return refusal;
  const v_failures = Object.hasOwn(raw, "failures") ? decodeTime(raw["failures"]) : undefined;
  if (v_failures instanceof Refusal) return refusal;
  return { last_attempt_at_ms: v_last_attempt_at_ms, manual_refresh_after_ms: v_manual_refresh_after_ms, next_auto_refresh_at_ms: v_next_auto_refresh_at_ms, stale: v_stale, ...(v_failures === undefined ? {} : { failures: v_failures }) };
}

export type T_Section = "account" | "activity" | "quota";

export function decodeSection(raw: unknown): T_Section | Refusal {
  return raw === "account" || raw === "activity" || raw === "quota" ? raw : refusal;
}

export type T_Sections = { readonly account: T_Flag; readonly quota: T_Flag; readonly activity: T_Flag };

export function decodeSections(raw: unknown): T_Sections | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["account", "quota", "activity"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "account")) return refusal;
  const v_account = decodeFlag(raw["account"]);
  if (v_account instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "quota")) return refusal;
  const v_quota = decodeFlag(raw["quota"]);
  if (v_quota instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "activity")) return refusal;
  const v_activity = decodeFlag(raw["activity"]);
  if (v_activity instanceof Refusal) return refusal;
  return { account: v_account, quota: v_quota, activity: v_activity };
}

export type T_Select = { readonly tag: T_SelectTag; readonly data: T_JsonText; readonly args: T_Options };

export function decodeSelect(raw: unknown): T_Select | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "data", "args"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "tag")) return refusal;
  const v_tag = decodeSelectTag(raw["tag"]);
  if (v_tag instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "data")) return refusal;
  const v_data = decodeJsonText(raw["data"]);
  if (v_data instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "args")) return refusal;
  const v_args = decodeOptions(raw["args"]);
  if (v_args instanceof Refusal) return refusal;
  return { tag: v_tag, data: v_data, args: v_args };
}

export type T_SelectTag = "select";

export function decodeSelectTag(raw: unknown): T_SelectTag | Refusal {
  return raw === "select" ? raw : refusal;
}

export type T_Selected = { readonly tag: T_PageTag; readonly value: T_Selection };

export function decodeSelected(raw: unknown): T_Selected | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "value"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "tag")) return refusal;
  const v_tag = decodePageTag(raw["tag"]);
  if (v_tag instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "value")) return refusal;
  const v_value = decodeSelection(raw["value"]);
  if (v_value instanceof Refusal) return refusal;
  return { tag: v_tag, value: v_value };
}

export type T_Selection = { readonly path: T_Label; readonly kind: T_Kind; readonly describe?: T_Flag; readonly data: T_JsonText; readonly range: T_Range };

export function decodeSelection(raw: unknown): T_Selection | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["path", "kind", "describe", "data", "range"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "path")) return refusal;
  const v_path = decodeLabel(raw["path"]);
  if (v_path instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "kind")) return refusal;
  const v_kind = decodeKind(raw["kind"]);
  if (v_kind instanceof Refusal) return refusal;
  const v_describe = Object.hasOwn(raw, "describe") ? decodeFlag(raw["describe"]) : undefined;
  if (v_describe instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "data")) return refusal;
  const v_data = decodeJsonText(raw["data"]);
  if (v_data instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "range")) return refusal;
  const v_range = decodeRange(raw["range"]);
  if (v_range instanceof Refusal) return refusal;
  return { path: v_path, kind: v_kind, ...(v_describe === undefined ? {} : { describe: v_describe }), data: v_data, range: v_range };
}

export type T_Signed = number & { readonly [brand]: "ObservationViews.Signed" };

export function isSigned(raw: unknown): raw is T_Signed {
  return typeof raw === "number" && Number.isSafeInteger(raw) && raw >= -9007199254740991 && raw <= 9007199254740991;
}
export function makeSigned(raw: unknown): T_Signed | Refusal {
  return isSigned(raw) ? raw : refusal;
}

export function decodeSigned(raw: unknown): T_Signed | Refusal {
  return makeSigned(raw);
}

export type T_Summary = { readonly account: T_Label; readonly label: T_Label; readonly status: T_Label; readonly source: T_Maybe; readonly observed_at_ms: T_Position; readonly refresh: T_MaybeRefresh; readonly refreshing: T_Flag; readonly error: T_Maybe; readonly sections: T_Sections };

export function decodeSummary(raw: unknown): T_Summary | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["account", "label", "status", "source", "observed_at_ms", "refresh", "refreshing", "error", "sections"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "account")) return refusal;
  const v_account = decodeLabel(raw["account"]);
  if (v_account instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "label")) return refusal;
  const v_label = decodeLabel(raw["label"]);
  if (v_label instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "status")) return refusal;
  const v_status = decodeLabel(raw["status"]);
  if (v_status instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "source")) return refusal;
  const v_source = decodeMaybe(raw["source"]);
  if (v_source instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "observed_at_ms")) return refusal;
  const v_observed_at_ms = decodePosition(raw["observed_at_ms"]);
  if (v_observed_at_ms instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "refresh")) return refusal;
  const v_refresh = decodeMaybeRefresh(raw["refresh"]);
  if (v_refresh instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "refreshing")) return refusal;
  const v_refreshing = decodeFlag(raw["refreshing"]);
  if (v_refreshing instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "error")) return refusal;
  const v_error = decodeMaybe(raw["error"]);
  if (v_error instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "sections")) return refusal;
  const v_sections = decodeSections(raw["sections"]);
  if (v_sections instanceof Refusal) return refusal;
  return { account: v_account, label: v_label, status: v_status, source: v_source, observed_at_ms: v_observed_at_ms, refresh: v_refresh, refreshing: v_refreshing, error: v_error, sections: v_sections };
}

export type T_Time = number & { readonly [brand]: "ObservationViews.Time" };

export function isTime(raw: unknown): raw is T_Time {
  return typeof raw === "number" && Number.isSafeInteger(raw) && raw >= 0 && raw <= 9007199254740991;
}
export function makeTime(raw: unknown): T_Time | Refusal {
  return isTime(raw) ? raw : refusal;
}

export function decodeTime(raw: unknown): T_Time | Refusal {
  return makeTime(raw);
}
