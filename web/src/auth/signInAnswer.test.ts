import { test } from "bun:test";
import { assertEquals } from "../../../tools/test-assert.ts";
import { signInAnswer } from "./signInAnswer";

test("a refused sign-in names its reason once and leaves the address", () => {
  const at = "https://fixture.invalid/";
  assertEquals(signInAnswer(`${at}?session=n-1`), { message: null, href: `${at}?session=n-1` });
  assertEquals(signInAnswer(`${at}?session=n-1&sign-in=cancelled`), {
    message: "Sign-in was cancelled. Nothing changed.",
    href: `${at}?session=n-1`,
  });
  for (const odd of ["constructor", "<b>x</b>", ""])
    assertEquals(
      signInAnswer(`${at}?sign-in=${encodeURIComponent(odd)}`).message,
      "Sign-in did not work. Try again.",
    );
});
