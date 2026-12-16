import { Box, Button, Typography } from "@mui/material";
import type { Attachment } from "../attachments";
import { Sheet } from "../Sheet";
import { useEffect, useRef, useState } from "react";
import type { DraftDocument, DraftSnapshotSummary } from "./model";
import { documentNotice } from "./DocumentNotifications";
import { draftRepository } from "./store";

export interface DraftHistoryPreview {
  summary: DraftSnapshotSummary;
  document: DraftDocument | null;
  error: string | null;
}

export function useDraftHistory({
  documentId,
  flush,
  onError,
}: {
  documentId: string;
  flush: () => Promise<void>;
  onError: (message: string) => void;
}) {
  // The History list carries no content; a version's text and attachments
  // arrive when it is opened, or earlier by a low-priority prefetch.
  const [history, setHistory] = useState<readonly DraftSnapshotSummary[] | null>(null);
  const [historyLoading, setHistoryLoading] = useState(false);
  const [historyPreview, setHistoryPreview] = useState<DraftHistoryPreview | null>(null);
  const historyPrefetch = useRef<AbortController | null>(null);

  useEffect(
    () => () => {
      historyPrefetch.current?.abort();
    },
    [documentId],
  );

  const closeHistory = (): void => {
    historyPrefetch.current?.abort();
    setHistory(null);
    setHistoryPreview(null);
  };

  const previewVersion = (summary: DraftSnapshotSummary): void => {
    setHistoryPreview({ summary, document: null, error: null });
    void draftRepository()
      .historySnapshot(documentId, summary.revision)
      .then(
        (document) =>
          setHistoryPreview((open) =>
            open?.summary.revision === summary.revision ? { ...open, document } : open,
          ),
        (cause: Error) =>
          setHistoryPreview((open) =>
            open?.summary.revision === summary.revision ? { ...open, error: cause.message } : open,
          ),
      );
  };

  const openHistory = async (): Promise<void> => {
    setHistoryLoading(true);
    try {
      // History is how a user recovers from a save problem; never gate it.
      await flush().catch((e: Error) => onError(e.message));
      const repository = draftRepository();
      const index = await repository.historyIndex(documentId);
      setHistory(index);
      // The newest versions are the likeliest to be opened: fetch them
      // while the link has room, so opening one is instant.
      historyPrefetch.current?.abort();
      const prefetch = new AbortController();
      historyPrefetch.current = prefetch;
      void repository.prefetchHistory(
        documentId,
        index.slice(0, 3).map((entry) => entry.revision),
        prefetch.signal,
      );
    } catch (cause) {
      onError(cause instanceof Error ? cause.message : "Recovery unavailable");
    } finally {
      setHistoryLoading(false);
    }
  };

  return {
    history,
    historyLoading,
    historyPreview,
    openHistory,
    closeHistory,
    previewVersion,
  };
}

export function exportDraft(
  title: string,
  text: string,
  attachments: readonly Attachment[],
  touch: boolean,
): void {
  let markdown = text;
  for (const attachment of attachments) {
    if (attachment.isImage && attachment.previewUrl?.startsWith("data:")) {
      markdown = markdown
        .replaceAll(`matrix-att:${attachment.id}`, attachment.previewUrl)
        .replaceAll(`cowboy-att:${attachment.id}`, attachment.previewUrl);
    }
  }
  const name = `${title.replace(/[\\/:*?"<>|]/g, "-") || "Untitled"}.md`;
  const blob = new Blob([markdown], { type: "text/markdown;charset=utf-8" });
  // A touch WebView (the iOS shell, a home-screen PWA) silently ignores a
  // download link. Its share sheet saves to Files or hands off to an app;
  // it must open inside this same tap.
  const file = new File([blob], name, { type: "text/markdown" });
  if (touch && navigator.canShare?.({ files: [file] })) {
    void navigator.share({ files: [file], title }).catch((e: Error) => {
      if (e.name !== "AbortError") documentNotice(e.message);
    });
    return;
  }
  const link = document.createElement("a");
  const url = URL.createObjectURL(blob);
  link.href = url;
  link.download = name;
  link.click();
  globalThis.setTimeout(() => URL.revokeObjectURL(url), 1000);
}

export function DraftHistorySheet({
  history,
  historyPreview,
  onClose,
  onPreviewVersion,
  onRestoreVersion,
}: {
  history: readonly DraftSnapshotSummary[];
  historyPreview: DraftHistoryPreview | null;
  onClose: () => void;
  onPreviewVersion: (version: DraftSnapshotSummary) => void;
  onRestoreVersion: (version: DraftDocument) => void;
}): React.JSX.Element {
  return (
    <Sheet
      open
      title="Recovery history"
      onClose={onClose}
      actions={<Button onClick={onClose}>Close</Button>}
    >
      <Typography variant="body2" color="text.secondary">
        Snapshots taken every few minutes while you write, and the text as it was before each pause.
        Restoring creates a new version.
      </Typography>
      <Box sx={{ maxHeight: "50dvh", overflowY: "auto" }}>
        {history.length === 0 && <Typography sx={{ py: 2 }}>No earlier versions yet.</Typography>}
        {history.map((version) => (
          <Button
            key={version.revision}
            fullWidth
            data-draft-history-version={version.revision}
            aria-pressed={historyPreview?.summary.revision === version.revision}
            onClick={() => onPreviewVersion(version)}
            sx={{
              flexDirection: "column",
              alignItems: "flex-start",
              textTransform: "none",
              textAlign: "left",
            }}
          >
            <span>
              {new Date(version.updated_at_ms).toLocaleString()} ·{" "}
              {version.characters.toLocaleString()} characters
              {version.attachments > 0
                ? ` · ${version.attachments.toLocaleString()} ${
                    version.attachments === 1 ? "attachment" : "attachments"
                  }`
                : ""}
            </span>
            <Typography variant="caption" color="text.secondary" noWrap sx={{ maxWidth: "100%" }}>
              {version.preview || "Empty"}
            </Typography>
          </Button>
        ))}
        {historyPreview && (
          <>
            <Box
              component="pre"
              data-draft-history-preview
              sx={{
                whiteSpace: "pre-wrap",
                overflowWrap: "anywhere",
                fontSize: "0.9rem",
              }}
            >
              {historyPreview.document?.body ?? historyPreview.error ?? "Loading this version…"}
            </Box>
            <Button
              disabled={!historyPreview.document}
              onClick={() => {
                const version = historyPreview.document;
                if (version) onRestoreVersion(version);
              }}
            >
              Restore this version
            </Button>
          </>
        )}
      </Box>
    </Sheet>
  );
}
