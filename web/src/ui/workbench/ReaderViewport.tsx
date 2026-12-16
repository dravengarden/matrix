import { Box, ButtonBase, type SxProps, type Theme } from "@mui/material";
import type { ReactNode } from "react";
import { UI_FONT_FAMILY, UI_RADIUS, type UiDensity, uiSize, UI_TYPE } from "../tokens/designTokens";
import { Action } from "../primitives/Action";
import { Divider, Surface, Text } from "../primitives/layout";
import { StatusBadge } from "../primitives/StatusBadge";
import { StatusGlyph } from "../primitives/StatusGlyph";
import { useUiTokens } from "../primitives/useUiTokens";

export interface DocAnnotation {
  readonly id: string;
  readonly quote: string;
  readonly section: string;
  readonly comment: string;
  readonly status: "draft" | "resolved" | "detached";
}

export interface AnnotationCardProps {
  annotation: DocAnnotation;
  active?: boolean | undefined;
  onSelect?: (() => void) | undefined;
  onResolve?: (() => void) | undefined;
  onRemove?: (() => void) | undefined;
}

/**
 * Google-Docs-style margin annotation card shared by Plan Review, Pop-out
 * Reply Review, Draft/Canvas, and Lasso Artifact Review.
 */
export function AnnotationCard({
  annotation,
  active = false,
  onSelect,
  onResolve,
  onRemove,
}: AnnotationCardProps): React.JSX.Element {
  const tokens = useUiTokens();

  return (
    <Surface
      variant={active ? "elevated" : "panel"}
      radius="control"
      sx={{
        p: uiSize(10),
        borderColor: active ? tokens.accent.softBorder : tokens.border.subtle,
        boxShadow: active ? `0 0 0 1px ${tokens.accent.focusHalo}` : tokens.shadow.control,
        display: "flex",
        flexDirection: "column",
        gap: uiSize(6),
      }}
    >
      <Box
        sx={{
          display: "flex",
          alignItems: "center",
          justifyContent: "space-between",
          gap: uiSize(6),
        }}
      >
        <Box sx={{ display: "flex", alignItems: "center", gap: uiSize(6), minWidth: 0 }}>
          {/* Every annotation state is a glyph (L20): never a word pill
              beside a glyph for its sibling states. */}
          <StatusGlyph
            size={12}
            status={
              annotation.status === "resolved"
                ? "done"
                : annotation.status === "detached"
                  ? "detached"
                  : "waiting"
            }
            label={
              annotation.status === "resolved"
                ? "Resolved"
                : annotation.status === "detached"
                  ? "Detached"
                  : "Pending"
            }
          />
          <Text role="micro" tone="muted" truncate>
            {annotation.section}
          </Text>
        </Box>
        {onRemove ? (
          <ButtonBase
            aria-label="Delete comment"
            onClick={onRemove}
            sx={{
              color: tokens.text.muted,
              fontSize: UI_TYPE.md,
              px: uiSize(4),
              borderRadius: "4px",
              "&:hover": { color: tokens.text.primary },
            }}
          >
            ×
          </ButtonBase>
        ) : null}
      </Box>

      <ButtonBase
        onClick={onSelect}
        sx={{
          display: "block",
          textAlign: "left",
          px: uiSize(8),
          py: uiSize(4),
          borderRadius: `${String(UI_RADIUS.inset)}px`,
          bgcolor: tokens.accent.focusFill,
          color: tokens.text.secondary,
          fontFamily: UI_FONT_FAMILY.reading,
          fontSize: UI_TYPE.md,
          fontStyle: "italic",
          lineHeight: 1.35,
        }}
      >
        {`“${annotation.quote}”`}
      </ButtonBase>

      <Text role="body" sx={{ fontSize: UI_TYPE.md }}>
        {annotation.comment}
      </Text>

      {onResolve && annotation.status === "draft" ? (
        <Box sx={{ display: "flex", justifyContent: "flex-end" }}>
          <Action variant="ghost" onClick={onResolve}>
            Mark resolved
          </Action>
        </Box>
      ) : null}
    </Surface>
  );
}

export interface ReviewTrayProps {
  pendingCount: number;
  targetLabel: string;
  revisionTag?: string | undefined;
  density?: UiDensity | undefined;
  onSendComments: () => void;
  onApprove?: (() => void) | undefined;
  onSaveDraft?: (() => void) | undefined;
  sx?: SxProps<Theme> | undefined;
}

