import { UI_RADIUS } from "./ui/tokens/designTokens";
import { TRANSCRIPT_BRAND_ICON_SX, TRANSCRIPT_FIRST_LINE_GLYPH_SX, TRANSCRIPT_LEADING } from "./transcript/transcriptRowChrome";
import { useState } from "react";
import { Box, Button, Stack, Typography, useTheme } from "@mui/material";
import { ExpandLess, ExpandMore } from "@mui/icons-material";
import type { ContentChunk, PromptOrigin } from "./derive";
import { TranscriptMarkdown } from "./transcript/TranscriptMarkdown";
import { runtimePromptPresentation } from "./promptOrigin";
import {
  agentOriginDisplayName,
  agentOriginSourceLabel,
  matrixOriginCaption,
  originProviderId,
} from "./promptOriginPresentation";
import { ProviderIcon } from "./ProviderIcon";
import { parseCallNotice } from "./callNotice";
import { CallNoticeLine } from "./CallNoticeLine";
import { providerVisual } from "./providerVisual";

function messageText(chunks: ContentChunk[]): string {
  return chunks
    .filter((chunk): chunk is Extract<ContentChunk, { type: "text" }> =>
      chunk.type === "text"
    )
    .map((chunk) => chunk.text)
    .join("");
}

function CowboyOriginNote({
  origin,
  text,
}: {
  origin: PromptOrigin;
  text: string;
}): React.JSX.Element {
  return (
    <Box
      data-prompt-origin-actor="cowboy"
      data-prompt-origin-source={origin.source}
      sx={{
        alignSelf: "flex-end",
        maxWidth: { xs: "92%", sm: "80%" },
        display: "flex",
        flexDirection: "column",
        alignItems: "flex-end",
        gap: 0.5,
        py: 0.5,
      }}
    >
      <Typography variant="caption" color="text.secondary" sx={{ fontWeight: 600 }}>
        {matrixOriginCaption(origin)}
      </Typography>
      <Box
        data-transcript-focus-surface="true"
        sx={(theme) => ({
          width: "100%",
          px: 1.25,
          py: 0.75,
          borderRadius: `${UI_RADIUS.control}px`,
          border: `1px solid ${theme.palette.divider}`,
          bgcolor: theme.palette.background.paper,
          boxShadow: theme.palette.mode === "dark"
            ? "0 1px 3px color-mix(in oklch, var(--cb-surface-canvas) 28%, transparent), inset 0 1px 0 var(--cb-border-specular)"
            : "0 2px 7px color-mix(in oklch, var(--cb-text-primary) 3.2%, transparent), 0 1px 2px color-mix(in oklch, var(--cb-text-primary) 4.5%, transparent)",
          color: "text.secondary",
          // Message text: rem follows the global font size on every surface.
          fontSize: "0.8125rem",
        })}
      >
        <TranscriptMarkdown text={text} kind="note" />
      </Box>
    </Box>
  );
}

