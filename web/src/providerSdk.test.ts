import { test } from "bun:test";
import { assertEquals, assertRejects, assertThrows } from "../../tools/test-assert.ts";
import {
  compareProviderVersions,
  evaluateExpression,
  initialProviderState,
  type PluginContractInventory,
  projectAgentPluginInventory,
  PROVIDER_SDK_VERSION,
  type ProviderCatalogEntry,
  providerCompatibilityProblem,
  type ProviderContractInventory,
  type ProviderHostContext,
  type ProviderManifest,
  type ProviderUiManifest,
  transitionProvider,
  validateMachineProviderInventory,
  validatePluginContractInventory,
  validateProviderCatalog,
  validateProviderContractInventory,
  validateProviderManifest,
  validateProviderUiManifest,
  validateProviderUiPresentation,
} from "@cowboy/provider-ui";
import {
  currentProviderEntry,
  exactProviderEntry,
  joinProviderInstallations,
  latestCompatibleProviderEntries,
  loadProviderCatalog,
  providerAuthenticationExecutorEntry,
  providerEntryForIdentity,
  providerPresentationEntry,
  serviceAuthenticationProviderEntries,
  subscribeProviderCatalog,
  withoutInvalidProviderEntries,
} from "./providerCatalogRegistry.ts";

test("native identity recipes require the new SDK and bounded native output paths", () => {
  const candidate = manifest();
  candidate.sdk_version = PROVIDER_SDK_VERSION;
  const identity = {
    kind: "fresh_login_json_v1" as const,
    authority: "fixture",
    relative_path: ".profile.json",
    subject_path: ["account", "id"],
    tenant_path: ["tenant"],
  };
  candidate.authentication.methods = [
    {
      id: "native",
      label: "Native account",
      flow: "browser_code",
      required_bundle_keys: [],
      native_identity: identity,
      executor: {
        kind: "command_v1",
        component: { kind: "provider_cli", slot: "fixture" },
        arguments: ["auth", "login"],
        terminal: "pipes",
        challenge: "browser_code",
        environment: {},
        preflight: [],
      },
    },
  ];
  validateProviderManifest(candidate);
  candidate.authentication.methods[0]!.native_logout = {
    kind: "command_v1",
    arguments: ["auth", "logout"],
  };
  validateProviderManifest(candidate);
  for (const logout of [
    { kind: "other", arguments: ["logout"] },
    { kind: "command_v1", arguments: ["logout"], extra: true },
    { kind: "command_v1", arguments: [] },
    { kind: "command_v1", arguments: Array(33).fill("logout") },
    { kind: "command_v1", arguments: ["secret\nargument"] },
    { kind: "command_v1", arguments: ["界".repeat(342)] },
  ]) {
    const invalid = structuredClone(candidate);
    Object.assign(invalid.authentication.methods[0]!, {
      native_logout: logout,
    });
    assertThrows(() => validateProviderManifest(invalid));
  }
  const noIdentity = structuredClone(candidate);
  delete noIdentity.authentication.methods[0]!.native_identity;
  assertThrows(() => validateProviderManifest(noIdentity));
  const old = structuredClone(candidate);
  old.sdk_version = "3.1.14";
  assertThrows(() => validateProviderManifest(old));
  for (const invalid of [
    { ...identity, kind: "unknown" },
    { ...identity, extra: "ignored" },
    { ...identity, relative_path: "../other-account" },
    { ...identity, relative_path: "" },
    { ...identity, relative_path: "a".repeat(513) },
    { ...identity, subject_path: [] },
    { ...identity, subject_path: ["x".repeat(129)] },
    { ...identity, tenant_path: ["control\u0000"] },
  ]) {
    const broken = structuredClone(candidate);
    Object.assign(broken.authentication.methods[0]!, {
      native_identity: invalid,
    });
    assertThrows(() => validateProviderManifest(broken));
  }
  // Owner-declared identity names the account card; Provider SDK 3.4.0.
  const declared = structuredClone(candidate);
  declared.sdk_version = "3.4.0";
  Object.assign(declared.authentication.methods[0]!, {
    native_identity: { kind: "owner_declared_v1", authority: "google" },
  });
  validateProviderManifest(declared);
  for (const invalid of [
    { kind: "owner_declared_v1", authority: "google", subject_path: ["x"] },
    { kind: "owner_declared_v1", authority: "bad authority" },
  ]) {
    const broken = structuredClone(declared);
    Object.assign(broken.authentication.methods[0]!, { native_identity: invalid });
    assertThrows(() => validateProviderManifest(broken));
  }
  const declaredOld = structuredClone(declared);
  declaredOld.sdk_version = "3.3.0";
  assertThrows(() => validateProviderManifest(declaredOld));
  const ipv4 = structuredClone(declared);
  Object.assign(ipv4.runtime, { network: "ipv4_only_v1" });
  validateProviderManifest(ipv4);
  const unknownNetwork = structuredClone(ipv4);
  Object.assign(unknownNetwork.runtime, { network: "ipv6_only_v1" });
  assertThrows(() => validateProviderManifest(unknownNetwork));
  const ipv4Old = structuredClone(ipv4);
  ipv4Old.sdk_version = "3.3.0";
  delete (ipv4Old.authentication.methods[0] as Record<string, unknown>).native_identity;
  delete (ipv4Old.authentication.methods[0] as Record<string, unknown>).native_logout;
  assertThrows(() => validateProviderManifest(ipv4Old));
  ipv4Old.sdk_version = "3.4.0";
  validateProviderManifest(ipv4Old);
  // Native custody fences older readers; Provider SDK 3.5.0.
  const custody = structuredClone(ipv4);
  custody.sdk_version = "3.5.0";
  custody.runtime.required_capabilities = [
    ...custody.runtime.required_capabilities,
    "provider.native-custody.v1",
  ];
  validateProviderManifest(custody);
  const custodyOld = structuredClone(custody);
  custodyOld.sdk_version = "3.4.0";
  assertThrows(() => validateProviderManifest(custodyOld));
  // Account sandbox isolation needs custody and IPv4; Provider SDK 3.6.0.
  const sandboxed = structuredClone(custody);
  sandboxed.sdk_version = "3.6.0";
  Object.assign(sandboxed.runtime, { isolation: "account_sandbox_v1" });
  validateProviderManifest(sandboxed);
  const sandboxedOld = structuredClone(sandboxed);
  sandboxedOld.sdk_version = "3.5.0";
  assertThrows(() => validateProviderManifest(sandboxedOld));
  const sandboxedPortable = structuredClone(sandboxed);
  sandboxedPortable.runtime.required_capabilities =
    sandboxedPortable.runtime.required_capabilities.filter(
      (capability) => capability !== "provider.native-custody.v1",
    );
  assertThrows(() => validateProviderManifest(sandboxedPortable));
  const sandboxedDualStack = structuredClone(sandboxed);
  delete (sandboxedDualStack.runtime as Record<string, unknown>).network;
  assertThrows(() => validateProviderManifest(sandboxedDualStack));
  const unknownIsolation = structuredClone(sandboxed);
  Object.assign(unknownIsolation.runtime, { isolation: "account_sandbox_v2" });
  assertThrows(() => validateProviderManifest(unknownIsolation));
  // JWT claims and sole-member paths are Provider SDK 3.3.0 recipes.
  for (const extended of [
    { ...identity, subject_path: ["tokens", "id_token"], subject_claim: ["auth", "user_id"] },
    { ...identity, subject_path: ["*", "user_id"], tenant_path: ["*", "team_id"] },
  ]) {
    const accepted = structuredClone(candidate);
    Object.assign(accepted.authentication.methods[0]!, { native_identity: extended });
    validateProviderManifest(accepted);
    const older = structuredClone(accepted);
    older.sdk_version = "3.2.0";
    assertThrows(() => validateProviderManifest(older));
  }
  const badClaim = structuredClone(candidate);
  Object.assign(badClaim.authentication.methods[0]!, {
    native_identity: { ...identity, subject_claim: [] },
  });
  assertThrows(() => validateProviderManifest(badClaim));
  const secret = structuredClone(candidate);
  secret.authentication.methods[0]!.flow = "secret_input";
  secret.authentication.methods[0]!.required_bundle_keys = ["key"];
  secret.authentication.methods[0]!.executor = {
    kind: "secret_input_v1",
    bundle_key: "key",
    verification_url: "https://example.com/keys",
  };
  assertThrows(() => validateProviderManifest(secret));
});

