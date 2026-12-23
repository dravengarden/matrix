/** The real Evals workspace in the real product theme, against the synthetic
 * §5 Controller. The runner grants clipboard access to a disposable loopback
 * browser context and runs it at Desktop and iPhone sizes in light and dark. */
import { CssBaseline } from "@mui/material";
import { flushSync } from "react-dom";
import { createRoot, type Root } from "react-dom/client";
import { BrowserProductTheme } from "../../browserProductTheme";
import {
  applyDocumentFontScale,
  FONT_SCALE_DEFAULT,
  LINE_HEIGHT_DEFAULT,
} from "../../readingSettings";
import { SurfaceScope } from "../../surface/SurfaceProfile";
import { decodeEvalsState, DEFAULT_EVALS_STATE } from "../deepLink";
import EvalsWorkspaceHost from "../EvalsWorkspaceHost";
import { evalsFixtureAnswer } from "./evalsFixture";

function check(condition: unknown, message: string): asserts condition {
  if (!condition) throw new Error(message);
}

async function until(predicate: () => unknown, description: string) {
  for (let i = 0; i < 300; i++) {
    if (predicate()) return;
    await new Promise((resolve) => setTimeout(resolve, 20));
  }
  throw new Error(`Timed out: ${description}`);
}

const settle = () => new Promise((resolve) => setTimeout(resolve, 120));
const text = () => document.body.innerText;
const hasText = (value: string) => text().includes(value);
const q = <T extends Element = HTMLElement>(selector: string) =>
  document.querySelector<T>(selector);

function button(label: string): HTMLElement {
  const found = [...document.querySelectorAll<HTMLElement>("button,[role=tab],[role=button]")].find(
    (element) =>
      element.getAttribute("aria-label") === label || element.textContent?.trim() === label,
  );
  check(found, `Button ${label}`);
  return found;
}

function pill(group: string, label: string): HTMLElement {
  const container = q(`[role="group"][aria-label="${group}"]`);
  check(container, `Pill group ${group}`);
  const found = [...container.querySelectorAll<HTMLElement>("button")].find(
    (b) => b.textContent?.trim() === label,
  );
  check(found, `Pill ${group} › ${label}`);
  return found;
}

function noOverflow(where: string) {
  const root = document.scrollingElement!;
  check(
    root.scrollWidth <= innerWidth + 1,
    `No page-level horizontal overflow (${where}): ${root.scrollWidth} > ${innerWidth}`,
  );
}

class MockEvals {
  readonly requests: { path: string; query: URLSearchParams; method: string }[] = [];
  readonly unexpected: string[] = [];
  mode: "monitor" | "off" = "monitor";
  omitted = false;
  busyOnce = false;
  private readonly original = globalThis.fetch;

  install() {
    globalThis.fetch = async (input, init) => {
      const url = new URL(input instanceof Request ? input.url : String(input), location.origin);
      const method = init?.method ?? "GET";
      this.requests.push({ path: url.pathname, query: url.searchParams, method });
      if (method !== "GET") {
        this.unexpected.push(`${method} ${url.pathname}`);
        return new Response("Read-only fixture", { status: 405 });
      }
      if (this.busyOnce && url.pathname === "/api/evals/overview") {
        this.busyOnce = false;
        return Response.json({ error: "busy" }, { status: 429, headers: { "Retry-After": "1" } });
      }
      const answer = evalsFixtureAnswer(url.pathname, url.searchParams, {
        mode: this.mode,
        omitted: this.omitted,
      });
      if (!answer) {
        this.unexpected.push(`GET ${url.pathname}`);
        return new Response("Unexpected fixture request", { status: 404 });
      }
      return Response.json(answer.body, { status: answer.status });
    };
  }

  restore() {
    globalThis.fetch = this.original;
  }

  last(path: string) {
    return this.requests.findLast((request) => request.path === `/api/evals/${path}`);
  }

  count(path: string) {
    return this.requests.filter((request) => request.path === `/api/evals/${path}`).length;
  }
}

class EvalsFixture {
  private readonly mock = new MockEvals();
  private readonly container = document.createElement("div");
  private readonly root: Root;
  readonly results: string[] = [];

  constructor(private readonly compact: boolean) {
    this.mock.install();
    document.body.append(this.container);
    this.root = createRoot(this.container);
  }

