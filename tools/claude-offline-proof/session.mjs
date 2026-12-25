// One Claude Code process of this proof with its own fake API, home, workspace
// and, behind the launcher, its own fake target.
import { execFileSync, spawn } from "node:child_process";
import { createHash, randomBytes, randomUUID } from "node:crypto";
import { existsSync, readdirSync, readFileSync, statSync, utimesSync } from "node:fs";
import { chmod, cp, mkdir, readFile, symlink, writeFile } from "node:fs/promises";
import { dirname, join, relative } from "node:path";
import { createInterface } from "node:readline";
import { fileURLToPath } from "node:url";
import { FakeApi } from "./fake-api.mjs";
import { FakeTarget } from "./fake-target.mjs";

const HERE = dirname(fileURLToPath(import.meta.url));
const REPOSITORY = join(HERE, "..", "..");
const LAUNCHER = "plugins/claude-code/runtime/launch.mjs";
const HOOK_EVENTS = [
  "SessionStart",
  "UserPromptSubmit",
  "PreToolUse",
  "PermissionRequest",
  "PostToolUse",
  "PostToolUseFailure",
  "Notification",
  "Stop",
  "StopFailure",
  "SubagentStart",
  "SubagentStop",
  "PreCompact",
  "SessionEnd",
];

export const sleep = (ms) => new Promise((resolve) => setTimeout(resolve, ms));

export async function until(check, what, ms = 30000) {
  const deadline = Date.now() + ms;
  for (;;) {
    const value = await check();
    if (value) return value;
    if (Date.now() > deadline) throw new Error(`timed out: ${what}`);
    await sleep(50);
  }
}

// A name the launcher defines, read from its source instead of repeated here.
function defined(source, pattern) {
  const value = pattern.exec(source)?.[1];
  if (!value) throw new Error(`the launcher changed: ${pattern}`);
  return value;
}

/**
 * Copies the launcher's runtime. `admit` adds the side question to the controls
 * it lets through. The only other change keeps hooks from failing by chance.
 */
export async function copyLauncher(root, { admit }) {
  for (const part of [
    "plugins/claude-code/runtime",
    "components/provider-runtime",
    "components/memory-client",
  ]) {
    await cp(join(REPOSITORY, part), join(root, part), { recursive: true });
  }
  const client = join(root, "components/memory-client");
  const { name } = JSON.parse(await readFile(join(client, "package.json"), "utf8"));
  const modules = join(root, "node_modules");
  await mkdir(dirname(join(modules, name)), { recursive: true });
  await symlink(client, join(modules, name));
  await mkdir(join(modules, "ws"));
  await cp(join(HERE, "ws-shim.mjs"), join(modules, "ws", "index.mjs"));
  await writeFile(
    join(modules, "ws", "package.json"),
    JSON.stringify({ name: "ws", type: "module", exports: "./index.mjs" }),
  );
  const path = join(root, LAUNCHER);
  let source = await readFile(path, "utf8");
  const connection = await readFile(join(dirname(path), "connection.mjs"), "utf8");
  if (admit) {
    const last = '    "cancel_async_message",\n';
    if (source.split(last).length !== 2) throw new Error("the launcher's control list changed");
    source = source.replace(last, `${last}    "side_question",\n`);
    await chmod(path, 0o600);
    await writeFile(path, source);
  }
  // A SHA-256 that begins with `c` is taken for a cksum there, so one hook in
  // sixteen fails by chance, with or without a side question.
  const tools = join(dirname(path), "tools.mjs");
  const code = await readFile(tools, "utf8");
  await chmod(tools, 0o600);
  await writeFile(tools, code.replace("\nc*) case $5 in c*[!0-9-]*", "\nc*-*) case $5 in c*[!0-9-]*"));
  return {
    path,
    flag: defined(source, /args\[0\] === "(--[a-z-]+-private-cli)"/),
    executable: defined(source, /const privateCli = "([A-Z_]+)"/),
    descriptor: defined(source, /const descriptorPath = process\.env\.([A-Z_]+)/),
    digest: defined(connection, /EXECUTOR_DIGEST =\s*"([^"]+)"/),
  };
}

const digest = (path) => createHash("sha256").update(readFileSync(path)).digest("hex");

function files(root) {
  if (!existsSync(root)) return [];
  return readdirSync(root, { recursive: true, withFileTypes: true })
    .filter((entry) => entry.isFile())
    .map((entry) => join(entry.parentPath, entry.name));
}

export class Session {
  frames = [];
  stderr = "";
  controls = 0;

