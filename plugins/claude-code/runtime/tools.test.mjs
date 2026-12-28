import assert from "node:assert/strict";
import { mkdir, mkdtemp, readdir, readFile, rm, stat, writeFile } from "node:fs/promises";
import { execFileSync, spawn } from "node:child_process";
import { once } from "node:events";
import { tmpdir } from "node:os";
import { join } from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";
import {
  cksumDigest,
  hookInlineText,
  hookSnapshotScript,
  readAhead,
  TASK_OUTPUT_PREFIX,
  textBytes,
  textFile,
  UNKNOWN_PROCESS_SETTLED_MS,
  WorkspaceTools,
} from "./tools.mjs";
const fileHelper = fileURLToPath(
  new URL("../../../target/debug/cowboy-execution-host", import.meta.url),
);

test("range reads keep whole-file conflict stamps without transferring the file", async (t) => {
  const { tools, files, calls, state, connection, binding } = await fixture(t);
  const source = "x".repeat(127) + "\n";
  const original = source.repeat(8192);
  files.set("/target with space/file", Buffer.from(original));
  tools.fileHelper = fileHelper;
  const directory = await mkdtemp(join(tmpdir(), "cowboy-range-target-"));
  t.after(() => rm(directory, { recursive: true, force: true }));
  const target = join(directory, "source");
  let transferred = 0;
  tools.command = async (argv) => {
    const script = 2;
    assert.deepEqual(argv.slice(1, script + 1), ["read-range", "--"]);
    await writeFile(target, files.get("/target with space/file"));
    const output = execFileSync(
      argv[0],
      [...argv.slice(1, script + 1), target, ...argv.slice(script + 2)],
      {
        encoding: "utf8",
      },
    );
    transferred += Buffer.byteLength(output);
    return { exitCode: 0, closed: true, output };
  };
  for (const offset of [1, 101]) {
    const result = await tools.nativeCall("Read", {
      file_path: "file",
      offset,
      limit: 10,
    });
    assert.equal(result.result.file.numLines, 10);
    assert.equal(result.result.file.startLine, offset);
    assert.equal(result.result.file.totalLines, 8193);
  }
  assert.deepEqual(
    calls.map((call) => call.method),
    ["fs/getMetadata", "fs/getMetadata"],
  );
  assert.ok(transferred < 4096);
  assert.equal((await readFile(state, "utf8")).includes(source), false);
  const resumed = new WorkspaceTools(connection, binding, state);
  await resumed.load();
  // A change outside the selected range still revokes write authority.
  files.set("/target with space/file", Buffer.from(original + "external"));
  const refused = await resumed.nativeCall("Write", {
    file_path: "file",
    content: "lost",
  });
  assert.match(refused.deny, /modified since read/);
  assert.equal(files.get("/target with space/file").toString(), original + "external");
  files.set("/target with space/file", Buffer.from(original));
  const edited = await resumed.nativeCall("Edit", {
    file_path: "file",
    old_string: source,
    new_string: "changed\n",
    replace_all: true,
  });
  assert.equal(edited.deny, undefined);
  assert.ok(files.get("/target with space/file").toString().startsWith("changed\n"));
});

test("range helper handles empty files, CRLF, Unicode, missing and nonregular files", async (t) => {
  const directory = await mkdtemp(join(tmpdir(), "cowboy-range-helper-"));
  t.after(() => rm(directory, { recursive: true, force: true }));
  const target = join(directory, "file");
  const run = (path, offset = 1, limit = 10) =>
    JSON.parse(
      execFileSync(fileHelper, ["read-range", "--", path, String(offset), String(limit)], {
        encoding: "utf8",
      }),
    );
  await writeFile(target, "");
  assert.equal(run(target).numLines, 1);
  assert.equal(run(target, 2).numLines, 0);
  await writeFile(target, "中文\r\nsecond\n");
  assert.equal(Buffer.from(run(target, 1, 1).dataBase64, "base64").toString(), "中文\r");
  assert.match(run(join(directory, "missing")).error, /failed/);
  assert.match(run(directory).error, /failed/);
  // Encoding-sensitive reads use the full reader so its warning is preserved.
  await writeFile(target, Buffer.from([255]));
  assert.equal(run(target).fallback, true);
  await writeFile(target, Buffer.from("text\0tail"));
  assert.equal(run(target).fallback, true);
  await writeFile(target, Buffer.from([255, 254, 65, 0]));
  assert.equal(run(target).fallback, true);
  // A racing write is exercised deterministically in the Rust helper tests.
  await writeFile(target, Buffer.concat([Buffer.from("%PDF"), Buffer.alloc(64)]));
  assert.equal(run(target).fallback, true);
});

test("range results fail closed without granting edit authority", async (t) => {
  const { tools, files } = await fixture(t);
  files.set("/target with space/file", Buffer.alloc(128 * 1024));
  tools.fileHelper = fileHelper;
  tools.command = async () => ({
    exitCode: 0,
    output: JSON.stringify({
      schema: 1,
      textEncoding: "utf8",
      sha256: "bad",
      size: 10,
    }),
  });
  assert.match((await tools.nativeCall("Read", { file_path: "file" })).deny, /Invalid/);
  assert.deepEqual(tools.state.reads, {});
});

test("small files retain two native RPCs without a utility startup", async (t) => {
  const { tools, files, calls } = await fixture(t);
  tools.fileHelper = fileHelper;
  tools.command = () => {
    throw new Error("Short Read must not start a utility");
  };
  files.set("/target with space/file", Buffer.from("short\n"));
  assert.equal((await tools.nativeCall("Read", { file_path: "file" })).deny, undefined);
  assert.deepEqual(
    calls.map((call) => call.method),
    ["fs/getMetadata", "fs/readFile"],
  );
});

test("retained range helpers fall back to a fresh correctly decoded UTF-16 read", async (t) => {
  const { tools, files, calls } = await fixture(t);
  tools.fileHelper = fileHelper;
  const original = Buffer.concat([
    Buffer.from([0xff, 0xfe]),
    Buffer.from("line\n".repeat(15000), "utf16le"),
  ]);
  files.set("/target with space/file", original);
  let ranged = false;
  tools.command = async () => {
    ranged = true;
    return {
      exitCode: 0,
      output: JSON.stringify({ schema: 1, dataBase64: "" }),
    };
  };
  const read = await tools.nativeCall("Read", { file_path: "file", limit: 2 });
  assert.equal(ranged, true);
  assert.equal(read.result.file.content, "line\nline");
  assert.equal(read.context, undefined);
  assert.equal(calls.filter((call) => call.method === "fs/readFile").length, 1);
  files.set("/target with space/file", Buffer.concat([original, Buffer.from("changed")]));
  const edit = await tools.nativeCall("Edit", {
    file_path: "file",
    old_string: "line",
    new_string: "new",
    replace_all: true,
  });
  assert.match(edit.deny, /modified since read/);
});

test("an undelivered Read leaves the file unread, which natively may be written", async (t) => {
  const { tools, files } = await fixture(t);
  files.set("/target with space/file", Buffer.from("before"));
  const save = tools.save.bind(tools);
  tools.save = async () => {
    const error = new Error("Fixture storage failure");
    error.code = "EIO";
    throw error;
  };
  assert.match((await tools.nativeCall("Read", { file_path: "file" })).deny, /saved/);
  assert.deepEqual(tools.state.reads, {});
  tools.save = save;
  assert.equal(
    (
      await tools.nativeCall("Write", {
        file_path: "file",
        content: "written",
      })
    ).deny,
    undefined,
  );
  assert.equal(files.get("/target with space/file").toString(), "written");
});

test("bounded read stamps expire, leaving the file unread as natively", async (t) => {
  const { tools, files } = await fixture(t);
  const digest = "a".repeat(64);
  tools.remember("/target with space/old", digest);
  for (let index = 0; index < 80; index++) {
    tools.remember("/target with space/" + index + "x".repeat(10000), digest);
  }
  assert.ok(Buffer.byteLength(JSON.stringify(tools.state.reads)) <= 512 * 1024);
  assert.equal(tools.state.reads["/target with space/old"], undefined);
  files.set("/target with space/old", Buffer.from("original"));
  assert.equal(
    (
      await tools.nativeCall("Write", {
        file_path: "old",
        content: "written",
      })
    ).deny,
    undefined,
  );
  assert.equal(files.get("/target with space/old").toString(), "written");
});

test("failed atomic state replacement removes only its owned temporary file", async (t) => {
  const { tools, state } = await fixture(t);
  await mkdir(state);
  const unrelated = state + ".keep";
  await writeFile(unrelated, "keep");
  await assert.rejects(tools.save());
  assert.deepEqual((await readdir(join(state, ".."))).sort(), ["state.json", "state.json.keep"]);
  assert.equal(await readFile(unrelated, "utf8"), "keep");
});

test("concurrent failed Reads roll back before subsequent state saves", async (t) => {
  const { tools, state, files } = await fixture(t);
  await mkdir(state);
  files.set("/target with space/a", Buffer.from("a"));
  files.set("/target with space/b", Buffer.from("b"));
  const results = await Promise.all(
    ["a", "b"].map((file_path) => tools.nativeCall("Read", { file_path })),
  );
  assert.ok(results.every((result) => result.deny));
  assert.deepEqual(tools.state.reads, {});
  await rm(state, { recursive: true });
  await tools.save();
  assert.deepEqual(JSON.parse(await readFile(state, "utf8")).reads, {});
});

test("startup cleans dead-writer temporaries and preserves live writers and unrelated files", async (t) => {
  const { tools, state } = await fixture(t);
  const child = spawn(process.execPath, ["-e", ""], { stdio: "ignore" });
  const pid = child.pid;
  await once(child, "exit");
  const suffix = "12345678-1234-1234-1234-123456789abc";
  const dead = `${state}.${pid}.${suffix}`;
  const live = `${state}.${process.pid}.${suffix}`;
  const legacy = `${state}.${suffix}`;
  await writeFile(dead, "partial", { mode: 0o600 });
  await writeFile(live, "live", { mode: 0o600 });
  await writeFile(legacy, "unowned", { mode: 0o600 });
  await tools.load();
  await assert.rejects(readFile(dead), { code: "ENOENT" });
  assert.equal(await readFile(live, "utf8"), "live");
  assert.equal(await readFile(legacy, "utf8"), "unowned");
});

test("closed private utility records expire without deleting user task handles", async (t) => {
  const { tools, connection } = await fixture(t);
  const user = "user-task";
  tools.state.jobs[user] = { afterSeq: null, exited: false };
  connection.call = async (method, params) => {
    if (method === "process/start") return { processId: params.processId };
    assert.equal(method, "process/read");
    return { chunks: [], closed: true, exited: true, exitCode: 0 };
  };
  for (let index = 0; index < 20; index++) await tools.command(["true"]);
  assert.deepEqual(Object.keys(tools.state.jobs), [user]);
});

