import { test } from "bun:test";
import { assertEquals, assertThrows, assertNotEquals } from "./test-assert.ts";
import { binding, digest, inventory, type GateFiles } from "./gate-evidence.ts";

const commit = "a".repeat(40);
const tree = "b".repeat(40);
const run = "c".repeat(32);
const nativePath = "/state/matrix-gate/full/" + commit + ".json";
const at = Date.UTC(2026, 11, 1);
const identity = JSON.stringify({
  command: ["just", "verify"],
  umask: 0o022,
  environment: {
    HOME: "/home/test",
    USER: "test",
    PATH: "/bin",
    TMPDIR: "/tmp",
    XDG_RUNTIME_DIR: "/run/test",
    XDG_CACHE_HOME: "/home/test/.cache",
    SCCACHE_DIR: "/cache",
    SCCACHE_SERVER_PORT: "4226",
    SCCACHE_IDLE_TIMEOUT: "0",
    SCCACHE_CACHE_SIZE: "30G",
    CARGO_BUILD_BUILD_DIR: "/build",
    CARGO_BUILD_JOBS: "4",
    RUST_TEST_THREADS: "4",
  },
  commit,
  tree,
  tools: Object.fromEntries(
    "rustc cargo cargo-nextest bun node just sccache nix python3"
      .split(" ")
      .map((name) => [name, ["/nix/store/tool/bin/" + name, digest(name)]]),
  ),
  inputs: Object.fromEntries(
    "flake.nix flake.lock Cargo.lock bun.lock justfile .config/nextest.toml tools/gate-scope.ts tools/gate-memory.sh"
      .split(" ")
      .map((name) => [name, digest(name)]),
  ),
  flags: {
    RUSTFLAGS: '-Z threads=8 --cfg curve25519_dalek_backend="serial"',
    RUSTDOCFLAGS: "",
    RUST_TEST_THREADS: "4",
    CARGO_BUILD_JOBS: "4",
    CARGO_BUILD_BUILD_DIR: "/build",
    MATRIX_BUN_VERSION: "sample",
    MATRIX_NODE_VERSION: "sample",
  },
  capture: digest("capture"),
  privateNames: digest("names"),
});
const native = JSON.stringify({
  gate: "full",
  result: "passed",
  commit,
  tree,
  at: new Date(at).toISOString(),
});
const start =
  "GATE START: full gate of " + commit + " " + tree + " (not asked for web-only); nothing skipped";
const end =
  "GATE END: full gate passed, " +
  commit +
  " " +
  tree +
  "; recorded in " +
  nativePath +
  "; nothing skipped";
const log = [
  start,
  "gate: Cargo jobs=3, exclusive runtime and store compiles",
  "gate: 12 CPUs, 20480 MiB, 0 shared compile tokens, serial=1",
  "addresses in documents: ok; private names: ok (1 files with allowances)",
  "gate: serialized build lanes at 20480 MiB (0 tokens)",
  end,
].join("\n");

function files(output = log, receipt = native, status = 0, current = identity): GateFiles {
  const completed = JSON.stringify({
    run,
    identity: JSON.parse(current),
    started: at - 1,
    ended: at + 1,
    exit: status,
    log: digest(output),
    native: digest(receipt),
  });
  return {
    completed,
    log: output,
    identity: current,
    native: receipt,
    nativePath,
    token: run + ":" + digest(completed),
  };
}

test("the independently retained token pins the complete run, native receipt and log", () => {
  const f = files();
  assertEquals(binding(f).receipt.commit, commit);
  for (const key of Object.keys(f) as (keyof GateFiles)[]) {
    assertThrows(() => binding({ ...f, [key]: "" }));
  }
  for (const field of ["completed", "native", "log", "token", "nativePath"] as const) {
    assertThrows(() => binding({ ...f, [field]: f[field] + " " }));
  }
  assertThrows(() => binding(files(log, native, 1)));
  assertThrows(() => binding({ ...f, token: files(log + " altered").token }));
});

test("a different tree, commit, toolchain, flags or command cannot consume a pass", () => {
  for (const [from, to] of [
    [commit, tree],
    [tree, commit],
    [digest("rustc"), digest("other compiler")],
    ["sample", "changed"],
    ["verify", "test-web"],
  ]) {
    assertThrows(() => binding({ ...files(), identity: identity.replace(from, to) }));
  }
  for (const bad of [
    native.replace(commit, tree),
    native.replace(tree, commit),
    native.replace("full", "web-only"),
    native.replace("passed", "failed"),
    native.replace("2026", "2025"),
  ]) {
    assertThrows(() => binding(files(log, bad)));
  }
});

test("the full gate must finish once with its intended settings and private checks", () => {
  for (const bad of [
    log.replace(start, ""),
    log.replace(end, ""),
    log.replace("full", "web-only"),
    log + "\n" + end,
    log.replace("jobs=3", "jobs=1"),
    log.replace("private names: ok", "private names: SKIPPED"),
  ]) {
    assertThrows(() => binding(files(bad)));
  }
});

