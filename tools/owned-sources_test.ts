import { test } from "bun:test";
import assert from "node:assert/strict";
import {
  ownedNodeInputs,
  ownedNodeIntegrity,
  rewriteSharedImports,
} from "../components/provider-runtime/owned-sources.ts";

test("parent-path imports outside the archive are refused", () => {
  for (const source of [
    'import { x } from "../outside.mjs";',
    "export * from '../outside.mjs';",
    'import "../outside.mjs";',
    'const m = await import("../outside.mjs");',
    'const m = require("../outside.cjs");',
  ]) {
    assert.throws(() => rewriteSharedImports(source, []), /imports outside its archive/);
  }
});

test("shared imports are rewritten and parent-path strings are not imports", () => {
  assert.equal(
    rewriteSharedImports('import { a } from "../../shared.mjs";', ["shared.mjs"]),
    'import { a } from "./shared.mjs";',
  );
  const check = 'if (!rel.startsWith("../") && rel !== "..") return rel;';
  assert.equal(rewriteSharedImports(check, []), check);
});

test("the cloud bridge ships without the fake or worker fixture", async () => {
  const root = "components/provider-runtime";
  const lock = await Bun.file(`${root}/lock.json`).json();
  const recipe = lock.components["skymote-acp"];
  assert.deepEqual(
    ownedNodeInputs(recipe),
    ["package.json", "package-lock.json", "launch.mjs", "bridge.mjs", "output.mjs"].map(
      (file) => `packages/skymote-acp/${file}`,
    ),
  );
  assert.equal(await ownedNodeIntegrity(root, recipe), recipe.integrity);
});
