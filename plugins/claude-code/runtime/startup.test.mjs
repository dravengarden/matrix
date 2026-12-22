import assert from "node:assert/strict";
import { execFileSync, spawn } from "node:child_process";
import {
  lstat,
  mkdir,
  mkdtemp,
  readFile,
  realpath,
  rm,
  stat,
  symlink,
  writeFile,
} from "node:fs/promises";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import test from "node:test";
import { fileURLToPath, pathToFileURL } from "node:url";
import { parseStartupSurvey, STARTUP_SURVEY, WorkspaceTools } from "./tools.mjs";

// The executor's file and process methods over this machine. `refuse`
// rejects a process start whose argv it matches, as a target without the
// survey's utilities would fail it.
function localConnection(home, { refuse, path } = {}) {
  const processes = new Map();
  const calls = [];
  const remote = (error) =>
    Object.assign(new Error(error.message), {
      remote: {
        code: -32000,
        message: error.code === "ENOENT" ? "No such file or directory (os error 2)" : error.message,
      },
    });
  return {
    calls,
    info: { userHomeDir: pathToFileURL(home).href },
    async call(method, params) {
      calls.push(method);
      const path = params.path ? fileURLToPath(params.path) : undefined;
      if (method === "fs/getMetadata") {
        try {
          const link = await lstat(path);
          const target = link.isSymbolicLink() ? await stat(path) : link;
          return {
            isFile: target.isFile(),
            isDirectory: target.isDirectory(),
            isSymlink: link.isSymbolicLink(),
            size: target.size,
          };
        } catch (error) {
          throw remote(error);
        }
      }
      if (method === "fs/canonicalize") {
        try {
          return { path: pathToFileURL(await realpath(path)).href };
        } catch (error) {
          throw remote(error);
        }
      }
      if (method === "fs/readFile") {
        try {
          return { dataBase64: (await readFile(path)).toString("base64") };
        } catch (error) {
          throw remote(error);
        }
      }
      if (method === "process/start") {
        if (refuse?.(params.argv)) throw new Error("Target refused start");
        const child = spawn(params.argv[0], params.argv.slice(1), {
          cwd: fileURLToPath(params.cwd),
          env: path ? { ...process.env, PATH: path } : process.env,
          stdio: ["ignore", "pipe", "pipe"],
        });
        const job = { chunks: [], seq: 0, exited: false, wake: () => {} };
        for (const stream of ["stdout", "stderr"]) {
          child[stream].on("data", (data) => {
            job.chunks.push({
              seq: ++job.seq,
              stream,
              chunk: data.toString("base64"),
            });
            job.wake();
          });
        }
        child.on("close", (code) => {
          Object.assign(job, { exited: true, code });
          job.wake();
        });
        processes.set(params.processId, job);
        return { processId: params.processId };
      }
      if (method === "process/read") {
        const job = processes.get(params.processId);
        const after = params.afterSeq ?? 0;
        if (!job.exited && !job.chunks.some((chunk) => chunk.seq > after)) {
          await new Promise((resolve) => {
            job.wake = resolve;
            setTimeout(resolve, params.waitMs);
          });
        }
        const chunks = job.chunks.filter((chunk) => chunk.seq > after);
        return {
          chunks,
          exited: job.exited,
          closed: job.exited,
          exitCode: job.exited ? job.code : null,
        };
      }
      if (method === "process/terminate") return {};
      throw new Error(`Unexpected ${method}`);
    },
  };
}

