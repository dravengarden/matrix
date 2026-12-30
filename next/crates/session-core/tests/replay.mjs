import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { createHash } from "node:crypto";
import { basename } from "node:path";

const path = process.argv[2];
const bytes = readFileSync(path);
assert.equal(basename(path), createHash("sha256").update(bytes).digest("hex") + ".wasm");
const module = new WebAssembly.Module(bytes);
assert.deepEqual(WebAssembly.Module.imports(module), []);
const {memory, alloc, decide, result_len} = new WebAssembly.Instance(module).exports;
const cases = readFileSync(new URL("cases.txt", import.meta.url), "utf8").trim().split("\n\n");
for (const record of cases) {
  const [name, input, expected] = record.split("\n");
  const data = Buffer.from(input);
  const ptr = alloc(data.length);
  assert.ok(ptr > 0);
  new Uint8Array(memory.buffer, ptr, data.length).set(data);
  const out = decide(ptr, data.length);
  const result = Buffer.from(memory.buffer, out, result_len());
  assert.deepEqual(result, Buffer.from(expected === "-" ? "" : expected), name);
}
const ptr = alloc(4);
assert.equal(decide(ptr + 1, 4), 0);
assert.equal(decide(ptr, 3), 0);
assert.equal(alloc(131073), -1);
assert.equal(result_len(), 0);
console.log(cases.length, "Wasm cases matched native golden bytes");
