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
