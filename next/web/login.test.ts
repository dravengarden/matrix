import { expect, test } from "bun:test";
import { login, readLogin } from "./login.ts";

const pending = {
  state: "sent",
  request_id: "req",
  generation: 1,
  verification_url: "https://auth.openai.com/codex/device",
  user_code: "SAMPLE",
  input_required: false,
  expires_at_ms: 5000,
};
test("only a current challenge may show a verification URL and code", () => {
  const shown = readLogin(pending, 1000);
  expect(shown.challenge?.url).toBe(pending.verification_url);
  expect(shown.challenge?.code).toBe("SAMPLE");
  expect(shown.challenge?.input).toBe(false);
  expect(
    readLogin({ ...pending, input_required: true }, 1000).challenge,
  ).toBeUndefined();
  for (const state of ["completed", "cancelled", "failed"]) {
    expect(readLogin({ ...pending, state }, 1000).challenge).toBeUndefined();
  }
  expect(readLogin(pending, 5000).challenge).toBeUndefined();
  for (const verification_url of [
    "javascript:void(0)",
    "http://example.invalid",
    "https://user@example.invalid/",
    "/relative",
    "https://example.invalid/device",
    pending.verification_url + "?extra=1",
  ]) {
    expect(
      readLogin({ ...pending, verification_url }, 1000).challenge,
    ).toBeUndefined();
  }
});
test("login commands do not follow redirects, log errors, or retry after a lost reply", async () => {
  for (const q of [
    { tag: "begin_login", operation: "op" },
    { tag: "cancel_login", request_id: "req" },
    { tag: "submit_login_code", request_id: "req", code: "SAMPLE" },
  ] as const) {
    const calls: { path: string; init: RequestInit }[] = [];
    await expect(
      login(q, "person", async (path, init) => {
        calls.push({ path, init });
        throw new Error("SAMPLE");
      }),
    ).rejects.toThrow("Sign-in unconfirmed");
    expect(calls).toHaveLength(1);
    const first = calls[0];
    if (first === undefined) throw new Error("Missing request");
    expect(first.path).toBe("/v1/account");
    expect(first.init.method).toBe("POST");
    expect(first.init.credentials).toBe("same-origin");
    expect(first.init.mode).toBe("same-origin");
    expect(first.init.cache).toBe("no-store");
    expect(first.init.redirect).toBe("error");
    expect(first.init.body).toBe(JSON.stringify(q));
  }
});
test("ignore a status reply for another request and a refusal with a challenge", async () => {
  for (const status of [200, 403]) {
    await expect(
      login(
        { tag: "login_status", request_id: status === 403 ? "req" : "other" },
        "person",
        async () => Response.json({ ...account, login: pending }, { status }),
      ),
    ).rejects.toThrow();
  }
});

const account = {
  owner: "person",
  login_confirmed: false,
  brake_unseen: false,
  holds: [],
};
test("only the signed-in owner's scoped status proves completion", async () => {
  const q = { tag: "login_status" } as const;
  const first = await login(q, "person", async () => Response.json(account));
  expect(first.state).toBe("idle");
  const status = { ...account, login: { ...pending, state: "completed" } };
  await expect(
    login(q, "other", async () => Response.json(status)),
  ).rejects.toThrow();
  await expect(
    login({ tag: "begin_login", operation: "other" }, "person", async () =>
      Response.json(status),
    ),
  ).rejects.toThrow();
  expect(
    (await login(q, "person", async () => Response.json(status))).state,
  ).toBe("completed");
});

test("Google code entry requires a current browser challenge", () => {
  const google = {
    ...pending,
    verification_url: "https://accounts.google.com/o/oauth2/v2/auth?state=sample",
    input_required: true,
    user_code: null,
  };
  expect(readLogin(google, 1000).challenge?.input).toBe(true);
  expect(readLogin(google, 5000).challenge).toBeUndefined();
  for (const change of [
    { input_required: false },
    { user_code: "unexpected" },
    { verification_url: "https://accounts.google.com.example.invalid/o/oauth2/v2/auth?state=sample" },
    { verification_url: "https://accounts.google.com/other?state=sample" },
  ]) {
    expect(readLogin({ ...google, ...change }, 1000).challenge).toBeUndefined();
  }
});
