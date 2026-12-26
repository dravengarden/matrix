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

export type T_Action = "add" | "edit" | "delete";

export function decodeAction(raw: unknown): T_Action | Refusal {
  return raw === "add" || raw === "edit" || raw === "delete" ? raw : refusal;
}

export type T_Actions = readonly T_Label[];

export function decodeActions(raw: unknown): T_Actions | Refusal {
  if (!array(raw) || raw.length > 0) return refusal;
  const values = new Array<T_Label>();
  for (const item of raw) {
    const value = decodeLabel(item);
    if (value instanceof Refusal) return refusal;
    values.push(value);
  }
  return values;
}

export type T_Activation = "pending" | "override";

export function decodeActivation(raw: unknown): T_Activation | Refusal {
  return raw === "pending" || raw === "override" ? raw : refusal;
}

export type T_AgentInfo = { readonly definition_rev: T_Label; readonly archived: T_Flag; readonly activation?: T_Activation };

export function decodeAgentInfo(raw: unknown): T_AgentInfo | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["definition_rev", "archived", "activation"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "definition_rev")) return refusal;
  const v_definition_rev = decodeLabel(raw["definition_rev"]);
  if (v_definition_rev instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "archived")) return refusal;
  const v_archived = decodeFlag(raw["archived"]);
  if (v_archived instanceof Refusal) return refusal;
  const v_activation = Object.hasOwn(raw, "activation") ? decodeActivation(raw["activation"]) : undefined;
  if (v_activation instanceof Refusal) return refusal;
  return { definition_rev: v_definition_rev, archived: v_archived, ...(v_activation === undefined ? {} : { activation: v_activation }) };
}

export type T_Answer = T_Compiled | T_Projected | T_Grouped;

export function decodeAnswer(raw: unknown): T_Answer | Refusal {
  if (!record(raw) || !Object.hasOwn(raw, "tag")) return refusal;
  switch (raw["tag"]) {
    case "compile": return decodeCompiled(raw);
    case "cards": return decodeProjected(raw);
    case "profiles": return decodeGrouped(raw);
    default: return refusal;
  }
}

export type T_Body = string & { readonly [brand]: "CatalogViews.Body" };

export function isBody(raw: unknown): raw is T_Body {
  return typeof raw === "string" && raw.isWellFormed() && Array.from(raw).length <= 1048576;
}
export function makeBody(raw: unknown): T_Body | Refusal {
  return isBody(raw) ? raw : refusal;
}

export function decodeBody(raw: unknown): T_Body | Refusal {
  return makeBody(raw);
}

export type T_Card = { readonly ref: T_Label; readonly kind: T_Kind; readonly name: T_Label; readonly state: T_Label; readonly summary: T_Label; readonly rev: T_Label; readonly api_rev: T_Version; readonly facts: T_Fields; readonly links: T_Labels; readonly view_rev: T_Label; readonly live_rev: T_Label; readonly actions: T_Actions; readonly facets: T_Facets };

export function decodeCard(raw: unknown): T_Card | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["ref", "kind", "name", "state", "summary", "rev", "api_rev", "facts", "links", "view_rev", "live_rev", "actions", "facets"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "ref")) return refusal;
  const v_ref = decodeLabel(raw["ref"]);
  if (v_ref instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "kind")) return refusal;
  const v_kind = decodeKind(raw["kind"]);
  if (v_kind instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "name")) return refusal;
  const v_name = decodeLabel(raw["name"]);
  if (v_name instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "state")) return refusal;
  const v_state = decodeLabel(raw["state"]);
  if (v_state instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "summary")) return refusal;
  const v_summary = decodeLabel(raw["summary"]);
  if (v_summary instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "rev")) return refusal;
  const v_rev = decodeLabel(raw["rev"]);
  if (v_rev instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "api_rev")) return refusal;
  const v_api_rev = decodeVersion(raw["api_rev"]);
  if (v_api_rev instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "facts")) return refusal;
  const v_facts = decodeFields(raw["facts"]);
  if (v_facts instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "links")) return refusal;
  const v_links = decodeLabels(raw["links"]);
  if (v_links instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "view_rev")) return refusal;
  const v_view_rev = decodeLabel(raw["view_rev"]);
  if (v_view_rev instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "live_rev")) return refusal;
  const v_live_rev = decodeLabel(raw["live_rev"]);
  if (v_live_rev instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "actions")) return refusal;
  const v_actions = decodeActions(raw["actions"]);
  if (v_actions instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "facets")) return refusal;
  const v_facets = decodeFacets(raw["facets"]);
  if (v_facets instanceof Refusal) return refusal;
  return { ref: v_ref, kind: v_kind, name: v_name, state: v_state, summary: v_summary, rev: v_rev, api_rev: v_api_rev, facts: v_facts, links: v_links, view_rev: v_view_rev, live_rev: v_live_rev, actions: v_actions, facets: v_facets };
}

