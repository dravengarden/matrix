import { Box, ButtonBase, type SxProps, type Theme, useThemeProps } from "@mui/material";
import { type ComponentType, type ReactElement, useEffect, useRef, useState } from "react";
import {
  UI_FONT_FAMILY,
  UI_MOTION,
  UI_RADIUS,
  type MatrixUiTokens,
  uiSize,
  UI_TYPE,
  UI_WEIGHT,
} from "../tokens/designTokens";
import { Keycap } from "../primitives/Keycap";
import { StatusDot } from "../primitives/StatusBadge";
import { useUiTokens } from "../primitives/useUiTokens";
import { useUiScale } from "../primitives/useUiScale";
import { useQuotaFit } from "./useQuotaFit";

export interface QuotaWindowReading {
  /** Short window label (`5h`, `W`, `Weekly`). */
  readonly windowLabel: string;
  /** Remaining quota percentage `0..100`. */
  readonly remaining: number;
  /** Compact reset countdown (`53m`, `5d3h`). */
  readonly resetIn?: string | undefined;
  readonly resetAt?: string;
  readonly expired?: boolean;
}

export interface QuotaGroupReading {
  readonly label: string;
  readonly windows: readonly QuotaWindowReading[];
}

export interface QuotaAccountReading {
  readonly badge?: { letter: string; name: string };
  readonly stale?: boolean;
  readonly id: string;
  readonly accountName: string;
  readonly tooltipName?: string | undefined;
  /** Stacked multi-provider rows (e.g. Husky → Gemini + Claude/GPT). */
  readonly groups?: readonly QuotaGroupReading[] | undefined;
  /** Single summary window (e.g. Claude 90% · Weekly · 5d7h). */
  readonly summary?: QuotaWindowReading | undefined;
  /** Metered API account: remaining credit (e.g. `$18.42`) instead of windows. */
  readonly balance?: string | undefined;
}

/** The Workbench does not depend upward on tooltip widgets. The product
 * theme supplies this read-only presentation slot; raw consumers retain the
 * plain title fallback and never need the product/controller layer. */
export interface QuotaTooltipSlotProps {
  accounts: readonly QuotaAccountReading[];
  shortcut: string;
  children: ReactElement;
}

type QuotaTooltipSlot = ComponentType<QuotaTooltipSlotProps>;

declare module "@mui/material/styles" {
  interface Components {
    MatrixQuotaStrip?: { defaultProps?: { tooltip?: QuotaTooltipSlot | undefined } } | undefined;
  }
}

export interface QuotaStripProps {
  tooltip?: QuotaTooltipSlot | undefined;
  accounts: readonly QuotaAccountReading[];
  /**
   * - `full`: Desktop always-visible 2-line instrument cluster in TopBar (`36px` tall).
   * - `compact`: Framed single-line StatusLine telemetry (`␣TU`).
   * - `pill`: Lightweight Mobile floating top chip showing tightest/active quotas.
   */
  density?: "full" | "compact" | "pill" | undefined;
  /**
   * When true and `density="full"`, observes the enclosing ChromeBar / parent
   * width and progressively sheds to `compact` (< 1220px) or minimal `pill`
   * (< 940px) so TopBar T1 tabs are never starved on tight windows.
   */
  adaptive?: boolean | undefined;
  /**
   * When true, removes the outer bordered card shell so the telemetry embeds
   * seamlessly into a bottom Status Bar (`lualine` style).
   */
  frameless?: boolean | undefined;
  shortcut?: string | undefined;
  onInspect?: (() => void) | undefined;
  sx?: SxProps<Theme> | undefined;
}

function useAdaptiveQuotaDensity(
  ref: React.RefObject<HTMLButtonElement | null>,
  density: "full" | "compact" | "pill",
  adaptive: boolean,
): "full" | "compact" | "pill" {
  const [resolved, setResolved] = useState<"full" | "compact" | "pill">(density);
  // The breakpoints are design px (L50): compare the host in design px.
  const scale = useUiScale();

  useEffect(() => {
    if (!adaptive || density !== "full") {
      setResolved(density);
      return undefined;
    }
    const el = ref.current;
    const host = el?.closest<HTMLElement>("[data-ui-chrome-bar]") ?? el?.parentElement;
    if (!host) return undefined;
    const sync = () => {
      const w = host.clientWidth / scale;
      if (w <= 0) return;
      const next: "full" | "compact" | "pill" = w < 940 ? "pill" : w < 1220 ? "compact" : "full";
      setResolved((prev) => (prev === next ? prev : next));
    };
    sync();
    if (typeof ResizeObserver === "undefined") return undefined;
    const observer = new ResizeObserver(sync);
    observer.observe(host);
    return () => observer.disconnect();
  }, [adaptive, density, ref, scale]);

  return adaptive && density === "full" ? resolved : density;
}

