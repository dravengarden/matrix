import { Box } from "@mui/material";
import DescriptionOutlined from "@mui/icons-material/DescriptionOutlined";
import WarningAmberOutlined from "@mui/icons-material/WarningAmberOutlined";
import { useMemo, useRef } from "react";
import { scanTranscriptReviewReferences } from "../desktop/docReview/reviewRecognizers";
import { documentNotice } from "../documents/DocumentNotifications";
import { Action } from "../ui";
import type { PinnedDocHost } from "./hostContext";
import { openResourcePinId, useReviewRecognizers } from "./useReviewRecognizers";

export function TranscriptReviewChips({
  host,
  text,
  sessionId,
}: {
  host: PinnedDocHost | null;
  text: string;
  sessionId: string;
}) {
  const advertised = useReviewRecognizers(host ? sessionId : null);
  const live = useRef({ host, sessionId });
  live.current = { host, sessionId };

  const refs = useMemo(() => {
    if (!host || !text) return [];
    return scanTranscriptReviewReferences(
      text,
      advertised?.recognizers ?? [],
      advertised?.scan_cap_bytes,
    );
  }, [host, text, advertised]);

  if (!host || refs.length === 0) return null;

  return (
    <Box
      data-transcript-review-chips=""
      sx={{ display: "flex", flexWrap: "wrap", gap: 0.75, mt: 0.75 }}
    >
      {refs.map((ref) =>
        ref.kind === "conflict" ? (
          <Action
            key={`conflict:${ref.value}`}
            icon={<WarningAmberOutlined />}
            onClick={() =>
              documentNotice(
                `Multiple review plugins match ${ref.value} (${ref.pluginIds?.join(", ") ?? ""}). Open it from the owning session.`,
              )
            }
          >
            {ref.label}
          </Action>
        ) : (
          <Action
            key={`${ref.kind}:${ref.value}`}
            icon={<DescriptionOutlined />}
            onClick={() => {
              if (ref.kind === "pinned_doc") {
                host.open({ kind: "pinned_doc", doc_id: ref.value });
              } else if (sessionId) {
                void openResourcePinId(sessionId, ref.value)
                  .then((id) => {
                    if (live.current.host === host && live.current.sessionId === sessionId)
                      host.open({ kind: "pinned_doc", doc_id: id });
                  })
                  .catch((error: Error) => documentNotice(error.message));
              } else {
                host.open({ kind: "file", path: ref.value });
              }
            }}
          >
            {ref.label}
            {ref.quotedDigest ? ` · ${ref.quotedDigest.slice(0, 15)}…` : ""}
          </Action>
        ),
      )}
    </Box>
  );
}
