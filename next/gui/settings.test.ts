import { readObject } from "./fixture/inspect.ts";
import { expect, test } from "bun:test";
import { settingsOffers } from "./settings.ts";
import { decodeSettingsSnapshot, Refusal } from "../crates/service/account/contract.generated.ts";

test("settings require explicit offers and usage only carries counters", () => {
  expect(settingsOffers({ settings_usage: 1 })).toEqual({});
  expect(settingsOffers({ settings_usage: true })).toEqual({ settings_usage: true });
  const turn = { total: 25, input: 20, output: 5, read_ms: 12 };
  const data = { usage: [{ label: "demo", turn }] };
  expect(decodeSettingsSnapshot(data)).not.toBeInstanceOf(Refusal);
  expect(decodeSettingsSnapshot({ usage: [{ label: "demo", turn: { ...turn, raw: "private" } }] })).toBeInstanceOf(Refusal);
});

import { accountActionForPerson } from "./settings.ts";

test("only offered account actions reach the line", async () => {
  const account = { label: "demo", primary: false, provider: "codex", generation: 3, signed_in: true,
    pending: false, uncertain: false, can_login: false, can_logout: true, holds: [] };
  for (const command of [{tag:"logout", operation:"test", generation: 1}, {tag:"begin_login",operation:"test"}, {tag:"brake_seen"}, {tag:"release",id:"1",reason:"unknown_refusal"}]) {
    await expect(accountActionForPerson(account, command)).rejects.toThrow("Unavailable");
  }
});

test("a person releases exactly the hold that the page showed", async () => {
  const hold = { id: "7", reason: "unknown_refusal", releasable: true };
  const row = { label: "demo", primary: false, provider: "antigravity", generation: 3, signed_in: true,
    pending: false, uncertain: false, can_login: false, can_logout: false, holds: ["Provider refusal"], release: [hold] };
  const old = globalThis.fetch;
  const sent: unknown[] = [];
  globalThis.fetch = Object.assign(async (url: Parameters<typeof fetch>[0], init?: RequestInit) => {
    sent.push([url, readObject(init?.body)]);
    return Response.json({ owner: "new", login_confirmed: true, brake_unseen: false, holds: [] });
  }, {preconnect:globalThis.fetch.preconnect.bind(globalThis.fetch)});
  try {
    await accountActionForPerson(row, { tag: "release", id: "7", reason: "unknown_refusal" });
    await expect(accountActionForPerson(row, { tag: "release", id: "8", reason: "unknown_refusal" })).rejects.toThrow("Unavailable");
    await expect(accountActionForPerson(row, { tag: "release", id: "7", reason: "suspended" })).rejects.toThrow("Unavailable");
  } finally {
    globalThis.fetch = old;
  }
  expect(sent).toEqual([["/v1/account/demo", { tag: "release", id: "7", reason: "unknown_refusal" }]]);
});
