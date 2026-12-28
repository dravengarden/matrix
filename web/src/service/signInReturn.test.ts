import { test } from "bun:test";
import { assertEquals } from "../../../tools/test-assert.ts";
import { rememberSignInReturn, restoreSignInReturn } from "./signInReturn";

function trip(search: string, hash: string, back = { pathname: "/", search: "", hash: "" }): string[] {
  const kept = new Map<string, string>([["matrix:sign-in-return", "?session=n-stale"]]);
  const storage = {
    getItem: (key: string) => kept.get(key) ?? null,
    setItem: (key: string, value: string) => void kept.set(key, value),
    removeItem: (key: string) => void kept.delete(key),
  };
  const opened: string[] = [];
  const history = { state: null, replaceState: (_: unknown, __: string, url?: string | URL | null) => void opened.push(String(url)) };
  rememberSignInReturn({ search, hash }, storage);
  restoreSignInReturn(back, history, storage);
  restoreSignInReturn(back, history, storage);
  return opened;
}

test("a sign-in returns once to the session of the notice", () => {
  assertEquals(trip("?session=n-1", ""), ["/?session=n-1"]);
  assertEquals(trip("?session=n-1&other=2", "#input=c%3Ar"), ["/?session=n-1#input=c%3Ar"]);
  assertEquals(trip("?session=n-1", "#other"), ["/?session=n-1"]);
});
test("nothing else is opened after a sign-in", () => {
  assertEquals(trip("", ""), []);
  for (const odd of ["?session=", "?session=//evil.invalid", "?session=a%2Fb", "?session=a%23b"])
    assertEquals(trip(odd, ""), []);
  assertEquals(trip("?session=n-1", "", { pathname: "/", search: "?session=n-2", hash: "" }), []);
  assertEquals(trip("?session=n-1", "", { pathname: "/admin", search: "", hash: "" }), []);
});
