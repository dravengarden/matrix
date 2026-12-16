/** Isolated product Settings, not a live Operator account or runtime. */
import { CssBaseline } from "@mui/material";
import { useState } from "react";
import { flushSync } from "react-dom";
import { createRoot } from "react-dom/client";
import { ProductAuthGate } from "../../auth/ProductAuthGate";
import { BrowserProductTheme } from "../../browserProductTheme";
import type { ControlCenterTab } from "../../desktop/controlCenterTabs";
import { SettingsShell } from "../../SettingsShell";
import {
  applyDocumentFontScale,
  FONT_SCALE_DEFAULT,
  LINE_HEIGHT_DEFAULT,
} from "../../readingSettings";
import { SurfaceScope } from "../../surface/SurfaceProfile";
import { overviewFixture } from "../../observability/fixtures/observabilityFixture";
import { upgradeOverviewFixture, attentionOperation } from "../upgradeFixture";
import { buildUpgradeHandoffPrompt } from "../upgradesModel";
import { managementEntryFixture, deferredFixture } from "../../providerManagement.fixture";
import {
  ProviderRowCard,
  type ProviderRowCardProps,
} from "../../providerManagement/ProviderRowCard";

function check(value: unknown, message: string): asserts value {
  if (!value) throw new Error(message);
}
const settle = () => new Promise<void>((resolve) => setTimeout(resolve, 250));
async function until(predicate: () => unknown, label: string) {
  for (let i = 0; i < 250; i += 1) {
    if (predicate()) return;
    await new Promise<void>((resolve) => setTimeout(resolve, 20));
  }
  throw new Error(`Timed out: ${label}`);
}
const ENDPOINT = "/api/upgrades/overview";
type Mode = "ready" | "forbidden" | "missing" | "not_implemented" | "html" | "error";

class MockReads {
  mode: Mode = "ready";
  requests: { path: string; query: string; method: string; signal?: AbortSignal | null }[] = [];
  private original = globalThis.fetch;
  private paused: Promise<void> | null = null;

  install() {
    globalThis.fetch = async (input, init) => {
      const url = new URL(input instanceof Request ? input.url : String(input), location.origin);
      const method = init?.method ?? (input instanceof Request ? input.method : "GET");
      this.requests.push({
        path: url.pathname,
        query: url.search,
        method,
        ...(init?.signal ? { signal: init.signal } : {}),
      });
      if (method !== "GET") return new Response("No writes in fixture", { status: 405 });
      const response = this.answer(url);
      if (url.pathname === ENDPOINT && this.paused) {
        const pause = this.paused;
        this.paused = null;
        await pause; // Intentionally permit stale completion after caller abort.
      }
      return response;
    };
  }
  restore() {
    globalThis.fetch = this.original;
  }
  pauseNext() {
    const deferred = deferredFixture<void>();
    this.paused = deferred.promise;
    return () => deferred.resolve();
  }
  overviewReads() {
    return this.requests.filter(({ path }) => path === ENDPOINT);
  }

  private answer(url: URL): Response {
    switch (url.pathname) {
      case ENDPOINT:
        switch (this.mode) {
          case "forbidden":
            return new Response("Operator only", { status: 403 });
          case "missing":
            return new Response("Not found", { status: 404 });
          case "not_implemented":
            return new Response("Not implemented", { status: 501 });
          case "html":
            return new Response("<!doctype html><title>Older Controller</title>", {
              headers: { "content-type": "text/html" },
            });
          case "error":
            return new Response("Unavailable", { status: 503 });
          case "ready":
            return Response.json(upgradeOverviewFixture());
        }
      case "/api/auth/status":
        return Response.json({
          registration: { enabled: false, accepts_registration: false, mode: "disabled" },
          providers: [],
          host_plugins: [],
          me: {
            account: "Upgrade fixture",
            user_id: "fixture-user",
            role: "owner",
            auth_enabled: false,
          },
        });
      case "/api/provider-accounts":
        return Response.json({
          dataset: { dataset_id: "upgrades-dataset", user_id: "fixture-user" },
          registry: { revision: 1, accounts: [], defaults: {} },
          session_admission: "not_enabled",
        });
      case "/api/sync/dataset":
        return Response.json({
          schema: "dravengarden.cowboy.product-sync-dataset/v1",
          dataset_id: `dataset-${"a".repeat(64)}`,
          user_id: "fixture-user",
          database_version: 2,
          outbox_contract: "atomic-delta-v1",
        });
      case "/api/plugins":
        return Response.json({
          providers: [],
          authentications: [],
          authentication_executors: [],
          platform: { hosts: [] },
        });
      case "/api/observability/overview":
        return Response.json(overviewFixture());
      default:
        return new Response("Unknown fixture read", { status: 404 });
    }
  }
}

