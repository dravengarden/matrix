import { useEffect, useRef, useState } from "react";
import {
  Button,
  DialogContentText,
  Stack,
  TextField,
  ToggleButton,
  ToggleButtonGroup,
  Typography,
} from "@mui/material";
import { Kbd, useConfirmEnter } from "./Kbd";
import { ENTER_LABEL, MOD_LABEL } from "./platform";
import { NetworkButton } from "./NetworkActionFeedback";
import { type UsageAccountCard, usageResetNotice, usageResetUnavailableMessage } from "./usageAccounts";
import { acceptedScheduleTime } from "./usageLimits";
import {
  cancelNearestResetSchedule,
  consumeNearestReset,
  ResetOutcomeUnknown,
  ResetWaitCancelled,
  scheduleNearestReset,
  sleepUnlessAborted,
  type UsageResetTarget,
} from "./usageApi";

export type UsageResetMode = "schedule" | "now";

/** One card's reset confirmation: schedule the nearest reset or use it now,
 * each behind the typed `confirm`. Mobile (ConfirmSheet) and Desktop (Dialog)
 * render the same flow through their own surface. */
export interface UsageResetFlow {
  open: boolean;
  mode: UsageResetMode;
  fireAt: string;
  confirmText: string;
  busy: boolean;
  /** A paced reset waits for the Provider window; nothing was sent yet. */
  waiting: string | null;
  error: string | null;
  /** The confirmation and, for a schedule, its time are complete. */
  ready: boolean;
  /** Whether this card may schedule its reset. */
  scheduling: boolean;
  setFireAt: (value: string) => void;
  setConfirmText: (value: string) => void;
  openDialog: () => void;
  close: () => void;
  changeMode: (value: UsageResetMode | null) => void;
  cancelSchedule: () => Promise<void>;
  submit: () => Promise<void>;
}

/** Service and named targets both schedule, unless the Service has no timer;
 * without a target nothing does. */
export function resetMayBeScheduled(target: UsageResetTarget | undefined): boolean {
  return target !== undefined && (target.kind === "service" || target.nowOnly !== true);
}

function targetKey(target: UsageResetTarget | undefined): string {
  return target === undefined ? "" : target.kind === "service" ? `service:${target.provider}` : `account:${target.accountId}`;
}

