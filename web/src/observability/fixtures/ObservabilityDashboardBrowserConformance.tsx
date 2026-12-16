/** Real Settings Shell and dashboard, with only synthetic HTTP evidence.
 * The runner grants clipboard access to a disposable loopback browser context. */
import { useState } from "react";
import { createRoot, type Root } from "react-dom/client";
import { flushSync } from "react-dom";
import { CssBaseline } from "@mui/material";
import type { ObservabilityOverview, ObservabilityWindow } from "../../api/observabilityApi";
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
import {
  anomaliesFixture,
  incompleteRow,
  OBSERVED_AT,
  overviewFixture,
} from "./observabilityFixture";

type EvidenceMode = "complete" | "incomplete" | "truncated" | "disabled" | "forbidden";
type Requested = {
  path: string;
  query: URLSearchParams;
  method: string;
  signal: AbortSignal | undefined;
};

function check(condition: unknown, message: string): asserts condition {
  if (!condition) throw new Error(message);
}

async function until(predicate: () => unknown, description: string) {
  for (let i = 0; i < 250; i++) {
    if (predicate()) return;
    await new Promise((resolve) => setTimeout(resolve, 20));
  }
  throw new Error(`Timed out: ${description}`);
}

const settle = () => new Promise((resolve) => setTimeout(resolve, 150));
const OVERVIEW = "/api/observability/overview";
const ANOMALIES = "/api/observability/ui-anomalies";

function projectedOverview(query: URLSearchParams, mode: EvidenceMode): ObservabilityOverview {
  const window = query.get("window") as ObservabilityWindow;
  const report = overviewFixture(window);
  if (mode === "incomplete" || mode === "truncated") {
    report.slo_rows.push(incompleteRow);
    report.coverage_status = "incomplete";
    report.local_query_complete = false;
    report.issues = ["scan_time_budget_exhausted"];
    report.truncated = mode === "truncated";
  }
  if (mode === "disabled") report.pilot = { enabled: false, scope: "off" };
  report.slo_rows = report.slo_rows.filter(
    (row) =>
      (query.get("surface") === "all" || query.get("surface") === row.surface) &&
      (query.get("engine") === "all" || query.get("engine") === row.engine),
  );
  if (report.slo_rows.length === 0) report.coverage_status = "no_data";
  return report;
}

class MockReads {
  readonly requests: Requested[] = [];
  readonly unexpected: string[] = [];
  mode: EvidenceMode = "complete";
  denyAnomalies = false;
  private paused: { path: string; release: Promise<void> } | null = null;
  private readonly original = globalThis.fetch;

  install() {
    globalThis.fetch = async (input, init) => {
      const url = new URL(input instanceof Request ? input.url : String(input), location.origin);
      const method = init?.method ?? (input instanceof Request ? input.method : "GET");
      const path = url.pathname;
      this.requests.push({
        path,
        query: url.searchParams,
        method,
        signal: init?.signal ?? undefined,
      });
      if (method !== "GET") {
        this.unexpected.push(`${method} ${path}`);
        return new Response("No writes in this fixture", { status: 405 });
      }
      const response = this.answer(path, url.searchParams);
      if (this.paused?.path === path) {
        const pause = this.paused;
        this.paused = null;
        // Deliberately allow a stale completion even if the caller aborts.
        await pause.release;
      }
      return response;
    };
  }

  restore() {
    globalThis.fetch = this.original;
  }

  pauseNext(path: string) {
    let release!: () => void;
    const promise = new Promise<void>((resolve) => {
      release = resolve;
    });
    this.paused = { path, release: promise };
    return release;
  }

  count(path: string) {
    return this.requests.filter((request) => request.path === path).length;
  }

  last(path: string) {
    return this.requests.findLast((request) => request.path === path);
  }

