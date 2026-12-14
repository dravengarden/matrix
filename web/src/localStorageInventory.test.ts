import { test } from "bun:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { join } from "node:path";

const root = import.meta.dir;
// Review both key declarations and dynamic access expressions. A new use of a
// generic helper needs classification even when its literal prefix is shared.
function inventory() {
  const entries: string[] = [];
  for (const path of new Bun.Glob("**/*.{ts,tsx,js,mjs}").scanSync({ cwd: root })) {
    if (/\.test\.|\.isolated\.|\/fixtures\//.test(path)) continue;
    const source = readFileSync(join(root, path), "utf8");
    if (
      !/\blocalStorage\b|\bpersisted\b|\bKvStorage\b|\b(?:getItem|setItem|removeItem)\s*\(/.test(
        source,
      )
    )
      continue;
    const lines = source.split("\n");
    for (const [index, line] of lines.entries()) {
      if (/^\s*(?:\/\/|\*)/.test(line)) continue;
      if (
        /\blocalStorage\b|\b(?:getItem|setItem|removeItem|persisted)\s*(?:<[^>]*>)?\s*\(/.test(line)
      ) {
        const expression = line.trim().endsWith("(")
          ? line.trim() + lines[index + 1]?.trim()
          : line.trim();
        entries.push(path + " | " + expression);
      }
      for (const match of line.matchAll(/["'` ]((?:cowboy|matrix)[.:-][\w.:-]+)/g)) {
        entries.push(path + " | " + match[1]);
      }
    }
  }
  return entries.sort();
}
test("localStorage access and persisted prefixes have explicit owners", () => {
  const manifest = readFileSync(join(root, "localStorageInventory.txt"), "utf8")
    .trimEnd()
    .split("\n");
  const expected = manifest
    .map((line) => {
      assert.match(line, /^(?:durable-local|device-cache) /);
      return line.slice(line.indexOf(" ") + 1);
    })
    .sort();
  const actual = inventory();
  assert.deepEqual(actual, expected);
  assert.notDeepEqual(actual, expected.slice(1));
  for (const key of ["cowboy:theme-settings", "cowboy:vim", "cowboy:reading-pad"]) {
    assert.ok(
      manifest.some((line) => line.startsWith("durable-local ") && line.endsWith(" | " + key)),
    );
  }
});
