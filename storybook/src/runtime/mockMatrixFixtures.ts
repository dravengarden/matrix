import type { MachinePluginInventory } from "@cowboy/provider-ui";
import type { DraftDocument } from "@cowboy/web/documents/model";
import type {
  ConfigOption,
  Envelope,
  MachineSummary,
  SessionMeta,
  WireQueued,
} from "@cowboy/web/protocol";
import type { SessionFoldersValue } from "@cowboy/web/sessionFolders";
import type {
  CodeChanges,
  CodeDocument,
  CodeManifest,
  CodeTreePage,
  GitRepositorySnapshot,
} from "@cowboy/web/review/codeApi";
import type { UsageSnapshot } from "@cowboy/web/usageLimits";
import type { CallApproval } from "@cowboy/web/callApproval";
import type { ManagedCallDetail } from "@cowboy/web/managedCalls";
import {
  DEMO_PROVIDERS, DEMO_PROVIDER_IDS, demoConfigOptions, isDemoProvider,
  type DemoProviderId,
} from "../fixtures/providerFacts";

export type LiveScenarioId = "workspace" | "approval" | "empty" | "palette";

export interface MockCodeFile {
  path: string;
  status: "modified" | "added" | "deleted";
  additions: number;
  deletions: number;
  content: string;
  diff: string;
}

export interface MockQueueWire {
  queue: WireQueued[];
  drafts: WireQueued[];
  editing: string | null;
}

export interface LiveScenarioState {
  scenario: LiveScenarioId;
  machines: MachineSummary[];
  sessions: SessionMeta[];
  folders: SessionFoldersValue;
  titles: Record<string, string>;
  order: string[];
  workspaceOrder: string[];
  timelines: Map<string, Envelope[]>;
  configOptions: Map<string, ConfigOption[]>;
  queues: Map<string, MockQueueWire>;
  callApprovals: Map<string, CallApproval | null>;
  managedCalls?: ManagedCallDetail[];
  usage: UsageSnapshot;
  codeFiles: Map<string, MockCodeFile>;
  activeSessionId: string;
}

export const STORYBOOK_USER_ID = "usr-draven";
const BOOT_HEX = Array.from({ length: 16 }, (_, i) =>
  Math.floor(Math.random() * 0xffff)
    .toString(16)
    .padStart(4, "0")
).join("");
export const STORYBOOK_DATASET_ID = `dataset-${BOOT_HEX}`;

export const DEMO_NOW = Date.UTC(2026, 11, 3, 7, 55, 0);
const NOW = DEMO_NOW;

export const PALETTE_DRAFT: DraftDocument = {
  id: "draft-live-palette-release",
  title: "Release checklist",
  kind: "document",
  parent_id: null,
  body: "# Release checklist\n\nRecord the verification receipt before publishing.",
  attachments: [],
  revision: 1,
  body_revision: 1,
  metadata_revision: 1,
  updated_at_ms: NOW - 900_000,
  deleted: false,
};

function installedPlugin(id: string, version: string, digestByte: string): MachinePluginInventory {
  return {
    plugin_id: id,
    plugin_version: version,
    plugin_kind: "agent_provider",
    generation_digest: `sha256:${digestByte.repeat(64)}`,
    contract_fingerprint: `sha256:${digestByte.repeat(64)}`,
    state: "active",
    active_session_leases: 1,
    auth_generation: 1,
    replica_state: "current",
    materialization_state: "current",
  };
}

/** Stable source roots, shared by the full-app harness and draft cockpit. */
export const DEMO_WORKSPACES = {
  cowboy: { id: "ws-cowboy", display_name: "cowboy", canonical_path: "/srv/storage/fast0/agent/worktrees/cowboy/storybook-11" },
  columbus: { id: "ws-columbus", display_name: "columbus", canonical_path: "/srv/storage/fast0/projects/columbus" },
  marketplace: { id: "ws-suger", display_name: "marketplace-service", canonical_path: "/srv/storage/fast0/workspaces/suger/projects/marketplace-service" },
  ios: { id: "ws-ios", display_name: "cowboy-ios", canonical_path: "/Users/demo/src/cowboy-ios" },
  cardea: { id: "ws-cardea", display_name: "Cardea", canonical_path: "/srv/storage/fast0/projects/columbus/cardea" },
  cardeaMac: { id: "ws-cardea", display_name: "Cardea", canonical_path: "/Users/demo/src/columbus/cardea" },
  garden: { id: "ws-garden", display_name: "Garden", canonical_path: "/Users/demo/src/garden" },
  stormbird: { id: "ws-stormbird", display_name: "Stormbird", canonical_path: "/opt/workspaces/stormbird" },
} as const;

