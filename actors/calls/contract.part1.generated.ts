// Generated from contract.tsp. Do not edit.
export class Refusal {
  readonly refused: true = true;
}
export const refusal: Refusal = new Refusal();
export function record(raw: unknown): raw is Readonly<Record<string, unknown>> {
  return typeof raw === "object" && raw !== null && !Array.isArray(raw)
    && (Object.getPrototypeOf(raw) === Object.prototype || Object.getPrototypeOf(raw) === null);
}

export function array(raw: unknown): raw is readonly unknown[] { return Array.isArray(raw); }

export declare const brand: unique symbol;

export type T_Label = string & { readonly [brand]: "Calls.Label" };

export function isLabel(raw: unknown): raw is T_Label {
  return typeof raw === "string" && raw.isWellFormed() && Array.from(raw).length <= 256;
}
export function makeLabel(raw: unknown): T_Label | Refusal {
  return isLabel(raw) ? raw : refusal;
}

export function decodeLabel(raw: unknown): T_Label | Refusal {
  return makeLabel(raw);
}

export type T_Body = string & { readonly [brand]: "Calls.Body" };

export function isBody(raw: unknown): raw is T_Body {
  return typeof raw === "string" && raw.isWellFormed() && Array.from(raw).length <= 8192;
}
export function makeBody(raw: unknown): T_Body | Refusal {
  return isBody(raw) ? raw : refusal;
}

export function decodeBody(raw: unknown): T_Body | Refusal {
  return makeBody(raw);
}

export type T_Num = number & { readonly [brand]: "Calls.Num" };

export function isNum(raw: unknown): raw is T_Num {
  return typeof raw === "number" && Number.isSafeInteger(raw) && raw >= 0 && raw <= 9007199254740991;
}
export function makeNum(raw: unknown): T_Num | Refusal {
  return isNum(raw) ? raw : refusal;
}

export function decodeNum(raw: unknown): T_Num | Refusal {
  return makeNum(raw);
}

export type T_Entry = { readonly preset: T_Label; readonly cost: T_Body; readonly priority?: T_Num };

export function decodeEntry(raw: unknown): T_Entry | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["preset", "cost", "priority"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "preset")) return refusal;
  const v_preset = decodeLabel(raw["preset"]);
  if (v_preset instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "cost")) return refusal;
  const v_cost = decodeBody(raw["cost"]);
  if (v_cost instanceof Refusal) return refusal;
  const v_priority = Object.hasOwn(raw, "priority") ? decodeNum(raw["priority"]) : undefined;
  if (v_priority instanceof Refusal) return refusal;
  return { preset: v_preset, cost: v_cost, ...(v_priority === undefined ? {} : { priority: v_priority }) };
}

export type T_Alternatives = readonly T_Entry[];

export function decodeAlternatives(raw: unknown): T_Alternatives | Refusal {
  if (!array(raw) || raw.length > 4096) return refusal;
  const values = new Array<T_Entry>();
  for (const item of raw) {
    const value = decodeEntry(item);
    if (value instanceof Refusal) return refusal;
    values.push(value);
  }
  return values;
}

export type T_RankTag = "rank";

export function decodeRankTag(raw: unknown): T_RankTag | Refusal {
  return raw === "rank" ? raw : refusal;
}

export type T_Positions = readonly T_Num[];

export function decodePositions(raw: unknown): T_Positions | Refusal {
  if (!array(raw) || raw.length > 4096) return refusal;
  const values = new Array<T_Num>();
  for (const item of raw) {
    const value = decodeNum(item);
    if (value instanceof Refusal) return refusal;
    values.push(value);
  }
  return values;
}

export type T_Position = T_Num | null;

export function decodePosition(raw: unknown): T_Position | Refusal {
  return raw === null ? null : decodeNum(raw);
}

export type T_Ranked = { readonly tag: T_RankTag; readonly order: T_Positions; readonly binding: T_Position; readonly escalate_to: T_Position };

