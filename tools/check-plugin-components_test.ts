import { readFile } from "node:fs/promises";
import { test } from "bun:test";
import {
  compareProviderVersions,
  genericPluginCompatibilityProblem,
  validatePluginCompatibilityRequirements,
  type PluginContractInventory,
} from "../components/provider-ui/src/index.ts";
import {
  documentTranslatorBinding,
  evalMetricPackBinding,
  machinePluginKinds,
  pluginKinds,
  pluginPayloadInterval,
  reviewPackageBinding,
} from "../components/provider-ui/src/pluginKinds.ts";
import { assert, assertThrows } from "./test-assert.ts";
import {
  validateCodeAdapterRuntime,
  validateIndependentPluginVersion,
  validateReleaseHistory,
} from "./check-plugin-components.ts";

test("a private Code adapter runtime pin must match the locally built version", () => {
  const contract = (versions: string[]) => ({
    id: "fixture-code",
    version: "2.0.0",
    runtime: {
      components: [
        ...versions.map((version) => ({
          kind: "code_intelligence_adapter",
          version,
        })),
        { kind: "code_intelligence_server", version: "1.0.0" },
      ],
    },
  });
  validateCodeAdapterRuntime(contract(["1.13.2"]), "1.13.2");
  for (const versions of [["1.13.0"], [], ["1.13.2", "1.13.2"]]) {
    assertThrows(
      () => validateCodeAdapterRuntime(contract(versions), "1.13.2"),
      Error,
      "declared adapter runtime version mismatch",
    );
  }
  validateCodeAdapterRuntime({ id: "legacy", version: "1.0.0" }, "1.0.0");
});

const component = {
  id: "cowboy.plugin-contract",
  version: "1.0.0",
  publisher: "cowboy",
  sources: ["components/plugin-contract"],
  digest: "sha256:fixture",
};

test("a component release requires every plugin version to increase", () => {
  const first = {
    version: "1.0.0",
    components: [component],
    plugins: { codex: "1.0.0", zed: "1.0.0" },
  };
  assertThrows(
    () =>
      validateReleaseHistory([
        first,
        {
          version: "1.1.0",
          components: [{ ...component, version: "1.1.0" }],
          plugins: { codex: "1.1.0", zed: "1.0.0" },
        },
      ]),
    Error,
    "zed must increase version",
  );

  validateReleaseHistory([
    first,
    {
      version: "1.1.0",
      components: [{ ...component, version: "1.1.0" }],
      plugins: { codex: "1.1.0", zed: "2.0.0" },
    },
  ]);
});

test("a plugin can release independently above its component baseline", () => {
  validateIndependentPluginVersion("codex", "1.2.0", "1.1.0");
  assertThrows(
    () => validateIndependentPluginVersion("codex", "1.0.9", "1.1.0"),
    Error,
    "predates the active component release",
  );
});

test("published capability schemas are independently resolvable", async () => {
  for (const name of [
    "authentication-provider",
    "authentication-provider-v2",
    "telemetry-backend",
  ]) {
    const schema = JSON.parse(
      await readFile(`components/plugin-contract/${name}.schema.json`, "utf8"),
    );
    const inspect = (value: unknown): void => {
      if (!value || typeof value !== "object") return;
      if ("$ref" in value) {
        assert(
          typeof value.$ref === "string" && value.$ref.startsWith("#/"),
          `${name}: a published schema must not depend on external resolution`,
        );
        let target: unknown = schema;
        for (const token of value.$ref.slice(2).split("/")) {
          assert(target !== null && typeof target === "object");
          target = (target as Record<string, unknown>)[
            token.replaceAll("~1", "/").replaceAll("~0", "~")
          ];
        }
        assert(target !== undefined, `${name}: dangling reference ${value.$ref}`);
      }
      for (const child of Object.values(value)) inspect(child);
    };
    inspect(schema);
  }
});

const reviewInventory: PluginContractInventory = {
  plugin_sdk_version: "1.26.0",
  min_manifest_schema: 1,
  max_manifest_schema: 1,
  min_package_schema: 1,
  max_package_schema: 1,
  min_release_schema: 1,
  max_release_schema: 8,
  min_agent_provider_schema: 2,
  max_agent_provider_schema: 2,
  min_authentication_provider_schema: 1,
  max_authentication_provider_schema: 2,
  min_code_intelligence_schema: 1,
  max_code_intelligence_schema: 2,
  min_host_bundle_schema: 1,
  max_host_bundle_schema: 1,
  min_host_schema: 1,
  max_host_schema: 2,
};

