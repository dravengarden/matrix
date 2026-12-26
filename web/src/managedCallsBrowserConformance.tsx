/** Actual Calls dock and child notice, synthetic HTTP in an isolated browser. */
import { DocumentNotifications } from "./documents/DocumentNotifications";
import { createRoot, type Root } from "react-dom/client";
import { flushSync } from "react-dom";
import { Box, CssBaseline } from "@mui/material";
import { BrowserProductTheme } from "./browserProductTheme";
import { SurfaceProvider } from "./surface/SurfaceProfile";
import { ManagedChildNotice } from "./managedCalls/ManagedChildNotice";
import { CallConversation, CallDetailView, CallHeader } from "./managedCalls/CallDetailViews";
import { CallCleanup } from "./CallCleanup";
import { DesktopCallCleanup } from "./desktop/attention/DesktopCallCleanup";
import { callConversationId } from "./managedCalls";
import { CallTranscript } from "./CallTranscript";
import { getActiveSessionId, setActiveSessionId } from "./controlPlane";
import { managementEntryFixture } from "./providerManagement.fixture";
import { resetProviderCatalog } from "./providerCatalogRegistry";
import { type ManagedCallSummary, useManagedCalls } from "./managedCalls";
import { peekSession, retrySessionHydration } from "./store";
import { AgentToolsSettings, SessionToolsSection } from "./AgentToolsPanel";
import { superagentBrowserFixture } from "./superagentBrowserConformance";
import { DEFAULT_CONTEXT_ROLLOVER_VALUES } from "./contextRolloverPreferences";
import { CallApprovalOverlay } from "./CallApprovalOverlay";
import { bindProductSyncPrincipal } from "./productSyncIdentity";
import {
  type CallApproval,
  receiveCallApproval,
  useCallApproval,
} from "./callApproval";
import {
  type AgentTools,
  DEFAULT_REVIEW_PREFERENCES,
  overrideFor,
  type SessionToolsOverride,
} from "./agentTools";

const toolsDefaults: AgentTools = {
  schema: 1,
  memory: { tools: true, recall: true },
  calls: {
    enabled: false,
    targets: [{ agent: "codex" }],
    default: "auto",
    max_concurrent: 4,
    max_per_turn: 16,
    images: true,
    self_images: false,
  },
};
/** Settings of a Codex kind that names only Claude. */
const codexDefaults: AgentTools = {
  ...toolsDefaults,
  calls: { ...toolsDefaults.calls, targets: [{ agent: "claude-code" }] },
};
const toolsCatalog = {
  call_targets: [
    {
      agent: "codex",
      presets: [{
        id: "astra-max",
        name: "Astra · Max",
        detail: "",
        is_default: false,
        values: { model: "gpt-6-astra", reasoning_effort: "max" },
      }],
      options: [
        {
          id: "model",
          name: "Model",
          choices: [
            { value: "gpt-6-astra", name: "GPT-6-Astra" },
            { value: "gpt-6.1-sol", name: "GPT-6.1-Sol" },
          ],
        },
        {
          id: "reasoning_effort",
          name: "Reasoning",
          choices: [
            { value: "high", name: "High" },
            { value: "max", name: "Max" },
          ],
        },
      ],
    },
    {
      agent: "claude-code",
      presets: [{
        id: "opus-high",
        name: "Opus · High",
        detail: "",
        is_default: false,
      }],
    },
  ],
};

function overlay(
  defaults: AgentTools,
  override: SessionToolsOverride,
): AgentTools {
  return {
    ...defaults,
    memory: { ...defaults.memory, ...override.memory },
    calls: { ...defaults.calls, ...override.calls, review: {
      ...(defaults.calls.review ?? DEFAULT_REVIEW_PREFERENCES), ...override.calls?.review,
    } },
  };
}

/** A child conversation the store hydrates through its bootstrap route. */
function childBootstrap(url: string): Response | null {
  const match = /^\/api\/sessions\/([^/]+)\/bootstrap$/.exec(url);
  if (!match) return null;
  const session = decodeURIComponent(match[1]!);
  const update = (seq: number, sessionUpdate: string, text: string) => ({
    session_id: session,
    seq,
    kind: "update",
    update: { sessionUpdate, content: { type: "text", text } },
  });
  return Response.json({
    messages: [{
      type: "snapshot",
      session_id: session,
      reached_start: true,
      events: [
        update(1, "user_message_chunk", "Review the billing retry change."),
        {
          session_id: session,
          seq: 2,
          kind: "update",
          update: {
            sessionUpdate: "tool_call",
            toolCallId: "child-tool-1",
            title: "rg -n retry internal/billing",
            kind: "execute",
            status: "completed",
            rawInput: { command: "rg -n retry internal/billing" },
          },
        },
        update(
          3,
          "agent_message_chunk",
          "The retry path in `charge.go` resubmits after the provider accepted " +
            "the request, so a charge can be **duplicated**.\n\n" +
            "The outbound client also has no deadline.\n\n" +
            // One unbreakable line: it must scroll inside its block, never
            // widen the modal's conversation column.
            "```text\n" + "node-heredoc-".repeat(120) + "\n```\n\n" +
            Array.from(
              { length: 40 },
              (_, line) => `Checked step ${line + 1} of the retry path.`,
            ).join("\n\n") + "\n\nReview complete.",
        ),
      ],
    }],
  });
}

function check(value: unknown, label: string): asserts value {
  if (!value) throw new Error(label);
}

const wait = (ms: number) => new Promise((resolve) => setTimeout(resolve, ms));

async function until<T>(
  read: () => T | null | undefined,
  label: string,
): Promise<T> {
  for (let attempt = 0; attempt < 100; attempt += 1) {
    const value = read();
    if (value) return value;
    await wait(30);
  }
  throw new Error(label);
}