export function decodeRanked(raw: unknown): T_Ranked | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "order", "binding", "escalate_to"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "tag")) return refusal;
  const v_tag = decodeRankTag(raw["tag"]);
  if (v_tag instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "order")) return refusal;
  const v_order = decodePositions(raw["order"]);
  if (v_order instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "binding")) return refusal;
  const v_binding = decodePosition(raw["binding"]);
  if (v_binding instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "escalate_to")) return refusal;
  const v_escalate_to = decodePosition(raw["escalate_to"]);
  if (v_escalate_to instanceof Refusal) return refusal;
  return { tag: v_tag, order: v_order, binding: v_binding, escalate_to: v_escalate_to };
}

export type T_RoutingTag = "routing";

export function decodeRoutingTag(raw: unknown): T_RoutingTag | Refusal {
  return raw === "routing" ? raw : refusal;
}

export type T_Mode = "normal" | "conserve";

export function decodeMode(raw: unknown): T_Mode | Refusal {
  return raw === "normal" || raw === "conserve" ? raw : refusal;
}

export type T_Pick = T_Entry | null;

export function decodePick(raw: unknown): T_Pick | Refusal {
  return raw === null ? null : decodeEntry(raw);
}

export type T_Routes = { readonly tag: T_RoutingTag; readonly evidence?: T_Label; readonly quota_mode: T_Mode; readonly routine: T_Pick; readonly high: T_Pick; readonly design: T_Pick; readonly design_high: T_Pick; readonly automatic: T_Pick; readonly context_ask: T_Pick; readonly cheaper: T_Alternatives };

export function decodeRoutes(raw: unknown): T_Routes | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "evidence", "quota_mode", "routine", "high", "design", "design_high", "automatic", "context_ask", "cheaper"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "tag")) return refusal;
  const v_tag = decodeRoutingTag(raw["tag"]);
  if (v_tag instanceof Refusal) return refusal;
  const v_evidence = Object.hasOwn(raw, "evidence") ? decodeLabel(raw["evidence"]) : undefined;
  if (v_evidence instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "quota_mode")) return refusal;
  const v_quota_mode = decodeMode(raw["quota_mode"]);
  if (v_quota_mode instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "routine")) return refusal;
  const v_routine = decodePick(raw["routine"]);
  if (v_routine instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "high")) return refusal;
  const v_high = decodePick(raw["high"]);
  if (v_high instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "design")) return refusal;
  const v_design = decodePick(raw["design"]);
  if (v_design instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "design_high")) return refusal;
  const v_design_high = decodePick(raw["design_high"]);
  if (v_design_high instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "automatic")) return refusal;
  const v_automatic = decodePick(raw["automatic"]);
  if (v_automatic instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "context_ask")) return refusal;
  const v_context_ask = decodePick(raw["context_ask"]);
  if (v_context_ask instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "cheaper")) return refusal;
  const v_cheaper = decodeAlternatives(raw["cheaper"]);
  if (v_cheaper instanceof Refusal) return refusal;
  return { tag: v_tag, ...(v_evidence === undefined ? {} : { evidence: v_evidence }), quota_mode: v_quota_mode, routine: v_routine, high: v_high, design: v_design, design_high: v_design_high, automatic: v_automatic, context_ask: v_context_ask, cheaper: v_cheaper };
}

export type T_RoundTag = "rounds";

export function decodeRoundTag(raw: unknown): T_RoundTag | Refusal {
  return raw === "rounds" ? raw : refusal;
}

export type T_Flag = boolean;

export function decodeFlag(raw: unknown): T_Flag | Refusal {
  return typeof raw === "boolean" ? raw : refusal;
}

export type T_Budgets = { readonly routine_per_task: T_Num; readonly routine_per_turn: T_Num; readonly high_per_task: T_Num; readonly total_per_turn: T_Num };

export function decodeBudgets(raw: unknown): T_Budgets | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["routine_per_task", "routine_per_turn", "high_per_task", "total_per_turn"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "routine_per_task")) return refusal;
  const v_routine_per_task = decodeNum(raw["routine_per_task"]);
  if (v_routine_per_task instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "routine_per_turn")) return refusal;
  const v_routine_per_turn = decodeNum(raw["routine_per_turn"]);
  if (v_routine_per_turn instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "high_per_task")) return refusal;
  const v_high_per_task = decodeNum(raw["high_per_task"]);
  if (v_high_per_task instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "total_per_turn")) return refusal;
  const v_total_per_turn = decodeNum(raw["total_per_turn"]);
  if (v_total_per_turn instanceof Refusal) return refusal;
  return { routine_per_task: v_routine_per_task, routine_per_turn: v_routine_per_turn, high_per_task: v_high_per_task, total_per_turn: v_total_per_turn };
}

