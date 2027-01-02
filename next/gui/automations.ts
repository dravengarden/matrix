import { isTruthy } from "./truth.ts";
import { placeOf } from "./names.ts";
import { agents, agentId } from "./placements.ts";
import { strictJson } from "../contract/strict-json.ts";
import {
  decodeAutomationCommand,
  decodeAutomationResult,
  record,
  Refusal,
  type T_AutomationResult,
  type T_AutomationInfo,
  type T_AutomationRun,
} from "../crates/service/contract.generated.ts";

type Call = (path: string, init: RequestInit) => Promise<Response>;
const fail = (message = "Automation unavailable") =>
  Response.json({ error: { message } }, { status: 409 });
const only = (o: Record<string, unknown>, fields: string) =>
  Object.keys(o).every((k) => fields.split(" ").includes(k));

function duration(value: unknown): number | undefined {
  const parts = typeof value === "string" && /^(\d+)(s|m|h|d)$/.exec(value);
  if (!isTruthy(parts) || (parts[1] == null || parts[1] === "")) return undefined;
  return (
    Number(parts[1]) *
    (parts[2] === "s" ? 1000 : parts[2] === "m" ? 60000 : parts[2] === "h" ? 3600000 : 86400000)
  );
}

// Do not silently discard context, preflight, access restrictions or other
// requirements which this service cannot enforce.
export function staged(
  id: string,
  body: Record<string, unknown>,
  expected: number,
  place: (account: string, machine: unknown) => string = (account) => account,
): Record<string, unknown> | undefined {
  const files = body["files"],
    agent = body["agent_id"];
  if (
    !record(files) ||
    typeof files["automation.jsonc"] !== "string" ||
    typeof agent !== "string" ||
    !agent.startsWith("service:codex:")
  )
    return undefined;
  const source = files["automation.jsonc"].replace(
    /"(?:[^"\\]|\\.)*"|\/\/[^\r\n]*|\/\*[\s\S]*?\*\//g,
    (s) => (s.startsWith("/") ? " " : s),
  );
  const config = strictJson(source, 1048576, 12);
  if (
    !record(config) ||
    config["schema"] !== "cowboy.automation/v1" ||
    config["slug"] !== id ||
    !only(config, "schema title slug agent trigger prompt target")
  )
    return undefined;
  const a = config["agent"],
    t = config["trigger"],
    target = config["target"],
    prompt = config["prompt"];
  if (
    !record(a) ||
    !only(a, "provider preset execution_profile") ||
    (a["preset"] !== undefined && typeof a["preset"] !== "string") ||
    a["provider"] !== "codex" ||
    a["execution_profile"] !== "read_only_offline" ||
    !record(t) ||
    !only(t, "kind every expr timezone misfire") ||
    !record(target) ||
    !only(target, "machine workspace") ||
    !record(prompt) ||
    !only(prompt, "file")
  )
    return undefined;
  const workspace = target["workspace"],
    name = prompt["file"],
    missed = t["misfire"];
  if (
    !record(workspace) ||
    !only(workspace, "mode project") ||
    workspace["mode"] !== "isolated_worktree" ||
    typeof name !== "string" ||
    name === "automation.jsonc" ||
    !Object.hasOwn(files, name) ||
    Object.keys(files).length !== 2
  )
    return undefined;
  const cron = t["kind"] === "cron";
  if (cron
    ? t["every"] !== undefined || typeof t["expr"] !== "string" || typeof t["timezone"] !== "string"
    : t["expr"] !== undefined || t["timezone"] !== undefined)
    return undefined;
  const every =
    cron || (t["kind"] === "manual" && t["every"] === undefined)
      ? 0
      : t["kind"] === "interval"
        ? duration(t["every"])
        : undefined;
  let window = 0;
  if (missed !== undefined) {
    if (!record(missed) || !only(missed, "policy window")) return undefined;
    if (missed["policy"] === "run_once_within") window = duration(missed["window"]) ?? -1;
    else if (missed["policy"] !== "skip" || missed["window"] !== undefined) return undefined;
  }
  if (every === undefined || window < 0)
    return undefined;
  return {
    action: "stage",
    id,
    expected,
    operation: body["operation_id"],
    plan: {
      account: place(agent.slice("service:codex:".length), target["machine"]),
      title: config["title"],
      project: workspace["project"],
      machine: target["machine"],
      text: files[name],
      every_ms: every,
      window_ms: window,
      ...(cron ? { cron: t["expr"], timezone: t["timezone"] } : {}),
      ...(a["preset"] === undefined ? {} : { preset: a["preset"] }),
    },
  };
}

