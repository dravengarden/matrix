// Preload for `bun test` in a checkout instrumented with --tests.
// LINKS_OUT=dir bun test --preload /absolute/unit.ts ./next/gui
// A failed test keeps its links too: a test that reads page sources as text fails
// on instrumented sources. What runs between tests belongs to the file.
import { afterAll, beforeAll, beforeEach, expect } from "bun:test";
import { createHash } from "node:crypto";
import { mkdirSync, writeFileSync } from "node:fs";
import { join, relative, resolve } from "node:path";

const root = resolve(process.env["LINKS_ROOT"] ?? ".");
const out = resolve(process.env["LINKS_OUT"] ?? "");
mkdirSync(out, { recursive: true });
let hits = new Set<number>();
let current: { file: string; test: string } | undefined;
let loading = new Set<number>();
Object.assign(globalThis, { __h: (id: number): void => void hits.add(id) });

function write(file: string, test: string, ids: Set<number>): void {
  if (ids.size === 0) return;
  const name = createHash("sha256").update(`${file}#${test}`).digest("hex").slice(0, 24);
  writeFileSync(join(out, `${name}.json`), JSON.stringify({ file, test, hits: [...ids].sort((a, b) => a - b) }));
}
function finish(): void {
  if (current) write(current.file, current.test, hits);
  else for (const id of hits) loading.add(id);
  current = undefined;
  hits = new Set();
}
beforeAll(finish);
beforeEach(() => {
  finish();
  const state = (expect as unknown as { getState(): { currentTestName: string; testPath: string } }).getState();
  current = { file: relative(root, state.testPath), test: state.currentTestName };
  if (loading.size > 0) write(current.file, "(file)", loading);
  loading = new Set();
});
afterAll(finish);
process.on("exit", finish);
