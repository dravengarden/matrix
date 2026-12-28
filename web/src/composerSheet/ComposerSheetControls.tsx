import { ServiceGate } from "../service/ServiceGate";
import { serviceMark } from "../service/serviceFunctions";
import { cssTint, tokenVar } from "../ui/themes/variables";
import { Check, ExpandMore } from "@mui/icons-material";
import {
  Box,
  Button,
  ButtonBase,
  Chip,
  CircularProgress,
  Collapse,
  DialogContentText,
  Divider,
  MenuItem,
  Stack,
  Switch,
  TextField,
  Typography,
} from "@mui/material";
import { type ReactNode, useId } from "react";
import { type SessionAction } from "../agentCommands";
import { ClearBranchNotice } from "../ClearBranchNotice";
import { ConfirmConsequence } from "../ConfirmConsequence";
import { type TranscriptProjection } from "../explore/exploreStore";
import { haptic } from "../haptic";
import { Kbd, useConfirmEnter } from "../Kbd";
import { NetworkButton } from "../NetworkActionFeedback";
import { ENTER_LABEL, MOD_LABEL } from "../platform";
import { useReliableTouchTap } from "../useReliableTouchTap";
import { QueueDeliverySettings } from "../QueueDeliverySettings";
import { type RunConfigPreset } from "../runConfigPresets";
import { workspaceOptionsSummary } from "../sessionSettingsPresentation";
import { ConfirmSheet } from "../Sheet";
import { SessionActionConfirmSheet } from "../SessionActionConfirmSheet";
import { useSessionActionProgress } from "../useSessionActionProgress";
import type { SessionActionOwner } from "../sessionActionWait";
import { setPaused } from "./useComposerSheetStore";
import { desktopSize, glyphSize } from "../surface/desktopSize";
import type { ConfigOption, SessionMeta } from "../protocol";

export function SessionActionConfirmDialog({
  action,
  sessionId,
  provider,
  activeTurn,
  disableRestoreFocus = false,
  onClose,
  onConfirm,
}: {
  action: SessionAction | null;
  sessionId?: string | undefined;
  provider: string;
  activeTurn: boolean;
  disableRestoreFocus?: boolean;
  onClose: () => void;
  onConfirm: (owner?: SessionActionOwner) => Promise<void>;
}): React.JSX.Element {
  void disableRestoreFocus;
  const resetting = action?.kind === "reset";
  const progress = useSessionActionProgress(resetting, onClose);
  useConfirmEnter(action !== null && !resetting, () => void onConfirm());
  const body = action !== null && (
    <>
      <DialogContentText>{action.detail}</DialogContentText>
      <ConfirmConsequence
        tone={action.destructive ? "error" : "primary"}
        irreversible={action.destructive}
      >
        {action.kind === "slash" && action.command !== undefined
          ? (
            <>
              Sends{" "}
              <Box
                component="code"
                sx={{
                  fontFamily: "ui-monospace, monospace",
                  px: 0.5,
                  py: 0.125,
                  borderRadius: 0.75,
                  bgcolor: "action.hover",
                }}
              >
                {action.command}
              </Box>{" "}
              to {provider || "the agent"}
              {activeTurn ? " (queued — the agent is mid-turn)" : ""}.
            </>
          )
          : `Resets ${provider || "the agent"} to a fresh context now${
            activeTurn ? " (ends the current turn)" : ""
          }.`}
      </ConfirmConsequence>
      {action.destructive && sessionId && <ClearBranchNotice sessionId={sessionId} />}
    </>
  );
  if (resetting) {
    return (
      <SessionActionConfirmSheet
        open
        title={`${action.label}?`}
        label="Clear"
        pendingLabel="Clearing conversation…"
        phase={progress.phase}
        onClose={progress.dismiss}
        onConfirm={() => progress.start(onConfirm)}
      >
        {body}
      </SessionActionConfirmSheet>
    );
  }
  return (
    <ConfirmSheet
      open={action !== null}
      onClose={onClose}
      title={action !== null ? `${action.label}?` : undefined}
      actions={action === null ? undefined : (
        <>
          <Button
            color="inherit"
            onClick={onClose}
            sx={{ textTransform: "none" }}
          >
            Cancel
            <Kbd keys="Esc" />
          </Button>
          <NetworkButton
            variant="contained"
            color={action.destructive ? "error" : "primary"}
            networkAction={onConfirm}
            sx={{ textTransform: "none" }}
          >
            {action.destructive ? "Clear" : "Compact"}
            <Kbd keys={`${MOD_LABEL}${ENTER_LABEL}`} />
          </NetworkButton>
        </>
      )}
    >
      {body}
    </ConfirmSheet>
  );
}