function summary(
  call: string,
  state: ManagedCallSummary["state"],
  aspect: string,
  extra: Partial<ManagedCallSummary> = {},
): ManagedCallSummary {
  return {
    call_id: call,
    request_id: `review-${call}`,
    provider: "codex",
    provider_account_id: call === "call-security" ? null : "default",
    purpose: "review",
    labels: { group: "PR 7961 review", round: "1", aspect },
    placement: {
      parent_session_id: "parent",
      machine_id: "hawk",
      workspace_id: "storefront-service",
    },
    child_session_id: `child-${call}`,
    state,
    created_at_ms: Date.now() - 95_000,
    updated_at_ms: Date.now() - 1_000,
    input_revision: `sha256:${"ab".repeat(32)}`,
    has_result: state === "completed",
    runtime_machine_id: "ovh",
    provider_version: "3.4.0",
    cancel_requested: false,
    error: state === "failed" ? { code: "structured_output_invalid" } : null,
    ...extra,
  };
}

/** The real detail/reader headers must keep their lifecycle slot and row
 * geometry while the state changes, including when verdict data arrives. */
function checkDesktopCallChrome(
  render: (node: React.ReactNode) => void,
  call: ManagedCallSummary,
) {
  const states = [
    ["running", "Running", "running"],
    ["running", "Stopping", "running", { cancel_requested: true }],
    ["queued", "Queued", "waiting"],
    ["starting", "Starting", "running"],
    ["waiting_input", "Needs input", "interrupted"],
    ["stopping", "Stopping", "running"],
    ["completed", "Done", "done"],
    ["completed", "Reused", "done", { reused_from: "previous-call" }],
    ["failed", "Failed", "failed"],
    ["cancelled", "Cancelled", "interrupted"],
  ] as const;
  let expectedGeometry: string | undefined;
  for (const [state, label, glyph, extra] of states) {
    const next: ManagedCallSummary = {
      ...call,
      state,
      ...extra,
      ...(state === "completed" ? { verdict: "needs-attention", finding_count: 2 } : {}),
    };
    render(
      <>
        <Box sx={{ height: 130, display: "flex" }}>
          <CallConversation call={next} desktop />
        </Box>
        <CallDetailView parent="parent" call={next} desktop
          prefetched={{ detail: null, error: null }} />
      </>,
    );
    const geometry = ["[data-call-conversation-header]", "[data-call-detail-header]"].map((selector) => {
      const header = document.querySelector<HTMLElement>(selector)!;
      const status = header.querySelector<HTMLElement>("[data-ui-status-glyph]")!;
      check(status?.dataset.uiStatusGlyph === glyph && status.getAttribute("aria-label") === label,
        `desktop call header must name ${label} using ${glyph}`);
      check(!header.textContent?.includes(label), "lifecycle must not be rendered as a word pill");
      check(!!status.querySelector("[data-mobile-css-animation]") === (glyph === "running"),
        "only live moving states animate");
      const rect = status.getBoundingClientRect();
      const bounds = header.getBoundingClientRect();
      return [bounds.height, rect.width, rect.height, rect.x - bounds.x, rect.y - bounds.y];
    });
    const elapsed = document.querySelector<HTMLElement>("[data-call-conversation-header] [data-ui-micro-badge-id='call-elapsed']");
    check(elapsed, "elapsed time badge is present");
    check(elapsed.textContent?.trim(), "elapsed time stays visible as a compact data badge");
    const serialized = JSON.stringify([geometry, elapsed.getBoundingClientRect().x]);
    expectedGeometry ??= serialized;
    check(serialized === expectedGeometry, `lifecycle changed header geometry: ${state}`);
    if (state === "completed") {
      check(document.querySelector("[data-call-conversation-header]")?.textContent?.includes("2 findings"),
        "completed calls retain review outcome data next to the glyph");
    }
  }
}

const findingsResult = {
  text: "{}",
  truncated: false,
  stop_reason: "end_turn",
  usage: {
    input_tokens: 1000,
    cached_input_tokens: 900,
    uncached_input_tokens: 100,
    output_tokens: 50,
    total_tokens: 1050,
    reasoning_tokens: 10,
  },
  structured: {
    verdict: "needs-attention",
    summary: "Retries can duplicate a charge.",
    findings: [{
      severity: "high",
      title: "Retry duplicates the charge",
      body: "The handler retries after the provider accepted the request.",
      file: "internal/billing/charge.go",
      line_start: 42,
      line_end: 48,
      confidence: 0.8,
      recommendation: "Persist an idempotency key.",
    }, {
      severity: "medium",
      title: "Missing timeout",
      body: "The outbound call has no deadline.",
      file: "internal/billing/client.go",
      line_start: 7,
      line_end: 9,
      confidence: 0.6,
      recommendation: "Bound the request.",
    }],
    next_steps: ["Add a regression test."],
  },
};