export type T_Hint = T_Body | null;

export function decodeHint(raw: unknown): T_Hint | Refusal {
  return raw === null ? null : decodeBody(raw);
}

export type T_Counts = { readonly tag: T_RoundTag; readonly child_total: T_Num; readonly child_in_turn: T_Num; readonly task_in_turn: T_Num; readonly routine_in_turn: T_Num; readonly total_in_turn: T_Num; readonly last_structured_clean: T_Flag; readonly logged: T_Num; readonly budgets: T_Budgets; readonly hint: T_Hint };

export function decodeCounts(raw: unknown): T_Counts | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "child_total", "child_in_turn", "task_in_turn", "routine_in_turn", "total_in_turn", "last_structured_clean", "logged", "budgets", "hint"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "tag")) return refusal;
  const v_tag = decodeRoundTag(raw["tag"]);
  if (v_tag instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "child_total")) return refusal;
  const v_child_total = decodeNum(raw["child_total"]);
  if (v_child_total instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "child_in_turn")) return refusal;
  const v_child_in_turn = decodeNum(raw["child_in_turn"]);
  if (v_child_in_turn instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "task_in_turn")) return refusal;
  const v_task_in_turn = decodeNum(raw["task_in_turn"]);
  if (v_task_in_turn instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "routine_in_turn")) return refusal;
  const v_routine_in_turn = decodeNum(raw["routine_in_turn"]);
  if (v_routine_in_turn instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "total_in_turn")) return refusal;
  const v_total_in_turn = decodeNum(raw["total_in_turn"]);
  if (v_total_in_turn instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "last_structured_clean")) return refusal;
  const v_last_structured_clean = decodeFlag(raw["last_structured_clean"]);
  if (v_last_structured_clean instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "logged")) return refusal;
  const v_logged = decodeNum(raw["logged"]);
  if (v_logged instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "budgets")) return refusal;
  const v_budgets = decodeBudgets(raw["budgets"]);
  if (v_budgets instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "hint")) return refusal;
  const v_hint = decodeHint(raw["hint"]);
  if (v_hint instanceof Refusal) return refusal;
  return { tag: v_tag, child_total: v_child_total, child_in_turn: v_child_in_turn, task_in_turn: v_task_in_turn, routine_in_turn: v_routine_in_turn, total_in_turn: v_total_in_turn, last_structured_clean: v_last_structured_clean, logged: v_logged, budgets: v_budgets, hint: v_hint };
}

export type T_OutcomeTag = "outcome";

export function decodeOutcomeTag(raw: unknown): T_OutcomeTag | Refusal {
  return raw === "outcome" ? raw : refusal;
}

export type T_State = "queued" | "starting" | "running" | "waiting_input" | "stopping" | "completed" | "failed" | "cancelled";

export function decodeState(raw: unknown): T_State | Refusal {
  return raw === "queued" || raw === "starting" || raw === "running" || raw === "waiting_input" || raw === "stopping" || raw === "completed" || raw === "failed" || raw === "cancelled" ? raw : refusal;
}

export type T_Fault = { readonly code: T_Label; readonly detail?: T_Label };

export function decodeFault(raw: unknown): T_Fault | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["code", "detail"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "code")) return refusal;
  const v_code = decodeLabel(raw["code"]);
  if (v_code instanceof Refusal) return refusal;
  const v_detail = Object.hasOwn(raw, "detail") ? decodeLabel(raw["detail"]) : undefined;
  if (v_detail instanceof Refusal) return refusal;
  return { code: v_code, ...(v_detail === undefined ? {} : { detail: v_detail }) };
}

export type T_ErrorValue = T_Fault | null;

export function decodeErrorValue(raw: unknown): T_ErrorValue | Refusal {
  return raw === null ? null : decodeFault(raw);
}

export type T_Result = { readonly tag: T_OutcomeTag; readonly state: T_State; readonly error: T_ErrorValue };