export function RecommendedRunConfigPresetButton({
  preset,
  selected,
  disabled,
  pending,
  progress,
  onActivate,
}: {
  preset: RunConfigPreset;
  selected: boolean;
  disabled: boolean;
  pending: boolean;
  progress: boolean;
  onActivate: () => void;
}): React.JSX.Element {
  const activateTap = useReliableTouchTap<HTMLButtonElement>(onActivate);

  return (
    <ButtonBase
      {...activateTap}
      disabled={disabled}
      aria-pressed={selected}
      aria-busy={pending || undefined}
      data-run-config-preset={preset.id}
      sx={{
        minHeight: 58,
        px: 1.5,
        py: 1,
        // Match the theme's 10px control radius used by the other actions in
        // this settings sheet.
        borderRadius: 1,
        border: 1,
        borderColor: selected ? "primary.main" : "divider",
        bgcolor: (_theme) =>
          selected
            ? cssTint(tokenVar("accent.solid"), 0.13)
            : cssTint(tokenVar("surface.canvas"), 0.34),
        textAlign: "left",
        justifyContent: "flex-start",
        touchAction: "manipulation",
        "&:active": { transform: "scale(0.99)" },
        "&.Mui-disabled": { opacity: 0.46 },
      }}
    >
      <Box sx={{ flex: 1, minWidth: 0 }}>
        <Stack direction="row" spacing={0.75} alignItems="center">
          <Typography variant="body2" sx={{ fontWeight: 750 }}>
            {preset.name}
          </Typography>
          {preset.isDefault && (
            <Chip
              label="Default preset"
              size="small"
              color="primary"
              variant="outlined"
              sx={{ height: 20, fontSize: "0.625rem" }}
            />
          )}
        </Stack>
        <Typography
          variant="caption"
          color="text.secondary"
          sx={{ display: "block", mt: 0.2 }}
        >
          {preset.detail}
        </Typography>
      </Box>
      <Box
        aria-hidden
        sx={{
          width: 18,
          height: 18,
          display: "grid",
          placeItems: "center",
          flexShrink: 0,
        }}
      >
        {progress ? (
          <CircularProgress size={desktopSize(14)} thickness={4.5} color="inherit" />
        ) : selected ? <Check sx={{ fontSize: glyphSize(18) }} /> : null}
      </Box>
    </ButtonBase>
  );
}

// Unified bottom sheet for touch viewports: every action lives here, none
// in a visible inline row. ChatGPT / DeepSeek / Gemini all collapse their
// composer controls behind a single `+` because chip rows wrap awkwardly
// on iPad portrait (820px) and break entirely on a 390px iPhone, while
// the bottom-sheet pattern is iOS-native muscle memory.

