#!/usr/bin/env bash
set -eu
cd "$(dirname "$0")/../.."
# Local adapter until the shared Rust generator supports Bool.
mkdir -p target
tmp=$(mktemp -d target/core-gen.XXXXXX)
trap 'rm -rf "$tmp"' EXIT
cp contract/{ir.ts,object.rs} "$tmp"
awk '/function declaration/ {decl=1}
     /case "bool":/ {print; print decl ? "return \"pub type \" + name + \" = bool;\";" : "return \"\";"; next}
     {print}' contract/rust.ts > "$tmp/rust.ts"
GEN="./$tmp/rust.ts" bun -e '
import { lower } from "./contract/lower.ts";
const { rust } = await import(process.env.GEN);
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