test("managed profiles require signed capability and validate every argument binding", () => {
  const candidate = manifest();
  candidate.sdk_version = PROVIDER_SDK_VERSION;
  candidate.runtime.managed_profiles = {
    read_only_v1: { arguments: ["--read-only"] },
  };
  assertThrows(() => validateProviderManifest(candidate));
  candidate.runtime.required_capabilities.push("provider.managed-profiles.v1");
  validateProviderManifest(candidate);
  const old = structuredClone(candidate);
  old.sdk_version = "3.1.12";
  assertThrows(() => validateProviderManifest(old));
  for (const profiles of [
    {},
    null,
    { read_write_v1: { arguments: ["--write"] } },
    { read_only_v1: { arguments: [], extra: true } },
    {
      read_only_v1: {
        arguments: [
          {
            source: "sidecar_url",
            sidecar: "undeclared",
            prefix: "",
            suffix: "",
          },
        ],
      },
    },
  ]) {
    const invalid = structuredClone(candidate);
    Object.assign(invalid.runtime, { managed_profiles: profiles });
    assertThrows(() => validateProviderManifest(invalid));
  }
});

test("a Provider may declare signed MCP bindings but not an unknown capability", () => {
  const candidate = manifest();
  candidate.runtime.required_capabilities.push("provider.mcp-bindings.v1");
  validateProviderManifest(candidate);
  const unknown = structuredClone(candidate);
  (unknown.runtime.required_capabilities as string[]).push("provider.unknown.v1");
  assertThrows(() => validateProviderManifest(unknown));
});

test("execution contracts require an exact executor and a capable signed Provider", () => {
  const candidate = manifest();
  candidate.sdk_version = PROVIDER_SDK_VERSION;
  candidate.runtime.required_capabilities.push("provider.execution-jsonrpc.v1");
  candidate.runtime.behavior.execution = {
    interface: "jsonrpc_v1",
    executor_digests: [`sha256:${"a".repeat(64)}`],
  };
  validateProviderManifest(candidate);
  const oldSdk = structuredClone(candidate);
  oldSdk.sdk_version = "3.1.11";
  assertThrows(() => validateProviderManifest(oldSdk));
  const noCapability = structuredClone(candidate);
  noCapability.runtime.required_capabilities = ["provider.runtime.v1"];
  assertThrows(() => validateProviderManifest(noCapability));
  candidate.runtime.behavior.execution.executor_digests = [];
  assertThrows(() => validateProviderManifest(candidate));
});

function manifest(): ProviderManifest {
  const text = {
    component: "text",
    variant: "body",
    value: { source: "literal", value: "ok" },
  } as const;
  return {
    id: "example",
    version: "1.0.0",
    publisher: "test",
    sdk_version: "3.0.0",
    display: {
      name: "Example",
      vendor: "Test",
      summary: "Typed fixture",
      accent: "#000000",
      secondary_accent: "#ffffff",
      logo_asset: "logo",
      icon_asset: "icon",
    },
    ui: {
      schema_version: 1,
      assets: ["logo", "icon", "loading"].map((id) => ({
        id,
        role: id as "logo" | "icon" | "loading",
        media_type: "image/svg+xml",
        digest: `sha256:${"1".repeat(64)}`,
        accessible_label: id,
        content: { kind: "vector_path", view_box: "0 0 1 1", path: "M0 0" },
      })),
      surfaces: {
        card: text,
        setup: text,
        settings: text,
        information: text,
        empty: text,
        loading: text,
        error: text,
        session: text,
      },
    },
    logic: {
      schema_version: 1,
      state: [{ id: "open", value_type: "bool", initial: false }],
      messages: [
        { id: "toggle", payload: {} },
        { id: "done", payload: {} },
        { id: "failed", payload: { detail: "string" } },
      ],
      reducers: [
        {
          message: "toggle",
          assignments: [
            {
              field: "open",
              value: { source: "literal", value: true },
            },
          ],
          effect: "toggle",
        },
      ],
      effects: [
        {
          id: "toggle",
          capability: "install_on_machine",
          request: {},
          success_message: "done",
          failure_message: "failed",
        },
      ],
    },
    configuration: {
      schema_version: 1,
      presets: [
        {
          id: "recommended",
          name: "Recommended",
          detail: "Typed fixture",
          is_default: true,
          values: { model: "fixture" },
        },
      ],
      options: [],
    },
    host: {
      schema_version: 1,
      conversation_compaction: {
        aliases: ["compact"],
        fallback_command: "compact",
      },
      account_usage: { provider: "openai" },
      features: [],
      tool_presentations: [],
    },
    runtime: {
      driver_schema: 1,
      protocol: "test",
      entrypoint: "test",
      behavior: {
        schema_version: 1,
        permission: "portable_v1",
        session: "portable_v1",
        turn_end: "portable_v1",
        configuration: "portable_v1",
        default_preferences: {},
        error_rules: [],
      },
      arguments: [],
      environment: {},
      sidecars: [],
      remove_environment: [],
      remove_environment_prefixes: [],
      dependencies: [
        {
          id: "fixture-runtime",
          version: "1.0.0",
          source: "https://example.invalid/fixture-runtime-1.0.0.tgz",
          integrity: `sha256:${"a".repeat(64)}`,
          private: true,
        },
      ],
      platforms: [
        {
          os: "linux",
          architecture: "x86_64",
          payload_digest: `sha256:${"b".repeat(64)}`,
          launch_command: "fixture-runtime",
          private_components: [
            {
              kind: "provider_cli",
              slot: "fixture",
              dependency: "fixture-runtime",
              command: "fixture-runtime",
            },
          ],
        },
      ],
      required_capabilities: ["provider.runtime.v1"],
    },
    authentication: {
      schema_version: 1,
      required: false,
      portable_schema: "none-v1",
      projection_schema: "none-v1",
      refresh: "service",
      methods: [],
      credential_files: [],
      environment_projection: {},
    },
    compatibility: {
      min_controller_contract: 2,
      max_controller_contract: 2,
      min_machine_contract: 4,
      max_machine_contract: 4,
      ui_component_fingerprint: `sha256:${"2".repeat(64)}`,
      auth_contract_fingerprint: `sha256:${"3".repeat(64)}`,
    },
  };
}

