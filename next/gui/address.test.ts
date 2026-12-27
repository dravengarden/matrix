import { expect, test } from "bun:test";
import { endHere, scopeNote } from "./address.ts";

test("new sign-out names this address, sends once and requires a confirmed answer", async () => {
  expect(scopeNote).toContain("only at this address");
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

test("sign-in start refusal page displays the rule and only a manual retry", async () => {
  const source = await Bun.file(new URL("../crates/signin/src/oidc.rs", import.meta.url)).text();
  const page = source.slice(source.indexOf("fn page("), source.indexOf("fn private("));
  expect(source).toContain("too many started, wait five minutes");
  expect(page).toContain("Sign-in did not work ({rule})");
  expect(page).toContain("Try again</a>");
  expect(page).not.toMatch(/refresh|<script|onload|setTimeout/i);
});