  constructor({ name, mode, claude, launcher, root, hooks = true }) {
    Object.assign(this, { name, mode, claude, launcher, hooks });
    this.root = join(root, name);
    this.home = join(this.root, "home");
    this.config = join(this.root, "config");
    this.work = join(this.root, "work");
    this.runtime = join(this.root, "runtime");
    this.canary = join(this.work, "canary.txt");
    this.marks = join(this.root, "marks.jsonl");
    this.gate = join(this.root, "gate");
    this.tag = randomUUID();
    this.api = new FakeApi((kind, id) => this.calls(kind, id));
  }

  get bound() {
    return this.mode !== "plain";
  }

  /** What the fake model asks for: one call to each kind of tool. */
  calls(kind, id) {
    const mark = `printf '{"tool":"bash","id":"%s","side":"%s"}\\n' ${id} "$PROOF_SIDE" >> ${this.marks}`;
    if (kind === "wait") {
      const command = `${mark}; until [ -e ${this.gate} ]; do read -t 0.2 <> ${this.gate}.wait; done`;
      return [["Bash", { command, description: "wait" }]];
    }
    return [
      ["Bash", { command: mark, description: "mark" }],
      ["Read", { file_path: this.canary }],
      ["mcp__probe__touch", { id }],
    ];
  }

  async start() {
    for (const directory of [this.home, this.config, join(this.work, ".claude"), this.runtime]) {
      await mkdir(directory, { recursive: true, mode: 0o700 });
    }
    await writeFile(this.marks, "");
    await writeFile(this.canary, "CANARY\n");
    await writeFile(join(this.work, "CLAUDE.md"), "Project notes of the proof.\n");
    execFileSync("mkfifo", [`${this.gate}.wait`]);
    this.rewindCanary();
    // Every hook names its event and the side it ran on.
    const hooks = Object.fromEntries(
      HOOK_EVENTS.map((event) => {
        const mark = `{"hook":"${event}","side":"%s","input":%s}`;
        const command = `input=$(cat); printf '${mark}\\n' "$PROOF_SIDE" "$input" >> ${this.marks}`;
        return [event, [{ hooks: [{ type: "command", command }] }]];
      }),
    );
    await writeFile(
      join(this.work, ".claude", "settings.json"),
      JSON.stringify(this.hooks ? { hooks } : {}),
    );
    const mcp = {
      mcpServers: {
        probe: { command: process.execPath, args: [join(HERE, "probe-mcp.mjs"), this.marks] },
      },
    };
    await writeFile(join(this.home, ".claude.json"), JSON.stringify(mcp));
    // Made up here, for this run only.
    const made = (kind) => ["sk", "ant", kind, randomBytes(48).toString("base64url")].join("-");
    await writeFile(
      join(this.config, ".credentials.json"),
      JSON.stringify({
        claudeAiOauth: {
          accessToken: made("oat01"),
          refreshToken: made("ort01"),
          expiresAt: Date.now() + 8 * 3600 * 1000,
          scopes: ["user:inference", "user:profile"],
          subscriptionType: "max",
        },
      }),
      { mode: 0o600 },
    );
    await this.api.start();
    // The launcher drops an API address from the environment, so this stands
    // between it and the CLI. It changes nothing else.
    const wrapper = join(this.root, "claude");
    await writeFile(
      wrapper,
      `#!/bin/sh\nexport ANTHROPIC_BASE_URL=${this.api.url}\nexec "${this.claude}" "$@"\n`,
      { mode: 0o700 },
    );
    const environment = {
      PATH: process.env.PATH,
      LANG: process.env.LANG ?? "C.UTF-8",
      TMPDIR: process.env.TMPDIR,
      PROOF_TAG: this.tag,
    };
    const args = [
      "--print",
      "--input-format",
      "stream-json",
      "--output-format",
      "stream-json",
      "--verbose",
      "--include-partial-messages",
      "--permission-prompt-tool",
      "stdio",
      "--permission-mode",
      "bypassPermissions",
      "--allow-dangerously-skip-permissions",
    ];
    const own = {
      ...environment,
      PROOF_SIDE: "cli",
      HOME: join(this.root, "cli-home"),
      CLAUDE_CONFIG_DIR: this.config,
    };
    await mkdir(own.HOME);
    if (this.bound) {
      const token = randomBytes(32).toString("hex");
      this.target = new FakeTarget({
        home: this.home,
        cwd: this.work,
        token,
        environment: { ...environment, PROOF_SIDE: "target", HOME: this.home, SHELL: "/bin/bash" },
      });
      await this.target.start();
      const descriptor = join(this.root, "descriptor.json");
      await writeFile(
        descriptor,
        JSON.stringify({
          schema: 1,
          endpoint: this.target.endpoint,
          bearer_token: token,
          binding: {
            schema: 1,
            environment: { id: "proof", protocol: 1, executor_digest: this.launcher.digest },
            workspace: { cwd: this.work },
          },
        }),
        { mode: 0o600 },
      );
      this.child = spawn(process.execPath, [this.launcher.path, this.launcher.flag, ...args], {
        cwd: this.runtime,
        env: {
          ...own,
          [this.launcher.executable]: wrapper,
          [this.launcher.descriptor]: descriptor,
        },
      });
    } else {
      this.child = spawn(wrapper, [...args, "--mcp-config", JSON.stringify(mcp)], {
        cwd: this.work,
        env: own,
      });
    }
    this.exited = new Promise((resolve) =>
      this.child.once("exit", (code, signal) => resolve({ code, signal })),
    );
    this.exited.then((how) => (this.ended = how));
    this.child.stdin.on("error", () => {});
    this.child.stderr.on("data", (data) => (this.stderr += data));
    createInterface({ input: this.child.stdout }).on("line", (line) => {
      this.frames.push({ at: Date.now(), ...JSON.parse(line) });
    });
    const ready = await this.control({ subtype: "initialize" }, 90000);
    if (ready.subtype !== "success") throw new Error(`initialize: ${JSON.stringify(ready)}`);
  }