export type T_CardInput = { readonly kind: T_Kind; readonly id: T_Label; readonly name: T_Label; readonly state: T_Label; readonly facts: T_Fields; readonly links: T_Labels; readonly agent?: T_AgentInfo; readonly definition_rev?: T_Label; readonly observation?: T_Label; readonly supply?: T_Body };

export function decodeCardInput(raw: unknown): T_CardInput | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["kind", "id", "name", "state", "facts", "links", "agent", "definition_rev", "observation", "supply"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "kind")) return refusal;
  const v_kind = decodeKind(raw["kind"]);
  if (v_kind instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "id")) return refusal;
  const v_id = decodeLabel(raw["id"]);
  if (v_id instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "name")) return refusal;
  const v_name = decodeLabel(raw["name"]);
  if (v_name instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "state")) return refusal;
  const v_state = decodeLabel(raw["state"]);
  if (v_state instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "facts")) return refusal;
  const v_facts = decodeFields(raw["facts"]);
  if (v_facts instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "links")) return refusal;
  const v_links = decodeLabels(raw["links"]);
  if (v_links instanceof Refusal) return refusal;
  const v_agent = Object.hasOwn(raw, "agent") ? decodeAgentInfo(raw["agent"]) : undefined;
  if (v_agent instanceof Refusal) return refusal;
  const v_definition_rev = Object.hasOwn(raw, "definition_rev") ? decodeLabel(raw["definition_rev"]) : undefined;
  if (v_definition_rev instanceof Refusal) return refusal;
  const v_observation = Object.hasOwn(raw, "observation") ? decodeLabel(raw["observation"]) : undefined;
  if (v_observation instanceof Refusal) return refusal;
  const v_supply = Object.hasOwn(raw, "supply") ? decodeBody(raw["supply"]) : undefined;
  if (v_supply instanceof Refusal) return refusal;
  return { kind: v_kind, id: v_id, name: v_name, state: v_state, facts: v_facts, links: v_links, ...(v_agent === undefined ? {} : { agent: v_agent }), ...(v_definition_rev === undefined ? {} : { definition_rev: v_definition_rev }), ...(v_observation === undefined ? {} : { observation: v_observation }), ...(v_supply === undefined ? {} : { supply: v_supply }) };
}

export type T_Cards = { readonly tag: T_CardsTag; readonly rows: T_Inputs; readonly runtimes?: T_Flag };

export function decodeCards(raw: unknown): T_Cards | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "rows", "runtimes"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "tag")) return refusal;
  const v_tag = decodeCardsTag(raw["tag"]);
  if (v_tag instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "rows")) return refusal;
  const v_rows = decodeInputs(raw["rows"]);
  if (v_rows instanceof Refusal) return refusal;
  const v_runtimes = Object.hasOwn(raw, "runtimes") ? decodeFlag(raw["runtimes"]) : undefined;
  if (v_runtimes instanceof Refusal) return refusal;
  return { tag: v_tag, rows: v_rows, ...(v_runtimes === undefined ? {} : { runtimes: v_runtimes }) };
}

export type T_CardsTag = "cards";

export function decodeCardsTag(raw: unknown): T_CardsTag | Refusal {
  return raw === "cards" ? raw : refusal;
}

export type T_Change = { readonly field: T_Label; readonly before: T_Body; readonly after: T_Body };

