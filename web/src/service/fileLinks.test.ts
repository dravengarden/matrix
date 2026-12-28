import { expect, test } from "bun:test";
import { fileLink } from "./fileLinks";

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
  for (const href of ["../x", "/etc/passwd", "~/x", "/srv/trees/n-two/a.rs", top + "../n-two/a.rs", "a/../../x", top])
    expect(fileLink("n-one", "", href)).toBe("outside");
  expect(fileLink("n-one", "part", top + "other/a.rs")).toBe("outside");
  for (const href of ["https://example.invalid/a.rs:3", "mailto:a@example.invalid", "//example.invalid/x", "#part", "/", ""])
    expect(fileLink("n-one", "", href)).toBeUndefined();
});
