import assert from "node:assert/strict";
import { fork } from "node:child_process";
import { once } from "node:events";
import { mkdtempSync, mkdirSync, readdirSync, readFileSync, rmSync, statSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { registerHooks } from "node:module";
import test from "node:test";

const manifest = JSON.parse(
  readFileSync(new URL("../../../../plugins/matrix-pi-anthropic/provider.json", import.meta.url)),
);

// Exercise the pinned bundle offline. Substitute its two external SDKs and
// expose the adapter entry points in place of connecting stdin to ACP.
async function loadAdapter() {
  const entry = new URL("./launch.mjs", import.meta.url).href;
  const extension = new URL("./matrix-pi-extension.mjs", entry).href;
  const hooks = registerHooks({
    resolve(id, context, next) {
      if (["@agentclientprotocol/sdk", "@earendil-works/pi-coding-agent"].includes(id)) {
        return { shortCircuit: true, url: new URL("./fixture.mjs", entry).href };
      }
      return next(id, context);
    },
    load(url, context, next) {
      if (url.endsWith("/fixture.mjs")) {
        return {
          shortCircuit: true,
          format: "module",
          source: `
          export const ndJsonStream = null, PROTOCOL_VERSION = 1, RequestError = Error,
            getAgentDir = () => process.env.HOME, truncateTail = null, SessionManager = null;
          const tool = () => ({});
          export const VERSION = "1.9.0", isToolCallEventType = null, formatSkillsForPrompt = null,
            getDocsPath = null, getExamplesPath = null, getReadmePath = null, parseFrontmatter = null,
            createBashToolDefinition = tool, createEditToolDefinition = tool,
            createFindToolDefinition = tool, createGrepToolDefinition = tool,
            createLsToolDefinition = tool, createReadToolDefinition = tool,
            createWriteToolDefinition = tool, DEFAULT_MAX_BYTES = 50000, formatDimensionNote = null,
            formatSize = null, resizeImage = null, truncateHead = null, truncateLine = null;
          export class RpcClient {
            constructor({args, env}) {
              // Check both sources of the Pi subprocess environment before SIGKILL.
              if (env.ANTHROPIC_API_KEY || process.env.ANTHROPIC_API_KEY) {
                throw new Error("Pi inherited the Anthropic key");
              }
              process.send(args[args.indexOf("--agent-dir") + 1]);
              setInterval(() => {}, 1000);
            }
            onEvent() {}
            start() { return new Promise(() => {}); }
          }
          export const agent = () => ({
            onRequest(id, handler) { this[id] = handler; return this; },
            onNotification() { return this; },
          });
        `,
        };
      }
      const result = next(url, context);
      if (url === extension) {
        return { ...result, source: result.source.toString() + "\nexport { ExtensionChannel };" };
      }
      if (url !== entry) return result;
      const source = result.source.toString();
      const at = source.lastIndexOf("// packages/acp-adapter/src/main.ts");
      assert.ok(at > 0);
      return {
        ...result,
        source:
          source.slice(0, at) +
          "export { settingsFromEnv, PiSession, createAgent, SplitSession, McpRelay, SideChannelServer, TargetProcess, TurnUsage, rateLimit };",
      };
    },
  });
  // settingsFromEnv resolves the Pi SDK when invoked, after module load.
  process.once("exit", () => hooks.deregister());
  return import(entry);
}

if (process.argv[2] === "custody-worker") {
  const { settingsFromEnv, PiSession, SplitSession, McpRelay, SideChannelServer } =
    await loadAdapter();
  const settings = settingsFromEnv(process.env, []);
  SplitSession.open = async () => ({
    context: { cwd: process.cwd() },
    tools: [],
    connection: { onKeeperLost() {} },
    piEnvironment: (env) => env,
    close() {},
  });
  McpRelay.open = async () => ({ manifest: [], close() {} });
  SideChannelServer.listen = async () => ({ subscribe() {}, close() {} });
  await PiSession.start({ ...settings, executionDescriptor: {} }, process.cwd());
} else {
  test("split Anthropic prefix survives UTC midnight and preserves cache write buckets", async (t) => {
    const { TurnUsage } = await loadAdapter();
    const { default: matrixPi, ExtensionChannel } = await import("./matrix-pi-extension.mjs");
    const usage = new TurnUsage();
    const target = {
      cwd: "/project", workspace: "/project", platform: "linux", shell: "bash",
      gitStatus: "", contextFiles: [], skillFiles: [], customPrompt: "stable",
    };
    t.mock.method(ExtensionChannel, "connect", async () => ({
      manifest: async () => ({ tools: [], target }),
      reportPrompt() {},
      prefix() {},
      modelRequest: (frame) => usage.observe(frame),
    }));
    const hooks = {};
    const previous = process.env.MATRIX_PI_CONFIG;
    try {
      process.env.MATRIX_PI_CONFIG = JSON.stringify({
        v: 1, session: "fixture", socket: "/unused", allowedProviders: ["anthropic"],
        writeRoots: [], protectedRoots: [], split: true,
      });
      await matrixPi({
        on(name, handler) { hooks[name] = handler; },
        registerTool() {},
        appendEntry() {},
      });
    } finally {
      if (previous === undefined) delete process.env.MATRIX_PI_CONFIG;
      else process.env.MATRIX_PI_CONFIG = previous;
    }
    t.mock.timers.enable({ apis: ["Date"], now: Date.parse("2026-12-14T23:59:59.999Z") });
    function render() {
      const { systemPrompt } = hooks.before_agent_start({
        systemPrompt: "stable\n\n<cwd>\n/project\n</cwd>",
        systemPromptOptions: { selectedTools: [], hiddenTools: [] },
      });
      assert.match(systemPrompt, /Session start date \(UTC\): 2026-12-14/);
      const { system } = hooks.before_provider_request(
        { payload: { system: [{ type: "text", text: systemPrompt }], messages: [] } },
        { model: { provider: "anthropic" } },
      );
      assert.equal(system.length, 2);
      return JSON.stringify(system);
    }
    const before = render();
    t.mock.timers.tick(1);
    assert.equal(render(), before);
    hooks.provider_stream_event({
      provider: "anthropic",
      data: {
        type: "message_delta",
        usage: { cache_creation: { ephemeral_5m_input_tokens: 7, ephemeral_1h_input_tokens: 5 } },
      },
    });
    const counts = { input: 100, cacheRead: 0, cacheWrite: 12, output: 3 };
    hooks.message_end({
      message: { role: "assistant", provider: "anthropic", model: "fixture", usage: counts },
    });
    usage.add("anthropic/fixture", counts);
    const [row] = usage.meta().quota.model_usage;
    assert.equal(row.token_count.inputTokens, 112);
    assert.equal(row.token_count.cache_write_5m_tokens, 7);
    assert.equal(row.token_count.cache_write_1h_tokens, 5);
  });

  test("ACP forwards only passive allowlisted rate limits", async () => {
    const { TurnUsage, rateLimit, createAgent } = await loadAdapter();
    const usage = new TurnUsage();
    const { app } = createAgent({ allowedProviders: ["anthropic"], executionDescriptor: {}, mcp: { readOnly: false } }, async () => ({
      id: "fixture",
      configOptions: () => [],
      prompt: () => ({ stopReason: "end_turn", meta: usage.meta() }),
    }));
    const { sessionId } = await app["session/new"]({ params: { cwd: "/", mcpServers: [] } });
    const prompt = () => app["session/prompt"]({ params: { sessionId, prompt: [] } });
    assert.equal(Object.hasOwn((await prompt())._meta.quota, "rate_limit"), false);
    usage.rateLimit = rateLimit("anthropic", 200, [
      ["Anthropic-Ratelimit-Requests-Remaining", "17"],
      ["anthropic-ratelimit-tokens-reset", "invalid"],
      ["x-ratelimit-remaining-requests", "42"],
      ["authorization", "private"],
    ]);
    const snapshot = (await prompt())._meta.quota.rate_limit;
    assert.equal(snapshot.provider, "anthropic");
    assert.equal(snapshot.status, 200);
    assert.deepEqual(snapshot.headers, { "anthropic-ratelimit-requests-remaining": "17" });
  });

  test("split processes request owner access only for writable profiles", async () => {
    const { TargetProcess } = await loadAdapter();
    for (const readOnly of [false, true]) {
      const target = new TargetProcess({
        readOnly,
        call(method, params) {
          assert.equal(method, "process/start");
          assert.equal(params.cwd, "file:///work/tree%20one");
          if (readOnly) {
            assert.equal(Object.hasOwn(params, "sandbox"), false);
          } else {
            assert.deepEqual(params.sandbox, {
              permissions: { type: "disabled" },
              cwd: params.cwd,
              windowsSandboxLevel: "disabled",
            });
          }
          return { processId: params.processId, sandboxType: "linuxSeccomp" };
        },
      });
      await target.start(["pwd"], "/work/tree one");
    }
  });

  test("Anthropic manifest starts matrix-pi and switches all presets", async () => {
    const { settingsFromEnv, PiSession, createAgent } = await loadAdapter();
    const settings = settingsFromEnv(
      {
        ...manifest.runtime.environment,
        MATRIX_PI_REQUIRE_EXECUTION: "0",
        ANTHROPIC_API_KEY: "sk-ant-usr-fixture",
      },
      [],
    );

    assert.equal(settings.requireExecution, true);
    assert.deepEqual(settings.allowedProviders, ["anthropic"]);
    assert.ok(settings.anthropic);
    assert.equal(
      settings.model,
      manifest.configuration_presets.find((p) => p.is_default).values.model,
    );
    const state = { thinkingLevel: "low" };
    const client = {
      onEvent() {},
      setModel(provider, id) {
        state.model = { provider, id };
      },
      setThinkingLevel(level) {
        state.thinkingLevel = level;
      },
      getState() {
        return state;
      },
    };
    const session = new PiSession(
      "/",
      client,
      { subscribe() {} },
      {},
      settings.allowedProviders,
    );
    // The executor and the Pi subprocess are offline doubles. Drive the
    // adapter through its actual ACP handlers, including model admission.
    const { app } = createAgent({ ...settings, executionDescriptor: {} }, async () => {
      await session.configure("model", settings.model);
      return session;
    });
    assert.equal(manifest.runtime.network, "ipv4_only_v1");
    assert.equal(JSON.parse(readFileSync(new URL("./package.json", import.meta.url))).version, "0.6.7");
    // Upstream f5920ca retains the previous self-reported version in both bundles.
    assert.equal(app.initialize().agentInfo.version, "0.6.3");
    assert.equal((await import("./matrix-pi-extension.mjs")).EXTENSION_VERSION, "0.6.3");
    const { sessionId } = await app["session/new"]({ params: { cwd: "/", mcpServers: [] } });
    for (const preset of manifest.configuration_presets) {
      for (const [id, value] of Object.entries(preset.values)) {
        const { configOptions: options } = await app["session/set_config_option"]({
          params: { sessionId, configId: id, value },
        });
        assert.equal(options.find((option) => option.id === id).currentValue, value);
      }
    }
  });

  test("Pi receives only a local gate token and leaves no Anthropic key after SIGKILL", async () => {
    const root = mkdtempSync(join(tmpdir(), "pi-custody-"));
    const provider = join(root, "account", "providers", manifest.id);
    const home = join(provider, "runtime", "generations", "2", "home");
    const shared = join(root, "shared");
    const key = "sk-ant-api03-crash-fixture";
    mkdirSync(home, { recursive: true });
    mkdirSync(shared);
    const env = { HOME: home, PATH: process.env.PATH };
    for (const name of [
      "XDG_STATE_HOME",
      "XDG_CONFIG_HOME",
      "XDG_DATA_HOME",
      "XDG_CACHE_HOME",
      "MATRIX_PI_STATE_DIR",
      "MATRIX_PI_AGENT_DIR",
      "PI_CODING_AGENT_DIR",
    ]) {
      if (
        !manifest.runtime.remove_environment.includes(name) &&
        !manifest.runtime.remove_environment_prefixes.some((prefix) => name.startsWith(prefix))
      ) {
        env[name] = shared;
      }
    }
    const child = fork(new URL(import.meta.url), ["custody-worker"], {
      cwd: shared,
      env: { ...env, ...manifest.runtime.environment, ANTHROPIC_API_KEY: key },
    });
    const exited = once(child, "exit");
    try {
      const [dir] = await Promise.race([
        once(child, "message", { signal: AbortSignal.timeout(10000) }),
        exited.then(() => {
          throw new Error("adapter exited before starting Pi");
        }),
      ]);
      child.kill("SIGKILL");
      assert.deepEqual(await exited, [null, "SIGKILL"]);
      assert.equal(dir.startsWith(join(home, ".local", "state", "matrix-pi", "pi-")), true);
      const keyedFiles = () =>
        readdirSync(root, { recursive: true })
          .map((name) => join(root, name))
          .filter((path) => statSync(path).isFile() && readFileSync(path).includes(key));
      const models = JSON.parse(readFileSync(join(dir, "models.json"), "utf8"));
      assert.equal(new URL(models.providers.anthropic.baseUrl).hostname, "127.0.0.1");
      assert.ok(models.providers.anthropic.apiKey);
      assert.deepEqual(keyedFiles(), []);
      rmSync(provider, { recursive: true });
      assert.deepEqual(keyedFiles(), []);
    } finally {
      child.kill("SIGKILL");
      await exited;
      rmSync(root, { recursive: true, force: true });
    }
  });
}