function demoMachine(
  id: "hawk" | "falcon" | "ovh",
  providerIds: readonly DemoProviderId[],
  workspaces: MachineSummary["workspaces"],
  resources: NonNullable<MachineSummary["resources"]>,
  capacity: number,
): MachineSummary {
  return {
    id,
    display_name: id,
    platform: id === "falcon" ? "macos" : "linux",
    architecture: id === "falcon" ? "aarch64" : "x86_64",
    status: "online",
    local: id === "hawk",
    connected: true,
    schedulable: true,
    workspaces,
    workspace_revision: "rev-2026-12-03",
    workspace_owner: "cowboy",
    components: providerIds.map((provider) => ({
      id: { kind: "provider", slot: provider },
      state: "ready",
      version: DEMO_PROVIDERS[provider].manifest.version,
      generation: `gen-${provider}-20261203`,
      active_leases: 0,
      auth: "authenticated",
    })),
    plugins: providerIds.map((provider) => installedPlugin(
      provider, DEMO_PROVIDERS[provider].manifest.version,
      (DEMO_PROVIDER_IDS.indexOf(provider) + 10).toString(16),
    )),
    capacity: { max_sessions: capacity, draining: false },
    active_sessions: 0,
    resources,
    capabilities: { hibernation: true, native_fork: true, fork_workspace_mode: true },
    plugin_lifecycle: "managed",
  };
}

export function createDemoMachines(): MachineSummary[] {
  const GiB = 1024 ** 3;
  return [
    demoMachine("hawk", DEMO_PROVIDER_IDS,
      [DEMO_WORKSPACES.cowboy, DEMO_WORKSPACES.columbus, DEMO_WORKSPACES.marketplace, DEMO_WORKSPACES.cardea],
      {
        observed_at_ms: NOW, cpu_count: 32, load_1m_milli: 3120,
        memory_total_bytes: 128 * GiB, memory_available_bytes: 89 * GiB,
        swap_total_bytes: 16 * GiB, swap_free_bytes: Math.round(15.7 * GiB),
        disk_total_bytes: 1_600_000_000_000, disk_available_bytes: 420_000_000_000,
        uptime_seconds: 412_800,
      }, 24),
    demoMachine("falcon", ["codex", "claude-code", "antigravity", "deepseek-harness"],
      [DEMO_WORKSPACES.ios, DEMO_WORKSPACES.cardeaMac, DEMO_WORKSPACES.garden],
      {
        observed_at_ms: NOW, cpu_count: 14, load_1m_milli: 1450,
        memory_total_bytes: 64 * GiB, memory_available_bytes: Math.round(44.8 * GiB),
        swap_total_bytes: 8 * GiB, swap_free_bytes: Math.round(7.8 * GiB),
        disk_total_bytes: 2_000_000_000_000, disk_available_bytes: 1_120_000_000_000,
        uptime_seconds: 189_200,
      }, 12),
    demoMachine("ovh", ["grok", "deepseek-harness", "codex"],
      [DEMO_WORKSPACES.stormbird],
      {
        observed_at_ms: NOW, cpu_count: 8, load_1m_milli: 620,
        memory_total_bytes: 32 * GiB, memory_available_bytes: Math.round(23.5 * GiB),
        swap_total_bytes: 4 * GiB, swap_free_bytes: 4 * GiB,
        disk_total_bytes: 400_000_000_000, disk_available_bytes: 282_000_000_000,
        uptime_seconds: 1_382_400,
      }, 8),
  ];
}

/** Count leased live workers, not trashed or stopped conversations. */
export function machinesWithSessions(machines: MachineSummary[], sessions: readonly SessionMeta[]): MachineSummary[] {
  return machines.map((machine) => {
    const live = sessions.filter((s) => s.machine_id === machine.id &&
      s.trashed_at_ms === undefined && ["starting", "running", "busy"].includes(s.status));
    return {
      ...machine,
      active_sessions: live.length,
      plugins: (machine.plugins as MachinePluginInventory[]).map((plugin) => ({ ...plugin, active_session_leases: live.filter((s) => s.provider === plugin.plugin_id).length })),
      components: machine.components.map((component) => ({
        ...component,
        active_leases: live.filter((s) => s.provider === component.id.slot).length,
      })),
    };
  });
}