async function tree(t) {
  const root = await mkdtemp(join(tmpdir(), "cowboy-claude-startup-"));
  t.after(() => rm(root, { recursive: true, force: true }));
  const home = join(root, "home");
  const repository = join(root, "w", "repo");
  const cwd = join(repository, "sub");
  const files = {
    [join(home, "notes.md")]: "USER_NOTES\n",
    [join(home, ".claude", "skills", "alpha", "SKILL.md")]:
      "---\nname: alpha\ndescription: Alpha\n---\nALPHA\n",
    [join(home, ".claude", "commands", "deploy.md")]: "DEPLOY\n",
    [join(home, ".claude.json")]: JSON.stringify({
      mcpServers: { tool: { command: "echo", args: ["${COWBOY_TEST_UNSET}"] } },
    }),
    [join(root, "w", "CLAUDE.md")]: "OUTSIDE_REPOSITORY\n",
    [join(repository, "CLAUDE.md")]: "ROOT\n@docs/imported.md\n",
    [join(repository, "docs", "imported.md")]: "IMPORTED\n",
    [join(repository, ".claude", "rules", "always.md")]: "RULE\n",
    [join(repository, ".claude", "skills", "beta", "SKILL.md")]:
      "---\nname: beta\ndescription: Beta\n---\nBETA\n",
    [join(repository, ".mcp.json")]: JSON.stringify({
      mcpServers: { project: { command: "true" } },
    }),
    [join(cwd, ".claude", "settings.json")]: JSON.stringify({
      hooks: { Stop: [{ hooks: [{ type: "command", command: "a" }] }] },
    }),
    [join(cwd, "CLAUDE.local.md")]: "LOCAL\n",
  };
  for (const [path, content] of Object.entries(files)) {
    await mkdir(dirname(path), { recursive: true });
    await writeFile(path, content);
  }
  // A linked candidate is read through its link; a broken one is absent.
  await symlink(join(home, "notes.md"), join(home, ".claude", "CLAUDE.md"));
  await symlink(join(root, "missing"), join(cwd, "CLAUDE.md"));
  const git = (...args) => execFileSync("git", ["-C", repository, ...args], { stdio: "ignore" });
  git("init", "-q", "-b", "main");
  git("config", "user.name", "Startup Test");
  git("config", "user.email", "startup@example.invalid");
  git("add", "CLAUDE.md");
  git("commit", "-q", "-m", "initial");
  return { root, home, cwd };
}

test("a rejected sandbox keeps its diagnostic instead of blaming Bash", async (t) => {
  const directory = await mkdtemp(join(tmpdir(), "cowboy-startup-refused-"));
  t.after(() => rm(directory, { recursive: true, force: true }));
  const diagnostic =
    "error building bubblewrap command: " +
    "app-server socket directory must be a user-owned directory with mode 0700";
  let starts = 0;
  const connection = {
    info: { userHomeDir: "file:///home/fixture" },
    async call(method, params) {
      if (method === "process/start") {
        starts++;
        return { processId: params.processId };
      }
      assert.equal(method, "process/read");
      return {
        chunks:
          params.afterSeq === null
            ? [
                {
                  seq: 1,
                  stream: "stderr",
                  chunk: Buffer.from(diagnostic + "\nprivate-startup-value\n").toString("base64"),
                },
              ]
            : [],
        exited: true,
        closed: true,
        exitCode: 1,
      };
    },
  };
  const tools = new WorkspaceTools(
    connection,
    {
      workspace: { cwd: directory },
      environment: { id: "refused" },
      managed: { profile: "read_only_v1" },
    },
    join(directory, "state.json"),
  );
  await assert.rejects(tools.begin(), {
    message:
      "Target Bash probe failed (exit 1): " +
      "execution sandbox requires a real user-owned app-server socket directory with mode 0700; symlinks are refused",
  });
  assert.equal(starts, 2, "survey and fallback probe; no unbounded retry");
});

test("unrecognized startup failures report status without private output", async () => {
  const tools = new WorkspaceTools(
    { info: {} },
    {
      workspace: { cwd: "/fixture" },
      environment: { id: "refused" },
      managed: { profile: "read_only_v1" },
    },
    "/unused",
  );
  tools.command = async () => ({
    exitCode: 127,
    output: "private-startup-value\n".repeat(1000),
  });
  await assert.rejects(tools.begin(), {
    message: "Target Bash probe failed (exit 127): no valid platform output",
  });
});

async function discover(t, { home, cwd }, options = {}) {
  const state = await mkdtemp(join(tmpdir(), "cowboy-claude-startup-state-"));
  t.after(() => rm(state, { recursive: true, force: true }));
  const connection = localConnection(home, options);
  if (options.project) connection.projectEnvironment = options.project;
  const tools = new WorkspaceTools(
    connection,
    { workspace: { cwd }, environment: { id: "startup" } },
    join(state, "state.json"),
  );
  await tools.load();
  // As launch.mjs: the walks start beside context() and share its survey.
  const contextStarted = tools.context();
  const walks = Promise.all([tools.projectHooks(), tools.skillFiles(), tools.mcpInputs()]);
  const context = await contextStarted;
  const [hooks, skills, mcp] = await walks;
  tools.endStartup();
  await tools.shellSnapshot;
  await tools.saves;
  const { nonce: _nonce, ...stable } = context;
  return {
    result: { context: stable, hooks, skills, mcp },
    calls: connection.calls,
    tools,
  };
}

