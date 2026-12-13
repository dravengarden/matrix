import { TRANSCRIPT_FIRST_LINE_GLYPH_SX, TRANSCRIPT_LEADING } from "./transcriptRowChrome";
import { tokenVar } from "../ui/themes/variables";
import { UI_RADIUS } from "../ui/tokens/designTokens";
import {
  Close,
  CloudUpload,
  ExpandLess,
  HourglassEmpty,
  ExpandMore,
  Refresh,
  Undo,
  UnfoldLess,
} from "@mui/icons-material";
import {
  Box,
  Button,
  CircularProgress,
  IconButton,
  keyframes,
  Paper,
  Stack,
  Tooltip,
  Typography,
  useTheme,
} from "@mui/material";
import { useContext, useLayoutEffect, useRef, useState } from "react";
import { attachmentDisplayParts, isLoadablePreviewUrl } from "../attachments";
import {
  COMPACTING_NOTICE,
  type ContentChunk,
  isCompactionCommandText,
  isCompactionCompletionText,
} from "../derive";
import { homeForOrigin, pendingSyncAppearance, returnLabelForHome } from "../localFirstDelivery";
import { useNetworkActionState } from "../NetworkActionFeedback";
import { TranscriptMarkdown, transcriptUserBubbleInlineSx } from "./TranscriptMarkdown";
import {
  MESSAGE_PREVIEW_MAX_WIDTH_PX,
  messageBubbleLayoutSx,
  messageBubbleSurfaceSx,
  userBubbleFadeColor,
} from "../messageBubble";
import { ProtectedImage } from "../ProtectedImage";
import type { ImagePreviewHandoff } from "../imageSources";
import { ProtectedImageLightbox as ImageLightbox } from "../ProtectedImageLightbox";
import type { PendingTranscriptMessage } from "./pendingTranscriptMessage";
import {
  discardMessage,
  queuedToDraft,
  retryMessage,
  returnFailedMessage,
  useConnected,
} from "./useTranscriptStoreActions";
import { desktopSize, glyphSize } from "../surface/desktopSize";
import { SurfaceContext } from "../surface/SurfaceProfile";
import { bottomEdgeLoadingSx, compactingCardSurfaceSx } from "../thoughtSurface";
import { TranscriptFileChip } from "../TranscriptFileChip";
import {
  USER_BUBBLE_COLLAPSE_BUFFER_PX,
  USER_BUBBLE_COLLAPSE_PX,
  userBubbleShouldClamp,
} from "../userBubbleCollapse";
import { useReliableTouchTap } from "../useReliableTouchTap";

const RELATIVE_STYLE: React.CSSProperties = { position: "relative" };
export const shimmer = keyframes`
  from { background-position: 100% 0; }
  to { background-position: 0% 0; }
`;
const USER_BODY_CLAMPED_STYLE: React.CSSProperties = {
  maxHeight: USER_BUBBLE_COLLAPSE_PX,
  overflow: "hidden",
};
const USER_BODY_OPEN_STYLE: React.CSSProperties = { maxHeight: "none", overflow: "hidden" };

export function isCompactingMessage(chunks: ContentChunk[]): boolean {
  if (chunks.length === 0) return false;
  let text = "";
  for (const c of chunks) {
    if (c.type !== "text") return false;
    text += c.text;
  }
  return text.trim() === COMPACTING_NOTICE;
}

export function isCompactionCommand(chunks: ContentChunk[]): boolean {
  if (chunks.length === 0 || chunks.some((chunk) => chunk.type !== "text")) {
    return false;
  }
  const command = chunks
    .map((chunk) => (chunk.type === "text" ? chunk.text : ""))
    .join("")
    .trim();
  return isCompactionCommandText(command);
}

export function isCompactionCompletion(chunks: ContentChunk[]): boolean {
  if (chunks.length === 0 || chunks.some((chunk) => chunk.type !== "text")) {
    return false;
  }
  const text = chunks.map((chunk) => (chunk.type === "text" ? chunk.text : "")).join("");
  return isCompactionCompletionText(text);
}

