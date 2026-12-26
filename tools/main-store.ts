// SQLite part of the Session mutation inventory. Only ownership is curated.
// Statements, locations and counts come from production source on every run.
import { createHash } from "node:crypto";
import { readFile, readdir } from "node:fs/promises";
import { sqliteTables } from "./check-legacy-inventory.ts";
import { rustFunctions, tsCode } from "./check-structure.ts";

type Domain = { domain: string; state: string; branch: string };
const owners = new Map<string, Domain>();
function group(domain: string, state: string, branch: string, names: string) {
  for (const table of names.trim().split(/\s+/)) {
    if (owners.has(table)) throw new Error(`Duplicate Main owner for ${table}`);
    owners.set(table, { domain, state, branch: branch ? `matrix/${branch}` : "-" });
  }
}

// A branch names the implementation to inspect, not evidence of activation.
// "partial" has both old and new paths. "assigned" has a piece but no
// replacement to inspect yet. "never" is a retirement decision, even where
// old code still exists. Keep unassigned work visible as "nobody".
group(
  "Preferences",
  "moved",
  "ledger-reader",
  "user_preference_operations user_preference_owners user_preferences",
);
group("Agent API receipts", "moved", "ledger-receipts-switch", "agent_api_operations");
group(
  "Experiment definitions",
  "moved",
  "ledger-receipts-switch",
  "experiment_audit_log experiment_decision_snapshots experiment_proposals experiment_revisions experiments",
);
group("Transcripts", "partial", "transcript-writer", "events transcript_anchors");
group(
  "Library",
  "moved",
  "library-switch",
  "draft_document_history draft_document_operations draft_document_owners draft_document_purged_ops draft_document_tombstones draft_document_trash_meta draft_documents draft_workspace_folder_imports folder_trash_only_receipts session_folders workspace_item_order",
);
group("Notification deliveries", "moved", "principal-notifications", "notification_deliveries");
group("Notification outbox", "assigned", "", "notification_intents");
group("Pinned documents", "moved", "catalog-moves", "session_doc_snapshots session_pinned_docs");
group("Incidents", "moved", "incidents-writer", "runtime_incidents");
group(
  "Session: queue and prompts",
  "dark",
  "session-actor",
  "prompt_dispatches scheduled_wakeups session_draft_transfers session_reservations session_work_leases session_work",
);
group("Session: row", "partial", "session-details", "sessions");
group("Settings", "partial", "settings-home", "settings");
group(
  "Session: context, lineage, agent",
  "partial",
  "session-details",
  "archived_lineage_events archived_lineage_segments serialized_account_requirements session_active_spec session_agent_segments session_agents session_duplicate_receipts session_experiment_assignments session_lineage_edges session_native_conversations session_policy_intents session_turn_completions",
);
group("Pi dispatch receipts", "nobody", "", "pi_dispatch_reservations");
group("Session: agent advance", "never", "", "session_agent_advances");
group(
  "Session: provider sign-in transition",
  "nobody",
  "",
  "provider_session_transition_commits provider_session_transition_stops provider_session_transitions",
);
group("Purge effects", "dark", "purge-in-ledger", "native_conversation_purges worktree_deletions");
group("Observed subagents", "dark", "subagent-events-home", "subagent_events");
group("Swarm worker storage", "nobody", "", "subagent_notices subagent_sessions subagent_turns");
group(
  "Calls",
  "dark",
  "work-move",
  "approval_notices managed_agent_calls managed_call_approval_revisions managed_call_approvals managed_review_inputs managed_review_sources",
);
group(
  "Notices",
  "dark",
  "work-move",
  "background_command_notices managed_call_notices peer_notices",
);
group("Watches", "dark", "work-move", "peer_watches");
group(
  "Tasks",
  "dark",
  "work-move",
  "background_commands standalone_browser_operations standalone_browsers",
);
group("Native tasks", "dark", "subagent-events-home", "session_worker_task_observations");
group("Route receipts", "assigned", "", "route_receipts");
group("Task acknowledgements", "dark", "stage10-readers", "task_acknowledgements");
group(
  "Widgets",
  "dark",
  "widgets-home",
  "session_widget_clears session_widget_interactions session_widgets",
);
group(
  "Widget HTML versions",
  "never",
  "",
  "session_widget_html_stage_begins session_widget_html_stage_chunks session_widget_html_stages session_widget_html_versions",
);
group(
  "Catalog",
  "dark",
  "catalog-moves",
  "agent_mcp_servers agent_policy_profiles agent_replacements agent_revisions agent_skills agents mcp_servers policy_profiles routes skills",
);
group(
  "Portolan",
  "dark",
  "supply-portolan-home",
  "portolan_approvals portolan_audit portolan_outbox portolan_watermark",
);
group(
  "Supply",
  "dark",
  "supply-portolan-home",
  "agent_offering_shortlists custom_endpoints models offerings providers",
);
group("Translation cache", "dark", "stage10-readers", "doc_translation_cache");
group(
  "Account holds (B)",
  "dark",
  "stage10-readers",
  "provider_account_controls provider_account_fences provider_account_restores provider_account_unobserved_files",
);
group("Machines (C)", "dark", "stage10-readers", "machine_enrollment_tokens machines");
group(
  "Usage (C)",
  "dark",
  "usage-home",
  "provider_usage_events provider_usage_producers usage_execution_machines",
);
group(
  "Account registry (A)",
  "partial",
  "accounts-registry-b",
  "account_metadata browser_pending_navigations browser_placements entitlements identities identity_link_operations identity_links provider_account_agent_stops provider_account_grants provider_account_operations provider_account_registries provider_account_stops provider_accounts provider_browser_share_bindings provider_browser_share_members provider_browser_shares provider_grant_routes provider_legacy_browsers provider_login_operations provider_native_generations provider_native_login_renewals quota_observation_pools quota_pools",
);
group(
  "Reset schedules and actions (D)",
  "dark",
  "quota-admission-home",
  "provider_account_reset_schedules provider_action_logs scheduled_provider_actions",
);
group(
  "Admission policy, tool grants (E)",
  "dark",
  "quota-admission-home",
  "p10_account_grants p10_admission_freezes p10_admission_records p10_management_profiles p10_profile_bindings p10_reservation_ledger passive_spend_ledger specialized_tool_grants specialized_tool_holds",
);
group(
  "Auth (F)",
  "dark",
  "stage10-readers",
  "active_client_leases admin_passkeys auth_audit_events automation_notification_prefs browser_device_bindings capacity_waiters cardea_operation_capacity cardea_operations cardea_v4_intents cardea_v4_logins cardea_v4_proofs core_security_authority external_passkey_ceremonies oidc_logout_jtis user_api_tokens user_device_refresh_tokens user_devices user_passkeys user_sessions users web_push_subscription_capabilities web_push_subscriptions",
);
group(
  "Plugin journals",
  "dark",
  "plugin-journals",
  "plugin_install_operations plugin_install_staging_resolutions plugin_uninstall_operations plugin_uninstall_resolutions telemetry_binding_journal",
);
group("Cache facts", "partial", "cache-facts", "experiment_mcp_call_facts turn_cache_facts");
group("Cache events", "moved", "cache-facts", "session_cache_events");
group(
  "Marks of the moves",
  "assigned",
  "",
  "_sqlx_migrations file_restores file_start library_moved session_births session_purges",
);
group(
  "Swarms",
  "never",
  "",
  "swarm_members swarm_messages swarm_notices swarm_operations swarm_read_cursors swarm_tasks swarms",
);
group(
  "Automations",
  "never",
  "",
  "automation_approval_challenges automation_capacity_locks automation_machine_fences automation_notification_deliveries automation_notification_intents automation_operation_receipts automation_revision_bindings automation_revisions automation_run_descendants automation_runs automations",
);
group(
  "Retired",
  "never",
  "",
  "binding_snapshots ci_hosts ci_jobs ci_workers registry_bundles registry_candidates registry_changes registry_releases registry_revisions session_mutation_receipts turn_cache_backfill_state subagent_definitions",
);
group(
  "Retired workflows",
  "never",
  "",
  "workflows workflow_events workflow_agents workflow_rpc_receipts workflow_notices",
);