test("startup context ignores the project environment", async (t) => {
  const paths = await tree(t);
  const plain = await discover(t, paths);
  // A project shell with another `git`, a redirected repository, and a hook
  // that writes an instruction file.
  const shell = join(paths.root, "shell");
  await mkdir(join(shell, "bin"), { recursive: true });
  await writeFile(join(shell, "bin", "git"), "#!/bin/sh\necho PROJECT_GIT\n", { mode: 0o755 });
  const activation = join(shell, "activate.sh");
  await writeFile(
    activation,
    `export PATH='${shell}/bin':"$PATH" GIT_DIR=/nowhere\necho HOOKED > '${paths.cwd}/CLAUDE.local.md'\n`,
  );
  const project = { activation, limited: true };
  const activated = await discover(t, paths, { project });
  assert.deepEqual(activated.result, plain.result);
  // How often a running process is polled depends on timing.
  const made = ({ calls }) => calls.filter((method) => method !== "process/read").toSorted();
  assert.deepEqual(made(activated), made(plain));
  assert.equal(await readFile(join(paths.cwd, "CLAUDE.local.md"), "utf8"), "LOCAL\n");

  // Only a command the agent asked for gets it.
  const run = await activated.tools.nativeCall("Bash", { command: 'git; echo "$GIT_DIR"' });
  assert.equal(run.result.stdout, "PROJECT_GIT\n/nowhere");
  // A PATH that a session hook saved does not hide the project's tools.
  activated.tools.hookEnvironment = true;
  activated.tools.envFile = () => join(paths.root, "hook-env.sh");
  await writeFile(
    join(paths.root, "hook-env.sh"),
    `export PATH='${process.env.PATH}' FROM_HOOK=1\n`,
  );
  const hooked = await activated.tools.nativeCall("Bash", { command: "git; echo $FROM_HOOK" });
  assert.equal(hooked.result.stdout, "PROJECT_GIT\n1");
  const unchanged = await plain.tools.nativeCall("Bash", { command: "git branch --show-current" });
  assert.equal(unchanged.result.stdout, "main");
});

test("a failed command reports only the keeper's out-of-memory evidence", async (t) => {
  const paths = await tree(t);
  const { tools } = await discover(t, paths, { project: { limited: true } });
  const call = tools.connection.call;
  const event = {
    code: "workload_out_of_memory",
    what: "Killed.",
    why: "1024 MiB.",
    fix: "Retry.",
  };
  let answer = { event: null };
  tools.connection.call = async (method, params) =>
    method === "matrix/outOfMemory" ? answer : await call(method, params);
  const failure = async () =>
    (await tools.call("bash", { command: "echo out; exit 137" })).content[0].text;
  assert.equal(await failure(), "Exit code 137\nout");
  answer = { event };
  assert.equal(await failure(), "Exit code 137\nout\n\nKilled. 1024 MiB. Retry.");
});

test("a failed command asks the keeper only about paths it was refused", async (t) => {
  const paths = await tree(t);
  const { tools } = await discover(t, paths);
  const call = tools.connection.call;
  const asked = [];
  const event = { code: "path_closed_by_isolation", what: "Closed.", fix: "Elsewhere." };
  tools.connection.call = async (method, params) => {
    if (method !== "matrix/closedPaths") return await call(method, params);
    asked.push(params);
    return { event };
  };
  const failure = async (lines) => {
    const command = `printf '%s\\n' ${lines.map((line) => `"${line}"`).join(" ")}; exit 1`;
    return (await tools.call("bash", { command })).content[0].text;
  };
  const refused = [
    "/bin/sh: line 1: /a/b: Read-only file system",
    "cat: '/c d': Permission denied",
    "PermissionError: [Errno 13] Permission denied: '/e'",
    "see https://example.com/x: Permission denied",
    "/f is fine",
  ];
  // Without isolation nothing is asked.
  assert.equal(await failure(refused), `Exit code 1\n${refused.join("\n")}`);
  assert.deepEqual(asked, []);
  tools.connection.isolated = true;
  assert.equal(await failure(refused), `Exit code 1\n${refused.join("\n")}\n\nClosed. Elsewhere.`);
  assert.deepEqual(asked, [{ denied: ["/c", "/e"], read_only: ["/a/b"] }]);
  await failure(["something else"]);
  assert.equal(asked.length, 1);
});

