#!/usr/bin/env bash
set -eu
cd "$(dirname "$0")"
bun -e '
import { modules } from "../../contract/generate.ts";
import { lower } from "../../contract/lower.ts";
for (const [path, text] of modules(lower(await Bun.file("contract.tsp").text()))) {
  if (process.argv.includes("--check")) {
    if (await Bun.file(path).text() !== text) throw new Error("stale " + path);
  } else {
    await Bun.write(path, text);
  }
}
' -- "$@"
