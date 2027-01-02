// No test waits for real time. Counts the real waits in the tests of the page
// and compares them with test-time.json, the files from before this rule. A
// file that is not listed may have none, and a listed number only goes down.
// Tools that measure a real line are no tests. They are named here, and nothing
// that runs by itself may start one.
//   bun next/tools/test-time.ts             check, from the composed root
//   bun next/tools/test-time.ts --update    take over lower numbers
import { existsSync, readFileSync, writeFileSync } from "node:fs";

const LIST = new URL("test-time.json", import.meta.url);
const WAITS = /\bBun\.sleep\(|\.waitForTimeout\(|\bsetTimeout\(|\bsetInterval\(|["'](?:node:)?timers\/promises["']/g;
const MEASURING = ["tests/slow-line/measure.mts", "next/place/slow-line.mts"];
/** The Rust tests start these as a process beside the real service, which takes its clients through a real line while a
 *  simulated clock needs them in memory. A bridge for the clock would cost more than these six scripts give. */
const REAL_SERVICE: Readonly<Record<string, number>> = {
  "next/gui/fixture/claudeChain.ts": 3, "next/gui/fixture/claudeHop.ts": 2, "next/gui/fixture/deliveryModel.ts": 2,
  "next/gui/fixture/hold-order.ts": 1, "next/gui/fixture/press-order.ts": 9, "next/gui/fixture/refusals.ts": 8,
};
/** The tools and the stand that starts them. */
const STARTS = /slow-line\/(?:stand\.sh|measure\.mts|place\.mts)/;
/** What a test run, a landing, a gate or a release reads to know what it runs. */
const RUNS = ["justfile", "package.json", "web/package.json", "web/justfile", "next/justfile", "next/package.json",
  "next/.config/**", "next/overlay/*", "next/release/**", "next/tools/*", "next/tests/**", "next/install/**", "next/default.nix",
  "tests/next-release/**", ".github/**", "tools/*"];
/** A test that takes `test` from here runs on the fake clock, and so do its timers.
 *  The trace of the page's connection (storeConnection.fixture.ts) has a clock of its own. */
const SIMULATED = /import \{[^}]*\btest\b[^}]*\} from\s"[^"]*(?:fixture\/time|time\.fixture)\.ts"|^installVirtualClock\(\);$/m;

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
    .filter(file => !file.includes("node_modules/") && !file.includes("/dist/") && !["next/gui/fixture/time.ts", "web/src/time.fixture.ts", "tests/session-choice/clock.mts"].includes(file) &&
      (/\.test\.tsx?$|\.isolated\.ts$|^tests\//.test(file) || file.startsWith("next/gui/fixture/"))).sort();
  if (files.length === 0) throw new Error("No tests found. Run this from the composed root.");
  for (const file of MEASURING) if (!existsSync(file)) wrong.push(`${file}: named as a measuring tool, but not there.`);
  const lists = RUNS.flatMap(at => [...new Bun.Glob(at).scanSync({ cwd: ".", dot: true })])
    .filter(file => !file.includes("node_modules/") && !file.startsWith("next/tools/test-time."));
  // The stand may start its own tools.
  for (const file of new Set([...lists, ...files.filter(file => !file.startsWith("tests/slow-line/"))]))
    if (STARTS.test(readFileSync(file, "utf8"))) wrong.push(`${file}: names a tool that measures a real line. Nothing that runs by itself may start one.`);
  for (const file of files) {
    if (MEASURING.includes(file)) continue;
    const count = waits(readFileSync(file, "utf8")) - (REAL_SERVICE[file] ?? 0);
    if (count > 0) now[file] = count;
    if (count > (listed.get(file) ?? 0)) wrong.push(`${file}: ${String(count)} real waits, ${String(listed.get(file) ?? 0)} allowed. ` +
      "Take `test` and `sleep` from next/gui/fixture/time.ts, in web from its copy web/src/time.fixture.ts.");
  }
  const lower = [...listed].filter(([file, count]) => (now[file] ?? 0) < count);
  if (wrong.length === 0 && process.argv.includes("--update")) writeFileSync(LIST, JSON.stringify(now, null, 2) + "\n");
  else for (const [file] of lower) wrong.push(`${file}: waits less than listed. Run with --update.`);
  for (const line of wrong) console.error(line);
  if (wrong.length > 0) process.exit(1);
  console.log(`real waits left in tests: ${String(Object.values(now).reduce((a, b) => a + b, 0))} in ${String(Object.keys(now).length)} files, and ${String(Object.values(REAL_SERVICE).reduce((a, b) => a + b, 0))} allowed against the real service`);
}
