import type { ReactNode } from "react";
import { Box, Button, Stack, Typography } from "@mui/material";
import ExtensionOutlined from "@mui/icons-material/ExtensionOutlined";
import { approvalButtonSx } from "./approvalCardStyle";
import { useArrivalPressGuard } from "./arrivalPressGuard";
import { ExternalSignInButton } from "./auth/ExternalSignInButton";
import { frostedPanel, frostedPill } from "./frostedGlass";
import { haptic } from "./haptic";
import { type InstallRequest, installFacts, installTitle, useInstallAnswer } from "./installRequest";
import { requestStickToBottom, useSticky } from "./stickyStore";
import { glyphSize } from "./surface/desktopSize";
import { cssTint, tokenVar } from "./ui/themes/variables";

/** The same facts on the phone and in the desktop card. Only the reason is of
 * the agent, and it says so. */
export function InstallRequestFacts({
  card,
  signIn,
}: {
  card: InstallRequest;
  signIn: boolean;
}): React.JSX.Element {
  return (
    <Box data-install-facts sx={{ fontSize: "0.8125rem", overflowWrap: "anywhere" }}>
      <Box component="dl" sx={{ m: 0 }}>
        {installFacts(card).map(({ label, text, whole }) => (
          <Box key={label} sx={{ display: "flex", gap: 1, py: 0.25 }}>
            <Box component="dt" sx={{ color: "text.secondary", flex: "0 0 7rem" }}>
              {label}
            </Box>
            <Box
              component="dd"
              title={whole}
              sx={{
                m: 0,
                minWidth: 0,
                ...(label === "Publisher" &&
                  !card.known && { color: "warning.main", fontWeight: 600 }),
              }}
            >
              {text}
            </Box>
          </Box>
        ))}
      </Box>
      <Box sx={{ color: "text.secondary", mt: 0.75 }}>Reason given by the agent, not checked:</Box>
      <Box component="blockquote" sx={{ m: 0, pl: 1, borderLeft: 2, borderColor: "divider" }}>
        {card.reason}
      </Box>
      {signIn && (
        <Box sx={{ mt: 1 }}>
          <ExternalSignInButton href="/auth/sign-in">Continue to Cardea</ExternalSignInButton>
        </Box>
      )}
    </Box>
  );
}

/** An agent asks for an extension. In the slot and the material of the other
 * approvals; there is no lasting permission and no default button. */
export function InstallRequestOverlay({
  card,
  desktop,
}: {
  card: InstallRequest;
  desktop?: {
    commands: (choices: { label: string; run: () => void }[], available: boolean) => ReactNode;
    keycap: (index: number, available: boolean) => ReactNode;
  };
}): React.JSX.Element {
  const sticky = useSticky(card.session);
  const expanded = sticky || desktop !== undefined;
  const { busy, failure, signIn, answer } = useInstallAnswer(card);
  const pressGuard = useArrivalPressGuard(`${card.session}:${card.binding}:${String(expanded)}`);
  const title = installTitle(card);
  const choices = [
    { label: "Install", install: true },
    { label: "Refuse", install: false },
  ].map(({ label, install }) => ({
    label,
    install,
    run: (): void => {
      haptic();
      answer(install);
    },
  }));
  return (
    <Box
      data-install-request-overlay
      data-approval-session={card.session}
      data-approval-target={`install:${card.operation}`}
      data-approval-request={card.binding}
      data-composer-stack-slot="status"
      {...pressGuard}
      sx={{
        position: "relative",
        display: "flex",
        justifyContent: "center",
        px: 2,
        width: "100%",
        minWidth: 0,
        boxSizing: "border-box",
        pointerEvents: "none",
        zIndex: 3,
      }}
    >
      {desktop?.commands(choices, busy === null)}
      {expanded ? (
        <Box
          role="dialog"
          aria-label={title}
          sx={(t) => {
            const tint = cssTint(
              tokenVar("accent.solid"),
              t.palette.mode === "dark" ? 0.16 : 0.12,
            );
            return {
              pointerEvents: "auto",
              width: "100%",
              maxWidth: 460,
              maxHeight: "60dvh",
              overflowY: "auto",
              p: 1.5,
              borderRadius: 2.5,
              ...frostedPanel(t),
              backgroundImage: `linear-gradient(0deg, ${tint}, ${tint})`,
            };
          }}
        >
          <Stack
            direction="row"
            spacing={1}
            alignItems="center"
            sx={{ color: "primary.main", mb: 0.75 }}
          >
            <ExtensionOutlined fontSize="small" sx={{ flexShrink: 0 }} />
            <Typography variant="subtitle2" sx={{ fontWeight: 700, overflowWrap: "anywhere" }}>
              {title}
            </Typography>
          </Stack>
          <InstallRequestFacts card={card} signIn={signIn} />
          <Stack spacing={1} sx={{ mt: 1.5 }}>
            {choices.map(({ label, install, run }, index) => (
              <Button
                key={label}
                fullWidth
                disableElevation
                variant="outlined"
                color={install ? "primary" : "error"}
                disabled={busy !== null}
                endIcon={desktop?.keycap(index, busy === null)}
                onClick={run}
                sx={approvalButtonSx}
              >
                {label}
              </Button>
            ))}
          </Stack>
          {failure && (
            <Typography role="alert" variant="body2" sx={{ color: "error.main", mt: 1 }}>
              {failure}
            </Typography>
          )}
        </Box>
      ) : (
        <Stack
          role="status"
          direction="row"
          alignItems="center"
          spacing={1}
          onClick={(): void => {
            haptic();
            requestStickToBottom(card.session);
          }}
          sx={(t) => ({
            pointerEvents: "auto",
            cursor: "pointer",
            maxWidth: "100%",
            px: 2,
            py: 0.5,
            minHeight: 36,
            borderRadius: 999,
            userSelect: "none",
            WebkitUserSelect: "none",
            ...frostedPill(t, t.palette.primary.main),
          })}
        >
          <ExtensionOutlined
            sx={{ fontSize: glyphSize(18), color: "primary.main", flexShrink: 0 }}
          />
          <Typography
            variant="body2"
            sx={{ fontWeight: 600, color: "primary.main", whiteSpace: "nowrap" }}
          >
            Extension approval needed
          </Typography>
        </Stack>
      )}
    </Box>
  );
}
