import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import {
  lstat,
  mkdir,
  mkdtemp,
  open,
  readdir,
  readFile,
  realpath,
  rm,
  stat,
  symlink,
  writeFile,
} from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import test from "node:test";
import { fileURLToPath, pathToFileURL } from "node:url";
import { FsError } from "@deepseek-ai/dsh-fs";
import { SubprocessError, SubprocessExecutableNotFoundError } from "@deepseek-ai/dsh-subprocess";
import { isUncertainTransportError, RemoteFileSystem } from "./remote-fs.mjs";
import {
  buildEnvPolicy,
  isBundledRipgrepPath,
  RemoteSubprocessRuntime,
  translateRemoteArgv,
} from "./remote-subprocess.mjs";

function makeExecutionHarness(root, { failOn } = {}) {
  const handles = new Map();
  const processes = new Map();
  const listeners = new Set();
  const calls = [];
  const uncertain = [];
  const beforeClose = [];

  const connection = {
    closed: false,
    stopped: false,
    listeners,
    info: {
      executorVersion: "0.159.3",
      platformOs: "linux",
      cwd: pathToFileURL(root).href,
      shell: { name: "bash", path: "/bin/sh" },
      tempDir: pathToFileURL(root).href,
      userHomeDir: pathToFileURL(root).href,
    },
    async call(method, params, options) {
      calls.push({ method, params });
      if (failOn) {
        const err = failOn(method, params, options);
        if (err) throw err;
      }
      options?.beforeSend?.();
      const p = params ?? {};
      const targetPath = p.path ? fileURLToPath(p.path) : undefined;
      try {
        switch (method) {
          case "fs/canonicalize": {
            const real = await realpath(targetPath);
            return { path: pathToFileURL(real).href };
          }
          case "fs/getMetadata": {
            const linfo = await lstat(targetPath);
            const sinfo = linfo.isSymbolicLink()
              ? await stat(targetPath).catch(() => linfo)
              : linfo;
            return {
              isDirectory: sinfo.isDirectory(),
              isFile: sinfo.isFile(),
              isSymlink: linfo.isSymbolicLink(),
              size: sinfo.size,
              createdAtMs: Math.floor(sinfo.birthtimeMs || 0),
              modifiedAtMs: Math.floor(sinfo.mtimeMs),
            };
          }
          case "fs/readDirectory": {
            const entries = await readdir(targetPath, { withFileTypes: true });
            return {
              entries: entries.map((entry) => ({
                fileName: entry.name,
                isDirectory: entry.isDirectory(),
                isFile: entry.isFile(),
              })),
            };
          }
          case "fs/readFile": {
            const bytes = await readFile(targetPath);
            return { dataBase64: bytes.toString("base64") };
          }
          case "fs/open": {
            handles.set(p.handleId, await open(targetPath, "r"));
            return {};
          }
          case "fs/readBlock": {
            const fh = handles.get(p.handleId);
            const buf = Buffer.alloc(p.len);
            const { bytesRead } = await fh.read(buf, 0, p.len, p.offset);
            return { chunk: buf.subarray(0, bytesRead).toString("base64") };
          }
          case "fs/close": {
            const fh = handles.get(p.handleId);
            handles.delete(p.handleId);
            await fh?.close();
            return {};
          }
          case "fs/writeFile": {
            await writeFile(targetPath, Buffer.from(p.dataBase64, "base64"));
            return {};
          }
          case "fs/createDirectory": {
            await mkdir(targetPath, { recursive: p.recursive === true });
            return {};
          }
          case "fs/remove": {
            await rm(targetPath, { recursive: p.recursive === true, force: p.force === true });
            return {};
          }
          case "process/start": {
            const child = spawn(p.argv[0], p.argv.slice(1), {
              cwd: fileURLToPath(p.cwd),
              env: { ...process.env, ...(p.envPolicy?.set ?? {}) },
              stdio: [p.pipeStdin ? "pipe" : "ignore", "pipe", "pipe"],
            });
            const job = { child, chunks: [], seq: 0, exitCode: null, closed: false };
            for (const stream of ["stdout", "stderr"]) {
              child[stream].on("data", (chunk) => {
                job.chunks.push({ seq: ++job.seq, stream, chunk: chunk.toString("base64") });
                for (const fn of listeners) {
                  fn({ method: "process/output", params: { processId: p.processId } });
                }
              });
            }
            job.done = new Promise((resolve) => {
              child.on("close", (code, sig) => {
                job.exitCode = code ?? (sig ? 143 : 1);
                job.closed = true;
                for (const fn of listeners) {
                  fn({ method: "process/closed", params: { processId: p.processId } });
                }
                resolve();
              });
            });
            processes.set(p.processId, job);
            return { processId: p.processId };
          }
          case "process/write": {
            const job = processes.get(p.processId);
            job.child.stdin.write(Buffer.from(p.chunk, "base64"));
            return { status: "accepted" };
          }
          case "process/read": {
            const job = processes.get(p.processId);
            await Promise.race([job.done, new Promise((r) => setTimeout(r, p.waitMs ?? 100))]);
            const chunks = job.chunks.filter((c) => p.afterSeq === null || c.seq > p.afterSeq);
            return { chunks, exited: job.closed, closed: job.closed, exitCode: job.exitCode };
          }
          case "process/terminate": {
            processes.get(p.processId)?.child.kill("SIGTERM");
            return {};
          }
          default:
            throw new Error(`unexpected method ${method}`);
        }
      } catch (err) {
        if (err?.code === "ENOENT" || err?.code === "ENOTDIR") {
          throw Object.assign(new Error("absent"), {
            remote: { code: -32004, message: "No such file or directory" },
          });
        }
        if (err?.code === "EACCES" || err?.code === "EPERM") {
          throw Object.assign(new Error("denied"), {
            remote: { code: -32003, message: "Permission denied" },
          });
        }
        throw err;
      }
    },
  };

  const execution = {
    connection,
    workspaceCwd: root,
    onBeforeClose(fn) {
      beforeClose.push(fn);
    },
    reportUncertain(method) {
      uncertain.push(method);
    },
  };
  const disposers = [];
  const ctx = {
    cowboyExecution: execution,
    effect(fn) {
      const dispose = fn();
      if (typeof dispose === "function") disposers.push(dispose);
    },
  };
  return { ctx, calls, uncertain, beforeClose, disposers };
}