export function decodeChange(raw: unknown): T_Change | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["field", "before", "after"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "field")) return refusal;
  const v_field = decodeLabel(raw["field"]);
  if (v_field instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "before")) return refusal;
  const v_before = decodeBody(raw["before"]);
  if (v_before instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "after")) return refusal;
  const v_after = decodeBody(raw["after"]);
  if (v_after instanceof Refusal) return refusal;
  return { field: v_field, before: v_before, after: v_after };
}

export type T_Changes = readonly T_Change[];

export function decodeChanges(raw: unknown): T_Changes | Refusal {
  if (!array(raw) || raw.length > 4096) return refusal;
  const values = new Array<T_Change>();
  for (const item of raw) {
    const value = decodeChange(item);
    if (value instanceof Refusal) return refusal;
    values.push(value);
  }
  return values;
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

export type T_Compile = { readonly tag: T_CompileTag; readonly mode: T_Mode; readonly files: T_Files; readonly current: T_Heads; readonly originals: T_Originals };

export function decodeCompile(raw: unknown): T_Compile | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "mode", "files", "current", "originals"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "tag")) return refusal;
  const v_tag = decodeCompileTag(raw["tag"]);
  if (v_tag instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "mode")) return refusal;
  const v_mode = decodeMode(raw["mode"]);
  if (v_mode instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "files")) return refusal;
  const v_files = decodeFiles(raw["files"]);
  if (v_files instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "current")) return refusal;
  const v_current = decodeHeads(raw["current"]);
  if (v_current instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "originals")) return refusal;
  const v_originals = decodeOriginals(raw["originals"]);
  if (v_originals instanceof Refusal) return refusal;
  return { tag: v_tag, mode: v_mode, files: v_files, current: v_current, originals: v_originals };
}

export type T_CompileTag = "compile";

export function decodeCompileTag(raw: unknown): T_CompileTag | Refusal {
  return raw === "compile" ? raw : refusal;
}

export type T_Compiled = { readonly tag: T_CompileTag; readonly revisions: T_Revisions; readonly impact: T_Impacts };

export function decodeCompiled(raw: unknown): T_Compiled | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "revisions", "impact"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "tag")) return refusal;
  const v_tag = decodeCompileTag(raw["tag"]);
  if (v_tag instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "revisions")) return refusal;
  const v_revisions = decodeRevisions(raw["revisions"]);
  if (v_revisions instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "impact")) return refusal;
  const v_impact = decodeImpacts(raw["impact"]);
  if (v_impact instanceof Refusal) return refusal;
  return { tag: v_tag, revisions: v_revisions, impact: v_impact };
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

export type T_Current = { readonly key: T_Label; readonly revision: T_Label };

export function decodeCurrent(raw: unknown): T_Current | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["key", "revision"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "key")) return refusal;
  const v_key = decodeLabel(raw["key"]);
  if (v_key instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "revision")) return refusal;
  const v_revision = decodeLabel(raw["revision"]);
  if (v_revision instanceof Refusal) return refusal;
  return { key: v_key, revision: v_revision };
}

export type T_Facet = { readonly rev: T_Label; readonly tokens: T_Time };

export function decodeFacet(raw: unknown): T_Facet | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["rev", "tokens"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "rev")) return refusal;
  const v_rev = decodeLabel(raw["rev"]);
  if (v_rev instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "tokens")) return refusal;
  const v_tokens = decodeTime(raw["tokens"]);
  if (v_tokens instanceof Refusal) return refusal;
  return { rev: v_rev, tokens: v_tokens };
}

export type T_Facets = { readonly supply?: T_Facet; readonly bindings?: T_Facet };

export function decodeFacets(raw: unknown): T_Facets | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["supply", "bindings"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  const v_supply = Object.hasOwn(raw, "supply") ? decodeFacet(raw["supply"]) : undefined;
  if (v_supply instanceof Refusal) return refusal;
  const v_bindings = Object.hasOwn(raw, "bindings") ? decodeFacet(raw["bindings"]) : undefined;
  if (v_bindings instanceof Refusal) return refusal;
  return { ...(v_supply === undefined ? {} : { supply: v_supply }), ...(v_bindings === undefined ? {} : { bindings: v_bindings }) };
}

export type T_Fact = T_Compile | T_Cards | T_Profiles;