// "circuit_open": the service paused it after repeated failures.
const stopped = (row: T_AutomationInfo) => row.state === "paused" || row.state === "circuit_open";

function definition(row: T_AutomationInfo) {
  const revision = String(row.revision);
  return {
    ...row,
    slug: row.id,
    pause_epoch: row.revision,
    next_due_at_ms: row.due ?? null,
    pending_revision_id: row.proposal !== undefined ? String(row.proposal) : row.state === "pending" ? revision : null,
    active_revision_id: row.state === "active" || stopped(row) ? revision : null,
    circuit_open_latched: row.state === "circuit_open",
  };
}

const NO_SESSION = "The account of this automation is owner-started only. No session was started.";

function receipt(id: string, run: T_AutomationRun) {
  return {
    id: run.session,
    session_id: run.session,
    automation_id: id,
    revision_id: String(run.revision),
    state: run.state,
    headline: run.title,
    created_at_ms: run.created,
    seen_at_ms: run.seen ?? null,
    error_code: run.error ?? null,
    error_detail: run.error === undefined ? null : NO_SESSION,
    url: "/?automation=" + id + "&run=" + run.session,
  };
}

function card(row: T_AutomationInfo) {
  const rev = String(row.revision);
  const pending = definition(row).pending_revision_id;
  return {
    ref: "automation:" + row.id,
    name: row.title,
    rev,
    view_rev: rev,
    state: row.state,
    facts: {
      slug: row.id,
      revision: row.revision,
      ...(pending != null && pending !== "" ? {
        approve: "/?automation=" + row.id + "&approval_intent=approve-" + pending,
        reject: "/?automation=" + row.id + "&approval_intent=reject-" + pending,
      } : {}),
      ...(stopped(row) ? { resume: "/?automation=" + row.id + "&approval_intent=resume_circuit-" + rev } : {}),
      ...(row.state !== "archived" ? { archive: "/?automation=" + row.id + "&approval_intent=archive-" + rev } : {}),
      ...(row.due === undefined ? {} : { due: new Date(row.due).toISOString() }),
    },
    facets: { definition: { rev }, history: { rev } },
  };
}

function revisions(current: T_AutomationInfo, result: T_AutomationResult) {
  const revision = {
    id: String(current.revision),
    definition_digest: result.digest,
    canonical_config_json: JSON.stringify(result.plan),
    prompt_text: result.plan?.text,
  };
  return {
    pending_revision: current.proposal !== undefined && result.proposed_plan !== undefined
      ? {
          id: String(current.proposal),
          definition_digest: result.proposed_digest,
          canonical_config_json: JSON.stringify(result.proposed_plan),
          prompt_text: result.proposed_plan.text,
        }
      : current.state === "pending" ? revision : null,
    active_revision:
      current.state === "active" || stopped(current) ? revision : null,
  };
}

/** What each open card shows, by the operation that it would confirm. */
const shown = new Map<string, string | undefined>();

function intent(data: T_AutomationResult, row: T_AutomationInfo, key: string) {
  const action = key.split("-")[0];
  const decision = action === "approve" || action === "reject";
  const replacement = decision && row.proposal !== undefined;
  const plan = replacement ? data.proposed_plan : data.plan;
  const digest = replacement ? data.proposed_digest : data.digest;
  const revision = replacement ? row.proposal : row.revision;
  const described = replacement || row.proposal === undefined;
  const often = described ? data.runs_a_day : undefined;
  const model = described ? data.runs_with : undefined;
  const why = replacement ? undefined : data.paused_why;
  if (
    plan === undefined || revision === undefined ||
    !((decision && (replacement || row.state === "pending")) ||
      (stopped(row) && action === "resume_circuit") ||
      (row.state !== "archived" && action === "archive")) ||
    key !== action + "-" + String(revision)
  )
    return fail();
  const operation = crypto.randomUUID();
  shown.set(operation, digest);
  return Response.json({
    automation: definition(row),
    intent: {
      action,
      automation_id: row.id,
      revision_id: String(revision),
      operation_id: operation,
      expected_definition_digest: digest,
      expected_pause_epoch: revision,
    },
    revision: {
      id: String(revision),
      revision_seq: revision,
      approval_status: replacement ? "pending" : row.state,
      execution_profile: "Read-only",
      execution_machine_id: plan.machine,
      provider_id: "codex",
      workspace_canonical_path: plan.project,
      definition_digest: digest,
      prompt_text: plan.text,
      context_files_json: JSON.stringify({
        ...(why === undefined ? {} : { "Why it is paused": why + " It starts again only after a new approval." }),
        ...(model === undefined ? {} : { Model: model }),
        ...(often === undefined ? {} : {
          "How often": "On a day it runs, it starts by itself at most " +
            (often === 1 ? "once." : String(often) + " times."),
        }),
        "Proposed plan": JSON.stringify(plan, null, 2),
      }),
    },
    active_revision: null,
    step_up_fresh: data.fresh,
    colocated_trusted_unattended: false,
    colocated_trusted_unattended_enabled: false,
  });
}