test("RemoteFileSystem supports resolve, stat, lstat, read/stream/range, write/edit/patch/move/delete", async (t) => {
  const root = await mkdtemp(join(tmpdir(), "dsh-rfs-"));
  t.after(() => rm(root, { recursive: true, force: true }));
  const { ctx } = makeExecutionHarness(root);
  const rfs = new RemoteFileSystem(ctx);

  assert.equal(rfs.sandboxMode, undefined);
  assert.equal(rfs.processPathFromHostPath("/etc/passwd"), undefined);

  const rootTarget = await rfs.resolve(".");
  const nestedTarget = await rfs.resolve("nested/doc.txt");
  assert.equal(rfs.contains(rootTarget, nestedTarget), true);
  assert.equal(await rfs.stat(nestedTarget), undefined);

  // Guarded createIfAbsent creates missing parent directory and file
  const created = await rfs.writeText(nestedTarget, "line1\r\nline2\r\n", {
    kind: "createIfAbsent",
  });
  assert.equal(created.operation, "create");
  assert.equal(created.before, null);
  assert.equal(created.after, "line1\nline2\n");

  // Second createIfAbsent rejects FS_NOT_OBSERVED
  await assert.rejects(
    rfs.writeText(nestedTarget, "overwrite", { kind: "createIfAbsent" }),
    (err) => err instanceof FsError && err.code === "FS_NOT_OBSERVED",
  );

  // editText preserves CRLF and enforces version guard
  const edited = await rfs.editText(
    nestedTarget,
    { oldString: "line2", newString: "LINE2", replaceAll: false },
    { version: created.version },
  );
  assert.equal(edited.before, "line1\nline2\n");
  assert.equal(edited.after, "line1\nLINE2\n");
  assert.equal(await readFile(join(root, "nested/doc.txt"), "utf8"), "line1\r\nLINE2\r\n");

  // Stale version fails with FS_STALE_VERSION
  await assert.rejects(
    rfs.editText(
      nestedTarget,
      { oldString: "LINE2", newString: "x", replaceAll: false },
      { version: "stale-version" },
    ),
    (err) => err instanceof FsError && err.code === "FS_STALE_VERSION",
  );

  // patchText applies hunks and rejects mismatches
  const patched = await rfs.patchText(
    nestedTarget,
    [{ find: "line1", replace: "LINE1", line: 1 }],
    { version: edited.version },
  );
  assert.equal(patched.after, "LINE1\nLINE2\n");
  await assert.rejects(
    rfs.patchText(nestedTarget, [{ find: "missing", replace: "x", line: 1 }]),
    (err) => err instanceof FsError && err.code === "FS_PATCH_MISMATCH",
  );

  // readByteRange and streamText
  const range = await rfs.readByteRange(nestedTarget, { offset: 0, length: 5 });
  assert.equal(Buffer.from(range).toString("utf8"), "LINE1");
  let streamed = "";
  for await (const chunk of await rfs.streamText(nestedTarget)) streamed += chunk;
  assert.equal(streamed, "LINE1\r\nLINE2\r\n");

  // lstat detects symlinks
  await symlink(join(root, "nested/doc.txt"), join(root, "doc-link.txt"));
  const linkInfo = await rfs.lstat("doc-link.txt");
  assert.equal(linkInfo?.type, "symlink");

  // Binary file rejects FS_NOT_TEXT on readText, succeeds on readBytes
  const binTarget = await rfs.resolve("bin.dat");
  await rfs.writeBytes(binTarget, new Uint8Array([0x00, 0x01, 0x02]));
  await assert.rejects(
    rfs.readText(binTarget),
    (err) => err instanceof FsError && err.code === "FS_NOT_TEXT",
  );
  assert.deepEqual(
    await rfs.readBytes(binTarget, undefined, 16),
    new Uint8Array([0x00, 0x01, 0x02]),
  );

  // listDir returns sorted entries
  const listed = await rfs.listDir(rootTarget);
  assert.deepEqual(
    listed.map((e) => e.name),
    ["bin.dat", "doc-link.txt", "nested"],
  );

  // moveFile moves content and deletes source; same-target fails FS_SAME_TARGET
  await assert.rejects(
    rfs.moveFile(nestedTarget, nestedTarget, {}),
    (err) => err instanceof FsError && err.code === "FS_SAME_TARGET",
  );
  const destTarget = await rfs.resolve("moved.txt");
  const moved = await rfs.moveFile(nestedTarget, destTarget, {});
  assert.equal(moved.sourceDeleted, true);
  assert.equal(await rfs.stat(nestedTarget), undefined);
  assert.equal(await rfs.readText(destTarget), "LINE1\r\nLINE2\r\n");

  // deleteFile removes file and returns basis
  const deleted = await rfs.deleteFile(destTarget);
  assert.equal(deleted.before, "LINE1\nLINE2\n");
  assert.equal(await rfs.stat(destTarget), undefined);
});