function quotaToneColor(remaining: number, tokens: MatrixUiTokens): string {
  if (remaining <= 10) return tokens.tones.error.fg;
  if (remaining <= 30) return tokens.tones.warning.fg;
  return tokens.text.primary;
}

function lowestRemaining(accounts: readonly QuotaAccountReading[]): number {
  let min = 100;
  for (const acc of accounts) {
    if (acc.stale) continue;
    if (acc.summary && !acc.summary.expired) min = Math.min(min, acc.summary.remaining);
    for (const g of acc.groups ?? []) {
      for (const w of g.windows) if (!w.expired) min = Math.min(min, w.remaining);
    }
  }
  return min;
}

function FullQuotaGroupRow({
  group,
  tokens,
}: {
  group: QuotaGroupReading;
  tokens: MatrixUiTokens;
}): React.JSX.Element {
  const hasLabel = group.label.trim().length > 0;
  return (
    <Box
      sx={{
        display: "grid",
        gridTemplateColumns: hasLabel
          ? `${uiSize(66)} repeat(${String(group.windows.length)}, auto)`
          : `repeat(${String(group.windows.length)}, auto)`,
        alignItems: "baseline",
        columnGap: uiSize(8),
        fontFamily: UI_FONT_FAMILY.mono,
        fontSize: UI_TYPE.xs,
        fontVariantNumeric: "tabular-nums",
      }}
    >
      {hasLabel ? (
        <Box
          component="span"
          sx={{
            fontFamily: UI_FONT_FAMILY.ui,
            color: tokens.text.secondary,
            fontWeight: UI_WEIGHT.medium,
          }}
        >
          {group.label}
        </Box>
      ) : null}
      {group.windows.map((w) => (
        <Box
          key={`${group.label}-${w.windowLabel}`}
          component="span"
          sx={{
            display: "inline-flex",
            alignItems: "baseline",
            gap: uiSize(3),
            whiteSpace: "nowrap",
          }}
        >
          <Box component="span" sx={{ color: tokens.text.muted }}>
            {w.windowLabel}
          </Box>
          <Box
            component="span"
            sx={{
              fontWeight: UI_WEIGHT.heading,
              color: quotaToneColor(w.remaining, tokens),
            }}
          >
            {`${String(w.remaining)}%`}
          </Box>
          {w.resetIn ? (
            <Box
              component="span"
              sx={{
                color: w.remaining <= 30 ? quotaToneColor(w.remaining, tokens) : tokens.text.muted,
                opacity: 0.85,
                fontSize: UI_TYPE.xs,
              }}
            >
              {w.resetIn}
            </Box>
          ) : null}
        </Box>
      ))}
    </Box>
  );
}

function FullAccountCell({
  account,
  tokens,
}: {
  account: QuotaAccountReading;
  tokens: MatrixUiTokens;
}): React.JSX.Element {
  if (account.groups && account.groups.length > 0) {
    return (
      <Box
        sx={{
          display: "inline-flex",
          alignItems: "center",
          gap: uiSize(8),
          px: uiSize(8),
          flexShrink: 0,
        }}
      >
        <Box
          component="span"
          sx={{ fontSize: UI_TYPE.sm, fontWeight: UI_WEIGHT.heading, color: tokens.text.primary }}
        >
          {account.accountName}
        </Box>
        <Box sx={{ display: "flex", flexDirection: "column", gap: "1px", lineHeight: 1.18 }}>
          {account.groups.map((group) => (
            <FullQuotaGroupRow key={group.label || "only"} group={group} tokens={tokens} />
          ))}
        </Box>
      </Box>
    );
  }

  const s = account.summary;
  if (!s) return <></>;
  return (
    <Box
      sx={{
        display: "flex",
        flexDirection: "column",
        justifyContent: "center",
        gap: "1px",
        px: uiSize(8),
        lineHeight: 1.18,
        flexShrink: 0,
      }}
    >
      <Box
        sx={{
          display: "inline-flex",
          alignItems: "baseline",
          gap: uiSize(5),
          whiteSpace: "nowrap",
        }}
      >
        <Box
          component="span"
          sx={{ fontSize: UI_TYPE.sm, fontWeight: UI_WEIGHT.heading, color: tokens.text.primary }}
        >
          {account.accountName}
        </Box>
        <Box
          component="span"
          sx={{
            fontFamily: UI_FONT_FAMILY.mono,
            fontSize: UI_TYPE.sm,
            fontWeight: UI_WEIGHT.heading,
            fontVariantNumeric: "tabular-nums",
            color: quotaToneColor(s.remaining, tokens),
          }}
        >
          {`${String(s.remaining)}%`}
        </Box>
      </Box>
      <Box
        component="span"
        sx={{
          fontFamily: UI_FONT_FAMILY.mono,
          fontSize: UI_TYPE.xs,
          color: tokens.text.muted,
          whiteSpace: "nowrap",
        }}
      >
        {s.resetIn ? `${s.windowLabel} · ${s.resetIn}` : s.windowLabel}
      </Box>
    </Box>
  );
}