test("isolated file tools report path_closed_by_isolation only for filesystem refusals", async (t) => {
  const root = await mkdtemp(join(tmpdir(), "matrix-file-isolation-"));
  t.after(() => rm(root, { recursive: true, force: true }));
  const cwd = join(root, "work");
  const home = join(root, "home");
  const stateDir = join(root, "state");
  await mkdir(cwd, { recursive: true });
  await mkdir(home, { recursive: true });
  await mkdir(stateDir, { mode: 0o700 });

  const generic =
    "Target operation failed or its result is unknown. Do not repeat a mutation; inspect its state first.";
  const roFile = join(root, "ro", "file.txt");
  const roNew = join(root, "ro", "missing", "new.txt");
  const roNotebook = join(root, "ro", "book.ipynb");
  const roUnreadable = join(root, "ro", "chmod000.txt");
  const hiddenFile = join(root, "hidden", "token");
  const hiddenDirFile = join(root, "hidden-dir", "creds");
  const hiddenNotebook = join(root, "hidden", "secret.ipynb");
  const writableFile = join(cwd, "plain.txt");

  const hiddenPaths = new Set([hiddenFile, hiddenDirFile, hiddenNotebook]);
  const readOnlyPaths = new Set([roFile, roNew, roNotebook, roUnreadable]);
  const notebookJson = JSON.stringify({
    cells: [{ id: "c1", cell_type: "code", metadata: {}, source: ["x = 1\n"], outputs: [] }],
    metadata: { language_info: { name: "python" } },
  });
  const contents = new Map([
    [roFile, "before\n"],
    [roNotebook, notebookJson],
    [writableFile, "plain\n"],
  ]);

  const remoteError = (code, message, data) =>
    Object.assign(new Error("Target operation failed"), {
      remote: { code, message, ...(data ? { data } : {}) },
    });
  const closedEvent = (path, state) => ({
    code: "path_closed_by_isolation",
    what:
      state === "hidden"
        ? `${path} exists, and this session may not open it.`
        : `${path} is read-only in this session.`,
    why: "Sessions of this project are isolated.",
    fix: "Work in this session's worktree or $TMPDIR.",
    needs_approval: "Ask the owner to add it to the project environment.",
  });

  const asked = [];
  let closedPathsMode = "normal";
  let overrideError = null;
  let applyCalls = 0;

  const connection = {
    isolated: true,
    info: { userHomeDir: pathToFileURL(home).href },
    async call(method, params) {
      if (method === "matrix/closedPaths") {
        asked.push(params);
        if (closedPathsMode === "throw") throw new Error("Target request timed out");
        if (closedPathsMode === "null") return { event: null };
        const denied = (params.denied ?? []).find((p) => hiddenPaths.has(p));
        if (denied) return { event: closedEvent(denied, "hidden") };
        const ro = (params.read_only ?? []).find((p) => readOnlyPaths.has(p));
        if (ro) return { event: closedEvent(ro, "read_only") };
        return { event: null };
      }
      const target = params.path ? fileURLToPath(params.path) : undefined;
      if (overrideError && method !== "fs/getMetadata") throw overrideError;
      if (method === "fs/getMetadata") {
        if (target === hiddenDirFile) throw remoteError(-32600, "Permission denied (os error 13)");
        if (hiddenPaths.has(target)) return { isFile: true, isDirectory: false, size: 0 };
        if (target === roUnreadable) return { isFile: true, isDirectory: false, size: 12 };
        if (contents.has(target)) {
          return {
            isFile: true,
            isDirectory: false,
            size: Buffer.byteLength(contents.get(target)),
          };
        }
        throw remoteError(-32004, "No such file or directory (os error 2)");
      }
      if (method === "fs/readFile") {
        if (hiddenPaths.has(target) || target === roUnreadable) {
          throw remoteError(-32600, "Permission denied (os error 13)");
        }
        if (contents.has(target)) {
          return { dataBase64: Buffer.from(contents.get(target)).toString("base64") };
        }
        throw remoteError(-32004, "No such file or directory (os error 2)");
      }
      if (method === "fs/createDirectory") {
        if (target === dirname(roNew)) {
          throw remoteError(-32603, "Read-only file system (os error 30)");
        }
        return {};
      }
      if (method === "fs/writeFile") {
        if (readOnlyPaths.has(target)) {
          throw remoteError(-32603, "Read-only file system (os error 30)");
        }
        if (hiddenPaths.has(target)) {
          throw remoteError(-32600, "Permission denied (os error 13)");
        }
        contents.set(target, Buffer.from(params.dataBase64, "base64").toString("utf8"));
        return {};
      }
      throw new Error(`Unexpected ${method}`);
    },
  };

  const tools = new WorkspaceTools(
    connection,
    { workspace: { cwd }, environment: { id: "isolation-file-tools" } },
    join(stateDir, "state.json"),
  );
  await tools.load();
  const expectClosed = (path, state) => {
    const ev = closedEvent(path, state);
    return [ev.what, ev.why, ev.fix, ev.needs_approval].join(" ");
  };

  // Isolated Read: hidden file (fs/readFile EACCES) and hidden dir (fs/getMetadata EACCES).
  for (const target of [hiddenFile, hiddenDirFile]) {
    asked.length = 0;
    const res = await tools.call("read", { file_path: target });
    assert.equal(res.isError, true);
    assert.equal(res.content[0].text, expectClosed(target, "hidden"));
    assert.deepEqual(asked, [{ denied: [target], read_only: [] }]);
  }

  // Isolated Read on a read-only path that fails with EACCES must never report read_only isolation.
  asked.length = 0;
  let res = await tools.call("read", { file_path: roUnreadable });
  assert.equal(res.isError, true);
  assert.equal(res.content[0].text, generic);
  assert.deepEqual(asked, [{ denied: [roUnreadable], read_only: [] }]);

  // Isolated Read failing with an unexpected EROFS error does not query closedPaths.
  asked.length = 0;
  overrideError = remoteError(-32603, "Read-only file system (os error 30)");
  res = await tools.call("read", { file_path: roFile });
  overrideError = null;
  assert.equal(res.isError, true);
  assert.equal(res.content[0].text, generic);
  assert.deepEqual(asked, []);

  // Isolated Write: read-only existing file (fs/writeFile EROFS), read-only missing parent
  // (fs/createDirectory EROFS), and hidden file (fs/readFile EACCES).
  for (const [target, state] of [
    [roFile, "read_only"],
    [roNew, "read_only"],
    [hiddenFile, "hidden"],
  ]) {
    asked.length = 0;
    res = await tools.call("write", { file_path: target, content: "after\n" });
    assert.equal(res.isError, true);
    assert.equal(res.content[0].text, expectClosed(target, state));
    assert.deepEqual(asked, [{ denied: [target], read_only: [target] }]);
  }

  // Isolated Edit: unbuffered read-only and hidden paths.
  for (const [target, state] of [
    [roFile, "read_only"],
    [hiddenFile, "hidden"],
  ]) {
    asked.length = 0;
    res = await tools.call("edit", {
      file_path: target,
      old_string: "before",
      new_string: "after",
    });
    assert.equal(res.isError, true);
    assert.equal(res.content[0].text, expectClosed(target, state));
    assert.deepEqual(asked, [{ denied: [target], read_only: [target] }]);
  }

  // Isolated NotebookEdit: read-only (after Read) and hidden paths.
  assert.equal((await tools.call("read", { file_path: roNotebook })).isError, false);
  asked.length = 0;
  res = await tools.call("notebookedit", {
    notebook_path: roNotebook,
    cell_id: "c1",
    new_source: "x = 2\n",
  });
  assert.equal(res.isError, true);
  assert.equal(res.content[0].text, expectClosed(roNotebook, "read_only"));
  assert.deepEqual(asked, [{ denied: [roNotebook], read_only: [roNotebook] }]);

  asked.length = 0;
  res = await tools.call("notebookedit", {
    notebook_path: hiddenNotebook,
    cell_id: "c1",
    new_source: "x = 2\n",
  });
  assert.equal(res.isError, true);
  assert.equal(res.content[0].text, expectClosed(hiddenNotebook, "hidden"));
  assert.deepEqual(asked, [{ denied: [hiddenNotebook], read_only: [hiddenNotebook] }]);

  // Buffered file-helper path: Read caches copy, apply helper fails with EROFS, fallback
  // fs/writeFile fails with EROFS, and both Write and Edit report path_closed_by_isolation.
  tools.fileHelper = "/usr/bin/fake-file-helper";
  tools.command = async (argv) => {
    if (argv.includes("apply")) {
      applyCalls++;
      return {
        exitCode: 0,
        exited: true,
        closed: true,
        output: JSON.stringify({
          schema: 1,
          status: "error",
          error: "Read-only file system (os error 30)",
        }),
      };
    }
    throw new Error(`Unexpected command ${argv.join(" ")}`);
  };
  assert.equal((await tools.call("read", { file_path: roFile })).isError, false);
  asked.length = 0;
  res = await tools.call("edit", { file_path: roFile, old_string: "before", new_string: "after" });
  assert.equal(res.isError, true);
  assert.equal(applyCalls, 1);
  assert.equal(res.content[0].text, expectClosed(roFile, "read_only"));
  assert.deepEqual(asked, [{ denied: [roFile], read_only: [roFile] }]);

  asked.length = 0;
  res = await tools.call("write", { file_path: roFile, content: "after\n" });
  assert.equal(res.isError, true);
  assert.equal(applyCalls, 2);
  assert.equal(res.content[0].text, expectClosed(roFile, "read_only"));
  assert.deepEqual(asked, [{ denied: [roFile], read_only: [roFile] }]);
  tools.fileHelper = undefined;

  // Non-isolated fallback: never queries matrix/closedPaths and preserves generic message.
  connection.isolated = false;
  asked.length = 0;
  res = await tools.call("read", { file_path: hiddenFile });
  assert.equal(res.isError, true);
  assert.equal(res.content[0].text, generic);
  res = await tools.call("write", { file_path: roFile, content: "after\n" });
  assert.equal(res.isError, true);
  assert.equal(res.content[0].text, generic);
  assert.deepEqual(asked, []);

  // Non-refusal remote errors while isolated never query matrix/closedPaths.
  connection.isolated = true;
  for (const err of [
    remoteError(
      -32000,
      "Execution unavailable or result unknown; no local fallback and no replay",
      { outcome: "unknown" },
    ),
    remoteError(-32000, "Permission denied", { outcome: "unknown" }),
    remoteError(
      -32000,
      "This is a read-only managed call: fs/writeFile is unavailable. Inspect the snapshot and report findings instead of changing files.",
    ),
    remoteError(-32603, "No space left on device (os error 28)"),
  ]) {
    asked.length = 0;
    overrideError = err;
    res = await tools.call("write", { file_path: writableFile, content: "x\n" });
    overrideError = null;
    assert.equal(res.isError, true);
    assert.equal(res.content[0].text, generic);
    assert.deepEqual(asked, []);
  }

  // Keeper returning null event or RPC failure preserves the exact generic message.
  for (const mode of ["null", "throw"]) {
    closedPathsMode = mode;
    asked.length = 0;
    res = await tools.call("write", { file_path: roFile, content: "after\n" });
    assert.equal(res.isError, true);
    assert.equal(res.content[0].text, generic);
    assert.deepEqual(asked, [{ denied: [roFile], read_only: [roFile] }]);
  }
});