export function defaultConfigOptionsFor(provider: string): ConfigOption[] {
  if (isDemoProvider(provider)) {
    return [...demoConfigOptions(provider), {
      id: "mode",
      name: "Mode",
      category: "mode",
      type: "select",
      currentValue: "code",
      options: [ { value: "code", name: "Code" }, { value: "plan", name: "Plan" }, { value: "ask", name: "Ask" } ],
    }];
  }
  const models: Record<string, { current: string; options: { value: string; name: string }[] }> = {
    "claude-code": {
      current: "claude-opus-4-6",
      options: [
        { value: "claude-opus-4-6", name: "Claude Opus 4.6" },
        { value: "claude-sonnet-4-6", name: "Claude Sonnet 4.6" },
        { value: "claude-haiku-4-5", name: "Claude Haiku 4.5" },
      ],
    },
    codex: {
      current: "gpt-5.3-codex",
      options: [
        { value: "gpt-5.3-codex", name: "GPT-5.3 Codex" },
        { value: "gpt-5.2-codex-mini", name: "GPT-5.2 Codex Mini" },
      ],
    },
    antigravity: {
      current: "gemini-3-pro",
      options: [
        { value: "gemini-3-pro", name: "Gemini 3 Pro" },
        { value: "gemini-3-flash", name: "Gemini 3 Flash" },
      ],
    },
    gemini: {
      current: "gemini-3-pro",
      options: [
        { value: "gemini-3-pro", name: "Gemini 3 Pro" },
        { value: "gemini-3-flash", name: "Gemini 3 Flash" },
      ],
    },
  };
  const m = models[provider] ?? models["claude-code"]!;
  return [
    {
      id: "model",
      name: "Model",
      category: "model",
      type: "select",
      currentValue: m.current,
      options: m.options,
    },
    {
      id: "mode",
      name: "Mode",
      category: "mode",
      type: "select",
      currentValue: "code",
      options: [
        { value: "code", name: "Code" },
        { value: "plan", name: "Plan" },
        { value: "ask", name: "Ask" },
      ],
    },
    {
      id: "reasoning_effort",
      name: "Effort",
      category: "thought_level",
      type: "select",
      currentValue: "high",
      options: [
        { value: "low", name: "Low" },
        { value: "medium", name: "Medium" },
        { value: "high", name: "High" },
      ],
    },
  ];
}

export function createDemoCodeFiles(): Map<string, MockCodeFile> {
  const files: MockCodeFile[] = [
    {
      path: "web/src/App.tsx",
      status: "modified",
      additions: 14,
      deletions: 6,
      content: `import { ConnectionBanner, NativeReleaseUpdatePrompt } from "@cowboy/app-shell";
import { Box, Stack } from "@mui/material";
import type React from "react";
import {
  canApplyUpdateNow,
  useAppDesktopTabsAndVisits,
  useAppDialogAndSplitterState,
  useAppDraftAndLayout,
  useAppSessionEffects,
} from "./app/useAppWorkspaceState";

export function App({
  themeMode,
  onSetThemeMode,
  surface,
}: {
  themeMode: "light" | "dark" | "system";
  onSetThemeMode: (m: "light" | "dark" | "system") => void;
  surface: "desktop" | "touch";
}): React.JSX.Element {
  const layout = useAppDraftAndLayout({ surface });
  const ui = useAppDialogAndSplitterState({ surface, mobile: layout.mobile });
  return (
    <Box sx={{ display: "flex", height: "100%", width: "100%", minHeight: 0 }}>
      <ConnectionBanner />
      <NativeReleaseUpdatePrompt canApplyNow={canApplyUpdateNow} />
      <Stack sx={{ flex: 1, minWidth: 0, minHeight: 0 }} />
    </Box>
  );
}
`,
      diff: `diff --git a/web/src/App.tsx b/web/src/App.tsx
index 8e12a90..c44b19e 100644
--- a/web/src/App.tsx
+++ b/web/src/App.tsx
@@ -18,12 +18,13 @@ import {
   useAppDialogAndSplitterState,
   useAppDraftAndLayout,
   useAppSessionEffects,
+  canApplyUpdateNow,
 } from "./app/useAppWorkspaceState";
-import { canApplyUpdateNow } from "./store";
 
 export function App({ themeMode, onSetThemeMode, surface }) {
   const layout = useAppDraftAndLayout({ surface });
+  // Zero direct store imports in App.tsx — all store selectors live in Layer 2 hooks.
   return (
     <Box sx={{ display: "flex", height: "100%", minHeight: 0 }}>
       <ConnectionBanner />
`,
    },
    {
      path: "tools/check-ui-boundaries.ts",
      status: "modified",
      additions: 22,
      deletions: 8,
      content: `/**
 * Mechanical 4-layer UI boundary enforcement for cowboy/web.
 *
 * Hard 0-tolerance invariants:
 *   1. no-ui-fetch
 *   2. no-tsx-api
 *   3. pure-components-barrel
 *   4. pure-api-layer
 *   5. pure-services-layer
 */
export function enforceBoundaries(report: BoundaryReport): string[] {
  const errors: string[] = [];
  if (report.uiFetchCalls.length > 0) errors.push("[no-ui-fetch]");
  if (report.tsxApiImports.length > 0) errors.push("[no-tsx-api]");
  if (report.impureComponentExports.length > 0) errors.push("[pure-components-barrel]");
  if (report.impureApiModules.length > 0) errors.push("[pure-api-layer]");
  if (report.impureServiceModules.length > 0) errors.push("[pure-services-layer]");
  return errors;
}
`,
      diff: `diff --git a/tools/check-ui-boundaries.ts b/tools/check-ui-boundaries.ts
index 4a912cd..f82d910 100644
--- a/tools/check-ui-boundaries.ts
+++ b/tools/check-ui-boundaries.ts
@@ -112,8 +112,11 @@ export function evaluateUiBoundaries(report, baseline) {
   for (const file of report.uiFetchCalls) {
     errors.push(\`[no-ui-fetch] \${file}\`);
   }
+  for (const file of report.tsxApiImports) {
+    errors.push(\`[no-tsx-api] \${file} imports web/src/api/* directly\`);
+  }
   return errors;
 }
`,
    },
    {
      path: "storybook/src/runtime/mockMatrixServer.ts",
      status: "added",
      additions: 148,
      deletions: 0,
      content: `/**
 * In-browser Mock Matrix Server powering real <DesktopApp /> and <MobileApp />
 * inside Storybook 11 with zero external daemon dependency.
 */
export interface MockServerStatus {
  connected: boolean;
  activeTurns: number;
  scenario: "workspace" | "approval" | "empty";
}
`,
      diff: `diff --git a/storybook/src/runtime/mockMatrixServer.ts b/storybook/src/runtime/mockMatrixServer.ts
new file mode 100644
index 0000000..903f12a
--- /dev/null
+++ b/storybook/src/runtime/mockMatrixServer.ts
@@ -0,0 +1,18 @@
+/**
+ * In-browser Mock Matrix Server powering real <DesktopApp /> and <MobileApp />
+ * inside Storybook 11 with zero external daemon dependency.
+ */
+export interface MockServerStatus {
+  connected: boolean;
+  activeTurns: number;
+  scenario: "workspace" | "approval" | "empty";
+}
`,
    },
  ];
  return new Map(files.map((f) => [f.path, f]));
}

