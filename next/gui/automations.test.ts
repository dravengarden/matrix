import { fieldAt, readObject, textBody, objectValue } from "./fixture/inspect.ts";
import { expect, test } from "bun:test";
import { automationRequest, staged } from "./automations.ts";
import { settingsOffers } from "./settings.ts";

const row = { id: "morning", title: "Morning", state: "pending", revision: 1 };
const plan = {
  title: "Morning",
  account: "one",
  machine: "local",
  project: "demo",
  every_ms: 3600000,
  window_ms: 7200000,
  text: "check",
};
const offered = { settings_automations: true };
const fixture = { rows: [row], runs: [], fresh: false, plan };
const path = "/api/automations/morning/";
const get = (name: string) => new Request("https://example.invalid" + path + name);

test("only the named offer opens automation addresses and a pending revision must match", async () => {
  expect(settingsOffers({})).toEqual({});
  expect(settingsOffers(offered)).toEqual(offered);
  const read = async () => Response.json(fixture);
  const url = path + "intents/approve-1";
  expect(await automationRequest(get(""), url, {}, read)).toBeUndefined();
  expect((await automationRequest(get(""), url, offered, read))?.ok).toBe(true);
  expect((await automationRequest(get(""), path + "intents/approve-2", offered, read))?.ok).toBe(
    false,
  );
});

test("one selected Codex account, fixed-rate skip or bounded catch-up and no ignored files", () => {
  const config = {
    schema: "cowboy.automation/v1",
    slug: "morning",
    title: "Morning",
    trigger: {
      kind: "interval",
      every: "1h",
      misfire: { policy: "run_once_within", window: "2h" },
    },
    agent: { provider: "codex", execution_profile: "read_only_offline" },
    target: { machine: "local", workspace: { mode: "isolated_worktree", project: "demo" } },
    prompt: { file: "prompt" },
  };
  const files = { "automation.jsonc": "// test\n" + JSON.stringify(config), prompt: "check" };
  const body = { agent_id: "service:codex:one", operation_id: "save", files };
  expect(staged(row.id, body, 0)?.["plan"]).toEqual(plan);
  expect(staged(row.id, { ...body, agent_id: "service:claude:one" }, 0)).toBeUndefined();
  expect(staged(row.id, { ...body, files: { ...files, additional: "text" } }, 0)).toBeUndefined();
  expect(staged("other", body, 0)).toBeUndefined();
  const timed = (trigger: object) => staged(row.id, { ...body, files: {
    ...files, "automation.jsonc": JSON.stringify({ ...config, trigger }),
  } }, 0)?.["plan"];
  const cron = { kind: "cron", expr: "0 9 * * 1", timezone: "Asia/Shanghai" };
  expect(timed(cron)).toEqual({ ...plan, every_ms: 0, window_ms: 0, cron: cron.expr, timezone: cron.timezone });
  const own = { ...config, agent: { ...config.agent, preset: "luna-6-low" } };
  const files2 = { ...files, "automation.jsonc": JSON.stringify(own) };
  expect(staged(row.id, { ...body, files: files2 }, 0)?.["plan"]).toEqual({ ...plan, preset: "luna-6-low" });
  expect(timed({ kind: "cron", expr: cron.expr })).toBeUndefined();
  expect(timed({ ...cron, every: "1h" })).toBeUndefined();
  expect(timed({ kind: "manual", expr: cron.expr })).toBeUndefined();
});

test("run identity is checked before Continue and never creates a second session", async () => {
  const run = {
    session: "n-run",
    revision: 1,
    state: "completed",
    created: 1,
    position: 1,
    title: "Morning",
  };
  const req = new Request(get("runs/n-run/continue"), { method: "POST" });
  const result = await automationRequest(
    req,
    path + "runs/n-run/continue",
    offered,
    async (target, init) => {
      expect(target).toBe("/v1/automations");
      expect(readObject(init.body)).toEqual({ action: "show", id: row.id, run: "n-run" });
      return Response.json({ ...fixture, runs: [run] });
    },
  );
  expect(await result?.json()).toEqual({ session_id: "n-run", url: "/?session=n-run" });
});

test("legacy pause and run-now use the revision and the original operation", async () => {
  for (const method of ["pause", "run-now"]) {
    const url = path + method;
    const req = new Request(get(method), {
      method: "POST",
      body: JSON.stringify({ operation_id: "one" }),
    });
    const commands: unknown[] = [];
    const response = await automationRequest(req, url, offered, async (_, init) => {
      commands.push(readObject(init.body));
      return Response.json({
        ...fixture,
        runs: [
          {
            session: "n-run",
            title: "Morning",
            state: "queued",
            revision: 1,
            position: 3,
            created: 1,
          },
        ],
      });
    });
    expect(response?.ok).toBe(true);
    expect(commands).toEqual([
      { action: "show", id: "morning" },
      {
        id: "morning",
        operation: "one",
        expected: 1,
        action: method === "pause" ? "pause" : "run",
      },
    ]);
  }
});

