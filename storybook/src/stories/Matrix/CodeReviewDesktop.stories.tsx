import React, { useMemo, useState } from "react";
import { Box, Button, Paper, Stack, Typography } from "@mui/material";
import preview from "../../../.storybook/preview";
import {
  DesktopPanel,
  DesktopWorkViewTabs,
  ReviewChangesList,
  ReviewInlineCommentBar,
  ReviewNotesTrayButton,
  entryKey,
  type ReviewCommentTarget,
} from "@cowboy/web/components";
import type { DesktopWorkView } from "@cowboy/web/desktop/review/desktopWorkView";
import type { DesktopReviewChanges } from "@cowboy/web/desktop/review/useDesktopReviewChanges";
import type { CodeChange } from "@cowboy/web/review/codeApi";
import {
  type GitReviewEntry,
  groupGitChanges,
  reviewQueue,
} from "@cowboy/web/review/gitReviewModel";

const DEMO_CHANGES: CodeChange[] = [
  {
    path: "web/src/desktop/RunConfigurationDialog.tsx",
    status: "modified",
    staged: true,
    unstaged: false,
    fingerprint: "fp-rc-1",
    additions: 112,
    deletions: 48,
  },
  {
    path: "web/src/desktop/commands/DesktopLeaderMenu.tsx",
    status: "modified",
    staged: true,
    unstaged: false,
    fingerprint: "fp-dlm-1",
    additions: 94,
    deletions: 66,
  },
  {
    path: "web/src/SessionDestinationTree.tsx",
    status: "modified",
    staged: false,
    unstaged: true,
    fingerprint: "fp-sdt-1",
    additions: 36,
    deletions: 12,
  },
  {
    path: "storybook/src/stories/Matrix/CodeReviewDesktop.stories.tsx",
    status: "untracked",
    staged: false,
    unstaged: true,
    fingerprint: "fp-crd-1",
    additions: 148,
    deletions: 0,
  },
];