export function createDemoUsageSnapshot(): UsageSnapshot {
  const reset = (minutes: number) => Math.floor((NOW + minutes * 60_000) / 1000);
  const bucket = (used5h: number, usedWeek: number, minutes5h: number, minutesWeek: number) => ({
    primary: { usedPercent: used5h, windowDurationMins: 300, resetsAt: reset(minutes5h) },
    secondary: { usedPercent: usedWeek, windowDurationMins: 10_080, resetsAt: reset(minutesWeek) },
  });
  const observations: Record<DemoProviderId, NonNullable<UsageSnapshot["providers"][number]["rate_limits"]>> = {
    antigravity: { rateLimitsByLimitId: {
      gemini: { limitName: "Gemini", ...bucket(26, 77, 53, 7380) },
      claude: { limitName: "Claude/GPT", ...bucket(8, 13, 193, 7380) },
    } },
    "claude-code": { rateLimits: bucket(34, 48, 120, 6240) },
    codex: { rateLimits: bucket(21, 11, 180, 8620) },
    // Metered API account has a balance rather than invented 5h/weekly quotas.
    "deepseek-harness": {},
    grok: { rateLimits: bucket(61, 27, 38, 5480) },
  };
  return {
    refreshed_at_ms: NOW - 42_000,
    next_refresh_at_ms: NOW + 258_000,
    refresh_interval_ms: 300_000,
    providers: DEMO_PROVIDER_IDS.map((provider) => {
      const info = DEMO_PROVIDERS[provider];
      return {
        provider: info.usageProvider,
        status: "available",
        source: "storybook-collector",
        observed_at_ms: NOW - 42_000,
        account: {
          account_id: info.account,
          label: info.accountLabel,
          ...(provider === "deepseek-harness" ? { balanceInfos: [{ currency: "USD", total_balance: "18.42" }] } : {}),
        },
        rate_limits: observations[provider],
      };
    }),
  };
}

