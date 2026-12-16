import { useMachineSetupController } from "./useMachineSetupController";
import { desktopSize } from "../surface/desktopSize";
import { ArrowBackRounded, Settings as SettingsIcon } from "@mui/icons-material";
import {
  Alert,
  Box,
  Button,
  CircularProgress,
  IconButton,
  Stack,
  TextField,
  Typography,
} from "@mui/material";

// Fill these when the public guide and installable skill are published.
const MACHINE_SETUP_DOCS_URL = "";
const MACHINE_SETUP_SKILL_URL = "";

import { CopyBlock, SetupReference, SetupSettings } from "./MachineSetupPrimitives";
export {
  Choice,
  CopyBlock,
  SetupReference,
  SetupSettings,
} from "./MachineSetupPrimitives";

export function MachineSetupPage(): React.JSX.Element {
  const {
    me,
    settingsOpen,
    setSettingsOpen,
    displayName,
    setDisplayName,
    busy,
    error,
    waiting,
    nowMs,
    issued,
    command,
    backgroundCommand,
    create,
    abandon,
  } = useMachineSetupController();
  const remainingSeconds = issued
    ? Math.max(0, Math.ceil((issued.expires_at_ms - nowMs) / 1000))
    : 0;
  const expired = issued !== null && remainingSeconds === 0;
  const expiryLabel = `${Math.floor(remainingSeconds / 60)}:${String(
    remainingSeconds % 60,
  ).padStart(2, "0")}`;

  return (
    <Box
      sx={{
        minHeight: "100dvh",
        boxSizing: "border-box",
        display: "flex",
        flexDirection: "column",
        alignItems: "center",
        justifyContent: "center",
        px: 3,
        py: 6,
        bgcolor: "background.default",
        color: "text.primary",
        fontFamily: "var(--matrix-reading-font, var(--cowboy-reading-font, inherit))",
      }}
    >
      <IconButton
        aria-label="settings"
        onClick={(): void => setSettingsOpen(true)}
        sx={{ position: "fixed", top: 16, right: 16 }}
      >
        <SettingsIcon />
      </IconButton>
      <SetupSettings open={settingsOpen} onClose={(): void => setSettingsOpen(false)} />
      <Stack spacing={3} sx={{ width: "100%", maxWidth: 420 }}>
        <Box>
          <Typography
            component="p"
            sx={{ fontSize: desktopSize(14), letterSpacing: "0.06em", opacity: 0.75 }}
          >
            cowboy
          </Typography>
          <Typography
            component="h1"
            variant="h5"
            sx={{ fontWeight: 700, mt: 1, letterSpacing: -0.4 }}
          >
            Connect a computer
          </Typography>
          <Typography color="text.secondary" sx={{ mt: 0.75 }}>
            Matrix runs agents on a machine you register, not in this browser. Create a one-time
            code, then run the command on that computer.
          </Typography>
        </Box>
        {error ? <Alert severity="error">{error}</Alert> : null}
        {issued ? (
          <>
            <CopyBlock
              label="On that computer, run"
              value={command}
              hint="Runs in this terminal. Keep it open while you want this computer online."
            />
            <CopyBlock
              label="Or keep it online in the background"
              value={backgroundCommand}
              hint="Installs and starts a per-user background service. Choose one command, then paste the token."
            />
            <CopyBlock
              label="Then paste this token"
              value={issued.token}
              hint={
                expired
                  ? "This one-time token has expired."
                  : `Shown once. Expires in ${expiryLabel}.`
              }
              secret
            />
            {expired ? (
              <Alert
                severity="warning"
                action={
                  <Button color="warning" disabled={busy} onClick={create}>
                    {busy ? "Creating…" : "Create a new code"}
                  </Button>
                }
              >
                Enrollment code expired. Generate a fresh code before registering this computer.
              </Alert>
            ) : waiting ? (
              <Stack direction="row" spacing={1.25} alignItems="center">
                <CircularProgress size={desktopSize(18)} />
                <Typography color="text.secondary">
                  Waiting for {issued.display_name} to come online…
                </Typography>
              </Stack>
            ) : (
              <Alert severity="success">Computer connected. Opening Matrix…</Alert>
            )}
            {waiting || expired ? (
              <Stack direction="row" spacing={1} alignItems="center" flexWrap="wrap">
                <Button
                  variant="text"
                  color="inherit"
                  disabled={busy}
                  startIcon={<ArrowBackRounded />}
                  onClick={abandon}
                >
                  {busy ? "Discarding…" : "Back"}
                </Button>
                <Typography color="text.secondary" sx={{ fontSize: desktopSize(13) }}>
                  Discard this code and edit the computer name.
                </Typography>
              </Stack>
            ) : null}
          </>
        ) : (
          <>
            <TextField
              label="Name this computer"
              value={displayName}
              autoFocus
              placeholder="MacBook, studio PC…"
              helperText="Optional. Matrix assigns the machine id."
              onChange={(event) => setDisplayName(event.target.value)}
              fullWidth
            />
            <Button variant="contained" size="large" disabled={busy} onClick={create}>
              {busy ? "Creating…" : "Create code"}
            </Button>
            <Typography color="text.secondary" sx={{ fontSize: desktopSize(13) }}>
              You will get{" "}
              <Box
                component="span"
                sx={{
                  fontFamily: "ui-monospace, SFMono-Regular, Menlo, monospace",
                  fontSize: desktopSize(13),
                }}
              >
                cowboy register {globalThis.location.origin}
              </Box>{" "}
              and a one-time token to paste.
            </Typography>
            <Typography color="text.secondary" sx={{ fontSize: desktopSize(13) }}>
              The default command runs in the current terminal. Add{" "}
              <Box
                component="span"
                sx={{
                  fontFamily: "ui-monospace, SFMono-Regular, Menlo, monospace",
                }}
              >
                --background
              </Box>{" "}
              to install and start a background service instead.
            </Typography>
            <Typography color="text.secondary" sx={{ fontSize: desktopSize(13), opacity: 0.8 }}>
              Signed in as {me.account}
            </Typography>
          </>
        )}
        <Stack direction="row" spacing={1} flexWrap="wrap">
          <SetupReference href={MACHINE_SETUP_DOCS_URL} label="Setup guide" />
          <SetupReference href={MACHINE_SETUP_SKILL_URL} label="Setup skill" />
        </Stack>
      </Stack>
    </Box>
  );
}