function AgentOriginNote({
  origin,
  text,
  provider,
  providerVersion,
  providerDigest,
}: {
  origin: PromptOrigin;
  text: string;
  provider: string;
  providerVersion?: string | undefined;
  providerDigest?: string | undefined;
}): React.JSX.Element {
  const theme = useTheme();
  const [detailsOpen, setDetailsOpen] = useState(false);
  const providerId = originProviderId(origin, provider);
  const exactVersion = providerId === provider ? providerVersion : undefined;
  const exactDigest = providerId === provider ? providerDigest : undefined;
  const visual = providerVisual(
    providerId,
    theme.palette.mode,
    exactVersion,
    exactDigest,
  );
  const presented = runtimePromptPresentation(text, origin);
  const name = agentOriginDisplayName(providerId, exactVersion, exactDigest);
  const source = agentOriginSourceLabel(origin);
  const hasDetails = Boolean(presented.raw && presented.raw !== presented.title);
  const mark = (
    <ProviderIcon
      provider={providerId}
      providerVersion={exactVersion}
      providerDigest={exactDigest}
      sx={{ fontSize: TRANSCRIPT_LEADING.brandSize }}
    />
  );

  return (
    <Box
      data-prompt-origin-actor="agent"
      data-prompt-origin-source={origin.source}
      data-prompt-origin-provider={providerId}
      aria-label={`${name} ${source} update`}
      sx={{
        alignSelf: "stretch",
        py: 0.25,
      }}
    >
      <Box
        data-transcript-focus-surface="true"
        sx={(theme) => ({
          px: TRANSCRIPT_LEADING.inset,
          py: 0.875,
          borderRadius: `${UI_RADIUS.control}px`,
          bgcolor: theme.palette.background.paper,
          boxShadow: theme.palette.mode === "dark"
            ? "0 1px 3px color-mix(in oklch, var(--cb-surface-canvas) 28%, transparent), inset 0 1px 0 var(--cb-border-specular)"
            : "0 2px 7px color-mix(in oklch, var(--cb-text-primary) 3.2%, transparent), 0 1px 2px color-mix(in oklch, var(--cb-text-primary) 4.5%, transparent)",
          color: "text.primary",
        })}
      >
        <Stack direction="row" alignItems="flex-start" sx={{ minWidth: 0, gap: TRANSCRIPT_LEADING.gap, typography: "caption" }}>
          <Box
            aria-hidden
            data-transcript-leading-glyph
            sx={{
              ...TRANSCRIPT_FIRST_LINE_GLYPH_SX,
              color: visual.primary,
              "& > .MuiSvgIcon-root": TRANSCRIPT_BRAND_ICON_SX,
            }}
          >
            {mark ?? (
              <Typography component="span" sx={{ fontSize: TRANSCRIPT_LEADING.brandSize, fontWeight: 700, lineHeight: 1 }}>
                {name.slice(0, 1)}
              </Typography>
            )}
          </Box>
          <Typography
            variant="caption"
            sx={{ fontWeight: 700, color: "text.primary", letterSpacing: "0.01em" }}
          >
            {name}
          </Typography>
          <Typography variant="caption" sx={{ color: "text.disabled" }}>
            {source}
          </Typography>
        </Stack>
        <Stack
          direction="row"
          spacing={1}
          alignItems="center"
          sx={{ mt: 0.5, minWidth: 0 }}
        >
          <Typography
            variant="body2"
            sx={{ flex: 1, minWidth: 0, fontWeight: 600, lineHeight: "inherit" }}
          >
            {presented.title || text}
          </Typography>
          {hasDetails && (
            <Button
              size="small"
              disableRipple
              aria-expanded={detailsOpen}
              onClick={(): void => setDetailsOpen((open) => !open)}
              endIcon={detailsOpen ? <ExpandLess /> : <ExpandMore />}
              sx={{
                flexShrink: 0,
                minWidth: 0,
                px: 0.5,
                color: "text.secondary",
                textTransform: "none",
                fontWeight: 600,
                "& .MuiButton-endIcon": { ml: 0.25 },
                "& .MuiButton-endIcon > svg": { fontSize: "1.15rem" },
                "&:hover": { bgcolor: "transparent", color: "text.primary" },
              }}
            >
              {detailsOpen ? "Hide" : "Details"}
            </Button>
          )}
        </Stack>
        {hasDetails && detailsOpen && (
          <Box
            component="pre"
            sx={{
              m: 0,
              mt: 0.75,
              whiteSpace: "pre-wrap",
              wordBreak: "break-word",
              fontFamily: "ui-monospace, SFMono-Regular, Menlo, monospace",
              fontSize: "0.78em",
              lineHeight: 1.45,
              color: "text.secondary",
            }}
          >
            {presented.raw}
          </Box>
        )}
      </Box>
    </Box>
  );
}

export function PromptOriginNote({
  origin,
  chunks,
  provider,
  providerVersion,
  providerDigest,
}: {
  origin: PromptOrigin;
  chunks: ContentChunk[];
  provider: string;
  providerVersion?: string | undefined;
  providerDigest?: string | undefined;
}): React.JSX.Element {
  const text = messageText(chunks);
  const notice = origin.actor === "cowboy" && origin.source === "managed_call"
    ? parseCallNotice(text)
    : null;
  if (notice) {
    return (
      <Box
        data-prompt-origin-actor="cowboy"
        data-prompt-origin-source={origin.source}
        data-transcript-focus-surface="true"
        sx={{
          alignSelf: "stretch",
          py: 0.25,
          // The sole child is the CallNoticeLine card. Keep Desktop's
          // spacing outside the marked surface and match its radius.
          "[data-desktop-item] &": { display: "flex", py: 0, my: 0.25, borderRadius: `${UI_RADIUS.control}px`, "& > [data-call-notice]": { borderRadius: "inherit" } },
        }}
      >
        <CallNoticeLine notice={notice} />
      </Box>
    );
  }
  if (origin.actor === "agent") {
    return (
      <AgentOriginNote
        origin={origin}
        text={text}
        provider={provider}
        providerVersion={providerVersion}
        providerDigest={providerDigest}
      />
    );
  }
  return <CowboyOriginNote origin={origin} text={text} />;
}