function buildWorkspaceTimeline(sessionId: string): Envelope[] {
  return [
    {
      session_id: sessionId,
      seq: 1,
      kind: "update",
      update: {
        sessionUpdate: "available_commands_update",
        availableCommands: [
          { name: "plan", description: "Draft a step-by-step implementation plan" },
          { name: "review", description: "Inspect current worktree git diff" },
          { name: "compact", description: "Summarize conversation context" },
          { name: "verify", description: "Run typecheck, tests, and boundary checks" },
        ],
      },
    },
    {
      session_id: sessionId,
      seq: 2,
      kind: "update",
      update: {
        sessionUpdate: "user_message_chunk",
        content: {
          type: "text",
          text: "Mount the real `<DesktopApp />` and `<MobileApp />` inside Storybook 11 so we can interact with sessions, CM6 composer, streaming turns, code review, and settings freely.",
        },
      },
    },
    {
      session_id: sessionId,
      seq: 3,
      kind: "update",
      update: {
        sessionUpdate: "plan",
        entries: [
          { content: "Decouple remaining >350L .tsx store imports", priority: "high", status: "completed" },
          { content: "Implement stateful in-browser MockWebSocket + /api/* server", priority: "high", status: "completed" },
          { content: "Mount live <DesktopApp /> & <MobileApp /> in Storybook 11", priority: "high", status: "in_progress" },
          { content: "Verify 100% pass across Dark/Light & Desktop/iPhone/iPad", priority: "medium", status: "pending" },
        ],
      },
    },
    {
      session_id: sessionId,
      seq: 4,
      kind: "update",
      update: {
        sessionUpdate: "agent_thought_chunk",
        content: {
          type: "text",
          text: "Matrix's frontend talks to the backend exclusively through `/api/*` and one `/ws` socket (`cowboy-sync-v1`). By bridging both in Storybook's browser runtime, we can render the exact production `<DesktopApp />` and `<MobileApp />` with zero copy-paste drift.",
        },
      },
    },
    {
      session_id: sessionId,
      seq: 5,
      kind: "update",
      update: {
        sessionUpdate: "tool_call",
        toolCallId: "tc-boundary-check",
        title: "bun tools/check-ui-boundaries.ts",
        kind: "execute",
        status: "completed",
        rawInput: { command: "bun tools/check-ui-boundaries.ts" },
        rawOutput: {
          stdout: "ui boundaries ok (0 ui fetch, 0 impure barrel exports, tsxStore=66, tsxApi=0)",
          exitCode: 0,
        },
      },
    },
    {
      session_id: sessionId,
      seq: 6,
      kind: "update",
      update: {
        sessionUpdate: "agent_message_chunk",
        content: {
          type: "text",
          text: [
            "The live **Matrix Full App Sandbox** is running directly on real production code.",
            "",
            "Try any of these right here:",
            "- **Type & send a message** in the real CodeMirror 6 composer below to watch a live streaming turn (thinking → tool call → markdown reply).",
            "- Include **`approve`** or **`deploy`** in your prompt to trigger an interactive **Permission Approval** card.",
            "- Open **Code Review**, **Sessions / Trash**, **`⌘K` Command Palette**, **Settings**, or click **`+` New Session** to create a brand-new session.",
            "",
            "```ts",
            "ui boundaries ok (0 ui fetch, 0 impure barrel exports, tsxStore=66, tsxApi=0)",
            "```",
          ].join("\n"),
        },
      },
    },
    {
      session_id: sessionId,
      seq: 7,
      kind: "turn_end",
      stop_reason: "end_turn",
      usage: {
        total_tokens: 18_420,
        input_tokens: 15_900,
        output_tokens: 2_520,
        cached_input_tokens: 13_480,
        uncached_input_tokens: 2_420,
        cache_write_tokens: 890,
        reasoning_tokens: 640,
      },
    },
  ];
}

function buildReviewTimeline(sessionId: string): Envelope[] {
  return [
    {
      session_id: sessionId,
      seq: 1,
      kind: "update",
      update: {
        sessionUpdate: "user_message_chunk",
        content: {
          type: "text",
          text: "Review the diff in `web/src/App.tsx` and `tools/check-ui-boundaries.ts` and verify no store imports leaked back into `.tsx`.",
        },
      },
    },
    {
      session_id: sessionId,
      seq: 2,
      kind: "update",
      update: {
        sessionUpdate: "tool_call",
        toolCallId: "tc-git-diff",
        title: "git diff --stat origin/main...HEAD",
        kind: "read",
        status: "completed",
        rawInput: { path: "web/src/App.tsx" },
        rawOutput: {
          stdout: "3 files changed, 184 insertions(+), 14 deletions(-)",
        },
      },
    },
    {
      session_id: sessionId,
      seq: 3,
      kind: "update",
      update: {
        sessionUpdate: "agent_message_chunk",
        content: {
          type: "text",
          text: "All 3 modified files are clean and ready in **Code Review**. Switch to the Review pane (or swipe right on Mobile) to inspect diffs line-by-line and run workspace checks.",
        },
      },
    },
    {
      session_id: sessionId,
      seq: 4,
      kind: "turn_end",
      stop_reason: "end_turn",
      usage: {
        total_tokens: 9_140,
        input_tokens: 7_900,
        output_tokens: 1_240,
        cached_input_tokens: 6_800,
        uncached_input_tokens: 1_100,
        cache_write_tokens: 320,
        reasoning_tokens: 280,
      },
    },
  ];
}