export function decodeFact(raw: unknown): T_Fact | Refusal {
  if (!record(raw) || !Object.hasOwn(raw, "tag")) return refusal;
  switch (raw["tag"]) {
    case "compile": return decodeCompile(raw);
    case "cards": return decodeCards(raw);
    case "profiles": return decodeProfiles(raw);
    default: return refusal;
  }
}

export type T_Facts = readonly T_Fact[];

export function decodeFacts(raw: unknown): T_Facts | Refusal {
  if (!array(raw) || raw.length > 4096) return refusal;
  const values = new Array<T_Fact>();
  for (const item of raw) {
    const value = decodeFact(item);
    if (value instanceof Refusal) return refusal;
    values.push(value);
  }
  return values;
}

export type T_Fields = { readonly runtime?: T_Label; readonly backend?: T_Label; readonly usable?: T_Flag; readonly revision?: T_Time; readonly candidates?: T_Time; readonly provider?: T_Label; readonly provider_key?: T_Label; readonly eligible?: T_Flag; readonly ready?: T_Flag; readonly verified?: T_Flag; readonly connected?: T_Flag; readonly schedulable?: T_Flag; readonly sessions?: T_Time; readonly active?: T_Flag; readonly status?: T_Label; readonly queued?: T_Time; readonly available?: T_Flag; readonly family?: T_Label; readonly vendor?: T_Label; readonly maker?: T_Label; readonly bindings?: T_Time; readonly shared?: T_Flag; readonly active_revision?: T_Label; readonly pending_revision?: T_Label; readonly approval_pending?: T_Flag; readonly task?: T_Label; readonly context_window?: T_Time };

