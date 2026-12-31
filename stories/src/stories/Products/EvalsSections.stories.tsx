import React, { useState } from "react";
import { Box } from "@mui/material";
import { waitFor } from "@construct/react/testing";
import { check } from "../../runtime/check";
import preview from "../../../.construct/preview";
import type { FrameActions } from "@cowboy/web/evals/ChartFrame";
import { DataHealthSection } from "@cowboy/web/evals/DataHealthSection";
import { DEFAULT_EVALS_STATE, type EvalsViewState } from "@cowboy/web/evals/deepLink";
import EvalsWorkspaceHost from "@cowboy/web/evals/EvalsWorkspaceHost";
import { MetricExplorerSection } from "@cowboy/web/evals/MetricExplorerSection";
import { ScorecardSection } from "@cowboy/web/evals/ScorecardSection";
import {
  compareFixture,
  drilldownFixture,
  exemplarsFixture,
  healthFixture,
  metricFixture,
  overviewFixture,
  registryFixture,
} from "@cowboy/web/evals/fixtures/evalsFixture";

const frame: FrameActions = {
  copyLink: () => {},
  copyMcp: () => {},
  exportCsv: () => {},
  feedback: null,
};
const ready = <T,>(data: T) => ({ status: "ready" as const, data });
const noop = () => {};

function Page({ children }: { children: React.ReactNode }) {
  return <Box sx={{ p: 3, bgcolor: "background.default", minHeight: "100vh" }}>{children}</Box>;
}

function Scorecard({ omitted = false, compact = false }: { omitted?: boolean; compact?: boolean }) {
  const [window, setWindow] = useState<EvalsViewState["window"]>("7d");
  return (
    <Page>
      <ScorecardSection
        overview={ready(overviewFixture(window, omitted ? "omitted" : "complete"))}
        query={{ window, include: "sparkline", detail: "full" }}
        strata={registryFixture().strata as React.ComponentProps<typeof ScorecardSection>["strata"]}
        window={window}
        filters={{ session_origin: ["interactive"] }}
        compact={compact}
        frame={frame}
        onWindow={setWindow}
        onToggleFilter={noop}
        onOpenMetric={noop}
      />
    </Page>
  );
}

function Explorer({ metric, by = null }: { metric: string; by?: string | null }) {
  const params = new URLSearchParams({ metric, window: "28d", ...(by ? { by } : {}) });
  const data = metricFixture(params);
  const state: EvalsViewState = {
    ...DEFAULT_EVALS_STATE,
    section: "explorer",
    window: "28d",
    metric,
    by,
    compare: { mode: "windows", a_window: "7d", b_window: "28d" },
  };
  return (
    <Page>
      <MetricExplorerSection
        state={state}
        metrics={overviewFixture().domains.flatMap((d) =>
          d.metrics.map((m) => ({ id: m.metric, title: m.title ?? m.metric })),
        )}
        decl={data.metric}
        metric={ready(data)}
        metricQuery={{ metric, window: "28d" }}
        dim="provider"
        drilldown={ready(drilldownFixture(params))}
        drilldownQuery={{ metric, dim: "provider" }}
        compare={ready(compareFixture(new URLSearchParams({ a_window: "7d", b_window: "28d" })))}
        compareQuery={{ metric, a_window: "7d", b_window: "28d" }}
        exemplars={ready(exemplarsFixture(params))}
        exemplarsQuery={{ metric, window: "28d" }}
        compact={false}
        frame={frame}
        onOpenMetric={noop}
        onWindow={noop}
        onGranularity={noop}
        onBy={noop}
        onSharedY={noop}
        onDim={noop}
        onCompare={noop}
        onOpenSession={noop}
      />
    </Page>
  );
}

const meta = preview.meta({
  title: "Product/Evals/Workspace sections",
});

export const ScorecardDesktop = meta.story({
  name: "Scorecard · null CI and Δ unavailable",
  render: () => <Scorecard />,
});

export const ScorecardOmitted = meta.story({
  name: "Scorecard · omitted counts",
  render: () => <Scorecard omitted />,
});

export const ScorecardMobile = meta.story({
  name: "Scorecard · iPhone single column",
  render: () => <Scorecard compact />,
});

export const ExplorerProportion = meta.story({
  name: "Metric explorer · proportion",
  render: () => <Explorer metric="evals-cache/cache_hit_ratio" />,
});

export const ExplorerQuantile = meta.story({
  name: "Metric explorer · quantile with distribution",
  render: () => <Explorer metric="evals-tools/tool_latency_p95" />,
});

export const ExplorerSmallMultiples = meta.story({
  name: "Metric explorer · split by provider",
  render: () => <Explorer metric="evals-cache/cache_hit_ratio" by="provider" />,
});

export const DataHealth = meta.story({
  name: "Data health",
  render: () => (
    <Page>
      <DataHealthSection health={ready(healthFixture())} compact={false} frame={frame} />
    </Page>
  ),
});

export const LiveWorkspace = meta.story({
  name: "Live workspace · Scorecard row opens explorer",
  render: () => (
    <Page>
      <EvalsWorkspaceHost compact={false} initial={DEFAULT_EVALS_STATE} />
    </Page>
  ),
  play: async ({ canvasElement }) => {
    const row = await waitFor(
      () => {
        const button = canvasElement.querySelector<HTMLButtonElement>(
          'button[aria-label="Open Cache hit ratio in the Metric explorer"]',
        );
        check(button, "no row for the cache hit ratio");
        return button;
      },
      { timeout: 15_000 },
    );
    row.click();
    await waitFor(
      () => {
        check(canvasElement.querySelector('[data-evals-section="explorer"]'), "no explorer");
        check(canvasElement.querySelector('[data-evals-frame="series"]'), "no series");
      },
      { timeout: 15_000 },
    );
  },
});
