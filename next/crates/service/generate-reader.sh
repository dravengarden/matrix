#!/usr/bin/env bash
set -eu
cd "$(dirname "$0")/../.."
bun -e '
import { lower } from "./contract/lower.ts";
import { rust } from "./contract/rust.ts";
const output = rust(lower(await Bun.file("packs/session/contract.tsp").text()));
const path = "crates/service/src/join/return_check/generated.rs";
if (process.argv.includes("--check")) {
  if (await Bun.file(path).text() !== output) throw new Error("stale session reader");
} else await Bun.write(path, output);
' -- "$@"