export function decodeResult(raw: unknown): T_Result | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "state", "error"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "tag")) return refusal;
  const v_tag = decodeOutcomeTag(raw["tag"]);
  if (v_tag instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "state")) return refusal;
  const v_state = decodeState(raw["state"]);
  if (v_state instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "error")) return refusal;
  const v_error = decodeErrorValue(raw["error"]);
  if (v_error instanceof Refusal) return refusal;
  return { tag: v_tag, state: v_state, error: v_error };
}

export type T_DisplayTag = "display";

export function decodeDisplayTag(raw: unknown): T_DisplayTag | Refusal {
  return raw === "display" ? raw : refusal;
}

export type T_Next = "wait" | "result";

export function decodeNext(raw: unknown): T_Next | Refusal {
  return raw === "wait" || raw === "result" ? raw : refusal;
}

export type T_Displayed = { readonly tag: T_DisplayTag; readonly next: T_Next; readonly hint: T_Hint; readonly notice: T_Hint };

export function decodeDisplayed(raw: unknown): T_Displayed | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "next", "hint", "notice"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "tag")) return refusal;
  const v_tag = decodeDisplayTag(raw["tag"]);
  if (v_tag instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "next")) return refusal;
  const v_next = decodeNext(raw["next"]);
  if (v_next instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "hint")) return refusal;
  const v_hint = decodeHint(raw["hint"]);
  if (v_hint instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "notice")) return refusal;
  const v_notice = decodeHint(raw["notice"]);
  if (v_notice instanceof Refusal) return refusal;
  return { tag: v_tag, next: v_next, hint: v_hint, notice: v_notice };
}

export type T_LineTag = "review_line";

export function decodeLineTag(raw: unknown): T_LineTag | Refusal {
  return raw === "review_line" ? raw : refusal;
}

export type T_Line = { readonly tag: T_LineTag; readonly text: T_Body };

export function decodeLine(raw: unknown): T_Line | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "text"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "tag")) return refusal;
  const v_tag = decodeLineTag(raw["tag"]);
  if (v_tag instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "text")) return refusal;
  const v_text = decodeBody(raw["text"]);
  if (v_text instanceof Refusal) return refusal;
  return { tag: v_tag, text: v_text };
}

export type T_TaskTag = "tasks";

export function decodeTaskTag(raw: unknown): T_TaskTag | Refusal {
  return raw === "tasks" ? raw : refusal;
}

export type T_Entity = "command" | "subagent" | "call" | "terminal" | "tool";

export function decodeEntity(raw: unknown): T_Entity | Refusal {
  return raw === "command" || raw === "subagent" || raw === "call" || raw === "terminal" || raw === "tool" ? raw : refusal;
}

export type T_Status = "queued" | "starting" | "running" | "waiting_input" | "stopping" | "done" | "failed" | "stopped" | "expired" | "interrupted";

export function decodeStatus(raw: unknown): T_Status | Refusal {
  return raw === "queued" || raw === "starting" || raw === "running" || raw === "waiting_input" || raw === "stopping" || raw === "done" || raw === "failed" || raw === "stopped" || raw === "expired" || raw === "interrupted" ? raw : refusal;
}

export type T_Freshness = "live" | "stale" | "unreported";

export function decodeFreshness(raw: unknown): T_Freshness | Refusal {
  return raw === "live" || raw === "stale" || raw === "unreported" ? raw : refusal;
}

export type T_Delivery = "unknown" | "delivered" | "undeliverable";

export function decodeDelivery(raw: unknown): T_Delivery | Refusal {
  return raw === "unknown" || raw === "delivered" || raw === "undeliverable" ? raw : refusal;
}

export type T_Row = { readonly id: T_Label; readonly kind: T_Entity; readonly status: T_Status; readonly title: T_Body; readonly outcome_detail: T_Hint; readonly reporting_freshness: T_Freshness; readonly result_delivery: T_Delivery; readonly needs_user_action: T_Flag };