export async function runManagedCallsBrowserConformance(
  observe?: (state: string) => Promise<void>,
  presentationOnly = false,
): Promise<string[]> {
  const supervision = superagentBrowserFixture();
  bindProductSyncPrincipal("call-account-fixture");
  const originalFetch = globalThis.fetch;
  const tests: string[] = [];
  let recoveryText = "Checking current keyboard and queue behavior.";
  let recoveryReads = 0;
  let delayedRecovery: (() => void) | undefined;
  let delayRecovery = false;
  let clearSnapshot = false;
  const clearAt = Date.now();
  let calls: ManagedCallSummary[] = [];
  const dismissed = new Set<string>();
  const cancels: string[] = [];
  const cancelCount = (): number => cancels.length;
  let sessionOverride: SessionToolsOverride = { schema: 1 };
  const sessionWrites: SessionToolsOverride[] = [];
  let agentDefaults: AgentTools = codexDefaults;
  const agentWrites: (AgentTools | null)[] = [];
  const decisions: string[] = [];
  const sessionTools = () => ({
    session_id: "parent",
    agent: "claude-code",
    defaults: toolsDefaults,
    defaults_customized: false,
    override: sessionOverride,
    effective: overlay(toolsDefaults, sessionOverride),
    catalog: toolsCatalog,
  });
  const provider = managementEntryFixture("codex");
  provider.manifest.display.name = "Codex";
  globalThis.fetch = ((input: RequestInfo | URL, init?: RequestInit) => {
    // A focused bootstrap names the client's cached high-water seq
    // (`?since_seq=`, docs/background-tasks.md); route it by its path.
    const url = String(input).replace(/(\/bootstrap)\?since_seq=\d+$/, "$1");
    const supervised = supervision.fetch(url, init);
    if (supervised) return supervised;
    if (url === "/api/auth/status") return Promise.resolve(Response.json({
      setup_required: false,
      registration: { enabled: false, mode: "disabled", accepts_registration: false },
      providers: [], host_plugins: [],
      me: { account: "Calls fixture", user_id: "call-account-fixture", role: "owner", auth_enabled: false },
    }));
    if (url === "/api/preferences/context_rollover") return Promise.resolve(Response.json({
      dataset: { dataset_id: "calls-fixture", user_id: "call-account-fixture" },
      preferences: { scope: "context_rollover", revision: 1, values: DEFAULT_CONTEXT_ROLLOVER_VALUES },
      providers: [],
    }));
    if (url === "/api/provider-accounts") return Promise.resolve(Response.json({
      dataset: { dataset_id: "calls-fixture", user_id: "call-account-fixture" },
      registry: { revision: 1, accounts: [], defaults: {} }, session_admission: "enabled",
      retired_default_providers: ["claude-code", "codex", "grok", "claude-deepseek", "codex-deepseek", "deepseek-harness"],
    }));
    if (url === "/api/sessions/parent-clear/bootstrap") {
      return Promise.resolve(Response.json({ messages: [{
        type: "snapshot", session_id: "parent-clear", reached_start: true,
        events: clearSnapshot ? [{ session_id: "parent-clear", seq: 10, kind: "update",
          update: { sessionUpdate: "context_cleared", at: clearAt } }] : [],
      }] }));
    }
    if (url === "/api/sessions/parent-clear/calls") {
      // Deliberately retain pre-clear rows, as a poll racing durable archival can.
      return Promise.resolve(Response.json({ calls: [
        summary("old-running", "running", "old", { created_at_ms: clearAt - 2 }),
        summary("old-ended", "completed", "old", { created_at_ms: clearAt - 1 }),
        ...(clearSnapshot ? [summary("fresh", "running", "fresh", { created_at_ms: clearAt + 1 })] : []),
      ] }));
    }
    if (url === "/api/sessions/child-recovery/bootstrap") {
      recoveryReads += 1;
      const response = Response.json({ messages: [{
        type: "snapshot",
        session_id: "child-recovery",
        reached_start: true,
        events: [{
          session_id: "child-recovery",
          seq: 78,
          kind: "update",
          update: {
            sessionUpdate: "agent_message_chunk",
            messageId: "review-answer",
            content: { type: "text", text: recoveryText },
          },
        }],
      }] });
      if (delayRecovery) {
        delayRecovery = false;
        return new Promise<Response>((resolve) => {
          delayedRecovery = () => resolve(response);
        });
      }
      return Promise.resolve(response);
    }
    const bootstrap = childBootstrap(url);
    if (bootstrap) return Promise.resolve(bootstrap);
    if (url === "/api/plugins") {
      return Promise.resolve(
        Response.json({
          providers: [provider],
          authentications: [],
          authentication_executors: [],
        }),
      );
    }
    if (url === "/api/sessions/parent/calls/approval") {
      decisions.push(
        (JSON.parse(String(init?.body)) as { decision: string }).decision,
      );
      return Promise.resolve(new Response(null, { status: 204 }));
    }
    if (url === "/api/sessions/parent/tools") {
      if (init?.method === "PUT") {
        sessionOverride = JSON.parse(String(init.body)) as SessionToolsOverride;
        sessionWrites.push(sessionOverride);
      }
      return Promise.resolve(Response.json(sessionTools()));
    }
    if (url === "/api/agent-tools") {
      return Promise.resolve(Response.json({
        schema: 1,
        agents: [{
          agent: "codex",
          settings: agentDefaults,
          customized: agentDefaults !== codexDefaults,
        }],
        catalog: toolsCatalog,
      }));
    }
    if (url === "/api/agent-tools/codex" && init?.method === "PUT") {
      const body = JSON.parse(String(init.body)) as {
        settings: AgentTools | null;
      };
      agentWrites.push(body.settings);
      agentDefaults = body.settings ?? codexDefaults;
      return Promise.resolve(Response.json({
        schema: 1,
        agent: "codex",
        settings: agentDefaults,
        customized: body.settings !== null,
      }));
    }
    if (url === "/api/sessions/parent/calls") {
      return Promise.resolve(
        Response.json({ schema: 1, calls: calls.filter((call) => !dismissed.has(call.call_id)), next_before: null }),
      );
    }
    if (url === "/api/sessions/parent/calls/dismiss" && init?.method === "POST") {
      const body = JSON.parse(String(init.body)) as { call_ids: string[]; dismissed: boolean };
      check(!body.call_ids.includes("call-security"), "active call must not be selected for cleanup");
      for (const id of body.call_ids) {
        if (body.dismissed) dismissed.add(id);
        else dismissed.delete(id);
      }
      return Promise.resolve(Response.json(body));
    }
    const detail = /^\/api\/sessions\/parent\/calls\/([^/]+)$/.exec(url);
    if (detail) {
      const found = calls.find((call) => call.call_id === detail[1]);
      return Promise.resolve(
        found
          ? Response.json({
            schema: 1,
            call: {
              ...found,
              result: found.state === "completed" ? findingsResult : null,
            },
          })
          : new Response("not found", { status: 404 }),
      );
    }
    const cancel = /^\/api\/sessions\/parent\/calls\/([^/]+)\/cancel$/.exec(
      url,
    );
    if (cancel && init?.method === "POST") {
      cancels.push(cancel[1]!);
      calls = calls.map((call) =>
        call.call_id === cancel[1] ? { ...call, cancel_requested: true } : call
      );
      return Promise.resolve(Response.json({ schema: 1 }));
    }
    return Promise.resolve(new Response("not found", { status: 404 }));
  }) as typeof fetch;
  resetProviderCatalog();
  const container = document.createElement("div");
  container.style.width = "560px";
  document.body.append(container);
  let root: Root = createRoot(container);
  // The product's notice host: Calls cleanup offers its Undo there.
  const render = (node: React.ReactNode) =>
    flushSync(() =>
      root.render(
        <BrowserProductTheme>
          <SurfaceProvider>
            {node}
            <DocumentNotifications />
          </SurfaceProvider>
        </BrowserProductTheme>,
      )
    );
  const text = () => document.body.textContent ?? "";
  // With a mouse, a confirmation shows its key inside the button. Firefox reports
  // one without a display, and Chromium does not.
  const labelOf = (node: HTMLElement) => {
    const copy = node.cloneNode(true) as HTMLElement;
    for (const key of copy.querySelectorAll("kbd, [data-ui-keycap]")) key.remove();
    return copy.textContent?.trim();
  };
  const button = (label: string) =>
    [...document.querySelectorAll<HTMLButtonElement>("button")].find((node) =>
      node.getAttribute("aria-label") === label ||
      labelOf(node) === label
    );
  try {
    function ClearCallsProbe(): React.JSX.Element {
      const observed = useManagedCalls("parent-clear");
      return <div data-clear-calls>{observed.calls.map((call) => call.call_id).join(",")}</div>;
    }
    const releaseClear = peekSession("parent-clear");
    try {
      render(<ClearCallsProbe />);
      await until(() => container.textContent === "old-running,old-ended", "old calls fixture");
      clearSnapshot = true;
      await retrySessionHydration("parent-clear");
      await until(() => container.textContent === "fresh", "Clear must hide old running and ended calls while showing new calls");
      render(<></>);
    } finally {
      releaseClear();
    }
    tests.push("clear-hides-old-calls-even-when-a-poll-races-archival");
    render(<CallTranscript sessionId="child-recovery" provider="claude-code" />);
    await until(() => text().includes(recoveryText), "initial review progress");
    render(<></>);
    // Reopening must refresh even an already-hydrated conversation. Keep this
    // old response in flight while completion arrives through call metadata.
    delayRecovery = true;
    render(<CallTranscript sessionId="child-recovery" provider="claude-code" />);
    await until(() => delayedRecovery, "cached review was not refreshed on reopen");
    recoveryText = "Final review: not ready to implement; nine blocking issues.";
    render(<CallTranscript sessionId="child-recovery" provider="claude-code" settled />);
    await until(() => text().includes(recoveryText), "completion did not recover final review");
    delayedRecovery!();
    await wait(100);
    check(text().includes(recoveryText), "stale in-flight tail replaced the final review");
    check(recoveryReads === 3, "recovery should fetch on open, reopen and completion only");
    render(<CallTranscript sessionId="child-recovery" provider="claude-code" settled desktop />);
    await wait(100);
    check(recoveryReads === 3, "ordinary rerenders must not refetch the transcript");
    render(<></>);
    recoveryText = "Reopened review includes the complete final conclusion.";
    render(<CallTranscript sessionId="child-recovery" provider="claude-code" settled />);
    await until(() => text().includes(recoveryText), "settled review remained stale on reopen");
    render(<></>);
    tests.push("review-recovers-final-output-on-completion-and-reopen-without-stale-overwrite");
    const reused = summary("call-reused", "completed", "correctness", {
      child_session_id: "unused-reuse-child",
      reused_from: "call-original",
      reused_child_session_id: "child-original",
    });
    render(<CallConversation call={reused} desktop />);
    await until(() => document.querySelector("[data-call-transcript='child-original']"), "reused transcript missing");
    check(!document.querySelector("[data-call-transcript='unused-reuse-child']"), "reuse must not show an unused child");
    check(callConversationId(reused) === "child-original", "reuse resolves the original child");
    tests.push("reused-call-opens-original-transcript");
    render(<></>);
    calls = [
      summary("call-security", "running", "security", { created_at_ms: Date.now() - 300_000 }),
      summary("call-correctness", "completed", "correctness", {
        configuration: { model: "gpt-6-astra", reasoning_effort: "max" },
        preset: "astra-max",
        created_at_ms: Date.now() - 100_000,
        started_at_ms: Date.now() - 90_000,
        finished_at_ms: Date.now() - 1_000,
        labels: { group: "PR 7961 review", round: "1", aspect: "correctness", selection_reason: "Ample quota; strongest available reviewer" },
        verdict: "needs-attention",
        finding_count: 2,
      }),
      summary("call-tests", "failed", "test-coverage", {
        created_at_ms: Date.now() - 200_000,
        input_revision: null,
        error: { code: "unsupported_input", detail: "symlink_unsupported" },
      }),
    ];
    const [running, completed, failed] = calls as [ManagedCallSummary, ManagedCallSummary, ManagedCallSummary];
    checkDesktopCallChrome(render, running);
    render(<Box sx={{display: "flex", height: 700}}>
      <CallConversation call={completed} desktop />
      <Box sx={{width: 280, overflowY: "auto"}}><CallDetailView parent="parent" call={completed} desktop /></Box>
    </Box>);
    await until(() => text().includes("Retry duplicates the charge"), "full result not loaded");
    check(text().includes("New input") && text().includes("Cached input") && text().includes("1,050") && text().includes("included in output"), "token accounting");
    await until(() => text().includes("node-heredoc-"), "child transcript missing");
    check(text().includes("internal/billing/charge.go:42"), "finding location missing");
    check(text().includes("recorded by the calling workflow"), "disposition ownership note missing");
    check(text().includes("Input snapshot"), "snapshot identity missing");
    tests.push("desktop-conversation-and-details");
    (await until(() => document.querySelector<HTMLElement>("[data-call-transcript] [aria-haspopup='dialog']"), "child tool row missing")).click();
    await until(() => text().includes("Tool history inspector"), "tool inspector did not open");
    document.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true }));
    await until(() => !text().includes("Tool history inspector"), "Escape must close tool inspector");
    check(document.querySelector("[data-call-conversation]"), "conversation stays mounted");
    tests.push("child-tool-inspector");
    render(<CallConversation call={failed} desktop />);
    await until(() => text().includes("unsupported_input: symlink_unsupported"), "launch refusal cause missing");
    check(!document.querySelector("[data-call-transcript]") && text().includes("No conversation was started"), "failed call has no transcript");
    tests.push("pre-snapshot-failure-shows-cause-without-transcript");
    render(<CallDetailView parent="parent" call={running} desktop onOpenChild={setActiveSessionId} />);
    (await until(() => button("Open as session"), "open child missing")).click();
    check(getActiveSessionId() === "child-call-security", "open as session selects child");
    tests.push("open-conversation-selects-child");
    button("Stop call")!.click();
    const confirm = await until(() => [...document.querySelectorAll<HTMLButtonElement>("[role='dialog'] button")].find(node => labelOf(node) === "Stop call"), "stop confirmation missing");
    check(cancelCount() === 0, "stop waits for confirmation");
    confirm.click();
    await until(() => cancels.length === 1, "stop not sent");
    await wait(100);
    check(cancels.length === 1 && cancels[0] === "call-security", "stop must post once");
    tests.push("stop-requires-confirmation-and-posts-once");
    setActiveSessionId("parent");
    render(<Box sx={{height: 600, display: "flex", flexDirection: "column"}}><CallHeader call={completed} /><CallConversation call={completed} desktop={false} /></Box>);
    await until(() => document.querySelector("[data-call-transcript='child-call-correctness']"), "mobile transcript missing");
    const executionHeader = document.querySelector<HTMLElement>("[data-call-header-configuration]");
    const callHeader = document.querySelector<HTMLElement>("[data-call-header]")!;
    check(executionHeader?.textContent?.includes("gpt-6-astra · max") &&
      !callHeader.textContent?.includes("Not recorded") &&
      !executionHeader.textContent.includes("astra-max"),
      "mobile transcript header shows recorded parameters without missing-value or redundant preset labels");
    check(callHeader.children.length === 2 && executionHeader!.parentElement === callHeader.querySelector("[data-call-header-metadata]"),
      "mobile transcript header has a title row and a separate row containing execution parameters and status metadata");
    const headerAge = callHeader.querySelector<HTMLElement>("[data-call-header-age]")!;
    check(headerAge.textContent?.endsWith("ago") || headerAge.textContent?.endsWith("now"),
      "mobile transcript header uses the same relative time format as previews");
    callHeader.style.width = "320px";
    check(callHeader.scrollWidth <= callHeader.clientWidth,
      "two-line call header must fit a narrow phone without horizontal overflow");
    const metadataRow = callHeader.querySelector<HTMLElement>("[data-call-header-metadata]")!;
    for (const selector of ["[data-call-header-configuration]", "[data-call-header-placement]"]) {
      const badge = callHeader.querySelector<HTMLElement>(`${selector} > span`);
      check(badge && getComputedStyle(badge).backgroundColor !== "rgba(0, 0, 0, 0)" &&
        parseFloat(getComputedStyle(badge).borderRadius) > 0 && !badge.closest("button"),
        "recorded parameters and placement use filled, noninteractive badges");
    }
    check(getComputedStyle(metadataRow).overflowX === "auto" &&
      getComputedStyle(executionHeader!).whiteSpace === "nowrap",
      "long execution metadata scrolls within the second row without wrapping or widening the header");
    callHeader.style.width = "";
    await until(() => text().includes("can be duplicated"), "child messages missing");
    render(<CallDetailView parent="parent" call={completed} desktop={false} />);
    await until(() => text().includes("Retry duplicates the charge"), "mobile detail result missing");
    check(text().includes("Model / effortAstra · max") && text().includes("Finished") && text().includes("Ample quota"), "details show model, effort, finish and choice reason");
    check(text().includes(`Browser time zone${Intl.DateTimeFormat().resolvedOptions().timeZone}`), "browser time zone shown");
    tests.push("mobile-header-conversation-and-details");
    render(<DesktopCallCleanup parent="parent" calls={[running]} onChange={() => undefined} />);
    check(button("Clear ended calls…")?.disabled, "cleanup is disabled without ended calls");
    render(<DesktopCallCleanup parent="parent" calls={calls} onChange={() => undefined} />);
    const clearAction = button("Clear ended calls…")!;
    check(clearAction.hasAttribute("data-ui-chrome-action") &&
      clearAction.querySelector("[data-ui-opens]") && !clearAction.querySelector("[data-ui-keycap]"),
      "desktop cleanup uses ChromeAction with an opens chevron and no invented keycap");
    clearAction.click();
    await until(() => button("Clear 2"), "cleanup includes both terminal calls");
    check(dismissed.size === 0, "cleanup waits for confirmation");
    button("Clear 2")!.click();
    await until(() => button("Undo"), "cleanup must offer undo");
    check(dismissed.has("call-tests") && dismissed.has("call-correctness"), "selected ended calls cleared");
    button("Undo")!.click();
    await until(() => dismissed.size === 0 ? true : null, "undo restores cleared calls");
    render(<CallCleanup parent="parent" calls={calls} onChange={() => undefined} />);
    button("Clear ended calls…")!.click();
    await until(() => button("Clear 2"), "mobile cleanup still includes both terminal calls");
    button("Clear 2")!.click();
    await until(() => button("Undo"), "mobile cleanup must offer undo");
    button("Undo")!.click();
    await until(() => dismissed.size === 0 ? true : null, "mobile undo restores cleared calls");
    tests.push("terminal-call-cleanup-is-confirmed-and-reversible");
    // Allow this focused UI acceptance lane to run without the independent
    // settings and approval fixtures. The ordinary managed-calls suite still
    // runs every assertion below by default.
    if (presentationOnly) return tests;
    root.unmount();
    root = createRoot(container);
    render(<ManagedChildNotice parent="parent" child="child-call-security" />);
    (await until(() => button("Details"), "child notice lacks details"))
      .click();
    await until(
      () => text().includes("Input snapshot") ? true : null,
      "child details did not open",
    );
    check(
      !button("Open as session"),
      "a child's own details must not offer to open itself",
    );
    setActiveSessionId("child-call-security");
    button("Open parent")!.click();
    check(
      getActiveSessionId() === "parent",
      "child notice must open its parent",
    );
    tests.push("child-notice-links-parent");

    // Session tools: calls start off; enabling them stores only the change.
    root.unmount();
    root = createRoot(container);
    render(<SessionToolsSection sessionId="parent" />);
    const allow = await until(
      () =>
        document.querySelector<HTMLInputElement>(
          "input[aria-label='Allow agent calls']",
        ),
      "session tools did not load",
    );
    check(!allow.checked, "agent calls must start off");
    check(
      document.querySelector<HTMLInputElement>("input[aria-label='Image calls']")?.checked,
      "images follow the defaults",
    );
    check(
      document.querySelector<HTMLInputElement>(
        "input[aria-label=\"Image calls on this agent's own account\"]",
      )?.checked === false,
      "the own account starts off",
    );
    check(
      text().includes("Claude defaults"),
      "inherited defaults must be named",
    );
    allow.click();
    await until(
      () => sessionWrites.length === 1 ? true : null,
      "enabling calls was not saved",
    );
    check(
      JSON.stringify(sessionWrites[0]) ===
        JSON.stringify({ schema: 1, calls: { enabled: true } }),
      `session override must hold only the change: ${
        JSON.stringify(sessionWrites[0])
      }`,
    );
    await until(
      () => button("Use Claude defaults"),
      "an overridden session must offer its defaults",
    );
    await until(
      () => {
        const input = document.querySelector<HTMLInputElement>(
          "input[aria-label='Allow calls to Codex']",
        );
        return input && !input.closest(":disabled, [aria-disabled='true']") ? input : null;
      },
      "targets must be editable once calls are on",
    );
    // The session's own family is a target too, marked and listed last.
    const cards = () =>
      [...document.querySelectorAll<HTMLElement>("[data-call-target]")];
    check(
      cards().map((card) => card.dataset.callTarget).join() === "codex,claude-code",
      "a Claude session must offer Codex, then itself",
    );
    check(
      cards().map((card) => card.textContent?.includes("this agent")).join() === "false,true",
      "only the session's own card is marked as this agent",
    );
    check(
      document.querySelector("[aria-label='Default called agent']") &&
        text().includes("Auto tries this agent itself last"),
      "two callable agents need a default chooser",
    );
    check(
      text().includes("ask Codex for a read-only review"),
      "the switch must name what it starts",
    );
    // The card starts folded; its settings unfold under its header.
    check(
      !document.querySelector("[data-call-target='codex'] [role='radio']"),
      "a target card must start folded",
    );
    (await until(
      () =>
        document.querySelector<HTMLElement>(
          "[data-call-target='codex'] button[aria-label='Codex call settings']",
        ),
      "the Codex card must offer to unfold",
    )).click();
    // The card's presets are choices in the card itself.
    (await until(
      () =>
        document.querySelector<HTMLElement>(
          "[data-call-target='codex'] [role='radio'][aria-label='Astra · Max']",
        ),
      "the Codex card must list its presets",
    )).click();
    await until(
      () => sessionWrites.length === 2 ? true : null,
      "choosing a preset was not saved",
    );
    check(
      JSON.stringify(sessionWrites[1]?.calls?.targets) ===
        JSON.stringify([{ agent: "codex", preset: "astra-max" }]),
      `the preset must be stored on its target: ${
        JSON.stringify(sessionWrites[1])
      }`,
    );
    await until(
      () =>
        document.querySelector(
            "[data-call-target='codex'] [role='radio'][aria-checked='true'][aria-label='Astra · Max']",
          )
          ? true
          : null,
      "the chosen preset must be marked",
    );
    // A finer setting turns the preset into a custom choice of its values.
    const reasoning = await until(
      () => {
        const select = document.querySelector<HTMLElement>(
          "[data-call-target='codex'] [role='combobox'][aria-label='Codex Reasoning']",
        ) ?? [...document.querySelectorAll<HTMLElement>(
          "[data-call-target='codex'] [data-call-target-options] [role='combobox']",
        )].at(-1);
        return select && !select.closest("[aria-disabled='true']")
          ? select
          : null;
      },
      "the Codex card must offer its finer settings",
    );
    check(
      reasoning.textContent?.includes("Max"),
      `custom settings must show the preset's values: ${reasoning.textContent}`,
    );
    reasoning.dispatchEvent(
      new MouseEvent("mousedown", { bubbles: true, button: 0 }),
    );
    (await until(
      () =>
        [...document.querySelectorAll<HTMLElement>("[role='option']")].find(
          (node) => node.textContent?.trim() === "High",
        ),
      "the reasoning menu must open",
    )).click();
    await until(
      () => sessionWrites.length === 3 ? true : null,
      "a custom setting was not saved",
    );
    check(
      JSON.stringify(sessionWrites[2]?.calls?.targets) ===
        JSON.stringify([{
          agent: "codex",
          options: { model: "gpt-6-astra", reasoning_effort: "high" },
        }]),
      `a custom choice must store its values: ${JSON.stringify(sessionWrites[2])}`,
    );
    await until(
      () =>
        document.querySelector(
            "[data-call-target='codex'] [role='radio'][aria-checked='true']",
          )
          ? null
          : true,
      "a custom choice selects no preset",
    );
    (await until(
      () => {
        const input = document.querySelector<HTMLInputElement>(
          "input[aria-label='Allow calls to Codex']",
        );
        return input && !input.closest(":disabled, [aria-disabled='true']") ? input : null;
      },
      "the target switch must be editable after saving",
    )).click();
    await until(
      () => sessionWrites.length === 4 ? true : null,
      "removing a target was not saved",
    );
    check(
      JSON.stringify(sessionWrites[3]?.calls?.targets) === "[]",
      `removing Codex must leave no target: ${
        JSON.stringify(sessionWrites[3])
      }`,
    );
    (await until(() => {
      const reset = button("Use Claude defaults");
      return reset && !reset.closest("[aria-disabled='true']") ? reset : null;
    }, "reset must be available after saving")).click();
    await until(
      () => sessionWrites.length === 5 ? true : null,
      "reset was not saved",
    );
    check(
      JSON.stringify(sessionWrites[4]) === JSON.stringify({ schema: 1 }),
      "reset must clear the override",
    );
    check(
      JSON.stringify(overrideFor(toolsDefaults, toolsDefaults)) ===
        JSON.stringify({ schema: 1 }),
      "defaults must produce an empty override",
    );
    // Reviewer policy is no longer exposed in SessionToolsSection. The
    // override model still preserves an explicitly supplied review preference.
    check(JSON.stringify(overrideFor(toolsDefaults, {
      ...toolsDefaults, calls: { ...toolsDefaults.calls, review: { ...DEFAULT_REVIEW_PREFERENCES, gpt: ["sol"] } },
    }).calls?.review) === JSON.stringify({ gpt: ["sol"] }), "review preference overrides only GPT");
    tests.push("session-tools-store-only-changes");
    supervision.assertAbsent("Session tools");
    tests.push("retired-superagent-has-no-session-controls-or-requests");

    // Agent defaults: one switch writes the whole default for that kind.
    root.unmount();
    root = createRoot(container);
    render(<AgentToolsSettings />);
    const defaultsSwitch = await until(
      () =>
        document.querySelector<HTMLInputElement>(
          "input[aria-label='Allow agent calls']",
        ),
      "agent defaults did not load",
    );
    check(
      cards().map((card) => card.dataset.callTarget).join() === "claude-code,codex" &&
        cards()[1]!.textContent?.includes("this agent"),
      "Codex defaults must offer Claude, then Codex itself",
    );
    defaultsSwitch.click();
    await until(
      () => agentWrites.length === 1 ? true : null,
      "agent defaults were not saved",
    );
    check(agentWrites[0]?.calls.enabled === true, "defaults must enable calls");
    (await until(() => {
      const reset = button("Reset");
      return reset && !reset.disabled ? reset : null;
    }, "customized defaults must offer reset")).click();
    await until(
      () => agentWrites.length === 2 ? true : null,
      "reset defaults were not saved",
    );
    check(agentWrites[1] === null, "reset must restore built-in defaults");
    tests.push("agent-defaults-save-and-reset");
    supervision.assertAbsent("Agent tools defaults");
    await supervision.verifySettings(render, observe);
    tests.push("retired-superagent-has-no-desktop-or-mobile-settings-controls-search-or-requests");

    // A refused call becomes one actionable prompt; answering removes it.
    root.unmount();
    root = createRoot(container);
    const pending: CallApproval = {
      schema: 1,
      caller: "claude-code",
      reason: "calls_disabled",
      requests: 3,
      agents: ["codex"],
      items: [
        { agent: "codex", purpose: "review", summary: "aspect=security" },
        { agent: "codex", purpose: "review", summary: "aspect=api" },
        { agent: "codex", purpose: "design_review", summary: "aspect=spec" },
      ],
      ttl_ms: 15_000,
    };
    function ApprovalSlot(): React.JSX.Element | null {
      const approval = useCallApproval("parent");
      return approval
        ? <CallApprovalOverlay approval={approval} sessionId="parent" />
        : null;
    }
    render(<ApprovalSlot />);
    check(
      !document.querySelector("[data-call-approval-overlay]"),
      "no prompt before the agent asks",
    );
    receiveCallApproval("parent", pending);
    await until(
      () => document.querySelector("[data-call-approval-overlay]"),
      "a pushed approval must render",
    );
    check(
      text().includes("Claude wants to start 3 calls (Codex)") &&
        text().includes("Agent calls are off for this session.") &&
        text().includes("design review · aspect=spec"),
      `the prompt must name caller, targets and requests: ${text()}`,
    );
    (await until(() => button("Allow these calls"), "allow is missing"))
      .click();
    await until(
      () => decisions.length === 1 ? true : null,
      "allowing was not sent",
    );
    check(decisions[0] === "once", `allow must be once: ${decisions[0]}`);
    await until(
      () =>
        document.querySelector("[data-call-approval-overlay]") ? null : true,
      "an answered prompt must disappear",
    );
    receiveCallApproval("parent", {
      ...pending,
      requests: 1,
      items: [pending.items[0]!],
    });
    (await until(
      () => button("Allow for this session"),
      "session allow is missing",
    ))
      .click();
    await until(
      () => decisions.length === 2 ? true : null,
      "session allow was not sent",
    );
    check(decisions[1] === "session", `expected session: ${decisions[1]}`);
    receiveCallApproval("parent", pending, Date.now() - 20_000);
    await until(
      () =>
        document.querySelector("[data-call-approval-overlay]") ? null : true,
      "an expired prompt must not render",
    );
    tests.push("call-approval-prompt-answers-and-expires");
    return tests;
  } catch (error) {
    throw new Error(`After ${tests.at(-1) ?? "setup"}: ${error instanceof Error ? `${error.message}\n${error.stack}` : String(error)}`);
  } finally {
    root.unmount();
    container.remove();
    globalThis.fetch = originalFetch;
  }
}