test("quiet output retains the cancellation-compatible one-second wait bound", async (t) => {
  const { tools, connection } = await fixture(t);
  let clock = 0;
  const waits = [];
  const original = Date.now;
  tools.state.jobs.quiet = { afterSeq: null, exited: false };
  connection.call = async (method, params) => {
    assert.equal(method, "process/read");
    waits.push(params.waitMs);
    clock += params.waitMs;
    return {
      chunks: [],
      exited: clock >= 60000,
      closed: clock >= 60000,
      exitCode: clock >= 60000 ? 0 : null,
    };
  };
  try {
    Date.now = () => clock;
    assert.equal((await tools.collectOutput("quiet", 120000)).exitCode, 0);
  } finally {
    Date.now = original;
  }
  assert.deepEqual(waits, Array(60).fill(1000));
});

test("a quiet command waits on notifications instead of polling every second", async (t) => {
  const { tools, connection } = await fixture(t);
  const listeners = new Set();
  connection.listeners = listeners;
  tools.state.jobs.quiet = { afterSeq: null, exited: false };
  const waits = [];
  let reads = 0;
  let exited = false;
  connection.call = async (method, params) => {
    assert.equal(method, "process/read");
    waits.push(params.waitMs);
    reads++;
    if (params.waitMs > 0) {
      await new Promise((resolve) => setTimeout(resolve, 5));
    }
    // The process exits while the reader waits after its fourth (quiet)
    // read; the exit notification wakes it at once.
    if (reads === 4) {
      setTimeout(() => {
        exited = true;
        for (const listener of listeners) {
          listener({
            method: "process/exited",
            params: { processId: "quiet" },
          });
        }
      }, 50);
    }
    return { chunks: [], exited, closed: exited, exitCode: exited ? 0 : null };
  };
  const started = Date.now();
  assert.equal((await tools.collectOutput("quiet", 120000)).exitCode, 0);
  assert.ok(Date.now() - started < 5000, "the exit notification did not end the wait");
  // Three bounded reads, then two notification-driven reads that never wait.
  assert.deepEqual(waits, [1000, 1000, 1000, 0, 0]);
});