export function useUsageResetFlow(
  target: UsageResetTarget | undefined,
  nearestCreditId: string | undefined,
  onUsageChanged: () => Promise<void>,
): UsageResetFlow {
  const scheduling = resetMayBeScheduled(target);
  const initialMode: UsageResetMode = scheduling ? "schedule" : "now";
  const [open, setOpen] = useState(false);
  const [mode, setMode] = useState<UsageResetMode>(initialMode);
  /** The account and grant confirmed at open; a change needs a new confirmation. */
  const [pinned, setPinned] = useState<{ target: string; creditId: string | undefined } | null>(null);
  /** An unknown outcome locks the dialog until it is opened again. */
  const [locked, setLocked] = useState(false);
  const [fireAt, setFireAt] = useState("");
  const [confirmText, setConfirmText] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  /** When a paced reset is resent; only then may the dialog close mid-run. */
  const [waitingUntil, setWaitingUntil] = useState<number | null>(null);
  const [now, setNow] = useState(() => Date.now());
  const pacing = useRef<AbortController | null>(null);
  useEffect(() => () => {
    pacing.current?.abort();
  }, []);
  useEffect(() => {
    if (waitingUntil === null) return;
    const timer = setInterval(() => setNow(Date.now()), 1_000);
    return () => clearInterval(timer);
  }, [waitingUntil]);
  const scheduleValid = fireAt !== "" && new Date(fireAt).getTime() > Date.now();
  const changed = open && pinned !== null &&
    (pinned.target !== targetKey(target) || (mode === "now" && pinned.creditId !== nearestCreditId));
  const ready = !busy && !locked && !changed && confirmText === "confirm" &&
    (mode !== "schedule" || scheduleValid);
  const clear = (): void => {
    setMode(initialMode);
    setFireAt("");
    setConfirmText("");
    setError(null);
  };
  const run = async (action: () => Promise<void>, failure: string): Promise<void> => {
    setBusy(true);
    setError(null);
    try {
      await action();
      await onUsageChanged();
    } catch (cause) {
      if (cause instanceof ResetWaitCancelled) return;
      if (cause instanceof ResetOutcomeUnknown) {
        setLocked(true);
        void onUsageChanged().catch(() => undefined);
      }
      setError(cause instanceof Error ? cause.message : failure);
    } finally {
      setBusy(false);
      setWaitingUntil(null);
      pacing.current = null;
    }
  };
  const submit = async (): Promise<void> => {
    if (target === undefined || pinned === null || !ready) return;
    await run(async () => {
      if (mode === "schedule") {
        await scheduleNearestReset(target, new Date(fireAt).getTime(), confirmText);
      } else {
        // Exactly the grant confirmed when the dialog opened. A paced
        // refusal sent nothing: wait for the Provider window and resend.
        const controller = new AbortController();
        pacing.current = controller;
        await consumeNearestReset(target, pinned.creditId, confirmText, {
          signal: controller.signal,
          onPaced: (retryAtMs) => {
            setNow(Date.now());
            setWaitingUntil(retryAtMs);
          },
          sleep: async (ms, signal) => {
            try {
              await sleepUnlessAborted(ms, signal);
            } finally {
              // Not cancellable again until the next paced refusal.
              setWaitingUntil(null);
            }
          },
        });
      }
      setOpen(false);
      setMode(initialMode);
      setConfirmText("");
    }, "Could not use reset");
  };
  useConfirmEnter(open, () => void submit());
  return {
    open,
    mode,
    fireAt,
    confirmText,
    busy,
    waiting: waitingUntil === null ? null : `The Provider is pacing usage requests. Matrix holds it for this reset and sends it in ${
      Math.max(1, Math.ceil((waitingUntil - now) / 1_000))
    }s. No reset has been sent yet.`,
    error: error ?? (changed ? "The available reset changed. Close and confirm again." : null),
    ready,
    scheduling,
    setFireAt,
    setConfirmText,
    openDialog: () => {
      clear();
      setLocked(false);
      setPinned({ target: targetKey(target), creditId: nearestCreditId });
      setOpen(true);
    },
    close: () => {
      if (busy && waitingUntil === null) return;
      pacing.current?.abort();
      setOpen(false);
      clear();
    },
    changeMode: (value) => {
      if (!value || value === mode || busy || (value === "schedule" && !scheduling)) return;
      setMode(value);
      setConfirmText("");
      setError(null);
    },
    cancelSchedule: async () => {
      if (target === undefined) return;
      await run(() => cancelNearestResetSchedule(target), "Could not cancel schedule");
    },
    submit,
  };
}

