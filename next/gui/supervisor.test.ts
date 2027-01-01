import { expect, test } from "bun:test";
import { decodeSupervisorView, Refusal, type T_SupervisorView } from "../crates/service/contract.generated.ts";
import { view } from "./supervisor.ts";

const told = (more: object): T_SupervisorView => {
  const read = decodeSupervisorView({ global: true, enabled: true, eligible: true, children: [], blocked: [], ...more });
  if (read instanceof Refusal) throw new Error(read.field);
  return read;
};
const account = (scope: string, provider: string, more: object = {}) => ({ scope, provider, machine: "m", ready: true, ...more });
const choice = {
  projects: [{ name: "one", machine: "m" }, { name: "two", machine: "k" }],
  accounts: [account("a", "codex"), account("b", "codex"), account("b-k", "codex", { machine: "k", account: "b" }), account("g", "antigravity")],
};
const hold = { account: "a", provider: "codex", reason: "Codex weekly limit reached", reset: 9000 };

test("the states of the old switch", () => {
  const status = (more: object) => view(told(more), choice, 1000);
  expect(status({})).toEqual({ global_enabled: true, enabled: true, eligible: true, status: "watching", pack_available: true });
  expect(status({ enabled: false })).toMatchObject({ status: "off" });
  expect(status({ global: false })).toMatchObject({ status: "disabled_globally", enabled: true });
  expect(status({ hold })).toMatchObject({ status: "blocked" });
});

test("a limit names its end and only agents that are free", () => {
  const notice = (blocked: object[]) => view(told({ hold, blocked }), choice, 1000)["notice"];
  expect(notice([{ account: "a" }])).toMatchObject({
    caseKind: "session_quota_hold", accountId: "a", providerId: "codex", quotaGroup: null,
    reason: "Codex weekly limit reached", resetAtMs: 9000, delegatedChildren: [],
    usableAgents: [{ providerId: "antigravity", accountId: "g" }, { providerId: "codex", accountId: "b" }],
  });
  // The account is used up, whichever Machine told it.
  expect(notice([{ account: "a" }, { account: "b-k" }])).toMatchObject({ usableAgents: [{ accountId: "g" }] });
  // One of the two groups of this account is free.
  expect(notice([{ account: "a" }, { account: "b" }, { account: "g", group: "gemini" }])).toMatchObject({ usableAgents: [{ accountId: "g" }] });
  expect(notice([{ account: "a" }, { account: "b" }, { account: "g", group: "gemini" }, { account: "g", group: "claude_gpt" }]))
    .toMatchObject({ usableAgents: [] });
});

test("a message to another session that waits", () => {
  const child = { session: "n-c", title: "Child", prompt: "p", since: 1000, hold: { ...hold, reset: undefined, group: "gemini" } };
  const { reset: _none, ...open } = child.hold;
  expect(view(told({ children: [{ ...child, hold: open }] }), choice, 661_000)).toMatchObject({
    status: "blocked",
    notice: { caseKind: "delegated_quota_hold", resetAtMs: null, causeEpoch: "unknown", quotaGroup: "gemini",
      delegatedChildren: [{ childSessionId: "n-c", childTitle: "Child", waitingMs: 660_000, startedAtMs: 1000, taskId: null }] },
  });
});