test("saved and built-in agent IDs resolve through the offered subscription account", async () => {
  const profile = {id:"agt_1234567890", revision:2, name:"Reports", runtime:"codex", backend:"codex", account_id:"one", archived:false, allow_session_override:true};
  const raw = {...offered, session_login:true, settings_agents:true, projects:[{name:"demo", machine:"local"}],
    accounts:[{scope:"one",provider:"codex",machine:"local"},{scope:"api",provider:"matrix-pi-openai",machine:"local",ready:true}]};
  const files = {"automation.jsonc": JSON.stringify({
    schema:"cowboy.automation/v1",slug:"morning",title:"Morning",trigger:{kind:"manual"},
    target:{machine:"local", workspace:{mode:"isolated_worktree",project:"demo"}},
    agent:{provider:"codex",execution_profile:"read_only_offline"},prompt:{file:"task"}}), task:"report"};
  for (const [id, visible, ok] of [
    [profile.id, {...raw,agent_profiles:[profile]}, true],
    [profile.id, {...raw,agent_profiles:[{...profile,archived:true}]}, false],
    ["service:codex:one",raw,true], ["service:codex:api",raw,false], ["service:matrix-pi-openai:api",raw,false],
  ] as const) {
    const sent: string[] = [];
    const req = new Request(get("stage"), {method:"POST",body:JSON.stringify({files,agent_id:id,operation_id:"create"})});
    const response = await automationRequest(req,path+"stage",visible,async (_,init) => {
      const q = readObject(init.body);
      if(q["action"] === "stage") sent.push(textBody(objectValue(q["plan"])["account"]));
      return Response.json({rows:q["action"]==="stage"?[row]:[],runs:[],fresh:true});
    });
    expect(response?.ok).toBe(ok);
    expect(sent).toEqual(ok ? ["one"] : []);
  }
});

test("a definition stopped after repeated failures says so and offers the old way to resume", async () => {
  const stopped = { ...row, state: "circuit_open", revision: 3 };
  const read = async () => Response.json({ ...fixture, rows: [stopped], digest: "d" });
  const query = new Request("https://example.invalid/api/cards/query", {
    method: "POST",
    body: JSON.stringify({ from: "automation" }),
  });
  const cards: unknown = await (await automationRequest(query, "/api/cards/query", offered, read))?.json();
  expect(fieldAt(cards, "items", 0, "state")).toBe("circuit_open");
  expect(fieldAt(cards, "items", 0, "facts", "resume")).toBe(
    "/?automation=morning&approval_intent=resume_circuit-3",
  );
  const list: unknown = await (
    await automationRequest(
      new Request("https://example.invalid/api/automations"),
      "/api/automations",
      offered,
      read,
    )
  )?.json();
  expect(fieldAt(list, "automations", 0)).toMatchObject({
    state: "circuit_open",
    circuit_open_latched: true,
    active_revision_id: "3",
  });
  const resume = path + "intents/resume_circuit-3";
  expect((await automationRequest(get(""), resume, offered, read))?.ok).toBe(true);
});

test("a pending replacement has its own approval and keeps the active plan visible", async () => {
  const active = { ...row, state: "active", revision: 2, proposal: 3 };
  const read = async () => Response.json({
    ...fixture, rows: [active], proposed_plan: { ...plan, text: "new" }, runs_a_day: 288,
    runs_with: "gpt-6-luna, low effort",
  });
  const detail = await automationRequest(get(""), path.slice(0, -1), offered, read);
  expect(await detail?.json()).toMatchObject({
    active_revision: { id: "2", prompt_text: "check" },
    pending_revision: { id: "3", prompt_text: "new" },
  });
  for (const action of ["approve", "reject"]) {
    const url = path + "intents/" + action + "-";
    expect((await automationRequest(get(""), url + "2", offered, read))?.ok).toBe(false);
    const intent = await automationRequest(get(""), url + "3", offered, read);
    const shown: unknown = await intent?.json();
    expect(shown).toMatchObject({ revision: { id: "3", prompt_text: "new" } });
    expect(JSON.stringify(shown)).toContain("at most 288 times");
    expect(JSON.stringify(shown)).toContain("gpt-6-luna, low effort");
  }
});

test("a card that stayed open over an update cannot approve what it did not show", async () => {
  let digest = "a".repeat(64);
  const read = async () => Response.json({ ...fixture, digest, token: "once" });
  const shown = await automationRequest(get(""), path + "intents/approve-1", offered, read);
  const operation = fieldAt(await shown?.json(), "intent", "operation_id");
  const confirm = async () => automationRequest(new Request(get("challenges"), {
    method: "POST",
    body: JSON.stringify({ action: "approve", revision_id: "1", operation_id: operation }),
  }), path + "challenges", offered, read);
  expect((await confirm())?.ok).toBe(true);
  digest = "b".repeat(64);
  expect((await confirm())?.ok).toBe(false);
});

test("a run that was refused before it had a session says why and has nothing to continue", async () => {
  const run = { session: "n-run", title: "Morning", revision: 1, created: 1, position: 1, state: "failed" };
  const ask = async (error: object, name: string, method: string) => automationRequest(
    new Request("https://example.invalid" + path + name, { method }), path + name, offered,
    async () => Response.json({ ...fixture, runs: [{ ...run, ...error }] }));
  const refused = { error: "agent_initiated_use_denied" };
  const shown = await ask(refused, "runs/n-run", "GET");
  expect(await shown?.json()).toMatchObject({ run: { state: "failed", error_code: refused.error,
    error_detail: "The account of this automation is owner-started only. No session was started." } });
  expect((await ask(refused, "runs/n-run/continue", "POST"))?.status).toBe(409);
  expect((await ask({}, "runs/n-run/continue", "POST"))?.ok).toBe(true);
});