/** The dialog body shared by the Mobile sheet and the Desktop dialog. */
export function UsageResetFields({ flow, notice }: {
  flow: UsageResetFlow;
  notice?: { paused: boolean; message: string } | undefined;
}): React.JSX.Element {
  return (
    <>
      <DialogContentText>
        {flow.mode === "schedule"
          ? "At the selected time, Matrix will use the earliest-expiring reset then available."
          : "Matrix will immediately use the earliest-expiring available reset. This cannot be undone."}
      </DialogContentText>
      {flow.scheduling && <ToggleButtonGroup
        exclusive
        fullWidth
        value={flow.mode}
        onChange={(_event, value: UsageResetMode | null) => flow.changeMode(value)}
        aria-label="Reset timing"
        sx={{ mt: 2 }}
      >
        <ToggleButton value="schedule">Schedule</ToggleButton>
        <ToggleButton value="now" color="error">Now</ToggleButton>
      </ToggleButtonGroup>}
      {flow.mode === "schedule" && notice?.paused && (
        <Typography color="warning.main" variant="body2" role="status" sx={{ mt: 2 }}>
          {notice.message}
        </Typography>
      )}
      {flow.mode === "schedule" && (
        <TextField
          type="datetime-local"
          fullWidth
          label="Run at"
          value={flow.fireAt}
          onChange={(event) => flow.setFireAt(acceptedScheduleTime(event.target.value))}
          slotProps={{ inputLabel: { shrink: true } }}
          helperText="Choose a time at least one minute ahead"
          sx={{ mt: 2 }}
        />
      )}
      <TextField
        autoComplete="off"
        fullWidth
        label="Type confirm to continue"
        value={flow.confirmText}
        onChange={(event) => flow.setConfirmText(event.target.value)}
        sx={{ mt: 2 }}
      />
      {flow.waiting && (
        <Typography color="text.secondary" variant="body2" role="status" sx={{ mt: 1 }}>
          {flow.waiting}
        </Typography>
      )}
      {flow.error && (
        <Typography color="error.main" variant="body2" sx={{ mt: 1 }}>
          {flow.error}
        </Typography>
      )}
    </>
  );
}

export function UsageResetActions({ flow }: { flow: UsageResetFlow }): React.JSX.Element {
  return (
    <>
      <Button onClick={flow.close} disabled={flow.busy && !flow.waiting}>
        Cancel
        <Kbd keys="Esc" availability={flow.busy && !flow.waiting ? "inactive" : "available"} />
      </Button>
      <NetworkButton
        variant="contained"
        color={flow.mode === "now" ? "error" : "primary"}
        disabled={!flow.ready}
        networkAction={flow.submit}
      >
        {flow.mode === "schedule" ? "Schedule reset" : "Reset now"}
        <Kbd
          keys={`${MOD_LABEL}${ENTER_LABEL}`}
          availability={flow.ready ? "available" : "inactive"}
        />
      </NetworkButton>
    </>
  );
}

/** Why a card cannot spend its reset. */
export function ResetUnavailable({ account }: { account: UsageAccountCard }): React.JSX.Element | null {
  const message = usageResetUnavailableMessage(account);
  return message === undefined ? null : (
    <Typography variant="caption" color="text.secondary" data-reset-unavailable>
      {message}
    </Typography>
  );
}

/** Why scheduled resets do not run, or what became of the last one. */
export function ResetNotice({ account }: { account: UsageAccountCard }): React.JSX.Element | null {
  const notice = usageResetNotice(account);
  return notice === undefined ? null : (
    <Typography variant="caption" color="warning.main" data-reset-notice>
      {notice.message}
    </Typography>
  );
}

/** A named account's pending schedule while its reset cannot be spent now
 * (credits gone, Machine offline): still shown and cancellable. The timer
 * withdraws it, unspent, if it cannot run when due. */
export function PendingResetSchedule({ accountId, when, onUsageChanged }: {
  accountId: string;
  /** The formatted fire time. */
  when: string;
  onUsageChanged: () => Promise<void>;
}): React.JSX.Element {
  const [error, setError] = useState<string | null>(null);
  const cancel = async (): Promise<void> => {
    setError(null);
    try {
      await cancelNearestResetSchedule({ kind: "account", accountId });
      await onUsageChanged();
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : "Could not cancel schedule");
    }
  };
  return (
    <Stack spacing={0.25} data-pending-reset-schedule>
      <Stack direction="row" alignItems="center" justifyContent="space-between" spacing={1}>
        <Typography variant="caption" color="text.secondary">Reset scheduled {when}</Typography>
        <NetworkButton size="small" networkAction={cancel}>Cancel</NetworkButton>
      </Stack>
      {error && <Typography variant="caption" color="error.main">{error}</Typography>}
    </Stack>
  );
}