export function decodeFields(raw: unknown): T_Fields | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["runtime", "backend", "usable", "revision", "candidates", "provider", "provider_key", "eligible", "ready", "verified", "connected", "schedulable", "sessions", "active", "status", "queued", "available", "family", "vendor", "maker", "bindings", "shared", "active_revision", "pending_revision", "approval_pending", "task", "context_window"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  const v_runtime = Object.hasOwn(raw, "runtime") ? decodeLabel(raw["runtime"]) : undefined;
  if (v_runtime instanceof Refusal) return refusal;
  const v_backend = Object.hasOwn(raw, "backend") ? decodeLabel(raw["backend"]) : undefined;
  if (v_backend instanceof Refusal) return refusal;
  const v_usable = Object.hasOwn(raw, "usable") ? decodeFlag(raw["usable"]) : undefined;
  if (v_usable instanceof Refusal) return refusal;
  const v_revision = Object.hasOwn(raw, "revision") ? decodeTime(raw["revision"]) : undefined;
  if (v_revision instanceof Refusal) return refusal;
  const v_candidates = Object.hasOwn(raw, "candidates") ? decodeTime(raw["candidates"]) : undefined;
  if (v_candidates instanceof Refusal) return refusal;
  const v_provider = Object.hasOwn(raw, "provider") ? decodeLabel(raw["provider"]) : undefined;
  if (v_provider instanceof Refusal) return refusal;
  const v_provider_key = Object.hasOwn(raw, "provider_key") ? decodeLabel(raw["provider_key"]) : undefined;
  if (v_provider_key instanceof Refusal) return refusal;
  const v_eligible = Object.hasOwn(raw, "eligible") ? decodeFlag(raw["eligible"]) : undefined;
  if (v_eligible instanceof Refusal) return refusal;
  const v_ready = Object.hasOwn(raw, "ready") ? decodeFlag(raw["ready"]) : undefined;
  if (v_ready instanceof Refusal) return refusal;
  const v_verified = Object.hasOwn(raw, "verified") ? decodeFlag(raw["verified"]) : undefined;
  if (v_verified instanceof Refusal) return refusal;
  const v_connected = Object.hasOwn(raw, "connected") ? decodeFlag(raw["connected"]) : undefined;
  if (v_connected instanceof Refusal) return refusal;
  const v_schedulable = Object.hasOwn(raw, "schedulable") ? decodeFlag(raw["schedulable"]) : undefined;
  if (v_schedulable instanceof Refusal) return refusal;
  const v_sessions = Object.hasOwn(raw, "sessions") ? decodeTime(raw["sessions"]) : undefined;
  if (v_sessions instanceof Refusal) return refusal;
  const v_active = Object.hasOwn(raw, "active") ? decodeFlag(raw["active"]) : undefined;
  if (v_active instanceof Refusal) return refusal;
  const v_status = Object.hasOwn(raw, "status") ? decodeLabel(raw["status"]) : undefined;
  if (v_status instanceof Refusal) return refusal;
  const v_queued = Object.hasOwn(raw, "queued") ? decodeTime(raw["queued"]) : undefined;
  if (v_queued instanceof Refusal) return refusal;
  const v_available = Object.hasOwn(raw, "available") ? decodeFlag(raw["available"]) : undefined;
  if (v_available instanceof Refusal) return refusal;
  const v_family = Object.hasOwn(raw, "family") ? decodeLabel(raw["family"]) : undefined;
  if (v_family instanceof Refusal) return refusal;
  const v_vendor = Object.hasOwn(raw, "vendor") ? decodeLabel(raw["vendor"]) : undefined;
  if (v_vendor instanceof Refusal) return refusal;
  const v_maker = Object.hasOwn(raw, "maker") ? decodeLabel(raw["maker"]) : undefined;
  if (v_maker instanceof Refusal) return refusal;
  const v_bindings = Object.hasOwn(raw, "bindings") ? decodeTime(raw["bindings"]) : undefined;
  if (v_bindings instanceof Refusal) return refusal;
  const v_shared = Object.hasOwn(raw, "shared") ? decodeFlag(raw["shared"]) : undefined;
  if (v_shared instanceof Refusal) return refusal;
  const v_active_revision = Object.hasOwn(raw, "active_revision") ? decodeLabel(raw["active_revision"]) : undefined;
  if (v_active_revision instanceof Refusal) return refusal;
  const v_pending_revision = Object.hasOwn(raw, "pending_revision") ? decodeLabel(raw["pending_revision"]) : undefined;
  if (v_pending_revision instanceof Refusal) return refusal;
  const v_approval_pending = Object.hasOwn(raw, "approval_pending") ? decodeFlag(raw["approval_pending"]) : undefined;
  if (v_approval_pending instanceof Refusal) return refusal;
  const v_task = Object.hasOwn(raw, "task") ? decodeLabel(raw["task"]) : undefined;
  if (v_task instanceof Refusal) return refusal;
  const v_context_window = Object.hasOwn(raw, "context_window") ? decodeTime(raw["context_window"]) : undefined;
  if (v_context_window instanceof Refusal) return refusal;
  return { ...(v_runtime === undefined ? {} : { runtime: v_runtime }), ...(v_backend === undefined ? {} : { backend: v_backend }), ...(v_usable === undefined ? {} : { usable: v_usable }), ...(v_revision === undefined ? {} : { revision: v_revision }), ...(v_candidates === undefined ? {} : { candidates: v_candidates }), ...(v_provider === undefined ? {} : { provider: v_provider }), ...(v_provider_key === undefined ? {} : { provider_key: v_provider_key }), ...(v_eligible === undefined ? {} : { eligible: v_eligible }), ...(v_ready === undefined ? {} : { ready: v_ready }), ...(v_verified === undefined ? {} : { verified: v_verified }), ...(v_connected === undefined ? {} : { connected: v_connected }), ...(v_schedulable === undefined ? {} : { schedulable: v_schedulable }), ...(v_sessions === undefined ? {} : { sessions: v_sessions }), ...(v_active === undefined ? {} : { active: v_active }), ...(v_status === undefined ? {} : { status: v_status }), ...(v_queued === undefined ? {} : { queued: v_queued }), ...(v_available === undefined ? {} : { available: v_available }), ...(v_family === undefined ? {} : { family: v_family }), ...(v_vendor === undefined ? {} : { vendor: v_vendor }), ...(v_maker === undefined ? {} : { maker: v_maker }), ...(v_bindings === undefined ? {} : { bindings: v_bindings }), ...(v_shared === undefined ? {} : { shared: v_shared }), ...(v_active_revision === undefined ? {} : { active_revision: v_active_revision }), ...(v_pending_revision === undefined ? {} : { pending_revision: v_pending_revision }), ...(v_approval_pending === undefined ? {} : { approval_pending: v_approval_pending }), ...(v_task === undefined ? {} : { task: v_task }), ...(v_context_window === undefined ? {} : { context_window: v_context_window }) };
}

