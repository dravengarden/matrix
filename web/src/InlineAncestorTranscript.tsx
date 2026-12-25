import { Box, Button, CircularProgress, Typography } from "@mui/material";
import HistoryRounded from "@mui/icons-material/HistoryRounded";
import { useCallback, useMemo, useState } from "react";
import { ContinuityDivider } from "./ContinuityDivider";
import { derive, type RenderItem } from "./derive";
import { groupToolRuns } from "./deriveChunks";
import { ReadOnlyAncestorItemView } from "./ReadOnlyAncestorItemView";
import { SessionContinuedFrom } from "./SessionContextCue";
import { setSticky } from "./stickyStore";
import { ToolGroupHeading } from "./tools/ToolGroupHeading";
import { ToolCard, ToolRunCard } from "./TranscriptItems";
import { delayedLoadingReveal } from "./transcript/TranscriptEmptyViews";
import { toolRunRows } from "./transcript/transcriptToolRun";
import { useSessionFromList } from "./useTranscriptAuxStore";
import { ToolDetailsBrowser } from "./ToolDetailsBrowser";
import { toolRuns } from "./tools/runs";
import {
  CONVERSATION_SKELETON_TURNS,
  shouldPaintTranscriptLifecycle,
} from "./transcriptLoadingPresentation";
import { type LoadedAncestorSegment, useSessionLineage } from "./useSessionLineage";
import { desktopSize, glyphSize } from "./surface/desktopSize";
import { LoadingLine, LoadingSurface, SkeletonConversation, UI_MOTION, UI_RADIUS } from "./ui";

const INITIAL_SEGMENT_ITEMS = 40;
const SEGMENT_ITEMS_STEP = 60;
const ANCESTOR_SKELETON_TURNS = CONVERSATION_SKELETON_TURNS.slice(0, 3);

function AncestorHistorySkeleton({ desktop }: { desktop: boolean }): React.JSX.Element {
  return (
    <LoadingSurface name="ancestor_history" delayMs={UI_MOTION.asyncSpinnerDelayMs}>
      <Box
        data-ancestor-loading-skeleton
        role="status"
        aria-live="polite"
        aria-label="Loading previous conversation"
        sx={{
          display: "flex",
          flexDirection: "column",
          gap: desktop ? 1.5 : 1.25,
          pt: desktop ? 1.5 : 1,
          pb: 0.75,
          width: "100%",
          minWidth: 0,
          ...delayedLoadingReveal(UI_MOTION.asyncSpinnerDelayMs),
        }}
      >
        <LoadingLine label="Loading previous conversation…" tone="neutral" size="xs" />
        <SkeletonConversation
          turns={ANCESTOR_SKELETON_TURNS}
          compact={!desktop}
          fadeEdge="top"
        />
      </Box>
    </LoadingSurface>
  );
}

/** The live transcript's own tool run, so a successor's inherited rows sit
 * exactly where the source showed them. */
function AncestorToolRun({
  group,
  prefix,
  desktop,
  selectedToolKey,
  onOpenTool,
}: {
  group: readonly RenderItem[];
  prefix: string;
  desktop: boolean;
  selectedToolKey: string | null;
  onOpenTool: (key: string) => void;
}): React.JSX.Element {
  return (
    <ToolRunCard>
      {toolRunRows(group).reverse().map(({ item, groupCount, groupOutcome, groupTone, ...row }) => (
        <Box
          key={item.key}
          data-ancestor-item={`${prefix}${item.key}`}
          sx={{ display: "flex", flexDirection: "column" }}
        >
          {!desktop && groupCount !== undefined && (
            <ToolGroupHeading item={item} groupCount={groupCount} groupOutcome={groupOutcome} groupTone={groupTone} mobile />
          )}
          <ToolCard
            item={item}
            desktop={desktop}
            selected={selectedToolKey === `${prefix}${item.key}`}
            onOpen={onOpenTool}
            grouped
            {...row}
            groupCount={desktop ? groupCount : undefined}
            groupOutcome={desktop ? groupOutcome : undefined}
            groupTone={desktop ? groupTone : undefined}
          />
        </Box>
      ))}
    </ToolRunCard>
  );
}