test("RemoteFileSystem reports cowboy/uncertainEffect on lost mutation without replay", async (t) => {
  const root = await mkdtemp(join(tmpdir(), "dsh-rfs-uncertain-"));
  t.after(() => rm(root, { recursive: true, force: true }));
  let writeAttempts = 0;
  const { ctx, uncertain } = makeExecutionHarness(root, {
    failOn(method, _params, options) {
      if (method === "fs/writeFile") {
        options?.beforeSend?.();
        writeAttempts += 1;
        return new Error(
          "Execution unavailable or result unknown; no local fallback and no replay",
        );
      }
      return undefined;
    },
  });
  const rfs = new RemoteFileSystem(ctx);
  const target = await rfs.resolve("lost.txt");
  await assert.rejects(rfs.writeText(target, "hello"), (err) => err instanceof FsError);
  assert.equal(writeAttempts, 1, "mutating RPC must never be replayed");
  assert.deepEqual(uncertain, ["fs/writeFile"]);

  assert.equal(
    isUncertainTransportError(new Error("Execution unavailable; no replay"), false),
    false,
  );
  assert.equal(
    isUncertainTransportError(
      Object.assign(new Error("unknown"), {
        remote: { code: -32000, data: { outcome: "unknown" } },
      }),
      true,
    ),
    true,
  );
});

