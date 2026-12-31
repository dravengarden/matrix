import assert from "node:assert/strict";
import { modules } from "./coverage.mjs";
const map = { version: 3, names: [], sources: ["a.ts", "b.ts"], sourcesContent: ["a", "b"], mappings: "AAAA;ACAA" };
const script = {
  source: " f();\n g();",
  functions: [ { ranges: [{ startOffset: 1, count: 1 }] }, { ranges: [{ startOffset: 7, count: 0 }] } ],
};
assert.deepEqual([...modules(script, map, file => file)], ["a.ts"]);
assert.equal(modules(script, map, () => undefined).size, 0);
