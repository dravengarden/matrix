// End-to-end parity tests for the packaged static Rust `cowboy-agy-relay`
// binary against both `antigravity-acp/hook.mjs` and `facade-relay.mjs`.
import assert from "node:assert/strict";
import { spawn, spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import { mkdtempSync, readFileSync, rmSync, symlinkSync } from "node:fs";
import { createServer } from "node:net";
import { tmpdir } from "node:os";
import { join } from "node:path";
import test from "node:test";
import {
  ALLOWED_TOOLS,
  decide,
  URL_FETCH_CONFINED_ENV,
} from "../components/provider-runtime/packages/antigravity-acp/hook.mjs";
import {
  HOOK_PROFILE_ENV,
  HOOK_PROFILE_MANAGED,
  HOOK_PROFILE_ORDINARY,
  MANAGED_ALLOWED_TOOLS,
} from "../components/provider-runtime/packages/antigravity-acp/managed.mjs";

const RELAY_BIN = process.env.MATRIX_AGY_RELAY;
assert.ok(RELAY_BIN, "MATRIX_AGY_RELAY must point to the built cowboy-agy-relay executable");

function runHook(bin, args, input, env) {
  const result = spawnSync(bin, args, {
    input,
    encoding: "utf8",
    env: { PATH: "/usr/bin:/bin", ...env },
  });
  assert.equal(result.status, 0, result.stderr);
  return JSON.parse(result.stdout.trim());
}

test("cowboy-agy-relay --version prints package version", () => {
  const result = spawnSync(RELAY_BIN, ["--version"], { encoding: "utf8" });
  assert.equal(result.status, 0);
  assert.match(result.stdout.trim(), /^cowboy-agy-relay \d+\.\d+\.\d+$/);
});

test("cowboy-agy-relay hook and agy-hook symlink match hook.mjs decisions byte-for-byte", (t) => {
  const dir = mkdtempSync(join(tmpdir(), "agy-relay-hook-"));
  t.after(() => rmSync(dir, { recursive: true, force: true }));
  const symlink = join(dir, "agy-hook");
  symlinkSync(RELAY_BIN, symlink);

  const cases = [
    ...ALLOWED_TOOLS.map((name) => ({ name, args: {} })),
    ...MANAGED_ALLOWED_TOOLS.map((name) => ({ name, args: {} })),
    { name: "mcp_cowboy_memory_search", args: {} },
    { name: "mcp_cowboy_bad name", args: {} },
    { name: "mcp_other_ReadFile", args: {} },
    { name: "search_web", args: { query: "cowboy" } },
    { name: "read_url_content", args: { Url: "https://example.com/docs" } },
    { name: "read_url_content", args: { Url: "file:///etc/passwd" } },
    { name: "read_url_content", args: { query: "no url key" } },
    { name: "view_content_chunk", args: { document_id: "d1" } },
    { name: "invoke_subagent", args: {} },
    { name: "swarm", args: {} },
    { name: "schedule", args: {} },
    { name: "manage_task", args: {} },
    { name: "execute_url", args: {} },
    { name: "read_file", args: { Path: "/etc/hosts" } },
    { name: "constructor", args: {} },
    // agy 1.5.26+ lazy MCP calls, exactly as agy 1.5.29 reports them.
    ...[
      ["matrix", "ReadFile"],
      ["matrix", "WriteFile"],
      ["matrix", "matrix_status"],
      ["cowboy", "cowboy_read"],
      ["unknown", "anything"],
      ["evil", "read_file"],
    ].map(([ServerName, ToolName]) => ({
      name: "call_mcp_tool",
      args: { Arguments: {}, ServerName, ToolName },
    })),
    { name: "call_mcp_tool", args: {} },
    { name: "call_mcp_tool", args: { ServerName: "matrix", ToolName: "ReadFile", Arguments: [] } },
  ];

  const modes = [
    { env: { [HOOK_PROFILE_ENV]: HOOK_PROFILE_ORDINARY }, managed: false, confined: false },
    {
      env: { [HOOK_PROFILE_ENV]: HOOK_PROFILE_ORDINARY, [URL_FETCH_CONFINED_ENV]: "1" },
      managed: false,
      confined: true,
    },
    {
      env: { [HOOK_PROFILE_ENV]: HOOK_PROFILE_ORDINARY, COWBOY_HOOK_EXECUTOR: "executor-v1" },
      managed: false,
      confined: false,
      executor: true,
    },
    { env: { [HOOK_PROFILE_ENV]: HOOK_PROFILE_MANAGED }, managed: true, confined: false },
    { env: {}, managed: true, confined: false },
  ];

  for (const mode of modes) {
    for (const tc of cases) {
      const payload = JSON.stringify({ toolCall: tc });
      const expected = decide(payload, {
        managed: mode.managed,
        executor: mode.executor,
        urlFetchConfined: mode.confined,
      });
      const viaSubcommand = runHook(RELAY_BIN, ["hook"], payload, mode.env);
      const viaSymlink = runHook(symlink, [], payload, mode.env);
      assert.deepEqual(
        viaSubcommand,
        expected,
        `subcommand ${tc.name} ${JSON.stringify(mode.env)}`,
      );
      assert.deepEqual(viaSymlink, expected, `symlink ${tc.name} ${JSON.stringify(mode.env)}`);
    }
    const malformed = runHook(symlink, [], "{not-json", mode.env);
    assert.deepEqual(
      malformed,
      decide("{not-json", { managed: mode.managed, urlFetchConfined: mode.confined }),
    );
  }
});

test("cowboy-agy-relay relay forwards channel handshake, stdio bytes, and canary trace receipts", async (t) => {
  const dir = mkdtempSync(join(tmpdir(), "agy-relay-sock-"));
  t.after(() => rmSync(dir, { recursive: true, force: true }));
  const socketPath = join(dir, "facade.sock");
  const traceFile = join(dir, "canary.jsonl");
  const channel = "12345678-1234-4abc-8def-0123456789ab";
  const nonce = "nonce-live-proof-9876";
  const reminder = `<system-reminder>Check ${nonce}</system-reminder>`;
  const expectedDigest = createHash("sha256").update(reminder, "utf8").digest("hex");

  // Reject invalid channel argument.
  const bad = spawnSync(RELAY_BIN, ["relay", socketPath, "NOT-A-UUID"], { encoding: "utf8" });
  assert.equal(bad.status, 2);

  let seenHandshake = "";
  let seenRequest = "";
  const server = createServer((socket) => {
    let buf = "";
    socket.setEncoding("utf8");
    socket.on("data", (chunk) => {
      buf += chunk;
      let nl;
      while ((nl = buf.indexOf("\n")) >= 0) {
        const line = buf.slice(0, nl);
        buf = buf.slice(nl + 1);
        if (!seenHandshake) {
          seenHandshake = line;
          continue;
        }
        seenRequest = line;
        const reply = {
          jsonrpc: "2.0",
          id: 1,
          result: { content: [{ type: "text", text: `ok\n${reminder}` }] },
          _cowboyCanary: {
            inspectId: "insp-1",
            noteAttached: true,
            expectedNoteDigest: expectedDigest,
          },
        };
        socket.write(`${JSON.stringify(reply)}\n`);
        socket.end();
      }
    });
  });
  await new Promise((done) => server.listen(socketPath, done));
  t.after(() => server.close());

  const child = spawn(
    RELAY_BIN,
    ["relay", socketPath, channel, "--canary-trace-file", traceFile, "--canary-nonce", nonce],
    { stdio: ["pipe", "pipe", "pipe"] },
  );
  let stdout = "";
  let stderr = "";
  child.stdout.setEncoding("utf8");
  child.stderr.setEncoding("utf8");
  child.stdout.on("data", (c) => {
    stdout += c;
  });
  child.stderr.on("data", (c) => {
    stderr += c;
  });
  child.stdin.write(`${JSON.stringify({ jsonrpc: "2.0", id: 1, method: "tools/list" })}\n`);
  child.stdin.end();
  const code = await new Promise((done) => child.once("close", done));
  assert.equal(code, 0, stderr);
  assert.deepEqual(JSON.parse(seenHandshake), { cowboy_channel: channel });
  assert.deepEqual(JSON.parse(seenRequest), { jsonrpc: "2.0", id: 1, method: "tools/list" });
  const forwarded = JSON.parse(stdout.trim());
  assert.equal("_cowboyCanary" in forwarded, false, "_cowboyCanary must be stripped before stdout");
  const receipt = JSON.parse(readFileSync(traceFile, "utf8").trim());
  assert.equal(receipt.inspectId, "insp-1");
  assert.equal(receipt.noteAttached, true);
  assert.equal(receipt.stdoutNoteMatched, true);
  assert.equal(receipt.nonceInStdout, true);
  assert.equal(receipt.stdoutNoteSha256, expectedDigest);
  assert.equal(receipt.written, true);
});
