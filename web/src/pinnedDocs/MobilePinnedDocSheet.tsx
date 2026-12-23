import { ScrollEdges } from "@cowboy/app-shell";
import { Box, Stack } from "@mui/material";
import { Sheet } from "../Sheet";
import { StatusChip } from "../StatusChip";
import { Markdown } from "../Markdown";
import { Action, Notice, Text } from "../ui";
import { usePinnedDocDetail } from "./usePinnedDocDetail";
import { openMobileDoc, type MobileDocRequest } from "./navigation";
import { DOC_STATE_LABELS, reviewSnapshotOf } from "./model";
import { useMobileFilePreview } from "./useMobileFilePreview";
import { useSegmentedDocument } from "../desktop/docReview/useReviewedDocument";
import { useDocViewport } from "../desktop/docReview/useDocViewport";
import { useDocTranslation } from "../desktop/docReview/useDocTranslation";
import { BilingualDocRows } from "../desktop/docReview/BilingualDocRows";
import { translationDegradedMessage } from "../desktop/docReview/translationModel";
import type { DocumentBlock } from "../desktop/docReview/blockSegmenter";

const close = () => openMobileDoc(null);
const clearance = "var(--matrix-sheet-dock-clearance, var(--cowboy-sheet-dock-clearance, 112px))";
const NO_BLOCKS: DocumentBlock[] = [];

function SnapshotScroller({
  id,
  text,
  bilingual,
  children,
}: {
  id: string;
  text?: string;
  bilingual: boolean;
  children: React.ReactNode;
}) {
  const parsed = useSegmentedDocument(bilingual ? (text ?? "") : "", true);
  const blocks = parsed?.document?.blocks ?? NO_BLOCKS;
  const viewport = useDocViewport(blocks);
  const translation = useDocTranslation(blocks, bilingual ? "bilingual" : "en", viewport, {
    library: `doc:${id}`,
    path: id,
    text: text ?? "",
    frontmatter: true,
  });
  return (
    <Box
      ref={viewport.scrollRef}
      data-mobile-pinned-doc={id}
      sx={{
        flex: 1,
        overflow: "auto",
        minHeight: 0,
        minWidth: 0,
        px: 2,
        pt: "calc(var(--matrix-reader-top-inset, var(--cowboy-reader-top-inset, 0px)) + 20px)",
        pb: clearance,
        overflowWrap: "anywhere",
      }}
    >
      {children}
      {translation.degradedReason && bilingual && (
        <Notice tone="neutral">
          {translation.englishOnly ? "English only" : "Some text stays in English"} —{" "}
          {translationDegradedMessage(translation.degradedReason, translation.degradedMessage)}
        </Notice>
      )}
      {text !== undefined &&
        (bilingual ? (
          <BilingualDocRows
            c={{
              parsed,
              blocks,
              viewport,
              translation,
              reviewed: { text, revision: "" },
              reading: { mode: "bilingual" },
              current: -1,
              move: () => {},
            }}
          />
        ) : (
          <Markdown text={text} />
        ))}
      <ScrollEdges top={false} />
    </Box>
  );
}

function PinnedSheet({ request }: { request: Extract<MobileDocRequest, { kind: "pinned_doc" }> }) {
  const view = usePinnedDocDetail(request.id);
  const detail = view.detail;
  const snapshot = detail ? reviewSnapshotOf(detail) : undefined;
  const title = detail?.doc.title ?? "Pinned document";
  const status = detail
    ? DOC_STATE_LABELS[view.error ? "unavailable" : detail.state]
    : view.error
      ? "Unavailable"
      : "Loading…";
  return (
    <Sheet
      open
      cover
      fill
      forceSheet
      portal
      hideMobileTitle
      mobileDismiss="footer"
      onClose={close}
      islandContext={{
        title,
        meta: detail?.doc.revision_label,
        tone: detail?.state === "live" && !view.error ? "neutral" : "warning",
      }}
    >
      <SnapshotScroller
        id={request.id}
        {...(detail ? { text: detail.text } : {})}
        bilingual={request.mode === "bilingual" || request.mode === "zh"}
      >
        <Stack gap={1}>
          <Box sx={{ display: "flex", alignItems: "center", gap: 1, flexWrap: "wrap" }}>
            <StatusChip label={status} />
            <Text tone="muted">Read-only snapshot</Text>
            {snapshot?.resourceLabel && <StatusChip label={snapshot.resourceLabel} />}
            {snapshot?.externalUrl && (
              <a href={snapshot.externalUrl} target="_blank" rel="noopener noreferrer">
                Open external resource
              </a>
            )}
            {detail?.review_projection?.delegated && (
              <StatusChip
                label={
                  detail.review_projection.approval_target_session_id
                    ? `Approves via Planner (${detail.review_projection.approval_target_session_id})`
                    : (detail.review_projection.approval_target_reason ?? "Planner unavailable")
                }
              />
            )}
          </Box>
          {detail?.snapshot_truncated && <Notice tone="warning">Snapshot truncated</Notice>}
          {(view.error || detail?.diagnostic) && (
            <Notice tone="warning" action={<Action onClick={() => void view.read()}>Retry</Action>}>
              {view.error ?? detail?.diagnostic}
            </Notice>
          )}
          {!detail && !view.error && <Text tone="muted">Opening pinned document…</Text>}
        </Stack>
      </SnapshotScroller>
    </Sheet>
  );
}

function FileSheet({ request }: { request: Extract<MobileDocRequest, { kind: "file" }> }) {
  const view = useMobileFilePreview(request.sessionId, request.path);
  return (
    <Sheet
      open
      cover
      forceSheet
      portal
      hideMobileTitle
      mobileDismiss="footer"
      onClose={close}
      islandContext={{ title: request.path, status: "Read-only file" }}
    >
      <Box sx={{ pb: clearance, minWidth: 0, overflowWrap: "anywhere" }}>
        {view?.error ? (
          <Notice tone="warning">{view.error}</Notice>
        ) : view?.value?.encoding === "utf8" ? (
          <Markdown text={view.value.text} />
        ) : (
          <Text tone="muted">
            {view?.value ? "Binary file cannot be shown as Markdown." : "Opening file…"}
          </Text>
        )}
      </Box>
    </Sheet>
  );
}

export default function MobilePinnedDocSheet({ request }: { request: MobileDocRequest }) {
  return request.kind === "pinned_doc" ? (
    <PinnedSheet key={request.id} request={request} />
  ) : (
    <FileSheet key={request.path} request={request} />
  );
}
