import { readObject } from "./fixture/inspect.ts";
import { expect, test } from "bun:test";
import { skillRequest } from "./skills.ts";
test("skills are opt-in and never consume a different preference scope", async () => {
  const path = "/api/preferences";
  const send = () => {
    throw new Error("unexpected request");
  };
  const ask = (scope: string) =>
    new Request("https://example.test" + path, { method: "PUT", body: JSON.stringify({ scope }) });
  expect(await skillRequest(ask("skills"), path, {}, send)).toBeUndefined();
  const on = { settings_integration: true };
  const req = ask("doc_translation");
  expect(await skillRequest(req, path, on, send)).toBeUndefined();
  expect(req.bodyUsed).toBe(false);
  expect((await skillRequest(ask("skills"), path, on, send))?.status).toBe(422);
});

test("a delegation edit carries the owner's Codex budget and launch defaults", async () => {
  const codex = {
    goal_token_budget: 100000,
    memory_recall: false,
    web_search: "cached",
    fast_mode: true,
    service_tier: "fast",
  };
  const delegation = {
    codex,
    executors: { simple: [], standard: [], complex: [] },
    explicit_only: [],
    keep_in_planner: [],
    quota_min_remaining_percent: 1,
    default_max_parallel: 2,
    availability_fallback: "planner",
    post_delivery_review: "off",
  };
  const body = { dataset: "owner", operation: "edit", expected_revision: 0, changes: { delegation } };
  const req = new Request("https://example.test/api/preferences", {
    method: "PUT",
    body: JSON.stringify({ scope: "skills", ...body }),
  });
  const response = await skillRequest(
    req,
    "/api/preferences",
    { settings_integration: true },
    async (path, init) => {
      expect(path).toBe("/v1/settings/skills");
      expect(readObject(init.body)).toEqual(body);
      return Response.json({ ok: true });
    },
  );
  expect(response?.ok).toBe(true);
});
