#!/usr/bin/env bash
set -eu
cd "$(dirname "$0")/../.."
bun -e '
import { variant } from "./contract/ir.ts";
import { lower } from "./contract/lower.ts";
import { rust } from "./contract/rust.ts";
const pack = await Bun.file("packs/session/contract.tsp").text();
const native = await Bun.file("crates/service/reader.tsp").text();
const session = lower(pack + "\n" + native);
// Check literal tags even on paths no running fixture happened to exercise.
// The host suite checks complete records, including dynamic kinds and fields.
const actor = lower(await Bun.file("contract/contract.tsp").text());
const known = new Set();
for (const [schema, unions] of [[session, ["Command", "NativeCommand", "Worker"]],
                                 [actor, ["Input", "CommandAnswer"]]]) {
  for (const name of unions) {
    for (const type of schema.types[name].variants) known.add(variant(schema.types, type));
  }
}
const join = "crates/service/src/join";
for await (const file of new Bun.Glob("**/*.rs").scan(join)) {
  if (file.startsWith("return_check/") || ["gui_read.rs", "link_tests.rs"].includes(file)) continue;
  // A separate test module can contain HTTP request fixtures, not actor inputs.
  // Skip it only while the declaring module explicitly gates it on cfg(test).
  if (file === "person_send/browser_tests.rs" &&
      /#\[cfg\(test\)\]\s*mod browser_tests;/.test(await Bun.file(join + "/person_send.rs").text())) continue;
  const source = (await Bun.file(join + "/" + file).text()).split(/#\[cfg\(test\)\]\s*(?:pub\(crate\) )?mod tests\s*\{/)[0];
  for (const [, tag] of source.matchAll(/"tag"\s*:\s*"([^"]+)"/g)) {
    if (!known.has(tag)) throw new Error(file + ": no return reader for " + tag);
  }
}
const output = rust(session);
const path = "crates/service/src/join/return_check/generated.rs";
if (process.argv.includes("--check")) {
  if (await Bun.file(path).text() !== output) throw new Error("stale session reader");
} else await Bun.write(path, output);
' -- "$@"