function DesktopCodeReviewDemo() {
  const [workView, setWorkView] = useState<DesktopWorkView>("review");
  const [unreadOnly, setUnreadOnly] = useState(false);
  const [streamMode, setStreamMode] = useState(false);
  const [reviewed, setReviewed] = useState<Set<string>>(
    () => new Set(["staged:web/src/desktop/RunConfigurationDialog.tsx"]),
  );
  const [selectedEntry, setSelectedEntry] = useState<GitReviewEntry | null>(null);
  const [commentTarget, setCommentTarget] = useState<ReviewCommentTarget | null>({
    ownerSessionId: "story-review-s1",
    reviewSessionId: "story-review-s1",
    path: "web/src/SessionDestinationTree.tsx",
    startLine: 106,
    endLine: 118,
    side: "new",
    kind: "diff",
    codeSnippet: "export function SessionDestinationTree({ sessions, folders, accounts }: SessionDestinationTreeProps)",
  });
  const [statusNote, setStatusNote] = useState("Click files in ReviewChangesList or add an inline review note");

  const changes = useMemo<DesktopReviewChanges>(() => {
    const sections = groupGitChanges(DEMO_CHANGES);
    const queue = reviewQueue(sections);
    return {
      sections,
      queue,
      comparison: null,
      ownerKey: "story-review-s1:local",
      result: {
        apiVersion: 1,
        head: "feat/cowboy-ui-refactor-batch2",
        revision: "rev-42",
        changes: DEMO_CHANGES,
        truncated: false,
        comparisons: [],
      },
      comparisonMatched: true,
      dataRevision: 1,
      loading: false,
      error: false,
      bufferMode: "owned",
      setComparison: () => {},
      refresh: () => setStatusNote("Refreshed git changes"),
    };
  }, []);

  const activeEntry = selectedEntry ?? changes.queue[0]!;
  const openKey = activeEntry ? entryKey(activeEntry) : undefined;

  return (
    <Box sx={{ p: 2.5, minHeight: "100dvh", bgcolor: "background.default", display: "flex", flexDirection: "column", gap: 2 }}>
      {/* Real DesktopWorkViewTabs header */}
      <Paper variant="outlined" sx={{ px: 1.5, py: 0.75, display: "flex", alignItems: "center", justifyContent: "space-between", gap: 1.5 }}>
        <DesktopWorkViewTabs
          view={workView}
          onChange={(v) => {
            setWorkView(v);
            setStatusNote(`Switched DesktopWorkViewTabs to ${v}`);
          }}
          tasks={{ hasTasks: true, activeCount: 1, needsYouCount: 0, failedUnseenCount: 0 }}
        />
        <Stack direction="row" spacing={1} alignItems="center">
          <Typography variant="caption" color="primary.main" fontWeight={600}>
            {statusNote}
          </Typography>
          <ReviewNotesTrayButton
            sessionId="story-review-s1"
            onFocusPrompt={() => {
              setStatusNote("Sent review comments into prompt composer");
              return "focused";
            }}
          />
        </Stack>
      </Paper>

      {/* Real ReviewChangesList + Diff preview + Real ReviewInlineCommentBar */}
      <Box sx={{ flex: 1, display: "grid", gridTemplateColumns: "minmax(280px, 360px) minmax(0, 1fr)", gap: 2, minHeight: 0 }}>
        <Paper variant="outlined" sx={{ display: "flex", flexDirection: "column", overflow: "hidden", minHeight: 420 }}>
          <ReviewChangesList
            sessionId="story-review-s1"
            agentSessionId="story-review-s1"
            findings={[
              {
                key: "f1",
                path: "web/src/SessionDestinationTree.tsx",
                lineStart: 106,
                lineEnd: 118,
                severity: "medium",
                anchor: "current",
                title: "Keep SessionDestinationTreeProps exported for Storybook & picker reuse",
                body: "Pure props avoid triggering live /api/provider-accounts fetches in isolated views.",
              },
            ]}
            changes={changes}
            reviewed={reviewed}
            progress={{ "staged:web/src/desktop/RunConfigurationDialog.tsx": "fp-rc-1" }}
            openKey={openKey}
            unreadOnly={unreadOnly}
            onUnreadOnly={setUnreadOnly}
            streamMode={streamMode}
            onToggleStream={() => setStreamMode((v) => !v)}
            filter=""
            compareRequest={0}
            onOpen={(entry) => {
              setSelectedEntry(entry);
              setStatusNote(`Opened ${entry.change.path} (${entry.scope})`);
              setCommentTarget({
                ownerSessionId: "story-review-s1",
                reviewSessionId: "story-review-s1",
                path: entry.change.path,
                startLine: 1,
                endLine: 12,
                side: "new",
                kind: "diff",
                codeSnippet: entry.change.path,
              });
            }}
          />
        </Paper>

        <DesktopPanel
          label={activeEntry.change.path}
          description={`scope: ${activeEntry.scope} · +${activeEntry.change.additions ?? 0} / -${activeEntry.change.deletions ?? 0}`}
          actions={
            <Stack direction="row" spacing={1}>
              <Button
                size="small"
                variant="outlined"
                onClick={() => {
                  const key = entryKey(activeEntry);
                  setReviewed((prev) => {
                    const next = new Set(prev);
                    if (next.has(key)) next.delete(key);
                    else next.add(key);
                    return next;
                  });
                }}
              >
                {openKey && reviewed.has(openKey) ? "Mark Unread" : "Mark Reviewed"}
              </Button>
              {!commentTarget && (
                <Button
                  size="small"
                  variant="contained"
                  onClick={() =>
                    setCommentTarget({
                      ownerSessionId: "story-review-s1",
                      reviewSessionId: "story-review-s1",
                      path: activeEntry.change.path,
                      startLine: 10,
                      endLine: 18,
                      side: "new",
                      kind: "diff",
                      codeSnippet: activeEntry.change.path,
                    })
                  }
                >
                  Add Inline Note
                </Button>
              )}
            </Stack>
          }
        >
          <Stack spacing={1.5} sx={{ p: 1.5 }}>
            <Paper variant="outlined" sx={{ p: 1.5, bgcolor: "background.default", fontFamily: "monospace", fontSize: "0.78rem" }}>
              <Box component="pre" sx={{ m: 0, whiteSpace: "pre-wrap" }}>
{`@@ -104,6 +104,12 @@ export interface SessionDestinationTreeProps {
+  /** Optional pre-loaded subscription accounts snapshot (skips live network hook). */
+  accounts?: SubscriptionSnapshot | null;
 }
 export function SessionDestinationTree({
   sessions,
   folders,
+  accounts,
 }: SessionDestinationTreeProps): React.JSX.Element {`}
              </Box>
            </Paper>

            {commentTarget && (
              <ReviewInlineCommentBar
                target={commentTarget}
                onSaved={() => {
                  setStatusNote(`Saved inline review note on ${commentTarget.path}`);
                  setCommentTarget(null);
                }}
                onCancel={() => {
                  setStatusNote("Cancelled inline review note");
                  setCommentTarget(null);
                }}
              />
            )}
          </Stack>
        </DesktopPanel>
      </Box>
    </Box>
  );
}

const meta = preview.meta({
  title: "Matrix/Review/Desktop Code Review",
  parameters: { layout: "fullscreen" },
});

export const Default = meta.story({
  name: "Default",
  parameters: {
    appleDevice: { defaults: { device: "desktop", chrome: false, theme: "dark" } },
  },
  render: () => <DesktopCodeReviewDemo />,
});
