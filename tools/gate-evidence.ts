// One intact serial check-compact invocation is the unit of reuse. Never splice
// logs, infer a pass from a summary alone or accept a web-only baseline.
import { createHash } from "node:crypto";
import { isDeepStrictEqual } from "node:util";

export function digest(data: string | Uint8Array): string {
  return createHash("sha256").update(data).digest("hex");
}

function requireEvidence(ok: unknown, reason: string): asserts ok {
  if (!ok) throw new Error(reason);
}

const serial = [
  "test-graph-build",
  "provider-antigravity-check",
  "claude-remote-scripts",
  "test-rust-slices-build",
  "clippy",
  "release-sources-check",
  "zed-check",
  "provider-runtime-scripts",
  "test-web",
  "build-web",
  "claude-remote-relay",
  "antigravity-remote-relay",
  "session-rules-check",
  "provider-build-check",
];
const lanes = [
  ...serial.map((name) => name + " (serial)"),
  ...["gate-audits", "test-rust-clock"].map((name) => name + " (background, exit 0)"),
  ...["code-adapter", "idle-sessions", "test-postgres", "logs-conformance"].map(
    (name) => name + " (post, exit 0)",
  ),
].sort();
const suites = ["zed", "oracle", "sources", "composition", "main", "machine", "clock"] as const;

function nextest(log: string) {
  const sections = log.split(/^ Nextest run ID /m).slice(1);
  requireEvidence(sections.length === suites.length, "missing or extra nextest invocation");
  const lists: Record<string, string[]> = {};
  const selections: string[] = [];
  for (const [i, name] of suites.entries()) {
    const section = sections[i];
    const starts = [...section.matchAll(/^    Starting (\d+) tests? across (.+)$/gm)];
    const summaries = [
      ...section.matchAll(
        /^ +Summary \[ *[\d.]+s\] (\d+) tests? run: (\d+) passed(?: \(\d+ slow\))?, (\d+) skipped$/gm,
      ),
    ];
    requireEvidence(
      starts.length === 1 &&
        summaries.length === 1 &&
        /^[\da-f-]+ with nextest profile: default\n/.test(section),
      name + " incomplete",
    );
    const n = Number(starts[0][1]);
    const summary = summaries[0];
    const cases = [...section.matchAll(/^ +PASS \[ *[\d.]+s\] \( *(\d+)\/(\d+)\) (\S+ .+)$/gm)];
    requireEvidence(
      n > 0 && Number(summary[1]) === n && Number(summary[2]) === n && cases.length === n,
      name + " count mismatch",
    );
    const numbers = new Set<number>();
    for (const test of cases) {
      const ordinal = Number(test[1]);
      requireEvidence(
        test.index > starts[0].index &&
          test.index < summary.index &&
          Number(test[2]) === n &&
          ordinal >= 1 &&
          ordinal <= n &&
          !numbers.has(ordinal),
        name + " invalid ordinal",
      );
      numbers.add(ordinal);
    }
    lists[name] = cases.map((m) => m[3]).sort();
    requireEvidence(new Set(lists[name]).size === n, name + " duplicate test");
    selections.push(name + " " + starts[0][0].trim() + "; skipped " + summary[3]);
  }
  const all = [...lists.main, ...lists.clock];
  const halves = [
    ...log.matchAll(/^test halves: (\d+) \+ (\d+) = (\d+) tests, each in exactly one half$/gm),
  ];
  requireEvidence(
    halves.length === 1 &&
      Number(halves[0][1]) === lists.clock.length &&
      Number(halves[0][2]) === lists.main.length &&
      Number(halves[0][3]) === all.length &&
      new Set(all).size === all.length,
    "test halves mismatch",
  );
  return { lists, selections };
}

function checkedList(log: string, pattern: RegExp, summary: RegExp, name: string) {
  const ids = [...log.matchAll(pattern)].map((m) => m[1]).sort();
  const counts = [...log.matchAll(summary)].map((m) => Number(m[1]));
  requireEvidence(
    ids.length > 0 && ids.length === counts.reduce((a, b) => a + b, 0),
    name + " count mismatch",
  );
  return { ids, counts };
}