function uiManifest(full = manifest()): ProviderUiManifest {
  const { runtime: _runtime, authentication, ...ui } = full;
  return {
    ...ui,
    authentication: {
      schema_version: authentication.schema_version,
      required: authentication.required,
      presentation:
        authentication.required &&
        authentication.methods.length > 0 &&
        authentication.methods.every(({ flow }) => flow === "secret_input")
          ? "api_key"
          : "account",
      methods: authentication.methods.map(({ id, label, flow }) => ({
        id,
        label,
        flow,
      })),
    },
  };
}

test("Provider SDK validates and executes linked typed logic", () => {
  const fixture = manifest();
  validateProviderManifest(fixture);
  const result = transitionProvider(fixture, initialProviderState(fixture), {
    message: "toggle",
    payload: {},
  });
  assertEquals(result.state.open, true);
  assertEquals(result.effect?.capability, "install_on_machine");
});

test("Provider SDK accepts a future account usage namespace", () => {
  const future = manifest();
  future.host.account_usage = { provider: "future-cloud" };
  validateProviderManifest(future);

  future.host.account_usage.provider = "Future Cloud";
  assertThrows(
    () => validateProviderManifest(future),
    Error,
    "Invalid Provider account usage contract",
  );
});

test("Machine Plugin inventory projects only Agent capability entries", () => {
  const shared = {
    generation_digest: `sha256:${"4".repeat(64)}`,
    contract_fingerprint: `sha256:${"5".repeat(64)}`,
    state: "active",
    active_session_leases: 0,
    replica_state: "absent",
    materialization_state: "not_installed",
  } as const;
  const inventory = [
    {
      ...shared,
      plugin_id: "codex",
      plugin_version: "3.0.0",
      plugin_kind: "agent_provider",
    },
    {
      ...shared,
      plugin_id: "zed",
      plugin_version: "1.0.0",
      plugin_kind: "code_intelligence",
    },
  ];
  assertEquals(projectAgentPluginInventory(inventory), [
    {
      ...shared,
      provider_id: "codex",
      provider_version: "3.0.0",
    },
  ]);
});

test("Provider UI accepts only closed Service authentication presentations", () => {
  const account = uiManifest();
  account.authentication.presentation = "account";
  validateProviderUiManifest(account);

  const apiKey = uiManifest();
  apiKey.authentication.required = true;
  apiKey.authentication.methods = [
    {
      id: "api-key",
      label: "API key",
      flow: "secret_input",
    },
  ];
  apiKey.authentication.presentation = "api_key";
  validateProviderUiManifest(apiKey);

  const mismatched = uiManifest();
  mismatched.authentication.presentation = "api_key";
  assertThrows(
    () => validateProviderUiManifest(mismatched),
    Error,
    "does not match its typed methods",
  );

  const unknown = uiManifest() as unknown as Record<string, unknown>;
  (unknown.authentication as Record<string, unknown>).presentation = "login";
  assertThrows(
    () => validateProviderUiManifest(unknown),
    Error,
    "Invalid Provider UI authentication contract",
  );
});

test("Provider UI schema 2 accepts bounded gradient and activity IR", () => {
  const fixture = manifest();
  fixture.sdk_version = "3.0.0";
  fixture.ui.schema_version = 2;
  const icon = fixture.ui.assets.find((asset) => asset.id === "icon")!;
  if (icon.content.kind !== "vector_path") throw new Error("missing vector");
  icon.content.gradient = {
    x1_percent: 0,
    y1_percent: 0,
    x2_percent: 100,
    y2_percent: 100,
    stops: [
      { offset_percent: 0, color: "#4F6BED" },
      { offset_percent: 100, color: "#168B78" },
    ],
  };
  fixture.ui.surfaces.loading = {
    component: "activity",
    indicator: { kind: "terminal_prompt", interval_ms: 4_200 },
    label: {
      kind: "phrase_cycle",
      phrases: ["Inspecting", "Testing"],
      interval_ms: 4_200,
      suffix: "…",
      effect: "shimmer",
    },
    accessible_label: "Example is working",
  };
  validateProviderManifest(fixture);
});

test("Provider UI accepts the levitating activity only from SDK 3.7.0", () => {
  const fixture = manifest();
  fixture.sdk_version = "3.6.0";
  fixture.ui.schema_version = 2;
  fixture.ui.surfaces.loading = {
    component: "activity",
    indicator: { kind: "asset_levitate", asset: "icon", interval_ms: 2_600 },
    label: {
      kind: "text",
      value: { source: "literal", value: "Working…" },
      effect: "shimmer",
    },
    accessible_label: "Example is working",
  };
  assertThrows(() => validateProviderManifest(fixture), Error, "SDK 3.7.0");
  fixture.sdk_version = "3.7.0";
  validateProviderManifest(fixture);
});

test("Provider UI rejects v2 nodes in v1 and unknown future interfaces", () => {
  const fixture = manifest();
  fixture.ui.surfaces.loading = {
    component: "activity",
    indicator: { kind: "progress_ring" },
    label: {
      kind: "text",
      value: { source: "literal", value: "Thinking…" },
      effect: "none",
    },
    accessible_label: "Example is working",
  };
  assertThrows(() => validateProviderManifest(fixture), Error, "requires UI schema 2");
  fixture.ui.schema_version = 3;
  assertThrows(
    () => validateProviderManifest(fixture),
    Error,
    "Invalid Provider manifest envelope",
  );

  const unknown = manifest();
  unknown.sdk_version = "3.0.0";
  unknown.ui.schema_version = 2;
  unknown.ui.surfaces.loading = {
    component: "activity",
    indicator: { kind: "glyph_cycle", frames: ["·", "✢"], interval_ms: 200 },
    label: {
      kind: "text",
      value: { source: "literal", value: "Thinking…" },
      effect: "none",
    },
    accessible_label: "Example is working",
  };
  const unknownIndicator = unknown.ui.surfaces.loading.indicator as unknown as Record<
    string,
    unknown
  >;
  unknownIndicator.speed_curve = "provider_magic";
  assertThrows(() => validateProviderManifest(unknown), Error, "Invalid Provider glyph activity");
});

test("Provider UI rejects unbounded activity motion before rendering", () => {
  const fixture = manifest();
  fixture.sdk_version = "3.0.0";
  fixture.ui.schema_version = 2;
  fixture.ui.surfaces.loading = {
    component: "activity",
    indicator: { kind: "glyph_cycle", frames: ["·", "✢"], interval_ms: 1 },
    label: {
      kind: "text",
      value: { source: "literal", value: "Thinking…" },
      effect: "none",
    },
    accessible_label: "Example is working",
  };
  assertThrows(() => validateProviderManifest(fixture), Error, "Invalid Provider glyph activity");
});