// Queue pause and Page view are infrequent. Keep them behind one disclosure
// so the sheet opens on identity, Provider, and Agent. Do not call this
// Workspace — that word already means a project checkout. A paused queue
// still names itself on the collapsed row.
export function WorkspaceOptionsSection({
  session,
  expanded,
  onExpandedChange,
  projection,
  onProjectionChange,
}: {
  session: SessionMeta;
  expanded: boolean;
  onExpandedChange: (expanded: boolean) => void;
  projection?: TranscriptProjection | undefined;
  onProjectionChange?: ((projection: TranscriptProjection) => void) | undefined;
}): React.JSX.Element {
  const paused = session.paused ?? false;
  const pageView = projection === "explore";
  const panelId = useId();
  return (
    <>
      <Divider />
      <Box sx={{ py: 0.75 }}>
        <ButtonBase
          aria-label={expanded
            ? "Collapse queue and view"
            : "Expand queue and view"}
          aria-expanded={expanded}
          aria-controls={panelId}
          onClick={(): void => {
            haptic();
            onExpandedChange(!expanded);
          }}
          sx={{
            width: "100%",
            minHeight: 44,
            px: 0.5,
            borderRadius: 1.5,
            justifyContent: "space-between",
            color: paused ? "warning.main" : "text.secondary",
            textAlign: "left",
            "&:active": { bgcolor: "action.hover" },
          }}
        >
          <Box sx={{ minWidth: 0, pr: 1 }}>
            <Typography variant="body2" sx={{ fontWeight: 650 }}>
              Queue & view
            </Typography>
            <Typography
              variant="caption"
              color={paused ? "warning.main" : "text.secondary"}
              sx={{ display: "block", lineHeight: 1.35 }}
            >
              {workspaceOptionsSummary({ queuePaused: paused, pageView })}
            </Typography>
          </Box>
          <ExpandMore
            fontSize="small"
            sx={{
              flexShrink: 0,
              transform: expanded ? "rotate(180deg)" : "none",
              transition: (theme) => theme.transitions.create("transform"),
            }}
          />
        </ButtonBase>
        <Collapse id={panelId} in={expanded} unmountOnExit>
          <Stack spacing={0.5} sx={{ pt: 0.5 }}>
            <ServiceGate fn="queue.pause" session={session.id} block><QueueDeliverySettings sessionId={session.id} pauseControl={false} /></ServiceGate>
            <Stack
              direction="row"
              alignItems="center"
              spacing={2}
              sx={{ minHeight: 56 }}
            >
              <Box sx={{ flex: 1, minWidth: 0 }}>
                <Typography variant="body2">Pause queue</Typography>
                <Typography variant="caption" color="text.secondary">
                  Hold the queue: a running turn still finishes, but queued messages
                  wait until you resume.
                </Typography>
              </Box>
              <Switch
                {...serviceMark("queue.pause", session.id)}
                edge="end"
                checked={paused}
                color="warning"
                inputProps={{ "aria-label": "pause queue" }}
                onChange={(e): void => {
                  haptic();
                  setPaused(session.id, e.target.checked);
                }}
              />
            </Stack>
            {projection && onProjectionChange && (
              <Stack
                direction="row"
                alignItems="center"
                spacing={2}
                sx={{ minHeight: 56 }}
              >
                <Box sx={{ flex: 1, minWidth: 0 }}>
                  <Typography variant="body2" sx={{ fontWeight: 650 }}>
                    Page view
                  </Typography>
                  <Typography
                    variant="caption"
                    color="text.secondary"
                    sx={{ display: "block", lineHeight: 1.35 }}
                  >
                    One prompt and response per page
                  </Typography>
                </Box>
                <Switch
                  {...serviceMark("conversation.pages", session.id)}
                  inputProps={{ "aria-label": "Page view" }}
                  checked={pageView}
                  onChange={(_event, checked): void =>
                    onProjectionChange(checked ? "explore" : "history")}
                />
              </Stack>
            )}
          </Stack>
        </Collapse>
      </Box>
    </>
  );
}


export function SheetDetailRow({
  label,
  value,
  mono = false,
  action,
}: {
  label: string;
  value: string;
  mono?: boolean;
  action?: ReactNode;
}): React.JSX.Element {
  return (
    <Box
      sx={{
        py: 0.75,
        display: "flex",
        gap: 2,
        alignItems: action ? "center" : "baseline",
      }}
    >
      <Typography
        variant="caption"
        color="text.secondary"
        sx={{ minWidth: 96, flexShrink: 0 }}
      >
        {label}
      </Typography>
      <Typography
        variant="body2"
        sx={{
          flex: 1,
          minWidth: 0,
          wordBreak: "break-word",
          fontFamily: mono ? MONO : "inherit",
          fontVariantNumeric: "tabular-nums",
        }}
      >
        {value}
      </Typography>
      {action}
    </Box>
  );
}

// One labelled dropdown per agent option (mode / model / effort). Collapses
// what used to be an always-expanded radio list — the sheet stays short even
// when an agent advertises a dozen models. ACP option values may be string OR
// boolean, so the <Select> is keyed on String(value) and mapped back to the
// original type on change.
export function ConfigSheetDropdown({
  option,
  disabled,
  onSelect,
}: {
  option: ConfigOption;
  disabled: boolean;
  onSelect: (value: string | boolean) => void;
}): React.JSX.Element {
  const currentKey = String(option.currentValue);
  return (
    <TextField
      select
      fullWidth
      size="small"
      disabled={disabled}
      label={option.name}
      value={currentKey}
      onChange={(e): void => {
        const picked = option.options.find(
          (o) => String(o.value) === e.target.value,
        );
        if (picked) onSelect(picked.value);
      }}
      {...(option.description ? { helperText: option.description } : {})}
    >
      {option.options.map((o) => (
        <MenuItem key={String(o.value)} value={String(o.value)}>
          {o.name}
        </MenuItem>
      ))}
    </TextField>
  );
}

export const MONO = "ui-monospace, SFMono-Regular, Menlo, monospace";

