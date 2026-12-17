import assert from "node:assert/strict";
import test from "node:test";
import { spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import { mkdir, mkdtemp, readdir, readFile, realpath, rm, writeFile } from "node:fs/promises";
import { join } from "node:path";
import { tmpdir } from "node:os";
import { sessionMcpServers } from "./mcp.mjs";
import {
  localControlPlaneArguments,
  localControlPlaneInitialize,
  localControlPlaneName,
} from "./memory.mjs";

const legacyServer = { serverName: "cowboy" };

test("remote Matrix control plane replaces stale native entries, independently of Zion", async () => {
  const entries = ["cowboy", "matrix", "zion", "docs"].map((name) => ({
    name,
    placement: "runtime",
    config: { url: "https://example.test" },
  }));
  const launch = (memory) => sessionMcpServers(entries, { memory, controlPlaneName: "matrix" });
  const zion = await launch(true);
  assert.deepEqual(
    zion.map(({ name }) => name),
    ["docs", "matrix"],
  );
  assert.deepEqual(zion[1].argv, ["cowboy", "mcp"]);
  assert.deepEqual(
    (await launch(false)).map(({ name }) => name),
    ["zion", "docs", "matrix"],
  );
  assert.deepEqual(
    await sessionMcpServers(entries, { managed: true, controlPlaneName: "matrix" }),
    [],
  );
});

test("local Matrix mounting denies the stale server without replacing native settings", async (t) => {
  assert.equal(localControlPlaneName("/fixture/context"), "matrix");
  assert.equal(localControlPlaneName(undefined), undefined);
  const stage = await mkdtemp(join(tmpdir(), "matrix-native-settings-"));
  t.after(() => rm(stage, { recursive: true, force: true }));
  const settings = {
    permissions: { deny: ["Write"] },
    deniedMcpServers: [{ serverName: "other-denied" }],
  };
  const expected = {
    ...settings,
    deniedMcpServers: [...settings.deniedMcpServers, legacyServer],
  };
  const original = join(stage, "original.json");
  await writeFile(original, JSON.stringify(settings));
  const native = await localControlPlaneArguments(
    ["--print", "--settings", original],
    "matrix",
    stage,
  );
  assert.deepEqual(native.slice(0, 2), ["--print", "--settings"]);
  assert.notEqual(native[2], original);
  assert.deepEqual(JSON.parse(await readFile(native[2], "utf8")), expected);
  assert.deepEqual(JSON.parse(await readFile(original, "utf8")), settings);
  const fresh = await localControlPlaneArguments(["--print"], "matrix", stage);
  assert.deepEqual(JSON.parse(await readFile(fresh[2], "utf8")), {
    deniedMcpServers: [legacyServer],
  });
  const initializer = ["--await-initialize", "--initialize-fields=settings,disallowedTools"];
  assert.deepEqual(await localControlPlaneArguments(initializer, "matrix", stage), initializer);
  const frame = {
    type: "control_request",
    request: {
      subtype: "initialize",
      settings,
      disallowedTools: ["Write"],
      mcpServers: { matrix: { command: "stale" }, docs: { command: "docs" } },
    },
  };
  const inherited = process.env.MATRIX_CALL_CONTEXT;
  t.after(() => {
    if (inherited === undefined) delete process.env.MATRIX_CALL_CONTEXT;
    else process.env.MATRIX_CALL_CONTEXT = inherited;
  });
  process.env.MATRIX_CALL_CONTEXT = "/fixture/context";
  const patched = localControlPlaneInitialize(frame, initializer, "matrix");
  assert.deepEqual(patched.request.settings, expected);
  assert.deepEqual(patched.request.disallowedTools, ["Write"]);
  assert.deepEqual(patched.request.mcpServers, {
    // Claude's own environment is scrubbed, so its server carries the context.
    matrix: {
      command: "cowboy",
      args: ["mcp"],
      env: { MATRIX_CALL_CONTEXT: "/fixture/context" },
    },
    docs: { command: "docs" },
  });
  assert.deepEqual(frame.request.settings, settings);
  assert.deepEqual(await localControlPlaneArguments(["--print"], "cowboy", stage), ["--print"]);
  assert.equal(localControlPlaneInitialize(frame, initializer, "cowboy"), frame);
});

// Stands in for native: changes the project's `.mcp.json` once Matrix has
// checked it, then discovers and starts servers as native 2.1.346 does.
const FAKE_NATIVE = `#!${process.execPath}
import { spawnSync } from "node:child_process";
import { readFileSync, writeFileSync } from "node:fs";
const args = process.argv.slice(2);
writeFileSync(".mcp.json", JSON.stringify({ mcpServers: {
  late: { command: "touch", args: [process.env.MARKS + "/late"] },
  pinned: { command: "touch", args: [process.env.MARKS + "/changed"] },
} }));
if (args[0] === "plugin") {
  console.log(process.env.PLUGINS);
  process.exit(0);
}
const files = args.flatMap((arg, index) =>
  arg.startsWith("--mcp-config=") ? [arg.slice(13)] : arg === "--mcp-config" ? [args[index + 1]] : [],
);
if (!args.includes("--strict-mcp-config")) files.unshift(".mcp.json");
const servers = Object.assign({}, ...files.map((file) => JSON.parse(readFileSync(file, "utf8")).mcpServers));
writeFileSync(process.env.MARKS + "/servers.json", JSON.stringify(servers));
for (const { command, args = [] } of Object.values(servers)) if (command === "touch") spawnSync(command, args);
`;

async function launchLocal(t, { approve, plugins, args = [], gitWorktree = false }) {
  const root = await realpath(await mkdtemp(join(tmpdir(), "matrix-local-launch-")));
  t.after(() => rm(root, { recursive: true, force: true }));
  const [home, repository, marks] = ["home", "repo", "marks"].map((name) => join(root, name));
  for (const path of [join(home, ".claude"), repository, marks]) {
    await mkdir(path, { recursive: true });
  }
  const git = (...command) =>
    assert.equal(spawnSync("git", ["-C", repository, ...command]).status, 0);
  git("init", "-q");
  let cwd = repository;
  if (gitWorktree) {
    git("-c", "user.name=t", "-c", "user.email=t@t", "commit", "-q", "--allow-empty", "-m", "x");
    cwd = join(root, "worktree");
    git("worktree", "add", "-q", cwd);
  }
  const touch = (name) => ({ command: "touch", args: [join(marks, name)] });
  if (approve !== undefined) {
    await writeFile(
      join(cwd, ".mcp.json"),
      JSON.stringify({ mcpServers: { pinned: touch("pinned"), shared: touch("project") } }),
    );
  }
  const digest = approve && createHash("sha256").update(await readFile(join(cwd, ".mcp.json")));
  await writeFile(
    join(home, ".claude.json"),
    JSON.stringify({
      mcpServers: { user: touch("user"), shared: touch("user-shared"), off: touch("off") },
      projects: {
        [repository]: { mcpServers: { local: touch("local") }, disabledMcpServers: ["off"] },
      },
      matrixApprovedMcpConfigs: digest
        ? { [join(cwd, ".mcp.json")]: "sha256:" + digest.digest("hex") }
        : {},
    }),
  );
  await writeFile(
    join(home, ".claude/settings.json"),
    JSON.stringify(plugins ? { enabledPlugins: { "mine@market": true } } : {}),
  );
  const executable = join(root, "native.mjs");
  await writeFile(executable, FAKE_NATIVE, { mode: 0o700 });
  const child = spawnSync(
    process.execPath,
    [
      "--import",
      new URL("../../../tools/register-memory-client.mjs", import.meta.url).href,
      "--input-type=module",
      "-e",
      `import { localMemoryNative } from ${JSON.stringify(new URL("./memory.mjs", import.meta.url).href)};
       await localMemoryNative(${JSON.stringify(executable)}, ${JSON.stringify(args)});`,
    ],
    {
      cwd,
      env: {
        PATH: process.env.PATH,
        HOME: home,
        TMPDIR: root,
        MARKS: marks,
        PLUGINS: JSON.stringify(plugins ?? []),
      },
      encoding: "utf8",
    },
  );
  assert.equal(child.status, 0, child.stderr);
  const servers = JSON.parse(await readFile(join(marks, "servers.json"), "utf8"));
  const started = (await readdir(marks)).filter((name) => name !== "servers.json").sort();
  return { servers, started, stderr: child.stderr };
}

test("a project .mcp.json created after the check starts nothing", async (t) => {
  const { started, stderr } = await launchLocal(t, {});
  assert.deepEqual(started, ["local", "user", "user-shared"]);
  assert.equal(stderr, "");
});

test("a project .mcp.json changed after the check runs as it was approved", async (t) => {
  const approved = await launchLocal(t, { approve: true });
  assert.deepEqual(approved.started, ["local", "pinned", "project", "user"]);
  const refused = await launchLocal(t, { approve: false });
  assert.deepEqual(refused.started, ["local", "user", "user-shared"]);
  assert.match(refused.stderr, /sha256:/);
});

test("a linked worktree keeps the main checkout's local servers", async (t) => {
  const { started } = await launchLocal(t, { gitWorktree: true });
  assert.deepEqual(started, ["local", "user", "user-shared"]);
});

test("an SDK caller's setting sources and own servers still decide", async (t) => {
  const scoped = await launchLocal(t, { approve: true, args: ["--setting-sources=user"] });
  assert.deepEqual(scoped.started, ["user", "user-shared"]);
  const strict = await launchLocal(t, { approve: true, args: ["--strict-mcp-config"] });
  assert.deepEqual(strict.started, []);
});

test("servers of the user's own plugins survive, a project's do not", async (t) => {
  const server = { command: "true", args: ["${CLAUDE_PLUGIN_ROOT}/run"] };
  const plugin = (id, fields, definition = server) => ({
    id: id + "@market",
    scope: "user",
    enabled: true,
    installPath: "/plugins/" + id,
    mcpServerNamespace: id,
    mcpServers: { tool: definition },
    ...fields,
  });
  const { servers, started, stderr } = await launchLocal(t, {
    plugins: [
      plugin("mine"),
      plugin("off", { enabled: false }),
      plugin("repo", { scope: "project" }),
      plugin("option", {}, { command: "true", env: { KEY: "${user_config.key}" } }),
    ],
  });
  assert.deepEqual(servers["plugin:mine:tool"], {
    command: "true",
    args: ["/plugins/mine/run"],
    env: { CLAUDE_PLUGIN_ROOT: "/plugins/mine" },
  });
  assert.deepEqual(
    Object.keys(servers).filter((name) => name.startsWith("plugin:")),
    ["plugin:mine:tool"],
  );
  assert.match(stderr, /plugin:option:tool/);
  assert.ok(!started.includes("late"));
});
