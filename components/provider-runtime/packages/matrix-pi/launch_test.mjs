import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { registerHooks } from "node:module";
import test from "node:test";

const manifest = JSON.parse(
  readFileSync(new URL("../../../../plugins/matrix-pi-anthropic/provider.json", import.meta.url)),
);

// Exercise the pinned bundle offline. Substitute its two external SDKs and
// expose the adapter entry points in place of connecting stdin to ACP.
test("Anthropic manifest starts matrix-pi and switches all presets", async () => {
  const entry = new URL("./launch.mjs", import.meta.url).href;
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
            getAgentDir = null, RpcClient = null, truncateTail = null;
          export const agent = () => ({
            onRequest(id, handler) { this[id] = handler; return this; },
            onNotification() { return this; },
          });
        `,
        };
      }
      const result = next(url, context);
      if (url !== entry) return result;
      const source = result.source.toString();
      const at = source.lastIndexOf("// packages/acp-adapter/src/main.ts");
      assert.ok(at > 0);
      return {
        ...result,
        source:
          source.slice(0, at) + "export { settingsFromEnv, catalogFor, PiSession, createAgent };",
      };
    },
  });
  try {
    const { settingsFromEnv, catalogFor, PiSession, createAgent } = await import(entry);
    const settings = settingsFromEnv(
      {
        ...manifest.runtime.environment,
        ANTHROPIC_API_KEY: "sk-ant-api03-fixture",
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
      catalogFor(settings.allowedProviders),
    );
    // The executor and the Pi subprocess are offline doubles. Drive the
    // adapter through its actual ACP handlers, including model admission.
    const { app } = createAgent({ ...settings, executionDescriptor: {} }, async () => {
      await session.configure("model", settings.model);
      return session;
    });
    assert.equal(app.initialize().agentInfo.version, "0.6.0");
    const { sessionId } = await app["session/new"]({ params: { cwd: "/", mcpServers: [] } });
    for (const preset of manifest.configuration_presets) {
      for (const [id, value] of Object.entries(preset.values)) {
        const { configOptions: options } = await app["session/set_config_option"]({
          params: { sessionId, configId: id, value },
        });
        assert.equal(options.find((option) => option.id === id).currentValue, value);
      }
    }
  } finally {
    hooks.deregister();
  }
});