export async function automationRequest(
  req: Request,
  path: string,
  raw: unknown,
  call: Call,
): Promise<Response | undefined> {
  if (!record(raw) || raw["settings_automations"] !== true) return undefined;
  async function send(input: unknown) {
    const q = decodeAutomationCommand(input);
    if (q instanceof Refusal) throw new Error("Invalid request");
    const response = await call("/v1/automations", {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify(q),
      signal: req.signal,
    });
    if (response.status === 428 || response.status === 422) throw response;
    if (!response.ok) throw new Error("Refused");
    const data = decodeAutomationResult(await response.json());
    if (data instanceof Refusal) throw new Error("Invalid response");
    return data;
  }
  try {
    const body: unknown =
      req.method === "POST" && req.body !== null ? strictJson(await req.text(), 1200000, 16) : {};
    if (!record(body)) return fail();
    if (path === "/api/cards/query" && req.method === "POST") {
      const { from } = body;
      if (from === "automation") {
        const start = Number(body["cursor"] ?? 0);
        const rows = (await send({ action: "list" })).rows;
        return Response.json({
          items: rows.slice(start, start + 8).map(card),
          ...(start + 8 < rows.length ? { next: String(start + 8) } : {}),
        });
      }
      const ref = body["ref"];
      if (typeof ref !== "string" || !ref.startsWith("automation:")) return undefined;
      const value = await send({
        action: "show",
        id: ref.slice(11),
        ...(isTruthy(body["cursor"]) ? { before: Number(body["cursor"]) } : {}),
      });
      const row = value.rows[0];
      if (row == null) return fail();
      const info = card(row);
      if (!isTruthy(body["facet"])) return Response.json(info);
      const history = body["facet"] === "history";
      const data = history
        ? value.runs.map((r) => ({ ...r, url: "/?automation=" + row.id + "&run=" + r.session }))
        : value.plan;
      return Response.json({
        rev: info.rev,
        view_rev: info.rev,
        data,
        ...(history && value.runs.length === 32
          ? { next: String(value.runs.at(-1)?.position) }
          : {}),
      });
    }
    if (req.method === "GET" && path === "/api/automations") {
      const { rows } = await send({ action: "list" });
      return Response.json({
        enabled: true,
        automations: rows.map(definition),
        colocated_trusted_unattended_enabled: false,
      });
    }
    const detail = /^\/api\/automations\/([\w-]+)(?:\/(runs|pause|run-now))?$/.exec(path);
    if ((detail?.[1] != null && detail?.[1] !== "") && detail[1] !== "triage" && detail[1] !== "push-preferences") {
      const id = detail[1],
        what = detail[2];
      if (req.method === "GET" && ((what == null || what === "") || what === "runs")) {
        const result = await send({ action: "show", id });
        const current = result.rows[0];
        if (current == null) return fail();
        const runs = result.runs.map((run) => receipt(id, run));
        if (what === "runs") return Response.json({ automation_id: id, runs });
        return Response.json({
          automation: definition(current),
          recent_runs: runs,
          step_up_fresh: result.fresh,
          ...revisions(current, result),
        });
      }
      if (
        req.method === "POST" &&
        (what != null && what !== "") &&
        ["pause", "run-now"].includes(what) &&
        only(body, "operation_id")
      ) {
        const current = (await send({ action: "show", id })).rows[0];
        if (current == null) return fail();
        const result = await send({
          id,
          action: what === "run-now" ? "run" : what,
          operation: body["operation_id"],
          expected: current.revision,
        });
        if (what === "run-now") {
          const run = result.runs[0];
          return run != null
            ? Response.json({ run_id: run.session, state: run.state, run: receipt(id, run) })
            : fail();
        }
        const row = result.rows[0];
        return row != null
          ? Response.json({
              automation_id: id,
              state: row.state,
              pause_epoch: row.revision,
              automation: definition(row),
            })
          : fail();
      }
      return fail();
    }
    return await automationAction(req,path,raw,body,send);
  } catch (reason) {
    if (reason instanceof Response && reason.status === 428)
      return Response.json({ error: { message: "Sign in again to confirm this change." } }, { status: 428 });
    if (reason instanceof Response && reason.status === 422)
      return fail("This plan is not possible. Its times need a valid expression and time zone and at least five minutes between two runs. Its preset must be one that agents may use.");
    return fail("Automation unavailable. Check the revision and recent sign-in before continuing.");
  }
}