export function decodeRow(raw: unknown): T_Row | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["id", "kind", "status", "title", "outcome_detail", "reporting_freshness", "result_delivery", "needs_user_action"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "id")) return refusal;
  const v_id = decodeLabel(raw["id"]);
  if (v_id instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "kind")) return refusal;
  const v_kind = decodeEntity(raw["kind"]);
  if (v_kind instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "status")) return refusal;
  const v_status = decodeStatus(raw["status"]);
  if (v_status instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "title")) return refusal;
  const v_title = decodeBody(raw["title"]);
  if (v_title instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "outcome_detail")) return refusal;
  const v_outcome_detail = decodeHint(raw["outcome_detail"]);
  if (v_outcome_detail instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "reporting_freshness")) return refusal;
  const v_reporting_freshness = decodeFreshness(raw["reporting_freshness"]);
  if (v_reporting_freshness instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "result_delivery")) return refusal;
  const v_result_delivery = decodeDelivery(raw["result_delivery"]);
  if (v_result_delivery instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "needs_user_action")) return refusal;
  const v_needs_user_action = decodeFlag(raw["needs_user_action"]);
  if (v_needs_user_action instanceof Refusal) return refusal;
  return { id: v_id, kind: v_kind, status: v_status, title: v_title, outcome_detail: v_outcome_detail, reporting_freshness: v_reporting_freshness, result_delivery: v_result_delivery, needs_user_action: v_needs_user_action };
}

export type T_Cards = readonly T_Row[];

export function decodeCards(raw: unknown): T_Cards | Refusal {
  if (!array(raw) || raw.length > 4096) return refusal;
  const values = new Array<T_Row>();
  for (const item of raw) {
    const value = decodeRow(item);
    if (value instanceof Refusal) return refusal;
    values.push(value);
  }
  return values;
}

export type T_Rows = { readonly tag: T_TaskTag; readonly rows: T_Cards };

export function decodeRows(raw: unknown): T_Rows | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "rows"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "tag")) return refusal;
  const v_tag = decodeTaskTag(raw["tag"]);
  if (v_tag instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "rows")) return refusal;
  const v_rows = decodeCards(raw["rows"]);
  if (v_rows instanceof Refusal) return refusal;
  return { tag: v_tag, rows: v_rows };
}

export type T_PreferencesTag = "preferences";

export function decodePreferencesTag(raw: unknown): T_PreferencesTag | Refusal {
  return raw === "preferences" ? raw : refusal;
}

export type T_Strategy = "routine" | "high" | "design" | "conserve" | "analysis" | "simple" | "standard" | "complex";

export function decodeStrategy(raw: unknown): T_Strategy | Refusal {
  return raw === "routine" || raw === "high" || raw === "design" || raw === "conserve" || raw === "analysis" || raw === "simple" || raw === "standard" || raw === "complex" ? raw : refusal;
}

export type T_Ordered = { readonly tag: T_PreferencesTag; readonly strategy: T_Strategy; readonly order: T_Positions };

export function decodeOrdered(raw: unknown): T_Ordered | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "strategy", "order"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "tag")) return refusal;
  const v_tag = decodePreferencesTag(raw["tag"]);
  if (v_tag instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "strategy")) return refusal;
  const v_strategy = decodeStrategy(raw["strategy"]);
  if (v_strategy instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "order")) return refusal;
  const v_order = decodePositions(raw["order"]);
  if (v_order instanceof Refusal) return refusal;
  return { tag: v_tag, strategy: v_strategy, order: v_order };
}

export type T_Answer = T_Ranked | T_Routes | T_Counts | T_Result | T_Displayed | T_Line | T_Rows | T_Ordered;

export function decodeAnswer(raw: unknown): T_Answer | Refusal {
  if (!record(raw) || !Object.hasOwn(raw, "tag")) return refusal;
  switch (raw["tag"]) {
    case "rank": return decodeRanked(raw);
    case "routing": return decodeRoutes(raw);
    case "rounds": return decodeCounts(raw);
    case "outcome": return decodeResult(raw);
    case "display": return decodeDisplayed(raw);
    case "review_line": return decodeLine(raw);
    case "tasks": return decodeRows(raw);
    case "preferences": return decodeOrdered(raw);
    default: return refusal;
  }
}

export type T_Binding = { readonly family?: T_Label; readonly effort: T_Label };