  private answer(path: string, query: URLSearchParams): Response {
    switch (path) {
      case OVERVIEW:
        if (this.mode === "forbidden") return new Response("Operator only", { status: 403 });
        return Response.json(projectedOverview(query, this.mode));
      case ANOMALIES: {
        if (this.denyAnomalies) return new Response("Operator only", { status: 403 });
        const report = anomaliesFixture(query.get("window") as ObservabilityWindow);
        report.items = report.items.filter(
          (row) =>
            (!query.has("domain") || query.get("domain") === row.domain) &&
            (!query.has("level") || query.get("level") === row.level),
        );
        return Response.json(report);
      }
      case "/api/logs":
        return Response.json({
          next_cursor: null,
          items: [
            {
              id: "log-fixture",
              occurred_at_ms: OBSERVED_AT - 60_000,
              kind: "session_error",
              severity: "error",
              state: "active",
              title: "A diagnostic log from a synthetic Controller",
              summary: "A retained, read-only diagnostic log.",
              session_ref: "sess-fixture123",
              provider: null,
              agent: null,
              model: null,
              classification: "fixture",
            },
          ],
        });
      case "/api/auth/status":
        return Response.json({
          registration: { enabled: false, accepts_registration: false, mode: "disabled" },
          providers: [],
          host_plugins: [],
          me: {
            account: "Observability fixture",
            user_id: "observability-fixture",
            role: "owner",
            auth_enabled: false,
          },
        });
      case "/api/provider-accounts":
        return Response.json({
          dataset: { dataset_id: "observability-dataset", user_id: "observability-fixture" },
          registry: { revision: 1, accounts: [], defaults: {} },
          session_admission: "not_enabled",
        });
      case "/api/sync/dataset":
        return Response.json({
          schema: "dravengarden.cowboy.product-sync-dataset/v1",
          dataset_id: `dataset-${"a".repeat(64)}`,
          user_id: "observability-fixture",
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
      default:
        this.unexpected.push(`GET ${path}`);
        return new Response("Unexpected fixture request", { status: 404 });
    }
  }
}

function dashboard(): HTMLElement {
  const element = document.querySelector<HTMLElement>("[data-observability-dashboard]");
  check(element, "Dashboard is mounted");
  return element;
}

function button(label: string, scope: ParentNode = dashboard()): HTMLButtonElement {
  const element = [...scope.querySelectorAll<HTMLButtonElement>("button")].find(
    (item) => item.getAttribute("aria-label") === label || item.textContent?.trim() === label,
  );
  check(element, `Button not found: ${label}`);
  check(!element.disabled, `Button disabled: ${label}`);
  return element;
}

function group(label: string): HTMLElement {
  const element = dashboard().querySelector<HTMLElement>(`[role="group"][aria-label="${label}"]`);
  check(element, `Filter group not found: ${label}`);
  return element;
}

function choose(label: string, option: string) {
  button(option, group(label)).click();
}

function tab(label: string) {
  button(label).click();
}

function hasText(text: string): boolean {
  return !!document.querySelector("[data-observability-dashboard]")?.textContent?.includes(text);
}

function noMutationOrOverflow() {
  const root = dashboard();
  check(
    !root.querySelector(
      "form, input[type=checkbox], [role=switch], [contenteditable=true], button[type=submit]",
    ),
    "No mutation form or switch in the dashboard",
  );
  for (const action of root.querySelectorAll("button")) {
    const label = action.getAttribute("aria-label") ?? action.textContent ?? "";
    check(
      !/^(Reset|Clear|Recover|Configure|Delete|Enable|Disable|Save)\b/i.test(label),
      `Unexpected mutation action: ${label}`,
    );
  }
  for (const element of [
    root,
    ...root.querySelectorAll<HTMLElement>(
      "[role=tabpanel], [role=table], [role=row], [role=cell], [role=group], [role=tablist], ul, li, .MuiStack-root, [data-capacity-metric]",
    ),
  ]) {
    if (element.clientWidth === 0) continue;
    check(
      element.scrollWidth <= element.clientWidth + 1,
      `Horizontal overflow: ${element.getAttribute("role") ?? element.tagName} ${element.clientWidth}/${element.scrollWidth} ${element.textContent?.slice(0, 100)}`,
    );
  }
  const scroller = root.closest<HTMLElement>("[data-settings-scroll], [data-scroll-edges]");
  if (scroller)
    check(
      scroller.scrollWidth <= scroller.clientWidth + 1,
      "Settings reader has no horizontal overflow",
    );
  const bounds = root.getBoundingClientRect();
  check(bounds.left >= -1 && bounds.right <= innerWidth + 1, "Dashboard fits the viewport");
  check(document.documentElement.scrollWidth <= innerWidth + 1, "No horizontal viewport overflow");
}

async function verifyClipboard(scope: ParentNode, expected: string) {
  button("Copy /matrix:perf", scope).click();
  await until(() => hasText("Copied"), "clipboard receipt");
  check(
    (await navigator.clipboard.readText()) === expected,
    "Clipboard prompt matches exact MCP envelope and row metadata",
  );
}

const EXPECTED_WARN =
  '/matrix:perf Investigate session.switch (milestone=first_screen, surface=desktop, engine=blink, platform=web, build=cowboy-v1797768000, source=replica, outcome=completed, window=24h): status=warn, p95_upper=125ms, samples=42, coverage=97%. Read diagnostics.observability_overview({ query: { window: "24h" } }).';
const EXPECTED_ANOMALY =
  '/matrix:perf Investigate UI anomaly transcript.viewport_restore.timeout (domain=transcript, surface=desktop, build=cowboy-v1797768000, level=warning, ts_ms=1797767999000, trace_id=s:sess-fixture123). Read diagnostics.ui_anomalies({ query: { window: "24h", trace_id: "s:sess-fixture123" } }).';
const EXPECTED_INCIDENT =
  '/matrix:perf Investigate runtime incident worker_exit (severity=critical, state=active, occurred_at_ms=1797767997500, session_id=sess-fixture123, trace_id=s:sess-fixture123, window=24h). Read diagnostics.observability_overview({ query: { window: "24h" } }) and diagnostics.incidents({ query: {} }).';

class DashboardFixture {
  private readonly mock = new MockReads();
  private readonly container = document.createElement("div");
  private readonly root: Root;
  private reopen: (tab: ControlCenterTab) => void = () => {};
  private closeSettings: () => void = () => {};
  readonly results: string[] = [];

  constructor(private readonly compact: boolean) {
    this.mock.install();
    document.body.append(this.container);
    this.root = createRoot(this.container);
  }

  async mount() {
    const fixture = this;
    function Settings() {
      const [open, setOpen] = useState(true);
      const [initialTab, setInitialTab] = useState<ControlCenterTab>(
        fixture.compact ? "settings" : "logs",
      );
      fixture.reopen = (next) => {
        setInitialTab(next);
        setOpen(true);
      };
      fixture.closeSettings = () => setOpen(false);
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
    const compact = this.compact;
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
        () => document.querySelector('[data-mobile-settings-route="observability"]'),
        "mobile Settings index",
      );
      check(
        this.mock.count(OVERVIEW) === 0 && this.mock.count(ANOMALIES) === 0,
        "No observability reads from the Settings index",
      );
      check(
        !document.querySelector('[data-mobile-settings-route="logs"]'),
        "No duplicate Logs entry",
      );
      document
        .querySelector<HTMLButtonElement>('[data-mobile-settings-route="observability"]')!
        .click();
      await until(() => hasText("Passing SLOs"), "mobile observability route");
      check(
        document.querySelector(
          '[data-mobile-settings-navigation] [title="Observability & Performance"]',
        ),
        "Mobile detail title",
      );
      const footer = document.querySelector<HTMLElement>("[data-mobile-settings-navigation]")!;
      const title = footer.querySelector<HTMLElement>('[title="Observability & Performance"]')!;
      check(
        footer.scrollWidth <= footer.clientWidth && title.scrollWidth <= title.clientWidth,
        "Long title fits Mobile Settings navigation",
      );
      this.results.push("mobile index opens the canonical route without background reads");
    } else {
      await until(
        () => hasText("A retained, read-only diagnostic log."),
        "legacy Desktop logs deep link",
      );
      check(
        document.querySelector('[aria-current="page"][aria-label="Observability & Performance"]'),
        "Legacy logs deep link selects the v4 Settings IA",
      );
      check(
        document.querySelector(
          '[data-settings-section="10"][aria-label="Account, Security & Diagnostics"]',
        ),
        "Account section retained after observability",
      );
      this.results.push("Desktop legacy logs opens Observability & Performance");
    }
    await settle();
  }

  async desktopSearch() {
    if (this.compact) return;
    const input = document.querySelector<HTMLInputElement>('input[aria-label="Search settings"]');
    check(input, "Settings search available");
    const setValue = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!;
    setValue.call(input, "Clio rotation");
    input.dispatchEvent(new Event("input", { bubbles: true }));
    await until(() => hasText("Client storage · this device"), "search opens Storage & Health");
    check(
      dashboard().dataset.observabilityTab === "storage",
      "Search opens matching dashboard tab",
    );
    setValue.call(input, "usage logs");
    input.dispatchEvent(new Event("input", { bubbles: true }));
    await until(() => hasText("A retained, read-only diagnostic log."), "search opens Logs");
    setValue.call(input, "");
    input.dispatchEvent(new Event("input", { bubbles: true }));
    await settle();
    this.results.push("Desktop Settings search opens the matching observability tab");
  }

  async performance() {
    tab("Performance");
    await until(() => hasText("Passing SLOs"), "performance summary");
    check(dashboard().querySelectorAll("[role=tab]").length === 4, "Exactly four tabs");
    check(dashboard().querySelectorAll("[data-slo-status]").length === 5, "Bounded SLO table");
    for (const status of ["pass", "warn", "breach", "insufficient_samples", "observed"])
      check(dashboard().querySelector(`[data-slo-status="${status}"]`), `Missing ${status} SLO`);
    check(hasText("750 ms") && hasText("97%"), "Reported p95 and coverage");
    check(
      dashboard().querySelector('svg[role=img][aria-label^="p95 upper bounds"]'),
      "Accessible SVG trend",
    );
    noMutationOrOverflow();
    await verifyClipboard(dashboard().querySelector('[data-slo-status="warn"]')!, EXPECTED_WARN);
    check(this.mock.count(ANOMALIES) === 0, "No anomaly read on Performance");
    this.results.push("performance: cohorts, p95, sparkline, clipboard, no overflow or mutation");
  }

  async performanceFilters() {
    const release = this.mock.pauseNext(OVERVIEW);
    const prior = this.mock.count(OVERVIEW);
    choose("Surface", "Desktop");
    await until(() => this.mock.count(OVERVIEW) > prior, "pending population filter");
    check(
      group("Engine").querySelectorAll("button").length === 5,
      "Engine filters remain available during a read",
    );
    check(!dashboard().querySelector("[data-slo-status]"), "Old cohorts hidden while filtering");
    release();
    await until(() => hasText("4 shown cohorts"), "desktop population filter");
    check(
      this.mock.last(OVERVIEW)?.query.get("surface") === "desktop",
      "Surface reaches the Controller",
    );
    choose("Engine", "WebKit");
    await until(() => hasText("No SLO evidence"), "empty engine filter");
    check(
      this.mock.last(OVERVIEW)?.query.get("engine") === "webkit",
      "Engine reaches the Controller",
    );
    choose("Surface", "All");
    await until(() => hasText("1 shown cohorts"), "mobile WebKit cohort");
    check(
      !dashboard().querySelector('[data-slo-status="pass"]'),
      "Observed population is not a pass",
    );
    choose("Engine", "All");
    await until(() => hasText("5 shown cohorts"), "all cohorts");
    check(this.mock.last(OVERVIEW)?.query.get("include_trends") === "true", "Trends requested");
    this.results.push(
      "surface/engine filters query the backend and preserve observed/no-data states",
    );
  }

  async anomalies() {
    tab("Bugs & Anomalies");
    await until(() => hasText("Viewport restore exceeded its deadline."), "anomaly list");
    check(group("Domain").querySelectorAll("button").length === 8, "Six domains, all, incidents");
    check(
      hasText("Retention-limited UI evidence") && hasText("active.prev.jsonl"),
      "Retention/degraded-layout notice",
    );
    check(this.mock.last(ANOMALIES)?.query.get("limit") === "50", "Bounded anomaly response");
    noMutationOrOverflow();
    await verifyClipboard(
      dashboard().querySelector('[aria-label="Recent UI anomalies"] li')!,
      EXPECTED_ANOMALY,
    );
    const transcript = [...group("Domain").querySelectorAll("button")].find((entry) =>
      entry.textContent?.startsWith("transcript ·"),
    );
    check(transcript, "Transcript rollup");
    transcript.click();
    await until(() => hasText("1 recent UI anomalies shown"), "domain filter");
    check(this.mock.last(ANOMALIES)?.query.get("domain") === "transcript", "Server domain filter");
    choose("Severity", "error");
    await until(() => hasText("No matching anomalies"), "severity filter");
    check(this.mock.last(ANOMALIES)?.query.get("level") === "error", "Server level filter");
    choose("Severity", "All");
    const all = [...group("Domain").querySelectorAll("button")].find((entry) =>
      entry.textContent?.startsWith("All ·"),
    );
    check(all, "All domain rollup");
    all.click();
    await until(() => hasText("2 recent UI anomalies shown"), "all anomalies");
    this.results.push("anomalies: six domains, severity, retention, trace, exact clipboard");
  }

  async incidents() {
    const prior = this.mock.count(ANOMALIES);
    button("Runtime incidents · 1 shown", group("Domain")).click();
    await until(() => hasText("Worker exited unexpectedly."), "runtime incidents");
    check(this.mock.count(ANOMALIES) === prior, "Runtime incident tab uses overview only");
    noMutationOrOverflow();
    await verifyClipboard(
      dashboard().querySelector('[aria-label="Runtime incidents"] li')!,
      EXPECTED_INCIDENT,
    );
    choose("Severity", "warning");
    await until(() => hasText("No matching runtime incidents"), "incident severity filter");
    choose("Severity", "All");
    await until(() => hasText("Worker exited unexpectedly."), "incident all filter");
    this.results.push("runtime incidents: bounded list, severity and exact clipboard");
  }

  async logs() {
    tab("Logs");
    await until(() => hasText("A retained, read-only diagnostic log."), "Logs viewer");
    check(
      hasText("Diagnostic logs") && hasText("own time range"),
      "Existing read-only logs embedded",
    );
    noMutationOrOverflow();
    this.results.push("logs: existing viewer, read-only and no overflow");
  }

  async storage() {
    tab("Storage & Health");
    await until(() => hasText("Local entries"), "client storage measurements");
    for (const label of [
      "3.0 MB",
      "16.0 MB",
      "Evicted segments",
      "Dropped",
      "Maintenance failures",
      "42.0 MB",
      "Daemon RSS",
      "Cgroup memory",
      "Observability settings and remediation are managed by AI via /matrix:perf and Matrix CLI/MCP.",
    ]) {
      check(hasText(label), `Storage evidence: ${label}`);
    }
    check(
      !dashboard().querySelector("[role=tabpanel] button"),
      "No Storage & Health mutation controls",
    );
    noMutationOrOverflow();
    this.results.push(
      "storage: measured caps/counters/runtime/client data, zero mutation controls",
    );
  }

  async partialAndDenied() {
    tab("Performance");
    for (const mode of ["incomplete", "truncated", "disabled"] as const) {
      this.mock.mode = mode;
      button("Refresh observability").click();
      await until(
        () =>
          hasText(
            mode === "disabled"
              ? "Performance pilot disabled"
              : mode === "truncated"
                ? "Truncated evidence"
                : "Incomplete evidence",
          ),
        mode,
      );
      check(
        this.mock.last(OVERVIEW)?.query.get("refresh") === "true",
        "Explicit refresh parameter",
      );
      check(
        !dashboard().querySelector('[data-slo-status="pass"], [data-ui-status-badge="success"]'),
        "Partial/disabled report never green",
      );
      check(hasText("No complete verdict"), "Honest passing KPI");
      noMutationOrOverflow();
    }
    this.mock.mode = "forbidden";
    button("Refresh observability").click();
    await until(() => hasText("Operator-only observability"), "overview 403");
    const anomalies = this.mock.count(ANOMALIES);
    const logs = this.mock.count("/api/logs");
    for (const label of ["Bugs & Anomalies", "Logs", "Storage & Health", "Performance"]) {
      tab(label);
      await settle();
      check(
        hasText("Operator-only observability") &&
          !hasText("Passing SLOs") &&
          !hasText("Database bytes"),
        "403 applies across tabs",
      );
      noMutationOrOverflow();
    }
    check(
      this.mock.count(ANOMALIES) === anomalies && this.mock.count("/api/logs") === logs,
      "403 prevents nested operator reads",
    );
    this.results.push(
      "incomplete/truncated/disabled and overview 403: no green pass or leaked evidence",
    );
  }

  async anomalyDenialAndRaces() {
    this.mock.mode = "complete";
    button("Refresh observability").click();
    await until(() => hasText("Passing SLOs"), "access restored");
    const resume = this.mock.pauseNext(OVERVIEW);
    choose("Evidence window", "1h");
    await until(() => this.mock.last(OVERVIEW)?.query.get("window") === "1h", "in-flight overview");
    const old = this.mock.last(OVERVIEW);
    choose("Evidence window", "7d");
    await until(() => hasText("Passing SLOs"), "replacement overview");
    check(old?.signal?.aborted, "Stale overview request aborted");
    resume();
    await settle();
    check(
      button("7d", group("Evidence window")).getAttribute("aria-pressed") === "true",
      "Late response cannot replace newer selection",
    );
    const pending = this.mock.pauseNext(ANOMALIES);
    tab("Bugs & Anomalies");
    await until(
      () => dashboard().querySelector('[role="group"][aria-label="Domain"]'),
      "anomaly filters",
    );
    // The previous domain selection can be incidents; return to all.
    const all = [...group("Domain").querySelectorAll("button")].find((entry) =>
      entry.textContent?.startsWith("All ·"),
    );
    check(all, "All anomaly selector");
    all.click();
    await until(
      () => this.mock.last(ANOMALIES)?.query.get("window") === "7d",
      "in-flight anomaly read",
    );
    const oldAnomalies = this.mock.last(ANOMALIES);
    tab("Performance");
    await until(() => oldAnomalies?.signal?.aborted, "anomaly abort on tab exit");
    pending();
    this.mock.denyAnomalies = true;
    tab("Bugs & Anomalies");
    await until(() => hasText("Operator-only observability"), "anomaly 403");
    const logsCount = this.mock.count("/api/logs");
    tab("Logs");
    await settle();
    check(
      hasText("Operator-only observability") && this.mock.count("/api/logs") === logsCount,
      "Anomaly 403 invalidates all operator data",
    );
    this.mock.denyAnomalies = false;
    tab("Performance");
    button("Refresh observability").click();
    await until(() => hasText("Passing SLOs"), "recovered operator access");
    this.results.push(
      "query replacement, late completion, tab exit and anomaly 403 are cancellation-safe",
    );
  }

  async lifecycle() {
    const release = this.mock.pauseNext(OVERVIEW);
    const prior = this.mock.count(OVERVIEW);
    button("Refresh observability").click();
    await until(
      () =>
        this.mock.count(OVERVIEW) > prior &&
        this.mock.last(OVERVIEW)?.query.get("refresh") === "true",
      "pending refresh",
    );
    const inflight = this.mock.last(OVERVIEW);
    // Closing detaches the controller even when the touch sheet is animating.
    this.closeSettings();
    await until(
      () => inflight?.signal?.aborted && !document.querySelector("[data-observability-dashboard]"),
      "abort on settings close",
    );
    release();
    const count = this.mock.count(OVERVIEW) + this.mock.count(ANOMALIES);
    await new Promise((resolve) => setTimeout(resolve, 500));
    check(
      this.mock.count(OVERVIEW) + this.mock.count(ANOMALIES) === count,
      "No closed dashboard reads",
    );
    this.reopen("logs");
    await until(() => hasText("A retained, read-only diagnostic log."), "legacy Logs entry");
    check(dashboard().dataset.observabilityTab === "logs", "Legacy route opens Logs tab");
    noMutationOrOverflow();
    if (this.compact) {
      button("Back to Settings from Logs", document).click();
      await until(
        () => document.querySelector('[data-mobile-settings-route="observability"]'),
        "legacy route returns to index",
      );
      const reads = this.mock.count(OVERVIEW) + this.mock.count(ANOMALIES);
      await settle();
      check(
        this.mock.count(OVERVIEW) + this.mock.count(ANOMALIES) === reads,
        "No background reads on Settings index",
      );
    }
    check(this.mock.unexpected.length === 0, `Unexpected HTTP: ${this.mock.unexpected.join(", ")}`);
    check(
      this.mock.requests.every((request) => request.method === "GET"),
      "Only GET requests",
    );
    this.results.push(
      "close aborts reads, no background activity, legacy Logs opens canonical dashboard",
    );
    return {
      checks: this.results,
      requests: {
        overview: this.mock.count(OVERVIEW),
        anomalies: this.mock.count(ANOMALIES),
        logs: this.mock.count("/api/logs"),
        mutations: this.mock.requests.filter((request) => request.method !== "GET").length,
      },
    };
  }

  dispose() {
    flushSync(() => this.root.unmount());
    this.container.remove();
    this.mock.restore();
  }
}

export async function mountObservabilityFixture(compact: boolean) {
  check(
    innerWidth === (compact ? 390 : 1280) && innerHeight === (compact ? 844 : 900),
    "Exact acceptance viewport",
  );
  applyDocumentFontScale(document.documentElement, FONT_SCALE_DEFAULT, LINE_HEIGHT_DEFAULT);
  document.documentElement.style.setProperty(
    "--cowboy-desktop-size-unit",
    compact ? "16px" : "var(--matrix-ui-unit, var(--cowboy-ui-unit, 1rem))",
  );
  const fixture = new DashboardFixture(compact);
  await fixture.mount();
  return fixture;
}