function QuotaPillButton({
  rootRef,
  accounts,
  adaptive,
  shortcut,
  minPct,
  dotTone,
  onInspect,
  sx,
  tooltip: TooltipSlot,
}: {
  rootRef: React.RefObject<HTMLButtonElement | null>;
  accounts: readonly QuotaAccountReading[];
  adaptive: boolean;
  shortcut: string;
  minPct: number;
  dotTone: "error" | "warning" | "success";
  onInspect?: (() => void) | undefined;
  sx?: SxProps<Theme> | undefined;
  tooltip?: QuotaTooltipSlot | undefined;
}): React.JSX.Element {
  const tokens = useUiTokens();
  const primary = accounts[0];
  const second = accounts[1];
  const primaryText = primary?.groups
    ? `${primary.accountName} ${primary.groups[0]?.windows.map((w) => `${String(w.remaining)}%`).join("·") ?? ""}`
    : primary?.summary
      ? `${primary.accountName} ${String(primary.summary.remaining)}%`
      : "Quota";

  const button = (
    <ButtonBase
      ref={rootRef}
      data-ui-quota-strip="pill"
      aria-label="Inspect account quotas"
      onClick={onInspect}
      sx={[
        {
          display: "inline-flex",
          alignItems: "center",
          gap: uiSize(6),
          height: adaptive ? uiSize(26) : uiSize(34),
          px: uiSize(9),
          borderRadius: `${String(UI_RADIUS.control)}px`,
          bgcolor: tokens.surface.panel,
          border: `1px solid ${minPct <= 30 ? tokens.tones.warning.border : tokens.border.strong}`,
          boxShadow: tokens.shadow.control,
          color: tokens.text.primary,
          fontFamily: UI_FONT_FAMILY.mono,
          fontSize: UI_TYPE.sm,
          fontWeight: UI_WEIGHT.strong,
          fontVariantNumeric: "tabular-nums",
          whiteSpace: "nowrap",
          flexShrink: 0,
        },
        ...(Array.isArray(sx) ? sx : sx ? [sx] : []),
      ]}
    >
      <StatusDot tone={dotTone} size={6} />
      <span>{primaryText}</span>
      {!adaptive && second?.summary ? (
        <Box component="span" sx={{ color: tokens.text.muted }}>
          {`· ${second.accountName} ${String(second.summary.remaining)}%`}
        </Box>
      ) : null}
      {adaptive && shortcut ? <Keycap keys={shortcut} size="xs" /> : null}
    </ButtonBase>
  );
  return TooltipSlot ? (
    <TooltipSlot accounts={accounts} shortcut={shortcut}>
      {button}
    </TooltipSlot>
  ) : (
    button
  );
}

function accountWindows(acc: QuotaAccountReading): { group: string; window: QuotaWindowReading }[] {
  if (acc.groups)
    return acc.groups.flatMap((g) => g.windows.map((w) => ({ group: g.label, window: w })));
  return acc.summary ? [{ group: "", window: acc.summary }] : [];
}

function windowName(label: string): string {
  return /^(w|weekly)$/i.test(label) ? "weekly" : label;
}

/** Tooltip: every group and window, always with its reset time. */
function accountBreakdown(acc: QuotaAccountReading): string {
  const rows = accountWindows(acc).map(
    ({ group, window: w }) =>
      `${group ? `${group} · ` : ""}${windowName(w.windowLabel)}: ${String(w.remaining)}% left${w.expired ? " · stale" : w.resetIn ? ` · resets in ${w.resetIn}` : ""}`,
  );
  return [
    acc.tooltipName ?? acc.accountName,
    ...(acc.balance ? [`Balance: ${acc.balance}`] : []),
    ...rows,
  ].join("\n");
}