// Two states, because the notice is PERSISTED in the transcript and stays in
// scrollback after compaction ends:
//   • active (`active` — it's the live tail and the turn is still busy): a
//     theme-accent shimmer + the shared activity mark = "condensing right now".
//   • done   (anything followed it / the turn is idle): a calm, static muted
//     "Context compacted" note — no infinite shimmer implying it's still going.
export function CompactingWidget({
  active,
  desktop,
}: {
  active: boolean;
  provider: string;
  providerVersion?: string | undefined;
  providerDigest?: string | undefined;
  desktop: boolean;
}): React.JSX.Element {
  const theme = useTheme();
  const muted = theme.palette.text.secondary;
  const accent = tokenVar("accent.solid");
  return (
    <Stack
      data-compacting-widget={active ? "active" : "settled"}
      data-transcript-focus-surface="true"
      direction="row"
      alignItems="flex-start"
      sx={{ ...compactingCardSurfaceSx(active, accent, theme, desktop), typography: "caption", gap: TRANSCRIPT_LEADING.gap }}
    >
      <Box component="span" data-transcript-leading-glyph sx={{ ...TRANSCRIPT_FIRST_LINE_GLYPH_SX, position: "relative", zIndex: 1 }}>
        {active ? (
          <CircularProgress size={TRANSCRIPT_LEADING.size} color="inherit" aria-label="Compacting" sx={{ color: accent }} />
        ) : (
          <UnfoldLess aria-hidden sx={{ color: muted }} />
        )}
      </Box>
      {active ? (
        <Typography
          variant="caption"
          sx={{
            fontWeight: 500,
            letterSpacing: 0.2,
            backgroundImage: `linear-gradient(100deg, ${muted} 0%, ${muted} 40%, ${tokenVar("accent.fg")} 50%, ${muted} 60%, ${muted} 100%)`,
            backgroundSize: "340% 100%",
            backgroundRepeat: "no-repeat",
            WebkitBackgroundClip: "text",
            backgroundClip: "text",
            color: "transparent",
            animation: `${shimmer} 2.6s linear infinite`,
            "@media (prefers-reduced-motion: reduce)": {
              animation: "none",
              background: "none",
              color: muted,
              WebkitTextFillColor: muted,
            },
          }}
        >
          Compacting context…
        </Typography>
      ) : (
        <Typography variant="caption" sx={{ color: muted, fontWeight: 500 }}>
          Context compacted
        </Typography>
      )}
    </Stack>
  );
}

export function TranscriptImage({ src, alt, imagePreview }: {
  src: string;
  alt: string;
  imagePreview?: ImagePreviewHandoff | undefined;
}): React.JSX.Element {
  const [preview] = useState(imagePreview);
  const [lightboxSource, setLightboxSource] = useState<string>();
  const openTap = useReliableTouchTap<HTMLImageElement>(() => setLightboxSource(preview?.url ?? src));
  return (
    <>
      {/* The pixel cap sits on this frame so the fit-content user bubble
          honours it; the image only shrinks to the frame. */}
      <Box
        data-transcript-image-frame="true"
        sx={{ maxWidth: MESSAGE_PREVIEW_MAX_WIDTH_PX, my: 0.5, mx: "auto" }}
      >
        <Box
          component={ProtectedImage}
          src={src}
          preview={preview}
          alt={alt}
          loading={src.startsWith("data:") || src.startsWith("blob:") ? undefined : "lazy"}
          {...openTap}
          sx={{
            maxWidth: "100%",
            // A portrait screenshot must remain a preview, not become a second
            // full-height viewport inside the conversation. The shared lightbox
            // owns full-resolution reading after a tap.
            maxHeight: {
              xs: "min(38dvh, 320px)",
              sm: "min(48dvh, 420px)",
              md: "min(55vh, 480px)",
            },
            objectFit: "contain",
            display: "block",
            borderRadius: 1,
            "[data-desktop-item] &": { borderRadius: `${UI_RADIUS.inset}px` },
            mx: "auto",
            cursor: "zoom-in",
            touchAction: "manipulation",
          }}
        />
      </Box>
      {lightboxSource !== undefined && (
        <ImageLightbox
          images={[{ src: lightboxSource, alt }]}
          index={0}
          onIndex={(): void => undefined}
          onClose={(): void => setLightboxSource(undefined)}
          plate={false}
        />
      )}
    </>
  );
}