export type T_FileEntry = { readonly path: T_Label; readonly text: T_Body };

export function decodeFileEntry(raw: unknown): T_FileEntry | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["path", "text"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "path")) return refusal;
  const v_path = decodeLabel(raw["path"]);
  if (v_path instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "text")) return refusal;
  const v_text = decodeBody(raw["text"]);
  if (v_text instanceof Refusal) return refusal;
  return { path: v_path, text: v_text };
}

export type T_Files = readonly T_FileEntry[];

export function decodeFiles(raw: unknown): T_Files | Refusal {
  if (!array(raw) || raw.length > 4096) return refusal;
  const values = new Array<T_FileEntry>();
  for (const item of raw) {
    const value = decodeFileEntry(item);
    if (value instanceof Refusal) return refusal;
    values.push(value);
  }
  return values;
}

export type T_Flag = boolean;

export function decodeFlag(raw: unknown): T_Flag | Refusal {
  return typeof raw === "boolean" ? raw : refusal;
}

export type T_Grouped = { readonly tag: T_ProfilesTag; readonly cards: T_ProfileCards };

export function decodeGrouped(raw: unknown): T_Grouped | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "cards"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "tag")) return refusal;
  const v_tag = decodeProfilesTag(raw["tag"]);
  if (v_tag instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "cards")) return refusal;
  const v_cards = decodeProfileCards(raw["cards"]);
  if (v_cards instanceof Refusal) return refusal;
  return { tag: v_tag, cards: v_cards };
}

export type T_Heads = readonly T_Current[];

export function decodeHeads(raw: unknown): T_Heads | Refusal {
  if (!array(raw) || raw.length > 4096) return refusal;
  const values = new Array<T_Current>();
  for (const item of raw) {
    const value = decodeCurrent(item);
    if (value instanceof Refusal) return refusal;
    values.push(value);
  }
  return values;
}

export type T_Impact = { readonly key: T_Label; readonly action: T_Action; readonly changes: T_Changes; readonly affected: T_Labels; readonly dependencies: T_MaybeLabels; readonly effective_revision: T_MaybeBody };

export function decodeImpact(raw: unknown): T_Impact | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["key", "action", "changes", "affected", "dependencies", "effective_revision"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "key")) return refusal;
  const v_key = decodeLabel(raw["key"]);
  if (v_key instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "action")) return refusal;
  const v_action = decodeAction(raw["action"]);
  if (v_action instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "changes")) return refusal;
  const v_changes = decodeChanges(raw["changes"]);
  if (v_changes instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "affected")) return refusal;
  const v_affected = decodeLabels(raw["affected"]);
  if (v_affected instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "dependencies")) return refusal;
  const v_dependencies = decodeMaybeLabels(raw["dependencies"]);
  if (v_dependencies instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "effective_revision")) return refusal;
  const v_effective_revision = decodeMaybeBody(raw["effective_revision"]);
  if (v_effective_revision instanceof Refusal) return refusal;
  return { key: v_key, action: v_action, changes: v_changes, affected: v_affected, dependencies: v_dependencies, effective_revision: v_effective_revision };
}

export type T_Impacts = readonly T_Impact[];

export function decodeImpacts(raw: unknown): T_Impacts | Refusal {
  if (!array(raw) || raw.length > 4096) return refusal;
  const values = new Array<T_Impact>();
  for (const item of raw) {
    const value = decodeImpact(item);
    if (value instanceof Refusal) return refusal;
    values.push(value);
  }
  return values;
}

export type T_Inputs = readonly T_CardInput[];

export function decodeInputs(raw: unknown): T_Inputs | Refusal {
  if (!array(raw) || raw.length > 4096) return refusal;
  const values = new Array<T_CardInput>();
  for (const item of raw) {
    const value = decodeCardInput(item);
    if (value instanceof Refusal) return refusal;
    values.push(value);
  }
  return values;
}

export type T_Kind = "agent" | "route" | "account" | "identity" | "entitlement" | "machine" | "service" | "session" | "call" | "runtime" | "model" | "skill" | "mcp_server" | "policy_profile" | "automation" | "workspace" | "provider" | "offering";