/**
 * How much the compact strip sheds to fit its width, without ever clipping
 * (L63 space first; reset times are what the owner reads, so they go last):
 * 0 everything · 1 secondary pools move to the tooltip (e.g. Antigravity's
 * Claude/GPT pool) · 2 the tightest window per account, still with its reset ·
 * 3 the tightest window per account without its reset · 3+k the k roomiest
 * accounts fold into a trailing `+k` (L50: strips overflow into `+N`, never
 * clip). The full breakdown stays in the tooltip.
 */
type QuotaFit = number;

function QuotaFoldCount({ count }: { count: number }): React.JSX.Element | null {
  const tokens = useUiTokens();
  if (count <= 0) return null;
  return (
    <Box
      component="span"
      aria-label={`${String(count)} more accounts`}
      sx={{ fontFamily: UI_FONT_FAMILY.mono, fontSize: UI_TYPE.xs, color: tokens.text.muted }}
    >
      {`+${String(count)}`}
    </Box>
  );
}

/** Accounts still drawn at `fit`; the tightest accounts are kept longest. */
function fittedAccounts(
  accounts: readonly QuotaAccountReading[],
  fit: QuotaFit,
): readonly QuotaAccountReading[] {
  const fold = Math.max(0, fit - 3);
  if (fold === 0) return accounts;
  const keep = new Set(
    [...accounts]
      .sort((a, b) => lowestRemaining([a]) - lowestRemaining([b]))
      .slice(0, Math.max(1, accounts.length - fold)),
  );
  return accounts.filter((acc) => keep.has(acc));
}

function tightest(windows: readonly QuotaWindowReading[]): QuotaWindowReading[] {
  const min = windows
    .filter((w) => !w.expired)
    .reduce<QuotaWindowReading | undefined>(
      (best, w) => (best === undefined || w.remaining < best.remaining ? w : best),
      undefined,
    );
  return min ? [min] : [];
}

export function fittedGroups(acc: QuotaAccountReading, fit: QuotaFit): QuotaGroupReading[] {
  const groups = (acc.groups ?? (acc.summary ? [{ label: "", windows: [acc.summary] }] : []))
    .map((g) => ({ ...g, windows: g.windows.filter((w) => !w.expired) }))
    .filter((g) => g.windows.length);
  if (fit >= 2) {
    const all = groups.flatMap((g) => g.windows);
    return all.length ? [{ label: "", windows: tightest(all) }] : [];
  }
  if (fit >= 1) return groups.slice(0, 1);
  return [...groups];
}

/**
 * At the last fit step an account still too wide clips its own tail, never
 * the strip's trailing keycap (`␣TU`). Before that the accounts stay rigid so
 * the strip's overflow drives the fit.
 */
function quotaAccountShrink(atMaxFit: boolean): Record<string, unknown> {
  return atMaxFit ? { flexShrink: 1, minWidth: 0, overflow: "hidden" } : { flexShrink: 0 };
}

function quotaMaxFit(accounts: readonly QuotaAccountReading[]): number {
  return 3 + Math.max(0, accounts.length - 1);
}

