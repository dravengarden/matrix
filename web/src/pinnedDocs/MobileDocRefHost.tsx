import { useMemo, type ReactNode } from "react";
import type { PinnedDocHost } from "./hostContext";
import { DocRefHost } from "./DocRefContextProvider";
import { openMobileDoc } from "./navigation";
import { migrateAnnotationsToDocId } from "../desktop/docReview/annotations";
import { pinDocument } from "./library";

export function MobileDocRefHost({
  sessionId,
  children,
}: {
  sessionId: string;
  children: ReactNode;
}) {
  const host = useMemo<PinnedDocHost>(
    () => ({
      open: (ref, mode) => {
        if (ref.kind === "pinned_doc")
          openMobileDoc({ kind: "pinned_doc", id: ref.doc_id, ...(mode ? { mode } : {}) });
        else openMobileDoc({ kind: "file", sessionId, path: ref.path });
      },
      pinMessage: async (messageId, legacyPath) => {
        const result = await pinDocument(sessionId, {
          source_kind: "session_message",
          message_id: messageId,
        });
        if (legacyPath) migrateAnnotationsToDocId(sessionId, legacyPath, result.doc.id);
        openMobileDoc({ kind: "pinned_doc", id: result.doc.id });
      },
    }),
    [sessionId],
  );
  return <DocRefHost host={host}>{children}</DocRefHost>;
}
