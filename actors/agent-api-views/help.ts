import type { T_Problem, T_Help } from "./contract.generated";
import { compare } from "./page";

const guidance: ReadonlyMap<string, string> = new Map(
  Object.entries({
    revision_conflict:
      "re-read the current revision and rebase the intended change or selection before retrying",
    agent_initiated_use_denied:
      "this Account is owner-started only; choose an Agent on an allowed Account, or ask the owner to allow agent-initiated use in Settings > Accounts",
    permission_denied:
      "the current session or caller is not authorized; use only operations available to this session",
    not_owner:
      "the target must belong to the current owner, or be this session for self-only operations",
    machine_scope_denied:
      "the target must be within the caller's permitted Machine/workspace scope; inspect session.info and allowed placements",
    superagent_scope_denied: "use the permitted SuperAgent operations; see help for superagent",
    automation_scope_denied:
      "operate only within the assigned automation/run and its allowed operations; see help for automations",
    session_has_moved:
      "this session has moved to the new session store, which cannot start calls, subagents, workflows or watches yet, or it is moving now; nothing was started; do the work in this session itself, or tell the owner",
    preferences_unavailable:
      "the owner's preference snapshot is unavailable; do not assume defaults; retry the read later or report the missing context",
    skill_not_found: "discover available IDs and URIs with matrix.skills.list() (help: skills)",
    capability_fenced_safety:
      "this capability is currently fenced; do not retry the effect; use matrix_receipt for any previously submitted operation",
    capability_disabled:
      'use the native tool if available, or discover the capabilities permitted in this session with matrix_status and matrix_read({help:"index"})',
    unsupported_capability:
      'use the native tool if available, or discover the capabilities permitted in this session with matrix_status and matrix_read({help:"index"})',
    unavailable:
      "the dependency or capacity is temporarily unavailable; check matrix_status and try later; use the original operation/receipt for a submitted write",
    capacity:
      "the dependency or capacity is temporarily unavailable; check matrix_status and try later; use the original operation/receipt for a submitted write",
    outcome_unknown:
      "query matrix_receipt with the original domain and operation; unknown does not prove failure; never retry under a new ID",
    session_not_found: "use matrix.sessions.list() to discover current visible session IDs",
    reply_too_large:
      "the 256 KiB reply limit was exceeded; request describe:true, a deeper path or a smaller limit/chars",
    budget_exceeded:
      "the program's 1 MiB aggregate broker budget was exceeded; split the read into smaller programs",
    timeout: "reduce the scope or use a larger timeout_ms (maximum 60000)",
    runtime_unavailable:
      "the contained read runtime is unavailable or failed; retry a smaller read later and report persistent failures to the operator",
    runtime_failed:
      "the contained read runtime is unavailable or failed; retry a smaller read later and report persistent failures to the operator",
    sandbox_failed:
      "the contained read runtime is unavailable or failed; retry a smaller read later and report persistent failures to the operator",
    runtime_protocol:
      'use the Matrix SDK methods from matrix_read({help:"read"}); report a persistent runtime protocol failure',
    protocol:
      'use the Matrix SDK methods from matrix_read({help:"read"}); report a persistent runtime protocol failure',
    result_too_large:
      "return a projection of the needed fields (at most 16 KiB), or paginate the read",
    call_limit:
      "a read program can make at most 16 SDK calls; split the work into separate matrix_read programs",
    code_context_changed:
      "the session execution context changed; re-read session.info and the code view before retrying",
    not_ready:
      "the call is still running or queued; use calls.inspect or calls.wait, then calls.result when terminal",
    notice_dispatching:
      "the completion notice is being delivered; read calls.inspect or retry calls.result for the same call",
    not_found:
      "the selection or overflow link is unavailable; repeat the read with a narrower projection or discover the current visible IDs",
    program_error:
      "the read program failed; inspect its SDK calls and return a JSON-serializable value",
    compile_error:
      "check JavaScript/TypeScript syntax and export an async default function for module format",
    result_not_json: "return a JSON-serializable projection; avoid cycles and non-JSON values",
  }),
);
const specific: ReadonlyMap<string, string> = new Map(
  Object.entries({
    invalid_help: '; see matrix_read({help:"index"})',
    unknown_operation:
      '; discover SDK methods with matrix_read({help:"index"}) or control names with matrix.control.list(domain)',
    read_only:
      "; read-only operations use matrix.control.read; effects must use matrix_execute, if authorized",
    swarm_worker_read_forbidden:
      "; swarm workers may read swarm.status, swarm.models, swarm.read, session.info and swarm/index help only",
    selection_too_large: "; pass {describe:true} first, then a deeper path or smaller limit/chars",
    page_required: "; pass an explicit limit and continue from the returned cursor",
  }),
);
function bounded(s: string, max: number): string {
  const chars = Array.from(s);
  return chars.length > max ? chars.slice(0, max).join("") + "…" : s;
}
function controlHint(echo: string): string {
  try {
    const parsed: unknown = JSON.parse(echo);
    if (
      parsed !== null &&
      typeof parsed === "object" &&
      "name" in parsed &&
      typeof parsed.name === "string" &&
      /^[A-Za-z0-9._-]{1,64}$/.test(parsed.name)
    )
      return 'inspect the contract with matrix.control.describe("' + parsed.name + '"); ';
  } catch {
    /* The host can supply a shortened argument echo. */
  }
  return "inspect the contract with matrix.control.describe(name); ";
}
function advice(code: string, op: string, echo: string, detail: string): string {
  if (detail === "") {
    if (code === "invalid_cursor")
      return "use the last returned cursor or a valid offset; restart without after/before/offset if the selection changed; ";
    if (code === "not_found")
      return ["calls.inspect", "calls.wait", "calls.result", "calls.observe"].includes(op)
        ? "managed calls are scoped to the session that started them; this call_id was not found in the current session (use matrix.calls.list() for calls started here; delegated/child sessions cannot read calls started by their parent); "
        : "discover the current visible IDs or JSON shape before retrying; ";
  }
  return code === "invalid_argument" && op === "control.read" ? controlHint(echo) : "";
}
export function problem(p: T_Problem): unknown {
  const { op, code } = p;
  const common = guidance.get(code);
  if (op === undefined)
    return {
      problem: {
        code,
        message:
          common ??
          'inspect matrix_status and matrix_read({help:"index"}) for available operations before retrying',
      },
    };
  const namespace = op.split(".")[0];
  const topic = p.topics?.find((x) => x === namespace) ?? "index";
  const help = 'see matrix_read({help:"' + topic + '"})';
  const detail = p.detail === undefined || p.detail === "" ? "" : ": " + bounded(p.detail, 1200);
  const echo = p.echo ?? "";
  let hint = specific.get(code);
  if (["invalid_argument", "not_found", "invalid_cursor"].includes(code)) {
    hint = "; received " + bounded(echo, 300) + "; " + advice(code, op, echo, detail) + help;
  } else if (code === "text_window_required") {
    hint =
      "; pass {chars:1000} (max 4000; calls.result up to 12000, auto-fitted to 16 KiB); a single text read also takes {offset} and continues from range.next";
  } else if (hint === undefined) {
    hint =
      common !== undefined && !["program_error", "compile_error", "result_not_json"].includes(code)
        ? "; " + common
        : detail !== ""
          ? ""
          : "; check the current state and " + help + " before retrying";
  }
  return { problem: { code, message: op + ": " + code + detail + hint } };
}

export function help(h: T_Help): unknown {
  const counts = new Map<string, { readonly reads: number; readonly actions: number }>();
  for (const kind of ["reads", "actions"] as const) {
    for (const op of h[kind]) {
      const topic = op.split(".")[0] ?? op;
      const current = counts.get(topic) ?? { reads: 0, actions: 0 };
      counts.set(topic, { ...current, [kind]: current[kind] + 1 });
    }
  }
  return {
    index: [...counts]
      .sort(([a], [b]) => compare(a, b))
      .map(([topic, value]) => ({ topic, ...value })),
  };
}