function sample() {
  const lines = [
    ..."test-graph-build provider-antigravity-check claude-remote-scripts test-rust-slices-build clippy release-sources-check zed-check provider-runtime-scripts test-web build-web claude-remote-relay antigravity-remote-relay session-rules-check provider-build-check"
      .split(" ")
      .map((n) => "==> " + n + " (serial)"),
    ...["gate-audits", "test-rust-clock"].map((n) => "==> " + n + " (background, exit 0)"),
    ...["code-adapter", "logs-conformance"].map((n) => "==> " + n + " (post, exit 0)"),
    "(pass) button [0.12ms]",
    " 1 pass",
    "✔ session (0.25ms)",
    "ℹ pass 1",
    "test foo ... ok",
    "test result: ok. 1 passed; 0 failed;",
  ];
  for (let i = 0; i < 8; i++) {
    lines.push(
      i === 7
        ? "==> idle-sessions (post, exit 0)"
        : "python3 -m unittest discover -s tools -p sample" + i + ".py",
      "Ran 1 test in 0.001s",
      "",
      "OK",
    );
  }
  lines.push("test halves: 1 + 1 = 2 tests, each in exactly one half");
  for (let i = 0; i < 7; i++)
    lines.push(
      " Nextest run ID " + i + " with nextest profile: default",
      "    Starting 1 test across 1 binary",
      "        PASS [ 0.543s] (1/1) pkg test_" + i,
      "     Summary [ 0.55s] 1 test run: 1 passed, 0 skipped",
    );
  return lines.join("\n");
}
const read = (path = "") =>
  path === "justfile"
    ? "  run_post idle-sessions python3 -m unittest discover -s tools -p idle_test.py"
    : "class Suite(unittest.TestCase):\n    def test_one(self): pass";

test("timings can change but suite membership, including repeats across suites, matters", () => {
  const text = sample();
  const original = inventory(text, read);
  assertEquals(original.python.ids.includes("idle_test.py Suite.test_one"), true);
  assertEquals(original.lists.clock, ["pkg test_6"]);
  assertEquals(
    inventory(text.replaceAll("0.543", "3.456").replace("0.12ms", "1.20s"), read),
    original,
  );
  assertNotEquals(inventory(text.replace("test_0", "different"), read), original);
});

test("missing parts, retries, duplicates and incomplete test output fail closed", () => {
  const text = sample();
  for (const [from, to] of [
    ["==> clippy (serial)", ""],
    ["idle-sessions (post, exit 0)", "idle-sessions (post, exit 1)"],
    ["test_6", "test_4"],
    ["1 + 1 = 2", "1 + 1 = 3"],
    ["PASS [", "TRY ["],
    ["✔ session", "✖ session (1ms)\nℹ fail 1\n✔ session"],
    ["1 passed,", "0 passed,"],
    ["(1/1)", "(2/2)"],
    ["(pass) button", ""],
    ["✔ session", ""],
    ["test foo ... ok", ""],
    ["Ran 1 test", "Ran 2 tests"],
    [" Nextest run ID 0", "missing"],
    ["    Starting 1 test", "    Starting 2 tests"],
  ]) {
    assertThrows(() => inventory(text.replace(from, to), read));
  }
  assertThrows(() => inventory(text, (path) => read(path) + "\ndef load_tests(): pass"));
  assertThrows(() => inventory(text, (path) => read(path) + "\n" + read(path)));
  assertThrows(() => inventory(text, () => ""));
});

test("even matching records need complete toolchain and input evidence", () => {
  for (const key of [
    "tools",
    "inputs",
    "flags",
    "privateNames",
    "capture",
    "umask",
    "environment",
  ]) {
    const current = JSON.parse(identity);
    delete current[key];
    assertThrows(() => binding(files(log, native, 0, JSON.stringify(current))));
  }
  assertThrows(() => binding(files(log, native, 0, identity.replace(digest("bun"), ""))));
});

test("matching records cannot authorize caller overrides or weakened Rust lints", () => {
  for (const key of [
    "CARGO_ENCODED_RUSTFLAGS",
    "CARGO_BUILD_RUSTFLAGS",
    "MATRIX_PLUGIN_PACK_BIN",
    "NODE_OPTIONS",
    "BUN_OPTIONS",
    "RUSTFLAGS",
    "NEW_SETTING",
  ]) {
    const id = JSON.parse(identity);
    id.environment[key] = "override";
    assertThrows(() => binding(files(log, native, 0, JSON.stringify(id))));
  }
  const id = JSON.parse(identity);
  id.flags.RUSTFLAGS += " --cap-lints=warn";
  assertThrows(() => binding(files(log, native, 0, JSON.stringify(id))));
  const missing = JSON.parse(identity);
  delete missing.environment.PATH;
  assertThrows(() => binding(files(log, native, 0, JSON.stringify(missing))));
});

test("the full gate requires exactly the three remaining post lanes", () => {
  const text = sample();
  const post = inventory(text, read).lanes.filter((line) => line.includes("(post,"));
  assertEquals(post, [
    "code-adapter (post, exit 0)",
    "idle-sessions (post, exit 0)",
    "logs-conformance (post, exit 0)",
  ]);
  for (const lane of post) {
    assertThrows(() => inventory(text.replace("==> " + lane, ""), read));
    assertThrows(() => inventory(text + "\n==> " + lane, read));
  }
  assertThrows(() => inventory(text + "\n==> test-postgres (post, exit 0)", read));
});