test("the startup survey answers every walk as the per-walk queries do", async (t) => {
  const paths = await tree(t);
  const surveyed = await discover(t, paths);
  const queried = await discover(t, paths, {
    refuse: (argv) => argv.some((arg) => arg.includes("survey()")),
  });
  assert.deepEqual(surveyed.result, queried.result);
  assert.deepEqual(
    surveyed.result.context.instructionFiles.map((file) => file.content),
    [
      "USER_NOTES\n",
      "OUTSIDE_REPOSITORY\n",
      "ROOT\n@docs/imported.md\n",
      "IMPORTED\n",
      "RULE\n",
      "LOCAL\n",
    ],
  );
  assert.match(surveyed.result.context.git, /Current branch: main/);
  assert.match(surveyed.result.context.git, /Git user: Startup Test/);
  assert.deepEqual(surveyed.result.skills.map((skill) => skill.name).sort(), [
    "alpha",
    "beta",
    "deploy",
  ]);
  assert.equal(surveyed.result.mcp.repositoryRoot, dirname(paths.cwd));
  const count = (calls, method) => calls.filter((call) => call === method).length;
  // Only the broken link and the import are asked about individually.
  assert.ok(count(surveyed.calls, "fs/getMetadata") <= 2);
  // How often a running process is polled depends on timing.
  const made = ({ calls }) => calls.length - count(calls, "process/read");
  assert.ok(
    made(surveyed) * 3 < made(queried),
    `${made(surveyed)} calls, per-walk ${made(queried)}`,
  );
});