export function decodeBinding(raw: unknown): T_Binding | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["family", "effort"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  const v_family = Object.hasOwn(raw, "family") ? decodeLabel(raw["family"]) : undefined;
  if (v_family instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "effort")) return refusal;
  const v_effort = decodeLabel(raw["effort"]);
  if (v_effort instanceof Refusal) return refusal;
  return { ...(v_family === undefined ? {} : { family: v_family }), effort: v_effort };
}

export type T_Candidate = { readonly provider: T_Label; readonly preset: T_Label; readonly family?: T_Label; readonly effort: T_Label; readonly own: T_Flag; readonly target: T_Num; readonly priority?: T_Num; readonly preference?: T_Num };

export function decodeCandidate(raw: unknown): T_Candidate | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["provider", "preset", "family", "effort", "own", "target", "priority", "preference"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "provider")) return refusal;
  const v_provider = decodeLabel(raw["provider"]);
  if (v_provider instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "preset")) return refusal;
  const v_preset = decodeLabel(raw["preset"]);
  if (v_preset instanceof Refusal) return refusal;
  const v_family = Object.hasOwn(raw, "family") ? decodeLabel(raw["family"]) : undefined;
  if (v_family instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "effort")) return refusal;
  const v_effort = decodeLabel(raw["effort"]);
  if (v_effort instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "own")) return refusal;
  const v_own = decodeFlag(raw["own"]);
  if (v_own instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "target")) return refusal;
  const v_target = decodeNum(raw["target"]);
  if (v_target instanceof Refusal) return refusal;
  const v_priority = Object.hasOwn(raw, "priority") ? decodeNum(raw["priority"]) : undefined;
  if (v_priority instanceof Refusal) return refusal;
  const v_preference = Object.hasOwn(raw, "preference") ? decodeNum(raw["preference"]) : undefined;
  if (v_preference instanceof Refusal) return refusal;
  return { provider: v_provider, preset: v_preset, ...(v_family === undefined ? {} : { family: v_family }), effort: v_effort, own: v_own, target: v_target, ...(v_priority === undefined ? {} : { priority: v_priority }), ...(v_preference === undefined ? {} : { preference: v_preference }) };
}

export type T_Pool = readonly T_Candidate[];

export function decodePool(raw: unknown): T_Pool | Refusal {
  if (!array(raw) || raw.length > 4096) return refusal;
  const values = new Array<T_Candidate>();
  for (const item of raw) {
    const value = decodeCandidate(item);
    if (value instanceof Refusal) return refusal;
    values.push(value);
  }
  return values;
}

export type T_Rank = { readonly tag: T_RankTag; readonly delegation: T_Flag; readonly pool: T_Pool; readonly previous?: T_Binding };

export function decodeRank(raw: unknown): T_Rank | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "delegation", "pool", "previous"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "tag")) return refusal;
  const v_tag = decodeRankTag(raw["tag"]);
  if (v_tag instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "delegation")) return refusal;
  const v_delegation = decodeFlag(raw["delegation"]);
  if (v_delegation instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "pool")) return refusal;
  const v_pool = decodePool(raw["pool"]);
  if (v_pool instanceof Refusal) return refusal;
  const v_previous = Object.hasOwn(raw, "previous") ? decodeBinding(raw["previous"]) : undefined;
  if (v_previous instanceof Refusal) return refusal;
  return { tag: v_tag, delegation: v_delegation, pool: v_pool, ...(v_previous === undefined ? {} : { previous: v_previous }) };
}

export type T_Names = readonly T_Label[];

export function decodeNames(raw: unknown): T_Names | Refusal {
  if (!array(raw) || raw.length > 4096) return refusal;
  const values = new Array<T_Label>();
  for (const item of raw) {
    const value = decodeLabel(item);
    if (value instanceof Refusal) return refusal;
    values.push(value);
  }
  return values;
}

export type T_Preset = { readonly preset: T_Label; readonly family: T_Label; readonly effort: T_Label; readonly cost?: T_Body };