/** Leave one realistic state rendered for visual inspection (screenshots). */
export async function renderManagedCallsPreview(
  surface: "desktop" | "mobile",
  _railOnly = false,
  desktopChromeOnly = false,
): Promise<void> {
  bindProductSyncPrincipal("call-account-fixture");
  const calls = [
    summary("call-security", "running", "security"),
    summary("call-correctness", "completed", "correctness", {
      configuration: { model: "gpt-6-astra", reasoning_effort: "max" },
      preset: "astra-max",
      started_at_ms: Date.now() - 90_000,
      finished_at_ms: Date.now() - 1_000,
      verdict: "needs-attention",
      finding_count: 2,
    }),
    summary("call-tests", "failed", "test-coverage"),
  ];
  const provider = managementEntryFixture("codex");
  provider.manifest.display.name = "Codex";
  globalThis.fetch = ((input: RequestInfo | URL) => {
    // A focused bootstrap names the client's cached high-water seq
    // (`?since_seq=`, docs/background-tasks.md); route it by its path.
    const url = String(input).replace(/(\/bootstrap)\?since_seq=\d+$/, "$1");
    if (url === "/api/provider-accounts") return Promise.resolve(Response.json({
      dataset: { dataset_id: "calls-fixture", user_id: "call-account-fixture" },
      registry: { revision: 1, accounts: [], defaults: {} }, session_admission: "enabled",
      retired_default_providers: ["claude-code", "codex", "grok", "claude-deepseek", "codex-deepseek", "deepseek-harness"],
    }));
    const bootstrap = childBootstrap(url);
    if (bootstrap) return Promise.resolve(bootstrap);
    if (url === "/api/plugins") {
      return Promise.resolve(
        Response.json({
          providers: [provider],
          authentications: [],
          authentication_executors: [],
        }),
      );
    }
    if (url === "/api/sessions/parent/calls") {
      return Promise.resolve(
        Response.json({ schema: 1, calls, next_before: null }),
      );
    }
    const detail = /^\/api\/sessions\/parent\/calls\/([^/]+)$/.exec(url);
    const found = detail && calls.find((call) => call.call_id === detail[1]);
    return Promise.resolve(
      found
        ? Response.json({
          schema: 1,
          call: { ...found, result: findingsResult },
        })
        : new Response("not found", { status: 404 }),
    );
  }) as typeof fetch;
  resetProviderCatalog();
  const container = document.createElement("div");
  container.style.cssText = surface === "desktop"
    ? desktopChromeOnly ? "width: min(860px, calc(100vw - 32px)); margin: 16px;" : "width: 520px; margin: 16px;"
    : "position: fixed; left: 0; right: 0; bottom: 0; padding: 8px;";
  document.body.append(container);
  const root = createRoot(container);
  flushSync(() =>
    root.render(
      <BrowserProductTheme>
        <SurfaceProvider>
          <CssBaseline />
          {desktopChromeOnly ? (
            <Box sx={{ display: "flex", flexDirection: "column", gap: 1 }}>
              <DesktopCallCleanup parent="parent" calls={calls} onChange={() => undefined} />
              <Box sx={{ height: 160, display: "flex", overflow: "hidden", border: 1, borderColor: "divider" }}>
                <CallConversation call={calls[0]!} desktop onDetails={() => undefined} />
              </Box>
              <Box sx={{ height: 160, display: "flex", overflow: "hidden", border: 1, borderColor: "divider" }}>
                <CallConversation call={calls[1]!} desktop onDetails={() => undefined} />
              </Box>
              <CallDetailView parent="parent" call={calls[1]!} desktop />
            </Box>
          ) : (
            <>
              <CallApprovalOverlay
                sessionId="parent"
                approval={{
                  schema: 1,
                  caller: "claude-code",
                  reason: "calls_disabled",
                  requests: 2,
                  agents: ["codex"],
                  items: [
                    {
                      agent: "codex",
                      purpose: "review",
                      summary: "aspect=security group=T-42 round=1",
                    },
                    {
                      agent: "codex",
                      purpose: "design_review",
                      summary: "aspect=spec group=T-42 round=1",
                    },
                  ],
                  ttl_ms: 15_000,
                }}
              />
              <Box sx={{ height: 8 }} />
              <CallHeader call={calls[1]!} />
              <CallConversation call={calls[1]!} desktop={surface === "desktop"} />
              <CallDetailView parent="parent" call={calls[1]!} desktop={surface === "desktop"} />
            </>
          )}
        </SurfaceProvider>
      </BrowserProductTheme>,
    )
  );
  await until(
    () =>
      (document.body.textContent ?? "").includes("Retry duplicates the charge")
        ? true
        : null,
    "preview result",
  );
}

