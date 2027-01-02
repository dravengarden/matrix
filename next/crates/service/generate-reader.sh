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
const dirs = Bun.spawnSync(["tools/workspace-sources"]);
if (!dirs.success) throw new Error(dirs.stderr.toString());
const join = "crates/service-core/src/join";
for (const dir of dirs.stdout.toString().trim().split("\n")) {
  for await (const relative of new Bun.Glob("**/*.rs").scan(dir)) {
    const path = dir + "/" + relative;
    const file = path.startsWith(join + "/") ? path.slice(join.length + 1) : path;
    if (file === path && /(^|\/)(tests\/|(?:.*_)?tests\.rs$)/.test(path)) continue;
    if (file.startsWith("return_check/") || ["gui_read.rs", "link_tests.rs"].includes(file)) continue;
    // A separate test module can contain HTTP request fixtures, not actor inputs.
    // Skip it only while the declaring module explicitly gates it on cfg(test).
    if (file === "person_send/browser_tests.rs" &&
        /#\[cfg\(test\)\]\s*mod browser_tests;/.test(await Bun.file(join + "/person_send.rs").text())) continue;
    const source = (await Bun.file(path).text()).split(/#\[cfg\(test\)\]\s*(?:pub\(crate\) )?mod tests\s*\{/)[0];
    for (const [, tag] of source.matchAll(/"tag"\s*:\s*"([^"]+)"/g)) {
      // Other protocols have their own readers.
      if (path === "crates/service-wire/src/account_client.rs" ||
          (path === "crates/service-core/src/host/account.rs" &&
            ["release", "adopt", "begin_login", "login_status", "cancel_login", "submit_login_code", "login"].includes(tag)) ||
          (path === "crates/service-core/src/host/storage.rs" && tag === "release") ||
          // Requests to the routes of the page. service-core stores what comes of them.
          path.startsWith("crates/service-mcp/src/host/mcp/control/") ||
          (path === "crates/service-core/src/host/node/check.rs" && tag === "list") ||
          (path === "crates/service-core/src/http.rs" && ["listing", "ready"].includes(tag)) ||
          (path === "crates/cli/src/lib.rs" && tag === "timeout") ||
          (["crates/cli/src/main.rs", "crates/signin/src/lib.rs"].includes(path) && tag === "error")) continue;
      if (!known.has(tag)) throw new Error(file + ": no return reader for " + tag);
    }
  }
}
const output = rust(session);
const path = "crates/service-core/src/join/return_check/generated.rs";
if (process.argv.includes("--check")) {
  if (await Bun.file(path).text() !== output) throw new Error("stale session reader");
} else await Bun.write(path, output);
' -- "$@"
