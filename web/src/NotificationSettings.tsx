import { CheckCircleOutline, NotificationsActiveOutlined } from "@mui/icons-material";
import { Alert, Box, Button, Chip, Divider, Stack, Switch, Typography } from "@mui/material";
import { type ReactNode, useContext, useEffect, useState } from "react";
import { SurfaceContext } from "./surface/SurfaceProfile";
import { ChoiceMenu } from "./ui/workbench";
import {
  DESKTOP_TOAST_PLACEMENTS,
  setDesktopToastPlacement,
  useDesktopToastPlacement,
} from "./ui/toast";
import { DesktopPanel } from "./desktop/DesktopPanel";
import { Held } from "./service/ServiceGate";
import { type Notices, type NoticeChoices, NOTICES_HELD, serviceNotices } from "./service/serviceNotices";
import { isNativeShell } from "./nativeShell";
import {
  disableSystemNotifications,
  notificationPermissionState,
  presentTestNotification,
  type SessionNotificationCategory,
  type SystemNotificationPreferences,
  updateSystemNotificationPreferences,
  useSystemNotificationPreferences,
} from "./systemNotifications.ts";
import {
  setNotifySetting,
  setVibrateSetting,
  useNotifySetting,
  useVibrateSetting,
} from "./turnNotify.ts";

const CATEGORIES: readonly {
  key: SessionNotificationCategory;
  label: string;
  description: string;
}[] = [
  {
    key: "input",
    label: "Needs your input",
    description: "A tool or an agent call is waiting for your decision",
  },
  {
    key: "error",
    label: "Failures",
    description: "A task failed or a session cannot continue normally",
  },
  {
    key: "completed",
    label: "Tasks finished",
    description: "A subagent or an agent call completed",
  },
];

function PreferenceRow({
  label,
  description,
  checked,
  disabled = false,
  onChange,
}: {
  label: string;
  description: string;
  checked: boolean;
  disabled?: boolean;
  onChange: (checked: boolean) => void;
}): React.JSX.Element {
  return (
    <Stack direction="row" alignItems="center" justifyContent="space-between" spacing={2}>
      <Stack sx={{ minWidth: 0 }}>
        <Typography variant="body2">{label}</Typography>
        <Typography variant="caption" color="text.secondary">
          {description}
        </Typography>
      </Stack>
      <Switch
        checked={checked}
        disabled={disabled}
        onChange={(event): void => onChange(event.target.checked)}
        slotProps={{ input: { "aria-label": label } }}
      />
    </Stack>
  );
}

function ToastPlacementRow() {
  const placement = useDesktopToastPlacement();
  const [open, setOpen] = useState(false);
  return (
    <Stack direction="row" alignItems="center" justifyContent="space-between" spacing={2}>
      <Stack sx={{ minWidth: 0 }}>
        <Typography variant="body2">Desktop toast placement</Typography>
        <Typography variant="caption" color="text.secondary">
          Notification cards stack at this edge of the workspace on this device.
        </Typography>
      </Stack>
      <ChoiceMenu
        label="Desktop toast placement"
        options={DESKTOP_TOAST_PLACEMENTS.map((option) => ({ ...option, short: option.title }))}
        value={placement}
        onChange={setDesktopToastPlacement}
        open={open}
        onOpenChange={setOpen}
      />
    </Stack>
  );
}

function NotificationGroup({
  embedded,
  label,
  description,
  actions,
  children,
}: {
  embedded: boolean;
  label: string;
  description: string;
  actions?: ReactNode;
  children: ReactNode;
}): React.JSX.Element {
  if (!embedded) {
    return (
      <DesktopPanel label={label} description={description} actions={actions}>
        <Stack spacing={1.75} sx={{ px: 1.5, pt: 1.25, pb: 0.75 }}>
          {children}
        </Stack>
      </DesktopPanel>
    );
  }
  return (
    <Stack spacing={1.75}>
      <Stack direction="row" alignItems="flex-start" spacing={1.25}>
        <Box sx={{ flex: 1, minWidth: 0 }}>
          <Typography variant="overline" color="text.secondary">
            {label}
          </Typography>
          <Typography variant="caption" color="text.secondary" display="block">
            {description}
          </Typography>
        </Box>
        {actions}
      </Stack>
      {children}
    </Stack>
  );
}

