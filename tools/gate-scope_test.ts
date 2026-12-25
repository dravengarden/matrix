import { afterEach, test } from "bun:test";
import assert from "node:assert/strict";
import { chmodSync, mkdirSync, mkdtempSync, rmSync, symlinkSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { baselineProblem, gateScope } from "./gate-scope.ts";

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
  "storybook/bun.lock": "lock\n",
  "storybook/src/a.tsx": "story\n",
  "tests/visual/app.ts": "visual\n",
  "ops/namespace-baseline.jsonl":
    '["W2-client","web/src/App.tsx",{"x":1}]\n["W1","src/lib.rs",{"x":1}]\n',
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
  const receipt = join(dir, "receipt.json");
  const prove = (value: unknown) => writeFileSync(receipt, JSON.stringify(value));
  prove({ gate: "full", result: "passed", commit: base });
  return { root, git, write, commit, base, receipt, prove };
}

type Repository = ReturnType<typeof repository>;

async function after(change: (r: Repository) => void, more = {}): Promise<string> {
  const r = repository(more);
  change(r);
  r.commit();
  return gateScope(r.root, r.base, r.receipt);
}

test("client files alone are web-only", async () => {
  assert.equal(
    await after((r) => {
      r.write("web/src/App.tsx", "new\n"); // the signal table names it as an owner
      r.write("web/src/New.test.tsx", "new\n");
      r.write("storybook/src/a.tsx", "new\n");
      r.write("tests/visual/baselines/a.png", "new\n");
    }),
    "web-only",
  );
  assert.equal(await after((r) => r.git("rm", "-q", "web/src/Old.tsx")), "web-only");
  assert.equal(await after((r) => r.git("mv", "web/src/Old.tsx", "web/src/B.tsx")), "web-only");
});

test("a renamed file counts at both of its places", async () => {
  const out = await after((r) => r.git("mv", "web/src/Old.tsx", "components/Old.tsx"));
  assert.match(out, /^full: components\/Old\.tsx/);
  const into = await after((r) => r.git("mv", "components/a/old.ts", "web/src/old.ts"), {
    "components/a/old.ts": "a file that is long enough to be found again when it moves\n",
  });
  assert.match(into, /^full: components\/a\/old\.ts/);
});

test("a deleted file outside the client is a full gate", async () => {
  assert.match(await after((r) => r.git("rm", "-q", "Cargo.toml")), /^full: Cargo\.toml/);
  assert.match(await after((r) => r.git("rm", "-q", "web/src/protocol.ts")), /^full: /);
});

test("files that Rust, Nix or a generator uses are a full gate", async () => {
  for (const path of [
    "web/src/protocol.ts",
    "web/src/protocol.fixtures.generated.ts",
    "web/src/shipped.ts",
    "web/package.json",
    "web/index.html",
    "web/src/data.json",
    "web/src/noextension",
    "web/srcs/a.ts",
    "storybook/bun.lock",
    "storybook/package.json",
    "tests/session_deletion_releases.rs",
    "bun.lock",
    "justfile",
    "tools/gate-scope.ts",
  ]) {
    const answer = await after((r) => {
      r.write("web/src/App.tsx", "new\n");
      r.write(path, "new\n");
    });
    assert.match(answer, /^full: /, path);
  }
});

test("a client file that Rust compiles in and this script does not know is a full gate", async () => {
  const reader = { "src/new.rs": 'const A: &[u8] = include_bytes!("../web/src/x.css");\n' };
  assert.match(
    await after((r) => r.write("web/src/App.tsx", "new\n"), reader),
    /^full: src\/new\.rs compiles in/,
  );
  assert.match(
    await after((r) => r.write("web/src/x.css", "new\n"), reader),
    /^full: src\/new\.rs names/,
  );
});

test("links and programs are a full gate", async () => {
  assert.match(
    await after((r) => symlinkSync("../../Cargo.toml", join(r.root, "web/src/l.ts"))),
    /no plain file/,
  );
  assert.match(
    await after((r) => chmodSync(join(r.root, "web/src/App.tsx"), 0o755)),
    /no plain file/,
  );
});

test("the namespace list may change for client files only", async () => {
  const list = "ops/namespace-baseline.jsonl";
  const more = '["W2-client","web/src/B.tsx",{"x":1}]\n';
  assert.equal(await after((r) => r.write(list, START[list] + more)), "web-only");
  const rust = '["W1","src/b.rs",{"x":1}]\n';
  assert.match(await after((r) => r.write(list, START[list] + rust)), /something else/);
  assert.match(await after((r) => r.git("rm", "-q", list)), /^full: /);
  assert.match(baselineProblem("[]\n", "") ?? "", /something else/);
  assert.match(baselineProblem("", "not json\n") ?? "", /no entry/);
});

test("without a passed full gate of an ancestor it is a full gate", async () => {
  const r = repository();
  r.write("web/src/App.tsx", "new\n");
  const head = r.commit();
  assert.equal(await gateScope(r.root, r.base, r.receipt), "web-only");
  for (const value of [
    null,
    {},
    { gate: "web-only", result: "passed", commit: r.base },
    { gate: "full", result: "failed", commit: r.base },
    { gate: "full", result: "passed", commit: head },
  ]) {
    r.prove(value);
    assert.match(await gateScope(r.root, r.base, r.receipt), /^full: no passed/);
  }
  r.prove({ gate: "full", result: "passed", commit: r.base });
  assert.match(await gateScope(r.root, "HEAD", r.receipt), /^full: the commit/);
  // Work that is not committed was tested by nobody.
  r.write("untracked.rs", "x\n");
  assert.match(await gateScope(r.root, r.base, r.receipt), /not committed/);
  r.git("clean", "-qf");
  // The commit of the full gate is on another branch.
  r.git("checkout", "-q", "--orphan", "other");
  r.write("web/src/App.tsx", "other\n");
  r.commit();
  assert.notEqual(await answer(r), "web-only");
});

/** The program itself, as a gate would call it: an error is an answer too. */
async function answer(r: Repository, ...args: string[]): Promise<string> {
  const run = Bun.spawnSync(
    ["bun", join(import.meta.dir, "gate-scope.ts"), ...(args.length ? args : [r.base, r.receipt])],
    { cwd: r.root },
  );
  assert.equal(run.exitCode, 0, run.stderr.toString());
  return run.stdout.toString().trimEnd();
}

test("the program answers full to every mistake", async () => {
  const r = repository();
  assert.match(await answer(r), /^full: nothing changed/);
  r.write("web/src/App.tsx", "new\n");
  r.commit();
  assert.equal(await answer(r), "web-only");
  assert.match(await answer(r, r.base), /^full: usage/);
  assert.match(await answer(r, r.base, join(r.root, "missing")), /^full: /);
  const unknown = "0".repeat(40);
  r.prove({ gate: "full", result: "passed", commit: unknown });
  assert.match(await answer(r, unknown, r.receipt), /^full: git/);
});
