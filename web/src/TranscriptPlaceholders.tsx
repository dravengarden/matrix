import { Box } from "@mui/material";
import { InlineHandoffStatusStrip } from "./InlineHandoffStatusStrip";
import { PreparingConversation } from "./PreparingConversation";
import { providerPresentation } from "./providerPresentation";
import { useConversationEmptyMode } from "./useTranscriptAuxStore";
import {
  type ConversationEmptyContext,
  type ConversationEmptyKind,
  ConversationEmptyView,
  fallbackConversationContext,
  focusPrimaryComposer,
  ScrollbackLoadingSkeleton,
  TranscriptLoadingFill,
  TranscriptSkeleton,
} from "./transcript/TranscriptEmptyViews";
import { LoadingSurface, UI_MOTION } from "./ui";

export {
  ConversationEmptyView,
  fallbackConversationContext,
  focusPrimaryComposer,
  ScrollbackLoadingSkeleton,
  TranscriptLoadingFill,
  TranscriptSkeleton,
  type ConversationEmptyContext,
  type ConversationEmptyKind,
};

export function ConversationEmptyState(props: {
  sessionId: string;
  kind: ConversationEmptyKind;
  preparing: boolean;
  sleeping?: boolean;
  crashDetail?: string | null;
  context: ConversationEmptyContext;
  desktop: boolean;
}): React.JSX.Element {
  const { sessionId, kind, sleeping = false, crashDetail = null, context } = props;
  const location = [context.project, context.machine].filter(Boolean).join(" on ");
  const emptyMode = useConversationEmptyMode(sessionId, kind);
  if (emptyMode === "lineage" && kind !== "cleared") {
    // `TranscriptContent` keeps the inherited conversation mounted above this
    // strip, so it stays put when the first message replaces the strip.
    return (
      <Box
        data-lineage-empty-continuation={kind}
        data-conversation-empty-state={kind}
        sx={{ display: "flex", flexDirection: "column", width: "100%", minWidth: 0, pb: 1.5 }}
      >
        <InlineHandoffStatusStrip
          sessionId={sessionId}
          kind={kind}
          location={location}
          agent={providerPresentation(context.provider, context.providerVersion, context.providerDigest).agent}
          sleeping={sleeping}
          crashDetail={crashDetail}
        />
      </Box>
    );
  }
  if (kind === "blocked") {
    return (
      <PreparingConversation
        sessionId={sessionId}
        location={location}
        blocked={{ detail: crashDetail }}
      />
    );
  }
  if (kind === "preparing" && emptyMode === "committed") {
    return <PreparingConversation sessionId={sessionId} location={location} />;
  }
  return <ConversationEmptyView {...props} emptyMode={emptyMode} />;
}

export function TranscriptViewportRestoreMask({ padding, provider, providerVersion, providerDigest }: {
  padding: number;
  provider: string;
  providerVersion?: string | undefined;
  providerDigest?: string | undefined;
}): React.JSX.Element {
  return (
    <LoadingSurface name="viewport_restore" delayMs={UI_MOTION.asyncSpinnerDelayMs}>
      <Box
        data-transcript-viewport-restore
        role="status"
        aria-live="polite"
        aria-label="Restoring conversation position"
        sx={{
          position: "absolute",
          inset: 0,
          zIndex: 1,
          overflow: "hidden",
          px: `${padding}px`,
          py: 2,
          bgcolor: "background.default",
          pointerEvents: "none",
        }}
      >
        <TranscriptSkeleton
          desktop
          provider={provider}
          providerVersion={providerVersion}
          providerDigest={providerDigest}
        />
      </Box>
    </LoadingSurface>
  );
}