export function ChunkView({
  chunk,
  invert,
  shrink = false,
  streaming = false,
  previewLinks = false,
  imagePreview,
}: {
  chunk: ContentChunk;
  invert: boolean;
  shrink?: boolean;
  /** This is the text the model is still producing. */
  streaming?: boolean;
  previewLinks?: boolean;
  imagePreview?: ImagePreviewHandoff | undefined;
}): React.JSX.Element {
  if (chunk.type === "image") {
    return <TranscriptImage src={chunk.src} alt={chunk.alt ?? ""} imagePreview={imagePreview} />;
  }
  if (chunk.type === "file") {
    return <TranscriptFileChip name={chunk.name} mimeType={chunk.mimeType} invert={invert} />;
  }
  // Conversation prose keeps wide code and tables intact: a box diagram or a
  // many-column table wrapped to a phone column is unreadable. Each block
  // scrolls sideways only when it really overflows (`hasHorizontalScroller`
  // then gives that pan to the block; prose still drives the drawer). The
  // live row window bounds how many such scrollers the peek carries.
  return <TranscriptMarkdown text={chunk.text} shrink={shrink} invert={invert} streaming={streaming} previewLinks={previewLinks} />;
}

// A user-message body that collapses when it's very tall — a pasted log / big
// snippet shouldn't flood the transcript (the reported case). Community pattern
// (Claude.ai / ChatGPT / Zed, OneReach's "show more" widget, the CSS-Tricks
// fade-read-more): clamp to a max-height, fade the cut edge to the bubble
// colour, and toggle Show more / Show less. The cap is measured off the NATURAL
// content (the inner ref isn't clamped, so the clamp can never hide its own
// toggle) and re-measured on async growth (a pasted image loading). One height
// cap + a centered text toggle behaves identically on mobile + desktop.

export function CollapsibleUserBody({
  children,
  containsImage = false,
}: {
  children: React.ReactNode;
  containsImage?: boolean;
}): React.JSX.Element {
  const [expanded, setExpanded] = useState(false);
  const [naturalHeight, setNaturalHeight] = useState<number | null>(null);
  const ref = useRef<HTMLDivElement>(null);
  useLayoutEffect(() => {
    const el = ref.current;
    if (!el || containsImage) return undefined;
    // Only collapse when there's a meaningful amount to hide (a hair over the
    // cap isn't worth a toggle) — natural height must clear the cap + a buffer.
    // ResizeObserver supplies the natural content box after layout. Reading
    // offsetHeight synchronously for every transcript row forced a style/layout
    // flush during startup, especially on slower Mobile devices.
    const ro = new ResizeObserver(([entry]) => {
      if (!entry) return;
      // Unmeasured and short bodies look identical under the initial cap.
      // Only the buffer band needs an explicit unclamp.
      const height = entry.contentRect.height;
      setNaturalHeight(height <= USER_BUBBLE_COLLAPSE_PX ? null :
        Math.min(height, USER_BUBBLE_COLLAPSE_PX + USER_BUBBLE_COLLAPSE_BUFFER_PX + 1));
    });
    ro.observe(el);
    return () => ro.disconnect();
  }, [containsImage]);
  // Cap from the first frame: short content is unaffected, while a long message
  // cannot flash fully expanded before the observer's initial delivery.
  // Images are already viewport-bounded thumbnails. Clamping their parent to
  // the text-only 200px cap is what made a portrait screenshot look like it
  // never expanded, so image messages keep their full preview.
  const measured = naturalHeight !== null;
  const clamp = userBubbleShouldClamp({
    measured,
    naturalHeight: naturalHeight ?? 0,
    expanded,
    containsImage,
  });
  const overflowing =
    measured && naturalHeight > USER_BUBBLE_COLLAPSE_PX + USER_BUBBLE_COLLAPSE_BUFFER_PX;
  return (
    <>
      <div style={RELATIVE_STYLE}>
        <div style={clamp ? USER_BODY_CLAMPED_STYLE : USER_BODY_OPEN_STYLE}>
          <div ref={ref}>{children}</div>
        </div>
        {overflowing && clamp && (
          <Box
            aria-hidden
            sx={{
              position: "absolute",
              left: 0,
              right: 0,
              bottom: 0,
              height: 44,
              pointerEvents: "none",
              background: (t) =>
                `linear-gradient(to bottom, transparent, ${userBubbleFadeColor(t)})`,
            }}
          />
        )}
      </div>
      {overflowing && !containsImage && (
        <Box sx={{ display: "flex", justifyContent: "center", mt: 0.25 }}>
          <Button
            size="small"
            disableRipple
            onClick={(): void => setExpanded((e) => !e)}
            endIcon={expanded ? <ExpandLess /> : <ExpandMore />}
            sx={{
              color: "text.primary",
              textTransform: "none",
              minWidth: 0,
              py: 0,
              opacity: 0.85,
              "& .MuiButton-endIcon": { ml: 0.25 },
              "& .MuiButton-endIcon.MuiButton-icon > :nth-of-type(1)": { fontSize: glyphSize(18) },
              "&:hover": { bgcolor: "transparent", opacity: 1 },
            }}
          >
            {expanded ? "Show less" : "Show more"}
          </Button>
        </Box>
      )}
    </>
  );
}