// unittest reports dots. Reconstruct its fixed discovery list from the exact
// checked-out source. Unsupported discovery or differing counts fail closed.
export function pythonList(log: string, read: (file: string) => string) {
  const modules = [
    ...log.matchAll(
      /^python3 -m unittest discover -s tools -p '?(\w+\.py)'?$|^==> (idle-sessions) \(post, exit 0\)$/gm,
    ),
  ];
  const results = [...log.matchAll(/^Ran (\d+) tests? in [\d.]+s\n\nOK(?: \(skipped=(\d+)\))?$/gm)];
  requireEvidence(
    modules.length === 8 && results.length === modules.length,
    "missing Python suites",
  );
  const ids: string[] = [];
  const skips: string[] = [];
  const idle = [
    ...read("justfile").matchAll(
      /^ +run_post idle-sessions python3 -m unittest discover -s tools -p (\w+\.py)$/gm,
    ),
  ];
  requireEvidence(idle.length === 1, "missing or ambiguous idle test recipe");
  for (const [i, m] of modules.entries()) {
    const file = m[1] ?? idle[0][1];
    const source = read("tools/" + file);
    requireEvidence(!/^def load_tests\b/m.test(source), "dynamic Python suite");
    let owner = "";
    const found: string[] = [];
    for (const line of source.split("\n")) {
      if (/^class /.test(line)) owner = /^class (\w+)\(unittest\.TestCase\):/.exec(line)?.[1] ?? "";
      const method = /^    (?:async )?def (test\w*)\(/.exec(line);
      if (method && owner) found.push(file + " " + owner + "." + method[1]);
    }
    requireEvidence(
      found.length > 0 &&
        Number(results[i][1]) === found.length &&
        results[i].index > m.index &&
        (!modules[i + 1] || results[i].index < modules[i + 1].index),
      file + " discovery mismatch",
    );
    ids.push(...found);
    skips.push(file + " " + (results[i][2] ?? "0"));
  }
  requireEvidence(new Set(ids).size === ids.length, "duplicate Python test");
  return { ids: ids.sort(), skips };
}

export function inventory(log: string, read: (file: string) => string) {
  const got = [...log.matchAll(/^==> (.+)$/gm)].map((m) => m[1]).sort();
  requireEvidence(isDeepStrictEqual(got, lanes), "gate lane mismatch");
  requireEvidence(
    !/^ *(?:FAIL |TIMEOUT |TRY |\(fail\) |✖ |test result: FAILED|[1-9]\d* fail$|ℹ (?:fail|cancelled) [1-9])/m.test(
      log,
    ),
    "failure or retry",
  );
  const bun = checkedList(
    log,
    /^\(pass\) (.+?)(?: \[[\d.]+(?:ms|s)\])?$/gm,
    /^ *(\d+) pass$/gm,
    "Bun",
  );
  const node = checkedList(log, /^ *✔ (.+) \([\d.]+ms\)$/gm, /^ℹ pass (\d+)$/gm, "Node");
  const rust = checkedList(
    log,
    /^test (.+) \.\.\. ok$/gm,
    /^test result: ok\. (\d+) passed; 0 failed;/gm,
    "libtest",
  );
  const ignored = [...log.matchAll(/^test (.+) \.\.\. ignored.*$/gm)].map((m) => m[1]).sort();
  const next = nextest(log);
  return { lanes: got, ...next, bun, node, rust, ignored, python: pythonList(log, read) };
}

export type GateFiles = {
  token: string;
  identity: string;
  completed: string;
  native: string;
  log: string;
  nativePath: string;
};

function validHash(value: unknown) {
  return typeof value === "string" && /^[a-f0-9]{64}$/.test(value);
}

// These are the only inputs admitted before entering the pinned shell.
// Nix then supplies the compiler flags. A matching pair of records cannot
// authorize a different launch policy.
function requireEnvironment(current: Record<string, unknown>) {
  const { environment, flags } = current as Record<string, Record<string, unknown>>;
  const keys =
    "HOME USER PATH TMPDIR XDG_RUNTIME_DIR XDG_CACHE_HOME SCCACHE_DIR SCCACHE_SERVER_PORT SCCACHE_IDLE_TIMEOUT SCCACHE_CACHE_SIZE CARGO_BUILD_BUILD_DIR CARGO_BUILD_JOBS RUST_TEST_THREADS".split(
      " ",
    );
  requireEvidence(
    environment && isDeepStrictEqual(Object.keys(environment).sort(), keys.sort()),
    "unexpected launch environment",
  );
  for (const key of keys) {
    const value = environment[key];
    requireEvidence(typeof value === "string" && value.length > 0, "missing launch value " + key);
  }
  requireEvidence(
    flags?.RUSTFLAGS === '-Z threads=8 --cfg curve25519_dalek_backend="serial"' &&
      flags.RUSTDOCFLAGS === "" &&
      flags.CARGO_BUILD_BUILD_DIR === environment.CARGO_BUILD_BUILD_DIR &&
      flags.CARGO_BUILD_JOBS === "4" &&
      environment.CARGO_BUILD_JOBS === "4" &&
      flags.RUST_TEST_THREADS === "4" &&
      environment.RUST_TEST_THREADS === "4",
    "unexpected dev shell flags or concurrency",
  );
}

function requireIdentity(current: Record<string, unknown>) {
  requireEnvironment(current);
  requireEvidence(current.umask === 0o022, "unexpected gate file creation mask");
  const { tools, inputs, flags } = current as Record<string, Record<string, unknown>>;
  requireEvidence(
    validHash(current.capture) && validHash(current.privateNames),
    "missing runner or names evidence",
  );
  for (const name of "rustc cargo cargo-nextest bun node just sccache nix python3".split(" ")) {
    const tool = tools?.[name];
    requireEvidence(
      Array.isArray(tool) &&
        tool.length === 2 &&
        typeof tool[0] === "string" &&
        tool[0].startsWith("/nix/store/") &&
        validHash(tool[1]),
      "missing pinned " + name,
    );
  }
  for (const name of "flake.nix flake.lock Cargo.lock bun.lock justfile .config/nextest.toml tools/gate-scope.ts tools/gate-memory.sh".split(
    " ",
  )) {
    requireEvidence(validHash(inputs?.[name]), "missing input " + name);
  }
  for (const name of "RUSTFLAGS RUSTDOCFLAGS RUST_TEST_THREADS CARGO_BUILD_JOBS CARGO_BUILD_BUILD_DIR MATRIX_BUN_VERSION MATRIX_NODE_VERSION".split(
    " ",
  )) {
    requireEvidence(typeof flags?.[name] === "string", "missing setting " + name);
  }
}

export function binding(files: GateFiles) {
  const { token, identity, completed, native, log, nativePath } = files;
  const current = JSON.parse(identity);
  requireIdentity(current);
  const record = JSON.parse(completed);
  const receipt = JSON.parse(native);
  requireEvidence(
    /^[a-f0-9]{32}:[a-f0-9]{64}$/.test(token) && token === record.run + ":" + digest(completed),
    "untrusted run",
  );
  requireEvidence(
    record.exit === 0 && record.log === digest(log) && record.native === digest(native),
    "gate evidence changed",
  );
  requireEvidence(
    isDeepStrictEqual(current, record.identity) &&
      isDeepStrictEqual(current.command, ["just", "verify"]),
    "wrong toolchain, settings or tree",
  );
  const { commit, tree } = current;
  requireEvidence(
    [commit, tree].every((v) => typeof v === "string" && /^[0-9a-f]{40}$/.test(v)) &&
      receipt.gate === "full" &&
      receipt.result === "passed" &&
      receipt.commit === commit &&
      receipt.tree === tree,
    "wrong native receipt",
  );
  const at = Date.parse(receipt.at);
  requireEvidence(
    Number.isSafeInteger(record.started) &&
      Number.isSafeInteger(record.ended) &&
      record.started <= at &&
      at <= record.ended,
    "stale native receipt",
  );
  const start =
    "GATE START: full gate of " +
    commit +
    " " +
    tree +
    " (not asked for web-only); nothing skipped";
  const end =
    "GATE END: full gate passed, " +
    commit +
    " " +
    tree +
    "; recorded in " +
    nativePath +
    "; nothing skipped";
  requireEvidence(
    log.indexOf(start) < log.indexOf(end) &&
      isDeepStrictEqual(log.match(/^GATE (START|END):.*$/gm), [start, end]),
    "missing full gate boundary",
  );
  requireEvidence(
    log.includes("addresses in documents: ok; private names: ok (") &&
      !log.includes("private names: SKIPPED"),
    "missing names check",
  );
  const settings = log.match(/^gate: .+$/gm);
  requireEvidence(
    isDeepStrictEqual(settings, [
      "gate: Cargo jobs=3, exclusive runtime and store compiles",
      "gate: 12 CPUs, 20480 MiB, 0 shared compile tokens, serial=1",
      "gate: serialized build lanes at 20480 MiB (0 tokens)",
    ]),
    "gate resource settings changed",
  );
  return { receipt, identity: current, token, settings };
}
