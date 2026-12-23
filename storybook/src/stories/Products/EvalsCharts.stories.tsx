import React from "react";
import { Box, Stack } from "@mui/material";
import preview from "../../../.storybook/preview";
import { ControlChart } from "@cowboy/web/evals/charts/ControlChart";
import { HistogramEcdf } from "@cowboy/web/evals/charts/HistogramEcdf";
import { ParetoBars } from "@cowboy/web/evals/charts/ParetoBars";
import { SmallMultiples } from "@cowboy/web/evals/charts/SmallMultiples";
import { Sparkline } from "@cowboy/web/evals/charts/Sparkline";
import { TimeSeriesBand } from "@cowboy/web/evals/charts/TimeSeriesBand";
import {
  drilldownFixture,
  metricFixture,
  overviewFixture,
} from "@cowboy/web/evals/fixtures/evalsFixture";

// Fixtures follow spec chg-7c77sv §5 and include a null-CI bucket, a partial
// trailing bucket and release markers on purpose.
const proportion = metricFixture(
  new URLSearchParams({ metric: "evals-cache/cache_hit_ratio", window: "28d" }),
);
const hourly = metricFixture(
  new URLSearchParams({ metric: "evals-cache/cache_hit_ratio", window: "1d" }),
);
const byProvider = metricFixture(
  new URLSearchParams({ metric: "evals-cache/cache_hit_ratio", window: "28d", by: "provider" }),
);
const quantile = metricFixture(
  new URLSearchParams({ metric: "evals-tools/tool_latency_p95", window: "28d" }),
);
const controlValues = new Map(
  proportion.series[0]!.points.map((p) => [p.bucket_start_ms, p.estimate]),
);

function Frame({ children }: { children: React.ReactNode }) {
  return (
    <Box sx={{ p: 3, maxWidth: 900, bgcolor: "background.default", minHeight: "100vh" }}>
      {children}
    </Box>
  );
}

const meta = preview.meta({
  title: "Product/Evals/Chart primitives",
  parameters: {
    layout: "fullscreen",
    appleDevice: { defaults: { device: "desktop", chrome: false, theme: "dark" } },
  },
});

export const TimeSeriesWithBand = meta.story({
  name: "Time series · CI band, null CI, partial bucket",
  render: () => (
    <Frame>
      <TimeSeriesBand
        points={proportion.series[0]!.points}
        unit="ratio"
        markers={proportion.release_markers}
        label="Cache hit ratio, 28d"
      />
    </Frame>
  ),
});

export const HourlySeries = meta.story({
  name: "Time series · hourly",
  render: () => (
    <Frame>
      <TimeSeriesBand
        points={hourly.series[0]!.points}
        unit="ratio"
        bucketMs={3_600_000}
        label="Cache hit ratio, hourly"
      />
    </Frame>
  ),
});

export const SmallMultiplesShared = meta.story({
  name: "Small multiples · shared y-scale",
  render: () => (
    <Frame>
      <SmallMultiples
        series={byProvider.series}
        unit="ratio"
        markers={byProvider.release_markers}
        sharedY
        label="Cache hit ratio by provider"
      />
    </Frame>
  ),
});

export const SmallMultiplesIndependent = meta.story({
  name: "Small multiples · own y-scales",
  render: () => (
    <Frame>
      <SmallMultiples
        series={byProvider.series}
        unit="ratio"
        sharedY={false}
        label="Cache hit ratio by provider"
      />
    </Frame>
  ),
});

export const HistogramAndEcdf = meta.story({
  name: "Histogram + ECDF (quantile metric)",
  render: () => (
    <Frame>
      <HistogramEcdf
        distribution={quantile.distribution!}
        unit="ms"
        label="Tool latency distribution"
        quantile={{ q: 0.95, value: quantile.summary.estimate }}
      />
    </Frame>
  ),
});

export const DrilldownPareto = meta.story({
  name: "Pareto · raw vs shrunk",
  render: () => (
    <Frame>
      <ParetoBars
        rows={drilldownFixture(new URLSearchParams({ dim: "model" })).rows}
        unit="ratio"
        label="Tool error rate by model"
      />
    </Frame>
  ),
});

export const Control = meta.story({
  name: "Control chart (laney p)",
  render: () => (
    <Frame>
      <ControlChart
        control={proportion.control!}
        values={controlValues}
        unit="ratio"
        label="Control chart"
      />
    </Frame>
  ),
});

export const Sparklines = meta.story({
  name: "Sparklines · gaps, partial, release ticks",
  render: () => {
    const overview = overviewFixture();
    return (
      <Frame>
        <Stack spacing={1}>
          {overview.domains
            .flatMap((d) => d.metrics)
            .map((m) => (
              <Sparkline
                key={m.metric}
                points={m.sparkline ?? []}
                unit={m.unit}
                markers={overview.release_markers}
              />
            ))}
        </Stack>
      </Frame>
    );
  },
});
