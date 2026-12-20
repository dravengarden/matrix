import { Box, Stack } from "@mui/material";
import { type ReactNode, useRef } from "react";
import { useConfirmEnter } from "../../Kbd";
import type { SessionMeta } from "../../protocol";
import { Action, Notice, Surface, Text, uiSize } from "../../ui";
import { DesktopModal, DesktopModalBody, DesktopModalFooter } from "../DesktopModal";
import type { QuickApprovalIntent } from "./reviewSnapshot";

function Fact({ label, children }: { label: string; children: ReactNode }) {
  return (
    <>
      <dt>
        <Text role="caption" tone="muted">
          {label}
        </Text>
      </dt>
      <Box component="dd" sx={{ m: 0, minWidth: 0, display: "grid", gap: uiSize(2) }}>
        {children}
      </Box>
    </>
  );
}

/** An identity to compare, not to read: mono, quiet and on its own line. */
function Detail({ children }: { children: ReactNode }) {
  return (
    <Text role="mono" tone="muted">
      {children}
    </Text>
  );
}

/** A dedicated, registered Desktop modal. Its affirmative keyboard action
 * uses the shared top-layer, IME-aware Mod+Enter confirmation, never a bare
 * Enter or a letter. Pointer confirmation is an explicit button action. */
export function ConfirmApproveSheet({
  intent,
  session,
  sourceSession,
  onCancel,
  onConfirm,
}: {
  intent: QuickApprovalIntent;
  session: SessionMeta | undefined;
  sourceSession?: SessionMeta | undefined;
  onCancel: () => void;
  onConfirm: () => void;
}) {
  const paper = useRef<HTMLDivElement>(null);
  useConfirmEnter(true, onConfirm, { owner: paper });
  const target = session?.id === intent.sessionId ? session : undefined;
  const source =
    sourceSession?.id === intent.sourceSessionId ? sourceSession : undefined;
  const isDelegated = Boolean(
    intent.delegated || (intent.sourceSessionId && intent.sourceSessionId !== intent.sessionId),
  );
  const resume = target && ["exited", "crashed", "interrupted"].includes(target.status);
  const snapshot = intent.snapshot;
  const provenanceLabel =
    snapshot.provenance?.label ??
    [snapshot.provenance?.repo ?? snapshot.provenance?.machine, snapshot.provenance?.branch, snapshot.provenance?.sha?.slice(0, 7)]
      .filter(Boolean)
      .join(" · ");
  const digest = snapshot.canonicalDigest ?? snapshot.spec?.digest ?? snapshot.snapshotSha;
  return (
    <DesktopModal
      open
      title={isDelegated ? "Approve and relay to Planner?" : "Approve and send?"}
      width={580}
      paperRef={paper}
      onClose={onCancel}
      cockpitHints={[
        { keys: "⌘↵", label: isDelegated ? "Approve and relay" : "Approve and send" },
        { keys: "Esc", label: "Cancel" },
      ]}
      footer={
        <DesktopModalFooter>
          <Action shortcut="Esc" onClick={onCancel}>
            Cancel
          </Action>
          <Box
            onKeyDownCapture={(event) => {
              // The shared confirm hook handles deliberate Mod+Enter first.
              // Neither a native button's Enter nor Space may send.
              if (
                ["Enter", "NumpadEnter", "Space"].includes(event.code) ||
                event.key === "Enter" ||
                event.key === " "
              )
                event.preventDefault();
            }}
          >
            <Action variant="primary" shortcut="⌘↵" onClick={onConfirm}>
              {isDelegated ? "Send relay approval" : "Send approval"}
            </Action>
          </Box>
        </DesktopModalFooter>
      }
    >
      <DesktopModalBody>
        <Stack data-doc-quick-approve sx={{ gap: uiSize(12), overflowWrap: "anywhere" }}>
          <Box
            component="dl"
            sx={{
              display: "grid",
              gridTemplateColumns: "max-content minmax(0, 1fr)",
              columnGap: uiSize(14),
              rowGap: uiSize(7),
              alignItems: "baseline",
              m: 0,
            }}
          >
            <Fact label={isDelegated ? "Send to (Planner)" : "Originating session"}>
              <Text weight={620}>{target?.title || intent.sessionId}</Text>
              {target?.title && <Detail>{intent.sessionId}</Detail>}
            </Fact>
            <Fact label={isDelegated ? "Approves" : "Document"}>
              <Text>{intent.path}</Text>
              {isDelegated && intent.sourceSessionId && (
                <Detail>
                  {provenanceLabel ? `${provenanceLabel} · ` : ""}
                  {source?.title || intent.sourceSessionId}
                </Detail>
              )}
              {(snapshot.docId || snapshot.messageId) && (
                <Detail>{[snapshot.docId, snapshot.messageId].filter(Boolean).join(" / ")}</Detail>
              )}
            </Fact>
            <Fact label="Revision">
              <Text>{snapshot.revisionLabel ?? snapshot.revision}</Text>
              {snapshot.revisionLabel &&
                snapshot.revisionLabel !== snapshot.revision &&
                snapshot.revision !== digest && <Detail>{snapshot.revision}</Detail>}
            </Fact>
            {digest && (
              <Fact label="Canonical digest">
                <Detail>{digest}</Detail>
              </Fact>
            )}
          </Box>
          {resume && (
            <Notice compact tone="neutral">
              Sending will resume this session
            </Notice>
          )}
          <Surface variant="subtle" radius="control" sx={{ p: uiSize(10), whiteSpace: "pre-wrap" }}>
            <Text>{intent.prompt}</Text>
          </Surface>
          <Text role="caption" tone="muted">
            This queues a separate message; unsent composer drafts stay unchanged.
          </Text>
        </Stack>
      </DesktopModalBody>
    </DesktopModal>
  );
}