test("Provider host schema 2 accepts only bounded Transcript variants", () => {
  for (const variant of ["timeline", "workcell", "signal", "terminal"] as const) {
    const fixture = manifest();
    fixture.sdk_version = "3.0.0";
    fixture.host = {
      ...fixture.host,
      schema_version: 2,
      transcript: {
        schema_version: 1,
        thought: {
          variant,
          density: variant === "terminal" ? "compact" : "comfortable",
          active_label: "Thinking",
          current_surface: variant === "timeline" ? "plain" : "soft",
        },
      },
    };
    validateProviderManifest(fixture);
  }

  const legacy = manifest() as unknown as Record<string, unknown>;
  const legacyHost = legacy.host as Record<string, unknown>;
  legacyHost.transcript = {
    schema_version: 1,
    thought: {
      variant: "timeline",
      density: "comfortable",
      current_surface: "plain",
    },
  };
  assertThrows(
    () => validateProviderManifest(legacy),
    Error,
    "schema 1 cannot declare Transcript presentation",
  );

  const missing = manifest() as unknown as Record<string, unknown>;
  (missing.host as Record<string, unknown>).schema_version = 2;
  assertThrows(
    () => validateProviderManifest(missing),
    Error,
    "Invalid Provider Transcript presentation contract",
  );

  const unknown = manifest() as unknown as Record<string, unknown>;
  unknown.sdk_version = "3.0.0";
  const unknownHost = unknown.host as Record<string, unknown>;
  unknownHost.schema_version = 2;
  unknownHost.transcript = {
    schema_version: 1,
    thought: {
      variant: "provider_canvas",
      density: "comfortable",
      current_surface: "plain",
    },
  };
  assertThrows(
    () => validateProviderManifest(unknown),
    Error,
    "Invalid Provider Transcript thought presentation",
  );

  const stringSchema = manifest() as unknown as Record<string, unknown>;
  (stringSchema.host as Record<string, unknown>).schema_version = "1";
  assertThrows(
    () => validateProviderManifest(stringSchema),
    Error,
    "Invalid Provider manifest envelope",
  );
});

test("Provider SDK rejects assignment type drift before rendering", () => {
  const fixture = manifest();
  fixture.logic.reducers[0]!.assignments[0]!.value = {
    source: "literal",
    value: "not-a-boolean",
  };
  assertThrows(() => validateProviderManifest(fixture), Error, "assignment type mismatch");
});

test("Provider SDK host expressions are closed and deterministic", () => {
  const host: ProviderHostContext = {
    provider_version: "1.0.0",
    installation_state: "active",
    authentication_state: "ready",
    distribution_state: "current",
    machine_name: "hawk",
    error_detail: "",
    installed: true,
    auth_ready: true,
    auth_required: true,
    machine_online: true,
    upgrade_available: false,
  };
  assertEquals(
    evaluateExpression(
      {
        op: "all",
        values: [
          { op: "host_equals", field: "installed", value: true },
          {
            op: "not",
            value: {
              op: "host_equals",
              field: "upgrade_available",
              value: true,
            },
          },
        ],
      },
      {},
      host,
    ),
    true,
  );
});

test("Provider SDK validates closed signed tool presentation links", () => {
  const fixture = manifest();
  fixture.host.tool_presentations = [
    {
      tool_name: "FutureTodo",
      renderer: "todo_list_v1",
    },
  ];
  validateProviderManifest(fixture);
  fixture.host.tool_presentations.push({
    tool_name: "FutureTodo",
    renderer: "todo_list_v1",
  });
  assertThrows(
    () => validateProviderManifest(fixture),
    Error,
    "Duplicate Provider tool presentation",
  );
});

test("Provider Catalog distinguishes typed unbound packages from installable releases", () => {
  const fixture = uiManifest();
  const catalog = {
    providers: [
      {
        provider_id: fixture.id,
        provider_version: fixture.version,
        package_digest: `sha256:${"4".repeat(64)}`,
        artifact_digest: null,
        authentication_scope: "none-v1",
        release_state: "unbound",
        release_detail: "runtime is not published",
        publisher: fixture.publisher,
        contract_fingerprint: `sha256:${"5".repeat(64)}`,
        supported_platforms: [{ os: "linux", architecture: "x86_64" }],
        manifest: fixture,
      },
    ],
    authentications: [],
    authentication_executors: [],
  };
  validateProviderCatalog(catalog);
  const leaked = structuredClone(catalog) as unknown as {
    providers: Array<{ manifest: Record<string, unknown> }>;
    authentications: unknown[];
    authentication_executors: unknown[];
  };
  leaked.providers[0]!.manifest.runtime = {};
  assertThrows(() => validateProviderCatalog(leaked), Error, "exposed a private Provider contract");
  catalog.providers[0]!.release_state = "ready";
  assertThrows(() => validateProviderCatalog(catalog), Error, "not content addressed");
});

function readyCatalogEntry(ui: ProviderUiManifest, digit: string) {
  return {
    provider_id: ui.id,
    provider_version: ui.version,
    package_digest: `sha256:${digit.repeat(64)}`,
    artifact_digest: `sha256:${digit.repeat(64)}`,
    authentication_scope: "none-v1",
    release_state: "ready",
    publisher: ui.publisher,
    contract_fingerprint: `sha256:${digit.repeat(64)}`,
    supported_platforms: [{ os: "linux", architecture: "x86_64" }],
    manifest: ui,
  };
}

test("Provider Catalog skips one unrenderable release instead of rejecting every Provider", () => {
  const fixture = uiManifest();
  // A release whose only sign-in method is native-only reaches the Catalog
  // with an empty public method list (matrix-pi-gemini 0.1.1).
  const broken = structuredClone(fixture);
  broken.version = "0.0.1";
  broken.authentication = { ...broken.authentication, required: true, methods: [] };
  const payload = {
    providers: [readyCatalogEntry(fixture, "4"), readyCatalogEntry(broken, "5")],
    authentications: [],
    authentication_executors: [],
  };
  assertThrows(() => validateProviderCatalog(payload), Error, "no UI authentication method");
  const warn = console.warn;
  const warnings: unknown[] = [];
  console.warn = (...args: unknown[]) => warnings.push(args);
  try {
    const catalog = validateProviderCatalog(withoutInvalidProviderEntries(payload));
    assertEquals(
      catalog.providers.map((provider) => provider.provider_version),
      [fixture.version],
    );
    assertEquals(warnings.length, 1);
  } finally {
    console.warn = warn;
  }
});

test("every authenticated Provider package keeps a public sign-in method", async () => {
  const { readdir, readFile } = await import("node:fs/promises");
  const root = new URL("../../plugins/", import.meta.url);
  for (const dir of await readdir(root, { withFileTypes: true })) {
    if (!dir.isDirectory()) continue;
    let raw: string;
    try {
      raw = await readFile(new URL(`${dir.name}/provider.json`, root), "utf8");
    } catch {
      continue;
    }
    const authentication = (
      JSON.parse(raw) as {
        authentication?: { required?: boolean; methods?: Array<{ native_identity?: unknown }> };
      }
    ).authentication;
    if (!authentication?.required) continue;
    // The Catalog strips native-identity methods; without a portable twin the
    // published UI contract has no method and the Web UI must drop the release.
    assertEquals(
      (authentication.methods ?? []).some((method) => method.native_identity == null),
      true,
      `${dir.name} needs a sign-in method without native_identity`,
    );
  }
});

