#!/usr/bin/env bash
set -eu
cd "$(dirname "$0")/../.."
bun -e '
import { lower } from "./contract/lower.ts";
import { rust } from "./contract/rust.ts";
const spec = lower(await Bun.file("packs/session/contract.tsp").text());
const types = {};
function add(name) {
  if (Object.hasOwn(types, name)) return;
  const type = spec.types[name];
  types[name] = type;
  if (type.kind === "object") for (const field of type.fields) add(field.type);
  if (type.kind === "list") add(type.item);
}
add("CoreCall");
add("CoreReply");
const output = rust({ ...spec, types });
const path = "crates/session-core/src/generated.rs";
if (process.argv.includes("--check")) {
  if (await Bun.file(path).text() !== output) throw new Error("stale core contract");
} else await Bun.write(path, output);
' -- "$@"
