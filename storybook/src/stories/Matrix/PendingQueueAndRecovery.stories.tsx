import React, { useState } from "react";
import { Box, Paper, Stack, Typography } from "@mui/material";
import {
  AttachmentPreviews,
  OptimisticDraftRow,
  QueuedAttachmentChips,
} from "@cowboy/web/components";
import type { Attachment } from "@cowboy/web/attachments";
import type { QueuedMessage } from "@cowboy/web/store";
import preview from "../../../.storybook/preview";

const NOW = Date.UTC(2026, 11, 1, 13, 30, 0);

const DEMO_ATTACHMENTS: Attachment[] = [
  {
    id: "att-1",
    name: "structure-baseline.json",
    mimeType: "application/json",
    isImage: false,
    block: {
      type: "resource",
      resource: {
        uri: "file:///structure-baseline.json",
        text: "{}",
        mimeType: "application/json",
      },
    },
  },
  {
    id: "att-2",
    name: "storybook-audit-report.md",
    mimeType: "text/markdown",
    isImage: false,
    block: {
      type: "resource",
      resource: {
        uri: "file:///storybook-audit-report.md",
        text: "# Audit",
        mimeType: "text/markdown",
      },
    },
  },
];

const DEMO_OPTIMISTIC_ROWS: QueuedMessage[] = [
  {
    id: "opt-1",
    cmid: "cmid-opt-1",
    text: "Run full dark+light Chrome CDP audit on all Storybook stories after rebuilding static bundle.",
    attachments: [],
    status: "pending",
  },
  {
    id: "opt-2",
    cmid: "cmid-opt-2",
    text: "Draft: Compare iPad Pro landscape split density against Desktop compact mode before redesign kickoff.",
    attachments: [],
    status: "pending",
    schedule: { fire_at_ms: NOW + 45 * 60_000, delivery: "back" },
  },
  {
    id: "opt-3",
    cmid: "cmid-opt-3",
    text: "Sync origin/main and push verified frontend cleanup commits.",
    attachments: [],
    status: "failed",
    failure:
      "Socket closed while uploading attachments; tap Retry to resend safely with the same cmid.",
  },
];

function PendingQueueAndRecoveryShowcase(): React.JSX.Element {
  const [attachments, setAttachments] = useState<Attachment[]>(DEMO_ATTACHMENTS);
  return (
    <Box sx={{ p: 3, maxWidth: 960, mx: "auto" }}>
      <Stack spacing={2.5}>
        <Stack
          direction="row"
          alignItems="center"
          justifyContent="space-between"
          flexWrap="wrap"
          gap={1}
        >
          <Box>
            <Typography variant="h6" fontWeight={750}>
              Pending Queue, Recovery & Attachments
            </Typography>
            <Typography variant="caption" color="text.secondary">
              Pending delivery and recovered-message previews
            </Typography>
          </Box>
        </Stack>

        <Paper variant="outlined" sx={{ p: 2, borderRadius: 2.5 }}>
          <Typography variant="overline" fontWeight={750} color="text.secondary">
            Attachment Previews & Queued Chips
          </Typography>
          <Stack spacing={1.5} sx={{ mt: 1 }}>
            <AttachmentPreviews
              attachments={attachments}
              onRemove={(id) => setAttachments((curr) => curr.filter((a) => a.id !== id))}
            />
            <Stack direction="row" spacing={1.5} alignItems="center" flexWrap="wrap" useFlexGap>
              <QueuedAttachmentChips attachments={DEMO_ATTACHMENTS} />
            </Stack>
          </Stack>
        </Paper>

        <Paper variant="outlined" sx={{ p: 2, borderRadius: 2.5 }}>
          <Typography variant="overline" fontWeight={750} color="text.secondary">
            Optimistic Delivery Rows (Pending · Scheduled Offline · Failed Recovery)
          </Typography>
          <Stack spacing={1} sx={{ mt: 1 }}>
            {DEMO_OPTIMISTIC_ROWS.map((row) => (
              <OptimisticDraftRow
                key={row.id}
                sessionId="demo-pending-sess"
                kind={row.schedule ? "draft" : "queued"}
                message={row}
              />
            ))}
          </Stack>
        </Paper>
      </Stack>
    </Box>
  );
}

const meta = preview.meta({
  title: "Matrix/Workbench/Pending Queue & Recovery",
  parameters: { layout: "fullscreen" },
});

export const QueueRecovery = meta.story({
  name: "Queue & Recovery",
  render: () => <PendingQueueAndRecoveryShowcase />,
});