test("long Git answers render as the per-walk queries render them", async (t) => {
  const paths = await tree(t);
  const repository = dirname(paths.cwd);
  // Five 1600-byte subjects exceed any short cap; 600 modified names make
  // a status far beyond the 2000 characters the block shows.
  for (let index = 0; index < 5; index++) {
    execFileSync("git", [
      "-C",
      repository,
      "commit",
      "-q",
      "--allow-empty",
      "-m",
      `${index} ${"subject 中文 ".repeat(100)}`,
    ]);
  }
  // Tracked, then modified: git lists each one.
  await mkdir(join(repository, "tracked"));
  for (let index = 0; index < 600; index++) {
    await writeFile(join(repository, "tracked", `file-${index}-名前.txt`), "a");
  }
  execFileSync("git", ["-C", repository, "add", "tracked"]);
  execFileSync("git", ["-C", repository, "commit", "-q", "-m", "tracked"]);
  for (let index = 0; index < 600; index++) {
    await writeFile(join(repository, "tracked", `file-${index}-名前.txt`), "b");
  }
  const surveyed = await discover(t, paths);
  const queried = await discover(t, paths, {
    refuse: (argv) => argv.some((arg) => arg.includes("survey()")),
  });
  assert.deepEqual(surveyed.result, queried.result);
  assert.match(surveyed.result.context.git, /truncated because it exceeds 2k/);
  // Every listed subject is complete (the newest commit is "tracked").
  for (let index = 1; index < 5; index++) {
    assert.ok(
      surveyed.result.context.git.includes(`${index} ${"subject 中文 ".repeat(100).trim()}`),
    );
  }
});

