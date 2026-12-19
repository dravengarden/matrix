import React, { useState } from "react";
import { Box, Button, Chip, List, ListItemButton, ListItemText, Stack, Typography } from "@mui/material";
import { UnfoldLessRounded, UnfoldMoreRounded } from "@mui/icons-material";
import preview from "../../../.storybook/preview";
import { ConfirmSheet, MobileSessionsDock, Sheet, StatusChip } from "@cowboy/web/components";

const MOCK_SESSIONS = [
  { id: "s1", title: "Storybook 11 Apple Device Addon", host: "hawk", status: "Doing", active: true },
  { id: "s2", title: "Matrix html_app & ux-pack cleanup", host: "hawk", status: "Done", active: false },
  { id: "s3", title: "Cardea macOS Passkey & Desktop UX", host: "falcon", status: "Doing", active: false },
  { id: "s4", title: "Stormbird sing-box telemetry rotation", host: "ovh", status: "Done", active: false },
  { id: "s5", title: "LiveView Select coarse-pointer scaling", host: "hawk", status: "Done", active: false },
  { id: "s6", title: "Carrack mobile-first transfer queue", host: "falcon", status: "Done", active: false },
  { id: "s7", title: "Kyle offline-first chart density pass", host: "hawk", status: "Done", active: false },
  { id: "s8", title: "Hermes Cardea PAR OIDC rollout", host: "ovh", status: "Done", active: false },
] as const;

function MobileDockAndSheetDemo() {
  const [selectedId, setSelectedId] = useState<string>("s1");
  const [folded, setFolded] = useState(false);
  const [sheetOpen, setSheetOpen] = useState(false);
  const [confirmOpen, setConfirmOpen] = useState(false);
  const [lastAction, setLastAction] = useState("Tap any bottom floating control");

  const visibleSessions = folded ? MOCK_SESSIONS.slice(0, 3) : MOCK_SESSIONS;

  return (
    <Box
      sx={{
        position: "relative",
        height: "100%",
        minHeight: "100vh",
        display: "flex",
        flexDirection: "column",
        bgcolor: "background.default",
      }}
    >
      <Box
        sx={{
          pt: "calc(var(--apple-safe-area-top, 0px) + 12px)",
          px: 2,
          pb: 1,
          borderBottom: 1,
          borderColor: "divider",
          display: "flex",
          alignItems: "center",
          justifyContent: "space-between",
        }}
      >
        <Box>
          <Typography variant="subtitle1" fontWeight={700}>
            Sessions
          </Typography>
          <Typography variant="caption" color="text.secondary">
            {lastAction}
          </Typography>
        </Box>
        <Button size="small" variant="outlined" onClick={() => setSheetOpen(true)}>
          Open Sheet
        </Button>
      </Box>

      <Box sx={{ flex: 1, overflowY: "auto", pb: 14 }}>
        <List disablePadding>
          {visibleSessions.map((session) => {
            const selected = session.id === selectedId;
            return (
              <ListItemButton
                key={session.id}
                selected={selected}
                onClick={() => {
                  setSelectedId(session.id);
                  setLastAction(`Selected: ${session.title}`);
                }}
                sx={{
                  px: 2,
                  py: 1.25,
                  minHeight: 54,
                  borderBottom: 1,
                  borderColor: "divider",
                  ...(selected && {
                    borderLeft: 3,
                    borderLeftColor: "primary.main",
                  }),
                }}
              >
                <ListItemText
                  primary={
                    <Stack direction="row" alignItems="center" justifyContent="space-between" spacing={1}>
                      <Typography variant="body2" fontWeight={selected ? 700 : 500} noWrap>
                        {session.title}
                      </Typography>
                      <StatusChip
                        label={session.status}
                        color={session.status === "Doing" ? "primary" : "success"}
                        variant="outlined"
                      />
                    </Stack>
                  }
                  secondary={
                    <Typography variant="caption" color="text.secondary">
                      {session.host} · claude-code · 61% context
                    </Typography>
                  }
                />
              </ListItemButton>
            );
          })}
        </List>
      </Box>

      <MobileSessionsDock
        phone
        fold={{
          action: folded ? "expand" : "focus",
          label: folded ? "Expand all" : "Fold done",
          icon: folded ? <UnfoldMoreRounded aria-hidden /> : <UnfoldLessRounded aria-hidden />,
          run: () => {
            setFolded((prev) => !prev);
            setLastAction(folded ? "Expanded all sessions" : "Folded completed sessions");
          },
        }}
        onNew={() => setConfirmOpen(true)}
        onClose={() => setLastAction("Closed sessions drawer")}
        onOpenAbout={() => setSheetOpen(true)}
        onOpenSettings={() => setSheetOpen(true)}
      />

      <Sheet
        open={sheetOpen}
        onClose={() => setSheetOpen(false)}
        title="Session Inspector Sheet"
      >
        <Stack spacing={1.5} sx={{ p: 2 }}>
          <Typography variant="body2" color="text.secondary">
            Bottom sheets fit their content and cap below 75 dvh so the parent reading context stays
            visible above the sheet.
          </Typography>
          <Stack direction="row" spacing={1} useFlexGap flexWrap="wrap">
            <Chip label="hawk" size="small" />
            <Chip label="Claude Code" size="small" color="primary" />
            <Chip label="44px+ touch targets" size="small" color="success" />
          </Stack>
          <Button
            variant="contained"
            color="error"
            onClick={() => {
              setSheetOpen(false);
              setConfirmOpen(true);
            }}
            sx={{ minHeight: 44 }}
          >
            Test ConfirmSheet
          </Button>
        </Stack>
      </Sheet>

      <ConfirmSheet
        open={confirmOpen}
        onClose={() => setConfirmOpen(false)}
        title="Start new session?"
        confirm={{
          label: "Create on hawk",
          color: "primary",
          onConfirm: () => {
            setConfirmOpen(false);
            setLastAction("Created new session on hawk");
          },
        }}
      >
        <Typography variant="body2" color="text.secondary">
          Creates an isolated worktree on hawk with your default Provider preset.
        </Typography>
      </ConfirmSheet>
    </Box>
  );
}

const meta = preview.meta({
  title: "Matrix/Mobile/Sessions Dock & Sheets",
  component: MobileDockAndSheetDemo,
  tags: ["autodocs"],
});

export default meta;

export const Default = meta.story({
  name: "Default",
  parameters: {
    appleDevice: {
      defaults: {
        device: "iphone18Pro",
        chrome: true,
      },
    },
  },
});
