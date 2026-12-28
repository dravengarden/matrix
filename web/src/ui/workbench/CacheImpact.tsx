import { Held } from "../../service/ServiceGate";
import { ArrowForwardRounded, BoltRounded } from "@mui/icons-material";
import { Box, Tooltip } from "@mui/material";
import { Action } from "../primitives/Action";
import { Text } from "../primitives/layout";
import { useUiTokens } from "../primitives/useUiTokens";
import { UI_FONT_FAMILY, UI_RADIUS, UI_TYPE, uiSize, UI_WEIGHT } from "../tokens/designTokens";
import { Overlay } from "./Overlay";

/**
 * One staged change that would make the Provider miss its prompt cache
 * (FOCUS.md "Cache-impacting changes").
 */
export interface CacheImpactChange {
  /** Setting name, e.g. `Model`, `Tools`, `Account`. */
  readonly label: string;
  readonly from: string;
  readonly to: string;
  /** Why the cache cannot be reused, in one short clause. */
  readonly reason: string;
}

/** The session's prompt-cache state when the change would apply. */
export interface CacheImpactState {
  /** `warm`: a cached prefix would be thrown away. `cold`: nothing to lose. */
  readonly state: "warm" | "cold" | "unknown";
  /** Cached prefix size that the next turn would write again. */
  readonly cachedTokens?: number | undefined;
  /** Remaining warm time, e.g. `4m`. */
  readonly warmFor?: string | undefined;
  /** Estimated re-write cost, already formatted (`≈ $1.84`). */
  readonly rewriteCost?: string | undefined;
}

/** A running session whose warm cache a live Setting would discard. */
export interface CacheImpactSession {
  readonly label: string;
  readonly cachedTokens?: number | undefined;
  readonly warmFor?: string | undefined;
}

export interface CacheImpactConfirmProps {
  readonly changes: readonly CacheImpactChange[];
  readonly cache: CacheImpactState;
  /** For a Setting that applies live: every warm session it affects. */
  readonly sessions?: readonly CacheImpactSession[] | undefined;
  /** Session the change applies to, for the subtitle. */
  readonly sessionLabel: string;
  readonly onApply: () => void;
  /** Keep this session's cache and apply the change to a fork instead. */
  readonly onFork?: (() => void) | undefined;
  /** Why the fork keeps its place without working. */
  readonly forkHeld?: string | undefined;
  readonly onCancel: () => void;
}

function formatTokens(tokens: number): string {
  if (tokens >= 1_000_000) return `${(tokens / 1_000_000).toFixed(1)}M`;
  if (tokens >= 1_000) return `${String(Math.round(tokens / 1_000))}k`;
  return String(tokens);
}

/**
 * Whether a set of staged changes needs the cache confirm. A change is
 * confirmed only when it would actually discard a warm (or unknown) cache.
 */
export function needsCacheConfirm(
  changes: readonly CacheImpactChange[],
  cache: CacheImpactState,
): boolean {
  return changes.length > 0 && cache.state !== "cold";
}

/**
 * Inline marker drawn beside every control whose change rebuilds the prompt
 * cache, so the cost is visible before anything is staged.
 */
export function CacheImpactMark({ label }: { label?: string | undefined }): React.JSX.Element {
  const tokens = useUiTokens();
  return (
    <Tooltip title={label ?? "Changing this rebuilds the prompt cache"}>
      <Box
        component="span"
        data-ui-cache-impact=""
        aria-label={label ?? "Rebuilds the prompt cache"}
        sx={{
          display: "inline-flex",
          alignItems: "center",
          color: tokens.tones.warning.fg,
          opacity: 0.8,
          flexShrink: 0,
        }}
      >
        <BoltRounded sx={{ fontSize: uiSize(11.5) }} />
      </Box>
    </Tooltip>
  );
}

/**
 * The one confirm for every change that would make the Provider miss its
 * prompt cache: model, effort, Provider, account, tools/MCP, skills, memory,
 * linked context, instructions, runtime/version. `⌘↵` applies, `⇧↵` forks
 * instead (keeping this session's cache), `Esc` cancels.
 */