// Only installations already enrolled by an older Web build see these controls.
// Preserve their privacy/category choices and allow them to remove the legacy
// endpoint, but never offer permission onboarding or re-enrollment.
function LegacyBrowserNotifications({
  embedded,
  preferences,
}: {
  embedded: boolean;
  preferences: SystemNotificationPreferences;
}): React.JSX.Element {
  const [permission, setPermission] = useState(notificationPermissionState);
  const [removing, setRemoving] = useState(false);
  const [testSent, setTestSent] = useState(false);
  const [error, setError] = useState<string | null>(null);
  useEffect(() => {
    const refreshPermission = (): void => setPermission(notificationPermissionState());
    globalThis.addEventListener("focus", refreshPermission);
    globalThis.document?.addEventListener("visibilitychange", refreshPermission);
    return () => {
      globalThis.removeEventListener("focus", refreshPermission);
      globalThis.document?.removeEventListener("visibilitychange", refreshPermission);
    };
  }, []);

  const allowed = permission === "granted";
  const status = allowed
    ? "Allowed by browser"
    : permission === "denied"
      ? "Blocked by system"
      : "Unavailable";

  return (
    <NotificationGroup
      embedded={embedded}
      label="Legacy browser notifications"
      description="New browser push subscriptions are no longer offered."
      actions={<Chip size="small" label={status} variant="outlined" sx={{ flexShrink: 0 }} />}
    >
      {error && <Alert severity="error">{error}</Alert>}
      <Stack direction="row" spacing={1} flexWrap="wrap" useFlexGap>
        <Button
          variant="outlined"
          disabled={removing}
          onClick={(): void => {
            setRemoving(true);
            setError(null);
            void disableSystemNotifications()
              .catch((cause) =>
                setError(
                  cause instanceof Error ? cause.message : "Notifications could not be removed.",
                ),
              )
              .finally(() => setRemoving(false));
          }}
        >
          {removing ? "Removing…" : "Remove browser subscription"}
        </Button>
        {allowed && (
          <Button
            variant="outlined"
            startIcon={testSent ? <CheckCircleOutline /> : <NotificationsActiveOutlined />}
            onClick={async (): Promise<void> => {
              setTestSent(await presentTestNotification());
              globalThis.setTimeout(() => setTestSent(false), 2000);
            }}
          >
            {testSent ? "Sent" : "Send test"}
          </Button>
        )}
      </Stack>
      <PreferenceRow
        label="Show session names"
        description="Include task names on the Lock Screen; off by default for privacy"
        checked={preferences.showSessionNames}
        disabled={!allowed || removing}
        onChange={(checked): void =>
          updateSystemNotificationPreferences({ showSessionNames: checked })
        }
      />
      {CATEGORIES.map((category) => (
        <PreferenceRow
          key={category.key}
          label={category.label}
          description={category.description}
          checked={preferences.categories[category.key]}
          disabled={!allowed || removing}
          onChange={(checked): void =>
            updateSystemNotificationPreferences({
              categories:
                category.key === "input"
                  ? { input: checked, permission: checked }
                  : { [category.key]: checked },
            })
          }
        />
      ))}
      <Typography variant="caption" color="text.secondary">
        Mute or unmute an individual session from its ••• menu. System permission always takes
        priority.
      </Typography>
    </NotificationGroup>
  );
}