function dashboard() {
  const root = document.querySelector<HTMLElement>("[data-upgrades-dashboard]");
  check(root, "Dashboard mounted");
  return root;
}
function hasText(text: string) {
  return document.querySelector("[data-upgrades-dashboard]")?.textContent?.includes(text) ?? false;
}
function button(label: string, scope: ParentNode = dashboard()) {
  const found = [...scope.querySelectorAll<HTMLButtonElement>("button")].find(
    (element) =>
      element.getAttribute("aria-label") === label || element.textContent?.trim() === label,
  );
  check(found && !found.disabled, `Reachable action: ${label}`);
  return found;
}
function choose(group: string, value: string) {
  const scope = dashboard().querySelector(`[role="group"][aria-label="${group}"]`);
  check(scope, `Filter ${group}`);
  button(value, scope).click();
}
function selectTab(label: string) {
  button(label, dashboard().querySelector('[aria-label="Upgrade tabs"]')!).click();
}

function checkControls(compact: boolean) {
  const root = dashboard();
  check(
    !root.querySelector("form, input, [role=switch], [contenteditable=true], button[type=submit]"),
    "No mutation forms",
  );
  for (const action of root.querySelectorAll("button")) {
    const label = action.getAttribute("aria-label") ?? action.textContent?.trim() ?? "";
    check(
      /^(Copy \/matrix:upgrade|Refresh upgrades|Fleet|Plugins|Runtime & Sessions|Timeline & Receipts|Attention only|All|All Machines|Test Machine [AB]|Inspect Plugins|Inspect Runtime)$/.test(
        label,
      ),
      `Unexpected control: ${label}`,
    );
    if (compact)
      check(
        action.offsetHeight >= 44 && action.getBoundingClientRect().height >= 43.99,
        `Short touch target: ${label} (${action.offsetHeight}px layout, ${action.getBoundingClientRect().height}px painted)`,
      );
  }
  for (const element of [
    root,
    ...root.querySelectorAll<HTMLElement>(
      "[data-ui-surface], [role=group], [role=region], [data-upgrades-tab-button]",
    ),
  ]) {
    check(
      element.scrollWidth <= element.clientWidth + 1,
      `Horizontal overflow ${element.clientWidth}/${element.scrollWidth}: ${element.textContent?.slice(0, 120)}`,
    );
  }
  const bounds = root.getBoundingClientRect();
  check(bounds.left >= -1 && bounds.right <= innerWidth + 1, "Dashboard fits viewport");
  check(document.documentElement.scrollWidth <= innerWidth + 1, "Page has no horizontal overflow");
}

function geometry() {
  // No layout reads in the product's sort/filter paths. This is an explicit,
  // isolated visual acceptance measurement before and after feedback.
  return JSON.stringify(
    [
      ...dashboard().querySelectorAll<HTMLElement>(
        "[data-upgrades-tab-button], [data-upgrade-machine], [data-upgrade-plugin], [data-upgrade-operation], button",
      ),
    ].map((node) => {
      const { x, y, width, height } = node.getBoundingClientRect();
      return [x, y, width, height].map((v) => Math.round(v * 100) / 100);
    }),
  );
}

class Fixture {
  private readonly mock = new MockReads();
  private readonly container = document.createElement("div");
  private readonly root = createRoot(this.container);
  private reopen: () => void = () => {};
  private close: () => void = () => {};
  readonly results: string[] = [];
  constructor(private readonly compact: boolean) {}