function AncestorSegmentBlock({
  childSessionId,
  segment,
  childProvider,
  desktop,
  selectedToolKey,
  revealAll,
  onSelectTool,
}: {
  childSessionId: string;
  segment: LoadedAncestorSegment;
  childProvider?: string | undefined;
  desktop: boolean;
  selectedToolKey: string | null;
  revealAll: boolean;
  onSelectTool: (segmentId: string, itemKey: string) => void;
}): React.JSX.Element {
  const [visibleLimit, setVisibleLimit] = useState(INITIAL_SEGMENT_ITEMS);
  const items = useMemo(
    () =>
      derive(segment.events).filter(
        (item) =>
          item.kind !== "forked" &&
          !(item.kind === "lifecycle" && !shouldPaintTranscriptLifecycle(item.status)),
      ),
    [segment.events],
  );
  const hiddenCount = revealAll ? 0 : Math.max(0, items.length - visibleLimit);
  const visibleItems = useMemo(
    () => (hiddenCount > 0 ? items.slice(hiddenCount) : items),
    [hiddenCount, items],
  );
  const groups = useMemo(() => groupToolRuns(visibleItems), [visibleItems]);
  const openTool = useCallback(
    (key: string): void => onSelectTool(segment.hop.session_id, key),
    [onSelectTool, segment.hop.session_id],
  );
  const prefix = `anc:${segment.hop.depth}:${segment.hop.session_id}:`;

  return (
    <Box data-ancestor-segment={segment.hop.session_id} sx={{ display: "flex", flexDirection: "column" }}>
      {hiddenCount > 0 && (
        <Box sx={{ display: "flex", justifyContent: "center", py: 0.5 }}>
          <Button
            size="small"
            variant="text"
            data-ancestor-reveal-more
            onClick={(): void => setVisibleLimit((limit) => limit + SEGMENT_ITEMS_STEP)}
            sx={{ borderRadius: `${UI_RADIUS.control}px`, textTransform: "none", fontSize: "0.75rem", color: "text.secondary" }}
          >
            Show {Math.min(SEGMENT_ITEMS_STEP, hiddenCount)} earlier items ({hiddenCount} hidden)
          </Button>
        </Box>
      )}
      {segment.loading && visibleItems.length === 0 && !segment.error && (
        <AncestorHistorySkeleton desktop={desktop} />
      )}
      {segment.error && (
        <Typography variant="caption" color="error" sx={{ textAlign: "center", py: 0.75 }}>
          {segment.error}
        </Typography>
      )}
      {groups.map((group) => {
        const item = group[0]!;
        return item.kind === "tool" ? (
          <AncestorToolRun
            key={`${prefix}${item.key}`}
            group={group}
            prefix={prefix}
            desktop={desktop}
            selectedToolKey={selectedToolKey}
            onOpenTool={openTool}
          />
        ) : (
          <Box
            key={`${prefix}${item.key}`}
            data-ancestor-item={`${prefix}${item.key}`}
            sx={{ py: 0.625, display: "flex", flexDirection: "column" }}
          >
            <ReadOnlyAncestorItemView
              item={item}
              originSessionId={segment.hop.session_id}
              provider={segment.hop.provider}
              desktop={desktop}
              selectedToolKey={null}
              onOpenTool={openTool}
            />
          </Box>
        );
      })}
      <ContinuityDivider
        hop={segment.hop}
        childSessionId={childSessionId}
        childProvider={childProvider}
      />
    </Box>
  );
}

/** Renders inherited read-only ancestor conversation segments inline above a
 *  forked or replaced session's own messages, with a local read-only tool
 *  details drawer, bounded item windowing, and on-demand pagination. */
