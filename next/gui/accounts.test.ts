import { expect, test } from "bun:test";
import { accounts, challenge, operate, pending, progress, reason, signsIn } from "./accounts.ts";
import {
  decodeAccountHold,
  decodeLoginView,
  Refusal,
} from "../crates/service/account/contract.generated.ts";

const GOOGLE = "https://accounts.google.com/o/oauth2/v2/auth?client_id=fixture&state=one";
const CODE = "4/SAMPLE-CODE";
const view = { owner: "new", login_confirmed: false, brake_unseen: false, holds: [] };
const sent = {
  request_id: "req",
  generation: 1,
  state: "sent",
  verification_url: GOOGLE,
  input_required: true,
  expires_at_ms: 5000,
};
function login(raw: unknown) {
  const value = decodeLoginView(raw);
  if (value instanceof Refusal) throw new Error("fixture");
  return value;
}
function hold(name: string) {
  const value = decodeAccountHold({ id: "1", reason: name, releasable: true });
  if (value instanceof Refusal) throw new Error("fixture");
  return value;
}

test("a hold of one model group says so", () => {
  const known = hold("rate_limited");
  expect(reason(known)).not.toContain("only");
  const scoped = decodeAccountHold({ ...known, group: "gemini" });
  if (scoped instanceof Refusal) throw new Error("fixture");
  expect(reason(scoped)).toContain("closes only the Gemini models.");
});

test("only accounts that a person can look after are listed", () => {
  const list: ReturnType<typeof accounts> = [
    { scope: "main", provider: "codex", machine: "one" },
    { scope: "second", provider: "antigravity", machine: "one" },
    { scope: "third", provider: "claude-code", machine: "one" },
  ];
  expect(accounts({ accounts: list })).toEqual(list);
  for (const raw of [null, {}, { accounts: {} }]) expect(accounts(raw)).toEqual([]);
  for (const scope of ["../me", "a/b", "", 1])
    expect(accounts({ accounts: [{ ...list[1], scope }] })).toEqual([]);
  expect(accounts({ accounts: [{ ...list[1], provider: "other" }] })).toEqual([]);
});

test("a Google address is shown only while its code is awaited", () => {
  const now = 1000;
  expect(challenge("antigravity", login(sent), now)).toEqual({ url: GOOGLE, until: 5000 });
  expect(challenge("antigravity", login(sent), 5000)).toBeUndefined();
  expect(challenge("codex", login(sent), now)).toBeUndefined();
  expect(challenge("antigravity", undefined, now)).toBeUndefined();
  for (const state of ["sending", "completed", "failed", "cancelled"])
    expect(challenge("antigravity", login({ ...sent, state }), now)).toBeUndefined();
  for (const verification_url of [
    "javascript:void(0)",
    "http://accounts.google.com/o/oauth2/v2/auth?x=1",
    "https://accounts.google.com.example.invalid/o/oauth2/v2/auth?x=1",
    "https://accounts.google.com@example.invalid/o/oauth2/v2/auth?x=1",
    "https://example.invalid/?https://accounts.google.com/o/oauth2/v2/auth?x=1",
    "https://accounts.google.com/other?x=1",
    GOOGLE + "#part",
    GOOGLE + "\\part",
    GOOGLE + " part",
  ])
    expect(challenge("antigravity", login({ ...sent, verification_url }), now)).toBeUndefined();
  expect(challenge("antigravity", login({ ...sent, input_required: false }), now)).toBeUndefined();
});

test("a device code belongs to Codex alone", () => {
  const { input_required: _, ...rest } = sent;
  const device = {
    ...rest,
    verification_url: "https://auth.openai.com/codex/device",
    user_code: "SAMPLE",
  };
  expect(challenge("codex", login(device), 0)?.code).toBe("SAMPLE");
  expect(challenge("antigravity", login(device), 0)).toBeUndefined();
});

test("only a fresh Claude account can sign in", () => {
  expect(signsIn("claude-code", true)).toBe(true);
  expect((["codex", "antigravity", "claude-code"] as const).map((p) => signsIn(p))).toEqual([
    true,
    true,
    false,
  ]);
  const { input_required: _, ...rest } = sent;
  for (const other of [sent, { ...rest, user_code: "SAMPLE" }])
    for (const verification_url of [
      GOOGLE,
      "https://auth.openai.com/codex/device",
      "https://claude.ai/oauth/authorize?x=1",
      "https://claude.com/cai/oauth/authorize?x=1",
    ])
      expect(challenge("claude-code", login({ ...other, verification_url }), 0)).toBeUndefined();
  expect(reason(hold("account_on_hold"))).toContain("everywhere else");
  for (const name of ["login_rejected", "authentication_failed"])
    expect(reason(hold(name))).toContain("Nothing signs in again");
});