function CompactQuotaButton({
  rootRef,
  accounts,
  frameless,
  shortcut,
  onInspect,
  sx,
  tooltip: TooltipSlot,
}: {
  rootRef: React.RefObject<HTMLButtonElement | null>;
  accounts: readonly QuotaAccountReading[];
  frameless: boolean;
  shortcut: string;
  dotTone: "error" | "warning" | "success";
  onInspect?: (() => void) | undefined;
  sx?: SxProps<Theme> | undefined;
  tooltip?: QuotaTooltipSlot | undefined;
}): React.JSX.Element {
  const tokens = useUiTokens();
  const fit = useQuotaFit(rootRef, accounts, quotaMaxFit(accounts));
  const shown = fittedAccounts(accounts, fit);

  const button = (
    <ButtonBase
      ref={rootRef}
      data-ui-quota-strip="compact"
      data-ui-quota-fit={fit}
      aria-label="Inspect account quotas"
      onClick={onInspect}
      sx={[
        {
          display: "inline-flex",
          alignItems: "center",
          // Anchor overflow to the trailing edge so useQuotaFit measures
          // excess content and the strip folds before any clipping.
          justifyContent: "flex-start",
          gap: uiSize(10),
          height: frameless ? uiSize(22) : uiSize(24),
          px: frameless ? uiSize(6) : uiSize(8),
          borderRadius: `${String(UI_RADIUS.control)}px`,
          bgcolor: frameless ? "transparent" : tokens.surface.panel,
          border: frameless ? "1px solid transparent" : `1px solid ${tokens.border.subtle}`,
          color: tokens.text.secondary,
          whiteSpace: "nowrap",
          // The strip yields to the status line: it shrinks, measures its own
          // overflow and sheds detail (useQuotaFit) instead of clipping.
          flexShrink: 1,
          minWidth: 0,
          overflow: "hidden",
          transition: `background-color ${UI_MOTION.instant}, border-color ${UI_MOTION.instant}`,
          "&:hover": {
            bgcolor: tokens.surface.hover,
            borderColor: frameless ? "transparent" : tokens.border.strong,
          },
        },
        ...(Array.isArray(sx) ? sx : sx ? [sx] : []),
      ]}
    >
      {shown.map((acc, accIdx) =>
        compactAccount(acc, accIdx, fit, accounts, tokens, TooltipSlot === undefined),
      )}
      <QuotaFoldCount count={accounts.length - shown.length} />
      {shortcut ? <Keycap keys={shortcut} size="xs" /> : null}
    </ButtonBase>
  );
  return TooltipSlot ? (
    <TooltipSlot accounts={accounts} shortcut={shortcut}>
      {button}
    </TooltipSlot>
  ) : (
    button
  );
}

/**
 * Always-visible Multi-Account Quota Telemetry Instrument Cluster.
 *
 * - Desktop Status Bar (`density="compact"`):
 *   Framed single-line telemetry chip; fits its readings into available space.
 * - Desktop TopBar (`density="full"`): Crisp hairline-divided 2-line telemetry cluster.
 * - Mobile Floating Top (`density="pill"`): Compact floating pill surfacing low-remaining warnings.
 */
export function QuotaStrip(props: QuotaStripProps): React.JSX.Element {
  const {
    accounts,
    density = "full",
    adaptive = false,
    frameless = false,
    shortcut = "␣TU",
    onInspect,
    sx,
    tooltip,
  } = useThemeProps({ props, name: "MatrixQuotaStrip" });
  const tokens = useUiTokens();
  const rootRef = useRef<HTMLButtonElement | null>(null);
  const effectiveDensity = useAdaptiveQuotaDensity(rootRef, density, adaptive);
  const minPct = lowestRemaining(accounts);
  const dotTone = minPct <= 10 ? "error" : minPct <= 30 ? "warning" : "success";

  if (effectiveDensity === "pill") {
    return (
      <QuotaPillButton
        rootRef={rootRef}
        accounts={accounts}
        adaptive={adaptive}
        shortcut={shortcut}
        minPct={minPct}
        tooltip={adaptive ? tooltip : undefined}
        dotTone={dotTone}
        onInspect={onInspect}
        sx={sx}
      />
    );
  }

  if (effectiveDensity === "compact") {
    return (
      <CompactQuotaButton
        rootRef={rootRef}
        accounts={accounts}
        frameless={frameless}
        shortcut={shortcut}
        tooltip={tooltip}
        dotTone={dotTone}
        onInspect={onInspect}
        sx={sx}
      />
    );
  }

  return (
    <ButtonBase
      ref={rootRef}
      data-ui-quota-strip="full"
      aria-label="Account usage & quota telemetry"
      onClick={onInspect}
      sx={[
        {
          display: "inline-flex",
          alignItems: "center",
          height: frameless ? uiSize(30) : uiSize(32),
          pr: uiSize(6),
          borderRadius: `${String(UI_RADIUS.control)}px`,
          bgcolor: frameless ? "transparent" : tokens.surface.panel,
          border: frameless ? "1px solid transparent" : `1px solid ${tokens.border.subtle}`,
          textAlign: "left",
          flexShrink: 0,
          transition: `border-color ${UI_MOTION.instant}, background-color ${UI_MOTION.instant}`,
          "@media (hover: hover)": {
            "&:hover": {
              borderColor: frameless ? "transparent" : tokens.border.strong,
              bgcolor: frameless ? tokens.surface.hover : tokens.surface.elevated,
            },
          },
        },
        ...(Array.isArray(sx) ? sx : sx ? [sx] : []),
      ]}
    >
      {accounts.map((account, idx) => (
        <Box
          key={account.id}
          sx={{
            display: "inline-flex",
            alignItems: "center",
            height: "100%",
            borderLeft: idx > 0 ? `1px solid ${tokens.border.subtle}` : "none",
          }}
        >
          <FullAccountCell account={account} tokens={tokens} />
        </Box>
      ))}
      {shortcut ? (
        <Box
          sx={{
            pl: uiSize(4),
            borderLeft: `1px solid ${tokens.border.subtle}`,
            display: "inline-flex",
            alignItems: "center",
            height: "100%",
          }}
        >
          <Keycap keys={shortcut} size="xs" />
        </Box>
      ) : null}
    </ButtonBase>
  );
}