export function decodeKind(raw: unknown): T_Kind | Refusal {
  return raw === "agent" || raw === "route" || raw === "account" || raw === "identity" || raw === "entitlement" || raw === "machine" || raw === "service" || raw === "session" || raw === "call" || raw === "runtime" || raw === "model" || raw === "skill" || raw === "mcp_server" || raw === "policy_profile" || raw === "automation" || raw === "workspace" || raw === "provider" || raw === "offering" ? raw : refusal;
}

export type T_Label = string & { readonly [brand]: "CatalogViews.Label" };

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

export type T_MaybeBody = T_Body | null;

export function decodeMaybeBody(raw: unknown): T_MaybeBody | Refusal {
  return raw === null ? null : decodeBody(raw);
}

export type T_MaybeLabels = T_Labels | null;

export function decodeMaybeLabels(raw: unknown): T_MaybeLabels | Refusal {
  return raw === null ? null : decodeLabels(raw);
}

export type T_Mode = "validate" | "preview";

export function decodeMode(raw: unknown): T_Mode | Refusal {
  return raw === "validate" || raw === "preview" ? raw : refusal;
}

export type T_Original = { readonly key: T_Label; readonly fields: T_Body; readonly dependencies: T_Labels };

export function decodeOriginal(raw: unknown): T_Original | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["key", "fields", "dependencies"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "key")) return refusal;
  const v_key = decodeLabel(raw["key"]);
  if (v_key instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "fields")) return refusal;
  const v_fields = decodeBody(raw["fields"]);
  if (v_fields instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "dependencies")) return refusal;
  const v_dependencies = decodeLabels(raw["dependencies"]);
  if (v_dependencies instanceof Refusal) return refusal;
  return { key: v_key, fields: v_fields, dependencies: v_dependencies };
}

export type T_Originals = readonly T_Original[];

export function decodeOriginals(raw: unknown): T_Originals | Refusal {
  if (!array(raw) || raw.length > 4096) return refusal;
  const values = new Array<T_Original>();
  for (const item of raw) {
    const value = decodeOriginal(item);
    if (value instanceof Refusal) return refusal;
    values.push(value);
  }
  return values;
}

export type T_Profile = { readonly id: T_Label; readonly revision: T_Time; readonly resource: T_Label; readonly affected_agents: T_Labels; readonly shared: T_Flag };

export function decodeProfile(raw: unknown): T_Profile | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["id", "revision", "resource", "affected_agents", "shared"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "id")) return refusal;
  const v_id = decodeLabel(raw["id"]);
  if (v_id instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "revision")) return refusal;
  const v_revision = decodeTime(raw["revision"]);
  if (v_revision instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "resource")) return refusal;
  const v_resource = decodeLabel(raw["resource"]);
  if (v_resource instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "affected_agents")) return refusal;
  const v_affected_agents = decodeLabels(raw["affected_agents"]);
  if (v_affected_agents instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "shared")) return refusal;
  const v_shared = decodeFlag(raw["shared"]);
  if (v_shared instanceof Refusal) return refusal;
  return { id: v_id, revision: v_revision, resource: v_resource, affected_agents: v_affected_agents, shared: v_shared };
}

export type T_ProfileCards = readonly T_Profile[];

export function decodeProfileCards(raw: unknown): T_ProfileCards | Refusal {
  if (!array(raw) || raw.length > 4096) return refusal;
  const values = new Array<T_Profile>();
  for (const item of raw) {
    const value = decodeProfile(item);
    if (value instanceof Refusal) return refusal;
    values.push(value);
  }
  return values;
}

export type T_ProfileRow = { readonly id: T_Label; readonly revision: T_Time; readonly resource: T_Label; readonly agent_id: T_Label; readonly shared: T_Flag };