// An OPTIMISTIC user bubble — shown the instant you hit send (chat), before the
// daemon's user-echo confirms it. Mirrors the real user bubble (right-aligned,
// accent tint). Local persistence and transport confirmation are both visible:
// the bubble dims, a white sweep runs across it, and an explicit status line
// sits below it. `failed` → red edge + Failed + retry /
// discard. Reconciled out by cmid the moment the echo Envelope lands (same
// bubble, seamless — the dim + line vanish as it confirms).
export function OptimisticUserBubble({
  sessionId,
  message,
}: {
  sessionId: string;
  message: PendingTranscriptMessage;
}): React.JSX.Element {
  const connected = useConnected();
  const outgoing = message.outgoing;
  const appearance = outgoing ? "sending" : pendingSyncAppearance(message.status, connected);
  const failed = appearance === "failed";
  const saving = appearance === "saving";
  const sending = appearance === "sending" && !outgoing;
  const syncing = appearance === "syncing";
  const inFlight = saving || sending || syncing || outgoing !== undefined;
  const cmid = message.cmid ?? "";
  const content = attachmentDisplayParts(message.text, message.attachments);
  const returnHome = homeForOrigin(message.origin ?? "composer");
  return (
    <Stack alignItems="flex-end" spacing={0.25} sx={{ alignSelf: "stretch", maxWidth: "100%" }}>
      <Paper
        elevation={0}
        data-transcript-message-body="true"
        data-optimistic-user-bubble={outgoing ? "outgoing" : inFlight ? "in-flight" : failed ? "failed" : "settled"}
        sx={(theme) => ({
          position: "relative",
          py: { xs: 1, sm: 1.25 },
          ...transcriptUserBubbleInlineSx(theme),
          opacity: inFlight ? 0.72 : 1,
          transition: "opacity 0.2s ease",
          ...messageBubbleLayoutSx("user"),
          ...messageBubbleSurfaceSx("user", theme, failed),
          ...(inFlight && {
            "&::after": bottomEdgeLoadingSx(
              tokenVar("accent.solid"),
              tokenVar("accent.solidHover"),
              theme.palette.mode === "dark",
              { height: 12, onSolidAccent: false },
            ),
          }),
        })}
      >
        {content.length === 0 ? (
          <TranscriptMarkdown text="📎 attachment" shrink invert={false} />
        ) : (
          content.map((part, index) =>
            part.type === "text" ? (
              <TranscriptMarkdown key={`text-${index}`} text={part.text} shrink invert={false} />
            ) : part.attachment.isImage && isLoadablePreviewUrl(part.attachment.previewUrl) ? (
              <TranscriptImage
                key={`attachment-${index}-${part.attachment.id}`}
                src={part.attachment.previewUrl as string}
                alt={part.attachment.name}
              />
            ) : (
              <TranscriptFileChip
                key={`attachment-${index}-${part.attachment.id}`}
                name={part.attachment.name}
                mimeType={part.attachment.mimeType}
                invert={false}
              />
            ),
          )
        )}
      </Paper>
      {(saving || sending) && (
        <Stack
          role="status"
          aria-live="polite"
          direction="row"
          spacing={0.5}
          alignItems="center"
          sx={{ pr: 0.25 }}
        >
          <CircularProgress size={desktopSize(11)} thickness={5} sx={{ color: "text.secondary" }} />
          <Typography variant="caption" sx={{ color: "text.secondary" }}>
            {saving ? "Saving…" : "Sending…"}
          </Typography>
        </Stack>
      )}
      {outgoing && (
        <OutgoingDeliveryLine
          sessionId={sessionId}
          queuedId={message.id}
          label={outgoing.label}
          waiting={outgoing.tone === "waiting"}
          cancellable={!outgoing.departed}
        />
      )}
      {syncing && (
        <Stack
          role="status"
          aria-live="polite"
          direction="row"
          spacing={0.5}
          alignItems="center"
          sx={{ pr: 0.25 }}
        >
          <CloudUpload sx={{ fontSize: glyphSize(14), color: "var(--cb-accent-fg)" }} />
          <Typography variant="caption" sx={{ color: "var(--cb-accent-fg)" }}>
            {connected ? "Waiting for Matrix…" : "Waiting for connection…"}
          </Typography>
        </Stack>
      )}
      {failed && (
        <Stack direction="row" spacing={0.25} alignItems="center">
          <Typography variant="caption" sx={{ color: "error.main" }}>
            {message.failure ?? "Delivery not confirmed. Your message is kept here."}
          </Typography>
          <Tooltip title="Retry">
            <IconButton
              size="small"
              data-desktop-transcript-stop="action"
              aria-label="retry send"
              onClick={(): void => retryMessage(sessionId, cmid)}
            >
              <Refresh fontSize="small" />
            </IconButton>
          </Tooltip>
          <Tooltip title={returnLabelForHome(returnHome)}>
            <IconButton
              size="small"
              data-desktop-transcript-stop="action"
              aria-label={returnLabelForHome(returnHome)}
              onClick={(): void => {
                void returnFailedMessage(sessionId, cmid).catch(() => undefined);
              }}
            >
              <Undo fontSize="small" />
            </IconButton>
          </Tooltip>
          <Tooltip title="Discard">
            <IconButton
              size="small"
              data-desktop-transcript-stop="action"
              aria-label="discard message"
              onClick={(): void => {
                void discardMessage(sessionId, cmid).catch(() => undefined);
              }}
            >
              <Close fontSize="small" />
            </IconButton>
          </Tooltip>
        </Stack>
      )}
    </Stack>
  );
}