  async mount() {
    this.mock.install();
    document.body.append(this.container);
    const setControls = (open: () => void, close: () => void) => {
      this.reopen = open;
      this.close = close;
    };
    const compact = this.compact;
    function Settings() {
      const [open, setOpen] = useState(true);
      const [initialTab, setTab] = useState<ControlCenterTab>(compact ? "settings" : "upgrades");
      setControls(
        () => {
          setTab("upgrades");
          setOpen(true);
        },
        () => setOpen(false),
      );
      return (
        <SettingsShell
          open={open}
          onClose={() => setOpen(false)}
          initialTab={initialTab}
          initialSection="agent"
          themeMode="system"
          onSetThemeMode={() => {}}
        />
      );
    }
    flushSync(() =>
      this.root.render(
        <SurfaceScope
          profile={{
            kind: compact ? "mobile" : "desktop",
            input: compact ? "touch" : "keyboard-pointer",
            touchCapable: compact,
            finePointer: !compact,
            hover: !compact,
          }}
        >
          <BrowserProductTheme>
            <CssBaseline />
            <ProductAuthGate>
              <Settings />
            </ProductAuthGate>
          </BrowserProductTheme>
        </SurfaceScope>,
      ),
    );
    if (compact) {
      await until(
        () => document.querySelector('[data-mobile-settings-route="upgrades"]'),
        "Mobile Settings index",
      );
      check(this.mock.overviewReads().length === 0, "No eager overview read");
      document.querySelector<HTMLButtonElement>('[data-mobile-settings-route="upgrades"]')!.click();
    }
    await until(() => hasText("Test Machine A"), "Fleet evidence");
    await settle();
    if (compact)
      check(
        document.querySelector('[data-mobile-settings-navigation] [title="Upgrades & Rollouts"]'),
        "Mobile detail title",
      );
    else {
      check(
        document.querySelector(
          '[data-settings-section="9"][aria-current="page"][aria-label="Upgrades & Rollouts"]',
        ),
        "Desktop deep link selects section 9",
      );
      check(
        document.querySelector(
          '[data-settings-section="10"][aria-label="Account, Security & Diagnostics"] [data-ui-keycap]',
        )?.textContent === "0",
        "Account keycap 0",
      );
    }
    checkControls(compact);
    this.results.push("Settings route, real theme, fixed read-only actions");
  }

  async desktopSearch() {
    if (this.compact) return;
    const input = document.querySelector<HTMLInputElement>('input[aria-label="Search settings"]');
    check(input, "Settings search");
    const setValue = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!;
    setValue.call(input, "rollback digest");
    input.dispatchEvent(new Event("input", { bubbles: true }));
    await until(() => hasText("Rollback retained"), "search matches Plugins");
    check(dashboard().dataset.upgradesTab === "plugins", "Local-owner Plugins not hidden");
    setValue.call(input, "");
    input.dispatchEvent(new Event("input", { bubbles: true }));
    await until(() => hasText("Test Machine A"), "search cleared");
    this.results.push("Settings search selects Plugins in local-owner mode");
  }

  async fleet() {
    selectTab("Fleet");
    await until(() => hasText("Active ACP generation"), "Fleet panel");
    checkControls(this.compact);
    const before = geometry();
    button("Copy /matrix:upgrade").click();
    await until(() => hasText("Copied"), "Fleet clipboard status");
    check(
      (await navigator.clipboard.readText()) === buildUpgradeHandoffPrompt({ kind: "fleet" }),
      "Fleet clipboard value",
    );
    check(before === geometry(), "Copy feedback caused zero geometry shift");
    const count = this.mock.overviewReads().length;
    const release = this.mock.pauseNext();
    button("Refresh upgrades").click();
    await until(() => dashboard().dataset.upgradesRead === "loading", "Refresh loading");
    check(before === geometry(), "Refresh caused zero geometry shift");
    check(hasText("Refreshing · showing previous snapshot"), "Previous snapshot marked refreshing");
    release();
    await until(() => dashboard().dataset.upgradesRead === "ready", "Refresh done");
    check(before === geometry(), "Refresh completion with same data has zero geometry shift");
    check(this.mock.overviewReads().length === count + 1, "Exactly one explicit refresh");
    check(
      this.mock.overviewReads().at(-1)?.query.endsWith("&refresh=true"),
      "Refresh bypasses Controller snapshot cache",
    );
    this.results.push("Global clipboard and unchanged-data refresh: 0px shift");
  }

  async plugins() {
    const count = this.mock.overviewReads().length;
    button(
      "Inspect Plugins",
      dashboard().querySelector('[data-upgrade-machine="machine-b"]')!,
    ).click();
    await until(() => dashboard().dataset.upgradesTab === "plugins", "Machine filter deep link");
    check(
      !dashboard().querySelector('[data-upgrade-plugin][data-machine-id="machine-a"]'),
      "Only selected Machine",
    );
    check(hasText("SDK unsupported"), "SDK block displayed");
    choose("Machine", "All Machines");
    choose("Status", "Attention only");
    await until(() => hasText("Needs reconcile"), "Fenced slot");
    check(
      !dashboard().querySelector('[data-drift-status="current"]'),
      "Attention filter hides current",
    );
    check(this.mock.overviewReads().length === count, "Tabs and filters share one read");
    checkControls(this.compact);
    this.results.push("Plugin matrix: attention-first, Machine/status filters, no extra GET");
  }