export function CacheImpactConfirm({
  changes,
  cache,
  sessions,
  sessionLabel,
  onApply,
  onFork,
  forkHeld,
  onCancel,
}: CacheImpactConfirmProps): React.JSX.Element {
  const tokens = useUiTokens();
  const fork = onFork ? (
    <Action variant="secondary" shortcut="⇧↵" onClick={onFork} disabled={forkHeld !== undefined}>
      Fork with changes
    </Action>
  ) : null;
  const cost = [
    cache.cachedTokens !== undefined ? `${formatTokens(cache.cachedTokens)} tokens cached` : null,
    cache.warmFor ? `warm for ${cache.warmFor}` : null,
    cache.rewriteCost ? `re-write ${cache.rewriteCost}` : null,
  ].filter(Boolean);

  return (
    <Overlay
      intent="confirm"
      size="compact"
      title="Rebuild the prompt cache?"
      subtitle={sessionLabel}
      onClose={onCancel}
      shortcuts={[]}
      footer={
        <Box sx={{ display: "flex", justifyContent: "flex-end", gap: uiSize(6), flexWrap: "wrap" }}>
          {onFork && forkHeld ? <Held reason={forkHeld} block={false}>{fork}</Held> : fork}
          <Action variant="primary" shortcut="⌘↵" onClick={onApply}>
            Apply and rebuild
          </Action>
        </Box>
      }
    >
      <Box
        data-ui-cache-impact-confirm=""
        sx={{ display: "flex", flexDirection: "column", gap: uiSize(10), minWidth: 0 }}
      >
        <Box
          sx={{
            display: "flex",
            alignItems: "flex-start",
            gap: uiSize(8),
            p: uiSize(10),
            borderRadius: `${String(UI_RADIUS.control)}px`,
            bgcolor: tokens.tones.warning.bg,
            border: `1px solid ${tokens.tones.warning.border}`,
          }}
        >
          <Box sx={{ color: tokens.tones.warning.fg, display: "inline-flex", pt: uiSize(1) }}>
            <BoltRounded sx={{ fontSize: uiSize(15) }} />
          </Box>
          <Box sx={{ display: "flex", flexDirection: "column", gap: uiSize(2), minWidth: 0 }}>
            <Text role="body" weight={UI_WEIGHT.strong}>
              {cache.state === "unknown"
                ? "The next turn may re-send the whole conversation."
                : "The next turn re-sends the whole conversation without cache."}
            </Text>
            {cost.length ? (
              <Text role="caption" tone="muted" sx={{ fontFamily: UI_FONT_FAMILY.mono }}>
                {cost.join(" · ")}
              </Text>
            ) : null}
          </Box>
        </Box>

        <CacheChanges changes={changes} tokens={tokens} />

        {sessions && sessions.length > 0 ? (
          <Box
            data-ui-cache-impact-sessions=""
            sx={{ display: "flex", flexDirection: "column", gap: uiSize(4) }}
          >
            <Text role="overline" tone="muted">
              {`Affects ${String(sessions.length)} warm ${sessions.length === 1 ? "session" : "sessions"}`}
            </Text>
            <Box
              component="ul"
              sx={{ m: 0, p: 0, listStyle: "none", display: "grid", gap: uiSize(2) }}
            >
              {sessions.map((session) => (
                <Box
                  component="li"
                  key={session.label}
                  sx={{
                    display: "grid",
                    gridTemplateColumns: "minmax(0, 1fr) auto",
                    columnGap: uiSize(10),
                    alignItems: "baseline",
                  }}
                >
                  <Text role="body" truncate>
                    {session.label}
                  </Text>
                  <Text role="caption" tone="muted" sx={{ fontFamily: UI_FONT_FAMILY.mono }}>
                    {[
                      session.cachedTokens !== undefined
                        ? `${formatTokens(session.cachedTokens)} cached`
                        : null,
                      session.warmFor ? `warm ${session.warmFor}` : null,
                    ]
                      .filter(Boolean)
                      .join(" · ")}
                  </Text>
                </Box>
              ))}
            </Box>
          </Box>
        ) : null}
      </Box>
    </Overlay>
  );
}

function CacheChanges({
  changes,
  tokens,
}: {
  changes: CacheImpactConfirmProps["changes"];
  tokens: ReturnType<typeof useUiTokens>;
}) {
  return (
    <Box component="ul" sx={{ m: 0, p: 0, listStyle: "none", display: "grid", gap: uiSize(6) }}>
      {changes.map((change) => (
        <Box
          component="li"
          key={change.label}
          sx={{
            display: "grid",
            gridTemplateColumns: `minmax(${uiSize(72)}, max-content) minmax(0, 1fr)`,
            columnGap: uiSize(10),
            rowGap: uiSize(1),
            alignItems: "baseline",
          }}
        >
          <Text role="body" weight={UI_WEIGHT.strong} sx={{ whiteSpace: "nowrap" }}>
            {change.label}
          </Text>
          <Box
            sx={{
              display: "flex",
              alignItems: "baseline",
              flexWrap: "wrap",
              gap: uiSize(4),
              minWidth: 0,
              fontSize: UI_TYPE.base,
            }}
          >
            <Box component="span" sx={{ color: tokens.text.muted, overflowWrap: "anywhere" }}>
              {change.from}
            </Box>
            <Box
              component="span"
              sx={{
                display: "inline-flex",
                alignSelf: "center",
                color: tokens.text.muted,
                "& svg": { fontSize: uiSize(11.5) },
              }}
            >
              <ArrowForwardRounded />
            </Box>
            <Box
              component="span"
              sx={{
                color: tokens.text.primary,
                fontWeight: UI_WEIGHT.strong,
                overflowWrap: "anywhere",
              }}
            >
              {change.to}
            </Box>
          </Box>
          <Box />
          <Text role="caption" tone="muted">
            {change.reason}
          </Text>
        </Box>
      ))}
    </Box>
  );
}