function buildApprovalTimeline(sessionId: string, withPermission: boolean): Envelope[] {
  const base: Envelope[] = [
    {
      session_id: sessionId,
      seq: 1,
      kind: "update",
      update: {
        sessionUpdate: "user_message_chunk",
        content: {
          type: "text",
          text: "Promote the verified Matrix Storybook & iOS build artifacts to the staging preview host.",
        },
      },
    },
    {
      session_id: sessionId,
      seq: 2,
      kind: "update",
      update: {
        sessionUpdate: "agent_thought_chunk",
        content: {
          type: "text",
          text: "Before running the remote deployment command, I need explicit human approval from the operator.",
        },
      },
    },
    {
      session_id: sessionId,
      seq: 3,
      kind: "update",
      update: {
        sessionUpdate: "tool_call",
        toolCallId: "tc-deploy-staging",
        title: "hawk route add cowboy-storybook.columbus.stormbird.xyz 5176",
        kind: "execute",
        status: withPermission ? "pending" : "completed",
        rawInput: {
          command: "hawk route add cowboy-storybook.columbus.stormbird.xyz 5176 --ttl 8h",
        },
      },
    },
  ];
  if (withPermission) {
    base.push({
      session_id: sessionId,
      seq: 4,
      kind: "permission_request",
      request_id: "perm-story-deploy-1",
      tool_call: {
        toolCallId: "tc-deploy-staging",
        title: "Expose Storybook preview route on Hawk",
        kind: "execute",
        rawInput: {
          command: "hawk route add cowboy-storybook.columbus.stormbird.xyz 5176 --ttl 8h",
        },
      },
      options: [
        { optionId: "allow_once", name: "Allow once", kind: "allow_once" },
        { optionId: "allow_always", name: "Always allow", kind: "allow_always" },
        { optionId: "reject_once", name: "Deny", kind: "reject_once" },
      ],
    });
  } else {
    base.push(
      {
        session_id: sessionId,
        seq: 4,
        kind: "update",
        update: {
          sessionUpdate: "agent_message_chunk",
          content: {
            type: "text",
            text: "Preview route verified on `falcon` and `hawk`. Tap **Code Review** or ask a follow-up question below.",
          },
        },
      },
      {
        session_id: sessionId,
        seq: 5,
        kind: "turn_end",
        stop_reason: "end_turn",
      },
    );
  }
  return base;
}