  async runtime() {
    selectTab("Runtime & Sessions");
    await until(() => hasText("Fixture trailing session"), "Trailing offer");
    check(
      hasText("When idle") && hasText("Waiting for leased workers") && hasText("Web Client Bundle"),
      "Runtime details and read-only SW status",
    );
    checkControls(this.compact);
    this.results.push("Runtime generation, leases, trailing offer, Web bundle");
  }

  async timeline() {
    selectTab("Timeline & Receipts");
    await until(() => hasText("Auth sync pending"), "Timeline auth-sync history");
    const auth = dashboard().querySelector('[data-operation-phase="authentication_pending"]');
    const row = dashboard().querySelector('[data-operation-phase="needs_attention"]');
    check(auth && row, "Both operation types");
    check(
      !auth.querySelector("button") && !auth.textContent?.includes("Needs attention"),
      "Auth sync is informational",
    );
    check(
      row.textContent?.includes("plugins.machine_receipt") &&
        row.textContent.includes("plugins.recovery_assessment"),
      "Exact recovery guidance",
    );
    const before = geometry();
    button("Copy /matrix:upgrade", row).click();
    await until(() => row.textContent?.includes("Copied"), "Row clipboard status");
    check(
      (await navigator.clipboard.readText()) ===
        buildUpgradeHandoffPrompt({ kind: "operation", row: attentionOperation }),
      "Exact operation ID prompt",
    );
    check(before === geometry(), "Row copy caused zero reflow");
    checkControls(this.compact);
    this.results.push(
      "Timeline: unresolved receipt, auth pending distinct, contextual clipboard 0px shift",
    );
  }

  async unavailable(mode: Mode, status: string) {
    this.mock.mode = mode;
    button("Refresh upgrades").click();
    await until(() => dashboard().dataset.upgradesRead === status, `HTTP state ${mode}`);
    check(
      !hasText("Test Machine A") && !dashboard().querySelector("[data-upgrade-operation]"),
      "No stale operator evidence",
    );
    checkControls(this.compact);
    this.results.push(`${mode}: ${status}, no stale evidence`);
  }

  async lifecycle() {
    this.mock.mode = "ready";
    button("Refresh upgrades").click();
    await until(() => dashboard().dataset.upgradesRead === "ready", "Explicit recovery");
    const release = this.mock.pauseNext();
    button("Refresh upgrades").click();
    await until(() => dashboard().dataset.upgradesRead === "loading", "Outstanding read");
    const read = this.mock.overviewReads().at(-1);
    this.close();
    await until(() => !document.querySelector("[data-upgrades-dashboard]"), "Dashboard unmounted");
    check(read?.signal?.aborted, "Read aborted at close");
    const count = this.mock.overviewReads().length;
    release();
    await settle();
    check(this.mock.overviewReads().length === count, "No unmounted reads");
    this.reopen();
    await until(() => hasText("Test Machine A"), "Reopen gets fresh evidence");
    for (const request of this.mock.overviewReads()) {
      check(
        request.method === "GET" &&
          /^\?compact=false&status=all&include_operations=true&operations_limit=25(&refresh=true)?$/.test(
            request.query,
          ),
        "Exact read-only HTTP request",
      );
    }
    check(
      this.mock.requests.every((request) => request.method === "GET"),
      "No HTTP mutations during the flow",
    );
    this.results.push("Close aborts outstanding read; reopen reads fresh; zero HTTP mutations");
    return { reads: this.mock.overviewReads().length, checks: this.results };
  }

  dispose() {
    flushSync(() => this.root.unmount());
    this.container.remove();
    this.mock.restore();
  }
}

/** Validated signed-IR fixture with explicit lifecycle and setup effects.
 * No authentication flow or lifecycle effect is started in the fixture. */