test("Provider Catalog preserves presentation for historical SDK releases", () => {
  const fixture = uiManifest();
  fixture.sdk_version = "2.4.0";
  const catalog = {
    providers: [
      {
        provider_id: fixture.id,
        provider_version: fixture.version,
        package_digest: `sha256:${"4".repeat(64)}`,
        artifact_digest: `sha256:${"5".repeat(64)}`,
        authentication_scope: "none-v1",
        release_state: "ready",
        publisher: fixture.publisher,
        contract_fingerprint: `sha256:${"6".repeat(64)}`,
        supported_platforms: [{ os: "linux", architecture: "x86_64" }],
        manifest: fixture,
      },
    ],
    authentications: [],
    authentication_executors: [],
  };

  validateProviderCatalog(catalog);
  assertThrows(() => validateProviderUiManifest(fixture), Error, "is incompatible");
});

test("Provider Catalog accepts a first Service authentication in progress", () => {
  const fixture = manifest();
  const status = {
    provider_id: fixture.id,
    auth_generation: 0,
    authentication_state: "authenticating",
    distribution_state: "none",
    auth_contract_fingerprint: fixture.compatibility.auth_contract_fingerprint,
    authentication_scope: fixture.authentication.portable_schema,
    portable_schema: fixture.authentication.portable_schema,
    projection_schema: fixture.authentication.projection_schema,
    updated_at_ms: 1,
  };
  validateProviderCatalog({
    providers: [],
    authentications: [status],
    authentication_executors: [],
  });
  status.authentication_state = "ready";
  assertThrows(
    () =>
      validateProviderCatalog({
        providers: [],
        authentications: [status],
        authentication_executors: [],
      }),
    Error,
    "Invalid Provider authentication status",
  );
});

test("Provider Catalog validates exact temporary authentication executors", () => {
  const executor = {
    provider_id: "codex",
    provider_version: "1.1.1",
    generation_digest: `sha256:${"a".repeat(64)}`,
  };
  validateProviderCatalog({
    providers: [],
    authentications: [],
    authentication_executors: [executor],
  });
  validateProviderCatalog({
    providers: [],
    authentications: [],
    authentication_executors: [
      { ...executor, machine_id: "machine-a" },
      { ...executor, machine_id: "machine-b" },
    ],
  });
  assertThrows(
    () =>
      validateProviderCatalog({
        providers: [],
        authentications: [],
        authentication_executors: [executor, executor],
      }),
    Error,
    "Duplicate Provider authentication executor",
  );
});

test("Service authentication selects the newest exact active executor", () => {
  const olderManifest = uiManifest();
  olderManifest.authentication.required = true;
  olderManifest.authentication.presentation = "account";
  olderManifest.authentication.methods = [
    {
      id: "account",
      label: "Account",
      flow: "device_code",
    },
  ];
  const older: ProviderCatalogEntry = {
    provider_id: olderManifest.id,
    provider_version: "1.0.0",
    package_digest: `sha256:${"1".repeat(64)}`,
    artifact_digest: `sha256:${"2".repeat(64)}`,
    authentication_scope: "example-auth-v1",
    release_state: "ready",
    publisher: olderManifest.publisher,
    contract_fingerprint: `sha256:${"3".repeat(64)}`,
    supported_platforms: [{ os: "linux", architecture: "x86_64" }],
    manifest: olderManifest,
  };
  const latestManifest = structuredClone(olderManifest);
  latestManifest.version = "1.1.0";
  const latest: ProviderCatalogEntry = {
    ...older,
    provider_version: latestManifest.version,
    package_digest: `sha256:${"4".repeat(64)}`,
    artifact_digest: `sha256:${"5".repeat(64)}`,
    manifest: latestManifest,
  };
  assertEquals(
    providerAuthenticationExecutorEntry(
      {
        providers: [latest, older],
        authentications: [],
        authentication_executors: [
          {
            provider_id: older.provider_id,
            provider_version: older.provider_version,
            generation_digest: older.artifact_digest!,
          },
        ],
      },
      older.provider_id,
      "account",
    ),
    older,
  );
  const catalog = {
    providers: [latest, older],
    authentications: [],
    authentication_executors: [
      {
        machine_id: "machine-a",
        provider_id: older.provider_id,
        provider_version: older.provider_version,
        generation_digest: older.artifact_digest!,
      },
      {
        machine_id: "machine-b",
        provider_id: latest.provider_id,
        provider_version: latest.provider_version,
        generation_digest: latest.artifact_digest!,
      },
    ],
  };
  assertEquals(
    providerAuthenticationExecutorEntry(catalog, older.provider_id, "account", "machine-a"),
    { ...older, machine_id: "machine-a" },
  );
  assertEquals(
    providerAuthenticationExecutorEntry(catalog, older.provider_id, "account", "offline"),
    undefined,
  );
  assertEquals(providerAuthenticationExecutorEntry(catalog, older.provider_id, "account"), {
    ...latest,
    machine_id: "machine-b",
  });
});