test("RemoteFileSystem preserves $ replacement tokens, symlink .. traversal, and plain move bytes", async (t) => {
  const root = await mkdtemp(join(tmpdir(), "dsh-rfs-edge-"));
  t.after(() => rm(root, { recursive: true, force: true }));
  const { ctx } = makeExecutionHarness(root);
  const rfs = new RemoteFileSystem(ctx);

  const dollarTarget = await rfs.resolve("dollars.txt");
  const written = await rfs.writeText(dollarTarget, "token=OLD and token=OLD\n");
  const single = await rfs.editText(
    dollarTarget,
    { oldString: "OLD", newString: "$&/$$/$'/$`", replaceAll: true },
    { version: written.version },
  );
  assert.equal(single.after, "token=$&/$$/$'/$` and token=$&/$$/$'/$`\n");

  await mkdir(join(root, "real/sub"), { recursive: true });
  await writeFile(join(root, "real/sibling.txt"), "physical-target\n");
  await writeFile(join(root, "sibling.txt"), "wrong-lexical-target\n");
  await symlink(join(root, "real/sub"), join(root, "link"));
  const viaLink = await rfs.resolve("link/../sibling.txt");
  assert.equal(rfs.processPath(viaLink), join(root, "real/sibling.txt"));
  assert.equal(await rfs.readText(viaLink), "physical-target\n");

  const mixedBytes = Buffer.from("line1\r\nline2\nline3\r\n");
  const mixedSrc = await rfs.resolve("mixed.txt");
  await rfs.writeBytes(mixedSrc, mixedBytes);
  const mixedDst = await rfs.resolve("mixed-moved.txt");
  const moved = await rfs.moveFile(mixedSrc, mixedDst, {});
  assert.equal(moved.sourceDeleted, true);
  assert.deepEqual(await readFile(join(root, "mixed-moved.txt")), mixedBytes);
});

test("RemoteSubprocessRuntime retries starting stdin writes and rejects unconfirmed waitForExit", async (t) => {
  const root = await mkdtemp(join(tmpdir(), "dsh-rproc-edge-"));
  t.after(() => rm(root, { recursive: true, force: true }));

  const writeIds = [];
  let startingReplies = 0;
  const { ctx } = makeExecutionHarness(root);
  const origCall = ctx.cowboyExecution.connection.call;
  ctx.cowboyExecution.connection.call = async (method, params, options) => {
    if (method === "process/write") {
      writeIds.push(params.writeId);
      if (startingReplies < 2) {
        startingReplies += 1;
        options?.beforeSend?.();
        return { status: "starting" };
      }
    }
    return await origCall(method, params, options);
  };
  const proc = new RemoteSubprocessRuntime(ctx);
  const pipeHandle = proc.spawn({
    argv: ["/bin/sh", "-c", 'IFS= read -r line; printf "%s" "$line"'],
    cwd: root,
    stdio: {
      stdin: "pipe",
      stdout: { maxBytes: 1024 },
      stderr: { maxBytes: 1024 },
    },
    graceMs: 3000,
  });
  pipeHandle.stdin.write("retried-line\n");
  const pipeOutcome = await pipeHandle.done;
  assert.equal(pipeOutcome.exitCode, 0);
  assert.equal(pipeHandle.collected.stdout.readFrom(0).text, "retried-line");
  assert.equal(writeIds.length, 3);
  assert.equal(new Set(writeIds).size, 1, "starting retries must preserve the same writeId");

  const broken = makeExecutionHarness(root, {
    failOn(method, _params, options) {
      if (method === "process/read") {
        options?.beforeSend?.();
        return new Error(
          "Execution unavailable or result unknown; no local fallback and no replay",
        );
      }
      return undefined;
    },
  });
  const brokenProc = new RemoteSubprocessRuntime(broken.ctx);
  const stuck = brokenProc.spawn({
    argv: ["/bin/sh", "-c", "sleep 30"],
    cwd: root,
    stdio: { stdin: "ignore", stdout: { maxBytes: 1024 }, stderr: { maxBytes: 1024 } },
    graceMs: 3000,
  });
  await assert.rejects(stuck.waitForExit(), /Execution unavailable/u);
  assert.equal(brokenProc.live.has(stuck), true, "unconfirmed process stays tracked for terminate");
  stuck.terminate();
  assert.ok(broken.calls.some((c) => c.method === "process/terminate"));
});