function lifecycleEntry() {
  const entry = managementEntryFixture();
  const { logic, ui } = entry.manifest;
  const controls = [
    ["upgrade", "upgrade_on_machine", "Upgrade"],
    ["uninstall", "request_uninstall_plan", "Uninstall"],
    ["signin", "begin_service_authentication", "Sign in"],
  ] as const;
  const buttons = controls.map(([id, capability, label]) => {
    logic.messages.push({ id, payload: {} });
    logic.effects.push({
      id,
      capability,
      request: {},
      success_message: "done",
      failure_message: "failed",
    });
    logic.reducers.push({ message: id, assignments: [], effect: id });
    return {
      component: "button" as const,
      style: "secondary" as const,
      label: { source: "literal" as const, value: label },
      emit: { message: id, payload: {} },
    };
  });
  ui.surfaces.settings = {
    component: "stack",
    direction: "column",
    gap: "sm",
    children: [
      buttons[0]!,
      buttons[1]!,
      {
        component: "text",
        variant: "caption",
        value: { source: "literal", value: "Inventory fixture details" },
      },
    ],
  };
  ui.surfaces.setup = buttons[2]!;
  return entry;
}

/** An actual mounted signed-IR empty-slot render, not just static markup
 * before the owner is committed. No effects from these fake cards fire. */
export async function verifyManualProviderControls() {
  const container = document.createElement("div");
  document.body.append(container);
  const root = createRoot(container);
  const entry = lifecycleEntry();
  const props: ProviderRowCardProps = {
    row: {
      providerId: entry.provider_id,
      latestEntry: entry,
      latestCompatibleEntry: entry,
      latestCompatibility: undefined,
      installed: undefined,
      installedEntry: undefined,
    },
    scope: "machine",
    machine: {
      id: "fixture-manual",
      display_name: "Manual Machine",
      platform: "linux",
      architecture: "x86_64",
      status: "online",
      schedulable: true,
      plugin_lifecycle: "manual",
      plugins: [],
    },
    embedded: false,
    accounts: undefined,
    errors: {},
    latestEntries: [entry],
    serviceCredentialGroups: [],
    expandedCredentialScopes: new Set(),
    authenticationForEntry: () => undefined,
    onToggleCredentialScope: () => {},
    onRunEffect: async () => {
      throw new Error("No lifecycle effect should fire");
    },
  };
  function render(card: ProviderRowCardProps) {
    flushSync(() =>
      root.render(
        <BrowserProductTheme>
          <ProviderRowCard {...card} />
        </BrowserProductTheme>,
      ),
    );
  }
  const mutationButtons = () =>
    [...container.querySelectorAll("button")].filter((action) =>
      /^(Install|Upgrade|Uninstall)/.test(action.textContent ?? ""),
    );
  try {
    render(props);
    await until(() => container.textContent?.includes("Docs"), "Committed signed empty IR");
    check(mutationButtons().length === 0, "Manual Machine has no install button");
    check(container.querySelector('[aria-label="Copy /matrix:upgrade"]'), "Manual handoff visible");
    for (const lifecycle of ["manual", "managed", undefined] as const) {
      const machine = { ...props.machine! };
      if (lifecycle === undefined) delete machine.plugin_lifecycle;
      else machine.plugin_lifecycle = lifecycle;
      render({
        ...props,
        machine,
        row: {
          ...props.row,
          installedEntry: entry,
          installed: {
            provider_id: entry.provider_id,
            provider_version: entry.provider_version,
            generation_digest: entry.artifact_digest!,
            contract_fingerprint: entry.contract_fingerprint,
            state: "active",
            active_session_leases: 1,
            replica_state: "current",
            materialization_state: "current",
          },
        },
      });
      await until(
        () => container.textContent?.includes("Inventory fixture details"),
        "Committed settings IR",
      );
      check(mutationButtons().length === 0, "No upgrade or uninstall buttons on any Machine");
    }
    render({ ...props, scope: "service", machine: undefined });
    await until(
      () =>
        [...container.querySelectorAll("button")].some(
          (action) => action.textContent === "Sign in",
        ),
      "Service setup IR",
    );
    check(
      !container.querySelector("[data-machine-upgrade-handoff]"),
      "Service authentication unaffected by Machine block",
    );
    return "Signed IR: all Machine lifecycle actions blocked; Service sign-in presentation retained";
  } finally {
    flushSync(() => root.unmount());
    container.remove();
  }
}

export async function mountUpgradesFixture(compact: boolean) {
  applyDocumentFontScale(document.documentElement, FONT_SCALE_DEFAULT, LINE_HEIGHT_DEFAULT);
  document.documentElement.style.setProperty(
    "--cowboy-desktop-size-unit",
    compact ? "16px" : "var(--matrix-ui-unit, var(--cowboy-ui-unit, 1rem))",
  );
  const fixture = new Fixture(compact);
  await fixture.mount();
  return fixture;
}