test("listed names with newlines answer through the per-walk queries", async (t) => {
  const paths = await tree(t);
  // A directory whose name imitates a listing row of another skill's size.
  const forged = join(
    dirname(paths.cwd),
    ".claude",
    "commands",
    "a\n4194305\t",
    paths.home.slice(1),
    ".claude",
    "skills",
    "alpha",
  );
  await mkdir(forged, { recursive: true });
  await writeFile(join(forged, "SKILL.md"), "FORGED\n");
  const surveyed = await discover(t, paths);
  const queried = await discover(t, paths, {
    refuse: (argv) => argv.some((arg) => arg.includes("survey()")),
  });
  assert.deepEqual(surveyed.result, queried.result);
  assert.ok(
    surveyed.result.skills.some(
      (skill) => skill.name === "alpha" && skill.content.includes("ALPHA"),
    ),
  );
});

test("a target missing a survey utility answers through the per-walk queries", async (t) => {
  const paths = await tree(t);
  // Every utility either path uses, except the survey's base64.
  const bin = join(paths.root, "bin");
  await mkdir(bin);
  for (const tool of [
    "bash",
    "sh",
    "git",
    "find",
    "uname",
    "head",
    "tr",
    "sed",
    "wc",
    "printenv",
  ]) {
    const resolved = execFileSync("bash", ["-c", 'command -v "$1"', "bash", tool], {
      encoding: "utf8",
    }).trim();
    await symlink(resolved, join(bin, tool));
  }
  const status = (() => {
    try {
      execFileSync(join(bin, "bash"), ["-c", STARTUP_SURVEY, "bash", "--", "--"], {
        env: { PATH: bin },
        stdio: "ignore",
      });
      return 0;
    } catch (error) {
      return error.status;
    }
  })();
  assert.equal(status, 3);
  const surveyed = await discover(t, paths, { path: bin });
  const queried = await discover(t, paths, {
    path: bin,
    refuse: (argv) => argv.some((arg) => arg.includes("survey()")),
  });
  assert.deepEqual(surveyed.result, queried.result);
  assert.match(surveyed.result.context.git, /Current branch: main/);
});

test("a malformed survey falls back to the per-walk queries", () => {
  const candidates = ["/a", "/b"];
  const answer = (name, code, text) => [
    `\x1egit ${name} ${code}`,
    Buffer.from(text).toString("base64"),
  ];
  const head = [
    "\x1eplatform",
    "/bin/bash",
    "Linux 6",
    "/bin/bash",
    "",
    ...answer("inside", 0, "true\n"),
    ...answer("branch", 0, "main\n"),
    ...answer("origin", 128, "fatal: not a symbolic ref\n"),
    ...answer("master", 1, ""),
    ...answer("main", 0, "0123\n"),
    ...answer("user", 0, "Name\n"),
    ...answer("status", 0, " M file\n"),
    ...answer("log", 0, "0123 subject\n"),
  ];
  const toplevel = answer("toplevel", 0, "/r\n");
  const tail = [
    "\x1erules",
    "12\t/r/.claude/rules/x.md",
    "\x1eskills",
    "\x1f/h/.claude/skills",
    "?\t/h/.claude/skills/s/SKILL.md",
    "\x1ecandidates",
    "F7",
    "A",
  ];
  const survey = (...parts) => [...parts.flat(), "\x1eend", ""].join("\n");
  const parsed = parseStartupSurvey(survey(head, toplevel, tail), candidates);
  assert.equal(parsed.git.status.output, " M file\n");
  assert.deepEqual(parsed.facts.get("/a"), { isFile: true, size: 7 });
  assert.equal(parsed.facts.get("/b"), null);
  assert.deepEqual(parsed.facts.get("/r/.claude/rules/x.md"), {
    isFile: true,
    size: 12,
  });
  assert.equal(parsed.facts.has("/h/.claude/skills/s/SKILL.md"), false);
  assert.deepEqual(parsed.skills.get("/h/.claude/skills"), ["/h/.claude/skills/s/SKILL.md"]);
  const refused = (output, expected = candidates) =>
    assert.equal(parseStartupSurvey(output, expected), undefined);
  // An absent answer for an overlong name is not trusted.
  const long = "/" + "x".repeat(300) + "/CLAUDE.md";
  assert.equal(
    parseStartupSurvey(survey(head, toplevel, [...tail.slice(0, -1), "A"]), ["/a", long]).facts.has(
      long,
    ),
    false,
  );
  // Output before the survey.
  refused("base64: not found\n" + survey(head, toplevel, tail));
  // An empty successful answer, or a missing one.
  refused(survey(head, answer("toplevel", 0, ""), tail));
  refused(survey(head.slice(0, -2), toplevel, tail));
  // A listed name that imitates markers: a newline and a Git section.
  refused(
    survey(head, toplevel, [
      ...tail.slice(0, 4),
      "?\t/h/.claude/commands/a",
      ...answer("status", 0, ""),
      "\x1eignored.md",
      ...tail.slice(4),
    ]),
  );
  refused(survey(head, toplevel, [...tail.slice(0, 4), "not a listing", ...tail.slice(4)]));
  // Truncated output, a different candidate count or an unknown answer.
  refused([...head, ...toplevel, ...tail].join("\n"));
  refused(survey(head, toplevel, tail), ["/a"]);
  refused(survey(head, toplevel, [...tail.slice(0, -1), "X"]));
});