  mount() {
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
            <div
              style={{
                height: "100vh",
                display: "flex",
                flexDirection: "column",
                padding: compact ? 12 : 0,
              }}
            >
              <EvalsWorkspaceHost compact={compact} initial={DEFAULT_EVALS_STATE} />
            </div>
          </BrowserProductTheme>
        </SurfaceScope>,
      ),
    );
  }

  async scorecard() {
    await until(
      () => q('[data-evals-frame="scorecard-cache"] [aria-label^="Open "]'),
      "scorecard rows",
    );
    check(hasText("No CI: read budget exhausted"), "null-CI reason in the scorecard");
    check(hasText("No CI: too few sessions"), "insufficient units reason");
    check(hasText("No comparison: read budget exhausted"), "Δ unavailable reason");
    check(document.querySelectorAll("[data-evals-sparkline]").length >= 5, "sparklines");
    check(hasText("observational"), "observational label");
    check(hasText("Window expanded to whole UTC buckets"), "aligned window bounds");
    check(
      !/\b(pass|fail|regress|improv)/i.test(q("[data-evals-section]")!.textContent ?? ""),
      "no verdict words",
    );
    pill("Window", "28d").click();
    await until(() => this.mock.last("overview")?.query.get("window") === "28d", "window re-read");
    pill("session origin", "interactive").click();
    await until(
      () => this.mock.last("overview")?.query.get("session_origin") === "interactive",
      "filter re-read",
    );
    noOverflow("scorecard");
    this.results.push(
      "scorecard renders null CI, Δ reasons, sparklines and observational labels; pills re-read",
    );
  }

  async frameActions() {
    const query = q<HTMLDetailsElement>(
      '[data-evals-frame="scorecard-cache"] [data-evals-disclosure="query"]',
    );
    check(query, "Query disclosure");
    query.querySelector("summary")!.click();
    await settle();
    const json = JSON.parse(query.querySelector("[data-evals-query-json]")!.textContent!);
    check(
      json.read === "evals.overview" &&
        typeof json.as_of_ms === "number" &&
        json.resolved_query.window,
      "resolved query JSON",
    );
    button("Copy MCP read for Cache").click();
    await until(() => hasText("MCP read copied"), "MCP copy feedback");
    const snippet = await navigator.clipboard.readText();
    check(
      snippet.startsWith("matrix.control.read('evals.overview', ") &&
        snippet.includes('"detail":"compact"'),
      `MCP snippet ${snippet}`,
    );
    button("Copy link to Cache").click();
    await until(() => hasText("Link copied"), "link copy feedback");
    const link = new URL(await navigator.clipboard.readText());
    const state = decodeEvalsState(link.searchParams.get("evals")!);
    check(
      state?.chart === "scorecard-cache" && state.window === "28d",
      "deep link carries chart and window",
    );
    check(
      q('[data-evals-frame="scorecard-cache"] button[aria-label="Export Cache as CSV"]'),
      "CSV export on tables",
    );
    this.results.push("Query disclosure, Copy MCP read, Copy link and CSV are present and correct");
  }

  async explorer() {
    button("Open Cache hit ratio in the Metric explorer").click();
    await until(
      () => q('[data-evals-frame="series"] [data-evals-partial-bucket]'),
      "series with partial bucket",
    );
    check(q('[data-evals-frame="series"] [data-evals-ci-band]'), "CI band");
    check(this.mock.last("metric")?.query.get("detail") === "full", "Web reads full detail");
    await until(() => q("[data-evals-drilldown-row]"), "drilldown");
    await until(() => hasText("Exemplar sessions") && hasText("sess-k9m2p4vt"), "exemplars");
    check(q('[data-evals-frame="control"]'), "control chart frame");
    pill("Split by", "provider").click();
    await until(
      () => document.querySelectorAll("[data-evals-stratum]").length === 4,
      "small multiples",
    );
    check(hasText("Omitted from this response: 3 strata."), "omitted strata");
    pill("Scale", "Shared y-scale").click();
    await until(() => q('[data-evals-shared-y="false"]'), "independent scales");
    pill("Mode", "Two windows").click();
    await until(
      () => this.mock.last("compare") && hasText("Difference (A − B)"),
      "compare windows",
    );
    pill("Metric", "Tool latency p95").click();
    await until(() => q('[data-evals-frame="distribution"] svg'), "distribution for quantile");
    noOverflow("explorer");
    this.results.push(
      "explorer: band, partial bucket, small multiples, compare, drilldown, exemplars, distribution",
    );
  }

  async health() {
    button("Data health").click();
    await until(() => hasText("unknown family: legacy_call"), "rejected pack");
    check(
      hasText("source_decode") && hasText("Backfill pending days"),
      "projector errors and backfill",
    );
    noOverflow("health");
    this.results.push("data health lists lanes, projectors, coverage, registry and schemas");
  }

  async partialAndBusy() {
    button("Scorecard").click();
    this.mock.omitted = true;
    this.mock.busyOnce = true;
    button("Refresh Evals").click();
    await until(() => q('[data-evals-read-status="retrying"]'), "429 retry state");
    await until(
      () => q("[data-evals-omitted]") && hasText("1 metrics"),
      "omitted notice after retry",
    );
    this.mock.omitted = false;
    this.results.push("429 retries after Retry-After; omitted counts are shown");
  }

  async evalsOff() {
    this.mock.mode = "off";
    button("Refresh Evals").click();
    await until(() => q('[data-evals-hidden="true"]') && hasText("Evals is off"), "evals off");
    const reads = this.mock.requests.length;
    await settle();
    check(this.mock.requests.length === reads, "No reads while off");
    check(this.mock.unexpected.length === 0, `Unexpected HTTP: ${this.mock.unexpected.join(", ")}`);
    check(
      this.mock.requests.every((r) => r.method === "GET"),
      "Only GET requests",
    );
    this.results.push("evals_off hides the workspace; only GETs were sent");
    return {
      checks: this.results,
      reads: Object.fromEntries(
        ["health", "registry", "overview", "metric", "compare", "drilldown", "exemplars"].map(
          (name) => [name, this.mock.count(name)],
        ),
      ),
    };
  }

  dispose() {
    flushSync(() => this.root.unmount());
    this.container.remove();
    this.mock.restore();
  }
}

export async function mountEvalsFixture(compact: boolean) {
  check(innerWidth === (compact ? 390 : 1280), "Exact acceptance viewport");
  applyDocumentFontScale(document.documentElement, FONT_SCALE_DEFAULT, LINE_HEIGHT_DEFAULT);
  const fixture = new EvalsFixture(compact);
  fixture.mount();
  return fixture;
}