/** Notices of the new Matrix, with one switch for this browser. */
function ServiceNotices({ embedded }: { embedded: boolean }): React.JSX.Element | null {
  const service = serviceNotices();
  const [state, setState] = useState<Notices>();
  const [choices, setChoices] = useState<NoticeChoices>();
  const [unconfirmed, setUnconfirmed] = useState(false);
  useEffect(() => {
    if (!service || state !== "on") {
      setChoices(undefined);
      return;
    }
    let current = true;
    void service.preferences().then((v) => current && setChoices(v));
    return () => { current = false; };
  }, [service, state]);
  const [busy, setBusy] = useState(false);
  const [answer, setAnswer] = useState<"unclear" | "failed">();
  useEffect(() => {
    if (!service) return undefined;
    let shown = true;
    const read = (): void =>
      void service.read().then(
        (next) => shown && setState(next),
        () => shown && setState("away"),
      );
    read();
    globalThis.addEventListener("matrix-connected", read);
    // The permission changes in the settings of the device.
    globalThis.document.addEventListener("visibilitychange", read);
    return () => {
      shown = false;
      globalThis.document.removeEventListener("visibilitychange", read);
      globalThis.removeEventListener("matrix-connected", read);
    };
  }, [service]);
  if (!service) return null;
  const change = (on: boolean): void => {
    setBusy(true);
    setAnswer(undefined);
    void service
      .change(on ? "subscribe" : "remove")
      .then(async (result) => {
        if (result !== "done") setAnswer(result);
        setState(await service.read());
      })
      .catch(() => setAnswer("failed"))
      .finally(() => setBusy(false));
  };
  const held = state && NOTICES_HELD[state];
  const row = (
    <PreferenceRow
      label="Session notifications"
      description="When a session needs your input, fails or finishes, also while Matrix is closed"
      checked={state === "on"}
      disabled={busy || state === undefined || held !== undefined}
      onChange={change}
    />
  );
  return (
    <NotificationGroup
      embedded={embedded}
      label="Browser notifications"
      description="Notifications of this browser while Matrix is closed."
    >
      {held === undefined ? row : <Held reason={held} block>{row}</Held>}
      {([["input", "Needs your input"], ["error", "Failures"], ["completed", "Turns finished"]] as const).map(([key, label]) => (
        <PreferenceRow
          key={key}
          label={label}
          description={choices ? "For this browser" : "Available with a supported subscription"}
          checked={choices?.[key] ?? false}
          disabled={busy || !choices}
          onChange={(on) => {
            if (!choices) return;
            const wish = { ...choices, [key]: on };
            setBusy(true);
            setAnswer(undefined);
            setUnconfirmed(false);
            void service.select(wish).then(async (ok) => {
              if (!ok) setUnconfirmed(true);
              setChoices(ok ? wish : await service.preferences());
            }).catch(() => setAnswer("failed")).finally(() => setBusy(false));
          }}
        />
      ))}
      {unconfirmed && <Alert severity="warning">Not confirmed. Check the choices before you try again.</Alert>}
      {held !== undefined && state !== "later" && state !== "unable" && (
        <Alert severity={state === "install" ? "info" : "warning"}>{held}</Alert>
      )}
      {answer && held === undefined && (
        <Alert severity="error">
          {answer === "unclear"
            ? "Change unconfirmed. Use the switch again to check."
            : "Could not change this. Check the notification permission and the connection."}
        </Alert>
      )}
    </NotificationGroup>
  );
}

export function NotificationSettingsContent({
  embedded = false,
}: {
  embedded?: boolean;
} = {}): React.JSX.Element {
  const preferences = useSystemNotificationPreferences();
  const desktop = useContext(SurfaceContext)?.kind === "desktop";
  const sound = useNotifySetting();
  const vibration = useVibrateSetting();
  // The native shell's notification capabilities are independent of browser
  // PushManager permissions. Never expose the old browser setup there.
  const hasLegacyEnrollment = preferences.enabled && !isNativeShell();

  return (
    <Stack
      spacing={2}
      data-notification-settings="true"
      sx={embedded ? { pt: 0, pb: 0 } : { pt: { xs: 1.5, md: 0 }, pb: { xs: 12, md: 0 } }}
    >
      <NotificationGroup
        embedded={embedded}
        label="In-app alerts"
        description={
          desktop
            ? "Sound, haptics and notifications while Matrix is open."
            : "Sound and haptics while Matrix is open."
        }
      >
        <PreferenceRow
          label="In-app sound"
          description="Play Matrix's chime when the open app is in the background"
          checked={sound}
          onChange={setNotifySetting}
        />
        <PreferenceRow
          label="In-app vibration"
          description="Use Matrix haptics when supported by the open app"
          checked={vibration}
          onChange={setVibrateSetting}
        />
        {desktop && <ToastPlacementRow />}
      </NotificationGroup>
      <ServiceNotices embedded={embedded} />
      {hasLegacyEnrollment && (
        <>
          {embedded && <Divider />}
          <LegacyBrowserNotifications embedded={embedded} preferences={preferences} />
        </>
      )}
    </Stack>
  );
}