test("Machine Provider UI resolves the exact installed package", () => {
  const firstManifest = uiManifest();
  const first: ProviderCatalogEntry = {
    provider_id: firstManifest.id,
    provider_version: firstManifest.version,
    package_digest: `sha256:${"2".repeat(64)}`,
    artifact_digest: `sha256:${"3".repeat(64)}`,
    authentication_scope: "none-v1",
    release_state: "ready",
    publisher: firstManifest.publisher,
    contract_fingerprint: `sha256:${"6".repeat(64)}`,
    supported_platforms: [{ os: "linux", architecture: "x86_64" }],
    manifest: firstManifest,
  };
  const secondManifest = uiManifest();
  secondManifest.version = "2.0.0";
  const second: ProviderCatalogEntry = {
    ...first,
    provider_version: secondManifest.version,
    package_digest: `sha256:${"4".repeat(64)}`,
    artifact_digest: `sha256:${"5".repeat(64)}`,
    manifest: secondManifest,
  };
  assertEquals(
    exactProviderEntry(
      [second, first],
      first.provider_id,
      first.provider_version,
      first.artifact_digest!,
    ),
    first,
  );
  assertEquals(
    providerEntryForIdentity(
      [second, first],
      first.provider_id,
      first.provider_version,
      first.artifact_digest!,
    ),
    first,
  );
  assertEquals(
    providerEntryForIdentity(
      [second, first],
      first.provider_id,
      first.provider_version,
      `sha256:${"9".repeat(64)}`,
    ),
    undefined,
  );
  assertEquals(providerEntryForIdentity([first, second], first.provider_id), second);
  assertEquals(
    providerPresentationEntry(
      [second, first],
      first.provider_id,
      first.provider_version,
      first.artifact_digest!,
    ),
    second,
  );
  second.manifest.ui.schema_version = 2;
  second.release_state = "unbound";
  assertEquals(
    providerPresentationEntry(
      [second],
      first.provider_id,
      first.provider_version,
      first.artifact_digest!,
    ),
    second,
  );
  assertEquals(
    providerPresentationEntry(
      [second, first],
      first.provider_id,
      first.provider_version,
      first.artifact_digest!,
    ),
    first,
  );
  second.release_state = "ready";
  assertEquals(
    providerPresentationEntry(
      [second, first],
      first.provider_id,
      first.provider_version,
      first.artifact_digest!,
    ),
    second,
  );
  first.manifest.ui.schema_version = 2;
  second.manifest.host = {
    ...second.manifest.host,
    schema_version: 2,
    transcript: {
      schema_version: 1,
      thought: {
        variant: "workcell",
        density: "comfortable",
        active_label: "Thinking",
        current_surface: "soft",
      },
    },
  };
  assertEquals(
    providerPresentationEntry(
      [second, first],
      first.provider_id,
      first.provider_version,
      first.artifact_digest!,
    ),
    second,
  );
  first.manifest.host = {
    ...first.manifest.host,
    schema_version: 2,
    transcript: {
      schema_version: 1,
      thought: {
        variant: "timeline",
        density: "comfortable",
        current_surface: "plain",
      },
    },
  };
  const { transcript: _transcript, ...legacyHost } = second.manifest.host;
  second.manifest.host = { ...legacyHost, schema_version: 1 };
  assertEquals(
    providerPresentationEntry(
      [second, first],
      first.provider_id,
      first.provider_version,
      first.artifact_digest!,
    ),
    first,
  );
  const installed = {
    provider_id: first.provider_id,
    provider_version: first.provider_version,
    generation_digest: first.artifact_digest!,
    contract_fingerprint: first.contract_fingerprint,
    state: "active",
    active_session_leases: 0,
    replica_state: "absent",
    materialization_state: "not_installed",
  } as const;
  const [joined] = joinProviderInstallations([second, first], [installed]);
  assertEquals(joined?.latestEntry, second);
  assertEquals(joined?.installedEntry, first);

  const [missingExact] = joinProviderInstallations([second], [installed]);
  assertEquals(missingExact?.latestEntry, second);
  assertEquals(missingExact?.installedEntry, undefined);

  const orphan = { ...installed, provider_id: "orphaned-provider" };
  const orphaned = joinProviderInstallations([], [orphan]);
  assertEquals(orphaned[0]?.providerId, "orphaned-provider");
  assertEquals(orphaned[0]?.latestEntry, undefined);
});

test("Machine Provider capabilities select the newest compatible release", () => {
  const legacyManifest = uiManifest();
  legacyManifest.host.schema_version = 1;
  const legacy: ProviderCatalogEntry = {
    provider_id: legacyManifest.id,
    provider_version: legacyManifest.version,
    package_digest: `sha256:${"1".repeat(64)}`,
    artifact_digest: `sha256:${"2".repeat(64)}`,
    authentication_scope: "none-v1",
    release_state: "ready",
    publisher: legacyManifest.publisher,
    contract_fingerprint: `sha256:${"3".repeat(64)}`,
    supported_platforms: [{ os: "linux", architecture: "x86_64" }],
    manifest: legacyManifest,
    compatibility_requirements: {
      plugin_sdk_version: "1.4.2",
      manifest_schema: 1,
      package_schema: 1,
      release_schema: 2,
      plugin_kind: "agent_provider",
      payload_schema: 2,
      host_bundle_schema: 1,
      host_schema: 1,
    },
  };
  const currentManifest = uiManifest();
  currentManifest.version = "2.0.0";
  currentManifest.host.schema_version = 2;
  currentManifest.host.transcript = {
    schema_version: 1,
    thought: {
      variant: "workcell",
      density: "comfortable",
      active_label: "Thinking",
      current_surface: "soft",
    },
  };
  const current: ProviderCatalogEntry = {
    ...legacy,
    provider_version: currentManifest.version,
    package_digest: `sha256:${"4".repeat(64)}`,
    artifact_digest: `sha256:${"5".repeat(64)}`,
    manifest: currentManifest,
  };
  const legacyMachine: ProviderContractInventory = {
    provider_sdk_version: "3.0.0",
    min_package_schema: 1,
    max_package_schema: 2,
    min_runtime_binding_schema: 1,
    max_runtime_binding_schema: 2,
    min_ui_schema: 1,
    max_ui_schema: 2,
    min_host_schema: 1,
    max_host_schema: 1,
    machine_contract: 4,
  };
  const pluginMachine: PluginContractInventory = {
    plugin_sdk_version: "1.4.2",
    min_manifest_schema: 1,
    max_manifest_schema: 1,
    min_package_schema: 1,
    max_package_schema: 1,
    min_release_schema: 1,
    max_release_schema: 2,
    min_agent_provider_schema: 2,
    max_agent_provider_schema: 2,
    min_authentication_provider_schema: 1,
    max_authentication_provider_schema: 1,
    min_code_intelligence_schema: 1,
    max_code_intelligence_schema: 1,
    min_host_bundle_schema: 1,
    max_host_bundle_schema: 1,
    min_host_schema: 1,
    max_host_schema: 1,
  };
  const target = {
    platform: "linux" as const,
    architecture: "x86_64" as const,
    provider_contracts: legacyMachine,
    plugin_contracts: pluginMachine,
  };
  assertEquals(latestCompatibleProviderEntries([current, legacy], target), [legacy]);
  assertEquals(providerCompatibilityProblem(current, target)?.code, "host_schema_unsupported");
  const [joined] = joinProviderInstallations([current, legacy], [], target);
  assertEquals(joined?.latestEntry, current);
  assertEquals(joined?.latestCompatibleEntry, legacy);
  assertEquals(joined?.latestCompatibility?.code, "host_schema_unsupported");

  const unpublishedCurrent = {
    ...current,
    release_state: "unbound" as const,
    artifact_digest: null,
  };
  assertEquals(serviceAuthenticationProviderEntries([unpublishedCurrent, legacy]), [legacy]);
  assertEquals(serviceAuthenticationProviderEntries([current, legacy]), [current]);
  const [readyFallback] = latestCompatibleProviderEntries([unpublishedCurrent, legacy], {
    ...target,
    provider_contracts: { ...legacyMachine, max_host_schema: 2 },
  });
  assertEquals(readyFallback, legacy);

  const currentMachine = { ...legacyMachine, max_host_schema: 2 };
  assertEquals(
    latestCompatibleProviderEntries([current, legacy], {
      ...target,
      provider_contracts: currentMachine,
    }),
    [current],
  );
  assertEquals(
    providerCompatibilityProblem(current, {
      platform: "linux",
      architecture: "x86_64",
      plugin_contracts: pluginMachine,
    })?.code,
    "capability_inventory_unavailable",
  );
});

test("Machine Provider capability inventories reject unknown fields", () => {
  assertThrows(
    () =>
      validateProviderContractInventory({
        provider_sdk_version: "3.0.0",
        min_package_schema: 1,
        max_package_schema: 2,
        min_runtime_binding_schema: 1,
        max_runtime_binding_schema: 2,
        min_ui_schema: 1,
        max_ui_schema: 2,
        min_host_schema: 1,
        max_host_schema: 2,
        machine_contract: 4,
        future_field: true,
      }),
    Error,
    "Invalid Machine Provider capability inventory",
  );
});