export function decodePreset(raw: unknown): T_Preset | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["preset", "family", "effort", "cost"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "preset")) return refusal;
  const v_preset = decodeLabel(raw["preset"]);
  if (v_preset instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "family")) return refusal;
  const v_family = decodeLabel(raw["family"]);
  if (v_family instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "effort")) return refusal;
  const v_effort = decodeLabel(raw["effort"]);
  if (v_effort instanceof Refusal) return refusal;
  const v_cost = Object.hasOwn(raw, "cost") ? decodeBody(raw["cost"]) : undefined;
  if (v_cost instanceof Refusal) return refusal;
  return { preset: v_preset, family: v_family, effort: v_effort, ...(v_cost === undefined ? {} : { cost: v_cost }) };
}

export type T_Presets = readonly T_Preset[];

export function decodePresets(raw: unknown): T_Presets | Refusal {
  if (!array(raw) || raw.length > 4096) return refusal;
  const values = new Array<T_Preset>();
  for (const item of raw) {
    const value = decodePreset(item);
    if (value instanceof Refusal) return refusal;
    values.push(value);
  }
  return values;
}

export type T_Tier = { readonly pool: T_Presets; readonly choice?: T_Label; readonly priority?: T_Num };

export function decodeTier(raw: unknown): T_Tier | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["pool", "choice", "priority"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "pool")) return refusal;
  const v_pool = decodePresets(raw["pool"]);
  if (v_pool instanceof Refusal) return refusal;
  const v_choice = Object.hasOwn(raw, "choice") ? decodeLabel(raw["choice"]) : undefined;
  if (v_choice instanceof Refusal) return refusal;
  const v_priority = Object.hasOwn(raw, "priority") ? decodeNum(raw["priority"]) : undefined;
  if (v_priority instanceof Refusal) return refusal;
  return { pool: v_pool, ...(v_choice === undefined ? {} : { choice: v_choice }), ...(v_priority === undefined ? {} : { priority: v_priority }) };
}

export type T_Routing = { readonly tag: T_RoutingTag; readonly families: T_Names; readonly standard: T_Flag; readonly conserve: T_Flag; readonly evidence?: T_Label; readonly routine: T_Tier; readonly high: T_Tier; readonly design: T_Tier; readonly design_high: T_Tier; readonly analysis: T_Tier; readonly context_ask: T_Tier };

export function decodeRouting(raw: unknown): T_Routing | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "families", "standard", "conserve", "evidence", "routine", "high", "design", "design_high", "analysis", "context_ask"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "tag")) return refusal;
  const v_tag = decodeRoutingTag(raw["tag"]);
  if (v_tag instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "families")) return refusal;
  const v_families = decodeNames(raw["families"]);
  if (v_families instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "standard")) return refusal;
  const v_standard = decodeFlag(raw["standard"]);
  if (v_standard instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "conserve")) return refusal;
  const v_conserve = decodeFlag(raw["conserve"]);
  if (v_conserve instanceof Refusal) return refusal;
  const v_evidence = Object.hasOwn(raw, "evidence") ? decodeLabel(raw["evidence"]) : undefined;
  if (v_evidence instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "routine")) return refusal;
  const v_routine = decodeTier(raw["routine"]);
  if (v_routine instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "high")) return refusal;
  const v_high = decodeTier(raw["high"]);
  if (v_high instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "design")) return refusal;
  const v_design = decodeTier(raw["design"]);
  if (v_design instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "design_high")) return refusal;
  const v_design_high = decodeTier(raw["design_high"]);
  if (v_design_high instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "analysis")) return refusal;
  const v_analysis = decodeTier(raw["analysis"]);
  if (v_analysis instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "context_ask")) return refusal;
  const v_context_ask = decodeTier(raw["context_ask"]);
  if (v_context_ask instanceof Refusal) return refusal;
  return { tag: v_tag, families: v_families, standard: v_standard, conserve: v_conserve, ...(v_evidence === undefined ? {} : { evidence: v_evidence }), routine: v_routine, high: v_high, design: v_design, design_high: v_design_high, analysis: v_analysis, context_ask: v_context_ask };
}

export type T_Purpose = "review" | "design_review";

export function decodePurpose(raw: unknown): T_Purpose | Refusal {
  return raw === "review" || raw === "design_review" ? raw : refusal;
}

export type T_Review = { readonly purpose: T_Purpose; readonly child: T_Label; readonly task?: T_Label; readonly origin?: T_Label; readonly high: T_Flag; readonly completed: T_Flag; readonly reused: T_Flag; readonly complete?: T_Flag; readonly verdict?: T_Label; readonly severities?: T_Names };

