import { afterEach, test } from "bun:test";
import assert from "node:assert/strict";
import {
  chmodSync,
  existsSync,
  mkdirSync,
  mkdtempSync,
  readFileSync,
  rmSync,
  symlinkSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { baselineProblem, gateScope, record, recordFolder } from "./gate-scope.ts";

const made: string[] = [];
afterEach(() => {
  for (const dir of made.splice(0)) rmSync(dir, { recursive: true, force: true });
});

const START: Record<string, string> = {
  "Cargo.toml": "[workspace]\n",
  "flake.nix": "{ a = ./web/src/shipped.ts; }\n",
  "src/protocol_contract.rs": 'const A: &str = include_str!("../web/src/protocol.ts");\n',
  "components/signal-codes/src/codes.rs": 'owner: "web/src/App.tsx"\n',
  "observability/signal-codes.toml": 'owner = "web/src/App.tsx"\n',
  "web/package.json": "{}\n",
  "web/src/App.tsx": "app\n",
  "web/src/Old.tsx": "a file that is long enough to be found again when it moves\n",
  "web/src/protocol.ts": "protocol\n",
  "web/src/protocol.fixtures.generated.ts": "fixtures\n",
  "web/src/shipped.ts": "shipped\n",
  "stories/bun.lock": "lock\n",
  "stories/src/a.tsx": "story\n",
  "tests/visual/app.ts": "visual\n",
  "ops/namespace-baseline.jsonl":
    '["W2-client","web/src/App.tsx",{"x":1}]\n["W1","src/lib.rs",{"x":1}]\n',
  // `check-gate` sources it.
  "tools/gate-memory.sh": readFileSync(join(import.meta.dir, "gate-memory.sh"), "utf8"),
  "tools/gate-parts.sh": readFileSync(join(import.meta.dir, "gate-parts.sh"), "utf8"),
};

function repository(more: Record<string, string> = {}) {
  const dir = mkdtempSync(join(tmpdir(), "gate-scope-"));
  made.push(dir);
  const root = join(dir, "tree");
  mkdirSync(root);
  const git = (...args: string[]) => {
    const run = Bun.spawnSync(["git", ...args], {
      cwd: root,
      env: {
        ...process.env,
        GIT_CONFIG_GLOBAL: "/dev/null",
        GIT_CONFIG_SYSTEM: "/dev/null",
        GIT_AUTHOR_NAME: "t",
        GIT_AUTHOR_EMAIL: "t@example.invalid",
        GIT_COMMITTER_NAME: "t",
        GIT_COMMITTER_EMAIL: "t@example.invalid",
      },
    });
    assert.equal(run.exitCode, 0, run.stderr.toString());
    return run.stdout.toString().trim();
  };
  const write = (path: string, text: string) => {
    mkdirSync(dirname(join(root, path)), { recursive: true });
    writeFileSync(join(root, path), text);
  };
  const commit = () => {
    git("add", "-A");
    git("commit", "-qm", "change");
    return git("rev-parse", "HEAD");
  };
  git("init", "-q");
  for (const [path, text] of Object.entries({ ...START, ...more })) write(path, text);
  const base = commit();
  const state = join(dir, "state");
  const folder = recordFolder({ XDG_STATE_HOME: state });
  const file = (id: string) => join(folder, `${id}.json`);
  /** What a passed full gate of the commit that is checked out does. */
  const full = () =>
    record(
      root,
      folder,
      ...(git("rev-parse", "HEAD", "HEAD^{tree}").split("\n") as [string, string]),
    );
  full();
  return { root, git, write, commit, base, dir, state, folder, file, full };
}

type Repository = ReturnType<typeof repository>;

function after(change: (r: Repository) => void, more = {}): string {
  const r = repository(more);
  change(r);
  r.commit();
  const answer = gateScope(r.root, r.folder);
  return answer === `web-only ${r.base}` ? "web-only" : answer;
}

test("client files alone are web-only", () => {
  assert.equal(
    after((r) => {
      r.write("web/src/App.tsx", "new\n"); // the signal table names it as an owner
      r.write("web/src/New.test.tsx", "new\n");
      r.write("stories/src/a.tsx", "new\n");
      r.write("tests/visual/baselines/a.png", "new\n");
    }),
    "web-only",
  );
  assert.equal(
    after((r) => r.git("rm", "-q", "web/src/Old.tsx")),
    "web-only",
  );
  assert.equal(
    after((r) => r.git("mv", "web/src/Old.tsx", "web/src/B.tsx")),
    "web-only",
  );
});

test("a renamed file counts at both of its places", () => {
  const out = after((r) => r.git("mv", "web/src/Old.tsx", "components/Old.tsx"));
  assert.match(out, /^full: components\/Old\.tsx/);
  const into = after((r) => r.git("mv", "components/a/old.ts", "web/src/old.ts"), {
    "components/a/old.ts": "a file that is long enough to be found again when it moves\n",
  });
  assert.match(into, /^full: components\/a\/old\.ts/);
});

test("a deleted file outside the client is a full gate", () => {
  assert.match(
    after((r) => r.git("rm", "-q", "Cargo.toml")),
    /^full: Cargo\.toml/,
  );
  assert.match(
    after((r) => r.git("rm", "-q", "web/src/protocol.ts")),
    /^full: /,
  );
});

test("files that Rust, Nix or a generator uses are a full gate", () => {
  for (const path of [
    "web/src/protocol.ts",
    "web/src/protocol.fixtures.generated.ts",
    "web/src/shipped.ts",
    "web/package.json",
    "web/index.html",
    "web/src/data.json",
    "web/src/noextension",
    "web/srcs/a.ts",
    "stories/bun.lock",
    "stories/package.json",
    "tests/session_deletion_releases.rs",
    "bun.lock",
    "justfile",
    "tools/gate-scope.ts",
    "tools/gate-scope_test.ts",
    "ops/check-anything",
    "contracts/client-resource-budgets.json",
    "web/src/signalCodes.generated.ts",
  ]) {
    const answer = after((r) => {
      r.write("web/src/App.tsx", "new\n");
      r.write(path, "new\n");
    });
    assert.match(answer, /^full: /, path);
  }
});

test("a client file that Rust compiles in and this script does not know is a full gate", () => {
  const reader = { "src/new.rs": 'const A: &[u8] = include_bytes!("../web/src/x.css");\n' };
  assert.match(
    after((r) => r.write("web/src/App.tsx", "new\n"), reader),
    /^full: src\/new\.rs compiles in/,
  );
  assert.match(
    after((r) => r.write("web/src/x.css", "new\n"), reader),
    /^full: src\/new\.rs names/,
  );
});

test("links and programs are a full gate", () => {
  assert.match(
    after((r) => symlinkSync("../../Cargo.toml", join(r.root, "web/src/l.ts"))),
    /no plain file/,
  );
  assert.match(
    after((r) => chmodSync(join(r.root, "web/src/App.tsx"), 0o755)),
    /no plain file/,
  );
});

test("the namespace list may change for client files only", () => {
  const list = "ops/namespace-baseline.jsonl";
  const more = '["W2-client","web/src/B.tsx",{"x":1}]\n';
  assert.equal(
    after((r) => r.write(list, START[list] + more)),
    "web-only",
  );
  const rust = '["W1","src/b.rs",{"x":1}]\n';
  assert.match(
    after((r) => r.write(list, START[list] + rust)),
    /something else/,
  );
  assert.match(
    after((r) => r.git("rm", "-q", list)),
    /^full: /,
  );
  assert.match(baselineProblem("[]\n", "") ?? "", /something else/);
  assert.match(baselineProblem("", "not json\n") ?? "", /no entry/);
});

test("a file that calls itself generated or copied is a full gate, before and after", () => {
  const mark = "// @generated by tools/make.ts\nexport const a = 1;\n";
  const copied = "// from elsewhere\n// DO NOT EDIT by hand\n";
  for (const text of [mark, copied]) {
    const own = { "web/src/made.ts": text };
    assert.match(
      after((r) => r.write("web/src/made.ts", "new\n"), own),
      /says that it is/,
    );
    assert.match(
      after((r) => r.git("rm", "-q", "web/src/made.ts"), own),
      /says that it is/,
    );
    assert.match(
      after((r) => r.write("web/src/made.ts", text)),
      /says that it is/,
    );
  }
});

test("without a record of a full gate in its history it is a full gate", () => {
  const r = repository();
  r.write("web/src/App.tsx", "new\n");
  const head = r.commit();
  const tree = r.git("rev-parse", `${r.base}^{tree}`);
  const good = { gate: "full", result: "passed", commit: r.base, tree };
  const answer = (value: unknown) => {
    writeFileSync(r.file(r.base), JSON.stringify(value));
    return gateScope(r.root, r.folder);
  };
  assert.equal(answer(good), `web-only ${r.base}`);
  for (const value of [
    null,
    {},
    { ...good, gate: "web-only" },
    { ...good, result: "failed" },
    { ...good, commit: head },
    { ...good, tree: head },
    { ...good, tree: undefined },
  ]) {
    assert.match(answer(value), /^full: the record of/);
  }
  writeFileSync(r.file(r.base), '{"gate":"full"');
  assert.match(gateScope(r.root, r.folder), /^full: .* no JSON/);
  rmSync(r.file(r.base));
  assert.match(gateScope(r.root, r.folder), /^full: no commit in the history/);
  assert.match(gateScope(r.root, join(r.dir, "missing")), /^full: no commit in the history/);
  assert.match(gateScope(r.dir, r.folder), /^full: git/);
  assert.throws(() => recordFolder({ XDG_STATE_HOME: "here" }), /absolute/);
});

test("a full gate on another branch does not count", () => {
  const r = repository();
  const main = r.git("rev-parse", "--abbrev-ref", "HEAD");
  rmSync(r.file(r.base));
  r.git("checkout", "-qb", "other");
  r.write("web/src/App.tsx", "other\n");
  r.commit();
  r.full();
  r.git("checkout", "-q", main);
  r.write("web/src/App.tsx", "new\n");
  r.commit();
  assert.match(gateScope(r.root, r.folder), /^full: no commit in the history/);
});

test("a tree with changes is a full gate and is not recorded", () => {
  const r = repository();
  r.write("web/src/App.tsx", "new\n");
  const head = r.commit();
  const tree = r.git("rev-parse", "HEAD^{tree}");
  for (const path of ["untracked.rs", "web/src/App.tsx"]) {
    r.write(path, "not committed\n");
    assert.match(gateScope(r.root, r.folder), /^full: .* not committed/);
    assert.throws(() => record(r.root, r.folder, head, tree), /not committed/);
    r.git("reset", "-q", "--hard");
    r.git("clean", "-qf");
  }
  assert.throws(() => record(r.root, r.folder, r.base, tree), /changed during the gate/);
  assert.equal(existsSync(r.file(head)), false);
});

test("several web releases in a row are judged together", () => {
  const r = repository();
  r.write("src/a.rs", "one\n");
  r.commit(); // never had a full gate
  r.write("web/src/App.tsx", "two\n");
  r.commit();
  assert.match(gateScope(r.root, r.folder), /^full: src\/a\.rs/);
  r.full();
  const full = r.git("rev-parse", "HEAD");
  for (const text of ["three\n", "four\n"]) {
    r.write("web/src/App.tsx", text);
    r.commit();
    assert.equal(gateScope(r.root, r.folder), `web-only ${full}`);
  }
});

// The body of `check-gate` as the justfile has it, with programs that only note
// how they were called.
async function gate(r: Repository, env: Record<string, string>) {
  const root = join(import.meta.dir, "..");
  const body = Bun.spawnSync(["just", "--dry-run", "check-gate"], { cwd: root, env: process.env });
  assert.equal(body.exitCode, 0, body.stderr.toString());
  const text = body.stderr.toString();
  const start = text.lastIndexOf("#!/usr/bin/env bash");
  assert.ok(start >= 0);
  const script = join(r.dir, "gate.sh");
  writeFileSync(script, text.slice(start));
  const [bin, scratch, calls] = ["bin", "scratch", "calls"].map((name) => join(r.dir, name)) as [
    string,
    string,
    string,
  ];
  mkdirSync(bin, { recursive: true });
  mkdirSync(scratch, { recursive: true });
  writeFileSync(calls, "");
  const programs: Record<string, string> = {
    just: `echo "just $*" >>"${calls}"; for name; do [ "$name" != "\${FAIL:-}" ] || { printf '%s\\n' "\${SAYS:-}"; exit 1; }; done; [ -z "\${TOUCH:-}" ] || echo x >"$TOUCH"`,
    cargo: `echo "cargo $*" >>"${calls}"`,
    // "-" is the memory monitor of a small slice, which stops with the gate.
    python3: `[ "$1" != - ] || exec sleep 600; echo "python3 $*" >>"${calls}"`,
    bash: `case "$1" in tools/gate-tmpdir.sh) echo "${scratch}";; tools/gate-cores.sh) echo 8;; tools/gate-*.test.sh) ;; *) exec "$REAL_BASH" "$@";; esac`,
    bun: `[ "$1" = tools/gate-scope.ts ] || exit 1; shift; exec "$REAL_BUN" "${join(root, "tools/gate-scope.ts")}" "$@"`,
  };
  const bash = Bun.which("bash") ?? "";
  for (const [name, line] of Object.entries(programs)) {
    writeFileSync(join(bin, name), `#!${bash}\n${line}\n`, { mode: 0o755 });
  }
  writeFileSync(join(r.dir, "group"), "0::/\n");
  writeFileSync(join(r.dir, "meminfo"), `MemTotal: ${env.MEMORY_GIB ?? 64}${"0".repeat(6)} kB\n`);
  const run = Bun.spawn([bash, script], {
    cwd: r.root,
    stdout: "pipe",
    stderr: "pipe",
    env: {
      PATH: `${bin}:${process.env.PATH}`,
      HOME: r.dir,
      XDG_STATE_HOME: r.state,
      REAL_BASH: bash,
      REAL_BUN: process.execPath,
      GATE_CGROUP_ROOT: r.dir,
      GATE_CGROUP_FILE: join(r.dir, "group"),
      GATE_MEMINFO: join(r.dir, "meminfo"),
      ...env,
    },
  });
  const [out, status] = [await new Response(run.stdout).text(), await run.exited];
  const lines = out.split("\n").filter((line) => /^GATE (START|END): /.test(line));
  assert.equal(lines.length, 2, out);
  assert.equal(out.trimEnd().split("\n").at(-1), lines[1]);
  const [head, tree] = r.git("rev-parse", "HEAD", "HEAD^{tree}").split("\n");
  return {
    status,
    out,
    start: lines[0] ?? "",
    end: lines[1] ?? "",
    called: readFileSync(calls, "utf8").trimEnd().split("\n").sort(),
    recorded: existsSync(r.file(head ?? "")),
    now: `${head} ${tree}`,
  };
}

const WEB = { MATRIX_GATE_WEB_ONLY: "1" };
const SKIPPED = "test-rust-main test-rust-clock machine-slice code-adapter";

test("the gate leaves out exactly the suites it names, and records only a full one", async () => {
  const r = repository();
  r.write("web/src/App.tsx", "new\n");
  r.commit();
  const web = await gate(r, WEB);
  assert.equal(web.status, 0);
  assert.equal(
    web.start,
    `GATE START: web-only gate of ${web.now}; NOT a full gate, compared with the full gate of ${r.base}; skipped: ${SKIPPED}`,
  );
  assert.equal(
    web.end,
    `GATE END: web-only gate passed, ${web.now}; NOT a full gate, compared with the full gate of ${r.base}; skipped: ${SKIPPED}`,
  );
  assert.equal(web.recorded, false);

  const full = await gate(r, {});
  assert.equal(full.status, 0);
  assert.equal(
    full.start,
    `GATE START: full gate of ${full.now} (not asked for web-only); nothing skipped`,
  );
  assert.match(full.end, /^GATE END: full gate passed, .*; recorded in .*; nothing skipped$/);
  assert.equal(full.recorded, true);
  assert.ok(full.called.includes("just control-plane-check"));
  assert.ok(full.called.includes("just test-support"));
  const left = full.called.filter((call) => !web.called.includes(call));
  assert.deepEqual(
    web.called.filter((call) => !full.called.includes(call)),
    [],
  );
  assert.equal(left.length, SKIPPED.split(" ").length, left.join("\n"));
  for (const name of ["test-rust-main", "test-rust-clock"]) {
    assert.ok(left.includes(`just ${name}`), name);
  }
  assert.equal(left.filter((call) => call.startsWith("cargo nextest run ")).length, 1);
  assert.equal(left.filter((call) => call.startsWith("cargo test ")).length, 1);
}, 60_000);

test("a gate that asks for web-only is full, and says why, for any other change", async () => {
  const r = repository();
  r.write("src/a.rs", "new\n");
  r.commit();
  const full = await gate(r, WEB);
  assert.match(full.start, /^GATE START: full gate of .* \(src\/a\.rs is outside/);
  assert.ok(full.called.includes("just test-rust-main"));
  assert.equal(full.recorded, true);
  r.write("web/src/App.tsx", "not committed\n");
  const dirty = await gate(r, WEB);
  assert.match(dirty.start, /^GATE START: full gate of a checkout with changes/);
  assert.match(dirty.end, /^GATE END: full gate passed, .*; not recorded; nothing skipped$/);
  assert.ok(dirty.called.includes("just test-rust-main"));
}, 60_000);

test("the parts together run what the full gate runs, and none is recorded", async () => {
  const PARTS = ["tests", "rust", "checks"];
  for (const size of [{}, { MEMORY_GIB: "20" }]) {
    const r = repository();
    r.write("src/a.rs", "new\n");
    r.commit();
    // `steps` may start fewer recipes at once, so compare the single ones.
    const single = (calls: string[]) =>
      calls.flatMap((call) =>
        call.startsWith("just ") ? call.split(" ").slice(1) : call === "" ? [] : [call],
      );
    const together: string[] = [];
    for (const part of PARTS) {
      const run = await gate(r, { ...size, MATRIX_GATE_PART: part });
      assert.equal(run.status, 0, run.out);
      assert.match(run.start, new RegExp(`^GATE START: part ${part} of the full gate of `));
      assert.match(run.end, new RegExp(`^GATE END: part-${part} gate passed, .*; NOT a full gate`));
      assert.equal(run.recorded, false, part);
      const calls = single(run.called);
      // No part may leave out the failure signals.
      assert.ok(calls.includes("failure-signals-check"), part);
      assert.ok(calls.includes("failure-signals-approval-check"), part);
      together.push(...calls);
    }
    const full = await gate(r, size);
    assert.equal(full.recorded, true);
    assert.deepEqual([...new Set(together)].sort(), [...new Set(single(full.called))].sort());
    for (const name of ["test-graph-build", "test-rust-main", "clippy", "test-web"]) {
      assert.equal(together.filter((call) => call === name).length, 1, name);
    }
    const failed = await gate(r, { ...size, MATRIX_GATE_PART: "tests", FAIL: "test-rust-main" });
    assert.equal(failed.status, 1);
  }
}, 120_000);

test("a gate on a small slice keeps its form, shows its lanes and stops its monitor", async () => {
  const r = repository();
  r.write("web/src/App.tsx", "new\n");
  r.commit();
  const small = { MEMORY_GIB: "20" };
  const web = await gate(r, { ...WEB, ...small });
  assert.equal(web.status, 0, web.out);
  assert.match(web.end, /^GATE END: web-only gate passed, /);
  assert.ok(!web.called.some((call) => /test-rust-(main|clock)/.test(call)));
  const failed = await gate(r, { ...small, FAIL: "test-rust-main" });
  assert.equal(failed.status, 1);
  assert.match(failed.out, /^gate: serialized build lanes at /m);
  // The list of failures, not the five slowest lanes: a quick lane may miss those.
  assert.match(failed.out, /^  lane test-rust-main \(exit 1\)$/m);
  assert.match(failed.end, /^GATE END: full gate failed \(1\), /);
}, 60_000);

test("a failed gate ends with the tests that failed and why, each once", async () => {
  const r = repository();
  const at = (log: string) =>
    log.slice(log.indexOf("GATE FAILED:")).trimEnd().split("\n").slice(0, -1);
  const SAYS = [
    "        PASS [   0.1s] (1/3) pkg a::passes",
    "\u001b[31m        FAIL\u001b[0m [   1.824s] ( 2/3) pkg a::fails",
    "    thread 'a::fails' (17) panicked at src/a.rs:7:5:",
    "    assertion `left == right` failed: it   holds",
    "test a::fails ... FAILED",
    "     SIGKILL [   2.000s] ( 3/3) pkg a::killed",
    "        FAIL [   1.824s] ( 2/3) pkg a::fails",
  ].join("\n");
  for (const env of [{}, { MEMORY_GIB: "20" }]) {
    const rust = await gate(r, { ...env, SAYS, FAIL: "test-rust-clock" });
    assert.deepEqual(at(rust.out), [
      "GATE FAILED:",
      "  lane test-rust-clock (exit 1)",
      "  test-rust-clock: pkg a::fails",
      "  test-rust-clock: at src/a.rs:7:5: assertion `left == right` failed: it holds",
      "  test-rust-clock: pkg a::killed",
    ]);
  }
  const FEW =
    "(fail) a page > opens [81.39ms]\ntest b::fails ... FAILED\nFAIL: test_c (m.C.test_c)";
  const post = await gate(r, { SAYS: FEW, FAIL: "logs-conformance" });
  assert.deepEqual(at(post.out), [
    "GATE FAILED:",
    "  lane logs-conformance (exit 1)",
    "  logs-conformance: a page > opens",
    "  logs-conformance: b::fails",
    "  logs-conformance: test_c (m.C.test_c)",
  ]);
  const many = Array.from({ length: 45 }, (_, i) => `(fail) t${i}`).join("\n");
  const web = at((await gate(r, { SAYS: many, FAIL: "test-web" })).out);
  assert.equal(web.length, 43);
  assert.equal(web.at(-1), "  test-web: and 5 more");
  assert.ok(!(await gate(r, {})).out.includes("GATE FAILED"));
}, 120_000);

test("a gate that failed or whose checkout changed is not recorded", async () => {
  const r = repository();
  r.write("web/src/App.tsx", "new\n");
  r.commit();
  for (const [FAIL, env] of [
    ["test-rust-main", {}],
    ["namespace-check", {}],
    ["test-web", WEB],
    ["logs-conformance", WEB],
  ] as const) {
    const failed = await gate(r, { ...env, FAIL });
    assert.equal(failed.status, 1, FAIL);
    assert.match(failed.end, /^GATE END: (full|web-only) gate failed \(1\), /, FAIL);
    assert.equal(failed.recorded, false, FAIL);
  }
  const TOUCH = join(r.root, "left.txt");
  const web = await gate(r, { ...WEB, TOUCH });
  assert.match(web.end, /^GATE END: web-only gate failed \(1\)/);
  rmSync(TOUCH);
  const full = await gate(r, { TOUCH });
  assert.match(full.end, /; not recorded; nothing skipped$/);
  assert.equal(full.recorded, false);
}, 120_000);