test("generic Plugin capabilities reject a newer outer release before install", () => {
  const provider = uiManifest();
  const entry: ProviderCatalogEntry = {
    provider_id: provider.id,
    provider_version: provider.version,
    package_digest: `sha256:${"1".repeat(64)}`,
    artifact_digest: `sha256:${"2".repeat(64)}`,
    authentication_scope: "none-v1",
    release_state: "ready",
    publisher: provider.publisher,
    contract_fingerprint: `sha256:${"3".repeat(64)}`,
    supported_platforms: [{ os: "linux", architecture: "x86_64" }],
    manifest: provider,
    compatibility_requirements: {
      plugin_sdk_version: "1.4.2",
      manifest_schema: 1,
      package_schema: 1,
      release_schema: 2,
      plugin_kind: "agent_provider",
      payload_schema: 2,
      host_bundle_schema: 1,
      host_schema: 1,
    },
  };
  const pluginContracts: PluginContractInventory = {
    plugin_sdk_version: "1.4.2",
    min_manifest_schema: 1,
    max_manifest_schema: 1,
    min_package_schema: 1,
    max_package_schema: 1,
    min_release_schema: 1,
    max_release_schema: 1,
    min_agent_provider_schema: 2,
    max_agent_provider_schema: 2,
    min_authentication_provider_schema: 1,
    max_authentication_provider_schema: 1,
    min_code_intelligence_schema: 1,
    max_code_intelligence_schema: 1,
    min_host_bundle_schema: 1,
    max_host_bundle_schema: 1,
    min_host_schema: 1,
    max_host_schema: 1,
  };
  assertEquals(
    providerCompatibilityProblem(entry, {
      platform: "linux",
      architecture: "x86_64",
      plugin_contracts: pluginContracts,
    })?.code,
    "plugin_release_schema_unsupported",
  );
  assertThrows(
    () => validatePluginContractInventory({ ...pluginContracts, future: 2 }),
    Error,
    "Invalid Machine Plugin capability inventory",
  );
});

test("Provider SDK rejects unknown behavior profiles and unsafe retry rules", () => {
  const unknown = manifest() as unknown as Record<string, unknown>;
  const runtime = unknown.runtime as Record<string, unknown>;
  const behavior = runtime.behavior as Record<string, unknown>;
  behavior.permission = "provider_specific_magic";
  assertThrows(() => validateProviderManifest(unknown), Error, "behavior contract");

  const unsafe = manifest();
  unsafe.runtime.behavior.error_rules.push({
    when: { op: "contains", value: "retry" },
    retry_once_without_visible_update: true,
    keep_worker_alive: false,
  });
  assertThrows(() => validateProviderManifest(unsafe), Error, "must keep the worker alive");
});

test("Provider SDK rejects runtime bindings that do not export their launch command", () => {
  const fixture = manifest();
  fixture.runtime.platforms[0]!.private_components[0]!.command = "different-command";
  assertThrows(() => validateProviderManifest(fixture), Error, "launch command");
});

test("Provider SDK keeps effects inside their typed lifecycle surfaces", () => {
  const fixture = manifest();
  fixture.ui.surfaces.settings = {
    component: "button",
    label: { source: "literal", value: "Wrong scope" },
    style: "primary",
    emit: { message: "toggle", payload: {} },
  };
  assertThrows(
    () => validateProviderManifest(fixture),
    Error,
    "is not allowed on settings surface",
  );
});

test("Provider SDK enforces semantic release identity and precedence", () => {
  assertEquals(compareProviderVersions("1.0.0-rc.10", "1.0.0-rc.2"), 1);
  assertEquals(compareProviderVersions("1.0.0", "1.0.0-rc.10"), 1);
  const fixture = manifest();
  fixture.id = "..";
  assertThrows(() => validateProviderManifest(fixture), Error, "manifest envelope");
  fixture.id = "example";
  fixture.version = "1.0";
  assertThrows(() => validateProviderManifest(fixture), Error, "manifest envelope");
});

test("Provider SDK rejects incompatible authoring SDK versions before rendering", () => {
  const newer = manifest();
  const [major, minor, patch] = PROVIDER_SDK_VERSION.split(".").map(Number);
  newer.sdk_version = `${major}.${minor}.${patch! + 1}`;
  assertThrows(() => validateProviderManifest(newer), Error, "is incompatible");

  const current = manifest();
  current.sdk_version = PROVIDER_SDK_VERSION;
  validateProviderManifest(current);

  const oldMajor = manifest();
  oldMajor.sdk_version = "2.99.0";
  assertThrows(() => validateProviderManifest(oldMajor), Error, "is incompatible");
});

test("Provider SDK links session sidecars, components, and auth projections", () => {
  const fixture = manifest();
  fixture.runtime.behavior.configuration = "openai_gateway_v1";
  fixture.runtime.required_capabilities.push("provider.gateway.v1");
  fixture.runtime.platforms[0]!.private_components.push({
    kind: "provider_gateway",
    slot: "gateway",
    dependency: "fixture-runtime",
    command: "fixture-gateway",
  });
  fixture.runtime.sidecars.push({
    id: "gateway",
    component: { kind: "provider_gateway", slot: "gateway" },
    arguments: [],
    environment: {},
    auth_environment: ["FIXTURE_API_KEY"],
    transport: {
      kind: "loopback_http_v1",
      listen_argument: "--listen",
      health_path: "/healthz",
      timeout_ms: 8_000,
    },
  });
  fixture.runtime.arguments.push({
    source: "sidecar_url",
    sidecar: "gateway",
    prefix: 'base_url="',
    suffix: '/v1"',
  });
  fixture.authentication.environment_projection.FIXTURE_API_KEY = "api_key";
  validateProviderManifest(fixture);

  fixture.runtime.sidecars[0]!.id = "renamed-gateway";
  assertThrows(() => validateProviderManifest(fixture), Error, "unknown sidecar");
});

test("Machine Provider inventory uses the exact Rust protocol state union", () => {
  const inventory = [
    {
      provider_id: "grok",
      provider_version: "1.0.0",
      generation_digest: `sha256:${"4".repeat(64)}`,
      contract_fingerprint: `sha256:${"5".repeat(64)}`,
      state: "incompatible",
      active_session_leases: 0,
      replica_state: "pending",
      materialization_state: "not_installed",
    },
  ];
  assertEquals(validateMachineProviderInventory(inventory), inventory);

  const drifted = structuredClone(inventory) as Array<Record<string, unknown>>;
  drifted[0]!.state = "probing";
  assertThrows(
    () => validateMachineProviderInventory(drifted),
    Error,
    "Invalid Machine Provider inventory entry",
  );
});