export function decodeReview(raw: unknown): T_Review | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["purpose", "child", "task", "origin", "high", "completed", "reused", "complete", "verdict", "severities"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "purpose")) return refusal;
  const v_purpose = decodePurpose(raw["purpose"]);
  if (v_purpose instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "child")) return refusal;
  const v_child = decodeLabel(raw["child"]);
  if (v_child instanceof Refusal) return refusal;
  const v_task = Object.hasOwn(raw, "task") ? decodeLabel(raw["task"]) : undefined;
  if (v_task instanceof Refusal) return refusal;
  const v_origin = Object.hasOwn(raw, "origin") ? decodeLabel(raw["origin"]) : undefined;
  if (v_origin instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "high")) return refusal;
  const v_high = decodeFlag(raw["high"]);
  if (v_high instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "completed")) return refusal;
  const v_completed = decodeFlag(raw["completed"]);
  if (v_completed instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "reused")) return refusal;
  const v_reused = decodeFlag(raw["reused"]);
  if (v_reused instanceof Refusal) return refusal;
  const v_complete = Object.hasOwn(raw, "complete") ? decodeFlag(raw["complete"]) : undefined;
  if (v_complete instanceof Refusal) return refusal;
  const v_verdict = Object.hasOwn(raw, "verdict") ? decodeLabel(raw["verdict"]) : undefined;
  if (v_verdict instanceof Refusal) return refusal;
  const v_severities = Object.hasOwn(raw, "severities") ? decodeNames(raw["severities"]) : undefined;
  if (v_severities instanceof Refusal) return refusal;
  return { purpose: v_purpose, child: v_child, ...(v_task === undefined ? {} : { task: v_task }), ...(v_origin === undefined ? {} : { origin: v_origin }), high: v_high, completed: v_completed, reused: v_reused, ...(v_complete === undefined ? {} : { complete: v_complete }), ...(v_verdict === undefined ? {} : { verdict: v_verdict }), ...(v_severities === undefined ? {} : { severities: v_severities }) };
}

export type T_Reviews = readonly T_Review[];

export function decodeReviews(raw: unknown): T_Reviews | Refusal {
  if (!array(raw) || raw.length > 4096) return refusal;
  const values = new Array<T_Review>();
  for (const item of raw) {
    const value = decodeReview(item);
    if (value instanceof Refusal) return refusal;
    values.push(value);
  }
  return values;
}

export type T_Rounds = { readonly tag: T_RoundTag; readonly purpose: T_Purpose; readonly task?: T_Label; readonly child?: T_Label; readonly high: T_Flag; readonly child_total: T_Num; readonly high_max: T_Num; readonly reviews: T_Reviews };

export function decodeRounds(raw: unknown): T_Rounds | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "purpose", "task", "child", "high", "child_total", "high_max", "reviews"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "tag")) return refusal;
  const v_tag = decodeRoundTag(raw["tag"]);
  if (v_tag instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "purpose")) return refusal;
  const v_purpose = decodePurpose(raw["purpose"]);
  if (v_purpose instanceof Refusal) return refusal;
  const v_task = Object.hasOwn(raw, "task") ? decodeLabel(raw["task"]) : undefined;
  if (v_task instanceof Refusal) return refusal;
  const v_child = Object.hasOwn(raw, "child") ? decodeLabel(raw["child"]) : undefined;
  if (v_child instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "high")) return refusal;
  const v_high = decodeFlag(raw["high"]);
  if (v_high instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "child_total")) return refusal;
  const v_child_total = decodeNum(raw["child_total"]);
  if (v_child_total instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "high_max")) return refusal;
  const v_high_max = decodeNum(raw["high_max"]);
  if (v_high_max instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "reviews")) return refusal;
  const v_reviews = decodeReviews(raw["reviews"]);
  if (v_reviews instanceof Refusal) return refusal;
  return { tag: v_tag, purpose: v_purpose, ...(v_task === undefined ? {} : { task: v_task }), ...(v_child === undefined ? {} : { child: v_child }), high: v_high, child_total: v_child_total, high_max: v_high_max, reviews: v_reviews };
}