export function createLiveScenario(scenario: LiveScenarioId): LiveScenarioState {
  const machines = createDemoMachines();
  const codeFiles = createDemoCodeFiles();
  const usage = createDemoUsageSnapshot();

  if (scenario === "empty") {
    return {
      scenario,
      machines,
      sessions: [],
      folders: { folders: [], placement: {} },
      titles: {},
      order: [],
      workspaceOrder: [],
      timelines: new Map(),
      configOptions: new Map(),
      queues: new Map(),
      callApprovals: new Map(),
      usage,
      codeFiles,
      activeSessionId: "",
    };
  }

  const pendingApproval = scenario === "approval";
  const approvalSessionId = pendingApproval ? "sess-live-approval-pending" : "sess-live-approval";
  const sessions: SessionMeta[] = [
    {
      id: "sess-live-ui",
      provider: "claude-code",
      provider_version: DEMO_PROVIDERS["claude-code"].manifest.version,
      provider_account_id: DEMO_PROVIDERS["claude-code"].account,
      machine_id: "hawk",
      workspace_id: "ws-cowboy",
      workspace_name: "cowboy",
      cwd: "/srv/storage/fast0/agent/worktrees/cowboy/storybook-11",
      title: "Storybook 11 Live App Sandbox",
      status: "running",
      origin: "web",
      supports_current_turn: true,
      context_used: 42_600,
      context_size: 200_000,
    },
    {
      id: "sess-live-review",
      provider: "codex",
      provider_version: DEMO_PROVIDERS["codex"].manifest.version,
      provider_account_id: DEMO_PROVIDERS["codex"].account,
      machine_id: "hawk",
      workspace_id: "ws-columbus",
      workspace_name: "columbus",
      cwd: DEMO_WORKSPACES.columbus.canonical_path,
      title: "4-Layer UI Boundary Review",
      status: "running",
      origin: "web",
      supports_current_turn: true,
      context_used: 19_200,
      context_size: 128_000,
    },
    {
      id: approvalSessionId,
      provider: "antigravity",
      provider_version: DEMO_PROVIDERS["antigravity"].manifest.version,
      provider_account_id: DEMO_PROVIDERS["antigravity"].account,
      machine_id: "falcon",
      workspace_id: "ws-ios",
      workspace_name: "cowboy-ios",
      cwd: DEMO_WORKSPACES.ios.canonical_path,
      title: "iOS Shell & Preview Route",
      status: pendingApproval ? "busy" : "running",
      origin: "web",
      supports_current_turn: true,
      ...(pendingApproval ? { attention: { approvals: 1, questions: 0 } } : {}),
      context_used: 28_400,
      context_size: 200_000,
    },
    {
      id: "sess-live-trashed",
      provider: "grok",
      provider_version: DEMO_PROVIDERS.grok.manifest.version,
      provider_account_id: DEMO_PROVIDERS.grok.account,
      machine_id: "hawk",
      workspace_id: "ws-cowboy",
      workspace_name: "cowboy",
      cwd: "/srv/storage/fast0/agent/worktrees/cowboy/storybook-11",
      title: "Old Prototype Spike (In Trash)",
      status: "running",
      origin: "web",
      trashed_at_ms: NOW - 3600_000,
    },
  ];

  const folders: SessionFoldersValue = {
    folders: [
      {
        id: "fld-cowboy",
        name: "Matrix UI",
        parent: null,
        position: 0,
        project: "cowboy",
      },
      {
        id: "fld-fleet",
        name: "Fleet & iOS",
        parent: null,
        position: 1,
        project: null,
      },
    ],
    placement: {
      "sess-live-ui": "fld-cowboy",
      "sess-live-review": "fld-cowboy",
      [approvalSessionId]: "fld-fleet",
      "sess-live-trashed": "fld-cowboy",
    },
  };

  const timelines = new Map<string, Envelope[]>([
    ["sess-live-ui", buildWorkspaceTimeline("sess-live-ui")],
    ["sess-live-review", buildReviewTimeline("sess-live-review")],
    [approvalSessionId, buildApprovalTimeline(approvalSessionId, pendingApproval)],
    ["sess-live-trashed", buildReviewTimeline("sess-live-trashed")],
  ]);

  const configOptions = new Map<string, ConfigOption[]>([
    ["sess-live-ui", defaultConfigOptionsFor("claude-code")],
    ["sess-live-review", defaultConfigOptionsFor("codex")],
    [approvalSessionId, defaultConfigOptionsFor("antigravity")],
    ["sess-live-trashed", defaultConfigOptionsFor("grok")],
  ]);

  const queues = new Map<string, MockQueueWire>([
    [
      "sess-live-ui",
      {
        queue: [],
        drafts: [
          {
            id: "draft-story-1",
            text: "After checking Dark mode, toggle Light mode in the Apple Device toolbar and inspect the Code Review split view.",
            content: [
              {
                type: "text",
                text: "After checking Dark mode, toggle Light mode in the Apple Device toolbar and inspect the Code Review split view.",
              },
            ],
          },
        ],
        editing: null,
      },
    ],
  ]);

  const activeSessionId = pendingApproval ? approvalSessionId : "sess-live-ui";

  const orderedSessions = pendingApproval ? [sessions[2]!, sessions[0]!, sessions[1]!, sessions[3]!] : sessions;
  const extraSessions = scenario === "palette" ? [
    "Provider catalog", "Workspace hierarchy", "Prompt caching", "Release notes",
    "Review navigation", "Frontend performance", "Session recovery", "Model evidence",
    "Theme contrast", "Vasco specs", "Document library", "Keyboard acceptance",
  ].map((title, index): SessionMeta => ({
    ...sessions[index % 3]!,
    id: `sess-live-palette-${index + 1}`,
    title,
    status: "exited",
    created_at_ms: NOW - (index + 1) * 3_600_000,
  })) : [];
  for (const extra of extraSessions) {
    configOptions.set(extra.id, defaultConfigOptionsFor(extra.provider));
    timelines.set(extra.id, []);
  }
  orderedSessions.push(...extraSessions);
  const order = pendingApproval ? [approvalSessionId, "sess-live-ui", "sess-live-review"] : ["sess-live-ui", "sess-live-review", approvalSessionId];
  return {
    scenario,
    machines: machinesWithSessions(machines, orderedSessions),
    sessions: orderedSessions,
    folders,
    titles: {},
    order: [...order, ...extraSessions.map(({ id }) => id)],
    workspaceOrder: ["fld-cowboy", "fld-fleet"],
    timelines,
    configOptions,
    queues,
    callApprovals: new Map(),
    usage,
    codeFiles,
    activeSessionId,
  };
}