test("RemoteSubprocessRuntime translates ripgrep/bash, runs commands, stdin, and terminate", async (t) => {
  const root = await mkdtemp(join(tmpdir(), "dsh-rproc-"));
  t.after(() => rm(root, { recursive: true, force: true }));

  assert.equal(isBundledRipgrepPath("/app/node_modules/@vscode/ripgrep-linux-x64/bin/rg"), true);
  assert.equal(isBundledRipgrepPath("/usr/bin/rg"), false);
  assert.deepEqual(
    translateRemoteArgv(["/app/node_modules/@vscode/ripgrep/bin/rg", "--files"], "/bin/bash"),
    ["rg", "--files"],
  );
  assert.deepEqual(
    translateRemoteArgv(["bash", "-c", "echo hi"], "/run/current-system/sw/bin/bash"),
    ["/run/current-system/sw/bin/bash", "-c", "echo hi"],
  );
  assert.deepEqual(buildEnvPolicy({ NO_COLOR: "1", DROP_ME: undefined }), {
    inherit: "all",
    ignoreDefaultExcludes: true,
    exclude: ["DROP_ME"],
    set: { NO_COLOR: "1" },
    includeOnly: [],
  });

  const { ctx, calls } = makeExecutionHarness(root);
  const proc = new RemoteSubprocessRuntime(ctx);

  // Batch stdin with EOF
  const catHandle = proc.spawn({
    argv: ["/bin/sh", "-c", "cat"],
    cwd: root,
    stdio: {
      stdin: { data: "hello via batch stdin\n" },
      stdout: { maxBytes: 4096 },
      stderr: { maxBytes: 4096 },
    },
    graceMs: 3000,
  });
  const catOutcome = await catHandle.done;
  assert.equal(catOutcome.exitCode, 0);
  const catRead = catHandle.collected.stdout.readFrom(0);
  assert.equal(catRead.text, "hello via batch stdin\n");
  assert.equal(catRead.spillPath, undefined);

  // Truncation keeps tail with lossy=true and no OVH spillPath
  const truncHandle = proc.spawn({
    argv: ["/bin/sh", "-c", "printf 'abcdefghij'"],
    cwd: root,
    stdio: {
      stdin: "ignore",
      stdout: { maxBytes: 4, spill: { maxBytes: 1024 } },
      stderr: { maxBytes: 1024 },
    },
    graceMs: 3000,
  });
  await truncHandle.done;
  const truncRead = truncHandle.collected.stdout.readFrom(0);
  assert.equal(truncRead.text, "ghij");
  assert.equal(truncRead.lossy, true);
  assert.equal(truncRead.spillPath, undefined);

  // terminate() sends process/terminate and wakes waitForExit()
  const sleeper = proc.spawn({
    argv: ["/bin/sh", "-c", "sleep 30"],
    cwd: root,
    stdio: {
      stdin: "ignore",
      stdout: { maxBytes: 1024 },
      stderr: { maxBytes: 1024 },
    },
    graceMs: 3000,
  });
  await new Promise((r) => setTimeout(r, 50));
  sleeper.terminate();
  assert.equal(await sleeper.waitForExit(), true);
  assert.ok(calls.some((c) => c.method === "process/terminate"));

  // resolveExecutable and terminalEnvironment
  const shPath = await proc.resolveExecutable("sh");
  assert.ok(shPath.startsWith("/"));
  await assert.rejects(
    proc.resolveExecutable("definitely-nonexistent-binary-cowboy-12345"),
    SubprocessExecutableNotFoundError,
  );
  assert.deepEqual(await proc.terminalEnvironment(), {
    platform: "posix",
    defaultShell: "/bin/sh",
  });
  await assert.rejects(
    proc.spawnTerminal({}),
    (err) => err instanceof SubprocessError && err.code === "SUBPROCESS_PTY_UNAVAILABLE",
  );
});