export function InlineAncestorTranscript({
  sessionId,
  desktop,
}: {
  sessionId: string;
  desktop: boolean;
}): React.JSX.Element | null {
  const session = useSessionFromList(sessionId);
  const hasLineage = Boolean(session?.forked_from || session?.continued_from);
  const { lineage, segments, loadingLineage, hasEarlier, loadingEarlier, loadEarlier } =
    useSessionLineage(sessionId, hasLineage);
  const [selectedTool, setSelectedTool] = useState<{ segmentId: string; itemKey: string } | null>(
    null,
  );
  const [revealedSegments, setRevealedSegments] = useState<ReadonlySet<string>>(() => new Set());

  const selectTool = useCallback(
    (segmentId: string, itemKey: string): void => setSelectedTool({ segmentId, itemKey }),
    [],
  );

  const selectedSegment = selectedTool
    ? segments.find((seg) => seg.hop.session_id === selectedTool.segmentId)
    : undefined;
  const selectedItems = useMemo(
    () => (selectedSegment ? derive(selectedSegment.events) : []),
    [selectedSegment],
  );
  const selectedRuns = useMemo(() => toolRuns(selectedItems), [selectedItems]);
  const selectedToolKey = selectedTool && selectedSegment
    ? `anc:${selectedSegment.hop.depth}:${selectedSegment.hop.session_id}:${selectedTool.itemKey}`
    : null;

  if (!hasLineage) return null;

  // Detached display lineage (after Clear on this branch) intentionally stays clean.
  if (!loadingLineage && (!lineage || lineage.hops.length === 0)) {
    if (lineage?.display_detached) return null;
    return <SessionContinuedFrom sessionId={sessionId} />;
  }

  return (
    <Box
      data-inline-ancestor-transcript={sessionId}
      sx={{ display: "flex", flexDirection: "column", width: "100%", minWidth: 0 }}
    >
      {hasEarlier && (
        <Box sx={{ display: "flex", justifyContent: "center", pt: 1, pb: 0.75 }}>
          <Button
            size="small"
            variant="outlined"
            disabled={loadingEarlier}
            startIcon={
              loadingEarlier
                ? <CircularProgress size={desktopSize(13)} color="inherit" />
                : <HistoryRounded sx={{ fontSize: glyphSize(15) }} />
            }
            onClick={loadEarlier}
            sx={{ borderRadius: `${UI_RADIUS.control}px`, textTransform: "none", px: 1.5, minHeight: 32 }}
          >
            {loadingEarlier ? "Loading earlier messages…" : "Load earlier messages"}
          </Button>
        </Box>
      )}
      {loadingLineage && segments.length === 0 && (
        <AncestorHistorySkeleton desktop={desktop} />
      )}
      {segments.map((segment, index) => (
        <AncestorSegmentBlock
          key={`${segment.hop.depth}:${segment.hop.session_id}`}
          childSessionId={sessionId}
          segment={segment}
          childProvider={
            index === segments.length - 1
              ? session?.provider
              : segments[index + 1]?.hop.provider
          }
          desktop={desktop}
          selectedToolKey={selectedToolKey}
          revealAll={revealedSegments.has(segment.hop.session_id)}
          onSelectTool={selectTool}
        />
      ))}
      {selectedTool && selectedSegment && (
        <ToolDetailsBrowser
          items={selectedItems}
          runs={selectedRuns}
          selectedKey={selectedTool.itemKey}
          provider={selectedSegment.hop.provider}
          desktop={desktop}
          historyComplete={selectedSegment.reachedStart}
          onSelect={(key): void => setSelectedTool({ segmentId: selectedSegment.hop.session_id, itemKey: key })}
          onClose={(): void => setSelectedTool(null)}
          onLocate={(key): void => {
            setSelectedTool(null);
            setSticky(sessionId, false);
            const segId = selectedSegment.hop.session_id;
            const depth = selectedSegment.hop.depth;
            setRevealedSegments((prev) => (prev.has(segId) ? prev : new Set([...prev, segId])));
            requestAnimationFrame(() => {
              const target = document.querySelector(`[data-ancestor-item="anc:${depth}:${segId}:${key}"]`);
              target?.scrollIntoView({ behavior: "smooth", block: "center" });
            });
          }}
        />
      )}
    </Box>
  );
}