type Site = { path: string; line: number; fn: string; sql: string };
export type Access = Site & Domain & { operation: string; table: string; write: boolean };
// A dynamic table cannot safely be assumed to belong to a new database.
const dynamic: Domain = { domain: "Dynamic SQL (review)", state: "nobody", branch: "-" };
const lifecycle: Domain = { domain: "Main lifetime", state: "assigned", branch: "-" };
const identifier = /(?:[a-z_]\w*|\{[^{}]*\}|"(?:[^"]|"")+"|\[[^\]]+\]|`[^`]+`)/i;
const operation =
  /\b(insert(?:\s+or\s+\w+)?\s+into|replace\s+into|update(?:\s+or\s+\w+)?|delete\s+from|alter\s+table|(?:drop|create)\s+(?:table|view|trigger)(?:\s+if\s+(?:not\s+)?exists)?|from|join)\s+/i;
const reference = new RegExp(
  operation.source + "(?:(?:" + identifier.source + ")\\s*\\.\\s*)?(" + identifier.source + ")",
  "gi",
);

function domainOf(path: string, table: string) {
  if (!table.startsWith("{")) return owners.get(table);
  // Table families selected by the existing builders. Keep every unresolved
  // identifier visible and ratcheted, even if it could refer to another file.
  const families: [RegExp, string][] = [
    [/notices\/ledger/, "managed_call_notices"],
    [/provider_accounts\/identities/, "identity_links"],
    [/managed_calls\//, "managed_call_notices"],
    [/\/library\//, "draft_documents"],
    [/\/(agents|policy_profiles)\//, "agents"],
    [/\/supply\.rs/, "providers"],
    [/\/transcripts[./]/, "events"],
    [/\/portolan[./]/, "portolan_approvals"],
    [/\/auth\/file\.rs|core_passkeys\.rs/, "user_passkeys"],
    [/\/plugin_operations\.rs/, "plugin_install_operations"],
    [/\/session_marks\//, "session_births"],
  ];
  return owners.get(families.find(([pattern]) => pattern.test(path))?.[1] ?? "") ?? dynamic;
}

function inspect(site: Site): Access[] {
  // Keep the original text for review. Quoted values and comments cannot
  // introduce a second statement. A split builder must not lose its verb.
  const sql = site.sql
    .replace(/\b(into|from|join|update|table)\s+'(\w+)'/gi, '$1 "$2"')
    .replace(/\/\*[\s\S]*?\*\/|--[^\n]*|'(?:[^']|'')*'/g, (text) =>
      text.startsWith("'") ? "?" : " ",
    )
    .replace(
      /\b((?:insert(?:\s+or\s+\w+)?|replace)\s+into|delete\s+from|update)\s+$/i,
      "$1 {fragment}",
    );
  const result: Access[] = [];
  const shown = site.sql.replace(/\s+/g, " ").trim();
  for (const match of sql.matchAll(reference)) {
    const op = match[1]!.toLowerCase().replace(/\s+/g, " ");
    const table = match[2]!.replace(/^["`\[]|["`\]]$/g, "").toLowerCase();
    const write = op !== "from" && op !== "join";
    if (
      !write &&
      !/\b(?:select|insert|delete|update|with|where|values)\b/i.test(sql) &&
      !/^\s*(?:FROM|JOIN)\b/.test(sql)
    )
      continue;
    const owner = domainOf(site.path, table);
    if (owner) result.push({ ...site, ...owner, sql: shown, operation: op, table, write });
  }
  return result;
}

export function key(edge: Access): string {
  const digest = createHash("sha256").update(edge.sql).digest("hex").slice(0, 16);
  return `main:${edge.operation}:${edge.table}:${edge.fn}:${digest}`;
}

// Look up source offsets in lexed text. The structure checker already
// supplies qualified Rust names in declaration order, but no positions.
function matching(code: string, open: number) {
  const left = code[open];
  const right = left === "(" ? ")" : "}";
  let depth = 0;
  for (let i = open; i < code.length; i++) {
    if (code[i] === left) depth++;
    else if (code[i] === right && --depth === 0) return i;
  }
  return -1;
}

type Range = { name: string; start: number; end: number };
function locator(path: string, source: string, code: string, ts = false) {
  const ranges: Range[] = [];
  const add = (name: string, start: number, end: number) => {
    ranges.push({ name, start, end });
  };
  if (ts) {
    for (const m of code.matchAll(
      /\b(?:function\s+(\w+)|const\s+(\w+)\s*=\s*(?:async\s*)?)\s*\(/g,
    )) {
      const close = matching(code, code.indexOf("(", m.index));
      const body = code.slice(close + 1).match(/^[^;{]*\{/);
      if (!body || (m[2] && !body[0].includes("=>"))) continue;
      add((m[1] ?? m[2])!, m.index, matching(code, close + body[0].length));
    }
  } else {
    for (const m of code.matchAll(/\bmacro_rules!\s*(\w+)\s*[{(]/g)) {
      add(m[1] + "!", m.index, matching(code, m.index + m[0].length - 1));
    }
    for (const m of code.matchAll(/\b(\w+)!\s*\(\s*(PostgresStorage|SqliteStorage)\s*,/g)) {
      add(m[2] + "::" + m[1] + "!", m.index, matching(code, code.indexOf("(", m.index)));
    }
    for (const m of code.matchAll(/\b(?:const|static)\s+(\w+)\s*:[^=]*=[^;]*;/g)) {
      add(m[1]!, m.index, m.index + m[0].length);
    }
    for (const m of code.matchAll(/\b\w+!\s*\(\s*(\w+_(?:pg|sqlite))\s*,/g)) {
      add(m[1]!, m.index, matching(code, code.indexOf("(", m.index)));
    }
    // A semicolon inside an array return type does not end a signature.
    const signatures = code.replace(/\[[^\[\]]*;\s*\d+\]/g, (s) => s.replace(";", " "));
    const names = rustFunctions(signatures);
    let index = 0;
    for (const m of signatures.matchAll(/\bfn\s+(\w+)/g)) {
      const params = signatures.indexOf("(", m.index);
      if (params < 0) continue;
      const close = matching(signatures, params);
      const body = signatures.slice(close + 1).match(/^[^;{]*\{/);
      if (!body || close < 0) continue;
      const end = matching(code, close + body[0].length);
      if (end < 0) continue;
      const name = names[index]?.name;
      if (name?.split("::").at(-1) === m[1]) {
        add(name!, m.index, end);
        index++;
      } else add(m[1]!, m.index, end);
    }
  }
  return (at: number, sql: string): Site => {
    const fn = ranges.findLast((r) => r.start <= at && r.end >= at)?.name ?? "<module>";
    return { path, line: source.slice(0, at).split("\n").length, fn, sql };
  };
}

// Only the ledger transaction updates core_<domain>_moved. A dynamic
// UPDATE on a different table or connection still needs Main review.
function ledgerMoveUpdate(site: Site, code: string, start: number, end: number): boolean {
  const root = "components/store/src/store/ledger_place";
  const restore =
    site.path === root + ".rs" &&
    site.fn === "deal_with_restores" &&
    site.sql === "UPDATE {} SET restored=?";
  const generation =
    site.path === root + "/settle.rs" &&
    site.fn === "Store::settle_on_home" &&
    site.sql === "UPDATE {} SET generation=?";
  if (!restore && !generation) return false;
  const before = code.slice(code.lastIndexOf("fn ", start), start).replace(/\s+/g, " ");
  const after = code.slice(end, end + 160).replace(/\s+/g, " ");
  if (restore) {
    return (
      before.endsWith(
        "fn deal_with_restores<D: Domain>(tx: &CoreTx<'_, D>) -> Result<()> { if D::COPY_IN_DOUBT { let query = format!(",
      ) &&
      after.startsWith(
        ", moved_table(D::NAME)); tx.execute(&query, [file_origin::recorded_restore(tx)?])?;",
      )
    );
  }
  return (
    before.endsWith(
      "ledger .core::<D, _>(WriteClass::Control, move |tx| { still(tx, &home, &last)?; " +
        "if rows != last.rows { D::clear(tx)?; D::write(tx, &rows, now)?; let moved = format!(",
    ) && after.startsWith(", moved_table(D::NAME)); tx.execute(&moved, [&known])?;")
  );
}

// The purge decision passes a SessionTables CoreTx. Only the fixed ledger
// loop is exempt. A different target, executor or call site needs review.
function ledgerSessionDelete(site: Site, source: string, code: string, start: number): boolean {
  if (
    site.path !== "components/store/src/session_rows/purge.rs" ||
    site.fn !== "forget" ||
    site.sql !== "DELETE FROM {table} WHERE session_id=?"
  )
    return false;
  if (!code.includes("use super::{Tx, drop_item, item_ids};")) return false;
  const tables = code.lastIndexOf("const TABLES:", start);
  const body = code.lastIndexOf("fn ", start);
  if (tables < 0 || tables >= body) return false;
  const declaration = source.slice(tables, source.indexOf("];", tables) + 2).replace(/\s+/g, " ");
  return (
    source.slice(start).startsWith('"DELETE FROM {table} WHERE session_id=?"),') &&
    declaration ===
      'const TABLES: [&str; 5] = [ "core_session_prompts", "core_session_commands", "core_session_transfers", "core_session_leases", "core_session_notices", ];' &&
    code.slice(body, start).replace(/\s+/g, " ") ===
      "fn forget(tx: &Tx<'_>, session: &str) -> Result<()> { for item in item_ids(tx, session)? { drop_item(tx, session, &item)?; } for table in TABLES { tx.execute( &format!("
  );
}

// rustCode leaves the delimiters of raw and ordinary strings at their original
// offsets, with the contents and all comments blank. Test items are blank too.
export function mainAccess(path: string, source: string, code: string): Access[] {
  if (
    !/\b(?:insert|replace|alter|drop|create|update|delete|from|join|StoreWrite|connect|migrate)\b/i.test(
      source,
    )
  )
    return [];
  if (/(?:^|\/)(?:postgres|pg)(?:\.rs|\/)/.test(path)) return [];
  // These SQL statements use independently opened files or test-only fixtures.
  if (
    /^components\/store\/src\/(?:actor_ledger\/|(?:core_passkeys|plugin_storage)\.rs$|store\/(?:agents|session_widgets)\/sequence\.rs$)/.test(
      path,
    ) ||
    path === "components/machine/src/provider_usage_spool.rs"
  )
    return [];
  const result: Access[] = [];
  const strings = [...code.matchAll(/"[^"]*"/g)].filter((m) =>
    /\b(?:into|update|from|join|table|view|trigger)\b/i.test(
      source.slice(m.index, m.index + m[0].length),
    ),
  );
  const calls = [
    ...code.matchAll(
      /\b(?:StoreWrite\s*::\s*[A-Z]\w*|Store\s*::\s*connect(?:_read_only)?|\w*store\.migrate)\b/g,
    ),
  ];
  if (!strings.length && !calls.length) return [];
  const site = locator(path, source, code);
  const shared = new Map<string, Access[]>();
  for (const m of strings) {
    const literal = source.slice(m.index + 1, m.index + m[0].length - 1);
    const text = literal
      .replace(/\\\r?\n\s*/g, "")
      .replace(/\\"/g, '"')
      .replace(/\\[nrt]/g, " ");
    const here = site(m.index, text);
    if (ledgerSessionDelete(here, source, code, m.index)) continue;
    if (ledgerMoveUpdate(here, code, m.index, m.index + m[0].length)) continue;
    if (/\b(?:PostgresStorage|PgConnection)\b|_(?:pg|postgres)$/.test(here.fn)) continue;
    if (
      path.endsWith("/ledger_place.rs") &&
      ["generation", "says", "Store::import"].includes(here.fn) &&
      /(?:FROM|UPDATE) \{/.test(text)
    )
      continue;
    if (
      path.endsWith("/ledger_place/together_back.rs") &&
      here.fn === "read_of" &&
      text === "DELETE FROM {table}"
    )
      continue;
    if (path.endsWith("/agents/home/rows.rs") || path.endsWith("/agents/source/ledger.rs"))
      continue;
    const edges = inspect(here);
    result.push(...edges);
    if (edges.length && /^(?:[A-Z_][A-Z_0-9]*|\w+!)$/.test(here.fn)) {
      shared.set(here.fn, [...(shared.get(here.fn) ?? []), ...edges]);
    }
  }
  // Count another use of a local SQL constant or SQL macro too. Otherwise
  // copying the call while leaving its literal alone would evade the gate.
  if (shared.size)
    for (const m of code.matchAll(/\b[A-Z_][A-Z_0-9]*\b|\b\w+!(?!=)/g)) {
      const edges = shared.get(m[0]);
      if (!edges) continue;
      const caller = site(m.index, m[0]);
      if (
        caller.fn === m[0] ||
        caller.fn === "<module>" ||
        caller.fn.startsWith("PostgresStorage::")
      )
        continue;
      for (const edge of edges) result.push({ ...edge, ...caller, sql: `${m[0]} → ${edge.sql}` });
    }
  for (const m of calls) {
    const name = m[0].replace(/\s/g, "");
    const queued = name.startsWith("StoreWrite");
    result.push({
      ...site(m.index, name),
      ...lifecycle,
      operation: queued ? "StoreWrite" : "open",
      table: queued ? name.split("::")[1]! : "Main",
      write: !queued && !name.endsWith("read_only"),
    });
  }
  return result;
}

// Controller support tools with their own SQLite handles. No database paths
// from the host are inspected.
export function scriptAccess(path: string, source: string): Access[] {
  if (
    !/sqlite/i.test(source) ||
    path.startsWith("tools/do-memory-mock/") ||
    [
      "tools/codex-storage-hygiene.ts",
      "tools/check-legacy-inventory.ts",
      "tools/main-store.ts",
    ].includes(path)
  )
    return [];
  const python = path.endsWith(".py");
  const code = python ? source : tsCode(source);
  const site = locator(path, source, code, true);
  const result: Access[] = [];
  for (const m of code.matchAll(python ? /("""|'''|["'])([\s\S]*?)\1/g : /([`"'])([\s\S]*?)\1/g)) {
    const length = m[1]!.length;
    const text = source.slice(m.index + length, m.index + m[0].length - length);
    if (!/\b(?:select|insert|update|delete|replace|alter|drop|create)\b/i.test(text)) continue;
    const here = site(m.index, text);
    if (python)
      here.fn =
        source.slice(0, m.index).match(/(\w+)\s*=\s*$/)?.[1] ??
        [...source.slice(0, m.index).matchAll(/^def (\w+)/gm)].at(-1)?.[1] ??
        "<module>";
    result.push(...inspect(here));
  }
  return result;
}

export async function migrationAccess(): Promise<Access[]> {
  const dir = "migrations/sqlite";
  const paths = (await readdir(dir)).filter((p) => p.endsWith(".sql")).sort();
  const scripts = await Promise.all(paths.map((p) => readFile(`${dir}/${p}`, "utf8")));
  for (const table of sqliteTables(scripts))
    if (!owners.has(table))
      throw new Error(`Classify new Main table ${table} in tools/main-store.ts`);
  const result: Access[] = [];
  for (const [i, script] of scripts.entries()) {
    for (const match of script.matchAll(/[^;]+/g)) {
      const text = match[0].replace(/--[^\n]*/g, (s) => " ".repeat(s.length));
      if (!text.trim()) continue;
      const trigger = /CREATE\s+TRIGGER\s+(\w+)/i.exec(text)?.[1];
      const line = script.slice(0, match.index + text.search(/\S/)).split("\n").length;
      result.push(
        ...inspect({ path: `${dir}/${paths[i]}`, line, fn: trigger ?? "<migration>", sql: text }),
      );
    }
  }
  return result;
}

export function report(access: Access[]): string {
  const lines = access.map(({ domain, state, branch, table, operation, path, line, fn, sql }) =>
    [domain, state, branch, table, operation, `${path}:${line}`, fn, sql].join("\t"),
  );
  return [
    "domain\tstate\tbranch\ttable\toperation\tlocation\tfunction\tstatement",
    ...lines.sort(),
  ].join("\n");
}