/** A Claude session's Tools with calls on and a Codex preset chosen. */
export function renderAgentToolsPreview(unfold: unknown = false): void {
  const override: SessionToolsOverride = {
    schema: 1,
    calls: { enabled: true, targets: [{ agent: "codex", preset: "astra-max" }] },
  };
  globalThis.fetch = ((input: RequestInfo | URL) =>
    Promise.resolve(
      String(input) === "/api/sessions/parent/tools"
        ? Response.json({
          session_id: "parent",
          agent: "claude-code",
          defaults: toolsDefaults,
          defaults_customized: false,
          override,
          effective: overlay(toolsDefaults, override),
          catalog: {
            call_targets: [{
              agent: "codex",
              presets: [
                {
                  id: "astra-max",
                  name: "Astra · Max",
                  detail: "GPT-6 Astra · Max reasoning",
                  is_default: false,
                  values: { model: "gpt-6-astra", reasoning_effort: "max" },
                },
                {
                  id: "astra-high",
                  name: "Astra · High",
                  detail: "GPT-6 Astra · High reasoning",
                  is_default: true,
                  values: { model: "gpt-6-astra", reasoning_effort: "high" },
                },
              ],
              options: toolsCatalog.call_targets[0]!.options,
            }, ...toolsCatalog.call_targets.filter((target) =>
              target.agent !== "codex"
            )],
          },
        })
        : new Response("not found", { status: 404 }),
    )) as typeof fetch;
  const container = document.createElement("div");
  container.style.cssText = "max-width: 560px; margin: 0 auto; padding: 16px;";
  document.body.append(container);
  createRoot(container).render(
    <BrowserProductTheme>
      <SurfaceProvider>
        <SessionToolsSection sessionId="parent" />
      </SurfaceProvider>
    </BrowserProductTheme>,
  );
  if (unfold === true) {
    const open = (): void => {
      const header = document.querySelector<HTMLElement>(
        "button[aria-label='Codex call settings']",
      );
      if (header) header.click();
      else setTimeout(open, 50);
    };
    open();
  }
}

export { runChildResumeBrowserConformance } from "./childResumeBrowserConformance";