async function automationAction(
  req:Request,path:string,raw:Record<string,unknown>,body:Record<string,unknown>,
  send:(input:unknown)=>Promise<T_AutomationResult>,
):Promise<Response|undefined>{
  const found =
    /^\/api\/automations\/([\w-]+)\/(stage|challenges|approve|reject|resume|archive|intents|runs)(?:\/([\w-]+)(?:\/(seen|continue))?)?$/.exec(
      path,
    );
  if (found == null) return undefined;
  const [, id, method, key, extra] = found;
  if ((id == null || id === "")) return fail();
  if (req.method === "POST" && (key == null || key === "")) {
    if (method === "stage") {
      const current = (await send({ action: "list" })).rows.find((r) => r.id === id);
      const selected = agents(raw).find(a => a["id"] === body["agent_id"] &&
        a["runtime"] === "codex" && a["backend"] === "codex.openai" &&
        a["usable"] === true && !isTruthy(a["archived"]));
      const scope = selected?.["account_label"];
      if (typeof scope !== "string") return fail("Choose an available Codex subscription agent.");
      const plan = staged(id, {...body, agent_id: agentId("codex", scope)}, current?.revision ?? 0,
        (account, machine) => placeOf(raw, account, machine));
      if (plan == null)
        return fail(
          "Choose a manual, fixed interval or cron read-only automation with one prompt and an isolated project.",
        );
      const result = await send(plan);
      return Response.json({
        automation_id: id,
        slug: id,
        revision_id: String(result.rows[0]?.revision),
        approval_status: result.rows[0]?.state,
        definition_digest: result.digest,
        revision_seq: result.rows[0]?.revision,
        approval_url:
          "/?automation=" + id + "&approval_intent=approve-" + String(result.rows[0]?.revision),
      });
    }
    const expected = Number(body["revision_id"]),
      operation = body["operation_id"];
    if (method === "challenges") {
      const action = body["action"];
      if (action !== "approve" && action !== "reject" && action !== "resume_circuit" && action !== "archive") return fail();
      const decision = action === "approve" || action === "reject";
      const result = await send({
        action: action === "approve" ? "challenge" : action === "reject" ? "challenge_reject" : action === "resume_circuit" ? "challenge_resume" : "challenge_archive",
        id,
        expected,
        operation,
      });
      if ((result.token == null || result.token === "")) return fail();
      const digest = decision ? result.proposed_digest ?? result.digest : result.digest;
      const seen = shown.get(String(operation));
      if (seen !== undefined && seen !== digest)
        return fail("This plan would do something else now than shown here. Open it again and read it.");
      return Response.json({
        automation_id: id,
        action,
        revision_id: String(expected),
        operation_id: operation,
        expected_pause_epoch: expected,
        expected_definition_digest: digest,
        challenge_id: operation,
        token: result.token,
      });
    }
    if (
      (method === "approve" || method === "reject" || method === "resume" || method === "archive") &&
      body["expected_pause_epoch"] === expected &&
      body["challenge_id"] === operation
    ) {
      return Response.json(
        await send({ action: method, id, expected, operation, token: body["token"] }),
      );
    }
  }
  if ((key == null || key === "")) return fail();
  if (method === "intents" && (extra == null || extra === "") && req.method === "GET") {
    const result = await send({ action: "show", id });
    const row = result.rows[0];
    return row != null ? intent(result, row, key) : fail();
  }
  if (method !== "runs" || req.method !== ((extra != null && extra !== "") ? "POST" : "GET")) return fail();
  const result = await send(
    extra === "seen"
      ? { action: "seen", id, run: key, operation: crypto.randomUUID() }
      : { action: "show", id, run: key },
  );
  const run = result.runs[0];
  if (run == null || run.session !== key) return fail();
  if (extra === "continue" && run.error !== undefined) return fail(NO_SESSION);
  if (extra === "continue")
    return ["completed", "ended", "failed", "running"].includes(run.state)
      ? Response.json({ session_id: key, url: "/?session=" + key })
      : fail();
  return Response.json({
    automation: { id, slug: id, title: run.title },
    run: receipt(id, run),
    revision: null,
    colocated_trusted_unattended: false,
  });
}
