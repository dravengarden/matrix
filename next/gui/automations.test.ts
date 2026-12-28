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
      expect(JSON.parse(String(init.body))).toEqual({ action: "show", id: row.id, run: "n-run" });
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
      commands.push(JSON.parse(String(init.body)));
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