// The queue head's only home while the Hub sends it next. Say what delivery waits for
// (Machine, resources, agent start) and, while still queued, can be cancelled
// back to drafts with its text and attachments. Once the Hub took it, only
// its echo is awaited and there is nothing left to cancel.
function OutgoingDeliveryLine({
  sessionId,
  queuedId,
  label,
  waiting,
  cancellable,
}: {
  sessionId: string;
  queuedId: string;
  label: string;
  waiting: boolean;
  cancellable: boolean;
}): React.JSX.Element {
  const tone = waiting ? "warning.main" : "text.secondary";
  const desktop = useContext(SurfaceContext)?.kind === "desktop";
  const cancel = useNetworkActionState();
  return (
    <Stack direction="row" spacing={0.5} alignItems="center" sx={{ pr: 0.25, maxWidth: "100%" }}>
      <Stack
        role="status"
        aria-live="polite"
        direction="row"
        spacing={0.5}
        alignItems="center"
        sx={{ minWidth: 0, "& > svg, & > .MuiCircularProgress-root": { flexShrink: 0 } }}
      >
        {waiting ? (
          <HourglassEmpty sx={{ fontSize: glyphSize(13), color: tone }} />
        ) : (
          <CircularProgress size={desktopSize(11)} thickness={5} sx={{ color: tone }} />
        )}
        <Typography variant="caption" sx={{ color: tone, overflowWrap: "anywhere" }}>
          {label}
        </Typography>
      </Stack>
      {cancellable && (
        <Tooltip title="Cancel and keep it in Drafts">
          <Box component="span" sx={{ flexShrink: 0 }}>
            <IconButton
              size="small"
              data-desktop-transcript-stop="action"
              aria-label="Cancel and keep it in Drafts"
              aria-busy={cancel.pending || undefined}
              disabled={cancel.pending}
              onClick={(): void => {
                void cancel.run(() => queuedToDraft(sessionId, queuedId));
              }}
              sx={{
                width: desktop ? desktopSize(28) : 44,
                height: desktop ? desktopSize(28) : 44,
              }}
            >
              <Undo sx={{ fontSize: glyphSize(18) }} />
            </IconButton>
          </Box>
        </Tooltip>
      )}
    </Stack>
  );
}

/**
 * A user or assistant message in the transcript (chat card, Markdown body).
 * @ux-role view
 * @ux-usage Transcript turns; pass content chunks, never pre-rendered markup.
 * @ux-status stable
 */
