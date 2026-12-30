import { expect, test } from "bun:test";
import { fileLink, linkDoubt } from "./fileLinks.ts";

const top = "/srv/trees/n-one/";
test("a file of the checkout, with its line", () => {
  for (const [href, path, line] of [
    ["src/main.rs", "src/main.rs"],
    ["./src/main.rs#L12", "src/main.rs", 12],
    ["src/main.rs#L12-L20", "src/main.rs", 12],
    ["main.rs:7", "main.rs", 7],
    [top + "src/main.rs:12:5", "src/main.rs", 12],
    [top + "docs/a%20b.md", "docs/a b.md"],
    [top + "100%.txt", "100%.txt"],
  ] as const)
    expect(fileLink("n-one", "", href)).toEqual(line === undefined ? { path } : { path, line });
  expect(fileLink("n-one", "part", top + "part/a.rs")).toEqual({ path: "a.rs" });
});

test("another place is refused, a web address stays one", () => {
  for (const href of [
    "../x",
    "/etc/passwd",
    "~/x",
    "/srv/trees/n-two/a.rs",
    top + "../n-two/a.rs",
    "a/../../x",
    top,
  ])
    expect(fileLink("n-one", "", href)).toBe("outside");
  expect(fileLink("n-one", "part", top + "other/a.rs")).toBe("outside");
  for (const href of [
    "https://example.invalid/a.rs:3",
    "mailto:a@example.invalid",
    "//example.invalid/x",
    "#part",
    "/",
    "",
  ])
    expect(fileLink("n-one", "", href)).toBeUndefined();
});

test("an advertised worktree takes precedence over a session-shaped path", () => {
  expect(fileLink("n-one", "", "/wrong/n-one/a", "/trees/n-one")).toBe("outside");
  expect(fileLink("n-one", "", "/trees/n-one/src/a:3", "/trees/n-one")).toEqual({
    path: "src/a",
    line: 3,
  });
  expect(fileLink("n-one", "", "%2e%2e/x")).toBe("outside");
});

test("a link says when it leads nowhere or elsewhere than its text", () => {
  const web = "https://docs.example.invalid/a";
  for (const [text, href] of [
    ["the manual", web],
    [web, web],
    ["www.example.invalid", "https://example.invalid/"],
    ["https://example.invalid", "http://www.example.invalid/x"],
    ["src/main.rs", "https://code.example.invalid/x"],
    ["https://example.invalid/x", "src/x.md"],
    ["request", "#approval=one"],
    ["note", "#pinned-docs/one"],
    ["a@example.invalid", "mailto:a@example.invalid"],
  ] as const) expect(linkDoubt(text, href)).toBeUndefined();
  for (const [text, href] of [["run", ""], ["below", "#details"], ["git@code.invalid", "mailto:git@code.invalid"]] as const) {
    expect(linkDoubt(text, href)).toBeDefined();
    expect(linkDoubt(text, href)?.again).toBeUndefined();
  }
  for (const [text, href] of [
    ["https://bank.invalid", "https://other.invalid"],
    ["https://bank.invalid", "https://bank.invalid@other.invalid/"],
    ["www.bank.invalid/login", "https://bank.invalid.other.invalid/"],
  ] as const) expect(linkDoubt(text, href)?.again).toBe(true);
});