function compactAccount(
  acc: QuotaAccountReading,
  accIdx: number,
  fit: QuotaFit,
  accounts: readonly QuotaAccountReading[],
  tokens: MatrixUiTokens,
  nativeTitle: boolean,
) {
  const groups = fittedGroups(acc, fit);
  if (groups.length === 0 && !acc.balance) return null;
  const multi = groups.length > 1;
  return (
    <Box
      key={acc.id}
      component="span"
      title={nativeTitle ? accountBreakdown(acc) : undefined}
      data-ui-quota-account={acc.id}
      sx={{
        display: "inline-flex",
        ...quotaAccountShrink(fit >= quotaMaxFit(accounts)),
        alignItems: "baseline",
        gap: uiSize(6),
        // Accounts are separated by a hairline rule with air on both sides.
        ...(accIdx > 0 ? { pl: uiSize(10), borderLeft: `1px solid ${tokens.border.subtle}` } : {}),
      }}
    >
      <Box
        component="span"
        sx={{ fontSize: UI_TYPE.xs, fontWeight: UI_WEIGHT.strong, color: tokens.text.primary }}
      >
        {acc.badge && (
          <span role="img" aria-label={acc.badge.name}>
            {acc.badge.letter}{" "}
          </span>
        )}
        {acc.accountName}
        {acc.stale || (!acc.balance && !groups.length) ? " · stale" : ""}
      </Box>
      {acc.balance ? (
        <Box
          component="span"
          sx={{
            fontFamily: UI_FONT_FAMILY.mono,
            fontSize: UI_TYPE.xs,
            fontWeight: UI_WEIGHT.heading,
            fontVariantNumeric: "tabular-nums",
            color: tokens.text.secondary,
          }}
        >
          {acc.balance}
        </Box>
      ) : null}
      {groups.map((g) => (
        <Box
          key={g.label || "only"}
          component="span"
          sx={{ display: "inline-flex", alignItems: "baseline", gap: uiSize(4) }}
        >
          {multi && g.label !== acc.accountName ? (
            <Box
              component="span"
              sx={{ fontSize: UI_TYPE.xs, fontWeight: UI_WEIGHT.medium, color: tokens.text.muted }}
            >
              {g.label}
            </Box>
          ) : null}
          {g.windows.map((w) => (
            <Box
              key={windowName(w.windowLabel) === "weekly" ? "W" : w.windowLabel}
              component="span"
              sx={{ display: "inline-flex", alignItems: "baseline", gap: "2px" }}
            >
              <Box
                component="span"
                sx={{
                  fontSize: UI_TYPE.xs,
                  fontWeight: UI_WEIGHT.strong,
                  color: tokens.text.muted,
                }}
              >
                {windowName(w.windowLabel) === "weekly" ? "W" : w.windowLabel}
              </Box>
              <Box
                component="span"
                sx={{
                  fontFamily: UI_FONT_FAMILY.mono,
                  fontSize: UI_TYPE.xs,
                  fontWeight: UI_WEIGHT.heading,
                  fontVariantNumeric: "tabular-nums",
                  minWidth: "4ch",
                  textAlign: "right",
                  textDecoration:
                    !acc.stale && w === tightest(accountWindows(acc).map((item) => item.window))[0]
                      ? "underline"
                      : "none",
                  color: acc.stale ? tokens.text.muted : quotaToneColor(w.remaining, tokens),
                }}
              >
                {`${String(w.remaining)}%`}
              </Box>
              {w.resetIn && fit <= 2 ? (
                <Box
                  component="span"
                  aria-label={`resets in ${w.resetIn}`}
                  sx={{
                    fontFamily: UI_FONT_FAMILY.mono,
                    fontSize: UI_TYPE.xs,
                    fontWeight: UI_WEIGHT.medium,
                    fontVariantNumeric: "tabular-nums",
                    color: tokens.text.muted,
                  }}
                >
                  {`·${w.resetIn}`}
                </Box>
              ) : null}
            </Box>
          ))}
        </Box>
      ))}
    </Box>
  );
}