export function decodeProfileRow(raw: unknown): T_ProfileRow | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["id", "revision", "resource", "agent_id", "shared"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "id")) return refusal;
  const v_id = decodeLabel(raw["id"]);
  if (v_id instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "revision")) return refusal;
  const v_revision = decodeTime(raw["revision"]);
  if (v_revision instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "resource")) return refusal;
  const v_resource = decodeLabel(raw["resource"]);
  if (v_resource instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "agent_id")) return refusal;
  const v_agent_id = decodeLabel(raw["agent_id"]);
  if (v_agent_id instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "shared")) return refusal;
  const v_shared = decodeFlag(raw["shared"]);
  if (v_shared instanceof Refusal) return refusal;
  return { id: v_id, revision: v_revision, resource: v_resource, agent_id: v_agent_id, shared: v_shared };
}

export type T_ProfileRows = readonly T_ProfileRow[];

export function decodeProfileRows(raw: unknown): T_ProfileRows | Refusal {
  if (!array(raw) || raw.length > 4096) return refusal;
  const values = new Array<T_ProfileRow>();
  for (const item of raw) {
    const value = decodeProfileRow(item);
    if (value instanceof Refusal) return refusal;
    values.push(value);
  }
  return values;
}

export type T_Profiles = { readonly tag: T_ProfilesTag; readonly rows: T_ProfileRows };

export function decodeProfiles(raw: unknown): T_Profiles | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "rows"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "tag")) return refusal;
  const v_tag = decodeProfilesTag(raw["tag"]);
  if (v_tag instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "rows")) return refusal;
  const v_rows = decodeProfileRows(raw["rows"]);
  if (v_rows instanceof Refusal) return refusal;
  return { tag: v_tag, rows: v_rows };
}

export type T_ProfilesTag = "profiles";

export function decodeProfilesTag(raw: unknown): T_ProfilesTag | Refusal {
  return raw === "profiles" ? raw : refusal;
}

export type T_Projected = { readonly tag: T_CardsTag; readonly cards: T_Results };

export function decodeProjected(raw: unknown): T_Projected | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "cards"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "tag")) return refusal;
  const v_tag = decodeCardsTag(raw["tag"]);
  if (v_tag instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "cards")) return refusal;
  const v_cards = decodeResults(raw["cards"]);
  if (v_cards instanceof Refusal) return refusal;
  return { tag: v_tag, cards: v_cards };
}

export type T_Results = readonly T_Card[];

export function decodeResults(raw: unknown): T_Results | Refusal {
  if (!array(raw) || raw.length > 4096) return refusal;
  const values = new Array<T_Card>();
  for (const item of raw) {
    const value = decodeCard(item);
    if (value instanceof Refusal) return refusal;
    values.push(value);
  }
  return values;
}

export type T_Revision = { readonly key: T_Label; readonly revision: T_Label; readonly runtime_skill?: T_Body };

export function decodeRevision(raw: unknown): T_Revision | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["key", "revision", "runtime_skill"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "key")) return refusal;
  const v_key = decodeLabel(raw["key"]);
  if (v_key instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "revision")) return refusal;
  const v_revision = decodeLabel(raw["revision"]);
  if (v_revision instanceof Refusal) return refusal;
  const v_runtime_skill = Object.hasOwn(raw, "runtime_skill") ? decodeBody(raw["runtime_skill"]) : undefined;
  if (v_runtime_skill instanceof Refusal) return refusal;
  return { key: v_key, revision: v_revision, ...(v_runtime_skill === undefined ? {} : { runtime_skill: v_runtime_skill }) };
}

export type T_Revisions = readonly T_Revision[];

export function decodeRevisions(raw: unknown): T_Revisions | Refusal {
  if (!array(raw) || raw.length > 4096) return refusal;
  const values = new Array<T_Revision>();
  for (const item of raw) {
    const value = decodeRevision(item);
    if (value instanceof Refusal) return refusal;
    values.push(value);
  }
  return values;
}

export type T_Time = number & { readonly [brand]: "CatalogViews.Time" };

export function isTime(raw: unknown): raw is T_Time {
  return typeof raw === "number" && Number.isSafeInteger(raw) && raw >= 0 && raw <= 9007199254740991;
}
export function makeTime(raw: unknown): T_Time | Refusal {
  return isTime(raw) ? raw : refusal;
}

export function decodeTime(raw: unknown): T_Time | Refusal {
  return makeTime(raw);
}

export type T_Version = "matrix.card.v1";

export function decodeVersion(raw: unknown): T_Version | Refusal {
  return raw === "matrix.card.v1" ? raw : refusal;
}