test("schema-eight review packages have exact release envelopes and SDK negotiation", async () => {
  assert(machinePluginKinds.has("review_extension"));
  for (const [id, kind, schema] of [
    ["github", "workspace_extension", 3],
    ["vasco", "review_extension", 1],
  ] as const) {
    const manifest = JSON.parse(await readFile(`plugins/${id}/plugin.json`, "utf8"));
    const contract = JSON.parse(await readFile(`plugins/${id}/contract.json`, "utf8"));
    const binding = reviewPackageBinding(
      {
        package_schema: 1,
        manifest,
        payload: { kind, contract },
      },
      compareProviderVersions,
    );
    assert(binding.plugin_id === id && binding.plugin_kind === kind);
    assert(binding.payload_schema === schema && binding.release_schema === 8);
    const requirements = validatePluginCompatibilityRequirements({
      plugin_sdk_version: binding.plugin_sdk_version,
      plugin_kind: kind,
      payload_schema: schema,
      manifest_schema: 1,
      package_schema: 1,
      release_schema: 8,
    });
    const problem = (inventory: PluginContractInventory) =>
      genericPluginCompatibilityProblem(
        {
          plugin_id: id,
          plugin_version: binding.plugin_version,
          release_state: "ready",
          supported_platforms: [{ os: "linux", architecture: "x86_64" }],
          compatibility_requirements: requirements,
        },
        { platform: "linux", architecture: "x86_64", plugin_contracts: inventory },
      );
    assert(
      problem({ ...reviewInventory, plugin_sdk_version: binding.plugin_sdk_version }) === undefined,
    );
    assert(
      problem({ ...reviewInventory, max_release_schema: 7 })?.code ===
        "plugin_release_schema_unsupported",
    );
    const old = { ...reviewInventory, plugin_sdk_version: "1.25.1" };
    assert(problem(old)?.code === "plugin_sdk_unsupported");
    assert(
      pluginPayloadInterval(requirements, old, compareProviderVersions)[1] ===
        (kind === "workspace_extension" ? 2 : 0),
    );
    assert(
      pluginPayloadInterval(requirements, reviewInventory, compareProviderVersions)[1] === schema,
    );
    for (const invalid of [
      { ...requirements, release_schema: 3 },
      { ...requirements, plugin_sdk_version: "1.25.1" },
      { ...requirements, plugin_sdk_version: "1.26.0+local" },
      { ...requirements, plugin_sdk_version: undefined },
      { ...requirements, host_bundle_schema: 1, host_schema: 1 },
      { ...requirements, payload_schema: 2 },
    ]) {
      assertThrows(
        () => validatePluginCompatibilityRequirements(invalid),
        Error,
        "Invalid Plugin release compatibility",
      );
    }
  }
});

test("historical workspace schemas keep their schema-three envelope and SDK intervals", () => {
  for (const [schema, sdk] of [
    [1, "1.9.0"],
    [2, "1.10.0"],
  ] as const) {
    const requirements = validatePluginCompatibilityRequirements({
      plugin_sdk_version: sdk,
      plugin_kind: "workspace_extension",
      manifest_schema: 1,
      package_schema: 1,
      release_schema: 3,
      payload_schema: schema,
    });
    assert(
      pluginPayloadInterval(
        requirements,
        { ...reviewInventory, plugin_sdk_version: sdk },
        compareProviderVersions,
      )[1] === schema,
    );
    assertThrows(
      () =>
        validatePluginCompatibilityRequirements({
          ...requirements,
          release_schema: 8,
          plugin_sdk_version: "1.26.0",
        }),
      Error,
      "Invalid Plugin release compatibility",
    );
  }
});

test("eval metric packs reserve schema 9 and stay outside Machine installation", async () => {
  const manifest = JSON.parse(await readFile("plugins/evals-cache/plugin.json", "utf8"));
  const contract = JSON.parse(await readFile("plugins/evals-cache/pack.json", "utf8"));
  const pack = { package_schema: 1, manifest, payload: { kind: manifest.kind, contract } };
  const binding = evalMetricPackBinding(pack);
  assert(binding.plugin_kind === "eval_metric_pack" && binding.release_schema === 9);
  assert(pluginKinds.has(binding.plugin_kind) && !machinePluginKinds.has(binding.plugin_kind));
  assertThrows(
    () => evalMetricPackBinding({ ...pack, payload: { ...pack.payload, kind: "agent_provider" } }),
    Error,
    "Invalid eval metric pack binding",
  );
  const requirements = {
    plugin_kind: binding.plugin_kind,
    manifest_schema: 1,
    package_schema: 1,
    release_schema: binding.release_schema,
    payload_schema: binding.payload_schema,
  };
  validatePluginCompatibilityRequirements(requirements);
  for (const invalid of [
    { ...requirements, release_schema: 8 },
    { ...requirements, plugin_kind: "authentication_provider" },
    { ...requirements, host_bundle_schema: 1, host_schema: 1 },
  ]) {
    assertThrows(() => validatePluginCompatibilityRequirements(invalid), Error);
  }
});

test("document translators reserve schema 10 and never carry an endpoint", async () => {
  const manifest = JSON.parse(await readFile("plugins/targum/plugin.json", "utf8"));
  const contract = JSON.parse(await readFile("plugins/targum/contract.json", "utf8"));
  const plugin = { package_schema: 1, manifest, payload: { kind: manifest.kind, contract } };
  const binding = documentTranslatorBinding(plugin);
  assert(binding.plugin_kind === "document_translator" && binding.release_schema === 10);
  assert(pluginKinds.has(binding.plugin_kind) && !machinePluginKinds.has(binding.plugin_kind));
  for (const change of [{ endpoint: "http://x" }, { id: "other" }, { protocol: "other" }]) {
    const payload = { ...plugin.payload, contract: { ...contract, ...change } };
    assertThrows(
      () => documentTranslatorBinding({ ...plugin, payload }),
      Error,
      "Invalid document translator binding",
    );
  }
  const requirements = {
    plugin_kind: binding.plugin_kind,
    manifest_schema: 1,
    package_schema: 1,
    release_schema: binding.release_schema,
    payload_schema: binding.payload_schema,
  };
  validatePluginCompatibilityRequirements(requirements);
  for (const invalid of [
    { ...requirements, release_schema: 9 },
    { ...requirements, plugin_kind: "eval_metric_pack" },
    { ...requirements, host_bundle_schema: 1, host_schema: 1 },
  ]) {
    assertThrows(() => validatePluginCompatibilityRequirements(invalid), Error);
  }
});