export function buildCodeChanges(files: Map<string, MockCodeFile>): CodeChanges {
  return {
    apiVersion: 1,
    head: "88284c29",
    revision: "rev-story-live-1",
    changes: [...files.values()].map((f) => ({
      path: f.path,
      status: f.status,
      staged: false,
      unstaged: true,
      fingerprint: `fp-${f.path}-${f.additions}`,
      additions: f.additions,
      deletions: f.deletions,
    })),
    truncated: false,
    comparison: "HEAD",
    defaultComparison: "HEAD",
    comparisons: [
      { reference: "HEAD", label: "Working tree vs HEAD" },
      { reference: "origin/main", label: "origin/main" },
    ],
    committedComparisons: true,
    fetchedAtMs: NOW - 180_000,
    fetchAvailable: true,
  };
}

export function buildCodeManifest(files: Map<string, MockCodeFile>): CodeManifest {
  return {
    apiVersion: 1,
    provider: "git",
    revision: "rev-story-live-1",
    head: "88284c29",
    project: "cowboy",
    branch: "feat/cowboy-ui-refactor-deep",
    worktree: "/srv/storage/fast0/agent/worktrees/cowboy/storybook-11",
    changeCount: files.size,
    language: {
      provider: "typescript-language-server",
      state: "ready",
      diagnostics: true,
      inlayHints: true,
      semanticTokens: true,
      hover: true,
      navigation: true,
      outline: true,
    },
    bufferMode: "legacy",
  };
}

export function buildCodeTree(files: Map<string, MockCodeFile>, dirPath: string): CodeTreePage {
  const prefix = dirPath ? `${dirPath.replace(/\/+$/, "")}/` : "";
  const seenDirs = new Set<string>();
  const entries: CodeTreePage["entries"] = [];
  for (const f of files.values()) {
    if (prefix && !f.path.startsWith(prefix)) continue;
    const rest = prefix ? f.path.slice(prefix.length) : f.path;
    const slash = rest.indexOf("/");
    if (slash >= 0) {
      const name = rest.slice(0, slash);
      const path = `${prefix}${name}`;
      if (!seenDirs.has(path)) {
        seenDirs.add(path);
        entries.push({ name, path, kind: "directory", ignored: false });
      }
    } else {
      entries.push({ name: rest, path: f.path, kind: "file", ignored: false });
    }
  }
  entries.sort((a, b) =>
    a.kind === b.kind ? a.name.localeCompare(b.name) : a.kind === "directory" ? -1 : 1,
  );
  return {
    apiVersion: 1,
    path: dirPath,
    revision: "rev-story-live-1",
    entries,
    truncated: false,
  };
}

export function buildCodeRepository(files: Map<string, MockCodeFile>): GitRepositorySnapshot {
  return {
    apiVersion: 1,
    commits: [
      {
        oid: "88284c29f98763ca9c804d1375578d9f7247ddb0",
        parents: ["ad64d6925"],
        author: "draven",
        authoredAt: new Date(NOW - 300_000).toISOString(),
        subject: "docs: record zero tsxApiImports gate and tightened web structure baseline",
        decorations: ["HEAD -> main", "origin/main"],
      },
      {
        oid: "85bb7fdf91234567890abcdef1234567890abcde",
        parents: ["557f81521"],
        author: "draven",
        authoredAt: new Date(NOW - 2_400_000).toISOString(),
        subject: "web: decouple remaining 20 heavy ComposerSheet, Transcript, Shell .tsx files",
        decorations: [],
      },
      {
        oid: "3239bc77c1234567890abcdef1234567890abcde",
        parents: ["3fac66bbd"],
        author: "draven",
        authoredAt: new Date(NOW - 5_400_000).toISOString(),
        subject: "web: clear final 9 tsxApiImports to 0 and enforce no-tsx-api at zero tolerance",
        decorations: [],
      },
    ],
    historyTruncated: false,
    worktrees: [
      {
        path: "/srv/storage/fast0/agent/worktrees/cowboy/storybook-11",
        head: "88284c29",
        branch: "feat/cowboy-ui-refactor-deep",
        bare: false,
        detached: false,
        current: true,
      },
    ],
    target: {
      branch: "feat/cowboy-ui-refactor-deep",
      head: "88284c29",
      changeCount: files.size,
      upstream: { reference: "origin/main", label: "origin/main", ahead: 1, behind: 0 },
    },
  };
}

export function buildCodeDocument(file: MockCodeFile | undefined, path: string): CodeDocument {
  return {
    apiVersion: 1,
    path,
    revision: "rev-story-live-1",
    changeFingerprint: file ? `fp-${file.path}-${file.additions}` : "fp-empty",
    text: file?.content ?? `// File not found in Storybook fixture: ${path}\n`,
    truncated: false,
  };
}