test("Claude signs in at the official pages of its program alone", () => {
  const at = (verification_url: string) =>
    challenge("claude-code", login({ ...sent, verification_url }), 0, true);
  for (const page of ["https://claude.ai/oauth/authorize", "https://claude.com/cai/oauth/authorize"]) {
    expect(at(page + "?x=1")?.url).toBe(page + "?x=1");
    for (const wrong of ["", "?", "/more?x=1", ".example.invalid?x=1", "?x=1#part"])
      expect(at(page + wrong)).toBeUndefined();
  }
  for (const other of [GOOGLE, "https://claude.com/oauth/authorize?x=1", "https://platform.claude.com/oauth/authorize?x=1"])
    expect(at(other)).toBeUndefined();
});

test("each command leaves once and a lost answer is never repeated", async () => {
  for (const command of [
    { tag: "begin_login", operation: "op" },
    { tag: "submit_login_code", request_id: "req", code: CODE },
    { tag: "cancel_login", request_id: "req" },
    { tag: "release", id: "1", reason: "suspended" },
  ]) {
    const seen: [string, RequestInit][] = [];
    const lost = await operate(
      async (path, init) => {
        seen.push([path, init]);
        throw new Error(CODE + GOOGLE);
      },
      "second",
      command,
    );
    expect(lost).toEqual({ tag: "unknown" });
    expect(seen).toHaveLength(1);
    const [path, init] = seen[0] ?? ["", {}];
    // The code is in the body only, never in an address that a log keeps.
    expect(path).toBe("/v1/account/second");
    expect(init).toMatchObject({ method: "POST", redirect: "error", cache: "no-store" });
    expect(init.body).toBe(JSON.stringify(command));
  }
});

test("only a complete answer is believed", async () => {
  const at = (status: number, body: unknown) =>
    operate(async () => Response.json(body, { status }), "second", { tag: "login_status" });
  expect(await at(200, view)).toMatchObject({ tag: "view", view });
  expect(await at(200, { ...view, extra: 1 })).toEqual({ tag: "unknown" });
  expect(await at(200, "text")).toEqual({ tag: "unknown" });
  expect(await at(401, view)).toEqual({ tag: "signed_out" });
  expect(await at(409, {})).toEqual({ tag: "refused" });
  for (const status of [403, 404, 500, 503])
    expect(await at(status, view)).toEqual({ tag: "unknown" });
  expect(await operate(async () => Response.json(view), "second", { tag: "login" })).toEqual({
    tag: "refused",
  });
});

test("the state of a sign-in and of a hold reads as a sentence", () => {
  expect(pending(login(sent))).toBe(true);
  expect(pending(login({ ...sent, state: "failed" }))).toBe(false);
  expect(pending(undefined)).toBe(false);
  expect(progress(login(sent), true)).toBe("");
  expect(progress(login({ ...sent, detail: "Login unconfirmed" }), false)).toContain("unconfirmed");
  expect(progress(login({ ...sent, state: "failed" }), false)).toContain("Nothing is sent again");
  for (const name of ["suspended", "verification_required", "policy_violation"])
    expect(reason(hold(name))).toContain("everywhere else");
  expect(reason(hold("older_copy"))).toBe("Held: older copy.");
});

test("API key input requires the exact provider challenge and no returned code", () => {
  for (const provider of ["codex-deepseek", "deepseek-harness", "claude-deepseek"] as const) {
    const key = { ...sent, verification_url: "https://platform.deepseek.com/api_keys" };
    expect(challenge(provider, login(key), 1)?.url).toBe(key.verification_url);
    expect(challenge(provider, login(sent), 1)).toBeUndefined();
    expect(challenge(provider, login({ ...key, user_code: "echo" }), 1)).toBeUndefined();
  }
});

test("Grok accepts only a device code at its subscription address", () => {
  const device = {
    ...sent,
    verification_url: "https://accounts.x.ai/oauth2/device",
    user_code: "FAKE",
    input_required: false,
  };
  expect(challenge("grok", login(device), 1)?.code).toBe("FAKE");
  expect(challenge("grok", login(sent), 1)).toBeUndefined();
  expect(challenge("grok", login(device), 5000)).toBeUndefined();
});