test("only small valid text deltas travel inside the hook snapshot command", () => {
  assert.equal(hookInlineText(Buffer.from('{"a":"it\'s"}\n')), '{"a":"it\'s"}\n');
  assert.equal(hookInlineText(Buffer.from([0x7b, 0x00, 0x7d])), undefined);
  assert.equal(hookInlineText(Buffer.from([0x7b, 0xe2, 0x82])), undefined);
  assert.equal(hookInlineText(Buffer.from("x".repeat(65537))), undefined);
  // Quoting expands each apostrophe fourfold; the quoted form is bounded.
  assert.equal(hookInlineText(Buffer.from("'".repeat(20000))), undefined);
  assert.equal(hookInlineText(Buffer.from("a"), 0), undefined);
  const script = hookSnapshotScript(
    ["helper", "snapshot", "--", "c", "d e", "f"],
    "d e",
    "f",
    "x'y",
  );
  assert.match(
    script,
    /^set \+e\n\(umask 077 && set -C && printf '%s' 'x'\\''y' > 'd e'\) \|\| exit 1\n/,
  );
  assert.match(script, /\nrm -f -- 'd e' 'f\.cache' \|\| s=\$\(\(s \+ 100\)\)\nexit "\$s"$/);
  assert.match(
    hookSnapshotScript(["helper"], "d", "f", undefined, ["old 1"], "ack123"),
    /\nrm -f -- 'd' 'f\.cache' \|\| s=\$\(\(s \+ 100\)\)\nunset -f rm 2>\/dev\/null; command rm -f -- 'old 1' 2>\/dev\/null; _ok=1; for _p in 'old 1'; do \[ ! -e "\$_p" \] && \[ ! -L "\$_p" \] \|\| _ok=0; done; \[ "\$_ok" = 1 \] && printf 'COWBOY_STALE_OK:%s\\n' 'ack123'\nexit "\$s"$/,
  );
  assert.doesNotMatch(hookSnapshotScript(["helper"], "d", "f", undefined), /printf/);
});

test("the hook snapshot script cleans up under errexit and reports a failed removal", async (t) => {
  const directory = await mkdtemp(join(tmpdir(), "cowboy-hook-script-"));
  t.after(() => rm(directory, { recursive: true, force: true }));
  const delta = join(directory, "copy.jsonl.delta");
  const copy = join(directory, "copy.jsonl");
  const run = (env) => {
    try {
      execFileSync(
        "sh",
        ["-e", "-c", hookSnapshotScript(["sh", "-c", "exit 75"], delta, copy, "x")],
        {
          env,
          stdio: "ignore",
        },
      );
      return 0;
    } catch (error) {
      return error.status;
    }
  };
  // An inherited errexit still removes the delta before the cache miss.
  assert.equal(run(process.env), 75);
  await assert.rejects(stat(delta));
  // Without rm the status says so, and the caller removes the files.
  const bin = join(directory, "bin");
  await mkdir(bin);
  const sh = execFileSync("sh", ["-c", "command -v sh"], { encoding: "utf8" }).trim();
  execFileSync("ln", ["-s", sh, join(bin, "sh")]);
  assert.equal(run({ PATH: bin }), 175);
  await stat(delta);
});

test("hook transcripts send only appended bytes to an executor without the file helper", async (t) => {
  const { tools, connection } = await fixture(t);
  // Small appends travel inside the snapshot command, which removes its own
  // files: no write or removal round trip of its own.
  const calls = [];
  connection.call = async (method) => {
    calls.push(method);
    return {};
  };
  const directory = await mkdtemp(join(tmpdir(), "cowboy-hook-snapshot-"));
  t.after(() => rm(directory, { recursive: true, force: true }));
  tools.shell = "/bin/sh";
  tools.fileHelper = undefined;
  let env = process.env;
  let sent = 0;
  tools.hookInputFile = async (path, bytes) => {
    sent += bytes.length;
    await writeFile(path, bytes);
  };
  tools.command = async (argv) => {
    try {
      execFileSync(argv[0], argv.slice(1), { env, stdio: "ignore" });
      return { exitCode: 0, closed: true, output: "" };
    } catch (error) {
      return { exitCode: error.status, closed: true, output: "" };
    }
  };
  const cache = join(directory, `transcript-${tools.state.binding}-main.cache`);
  const first = Buffer.from("x".repeat(200 * 1024));
  await tools.hookTranscript(first, join(directory, "one.jsonl"), undefined);
  assert.equal(sent, first.length);
  assert.deepEqual(await readFile(join(directory, "one.jsonl")), first);

  const second = Buffer.concat([first, Buffer.from("appended\n")]);
  await tools.hookTranscript(second, join(directory, "two.jsonl"), undefined);
  assert.equal(sent, first.length);
  assert.deepEqual(await readFile(join(directory, "two.jsonl")), second);
  assert.deepEqual(await readFile(join(directory, "one.jsonl")), first);
  assert.deepEqual(await readFile(cache), second);
  assert.equal((await stat(cache)).mode & 0o777, 0o600);

  // A lost cache is an explicit miss: the whole transcript once more.
  await rm(cache);
  const third = Buffer.concat([second, Buffer.from("more\n")]);
  sent = 0;
  await tools.hookTranscript(third, join(directory, "three.jsonl"), undefined);
  assert.equal(sent, third.length);
  assert.deepEqual(await readFile(join(directory, "three.jsonl")), third);

  // Without sha256sum or shasum the same snapshot verifies with cksum:
  // one full base in the new digest, then only appends again.
  const bin = join(directory, "bin");
  await mkdir(bin);
  for (const tool of ["awk", "cat", "cksum", "cut", "mv", "rm"]) {
    const path = execFileSync("sh", ["-c", `command -v ${tool}`], {
      encoding: "utf8",
    }).trim();
    execFileSync("ln", ["-s", path, join(bin, tool)]);
  }
  env = { ...process.env, PATH: bin };
  const fourth = Buffer.concat([third, Buffer.from("last\n")]);
  sent = 0;
  await tools.hookTranscript(fourth, join(directory, "four.jsonl"), undefined);
  assert.equal(sent, fourth.length);
  assert.deepEqual(await readFile(join(directory, "four.jsonl")), fourth);
  assert.equal(tools.hookDigestKind, "cksum");
  sent = 0;
  const fifth = Buffer.concat([fourth, Buffer.from("tail\n")]);
  await tools.hookTranscript(fifth, join(directory, "five.jsonl"), undefined);
  assert.equal(sent, 0);
  assert.deepEqual(await readFile(join(directory, "five.jsonl")), fifth);
  // A restarted runtime continues from the saved base, not a full copy.
  const restarted = new WorkspaceTools(
    tools.connection,
    {
      workspace: { cwd: "/target with space" },
      environment: { id: "fixture" },
    },
    tools.statePath,
  );
  await restarted.load();
  Object.assign(restarted, {
    shell: tools.shell,
    hookDigestKind: "cksum",
    hookInputFile: tools.hookInputFile,
    command: tools.command,
  });
  sent = 0;
  const sixth = Buffer.concat([fifth, Buffer.from("more\n")]);
  await restarted.hookTranscript(sixth, join(directory, "six.jsonl"));
  assert.equal(sent, 0);
  assert.deepEqual(await readFile(join(directory, "six.jsonl")), sixth);
  assert.deepEqual(calls, []);
  assert.deepEqual(
    (await readdir(directory)).filter(
      (name) => /\.(delta|cache)$/.test(name) && !name.startsWith("transcript-"),
    ),
    [],
  );
});

test("a cancellation the executor has long not known ends instead of polling forever", async (t) => {
  const { tools, connection } = await fixture(t);
  let known = false;
  const calls = [];
  connection.call = async (method, params) => {
    calls.push(method);
    if (method === "process/read" && known) {
      return { chunks: [], closed: false };
    }
    if (method === "process/terminate" || method === "process/read") {
      throw Object.assign(new Error("refused"), {
        remote: {
          code: -32600,
          message: `unknown process id ${params.processId}`,
        },
      });
    }
    return {};
  };
  const id = "lost-start";
  tools.state.jobs[id] = {
    afterSeq: null,
    exited: false,
    cancelRequested: true,
    stopped: true,
  };
  // While the start is unsettled, unknown is not evidence.
  tools.startingForeground.set(id, new Promise(() => {}));
  await tools.reconcileCancellation(id);
  assert.equal(tools.state.jobs[id].unknownSince, undefined);
  tools.startingForeground.delete(id);

  await tools.reconcileCancellation(id);
  const since = tools.state.jobs[id].unknownSince;
  assert.ok(since > 0);
  await tools.reconcileCancellation(id);
  assert.equal(tools.state.jobs[id].unknownSince, since);

  // Seen again: the window starts over.
  known = true;
  await tools.reconcileCancellation(id);
  assert.equal(tools.state.jobs[id].unknownSince, undefined);
  assert.equal(tools.state.jobs[id].cancelRequested, true);
  known = false;
  await tools.reconcileCancellation(id);
  tools.state.jobs[id].unknownSince = Date.now() - UNKNOWN_PROCESS_SETTLED_MS - 1;
  calls.length = 0;
  await tools.reconcileCancellation(id);
  assert.equal(tools.state.jobs[id], undefined);
  const saved = JSON.parse(await readFile(tools.statePath, "utf8"));
  assert.equal(saved.jobs[id], undefined);
  calls.length = 0;
  await tools.reconcileCancellations();
  assert.deepEqual(calls, []);
});

async function fixture(t, { keeper = false } = {}) {
  const directory = await mkdtemp(join(tmpdir(), "cowboy-claude-tools-"));
  t.after(() => rm(directory, { recursive: true, force: true }));
  const files = new Map();
  const calls = [];
  const connection = {
    async call(method, params) {
      calls.push({ method, params });
      const path = params.path ? fileURLToPath(params.path) : "";
      if (method === "fs/createDirectory") return {};
      if (method === "fs/writeFile") {
        files.set(path, Buffer.from(params.dataBase64, "base64"));
        return {};
      }
      if (!files.has(path)) {
        const error = new Error("Missing fixture file");
        error.remote = { code: -32000, message: "No such file" };
        throw error;
      }
      if (method === "fs/getMetadata") {
        return {
          isFile: true,
          size: files.get(path).length,
        };
      }
      if (method === "fs/readFile") {
        return {
          dataBase64: files.get(path).toString("base64"),
        };
      }
      throw new Error("Unexpected fixture operation");
    },
  };
  const binding = {
    workspace: { cwd: "/target with space" },
    environment: { id: "fixture", ...(keeper ? { incarnation: "keeper-incarnation" } : {}) },
  };
  if (keeper) connection.sessionId = "target-keeper";
  const state = join(directory, "state.json");
  const tools = new WorkspaceTools(connection, binding, state);
  await tools.load();
  return { tools, files, calls, connection, binding, state };
}

async function keeperFixture(t) {
  const setup = await fixture(t, { keeper: true });
  // Exercise the actual reconciler deterministically, without a wall-clock
  // timer racing the fixture's process results.
  setup.tools.scheduleCancellations = () => {};
  const nativeStops = [];
  setup.tools.onTaskExitConfirmed = (target) => nativeStops.push(target);
  return { ...setup, nativeStops };
}

async function bindMirror(tools, id, fields = {}) {
  tools.state.jobs[id] = { afterSeq: null, exited: false, ...fields };
  const nativeTaskId = "native-" + id;
  const owner = "native-session";
  await tools.bindTaskMirror({
    id,
    nativeTaskId,
    toolUseId: "tool-" + id,
    ownerSessionId: owner,
  });
  return { id, nativeTaskId, owner, generation: tools.state.jobs[id].mirror.generation };
}

async function keeperStatuses(tools, fresh = true) {
  const report = await tools.keeperTaskList("native-session");
  assert.equal(report.fresh, fresh);
  return Object.fromEntries(
    report.tasks.map((task) => [task.task_id, [task.status, task.can_cancel_terminal]]),
  );
}

const processResult = (closed, exitCode = 143) => ({
  chunks: [],
  closed,
  exited: closed,
  exitCode: closed ? exitCode : null,
});

test("deadline during a held output read preserves the native receipt and cancellation proof", async (t) => {
  const { tools, connection, nativeStops, state } = await keeperFixture(t);
  const { id, nativeTaskId } = await bindMirror(tools, "deadline-read", { command: "wait" });
  const reading = Promise.withResolvers();
  const release = Promise.withResolvers();
  connection.call = async (method, params, options) => {
    if (method === "process/terminate") return {};
    assert.equal(method, "process/read");
    if (options?.cleanup) return processResult(true);
    reading.resolve();
    await release.promise;
    return {
      ...processResult(true),
      chunks:
        params.afterSeq === null
          ? [{ seq: 1, stream: "stdout", chunk: Buffer.from("last").toString("base64") }]
          : [],
    };
  };
  const collecting = tools.collect(id, 1);
  await reading.promise;
  assert.equal(await tools.stopAtNativeDeadline(id), true);
  release.resolve();
  assert.equal((await collecting).output, "last");
  const job = JSON.parse(await readFile(state, "utf8")).jobs[id];
  assert.equal(job.afterSeq, 1);
  assert.equal(job.command, undefined);
  assert.equal(job.stopped, true);
  assert.equal(job.terminationCause, "owner_cancelled");
  assert.equal(job.nativeEnded, "deadline");
  assert.equal(job.targetExitConfirmed, true);
  assert.equal(job.nativeStopAcknowledged, true);
  assert.equal(job.cancelRequested, false);
  assert.equal(tools.taskMirrorState(id, nativeTaskId), "acknowledged");
  assert.deepEqual(await keeperStatuses(tools), { [id]: ["stopped", false] });
  assert.deepEqual(nativeStops, []);
});

test("confirmation and acknowledgement during a model TaskStop collect survive the cursor save", async (t) => {
  const { tools, connection, state, nativeStops } = await keeperFixture(t);
  const { id, nativeTaskId } = await bindMirror(tools, "model-read", { command: "wait" });
  const reading = Promise.withResolvers();
  const release = Promise.withResolvers();
  let closed = false;
  connection.call = async (method, _params, options) => {
    if (method === "process/terminate") return {};
    assert.equal(method, "process/read");
    if (options?.cleanup) return processResult(closed);
    reading.resolve();
    await release.promise;
    return processResult(true);
  };
  const stopping = tools.nativeCall("TaskStop", { task_id: id });
  await reading.promise;
  assert.equal(tools.taskMirrorState(id, nativeTaskId), "cancel_requested");
  closed = true;
  await tools.reconcileCancellations();
  assert.deepEqual(nativeStops, [{ id, nativeTaskId }]);
  assert.equal(tools.taskMirrorState(id, nativeTaskId), "confirmed_cancelled");
  await tools.acknowledgeTaskMirrorStop(id, nativeTaskId);
  release.resolve();
  assert.match((await stopping).result.message, /Successfully stopped/);
  const job = JSON.parse(await readFile(state, "utf8")).jobs[id];
  assert.equal(job.targetExitConfirmed, true);
  assert.equal(job.nativeStopAcknowledged, true);
  assert.equal(job.terminationCause, "owner_cancelled");
  assert.equal(job.cancelRequested, false);
  assert.deepEqual(await keeperStatuses(tools), { [id]: ["stopped", false] });
});

test("a held collect cannot restore a removed job or erase a new mirror binding", async (t) => {
  const { tools, connection } = await keeperFixture(t);
  for (const remove of [true, false]) {
    const id = remove ? "removed" : "new-mirror";
    tools.state.jobs[id] = { afterSeq: null, exited: false };
    const reading = Promise.withResolvers();
    const release = Promise.withResolvers();
    connection.call = async () => {
      reading.resolve();
      await release.promise;
      return processResult(true, 0);
    };
    const collecting = tools.collect(id, 1);
    await reading.promise;
    if (remove) {
      await tools.save(() => {
        const previous = tools.state.jobs[id];
        delete tools.state.jobs[id];
        return () => (tools.state.jobs[id] = previous);
      });
    } else {
      await tools.bindTaskMirror({
        id,
        nativeTaskId: "new-native",
        toolUseId: "tool-new",
        ownerSessionId: "native-session",
      });
    }
    release.resolve();
    await collecting;
    if (remove) assert.equal(tools.state.jobs[id], undefined);
    else assert.equal(tools.state.jobs[id].mirror.nativeTaskId, "new-native");
  }
});

test("native deadline stays stopping until later target confirmation, with no native stop", async (t) => {
  const { tools, connection, nativeStops } = await keeperFixture(t);
  const target = await bindMirror(tools, "deadline-late");
  const { id, nativeTaskId } = target;
  let closed = false;
  connection.call = async (method) => {
    if (method === "process/terminate") return {};
    assert.equal(method, "process/read");
    return processResult(closed);
  };
  assert.equal(await tools.stopAtNativeDeadline(id), false);
  assert.equal(tools.state.jobs[id].nativeEnded, "deadline");
  assert.equal(tools.taskMirrorState(id, nativeTaskId), "cancel_requested");
  t.mock.timers.enable({ apis: ["Date"] });
  // Even more than the forgotten-process window is not proof if the target
  // is still known and has not confirmed exit.
  t.mock.timers.tick(UNKNOWN_PROCESS_SETTLED_MS * 2);
  await tools.reconcileCancellations();
  assert.deepEqual(await keeperStatuses(tools), { [id]: ["stopping", false] });
  assert.equal(tools.state.jobs[id].targetExitConfirmed, undefined);
  await assert.rejects(tools.stopKeeperTask(target), /already ended/);
  closed = true;
  await tools.reconcileCancellations();
  assert.equal(tools.taskMirrorState(id, nativeTaskId), "acknowledged");
  assert.deepEqual(await keeperStatuses(tools), { [id]: ["stopped", false] });
  assert.equal(tools.nativeKeeperStopTarget(nativeTaskId), undefined);
  await assert.rejects(tools.stopKeeperTask(target), /already ended/);
  assert.deepEqual(nativeStops, []);
});

test("a deadline immediately acknowledges a previously confirmed cancellation", async (t) => {
  const { tools, connection, nativeStops } = await keeperFixture(t);
  const { id, nativeTaskId } = await bindMirror(tools, "deadline-confirmed");
  connection.call = async (method) => (method === "process/terminate" ? {} : processResult(true));
  await tools.cancelTasks([id]);
  assert.equal(tools.taskMirrorState(id, nativeTaskId), "confirmed_cancelled");
  assert.deepEqual(nativeStops, [{ id, nativeTaskId }]);
  connection.call = async () => assert.fail("confirmed exit needs no more target calls");
  assert.equal(await tools.stopAtNativeDeadline(id), true);
  assert.equal(tools.taskMirrorState(id, nativeTaskId), "acknowledged");
  assert.deepEqual(await keeperStatuses(tools), { [id]: ["stopped", false] });
  assert.equal(nativeStops.length, 1);
});

for (const timing of ["before", "after"]) {
  test(`keeper lifetime lost ${timing} a native deadline settles without a native stop`, async (t) => {
    const { tools, connection, nativeStops } = await keeperFixture(t);
    const { id, nativeTaskId } = await bindMirror(tools, "deadline-lifetime");
    if (timing === "after") {
      connection.call = async (method) =>
        method === "process/terminate" ? {} : processResult(false);
      assert.equal(await tools.stopAtNativeDeadline(id), false);
      assert.deepEqual(await keeperStatuses(tools), { [id]: ["stopping", false] });
    }
    tools.lostKeeperSession = connection.sessionId;
    connection.closed = true;
    connection.call = async () => assert.fail("lost target lifetime must not be queried");
    if (timing === "before") assert.equal(await tools.stopAtNativeDeadline(id), true);
    else await tools.reconcileCancellations();
    assert.equal(tools.state.jobs[id].targetExitConfirmed, true);
    assert.equal(tools.state.jobs[id].nativeStopAcknowledged, true);
    assert.deepEqual(await keeperStatuses(tools), {
      [id]: [timing === "before" ? "interrupted" : "stopped", false],
    });
    assert.equal(tools.nativeKeeperStopTarget(nativeTaskId), undefined);
    assert.deepEqual(nativeStops, []);
  });
}

test("deadline after an ended target and ordinary natural completion both report done", async (t) => {
  const { tools, connection, nativeStops } = await keeperFixture(t);
  await bindMirror(tools, "closed", { closed: true, exitCode: 0 });
  await bindMirror(tools, "ended", { ended: true });
  await bindMirror(tools, "natural", { closed: true, endRead: true, exitCode: 0 });
  connection.call = async () => assert.fail("ended output must not be queried");
  assert.equal(await tools.stopAtNativeDeadline("closed"), true);
  assert.equal(await tools.stopAtNativeDeadline("ended"), true);
  assert.deepEqual(await tools.waitTask("natural", null, 1, true), {
    closed: true,
    exitCode: 0,
    terminationCause: "natural_exit",
  });
  assert.deepEqual(await keeperStatuses(tools), {
    closed: ["done", false],
    ended: ["done", false],
    natural: ["done", false],
  });
  assert.deepEqual(nativeStops, []);
});

for (const deadline of [false, true]) {
  test(`unknown mirrored target settles only after the retention window (deadline=${deadline})`, async (t) => {
    const { tools, connection, nativeStops, state } = await keeperFixture(t);
    const { id, nativeTaskId } = await bindMirror(tools, "unknown");
    const mirror = tools.state.jobs[id].mirror;
    let known = false;
    connection.call = async (method) => {
      if (method === "process/terminate") return {};
      assert.equal(method, "process/read");
      if (known) return processResult(false);
      throw Object.assign(new Error("refused"), { remote: { message: "unknown process" } });
    };
    t.mock.timers.enable({ apis: ["Date"] });
    if (deadline) assert.equal(await tools.stopAtNativeDeadline(id), false);
    else assert.deepEqual(await tools.cancelTasks([id]), [id]);
    t.mock.timers.tick(UNKNOWN_PROCESS_SETTLED_MS - 1);
    await tools.reconcileCancellations();
    assert.deepEqual(await keeperStatuses(tools), { [id]: ["stopping", false] });
    // An intervening known process resets the entire proof window.
    known = true;
    await tools.reconcileCancellations();
    assert.equal(tools.state.jobs[id].unknownSince, undefined);
    known = false;
    await tools.reconcileCancellations();
    t.mock.timers.tick(UNKNOWN_PROCESS_SETTLED_MS - 1);
    await tools.reconcileCancellations();
    assert.equal(tools.taskMirrorState(id, nativeTaskId), "cancel_requested");
    t.mock.timers.tick(1);
    await tools.reconcileCancellations();
    const job = JSON.parse(await readFile(state, "utf8")).jobs[id];
    assert.deepEqual(job.mirror, mirror);
    assert.equal(job.cancelRequested, false);
    assert.equal(job.targetExitConfirmed, true);
    assert.equal(job.nativeStopAcknowledged === true, deadline);
    assert.equal(
      tools.taskMirrorState(id, nativeTaskId),
      deadline ? "acknowledged" : "confirmed_cancelled",
    );
    assert.deepEqual(nativeStops, deadline ? [] : [{ id, nativeTaskId }]);
    assert.deepEqual(await keeperStatuses(tools), {
      [id]: deadline ? ["stopped", false] : ["stopping", true],
    });
  });
}

test("cold resume settles old stopped mirrors only on target exit proof", async (t) => {
  const { tools, connection, binding, state } = await keeperFixture(t);
  // A previous cursor save could leave a stopped job with neither the
  // cancellation intent nor cause. Even when its output is drained, keep it.
  await bindMirror(tools, "old-pending", {
    stopped: true,
    closed: true,
    endRead: true,
    cancelRequested: false,
  });
  for (let i = 0; i < 70; i++) {
    tools.state.jobs["finished-" + i] = { closed: true, endRead: true };
  }
  const confirmed = {
    stopped: true,
    terminationCause: "owner_cancelled",
    targetExitConfirmed: true,
    cancelRequested: false,
  };
  await bindMirror(tools, "old-confirmed", confirmed);
  await bindMirror(tools, "old-ack", { ...confirmed, nativeStopAcknowledged: true });
  let closed = false;
  const reads = [];
  connection.call = async (method, params) => {
    if (method === "process/terminate") return {};
    assert.equal(method, "process/read");
    reads.push(params.processId);
    return processResult(closed);
  };
  const resumed = new WorkspaceTools(connection, binding, state);
  resumed.scheduleCancellations = () => {};
  await resumed.load();
  assert.notEqual(resumed.incarnation, tools.incarnation);
  assert.equal(resumed.state.jobs["old-pending"].cancelRequested, true);
  assert.equal(resumed.state.jobs["old-pending"].targetExitConfirmed, undefined);
  assert.deepEqual(await keeperStatuses(resumed, false), {
    "old-pending": ["stopping", false],
    "old-confirmed": ["interrupted", false],
    "old-ack": ["stopped", false],
  });
  assert.deepEqual(reads, ["old-pending"]);
  closed = true;
  await resumed.reconcileCancellations();
  assert.equal(resumed.state.jobs["old-pending"].targetExitConfirmed, true);
  assert.equal(resumed.state.jobs["old-pending"].terminationCause, "lifetime_lost");
  assert.deepEqual(await keeperStatuses(resumed), {
    "old-pending": ["interrupted", false],
    "old-confirmed": ["interrupted", false],
    "old-ack": ["stopped", false],
  });
  const saved = JSON.parse(await readFile(state, "utf8"));
  assert.equal(saved.jobs["old-pending"].terminationCause, "lifetime_lost");
  assert.deepEqual(reads, ["old-pending", "old-pending"]);
});

test("unmirrored deadline retains ordinary cancellation and waiter behavior", async (t) => {
  const { tools, connection, nativeStops } = await keeperFixture(t);
  tools.state.jobs.unmirrored = { afterSeq: null, exited: false };
  connection.call = async (method) => (method === "process/terminate" ? {} : processResult(true));
  assert.equal(await tools.stopAtNativeDeadline("unmirrored"), true);
  assert.equal(tools.state.jobs.unmirrored.nativeEnded, undefined);
  assert.equal(tools.state.jobs.unmirrored.nativeStopAcknowledged, undefined);
  assert.deepEqual(await tools.waitTask("unmirrored", null, 1), { stopped: true });
  assert.deepEqual(await keeperStatuses(tools), {});
  assert.deepEqual(nativeStops, []);
});

test("interrupt includes foreground starts whose acknowledgement is still pending", async (t) => {
  const { tools, connection } = await fixture(t);
  const admitted = Promise.withResolvers();
  const acknowledge = Promise.withResolvers();
  const terminated = Promise.withResolvers();
  const stops = [];
  connection.call = async (method, params) => {
    if (method === "process/start") {
      admitted.resolve(params.processId);
      await acknowledge.promise;
      return { processId: params.processId };
    }
    if (method === "process/terminate") {
      stops.push(params.processId);
      terminated.resolve();
      return {};
    }
    if (method === "process/read") {
      await terminated.promise;
      return { chunks: [], exited: true, closed: true, exitCode: 143 };
    }
    throw new Error(`Unexpected ${method}`);
  };
  const running = tools.call("bash", { command: "sleep 600" });
  const id = await admitted.promise;
  const interrupt = tools.cancelForeground();
  acknowledge.resolve();
  await interrupt;
  assert.deepEqual(stops, [id]);
  await running;
  assert.equal(tools.foreground.size, 0);
});

test("with background work off, a command ends with its call", async (t) => {
  for (const off of [false, true]) {
    const { tools, connection } = await fixture(t);
    tools.shell = "/bin/bash";
    tools.backgroundOff = off;
    const methods = [];
    let stopped = false;
    connection.call = async (method, params) => {
      methods.push(method);
      if (method === "process/start") return { processId: params.processId };
      if (/terminate|cancel|kill|signal/i.test(method)) stopped = true;
      if (method === "process/read") {
        return { chunks: [], exited: stopped, closed: stopped, exitCode: stopped ? 143 : null };
      }
      return {};
    };
    const moved = await tools.call("bash", { command: "sleep 9", timeout: 5 });
    if (!off) {
      assert.ok(moved.task?.id, "natively it goes on in the background");
      continue;
    }
    assert.equal(moved.isError, true);
    assert.equal(moved.task, undefined);
    assert.match(moved.content[0].text, /Command reached its 1s timeout/);
    assert.equal(stopped, true, methods.join());
    methods.length = 0;
    const refused = await tools.call("bash", { command: "true", run_in_background: true });
    assert.equal(refused.isError, true);
    assert.match(refused.content[0].text, /Background work is turned off/);
    assert.ok(!methods.includes("process/start"));
  }
});

test("a Bash timeout above the maximum is clamped as native does", async (t) => {
  const { tools, connection } = await fixture(t);
  tools.shell = "/bin/bash";
  connection.call = async (method, params) => {
    if (method === "process/start") return { processId: params.processId };
    if (method === "process/read") {
      return { chunks: [], exited: true, closed: true, exitCode: 0 };
    }
    return {};
  };
  for (const run_in_background of [false, true]) {
    const result = await tools.call("bash", {
      command: "true",
      timeout: 9000000,
      run_in_background,
    });
    assert.doesNotMatch(result.content[0].text, /Invalid tool limit/);
  }
  const invalid = await tools.call("bash", { command: "true", timeout: 0 });
  assert.match(
    invalid.content[0].text,
    /Invalid tool limit: timeout must be an integer from 1 to 600000/,
  );
});

test("a changed file is refused until read again, including after cold resume", async (t) => {
  const { tools, files, connection, binding, state } = await fixture(t);
  files.set("/target with space/file", Buffer.from("before\n"));
  await tools.call("read", { file_path: "file" });
  files.set("/target with space/file", Buffer.from("external\n"));
  const resumed = new WorkspaceTools(connection, binding, state);
  await resumed.load();
  const refused = await resumed.call("write", {
    file_path: "file",
    content: "lost",
  });
  assert.equal(refused.isError, true);
  assert.match(refused.content[0].text, /modified since read/);
  assert.equal(files.get("/target with space/file").toString(), "external\n");
  await resumed.call("read", { file_path: "file" });
  assert.equal(
    (
      await resumed.call("edit", {
        file_path: "file",
        old_string: "external",
        new_string: "after",
      })
    ).isError,
    false,
  );
  const foreign = new WorkspaceTools(
    connection,
    {
      ...binding,
      environment: { id: "foreign" },
    },
    state,
  );
  await assert.rejects(foreign.load(), /another execution environment/);
});

test("quoted paths, CRLF, Unicode and literal replacement strings retain their bytes", async (t) => {
  const { tools, files } = await fixture(t);
  const path = "child/quoted '\" $() 中文.txt";
  assert.equal(
    (
      await tools.call("write", {
        file_path: path,
        content: "\uFEFFfirst\r\nsecond\r\n",
      })
    ).isError,
    false,
  );
  assert.equal(
    (
      await tools.call("edit", {
        file_path: path,
        old_string: "first\nsecond\n",
        new_string: "🐎 $& $` $'\nnext\n",
      })
    ).isError,
    false,
  );
  assert.equal(files.get("/target with space/" + path).toString(), "\uFEFF🐎 $& $` $'\r\nnext\r\n");
});

test("native file results expose target paths and exact diffs, including EOF changes", async (t) => {
  const { tools, files } = await fixture(t);
  files.set("/target with space/file", Buffer.from("before"));
  const read = await tools.nativeCall("Read", { file_path: "file" });
  // As natively, results name the file as the call did.
  assert.equal(read.result.file.filePath, "file");
  assert.equal(read.result.file.content, "before");
  const edit = await tools.nativeCall("Edit", {
    file_path: "file",
    old_string: "before",
    new_string: "after\n",
  });
  assert.deepEqual(edit.result.structuredPatch, [
    {
      oldStart: 1,
      oldLines: 1,
      newStart: 1,
      newLines: 1,
      lines: ["-before", "\\ No newline at end of file", "+after"],
    },
  ]);
  files.set("/target with space/file", Buffer.from("external"));
  const refused = await tools.nativeCall("Write", {
    file_path: "file",
    content: "lost",
  });
  assert.match(refused.deny, /modified since read/);
  assert.equal(files.get("/target with space/file").toString(), "external");
});

test("native Read task handles retain output cursors across cold resume", async (t) => {
  const { tools, connection, binding, state } = await fixture(t);
  const id = "00000000-0000-0000-0000-000000000001";
  tools.state.jobs[id] = { afterSeq: null, exited: false };
  await tools.save();
  const resumed = new WorkspaceTools(connection, binding, state);
  await resumed.load();
  const cursors = [];
  connection.call = async (method, params) => {
    assert.equal(method, "process/read");
    cursors.push(params.afterSeq);
    return {
      chunks:
        params.afterSeq === null
          ? [
              {
                seq: 1,
                stream: "stdout",
                chunk: Buffer.from("done").toString("base64"),
              },
            ]
          : [],
      closed: true,
      exited: true,
      exitCode: 0,
    };
  };
  const path = TASK_OUTPUT_PREFIX + id;
  const first = await resumed.nativeCall("Read", { file_path: path });
  assert.equal(first.result.file.content, "done\nExit code: 0");
  const second = await resumed.nativeCall("Read", { file_path: path });
  assert.equal(second.result.file.content, "Exit code: 0");
  // A closed process is drained until a read returns nothing.
  assert.deepEqual(cursors, [null, 1, 1]);
  const unknown = await resumed.nativeCall("Read", {
    file_path: TASK_OUTPUT_PREFIX + "foreign",
  });
  assert.match(unknown.deny, /does not belong/);
  assert.equal(cursors.length, 3);
});

test("a finished background command's output outlives the executor forgetting it", async (t) => {
  const { tools, connection, binding, state } = await fixture(t);
  const id = "00000000-0000-0000-0000-000000000002";
  tools.state.jobs[id] = { afterSeq: null, exited: false };
  await tools.save();
  let forgotten = false;
  connection.call = async (method, params) => {
    assert.equal(method, "process/read");
    if (forgotten) {
      throw Object.assign(new Error("refused"), {
        remote: {
          code: -32600,
          message: `unknown process id ${params.processId}`,
        },
      });
    }
    return {
      chunks:
        params.afterSeq === null
          ? [
              {
                seq: 1,
                stream: "stdout",
                chunk: Buffer.from("built\n").toString("base64"),
              },
            ]
          : [],
      closed: true,
      exited: true,
      exitCode: 0,
    };
  };
  // The completion waiter sees the command end and keeps its output.
  assert.deepEqual(await tools.waitTask(id, null, 1000), {
    closed: true,
    exitCode: 0,
  });
  // More than 15 minutes later the executor no longer knows the process,
  // and the runtime may have restarted in between.
  forgotten = true;
  const resumed = new WorkspaceTools(connection, binding, state);
  await resumed.load();
  const path = TASK_OUTPUT_PREFIX + id;
  const first = await resumed.nativeCall("Read", { file_path: path });
  assert.equal(first.result.file.content, "built\nExit code: 0");
  assert.equal(resumed.state.jobs[id].retained, undefined);
  const second = await resumed.nativeCall("Read", { file_path: path });
  assert.equal(second.result.file.content, "Exit code: 0");
});

test("task output keeps split UTF-8 separate per stream across cold resume", async (t) => {
  const { tools, connection, binding, state } = await fixture(t);
  const id = "utf8-job";
  tools.state.jobs[id] = { afterSeq: null, exited: false };
  const stdout = Buffer.from("中");
  const stderr = Buffer.from("🐎");
  let sequence = 0;
  const chunk = (stream, bytes) => ({
    seq: ++sequence,
    stream,
    chunk: bytes.toString("base64"),
  });
  const responses = [
    {
      chunks: [
        chunk("stdout", stdout.subarray(0, 2)),
        chunk("stderr", Buffer.concat([Buffer.alloc(65534, 120), stderr.subarray(0, 2)])),
      ],
      closed: false,
      exited: false,
    },
    {
      chunks: [chunk("stdout", stdout.subarray(2)), chunk("stderr", stderr.subarray(2))],
      closed: true,
      exited: true,
      exitCode: 0,
    },
    { chunks: [], closed: true, exited: true, exitCode: 0 },
    {
      chunks: [],
      closed: true,
      exited: true,
      exitCode: 0,
    },
  ];
  connection.call = async (method) => {
    assert.equal(method, "process/read");
    return responses.shift();
  };
  const first = await tools.collect(id, 10000);
  assert.equal(first.output, "x".repeat(65534));
  const resumed = new WorkspaceTools(connection, binding, state);
  await resumed.load();
  const last = await resumed.collect(id, 10000);
  assert.equal(last.output, "中🐎");
  assert.equal((await resumed.collect(id, 10000)).output, "");
});

test("interleaved output and terminal incomplete UTF-8 do not corrupt other streams", async (t) => {
  const { tools, connection } = await fixture(t);
  tools.state.jobs.job = { afterSeq: null, exited: false };
  connection.call = async (_method, params) => ({
    chunks:
      params.afterSeq !== null
        ? []
        : [
            {
              seq: 1,
              stream: "stdout",
              chunk: Buffer.from([0xe4, 0xb8]).toString("base64"),
            },
            {
              seq: 2,
              stream: "stderr",
              chunk: Buffer.from("error").toString("base64"),
            },
            {
              seq: 3,
              stream: "stdout",
              chunk: Buffer.from([0xad, 0xf0, 0x9f]).toString("base64"),
            },
          ],
    exited: true,
    closed: true,
    exitCode: 1,
  });
  assert.equal((await tools.collect("job", 1000)).output, "error中�");
});

test("failed output state commit preserves the cursor for retry", async (t) => {
  const { tools, connection, state } = await fixture(t);
  tools.state.jobs.job = { afterSeq: null, exited: false };
  const cursors = [];
  connection.call = async (_method, params) => {
    cursors.push(params.afterSeq);
    return {
      chunks:
        params.afterSeq === null
          ? [
              {
                seq: 1,
                stream: "stdout",
                chunk: Buffer.from("retained").toString("base64"),
              },
            ]
          : [],
      exited: true,
      closed: true,
      exitCode: 0,
    };
  };
  // Actual atomic rename failure, after save's in-memory update has run.
  await mkdir(state);
  await assert.rejects(tools.collect("job", 1000));
  assert.deepEqual(tools.state.jobs.job, { afterSeq: null, exited: false });
  await rm(state, { recursive: true });
  assert.equal((await tools.collect("job", 1000)).output, "retained");
  assert.deepEqual(cursors, [null, 1, null, 1]);
});

test("byte-split output preserves BOMs and native invalid UTF-8 replacement", async (t) => {
  const { tools, connection } = await fixture(t);
  for (const bytes of [
    Buffer.from("\ufeff中文🐎\0end"),
    Buffer.from([0xe0, 0x80, 0x80, 0xff, 0xed, 0xa0, 0x80]),
    Buffer.from([0xf0, 0x90, 0x80]),
  ]) {
    tools.state.jobs.job = { afterSeq: null, exited: false };
    connection.call = async (_method, params) => ({
      chunks:
        params.afterSeq !== null
          ? []
          : Array.from(bytes, (byte, index) => ({
              seq: index + 1,
              stream: "stdout",
              chunk: Buffer.from([byte]).toString("base64"),
            })),
      exited: true,
      closed: true,
      exitCode: 0,
    });
    assert.equal((await tools.collect("job", 1000)).output, bytes.toString("utf8"));
  }
});

test("ambiguous edits and foreign task ids have no effects", async (t) => {
  const { tools, files, calls } = await fixture(t);
  files.set("/target with space/file", Buffer.from("one one"));
  await tools.call("read", { file_path: "file" });
  assert.equal(
    (
      await tools.call("edit", {
        file_path: "file",
        old_string: "one",
        new_string: "two",
      })
    ).isError,
    true,
  );
  assert.equal(files.get("/target with space/file").toString(), "one one");
  const before = calls.length;
  assert.equal((await tools.call("taskstop", { task_id: "foreign" })).isError, true);
  assert.equal(calls.length, before);
  assert.equal(
    (
      await tools.call("edit", {
        file_path: "file",
        old_string: "one",
        new_string: "two",
        replace_all: true,
      })
    ).isError,
    false,
  );
  assert.equal(files.get("/target with space/file").toString(), "two two");
});

test("tilde paths use executor home and share read stamps with absolute target paths", async (t) => {
  const { tools, files, connection, calls } = await fixture(t);
  connection.info = { userHomeDir: "file:///target%20home" };
  files.set("/target home/file", Buffer.from("before"));
  assert.equal(tools.path("~"), "/target home");
  assert.equal(tools.path("./~literal"), "/target with space/~literal");
  const read = await tools.nativeCall("Read", { file_path: "~/file" });
  assert.equal(read.result.file.filePath, "~/file");
  const edit = await tools.nativeCall("Edit", {
    file_path: "/target home/file",
    old_string: "before",
    new_string: "after",
  });
  assert.equal(edit.deny, undefined);
  assert.equal(files.get("/target home/file").toString(), "after");
  assert.ok(calls.every((call) => fileURLToPath(call.params.path).startsWith("/target home")));
  connection.info = {};
  assert.throws(() => tools.path("~/file"), /Target home is unavailable/);
  assert.throws(() => tools.path("~another/file"), /relative or absolute target path/);
});

test("Write refuses a previously read binary image without changing it", async (t) => {
  const { tools, files, calls } = await fixture(t);
  files.set("/target with space/pixel", Buffer.from("89504e470d0a1a0a0001020304", "hex"));
  // Native's own Read reads the local copy; this Read records the stamp.
  const read = await tools.nativeCall("Read", { file_path: "pixel" });
  assert.equal(read.result.type, "local_read");
  await tools.releaseLocal(read.localRead);
  const result = await tools.nativeCall("Write", {
    file_path: "pixel",
    content: "replacement\n",
  });
  assert.match(result.deny, /File has NUL bytes/);
  assert.equal(files.get("/target with space/pixel").toString("hex"), "89504e470d0a1a0a0001020304");
  assert.equal(calls.filter((call) => call.method === "fs/writeFile").length, 0);
});

test("failed post-write state commit requires a fresh Read before another edit", async (t) => {
  const { tools, files, state } = await fixture(t);
  files.set("/target with space/file", Buffer.from("before"));
  await tools.nativeCall("Read", { file_path: "file" });
  const stamp = tools.state.reads["/target with space/file"];
  await rm(state);
  await mkdir(state);
  const result = await tools.nativeCall("Write", {
    file_path: "file",
    content: "after",
  });
  assert.match(result.deny, /could not be saved/);
  assert.equal(files.get("/target with space/file").toString(), "after");
  assert.equal(tools.state.reads["/target with space/file"], stamp);
  await rm(state, { recursive: true });
  await tools.save();
  const edit = await tools.nativeCall("Edit", {
    file_path: "file",
    old_string: "after",
    new_string: "lost",
  });
  assert.match(edit.deny, /modified since read/);
  assert.equal(files.get("/target with space/file").toString(), "after");
  await tools.nativeCall("Read", { file_path: "file" });
  assert.equal(
    (
      await tools.nativeCall("Edit", {
        file_path: "file",
        old_string: "after",
        new_string: "confirmed",
      })
    ).deny,
    undefined,
  );
});

test("read images as binary content and preserve notebook metadata", async (t) => {
  const { tools, files } = await fixture(t);
  const image = Buffer.from("89504e470d0a1a0a0001020304", "hex");
  files.set("/target with space/pixel", image);
  // Native's own Read reads a private local copy of the target bytes.
  const read = await tools.call("read", { file_path: "pixel" });
  assert.equal(read.localTarget, "/target with space/pixel");
  assert.deepEqual(await readFile(read.localRead), image);
  assert.equal((await stat(read.localRead)).mode & 0o777, 0o600);
  await tools.releaseLocal(read.localRead);
  await assert.rejects(stat(read.localRead));
  // Only files in the local directory are released.
  await tools.releaseLocal("/target with space/book.ipynb");
  files.set(
    "/target with space/book.ipynb",
    Buffer.from(
      JSON.stringify({
        nbformat: 4,
        metadata: { preserve: true },
        cells: [
          {
            id: "cell",
            cell_type: "code",
            metadata: {},
            source: ["before"],
            outputs: [],
          },
        ],
      }),
    ),
  );
  await tools.call("read", { file_path: "book.ipynb" });
  assert.equal(
    (
      await tools.call("notebookedit", {
        notebook_path: "book.ipynb",
        cell_id: "cell",
        new_source: "print('中文')\n",
      })
    ).isError,
    false,
  );
  const notebook = JSON.parse(files.get("/target with space/book.ipynb"));
  assert.deepEqual(notebook.metadata, { preserve: true });
  assert.deepEqual(notebook.cells[0].source, ["print('中文')\n"]);
});

test("concurrent state saves retain the latest read stamps", async (t) => {
  const { tools, state } = await fixture(t);
  tools.state.reads.first = "first";
  const first = tools.save();
  tools.state.reads.second = "second";
  await Promise.all([first, tools.save()]);
  assert.deepEqual(JSON.parse(await readFile(state)).reads, {
    first: "first",
    second: "second",
  });
});

test("a NotebookEdit still requires a Read, as natively", async (t) => {
  const { tools, files } = await fixture(t);
  const notebook = JSON.stringify({
    cells: [{ id: "a", cell_type: "code", source: [] }],
  });
  files.set("/target with space/book.ipynb", Buffer.from(notebook));
  const refused = await tools.nativeCall("NotebookEdit", {
    notebook_path: "book.ipynb",
    cell_id: "a",
    new_source: "x",
  });
  assert.equal(refused.deny, "File has not been read yet. Read it first before writing to it.");
  assert.equal(files.get("/target with space/book.ipynb").toString(), notebook);
});

function deferred() {
  let resolve;
  const promise = new Promise((done) => (resolve = done));
  return { promise, resolve };
}

test("aliased file mutations cannot both validate the same stale bytes", {
  timeout: 3000,
}, async (t) => {
  const { tools, files, connection } = await fixture(t);
  files.set("/target with space/source", Buffer.from("before"));
  files.set("/target with space/independent", Buffer.from("available"));
  const original = connection.call.bind(connection);
  const entered = deferred();
  const release = deferred();
  let writes = 0;
  connection.call = async (method, params) => {
    const path = params.path ? fileURLToPath(params.path) : "";
    if (path.endsWith("/alias")) {
      params = { ...params, path: "file:///target%20with%20space/source" };
    }
    if (method === "fs/writeFile") {
      writes++;
      if (writes === 1) {
        entered.resolve();
        await release.promise;
      }
    }
    return original(method, params);
  };
  await tools.nativeCall("Read", { file_path: "source" });
  await tools.nativeCall("Read", { file_path: "alias" });
  const first = tools.nativeCall("Edit", {
    file_path: "source",
    old_string: "before",
    new_string: "first",
  });
  await entered.promise;
  const second = tools.nativeCall("Edit", {
    file_path: "alias",
    old_string: "before",
    new_string: "second",
  });
  // A separate real state save gives the queued mutation time to progress,
  // while also proving reads are not blocked by a pending target write.
  const independent = await tools.nativeCall("Read", {
    file_path: "independent",
  });
  assert.equal(independent.deny, undefined);
  release.resolve();
  const results = await Promise.all([first, second]);
  assert.equal(results[0].deny, undefined);
  assert.match(results[1].deny ?? "", /modified since read/);
  assert.equal(writes, 1);
  assert.equal(files.get("/target with space/source").toString(), "first");
});

test("independent reads proceed while same-file edits wait for their read", {
  timeout: 2000,
}, async (t) => {
  const { tools, files, connection } = await fixture(t);
  files.set("/target with space/a", Buffer.from("before"));
  files.set("/target with space/b", Buffer.from("independent"));
  const entered = deferred();
  const release = deferred();
  const original = connection.call.bind(connection);
  connection.call = async (method, params) => {
    if (method === "fs/readFile" && fileURLToPath(params.path).endsWith("/a")) {
      entered.resolve();
      await release.promise;
    }
    return original(method, params);
  };
  const read = tools.call("read", { file_path: "a" });
  await entered.promise;
  const edit = tools.call("edit", {
    file_path: "./a",
    old_string: "before",
    new_string: "after",
  });
  const other = await tools.call("read", { file_path: "b" });
  assert.equal(other.isError, false);
  assert.equal(files.get("/target with space/a").toString(), "before");
  release.resolve();
  assert.equal((await read).isError, false);
  assert.equal((await edit).isError, false);
  assert.equal(files.get("/target with space/a").toString(), "after");
});

test("TaskStop terminates a collecting Bash without blocking independent files", {
  timeout: 2000,
}, async (t) => {
  const { tools, files, connection } = await fixture(t);
  tools.shell = "/bin/bash";
  files.set("/target with space/file", Buffer.from("available"));
  const collecting = deferred();
  const terminated = deferred();
  const original = connection.call.bind(connection);
  let task;
  const cursors = [];
  connection.call = async (method, params) => {
    if (method === "process/start") {
      task = params.processId;
      return { processId: task };
    }
    if (method === "process/terminate") {
      assert.equal(params.processId, task);
      terminated.resolve();
      return {};
    }
    if (method === "process/read") {
      cursors.push({
        afterSeq: params.afterSeq,
        observation: params.maxBytes === 1,
      });
      collecting.resolve();
      await terminated.promise;
      return {
        chunks:
          params.afterSeq === null
            ? [
                {
                  seq: 1,
                  stream: "stdout",
                  chunk: Buffer.from("done").toString("base64"),
                },
              ]
            : [],
        exited: true,
        closed: true,
        exitCode: 143,
      };
    }
    return original(method, params);
  };
  const bash = tools.call("bash", { command: "sleep 120" });
  await collecting.promise;
  assert.equal((await tools.call("read", { file_path: "file" })).isError, false);
  const stop = tools.call("taskstop", { task_id: task });
  const [finished, stopped] = await Promise.all([bash, stop]);
  // As natively, the killed foreground command is a non-zero exit error.
  assert.equal(finished.isError, true);
  assert.equal(stopped.isError, false);
  assert.equal(finished.content[0].text, "Exit code 143\ndone");
  assert.equal(JSON.parse(stopped.content[0].text).output, "");
  assert.deepEqual(
    cursors.filter((read) => !read.observation).map((read) => read.afterSeq),
    // The Bash drains its closed process; TaskStop then reads the end.
    [null, 1, 1],
  );
  assert.equal(cursors.filter((read) => read.observation).length, 1);
  assert.equal(tools.operations.size, 0);
});

test("a closed process is drained across reads, not cut at the first", async (t) => {
  const { tools, connection } = await fixture(t);
  tools.state.jobs.job = { afterSeq: null, exited: false };
  // The executor reports closed while output beyond one read remains.
  const pages = ["first ", "second ", "third"];
  connection.call = async (_method, params) => {
    const next = params.afterSeq ?? 0;
    return {
      chunks:
        next < pages.length
          ? [
              {
                seq: next + 1,
                stream: "stdout",
                chunk: Buffer.from(pages[next]).toString("base64"),
              },
            ]
          : [],
      exited: true,
      closed: true,
      exitCode: 0,
    };
  };
  assert.equal((await tools.collect("job", 1)).output, "first second third");
});

test("a stop during an output read survives the read's cursor update", async (t) => {
  const { tools, connection } = await fixture(t);
  tools.state.jobs.job = { afterSeq: null, exited: false };
  const reading = deferred();
  const release = deferred();
  connection.call = async (method, params) => {
    if (method === "process/terminate") return {};
    if (method === "process/read" && params.maxBytes === 1) {
      return { chunks: [], exited: false, closed: false };
    }
    reading.resolve();
    await release.promise;
    return {
      chunks:
        params.afterSeq === null
          ? [
              {
                seq: 1,
                stream: "stdout",
                chunk: Buffer.from("x").toString("base64"),
              },
            ]
          : [],
      exited: false,
      closed: false,
    };
  };
  const collecting = tools.collect("job", 1);
  await reading.promise;
  await tools.cancelTasks(["job"]);
  release.resolve();
  await collecting;
  assert.equal(tools.state.jobs.job.stopped, true);
  assert.deepEqual(await tools.waitTask("job", null, 1), { stopped: true });
});

test("text files keep their encoding and line endings, as natively", () => {
  const utf16 = Buffer.concat([Buffer.from([0xff, 0xfe]), Buffer.from("a\r\nb\r\n", "utf16le")]);
  const file = textFile(utf16);
  assert.deepEqual(file, {
    text: "a\nb\n",
    crlf: true,
    utf16: true,
    bom: false,
    lossy: false,
  });
  assert.deepEqual(
    textBytes("a\nc\n", file),
    Buffer.concat([Buffer.from([0xff, 0xfe]), Buffer.from("a\r\nc\r\n", "utf16le")]),
  );
  const bom = textFile(Buffer.from("\ufeffx\n"));
  assert.equal(bom.text, "x\n");
  assert.equal(bom.bom, true);
  assert.deepEqual(textBytes("y\n", bom), Buffer.from("\ufeffy\n"));
  assert.equal(bom.lossy, false);
  const latin1 = textFile(Buffer.from([0x63, 0xe9, 0x0a]));
  assert.equal(latin1.text, "c\ufffd\n");
  assert.equal(latin1.lossy, true);
  // A replacement character the file itself holds loses nothing.
  assert.equal(textFile(Buffer.from("c\ufffd\n")).lossy, false);
});

test("a file that is not UTF-8 is not saved as UTF-8, as natively", async (t) => {
  const { tools, files } = await fixture(t);
  const latin1 = Buffer.from([0x63, 0x61, 0x66, 0xe9, 0x20, 0x6f, 0x6c, 0x64]);
  files.set("/target with space/latin1", latin1);
  const read = await tools.nativeCall("Read", { file_path: "latin1" });
  assert.equal(read.result.file.content, "caf\ufffd old");
  assert.match(read.context[0], /Edit and Write will refuse it/);
  assert.match(
    (
      await tools.nativeCall("Edit", {
        file_path: "latin1",
        old_string: "old",
        new_string: "new",
      })
    ).deny,
    /^File is not valid UTF-8: .* nothing was written\. /,
  );
  assert.match(
    (
      await tools.nativeCall("Write", {
        file_path: "latin1",
        content: "caf\ufffd new",
      })
    ).deny,
    /^File is not valid UTF-8:/,
  );
  assert.deepEqual(files.get("/target with space/latin1"), latin1);
  const plain = await tools.nativeCall("Write", {
    file_path: "latin1",
    content: "cafe\n",
  });
  assert.match(plain.deny, /^File is not valid UTF-8:/);
  assert.deepEqual(files.get("/target with space/latin1"), latin1);
});

test("UTF-16 Read and Edit share the same decoded context", async (t) => {
  const { tools, files } = await fixture(t);
  files.set(
    "/target with space/utf16",
    Buffer.concat([Buffer.from([0xff, 0xfe]), Buffer.from("one\n", "utf16le")]),
  );
  const read = await tools.nativeCall("Read", { file_path: "utf16" });
  assert.equal(read.result.file.content, "one\n");
  const edited = await tools.nativeCall("Edit", {
    file_path: "utf16",
    old_string: "one",
    new_string: "uno",
  });
  assert.equal(edited.result.contentNotInModelContext, undefined);
  files.set("/target with space/utf8", Buffer.from("one\n"));
  await tools.nativeCall("Read", { file_path: "utf8" });
  const plain = await tools.nativeCall("Edit", {
    file_path: "utf8",
    old_string: "one",
    new_string: "uno",
  });
  assert.equal(plain.result.contentNotInModelContext, undefined);
});

test("NUL reads warn without contaminating content and refuse both mutations", async (t) => {
  const { tools, files } = await fixture(t);
  const original = Buffer.from("old\0text\n");
  files.set("/target with space/nul.txt", original);
  const read = await tools.nativeCall("Read", { file_path: "nul.txt" });
  assert.equal(read.result.file.content, original.toString());
  assert.match(read.context[0], /NUL bytes in its first 8 KB/);
  for (const [name, input] of [
    ["Edit", { old_string: "old", new_string: "new" }],
    ["Write", { content: "new UTF-8 text" }],
  ]) {
    const result = await tools.nativeCall(name, {
      file_path: "nul.txt",
      ...input,
    });
    assert.match(result.deny, /nothing was written/);
    assert.deepEqual(files.get("/target with space/nul.txt"), original);
  }
});

test("allow_large reads as usual and says that it raises no limit here", async (t) => {
  const { tools, files } = await fixture(t);
  files.set("/target with space/small", Buffer.from("flag\n"));
  assert.equal(
    (await tools.nativeCall("Read", { file_path: "small", allow_large: true })).result.file.content,
    "flag\n",
  );
  assert.equal(
    (await tools.nativeCall("Read", { file_path: "small", allow_large: "yes" })).deny,
    "Invalid allow_large",
  );
  files.set("/target with space/wide", Buffer.from("x".repeat(70 * 1024) + "\n"));
  assert.equal(
    (await tools.nativeCall("Read", { file_path: "wide" })).deny,
    "Selected lines exceed output limit; request a smaller range",
  );
  assert.equal(
    (await tools.nativeCall("Read", { file_path: "wide", allow_large: true })).deny,
    "Selected lines exceed output limit; request a smaller range. allow_large is not available where this read runs; read it in parts with offset and limit.",
  );
});

test("edits follow native's rules for empty strings, unread files and directories", async (t) => {
  const { tools, files } = await fixture(t);
  files.set("/target with space/unread", Buffer.from("old\r\nkeep\r\n"));
  const unread = await tools.nativeCall("Edit", {
    file_path: "unread",
    old_string: "old\nkeep",
    new_string: "new\nkept",
  });
  assert.equal(unread.result.contentNotInModelContext, true);
  assert.equal(unread.result.filePath, "unread");
  assert.equal(files.get("/target with space/unread").toString(), "new\r\nkept\r\n");
  files.set("/target with space/full", Buffer.from("text\n"));
  assert.equal(
    (
      await tools.nativeCall("Edit", {
        file_path: "full",
        old_string: "",
        new_string: "x",
      })
    ).deny,
    "Cannot create new file - file already exists.",
  );
  await tools.nativeCall("Edit", {
    file_path: "created",
    old_string: "",
    new_string: "made\n",
  });
  assert.equal(files.get("/target with space/created").toString(), "made\n");
  const original = tools.connection.call.bind(tools.connection);
  tools.connection.call = async (method, params) =>
    method === "fs/getMetadata" && params.path.endsWith("/adir")
      ? { isFile: false, isDirectory: true, size: 0 }
      : original(method, params);
  assert.equal(
    (await tools.nativeCall("Write", { file_path: "adir", content: "x" })).deny,
    "adir is a directory, not a file. To create a file inside it, include the file name in file_path.",
  );
});

test("edit strings are taken as given, as natively", async (t) => {
  const { tools, files } = await fixture(t);
  files.set("/target with space/crlf", Buffer.from("old\r\nrest\r\n"));
  assert.equal(
    (
      await tools.nativeCall("Edit", {
        file_path: "crlf",
        old_string: "old\r\nrest",
        new_string: "new",
      })
    ).deny,
    "String to replace not found in file.\nString: old\r\nrest",
  );
  files.set("/target with space/lf", Buffer.from("lf old\nend\n"));
  await tools.nativeCall("Edit", {
    file_path: "lf",
    old_string: "lf old",
    new_string: "lf new\r\nadded",
  });
  assert.equal(files.get("/target with space/lf").toString(), "lf new\r\nadded\nend\n");
});

test("a lost write to an unread file is not applied twice on retry", async (t) => {
  const { tools, files, connection } = await fixture(t);
  files.set("/target with space/once", Buffer.from("anchor\n"));
  const original = connection.call.bind(connection);
  connection.call = async (method, params) => {
    const result = await original(method, params);
    if (method === "fs/writeFile") {
      connection.call = original;
      throw Object.assign(new Error("lost"), { remote: { message: "lost" } });
    }
    return result;
  };
  const edit = () =>
    tools.nativeCall("Edit", {
      file_path: "once",
      old_string: "anchor",
      new_string: "anchor appended",
    });
  assert.match((await edit()).deny, /result is unknown/);
  assert.match((await edit()).deny, /modified since read/);
  assert.equal(files.get("/target with space/once").toString(), "anchor appended\n");
});

test("a range Read of a CRLF file shows LF text that a later Edit matches", async (t) => {
  const { tools, files } = await fixture(t);
  const original = "x".repeat(127) + "\r\n";
  files.set(
    "/target with space/big",
    Buffer.from(original.repeat(1200) + "target line\r\nnext\r\n"),
  );
  tools.fileHelper = fileHelper;
  const directory = await mkdtemp(join(tmpdir(), "cowboy-range-crlf-"));
  t.after(() => rm(directory, { recursive: true, force: true }));
  const target = join(directory, "source");
  tools.command = async (argv) => {
    const script = 2;
    await writeFile(target, files.get("/target with space/big"));
    return {
      exitCode: 0,
      closed: true,
      output: execFileSync(
        argv[0],
        [...argv.slice(1, script + 1), target, ...argv.slice(script + 2)],
        { encoding: "utf8" },
      ),
    };
  };
  const read = await tools.nativeCall("Read", {
    file_path: "big",
    offset: 1201,
    limit: 2,
  });
  assert.equal(read.result.file.content, "target line\nnext");
  assert.equal(read.result.file.filePath, "big");
  const edit = await tools.nativeCall("Edit", {
    file_path: "big",
    old_string: read.result.file.content,
    new_string: "changed line\nnext",
  });
  assert.equal(edit.deny, undefined);
  assert.ok(files.get("/target with space/big").toString().endsWith("changed line\r\nnext\r\n"));
});

test("a lost write creating a file is not repeated over later changes", async (t) => {
  const { tools, files, connection } = await fixture(t);
  const original = connection.call.bind(connection);
  connection.call = async (method, params) => {
    const result = await original(method, params);
    if (method === "fs/writeFile") {
      connection.call = original;
      throw Object.assign(new Error("lost"), { remote: { message: "lost" } });
    }
    return result;
  };
  const write = () => tools.nativeCall("Write", { file_path: "fresh", content: "first\n" });
  assert.match((await write()).deny, /result is unknown/);
  files.set("/target with space/fresh", Buffer.from("changed elsewhere\n"));
  assert.match((await write()).deny, /modified since read/);
  assert.equal(files.get("/target with space/fresh").toString(), "changed elsewhere\n");
});

test("a range Read shows invalid UTF-8 as a whole-file Read does", async (t) => {
  const { tools, files } = await fixture(t);
  files.set(
    "/target with space/latin",
    Buffer.concat([Buffer.from("caf"), Buffer.from([0xe9]), Buffer.from("\n".repeat(140000))]),
  );
  tools.fileHelper = fileHelper;
  const directory = await mkdtemp(join(tmpdir(), "cowboy-range-latin-"));
  t.after(() => rm(directory, { recursive: true, force: true }));
  const target = join(directory, "source");
  tools.command = async (argv) => {
    const script = 2;
    await writeFile(target, files.get("/target with space/latin"));
    return {
      exitCode: 0,
      closed: true,
      output: execFileSync(
        argv[0],
        [...argv.slice(1, script + 1), target, ...argv.slice(script + 2)],
        { encoding: "utf8" },
      ),
    };
  };
  const read = await tools.nativeCall("Read", {
    file_path: "latin",
    offset: 1,
    limit: 1,
  });
  assert.equal(read.result.file.content, "caf�");
});

test("read-ahead keeps a bounded number of reads in flight and reads each path once", async () => {
  let active = 0;
  let peak = 0;
  const reads = [];
  const read = readAhead(async (path) => {
    reads.push(path);
    active++;
    peak = Math.max(peak, active);
    await new Promise((resolve) => setTimeout(resolve, 5));
    active--;
    if (path === "broken") throw new Error("target refused");
    return path.toUpperCase();
  }, 3);
  const paths = ["a", "b", "broken", "c", "d", "e", "a"];
  read.prefetch(paths);
  assert.ok(active <= 3);
  // The walk sees results in its own order; a failure surfaces where it is
  // awaited, without stopping the reads ahead of it.
  assert.equal(await read("a"), "A");
  assert.equal(await read("b"), "B");
  await assert.rejects(read("broken"), /target refused/);
  for (const path of ["c", "d", "e"]) {
    assert.equal(await read(path), path.toUpperCase());
  }
  assert.ok(peak <= 3, `peak ${peak}`);
  assert.deepEqual(reads.toSorted(), ["a", "b", "broken", "c", "d", "e"]);
});

test("a held background command waits on output notifications, not a read per second", async (t) => {
  const { tools, connection } = await fixture(t);
  const listeners = new Set();
  connection.listeners = listeners;
  tools.state.jobs.job = { afterSeq: null, exited: false, end: "e0" };
  let reads = 0;
  let output = false;
  connection.call = async (method, params) => {
    assert.equal(method, "process/read");
    assert.equal(params.waitMs, 0);
    reads++;
    return {
      chunks: output
        ? [
            {
              seq: 1,
              stream: "stdout",
              chunk: Buffer.from("\x1ee0:0\n").toString("base64"),
            },
          ]
        : [],
      exited: false,
      closed: false,
    };
  };
  const started = Date.now();
  const waiting = tools.waitTask("job", null, 60000);
  await new Promise((resolve) => setTimeout(resolve, 2500));
  // Idle for 2.5 s: one read, then a wait on the notification.
  assert.equal(reads, 1);
  output = true;
  for (const listener of listeners) {
    listener({ method: "process/output", params: { processId: "job" } });
  }
  assert.deepEqual(await waiting, { closed: true, exitCode: 0 });
  assert.equal(reads, 2);
  assert.ok(Date.now() - started < 5000);
});

test("output that keeps arriving is read once per settle interval", async (t) => {
  const { tools, connection } = await fixture(t);
  tools.state.jobs.chatty = { afterSeq: null, exited: false };
  tools.settleMs = 30;
  tools.settleAfterMs = 0;
  let reads = 0;
  let seq = 0;
  const started = Date.now();
  connection.call = async (method) => {
    assert.equal(method, "process/read");
    reads++;
    // One short line per read, like a build printing as it goes.
    const closed = reads === 10;
    return {
      chunks: closed
        ? []
        : [
            {
              seq: ++seq,
              stream: "stdout",
              chunk: Buffer.from("line\n").toString("base64"),
            },
          ],
      exited: closed,
      closed,
      exitCode: closed ? 0 : null,
    };
  };
  const result = await tools.collectOutput("chatty", 10000);
  assert.equal(result.exitCode, 0);
  assert.equal(result.output, "line\n".repeat(seq));
  // A settle interval lies between two reads. Without the wait all ten return
  // at once. A slow machine only takes longer; a timer may fire 1 ms early.
  const elapsed = Date.now() - started;
  assert.ok(elapsed >= 9 * 29, `elapsed=${elapsed}`);
});

test("a full page of output is drained without waiting", async (t) => {
  const { tools, connection } = await fixture(t);
  tools.state.jobs.bulk = { afterSeq: null, exited: false };
  tools.settleMs = 200;
  tools.settleAfterMs = 0;
  let reads = 0;
  let seq = 0;
  const page = Buffer.alloc(32768, 0x61).toString("base64");
  const started = Date.now();
  connection.call = async (method, params) => {
    assert.equal(method, "process/read");
    assert.equal(params.maxBytes, 32768);
    reads++;
    return {
      chunks: [{ seq: ++seq, stream: "stdout", chunk: page }],
      exited: false,
      closed: false,
      exitCode: null,
    };
  };
  // Two full pages reach the 64 KiB output limit back to back.
  const result = await tools.collectOutput("bulk", 10000);
  assert.equal(result.output.length, 2 * 32768);
  assert.equal(reads, 2);
  assert.ok(Date.now() - started < 200, "full pages waited for the settle interval");
});

test("the settle wait ends at the process exit notification", async (t) => {
  const { tools, connection } = await fixture(t);
  const listeners = new Set();
  connection.listeners = listeners;
  tools.state.jobs.ending = { afterSeq: null, exited: false };
  tools.settleMs = 5000;
  tools.settleAfterMs = 0;
  let reads = 0;
  let exited = false;
  const started = Date.now();
  connection.call = async (method) => {
    assert.equal(method, "process/read");
    reads++;
    if (reads === 1) {
      // The process exits while the collector settles after its first line.
      setTimeout(() => {
        exited = true;
        for (const listener of listeners) {
          listener({
            method: "process/exited",
            params: { processId: "ending" },
          });
        }
      }, 40);
      return {
        chunks: [
          {
            seq: 1,
            stream: "stdout",
            chunk: Buffer.from("x").toString("base64"),
          },
        ],
        exited: false,
        closed: false,
        exitCode: null,
      };
    }
    return { chunks: [], exited, closed: exited, exitCode: exited ? 0 : null };
  };
  const result = await tools.collectOutput("ending", 30000);
  assert.equal(result.exitCode, 0);
  assert.ok(Date.now() - started < 2000, "exit notification did not end the settle wait");
});

test("an idle MCP server costs one read per wait bound", async (t) => {
  const { tools, connection } = await fixture(t);
  connection.listeners = new Set();
  tools.state.mcp.idle = {};
  let reads = 0;
  tools.mcpCall = async (method) => {
    assert.equal(method, "process/read");
    reads++;
    return { chunks: [], exited: false, closed: false, exitCode: null };
  };
  const result = await tools.mcpRead("idle", 7, 20);
  assert.deepEqual(result, {
    chunks: [],
    afterSeq: 7,
    closed: false,
    exitCode: null,
  });
  assert.equal(reads, 1);
});

test("an MCP notification during the wait is read at once", async (t) => {
  const { tools, connection } = await fixture(t);
  const listeners = new Set();
  connection.listeners = listeners;
  tools.state.mcp.server = {};
  let reads = 0;
  tools.mcpCall = async () => {
    reads++;
    if (reads === 1) {
      setTimeout(() => {
        for (const listener of listeners) {
          listener({
            method: "process/output",
            params: { processId: "server" },
          });
        }
      }, 10);
      return { chunks: [], exited: false, closed: false, exitCode: null };
    }
    return {
      chunks: [
        {
          seq: 1,
          stream: "stdout",
          chunk: Buffer.from("{}").toString("base64"),
        },
      ],
      exited: false,
      closed: false,
      exitCode: null,
    };
  };
  const started = Date.now();
  const result = await tools.mcpRead("server", null, 5000);
  assert.equal(reads, 2);
  assert.equal(result.afterSeq, 1);
  assert.ok(Date.now() - started < 1000);
});

test("a request written to an idle MCP server bounds its reply wait", async (t) => {
  const { tools, connection } = await fixture(t);
  connection.listeners = new Set();
  tools.state.mcp.server = {};
  tools.mcpReplyWaitMs = 30;
  let reads = 0;
  tools.mcpCall = async (method) => {
    if (method === "process/write") return { status: "accepted" };
    assert.equal(method, "process/read");
    reads++;
    // The reply is there, but its notification never arrives.
    return reads === 1
      ? { chunks: [], exited: false, closed: false, exitCode: null }
      : {
          chunks: [
            {
              seq: 1,
              stream: "stdout",
              chunk: Buffer.from("{}").toString("base64"),
            },
          ],
          exited: false,
          closed: false,
          exitCode: null,
        };
  };
  const started = Date.now();
  // The default idle bound: only the write's recheck ends this wait.
  const pending = tools.mcpRead("server", null);
  await new Promise((resolve) => setTimeout(resolve, 10));
  assert.equal(await tools.mcpWrite("server", "e30="), "accepted");
  const result = await pending;
  assert.equal(reads, 2);
  assert.equal(result.afterSeq, 1);
  assert.ok(Date.now() - started < 2000);
  // A stopped server leaves no wait registry behind.
  tools.mcpCall = async () => ({});
  tools.save = async (change) => change();
  await tools.mcpStop("server");
  assert.equal(tools.mcpWakes.has("server"), false);
});

test("cksum digests match the target's POSIX cksum", () => {
  for (const text of ["", "a", "line\n".repeat(70000), "会话🦅"]) {
    const bytes = Buffer.from(text);
    const [crc, length] = execFileSync("cksum", {
      input: bytes,
      encoding: "utf8",
    })
      .trim()
      .split(/\s+/);
    assert.equal(cksumDigest(bytes), "c" + crc + "-" + length);
  }
});