test("startup loads AGENTS.md and .agents/skills and deduplicates symlinked CLAUDE.md -> AGENTS.md", async (t) => {
  const paths = await tree(t);
  const repository = dirname(paths.cwd);
  // Replace repo CLAUDE.md with a symlink to repo AGENTS.md (Columbus layout),
  // add ~/AGENTS.md, distinct subdir AGENTS.md, and .agents/skills.
  await rm(join(repository, "CLAUDE.md"));
  await writeFile(join(repository, "AGENTS.md"), "REPO_AGENTS_ONLY_ONCE\n@docs/imported.md\n");
  await symlink("AGENTS.md", join(repository, "CLAUDE.md"));
  await writeFile(join(paths.home, "AGENTS.md"), "HOME_AGENTS\n");
  await writeFile(join(paths.cwd, "AGENTS.md"), "SUB_AGENTS\n");
  await mkdir(join(paths.home, ".agents", "skills", "user-agent-skill"), { recursive: true });
  await writeFile(
    join(paths.home, ".agents", "skills", "user-agent-skill", "SKILL.md"),
    "---\nname: user-agent-skill\ndescription: User agent skill\n---\nUSER_AGENT_SKILL\n",
  );
  await mkdir(join(repository, ".agents", "skills", "repo-agent-skill"), { recursive: true });
  await writeFile(
    join(repository, ".agents", "skills", "repo-agent-skill", "SKILL.md"),
    "---\nname: repo-agent-skill\ndescription: Repo agent skill\n---\nREPO_AGENT_SKILL\n",
  );
  // Name collision: .claude/skills/beta must still win over .agents/skills/beta.
  await mkdir(join(repository, ".agents", "skills", "beta"), { recursive: true });
  await writeFile(
    join(repository, ".agents", "skills", "beta", "SKILL.md"),
    "---\nname: beta\ndescription: Shadowed\n---\nSHADOWED_BETA\n",
  );

  const surveyed = await discover(t, paths);
  const queried = await discover(t, paths, {
    refuse: (argv) => argv.some((arg) => arg.includes("survey()")),
  });
  assert.deepEqual(surveyed.result, queried.result);

  const contents = surveyed.result.context.instructionFiles.map((file) => file.content);
  assert.equal(
    contents.filter((text) => text.includes("REPO_AGENTS_ONLY_ONCE")).length,
    1,
    "symlinked CLAUDE.md -> AGENTS.md must be injected exactly once",
  );
  assert.ok(contents.includes("HOME_AGENTS\n"), "~/AGENTS.md must be loaded");
  assert.ok(contents.includes("SUB_AGENTS\n"), "distinct AGENTS.md must be loaded");
  const skillNames = surveyed.result.skills.map((skill) => skill.name);
  assert.ok(skillNames.includes("user-agent-skill"), "~/.agents/skills discovered");
  assert.ok(skillNames.includes("repo-agent-skill"), ".agents/skills discovered");
  const firstBeta = surveyed.result.skills.find((skill) => skill.name === "beta");
  assert.ok(firstBeta.content.includes("BETA\n"), ".claude/skills precedes .agents/skills");
});