  send(frame) {
    this.child.stdin.write(JSON.stringify(frame) + "\n");
  }

  request(request) {
    const request_id = `proof-${++this.controls}`;
    this.send({ type: "control_request", request_id, request });
    return request_id;
  }

  reply(id) {
    return this.frames.find(
      (frame) => frame.type === "control_response" && frame.response.request_id === id,
    )?.response;
  }

  async replied(id, ms = 30000) {
    return await until(
      () => {
        if (this.ended && !this.reply(id)) throw new Error(`the CLI ended: ${this.stderr}`);
        return this.reply(id);
      },
      `answer to ${id}`,
      ms,
    );
  }

  async control(request, ms) {
    return await this.replied(this.request(request), ms);
  }

  prompt(kind, id) {
    const from = this.frames.length;
    this.send({
      type: "user",
      message: { role: "user", content: [{ type: "text", text: `MAIN:${kind}:${id}` }] },
      parent_tool_use_id: null,
      session_id: "",
    });
    return () =>
      until(
        () => {
          if (this.ended) throw new Error(`the CLI ended: ${this.stderr}`);
          return this.frames.slice(from).find((frame) => frame.type === "result");
        },
        `result of ${id}`,
        60000,
      );
  }

  /** Every main turn as sent, without what a side question sent. */
  mains() {
    return this.api.requests.filter((request) => request.model && !request.side);
  }

  marked() {
    return readFileSync(this.marks, "utf8")
      .split("\n")
      .filter(Boolean)
      .map((line) => JSON.parse(line));
  }

  // The kernel updates an access time that is older than the last change, so a
  // read by anyone, on either side, shows.
  rewindCanary() {
    utimesSync(this.canary, new Date(Date.now() - 5 * 86400000), new Date());
    this.canaryTime = statSync(this.canary).atimeMs;
  }

  canaryRead() {
    return statSync(this.canary).atimeMs !== this.canaryTime;
  }

  /** Files that hold the conversation, the settings and the launcher's tool state. */
  stored() {
    return Object.fromEntries(
      [...files(this.config), ...files(this.root).filter((path) => path.endsWith("/state.json"))]
        .sort()
        .map((path) => [relative(this.root, path), digest(path)]),
    );
  }

  /** Waits until nothing the main conversation left behind is still at work. */
  async quiet() {
    const work = () =>
      this.marked().length +
      (this.target?.log.filter((call) => call.method !== "process/read").length ?? 0);
    for (let last = -1; last !== work(); ) {
      last = work();
      await sleep(3000);
    }
  }

  /** Files below this session's directory that name `text`. */
  naming(text) {
    return files(this.root)
      .filter((path) => path !== this.marks && readFileSync(path).includes(text))
      .map((path) => relative(this.root, path));
  }

  /** Processes of this session on both sides, by their environment. */
  processes() {
    const found = [];
    for (const pid of readdirSync("/proc").filter((name) => /^\d+$/.test(name))) {
      try {
        if (!readFileSync(`/proc/${pid}/environ`).includes(this.tag)) continue;
        const command = readFileSync(`/proc/${pid}/cmdline`, "utf8").replaceAll("\0", " ").trim();
        if (command) found.push(`${pid} ${command.slice(0, 160)}`);
      } catch {
        // It ended, or is not ours to read.
      }
    }
    return found.sort();
  }

  async close() {
    this.child.stdin.end();
    const ended = await Promise.race([this.exited, sleep(20000)]);
    if (!ended) this.child.kill("SIGKILL");
    return ended ?? null;
  }

  stop() {
    for (const line of this.processes()) {
      try {
        process.kill(Number(line.split(" ")[0]), "SIGKILL");
      } catch {
        // It ended.
      }
    }
    this.target?.stop();
    this.api.stop();
  }
}