test("Catalog refresh publishes new recommendations without racing foreground requests", async () => {
  const previousFetch = globalThis.fetch;
  const olderManifest = uiManifest();
  const latestManifest = structuredClone(olderManifest);
  latestManifest.version = "1.1.0";
  latestManifest.configuration.presets = [
    {
      id: "balanced",
      name: "Balanced",
      detail: "Updated default",
      is_default: true,
      values: { model: "balanced-model" },
    },
    {
      id: "frontier",
      name: "Frontier",
      detail: "Newly available model",
      is_default: false,
      values: { model: "frontier-model" },
    },
  ];
  const entry = (manifest: ProviderUiManifest): ProviderCatalogEntry => ({
    provider_id: manifest.id,
    provider_version: manifest.version,
    package_digest: `sha256:${"4".repeat(64)}`,
    artifact_digest: `sha256:${"5".repeat(64)}`,
    authentication_scope: "none-v1",
    release_state: "ready",
    publisher: manifest.publisher,
    contract_fingerprint: `sha256:${"6".repeat(64)}`,
    supported_platforms: [{ os: "linux", architecture: "x86_64" }],
    manifest,
  });
  let published = olderManifest;
  let requests = 0;
  let notifications = 0;
  let unavailable = false;
  const unsubscribe = subscribeProviderCatalog(() => notifications++);
  globalThis.fetch = () => {
    requests++;
    return Promise.resolve(
      unavailable
        ? new Response("Service recovering", { status: 503 })
        : Response.json({
            providers: [entry(published)],
            authentications: [],
            authentication_executors: [],
          }),
    );
  };
  try {
    await loadProviderCatalog(true);
    published = latestManifest;
    await loadProviderCatalog();
    assertEquals(requests, 1);
    assertEquals(currentProviderEntry("example")?.provider_version, "1.0.0");

    await Promise.all([loadProviderCatalog(true), loadProviderCatalog(true)]);
    assertEquals(requests, 2);
    assertEquals(notifications, 2);
    assertEquals(currentProviderEntry("example")?.provider_version, "1.1.0");
    assertEquals(
      currentProviderEntry("example")?.manifest.configuration.presets.map((preset) => [
        preset.id,
        preset.is_default,
      ]),
      [
        ["balanced", true],
        ["frontier", false],
      ],
    );

    unavailable = true;
    await assertRejects(() => loadProviderCatalog(true), Error, "Service recovering");
    assertEquals(currentProviderEntry("example")?.provider_version, "1.1.0");
    assertEquals(notifications, 2);
  } finally {
    unsubscribe();
    globalThis.fetch = previousFetch;
  }
});

test("a retained older-SDK generation still renders but never installs", () => {
  // macbook-air ran claude-code 1.1.2, authored against Provider SDK 2.4.0.
  // Refusing to draw it turned the whole application into an error screen.
  const retained = uiManifest() as unknown as Record<string, unknown>;
  retained.sdk_version = "2.4.0";

  assertThrows(
    () => validateProviderUiManifest(retained),
    Error,
    "is incompatible with Matrix Provider SDK",
  );
  // Presentation must survive the same manifest.
  validateProviderUiPresentation(retained);

  // Leniency is limited to the SDK major. An unreadable surface schema is
  // still refused, so this does not become a way to render anything.
  const unsupportedHost = uiManifest() as unknown as Record<string, unknown>;
  (unsupportedHost.host as Record<string, unknown>).schema_version = 99;
  assertThrows(
    () => validateProviderUiPresentation(unsupportedHost),
    Error,
    "Invalid Provider manifest envelope",
  );
});

function backendFixture(): ProviderUiManifest {
  const m = uiManifest();
  m.sdk_version = "3.11.0";
  m.authentication.schema_version = 2;
  m.compatibility.min_controller_contract = 3;
  m.compatibility.max_controller_contract = 3;
  const method = {
    id: "login",
    kind: "subscription" as const,
    custody: "machine_native" as const,
    credential_schema: "native",
    requires_host_placement_pin: true,
    service_admission_required: false,
    identity_extractor: "subject",
    network_constraints: [],
  };
  m.backends = [
    {
      id: "example.primary",
      available: true,
      vendor: "vendor",
      methods: [method, { ...method, id: "key", kind: "api_key", custody: "portable" }],
    },
    { id: "example.disabled", available: false, vendor: "other", methods: [method] },
  ];
  return m;
}

test("Backend reader preserves legacy projections", () => {
  const legacy = uiManifest();
  const original = JSON.stringify(legacy);
  validateProviderUiManifest(legacy);
  assertEquals(JSON.stringify(legacy), original);
  for (const backends of [null, [], backendFixture().backends])
    assertThrows(() => validateProviderUiManifest({ ...legacy, backends }));
  const candidate = backendFixture();
  validateProviderUiManifest(candidate);
  const b = candidate.backends![0]!;
  for (const bad of [
    { ...b, id: "example../other" },
    { ...b, machine: "ovh" },
    { ...b, methods: [] },
    { ...b, methods: [{ ...b.methods[0], custody: null }] },
    { ...b, methods: [b.methods[0], b.methods[0]] },
  ]) {
    assertThrows(() => validateProviderUiManifest({ ...candidate, backends: [bad] }));
  }
  for (const sdk_version of ["3.10.0", "4.0.0", "3.12.0"])
    assertThrows(() => validateProviderUiManifest({ ...candidate, sdk_version }));
  assertThrows(() => validateProviderUiManifest({ ...candidate, backends: [b, b] }));
});

test("Provider compatibility uses each catalog entry package schema", () => {
  const old = readyCatalogEntry(uiManifest(), "1");
  const future = { ...readyCatalogEntry(backendFixture(), "2"), provider_package_schema: 3 };
  const catalog = { providers: [old, future], authentications: [], authentication_executors: [] };
  validateProviderCatalog(catalog);
  for (const provider_package_schema of [null, undefined, 2, 4, "3"])
    assertThrows(() =>
      validateProviderCatalog({ ...catalog, providers: [{ ...future, provider_package_schema }] }),
    );
  for (const max_package_schema of [2, 3]) {
    const target = {
      platform: "linux" as const,
      architecture: "x86_64" as const,
      provider_contracts: {
        provider_sdk_version: "3.11.0",
        min_package_schema: 2,
        max_package_schema,
        min_runtime_binding_schema: 2,
        max_runtime_binding_schema: 2,
        min_ui_schema: 1,
        max_ui_schema: 2,
        min_host_schema: 1,
        max_host_schema: 2,
        machine_contract: 4,
      },
    };
    const [a, b] = validateProviderCatalog(catalog).providers;
    assertEquals(
      providerCompatibilityProblem({ ...a!, release_state: "unbound" }, target),
      undefined,
    );
    assertEquals(
      providerCompatibilityProblem({ ...b!, release_state: "unbound" }, target)?.code,
      max_package_schema === 2 ? "package_schema_unsupported" : undefined,
    );
  }
});

test("legacy MachineSummary accepts contract four Providers", () => {
  const max_package_schema = 3;
  const target = {
    platform: "linux" as const,
    architecture: "x86_64" as const,
    provider_contracts: {
      provider_sdk_version: "3.11.0",
      min_package_schema: 2,
      max_package_schema,
      min_runtime_binding_schema: 2,
      max_runtime_binding_schema: 2,
      min_ui_schema: 1,
      max_ui_schema: 2,
      min_host_schema: 1,
      max_host_schema: 2,
      machine_contract: 4,
    },
  };

  const legacy = uiManifest();
  legacy.compatibility.max_machine_contract = 4;
  const entry = readyCatalogEntry(legacy, "1");
  assertEquals(
    providerCompatibilityProblem({ ...entry, release_state: "unbound" }, target),
    undefined,
  );
  assertEquals(Object.hasOwn(entry, "provider_package_schema"), false);
});
