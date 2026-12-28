import { DevicesOutlined, DevicesRounded, KeyRounded, RefreshRounded } from "@mui/icons-material";
import { Box, Button, Stack, Typography } from "@mui/material";
import type { ReactNode } from "react";
import { ServiceCapacity } from "../settings/ServiceCapacity";
import { heldReason } from "./serviceFunctions";
import { ServiceGate } from "./ServiceGate";

const CARD = { border: 1, borderColor: "divider", borderRadius: 3, p: 2 } as const;

function Panel({ icon, title, text, children }: { icon: ReactNode; title: string; text: string; children: ReactNode }) {
  return (
    <Stack spacing={1.5} sx={CARD}>
      <Stack direction="row" spacing={1.25} alignItems="center">
        <Box
          sx={{
            alignItems: "center",
            bgcolor: "action.hover",
            borderRadius: 2,
            color: "text.disabled",
            display: "flex",
            flex: "0 0 auto",
            height: 40,
            justifyContent: "center",
            width: 40,
          }}
        >
          {icon}
        </Box>
        <Box minWidth={0}>
          <Typography variant="subtitle1" sx={{ fontWeight: 750 }}>{title}</Typography>
          <Typography variant="body2" color="text.secondary">{text}</Typography>
        </Box>
      </Stack>
      <Stack direction="row" spacing={1} justifyContent="space-between">{children}</Stack>
    </Stack>
  );
}

/** The panels of the account page keep their place without being mounted:
 * each of them asks its server as soon as it appears. */
export function HeldAccountPanels(): React.JSX.Element {
  return (
    <>
    {!heldReason("settings.capacity") && <ServiceCapacity />}
    <ServiceGate fn="settings.security" block>
      <Stack spacing={2}>
        <Panel icon={<DevicesRounded />} title="Sessions & capacity" text="Signed-in sessions and active clients">
          <Button size="small" disabled>Manage sessions</Button>
          <Button size="small" disabled startIcon={<RefreshRounded />}>Refresh</Button>
        </Panel>
        <Panel icon={<KeyRounded />} title="Passkeys" text="Phishing-resistant protection for this account">
          <Button size="small" disabled>Add another Passkey</Button>
        </Panel>
        <Panel icon={<DevicesOutlined />} title="CLI & ACP access" text="Browser-approved client credentials">
          <Button size="small" disabled>Manage clients</Button>
        </Panel>
      </Stack>
    </ServiceGate>
    </>
  );
}