/**
 * Shared batch-review submission bar for both `DocReviewSurface` and
 * `CodeReviewSurface`. Saving individual notes stays local; clicking Send
 * packages all pending annotations via `AgentBridge` into one prompt.
 */
export function ReviewTray({
  pendingCount,
  targetLabel,
  revisionTag,
  density = "compact",
  onSendComments,
  onApprove,
  onSaveDraft,
  sx,
}: ReviewTrayProps): React.JSX.Element {
  const tokens = useUiTokens();

  return (
    <Box
      data-ui-review-tray=""
      sx={[
        {
          display: "flex",
          alignItems: "center",
          justifyContent: "space-between",
          gap: uiSize(8),
          flexWrap: "wrap",
          px: uiSize(12),
          py: uiSize(8),
          bgcolor: tokens.surface.subtle,
          borderTop: `1px solid ${tokens.border.subtle}`,
          flexShrink: 0,
        },
        ...(Array.isArray(sx) ? sx : sx ? [sx] : []),
      ]}
    >
      <Box sx={{ display: "flex", alignItems: "center", gap: uiSize(8), minWidth: 0 }}>
        <StatusBadge
          label={`${String(pendingCount)} pending`}
          tone={pendingCount > 0 ? "accent" : "neutral"}
          dot={pendingCount > 0}
        />
        <Text role="caption" tone="secondary" truncate>
          {`Target: ${targetLabel}`}
        </Text>
        {revisionTag ? <StatusBadge label={revisionTag} tone="neutral" mono size="xs" /> : null}
      </Box>

      <Box sx={{ display: "flex", alignItems: "center", gap: uiSize(6), flexShrink: 0 }}>
        {onSaveDraft ? (
          <Action variant="ghost" density={density} onClick={onSaveDraft}>
            Save to Drafts
          </Action>
        ) : null}
        <Action
          variant={pendingCount > 0 ? "primary" : "secondary"}
          density={density}
          disabled={pendingCount === 0}
          shortcut={density === "touch" ? undefined : "⌘↵"}
          onClick={onSendComments}
        >
          {pendingCount > 0 ? `Send ${String(pendingCount)} ${pendingCount === 1 ? "comment" : "comments"}` : "Send comments"}
        </Action>
        {onApprove ? (
          <Action variant="secondary" density={density} onClick={onApprove}>
            Approve
          </Action>
        ) : null}
      </Box>
    </Box>
  );
}

export interface ReaderViewportProps {
  header?: ReactNode | undefined;
  marginRail?: ReactNode | undefined;
  footer?: ReactNode | undefined;
  children: ReactNode;
  sx?: SxProps<Theme> | undefined;
}

/**
 * Editorial reading surface with comfortable line length, optional Google-Docs
 * margin annotation rail on wide viewports, and pinned bottom `ReviewTray`.
 */
export function ReaderViewport({
  header,
  marginRail,
  footer,
  children,
  sx,
}: ReaderViewportProps): React.JSX.Element {
  const tokens = useUiTokens();

  return (
    <Box
      data-ui-reader-viewport=""
      sx={[
        {
          display: "flex",
          flexDirection: "column",
          flex: 1,
          minHeight: 0,
          minWidth: 0,
          bgcolor: tokens.surface.canvas,
        },
        ...(Array.isArray(sx) ? sx : sx ? [sx] : []),
      ]}
    >
      {header ? (
        <>
          <Box sx={{ px: uiSize(16), py: uiSize(10), bgcolor: tokens.surface.subtle }}>
            {header}
          </Box>
          <Divider />
        </>
      ) : null}
      <Box
        sx={{
          flex: 1,
          minHeight: 0,
          overflowY: "auto",
          display: "flex",
          gap: uiSize(18),
          px: uiSize(16),
          py: uiSize(14),
        }}
      >
        <Box
          sx={{
            flex: 1,
            minWidth: 0,
            maxWidth: marginRail ? "none" : uiSize(1120),
            mx: marginRail ? 0 : "auto",
            fontFamily: UI_FONT_FAMILY.reading,
            lineHeight: "var(--matrix-reading-line-height, var(--cowboy-reading-line-height, 1.6))",
          }}
        >
          {children}
        </Box>
        {marginRail ? (
          <Box
            sx={{
              width: uiSize(272),
              flexShrink: 0,
              display: "flex",
              flexDirection: "column",
              gap: uiSize(8),
              borderRadius: `${String(UI_RADIUS.control)}px`,
            }}
          >
            {marginRail}
          </Box>
        ) : null}
      </Box>
      {footer}
    </Box>
  );
}
