// Shared SVG parts for the Evals charts: static geometry in a fixed viewBox
// (no measurement, animation or interpolation), theme chart tokens, and
// focusable marks whose readout is plain text beside the chart.
import { Box } from "@mui/material";
import { useState, type ReactNode } from "react";
import type { EvalsReleaseMarker, EvalsUnit } from "../api/evalsApi";
import { formatTimestamp, formatValue } from "../model";
import { useUiTokens } from "../../ui/primitives";
import { UI_TYPE, uiSize } from "../../ui/tokens/designTokens";
import { niceTicks, timeTickLabel, timeTicks, type Domain } from "./scale";

export const CHART_FONT = 11;

export interface ChartBox {
  width: number;
  height: number;
  left: number;
  right: number;
  top: number;
  bottom: number;
}

export function chartBox(compact: boolean, height?: number): ChartBox {
  return compact
    ? { width: 360, height: height ?? 190, left: 46, right: 10, top: 14, bottom: 24 }
    : { width: 680, height: height ?? 220, left: 60, right: 16, top: 16, bottom: 26 };
}

/** The focused mark's description, announced and shown beside the chart. */
export function useChartFocus() {
  const [active, setActive] = useState<string | null>(null);
  return { active, setActive, clear: () => setActive(null) };
}

export function ChartSvg({
  box,
  label,
  children,
  chartId,
}: {
  box: ChartBox;
  label: string;
  children: ReactNode;
  chartId?: string;
}) {
  const tokens = useUiTokens();
  return (
    <Box
      component="svg"
      role="group"
      aria-label={label}
      data-evals-chart={chartId}
      viewBox={`0 0 ${box.width} ${box.height}`}
      sx={{
        display: "block",
        width: "100%",
        maxWidth: uiSize(box.width * 1.25),
        height: "auto",
        overflow: "visible",
        color: tokens.chart.series1,
        fontFamily: "inherit",
        "& [data-chart-mark]:focus": { outline: "none" },
        "& [data-chart-mark]:focus-visible": {
          stroke: tokens.border.focus,
          strokeWidth: 2,
        },
      }}
    >
      {children}
    </Box>
  );
}

export function ValueAxis({
  box,
  domain,
  unit,
  y,
}: {
  box: ChartBox;
  domain: Domain;
  unit: EvalsUnit | "share";
  y: (value: number) => number;
}) {
  const tokens = useUiTokens();
  return (
    <g aria-hidden="true">
      {niceTicks(domain, 4).map((tick) => (
        <g key={tick}>
          <line
            x1={box.left}
            x2={box.width - box.right}
            y1={y(tick)}
            y2={y(tick)}
            stroke={tokens.chart.grid}
            strokeWidth={1}
            vectorEffect="non-scaling-stroke"
          />
          <text
            x={box.left - 6}
            y={y(tick) + 3.5}
            textAnchor="end"
            fontSize={CHART_FONT}
            fill={tokens.text.secondary}
          >
            {unit === "share" ? `${Math.round(tick * 100)}%` : formatValue(tick, unit)}
          </text>
        </g>
      ))}
    </g>
  );
}

export function TimeAxis({
  box,
  domain,
  x,
  compact,
}: {
  box: ChartBox;
  domain: Domain;
  x: (value: number) => number;
  compact: boolean;
}) {
  const tokens = useUiTokens();
  const ticks = timeTicks(domain, compact ? 3 : 6);
  const step = ticks.length > 1 ? ticks[1]! - ticks[0]! : 86_400_000;
  return (
    <g aria-hidden="true">
      <line
        x1={box.left}
        x2={box.width - box.right}
        y1={box.height - box.bottom}
        y2={box.height - box.bottom}
        stroke={tokens.chart.axis}
        vectorEffect="non-scaling-stroke"
      />
      {ticks.map((tick) => (
        <text
          key={tick}
          x={x(tick)}
          y={box.height - box.bottom + 15}
          textAnchor="middle"
          fontSize={CHART_FONT}
          fill={tokens.text.secondary}
        >
          {timeTickLabel(tick, step)}
        </text>
      ))}
    </g>
  );
}

export function markerLabel(marker: EvalsReleaseMarker): string {
  return `Release: ${marker.component} ${marker.change}, ${formatTimestamp(marker.at_ms)}`;
}

/** Dashed release ticks; only markers inside the time domain are drawn. */
export function ReleaseMarks({
  box,
  markers,
  domain,
  x,
  onFocus,
}: {
  box: ChartBox;
  markers: readonly EvalsReleaseMarker[];
  domain: Domain;
  x: (value: number) => number;
  onFocus: (label: string | null) => void;
}) {
  const tokens = useUiTokens();
  return (
    <g data-evals-release-markers>
      {markers
        .filter((marker) => marker.at_ms >= domain[0] && marker.at_ms <= domain[1])
        .map((marker) => {
          const label = markerLabel(marker);
          return (
            <g
              key={`${marker.at_ms}-${marker.component}`}
              tabIndex={0}
              role="img"
              aria-label={label}
              data-chart-mark
              onFocus={() => onFocus(label)}
              onBlur={() => onFocus(null)}
              onMouseEnter={() => onFocus(label)}
              onMouseLeave={() => onFocus(null)}
            >
              <title>{label}</title>
              <line
                x1={x(marker.at_ms)}
                x2={x(marker.at_ms)}
                y1={box.top}
                y2={box.height - box.bottom}
                stroke={tokens.chart.axis}
                strokeDasharray="4 3"
                vectorEffect="non-scaling-stroke"
              />
              <path
                d={`M${x(marker.at_ms) - 4} ${box.top - 6} h8 l-4 6 z`}
                fill={tokens.chart.axis}
              />
            </g>
          );
        })}
    </g>
  );
}

export function FocusMark({
  cx,
  cy,
  label,
  hollow,
  emphasis,
  onFocus,
}: {
  cx: number;
  cy: number;
  label: string;
  hollow?: boolean;
  emphasis?: boolean;
  onFocus: (label: string | null) => void;
}) {
  const tokens = useUiTokens();
  return (
    <circle
      cx={cx}
      cy={cy}
      r={emphasis ? 5 : 3}
      tabIndex={0}
      role="img"
      aria-label={label}
      data-chart-mark
      fill={hollow ? tokens.surface.panel : "currentColor"}
      stroke="currentColor"
      strokeWidth={emphasis ? 2 : 1.4}
      vectorEffect="non-scaling-stroke"
      onFocus={() => onFocus(label)}
      onBlur={() => onFocus(null)}
      onMouseEnter={() => onFocus(label)}
      onMouseLeave={() => onFocus(null)}
    >
      <title>{label}</title>
    </circle>
  );
}

export function ChartReadout({ text, fallback }: { text: string | null; fallback: string }) {
  const tokens = useUiTokens();
  return (
    <Box
      aria-live="polite"
      data-evals-chart-readout
      sx={{
        minHeight: uiSize(18),
        fontSize: UI_TYPE.md,
        color: text ? tokens.text.primary : tokens.text.secondary,
        fontVariantNumeric: "tabular-nums",
        overflowWrap: "anywhere",
      }}
    >
      {text ?? fallback}
    </Box>
  );
}
