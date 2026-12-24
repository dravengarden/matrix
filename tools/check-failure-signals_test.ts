import { registryRulesChanged } from "./failure-signals-diff.ts";
import { productHttpProblems } from "./failure-signals-scan.ts";
import { test } from "bun:test";
import { mkdtemp, mkdir, writeFile, rm, readFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { createHash } from "node:crypto";
import { Command } from "./lib/command.ts";
import { assert, assertEquals, assertThrows } from "./test-assert.ts";
import {
  compareBaseline,
  discardInventory,
  lowerBaseline,
  signalInventory,
} from "./failure-signals-scan.ts";
import { parseRegistry } from "./signal-registry.ts";
const registry = parseRegistry(`
schema = 1
ui_domains = ["network", "signals"]
[projection]
reason = "error.type"
[codes."network.failed"]
level = "warning"
channel = "ui"
owner = "web/src/api"
disposition = "fix"
description = "Network failed"
fingerprint = ["kind"]
fields = { kind = "string" }
[codes."signals.unknown_code"]
level = "warning"
channel = "shared"
owner = "src/logs"
disposition = "fix"
description = "Unknown code"
fingerprint = []
fields = { submitted_code = "string" }
`);

test("syntactic ratchet ignores comments, strings, tests, used Options, and actual causes", () => {
  const rust = `
fn main() {
    f().ok();
    let value = f().ok();
    match f() { Err(_) => (), Ok(v) => use_value(v) }
    match f() { Err(error) => { tracing::warn!("discarded"); }, Ok(v) => use_value(v) }
    match f() { Err(error) => tracing::warn!(%error), Ok(v) => use_value(v) }
    match f() { Err(error) => tracing::warn!("{error}"), Ok(v) => use_value(v) }
    f().map_err(|_| MyError)?;
    // f().ok();
}
#[cfg(test)]
mod tests { fn fixture() { f().ok(); } }
`;
  assertEquals(discardInventory("src/main.rs", rust), {
    ok_statement: 1,
    empty_err_arm: 1,
    map_err_ignore: 1,
    error_arm_without_cause: 1,
  });
  assertEquals(
    discardInventory(
      "web/src/main.ts",
      `
try { run(); } catch { /* ignored */ }
try { run(); } catch (err) { throw err; }
run().catch(() => undefined);
run().catch(() => { /* no handling */ });
run().catch((err) => log(err));
`,
    ),
    { empty_catch: 1, empty_promise_catch: 2 },
  );
});
test("new debt fails and moves only carry existing area allowance", () => {
  const prior = { "src/a.rs": { ok_statement: 2 } };
  assert(compareBaseline({ "src/a.rs": { ok_statement: 3 } }, prior).length === 1);
  assert(compareBaseline({ "src/b.rs": { ok_statement: 1 } }, prior).length === 1);
  assertEquals(lowerBaseline({ "src/b.rs": { ok_statement: 2 } }, prior), {
    "src/b.rs": { ok_statement: 2 },
  });
  assertThrows(() => lowerBaseline({ "src/b.rs": { ok_statement: 3 } }, prior));
  assertThrows(() => lowerBaseline({ "components/store/src/a.rs": { ok_statement: 1 } }, prior));
});
test("unknown literal is refused, registered literal and generated identifier are recognized", () => {
  const good = signalInventory(
    "web/src/main.ts",
    'recordUiAnomaly("network","network.failed","failed");',
    registry,
  );
  assertEquals(good.problems, []);
  assert(good.emits["network.failed"] === 1);
  const bad = signalInventory(
    "web/src/main.ts",
    'recordUiAnomaly("network","network.missing","failed");',
    registry,
  );
  assertEquals(bad.problems, ["undeclared signal literal network.missing"]);
  const rust = signalInventory(
    "src/main.rs",
    'tracing::warn!(event_name=SignalCode::NetworkFailed.as_str(), "failure");',
    registry,
  );
  assertEquals(rust.emits, { "network.failed": 1 });
});

test("diff reports removed sites, lowered policy, fingerprints, fields, budget and new suppressions", async () => {
  const { registryReductions, baselineReductions, sourceReductions } = await import(
    "./failure-signals-diff.ts"
  );
  const before = structuredClone(registry);
  before.codes["network.failed"]!.budget = 1;
  const after = structuredClone(before);
  Object.assign(after.codes["network.failed"]!, {
    level: "info",
    fingerprint: [],
    fields: {},
    disposition: "wontfix",
    budget: 2,
    retired: true,
    retired_reason: "retired",
    wontfix_reason: "explicit",
  });
  assertEquals(
    new Set(registryReductions(before, after).map((row) => row.kind)),
    new Set([
      "level_lowered",
      "fingerprint_changed",
      "field_removed_or_retyped",
      "disposition_reduced",
      "budget_increased",
      "retired",
    ]),
  );
  assertEquals(
    baselineReductions(
      { "src/main.rs": { ok_statement: 1 } },
      { "src/main.rs": { ok_statement: 2 } },
    )[0]?.kind,
    "baseline_increased",
  );
  const rows = sourceReductions(
    "src/main.rs",
    'tracing::warn!(event_name=SignalCode::NetworkFailed.as_str(),"failed");',
    "#[expect(clippy::unused_result_ok)] fn x(){signal_codes::discard(f(),DiscardReason::Cancelled);}",
    before,
    after,
  );
  assertEquals(
    new Set(rows.map((row) => row.kind)),
    new Set(["emit_site_removed", "typed_discard", "lint_expect"]),
  );
});

test("product HTTP paths cannot bypass the typed boundary", () => {
  assertEquals(productHttpProblems("web/src/example.ts", "const x = fetch('/api/x')").length, 1);
  assertEquals(productHttpProblems("web/src/example.ts", "globalThis.fetch('/api/x')").length, 1);
  assertEquals(productHttpProblems("web/src/example.ts", "ports.fetch('/api/x')"), []);
  assertEquals(productHttpProblems("web/src/uiTelemetry.ts", "globalThis.fetch(url)"), []);
});

test("typed product response readers must belong to their HTTP evidence boundary", async () => {
  const root = await mkdtemp(join(tmpdir(), "signal-http-readers-"));
  try {
    await mkdir(join(root, "web/src/api"), { recursive: true });
    await writeFile(
      join(root, "web/tsconfig.json"),
      JSON.stringify({
        compilerOptions: { target: "ES2023", lib: ["ES2023", "DOM"], strict: true },
        include: ["src"],
      }),
    );
    await writeFile(
      join(root, "web/src/api/httpClient.ts"),
      `
export declare function apiFetch(input: string): Promise<Response>;
export declare function apiReadBody<T>(response: Response, read: () => Promise<T>): Promise<T>;
`,
    );
    await writeFile(
      join(root, "web/src/example.ts"),
      `
import { apiFetch as fetcher, apiReadBody as read } from "./api/httpClient";
async function example() {
  const response = await fetcher("/api/example");
  const alias = response;
  await alias.json();
  await response["text"]();
  response.body?.getReader();
  await read(response, () => response.arrayBuffer());
  await read(response, () => alias.blob());
  await new Blob().text();
}
`,
    );
    const result = await new Command("node", {
      cwd: root,
      args: [
        "--experimental-transform-types",
        Bun.fileURLToPath(new URL("./failure-signals-typecheck.ts", import.meta.url)),
        "--http-body-check",
      ],
    }).output();
    assert(result.success, new TextDecoder().decode(result.stderr));
    const report = JSON.parse(new TextDecoder().decode(result.stdout));
    assertEquals(report.checked, 1);
    assertEquals(
      report.problems.map((problem: string) => problem.match(/Response\.(\w+)/)?.[1]),
      ["json", "text", "body", "blob"],
    );
  } finally {
    await rm(root, { recursive: true, force: true });
  }
});

test("producer removal and severity reduction cannot be hidden by read-side references", async () => {
  const { sourceReductions } = await import("./failure-signals-diff.ts");
  const before = `fn f() { tracing::warn!(event_name=SignalCode::NetworkFailed.as_str(), "failure"); }
fn reader() { let c = SignalCode::NetworkFailed; }`;
  const after = `fn f() { let c = SignalCode::NetworkFailed; }
fn reader() { let c = SignalCode::NetworkFailed; }`;
  assert(
    sourceReductions("src/main.rs", before, after, registry, registry).some(
      (row) => row.kind === "emit_site_removed",
    ),
  );
  assert(
    sourceReductions(
      "src/main.rs",
      before,
      before.replace("tracing::warn!", "tracing::info!"),
      registry,
      registry,
    ).some((row) => row.kind === "emit_level_lowered"),
  );
  const ui = 'recordUiEvent("network", "warn", SignalCodes.NetworkFailed, "failure");';
  assert(
    sourceReductions(
      "web/src/main.ts",
      ui,
      ui.replace('"warn"', '"info"'),
      registry,
      registry,
    ).some((row) => row.kind === "emit_level_lowered"),
  );
  const dynamic =
    'const code = SignalCodes.NetworkFailed; recordUiEvent("network", expected ? "info" : "warn", code, "failure");';
  assert(
    sourceReductions(
      "web/src/main.ts",
      dynamic,
      dynamic.replace('"warn"', '"info"'),
      registry,
      registry,
    ).some((row) => row.kind === "emit_level_lowered" || row.kind === "emit_site_removed"),
  );
});

test("schema approval is attributed to rule edits, not later code additions", () => {
  const additional = {
    ...registry,
    codes: { ...registry.codes, "network.added": registry.codes["network.failed"]! },
  };
  assertEquals(registryRulesChanged(registry, additional), false);
  assertEquals(registryRulesChanged(null, additional), true);
  assertEquals(
    registryRulesChanged(registry, { ...additional, schema: registry.schema + 1 }),
    true,
  );
  assertEquals(
    registryRulesChanged(registry, {
      ...additional,
      projection: { ...registry.projection, phase: "cowboy.phase" },
    }),
    true,
  );
});

test("rule approval must name a committed approved change, not an arbitrary trailer", async () => {
  const root = await mkdtemp(join(tmpdir(), "signal-approval-"));
  try {
    await mkdir(join(root, "observability"));
    await mkdir(join(root, "tools"));
    await writeFile(
      join(root, "observability/signal-codes.toml"),
      `
schema = 1
ui_domains = ["signals"]
[projection]
reason = "error.type"
[codes."signals.unknown_code"]
level = "warning"
channel = "shared"
owner = "src/main.rs"
disposition = "fix"
description = "Unknown code"
fingerprint = []
fields = { submitted_code = "string" }
`,
    );
    const rule = join(root, "tools/check-failure-signals.ts");
    await writeFile(rule, "// old rule\n");
    const git = async (...args: string[]) => {
      const out = await new Command("git", { cwd: root, args }).output();
      assert(out.success, new TextDecoder().decode(out.stderr));
      return new TextDecoder().decode(out.stdout).trim();
    };
    await git("init", "-q", "-b", "main");
    // The merge below needs an identity too, and a CI job has none of its own.
    await git("config", "user.name", "Fixture");
    await git("config", "user.email", "fixture@example.invalid");
    await git("add", ".");
    await git(
      "-c",
      "user.name=Fixture",
      "-c",
      "user.email=fixture@example.invalid",
      "commit",
      "-qm",
      "base",
    );
    const base = await git("rev-parse", "HEAD");
    await writeFile(rule, "// edited rule\n");
    await git("add", ".");
    await git(
      "-c",
      "user.name=Fixture",
      "-c",
      "user.email=fixture@example.invalid",
      "commit",
      "-qm",
      "rule edit",
      "-m",
      "Signal-Approval: chg-absent",
    );
    const commit = await git("rev-parse", "HEAD");
    const result = await new Command(process.execPath, {
      cwd: root,
      args: [
        Bun.fileURLToPath(new URL("./check-failure-signals.ts", import.meta.url)),
        "--base",
        base,
        "--enforce-approval",
      ],
    }).output();
    assert(!result.success);
    const report = JSON.parse(new TextDecoder().decode(result.stdout));
    assertEquals(report.approval_missing, [commit]);
    await git("switch", "-qc", "side");
    await writeFile(join(root, "unrelated.txt"), "fixture\n");
    await git("add", ".");
    await git(
      "-c",
      "user.name=Fixture",
      "-c",
      "user.email=fixture@example.invalid",
      "commit",
      "-qm",
      "side",
    );
    await git("switch", "-q", "main");
    await git("merge", "--no-ff", "--no-commit", "side");
    await writeFile(rule, "// additional merge-result rule edit\n");
    await git("add", ".");
    await git(
      "-c",
      "user.name=Fixture",
      "-c",
      "user.email=fixture@example.invalid",
      "commit",
      "-qm",
      "merge result",
    );
    const merge = await git("rev-parse", "HEAD");
    const merged = await new Command(process.execPath, {
      cwd: root,
      args: [
        Bun.fileURLToPath(new URL("./check-failure-signals.ts", import.meta.url)),
        "--base",
        base,
        "--enforce-approval",
      ],
    }).output();
    assert(!merged.success);
    const mergeReport = JSON.parse(new TextDecoder().decode(merged.stdout));
    assert(
      mergeReport.approval_missing.includes(merge),
      "merge-only rule edit must be approval controlled",
    );
  } finally {
    await rm(root, { recursive: true, force: true });
  }
}, 30_000);

test("every packaged evaluator source is itself approval controlled", async () => {
  const { protectedRules, ruleChanged } = await import("./failure-signals-diff.ts");
  const flake = await readFile(new URL("../flake.nix", import.meta.url), "utf8");
  const begin = flake.indexOf("review-signal-checker-src =");
  const end = flake.indexOf("cowboy-controller-postInstall =", begin);
  assert(begin >= 0 && end > begin);
  const files = [...flake.slice(begin, end).matchAll(/\.\/(tools\/[a-zA-Z0-9_/.\-]+\.ts)/g)].map(
    (m) => m[1]!,
  );
  assert(files.length >= 8);
  for (const file of files)
    assert(protectedRules.has(file), `unprotected evaluator dependency: ${file}`);
  assert(
    ruleChanged("flake.nix", flake, flake.replace("--no-env-file", "--no-env-file --fixture")),
  );
  assert(!ruleChanged("flake.nix", flake, `${flake}\n# unrelated release note\n`));
});

test("closed approvals cannot authorize rule edits after their integration", async () => {
  const root = await mkdtemp(join(tmpdir(), "signal-closed-approval-"));
  try {
    const git = async (...args: string[]) => {
      const out = await new Command("git", { cwd: root, args }).output();
      assert(out.success, new TextDecoder().decode(out.stderr));
      return new TextDecoder().decode(out.stdout).trim();
    };
    const commit = async (message: string, ...trailers: string[]) => {
      await git("add", ".");
      await git(
        "-c",
        "user.name=Fixture",
        "-c",
        "user.email=fixture@example.invalid",
        "commit",
        "-qm",
        message,
        ...trailers.flatMap((trailer) => ["-m", trailer]),
      );
      return git("rev-parse", "HEAD");
    };
    await git("init", "-q", "-b", "main");
    await mkdir(join(root, "observability"));
    await mkdir(join(root, "tools"));
    await writeFile(
      join(root, "observability/signal-codes.toml"),
      `
schema = 1
ui_domains = ["signals"]
[projection]
reason = "error.type"
[codes."signals.unknown_code"]
level = "warning"
channel = "shared"
owner = "src/main.rs"
disposition = "fix"
description = "Unknown code"
fingerprint = []
fields = {}
`,
    );
    const rule = join(root, "tools/check-failure-signals.ts");
    await writeFile(rule, "// initial rule\n");
    await commit("base");
    const id = "chg-fixture";
    const pkg = join(root, "specs/changes", id);
    await mkdir(pkg, { recursive: true });
    const markdown = "# Approved fixture\n\nRepair req-fs8gmv.\n";
    await writeFile(join(pkg, "spec.md"), markdown);
    const governance = { id, kind: "bug", areas: ["observability"], targets: [], refs: [] };
    const digest =
      "sha256:" +
      createHash("sha256")
        .update("vasco-spec-v1\0")
        .update(JSON.stringify(governance))
        .update("\0")
        .update(markdown)
        .digest("hex");
    const blob = await git("hash-object", join(pkg, "spec.md"));
    await writeFile(
      join(pkg, "spec.ts"),
      `export default {
      id: "${id}", kind: "bug", areas: ["observability"], targets: [], refs: [],
      approved: { digest: "${digest}", blob: "${blob}", by: "fixture", at: "2026-01-01T00:00:00Z" }
    };`,
    );
    const approved = await commit("approval checkpoint");
    const trailer = `Signal-Approval: ${id}@${digest}\nVasco-Sync: req-fs8gmv`;
    const report = async (base: string) => {
      const result = await new Command(process.execPath, {
        cwd: root,
        args: [
          Bun.fileURLToPath(new URL("./check-failure-signals.ts", import.meta.url)),
          "--base",
          base,
          "--enforce-approval",
        ],
      }).output();
      return {
        success: result.success,
        missing: JSON.parse(new TextDecoder().decode(result.stdout)).approval_missing,
      };
    };
    await writeFile(rule, "// approved repair\n");
    await commit("approved rule", trailer);
    assertEquals(await report(approved), { success: true, missing: [] });
    await rm(pkg, { recursive: true, force: true });
    const closed = await commit("close fixture", `Vasco-Closed: ${id}`);
    await writeFile(rule, "// later rule change\n");
    const later = await commit("later unrelated edit", trailer);
    // Same integration still carries its approved checkpoint and closure.
    assertEquals(await report(approved), { success: true, missing: [] });
    // Once integrated, the historical closure is not a new approval.
    assertEquals(await report(closed), { success: false, missing: [later] });
  } finally {
    await rm(root, { recursive: true, force: true });
  }
});

test("routed evaluator reads the explicit review root from a separate launch directory", async () => {
  // The evaluator reads every directory above the root. A CI job may pass
  // through those above its TMPDIR, but not read them.
  const temp = await mkdtemp("/tmp/signal-review-root-");
  try {
    const root = join(temp, "review-root");
    const cwd = join(temp, "package");
    await mkdir(join(root, "observability"), { recursive: true });
    await mkdir(join(root, "src"));
    await mkdir(cwd);
    await writeFile(
      join(root, "observability/signal-codes.toml"),
      `
schema = 1
ui_domains = ["network", "signals"]
[projection]
reason = "error.type"
[codes."network.failed"]
level = "warning"
channel = "ui"
owner = "src/main.rs"
disposition = "fix"
description = "Fixture failure"
fingerprint = []
fields = {}
[codes."signals.unknown_code"]
level = "warning"
channel = "shared"
owner = "src/main.rs"
disposition = "fix"
description = "Unknown code"
fingerprint = []
fields = { submitted_code = "string" }
`,
    );
    const source = join(root, "src/main.rs");
    await writeFile(
      source,
      'fn f() { tracing::warn!(event_name=SignalCode::NetworkFailed.as_str(), "fixture"); }',
    );
    const git = async (...args: string[]) => {
      const out = await new Command("git", { cwd: root, args }).output();
      assert(out.success, new TextDecoder().decode(out.stderr));
      return new TextDecoder().decode(out.stdout).trim();
    };
    await git("init", "-q", "-b", "main");
    await git("add", ".");
    await git(
      "-c",
      "user.name=Fixture",
      "-c",
      "user.email=fixture@example.invalid",
      "commit",
      "-qm",
      "base",
    );
    const base = await git("rev-parse", "HEAD");
    await writeFile(source, "fn f() {}\n");
    const result = await new Command(process.execPath, {
      cwd,
      args: [
        "run",
        "--no-install",
        "--no-env-file",
        "--no-macros",
        "--no-addons",
        Bun.fileURLToPath(new URL("./review-signal-risk.ts", import.meta.url)),
        base,
        root,
      ],
      clearEnv: true,
      env: { PATH: process.env.PATH ?? "" },
    }).output();
    assert(result.success, new TextDecoder().decode(result.stderr));
    const report = JSON.parse(new TextDecoder().decode(result.stdout));
    assertEquals(report.kinds, ["emit_site_removed"]);
    assertEquals(report.reduction_count, 1);
  } finally {
    await rm(temp, { recursive: true, force: true });
  }
});

test("tree check rejects a declared code retained only by a reader", async () => {
  const root = await mkdtemp(join(tmpdir(), "signal-unused-"));
  try {
    const { generateRust, generateTypeScript } = await import("./generate-signal-codes.ts");
    const paths = ["observability", "src", "tools", "components/signal-codes/src", "web/src"];
    for (const path of paths) await mkdir(join(root, path), { recursive: true });
    const toml = `
schema=1
ui_domains=["network","signals"]
[projection]
reason="error.type"
[codes."network.failed"]
level="warning"
channel="ui"
owner="src/main.rs"
disposition="fix"
description="Fixture failure"
fingerprint=[]
fields={}
[codes."signals.unknown_code"]
level="warning"
channel="shared"
owner="src/main.rs"
disposition="fix"
description="Unknown code"
fingerprint=[]
fields={submitted_code="string"}
`;
    const fixture = parseRegistry(toml);
    await writeFile(join(root, "observability/signal-codes.toml"), toml);
    await writeFile(join(root, "components/signal-codes/src/codes.rs"), generateRust(fixture));
    await writeFile(join(root, "web/src/signalCodes.generated.ts"), generateTypeScript(fixture));
    await writeFile(join(root, "tools/failure-signals-baseline.json"), "{}\n");
    await writeFile(
      join(root, "src/main.rs"),
      `
fn reader() { let code = SignalCode::NetworkFailed; }
fn produce() { tracing::warn!(event_name=SignalCode::SignalsUnknownCode.as_str(),"fixture"); }
`,
    );
    const result = await new Command(process.execPath, {
      cwd: root,
      args: [Bun.fileURLToPath(new URL("./check-failure-signals.ts", import.meta.url))],
    }).output();
    assert(!result.success);
    assert(new TextDecoder().decode(result.stderr).includes("network.failed: declared but unused"));
  } finally {
    await rm(root, { recursive: true, force: true });
  }
});
