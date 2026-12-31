import { afterAll, expect, test } from "bun:test";
import { accountIdentity, accountProblem } from "./accountIdentity";
import { decodeKnownRows, type KnownRows, knownAccountKey, lastKnownRows, restoreKnownRows } from "./lastKnownRows";
import { bindProductSyncPrincipal, productSyncPrincipal } from "./productSyncIdentity";

const pika = { id: "bound-a", label: "Codex · Pika", short: "Pika", description: "Account: Codex · Pika", named: true, available: true };
const rows = (user: string): KnownRows => ({
  user, models: { "n-1": "luna" }, accounts: { [knownAccountKey("codex", "bound-a")]: pika }, providers: {},
});
afterAll(() => restoreKnownRows(undefined));

test("an account nobody has read is no problem, and a stored one keeps its label", () => {
  bindProductSyncPrincipal("me");
  const me = productSyncPrincipal()!;
  const unread = accountIdentity(undefined, "codex", "bound-a");
  expect([unread.pending, accountProblem(unread)]).toEqual([true, false]);
  restoreKnownRows(rows(me));
  expect(accountIdentity(undefined, "codex", "bound-a")).toEqual(pika);
  restoreKnownRows({ ...rows(me), accounts: { [knownAccountKey("codex", "bound-a")]: { ...pika, available: false } } });
  expect(accountProblem(accountIdentity(undefined, "codex", "bound-a"))).toBe(true);
});

test("the facts of another person are never read", () => {
  restoreKnownRows(rows("somebody-else"));
  expect(lastKnownRows()).toBeUndefined();
  expect(accountIdentity(undefined, "codex", "bound-a").short).toBe("Account …");
});

test("a damaged fact goes alone", () => {
  const stored = { ...rows("me"), models: { "n-1": "luna", "n-2": 3 }, accounts: { x: { id: "x" } }, providers: { codex: { name: "Codex", icon: {} } } };
  expect(decodeKnownRows(stored)).toEqual({ user: "me", models: { "n-1": "luna" }, accounts: {}, providers: {} });
  expect(decodeKnownRows({ models: {} })).toBeUndefined();
});
