// No test waits for real time. Counts the real waits in the tests of the page
// and compares them with test-time.json, the files from before this rule. A
// file that is not listed may have none, and a listed number only goes down.
//   bun next/tools/test-time.ts             check, from the composed root
//   bun next/tools/test-time.ts --update    take over lower numbers
import { readFileSync, writeFileSync } from "node:fs";

const LIST = new URL("test-time.json", import.meta.url);
const WAITS = /\bBun\.sleep\(|\.waitForTimeout\(|\bsetTimeout\(|\bsetInterval\(|["'](?:node:)?timers\/promises["']/g;
/** A test that takes `test` from here runs on the fake clock, and so do its timers. */
const SIMULATED = /import \{[^}]*\btest\b[^}]*\} from\s"[^"]*fixture\/time\.ts"/;

export function waits(source: string): number {
  const code = source.replace(/^\s*\/\/.*$/gm, "");
  const found: string[] = code.match(WAITS) ?? [];
  // The same wait under another name: import { setTimeout as pause } from "node:timers/promises".
  for (const [, name] of code.matchAll(/\bsetTimeout as (\w+)[^;]*timers\/promises/g))
    found.push(...code.match(new RegExp(`\\b${String(name)}\\(`, "g")) ?? []);
  return found.filter(wait => wait === "Bun.sleep(" || !SIMULATED.test(source)).length;
}

if (import.meta.main) {
  const old: unknown = JSON.parse(readFileSync(LIST, "utf8"));
  const listed = new Map(Object.entries(old ?? {}).map(([file, count]) => [file, Number(count)]));
  const now: Record<string, number> = {};
  const wrong: string[] = [];
  // One pattern for each root: Bun's Glob finds nothing for a slash inside braces.
  const files = ["web", "next/gui", "next/packs", "next/install", "tests"]
    .flatMap(root => [...new Bun.Glob(`${root}/**/*.{ts,tsx,mts}`).scanSync(".")])
    .filter(file => !file.includes("node_modules/") && !file.includes("/dist/") && !["next/gui/fixture/time.ts", "tests/session-choice/clock.mts"].includes(file) &&
      (/\.test\.tsx?$|\.isolated\.ts$|^tests\//.test(file) || file.startsWith("next/gui/fixture/"))).sort();
  if (files.length === 0) throw new Error("No tests found. Run this from the composed root.");
  for (const file of files) {
    const count = waits(readFileSync(file, "utf8"));
    if (count > 0) now[file] = count;
    if (count > (listed.get(file) ?? 0)) wrong.push(`${file}: ${String(count)} real waits, ${String(listed.get(file) ?? 0)} allowed. ` +
      "Take `test` and `sleep` from next/gui/fixture/time.ts.");
  }
  const lower = [...listed].filter(([file, count]) => (now[file] ?? 0) < count);
  if (wrong.length === 0 && process.argv.includes("--update")) writeFileSync(LIST, JSON.stringify(now, null, 2) + "\n");
  else for (const [file] of lower) wrong.push(`${file}: waits less than listed. Run with --update.`);
  for (const line of wrong) console.error(line);
  if (wrong.length > 0) process.exit(1);
  console.log(`real waits left in tests: ${String(Object.values(now).reduce((a, b) => a + b, 0))} in ${String(Object.keys(now).length)} files`);
}
