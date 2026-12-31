import { expect, test } from "bun:test";
import { endHere, me, status } from "./address.ts";

test("nobody gets the login page, an ended sign-in the lock of the open page", () => {
  const { me: nobody, session, providers } = status(undefined);
  expect([nobody, session]).toEqual([undefined, undefined]);
  expect(providers).toMatchObject([{ start_url: "/auth/sign-in" }]);
  expect(status(me("u", 5, true))).toMatchObject({
    me: { user_id: "u", session_reauth_kind: "primary", primary_reauth_due_at_ms: 5 },
    session: { primary_warning_ms: 0 },
  });
  expect(me("u", 5, false)["session_reauth_kind"]).toBeNull();
});

test("sign-out sends once and requires a confirmed answer", async () => {
  for (const status of [204, 401, 503, 0]) {
    const sent: string[] = [];
    const done = await endHere(async (path, init) => {
      sent.push(String(init.method) + " " + path);
      if (status === 0) throw new Error("lost");
      return new Response(null, { status });
    });
    expect(done).toBe(status === 204);
    expect(sent).toEqual(["POST /auth/sign-out"]);
  }
});

test("sign-in start refusal page returns to the app and never signs in by itself", async () => {
  const source = await Bun.file(new URL("../crates/signin/src/oidc.rs", import.meta.url)).text();
  const page = source.slice(source.indexOf("fn page("), source.indexOf("fn private("));
  expect(source).toContain("too many started, wait five minutes");
  expect(page).toContain("Sign-in did not work ({rule})");
  expect(page).toContain("Try again</a>");
  expect(page).not.toMatch(/<script|onload|setTimeout/i);
  expect(page.match(/refresh content=\\"0;url=([^\\]*)/)?.[1]).toBe("/?sign-in={word}");
});

import { endEverywhere } from "./address.ts";
test("all scopes need an offer and a confirmed response, never replay", async () => {
  const request = (scope: string) => new Request("https://example.test/api/auth/logout", {
    method: "POST", body: JSON.stringify({ scope, provider_logout: false }),
  });
  const sent: string[] = [];
  const lost = async (path: string): Promise<Response> => {
    sent.push(path);
    throw new Error("lost");
  };
  expect(await endEverywhere(lost, request("current"), true)).toBeUndefined();
  expect((await endEverywhere(lost, request("all"), false))?.status).toBe(403);
  expect((await endEverywhere(lost, request("provider"), true))?.status).toBe(403);
  expect((await endEverywhere(lost, request("all"), true))?.status).toBe(503);
  expect(sent).toEqual(["/auth/sign-out-all"]);
  for (const status of [204, 428]) {
    expect((await endEverywhere(async () => new Response(null, { status }), request("all"), true))?.status).toBe(status);
  }
});

test("partial sign-out reports unverified records without claiming success", async () => {
  const req = new Request("https://example.test/api/auth/logout", {
    method: "POST", body: JSON.stringify({ scope: "all" }),
  });
  const reply = await endEverywhere(async () => new Response(null, {
    status: 503, headers: { "x-matrix-unresolved": "1", "x-matrix-revoked": "2" },
  }), req, true);
  expect(reply?.status).toBe(503);
  expect(await reply?.text()).toContain("Signed out 2 sessions. We could not check or remove 1 session record.");
});

import { openingSession } from "./promptTarget.ts";

test("sign-in return to / selects the tapped session before the shared last-session fallback", () => {
  const root = new URL("https://local/");
  expect(openingSession(root, "n-tapped")).toBe("n-tapped");
  expect(openingSession(new URL("/?session=n-new", root), "n-tapped")).toBe("n-new");
  expect(openingSession(new URL("/#settings", root), "n-tapped")).toBeUndefined();
  expect(openingSession(root, "https://other/")).toBeUndefined();
  expect(openingSession(new URL("/?session=wrong", root), "n-tapped")).toBeUndefined();
});
