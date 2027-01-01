import { CodexDeviceSignIn, deviceCode } from "./CodexDeviceSignIn";
import { desktopSize } from "./surface/desktopSize";
import {
  Alert,
  Button,
  CircularProgress,
  MenuItem,
  Stack,
  TextField,
  Typography,
} from "@mui/material";
import { useState } from "react";
import { machineAway } from "./machinePresence";
import { ConfirmSheet } from "./Sheet";
import { useSubscriptionLoginFormController } from "./useSubscriptionLoginFormController";
import { SubscriptionAuthorization } from "./SubscriptionAuthorization";
import { SubscriptionLoginRecovery } from "./SubscriptionLoginRecovery";
import { loginReasonText } from "./loginReasons";
import {
  canReplaceLogin,
  loginCompleted,
  loginFailure,
  loginLink,
  type LoginScope,
} from "./subscriptionLoginController";

const stateLabel: Record<string, string> = {
  active: "Waiting for authorization",
  completed: "Signed in on this Machine",
  binding_pending: "Verifying account identity",
  binding_unavailable: "Account binding is unavailable",
  unknown: "Status is unknown. Check the original sign-in before starting another.",
  inactive: "This sign-in expired or disconnected. Start again for a new authorization link.",
  cancelling: "Cancellation pending",
  cancellation_requested: "Cancellation requested. The Machine has not confirmed cleanup yet.",
  cancelled: "Cancelled; cleanup is not confirmed",
  not_started: "Sign-in did not start",
};

export function SubscriptionLogin({
  scope,
  label,
  disabled,
  loginAllowed = true,
  request,
  status,
  startLabel = "Sign in…",
  machine,
  onChange,
}: {
  scope: LoginScope;
  label: string;
  disabled: boolean;
  loginAllowed?: boolean;
  request?: string;
  status?: string;
  startLabel?: string;
  machine?: string;
  onChange?: () => void;
}): React.JSX.Element {
  const [open, setOpen] = useState(false);
  const [lockedMachine, setLockedMachine] = useState<string | undefined>(undefined);
  const openModal = () => {
    setLockedMachine(machine);
    setOpen(true);
  };
  const close = () => {
    setOpen(false);
    setLockedMachine(undefined);
    onChange?.();
  };
  return (
    <>
      <Button disabled={disabled} onClick={openModal}>
        {request ? (status === "completed" ? "Details" : "Continue sign-in") : startLabel}
      </Button>
      <ConfirmSheet open={open} onClose={close} title={label} wide>
        {open && (
          <SubscriptionLoginForm
            scope={scope}
            label={label}
            loginAllowed={loginAllowed}
            onClose={close}
            {...(request ? { request } : {})}
            {...(lockedMachine ? { machine: lockedMachine } : {})}
          />
        )}
      </ConfirmSheet>
    </>
  );
}

interface LoginFormProps {
  scope: LoginScope;
  label: string;
  onClose: () => void;
  request?: string;
  machine?: string;
  loginAllowed?: boolean;
  onStarted?: (request: string) => void;
}
export function SubscriptionLoginForm(props: LoginFormProps): React.JSX.Element {
  const { scope, request } = props;
  // A changed account/request is a different form, including its async owner,
  // selected Machine, authorization code and in-flight browser callbacks.
  return (
    <ScopedSubscriptionLoginForm
      key={JSON.stringify([scope.owner, scope.dataset, scope.provider, scope.account, request])}
      {...props}
    />
  );
}

function machineDisplayName(
  machines: readonly { id: string; display_name?: string | null }[],
  machineId: string | undefined,
): string {
  if (!machineId) return "";
  return machines.find((entry) => entry.id === machineId)?.display_name || machineId;
}

function ScopedSubscriptionLoginForm({
  scope,
  label,
  onClose,
  request,
  machine: initialMachine,
  loginAllowed = true,
  onStarted,
}: LoginFormProps): React.JSX.Element {
  const c = useSubscriptionLoginFormController({
    scope,
    ...(request !== undefined ? { request } : {}),
    ...(initialMachine !== undefined ? { machine: initialMachine } : {}),
    ...(onStarted !== undefined ? { onStarted } : {}),
  });
  const {
    machines,
    view,
    options,
    renewing,
    setNewSignIn,
    reference,
    knownRequest,
    requestMismatch,
    pendingMachineConflict,
    setContinueSavedMachine,
    setMachine,
    owner,
    checkStatus,
    challenge,
    clock,
  } = c;

  if (view.storageBlocked)
    return (
      <SubscriptionLoginRecovery
        owner={owner}
        view={view}
        reference={reference}
        onClose={onClose}
      />
    );
  if (requestMismatch) {
    return (
      <RequestMismatchView
        busy={view.busy}
        onContinue={() => {
          setNewSignIn(true);
          checkStatus();
        }}
        onClose={onClose}
      />
    );
  }
  if (pendingMachineConflict && view.pending) {
    return (
      <PendingMachineConflictView
        savedMachine={machineDisplayName(machines, view.pending.machine)}
        targetMachine={machineDisplayName(machines, initialMachine)}
        busy={view.busy}
        onContinue={() => {
          setContinueSavedMachine(true);
          if (view.pending) setMachine(view.pending.machine);
          checkStatus();
        }}
        onClose={onClose}
      />
    );
  }
  if (reference && view.pending && !knownRequest) {
    return (
      <UnknownReferenceView
        error={view.error}
        busy={view.busy}
        onCheck={() => void owner.resume(reference)}
        onClose={onClose}
      />
    );
  }
  const failure = loginFailure(view);
  const link =
    !failure &&
    !view.pending?.codeState &&
    view.observation?.status === "active" &&
    !view.observation.cancel_requested &&
    !view.pending?.cancelling &&
    challenge &&
    challenge.expires_at_ms > Math.max(clock, Date.now())
      ? loginLink(challenge.verification_url)
      : undefined;
  const done = loginCompleted(view);
  const renewalRequired =
    !reference && !view.pending && Boolean(options?.native_profile?.renewal_required);
  const alreadySignedIn =
    !reference && !view.pending && Boolean(options?.native_profile) && !renewalRequired;
  const showLoginSetup = !alreadySignedIn || renewing;
  const cancelling = view.pending?.cancelling || view.observation?.cancel_requested;
  const cancellationAcknowledged = view.observation?.cancel_requested === true;
  const codeState = view.pending?.codeState;
  const verifying =
    !cancelling &&
    !failure &&
    !view.error &&
    (view.observation?.status === "binding_pending" ||
      (view.observation?.status === "active" && Boolean(codeState)));
  const machineName = machineDisplayName(machines, view.pending?.machine) || undefined;
  return (
    <Stack spacing={1.5}>
      <SubscriptionLoginSetupFields
        c={c}
        label={label}
        loginAllowed={loginAllowed}
        machineName={machineName}
        done={done}
        cancelling={cancelling}
        failure={failure}
        alreadySignedIn={alreadySignedIn}
        renewalRequired={renewalRequired}
        showLoginSetup={showLoginSetup}
      />
      <SubscriptionLoginPendingStatus
        c={c}
        label={label}
        scope={scope}
        loginAllowed={loginAllowed}
        done={done}
        failure={failure}
        link={link}
        cancelling={cancelling}
        cancellationAcknowledged={cancellationAcknowledged}
        codeState={codeState}
        verifying={verifying}
      />
      <SubscriptionLoginActions
        c={c}
        loginAllowed={loginAllowed}
        onClose={onClose}
        done={done}
        alreadySignedIn={alreadySignedIn}
        showLoginSetup={showLoginSetup}
        cancellationAcknowledged={cancellationAcknowledged}
        codeState={codeState}
      />
    </Stack>
  );
}

type LoginController = ReturnType<typeof useSubscriptionLoginFormController>;

function RequestMismatchView({
  busy,
  onContinue,
  onClose,
}: {
  busy: boolean;
  onContinue: () => void;
  onClose: () => void;
}): React.JSX.Element {
  return (
    <Stack spacing={1.5}>
      <Alert severity="warning">
        Another sign-in is saved in this tab. Continue that attempt, or close this link. No new
        login has been started.
      </Alert>
      <Button variant="contained" disabled={busy} onClick={onContinue}>
        Continue saved sign-in
      </Button>
      <Button onClick={onClose}>Back to Matrix</Button>
    </Stack>
  );
}

function UnknownReferenceView({
  error,
  busy,
  onCheck,
  onClose,
}: {
  error: string;
  busy: boolean;
  onCheck: () => void;
  onClose: () => void;
}): React.JSX.Element {
  return (
    <Stack spacing={1.5}>
      {error ? (
        <Alert severity="warning">{error}</Alert>
      ) : (
        <Typography role="status">Checking the original sign-in…</Typography>
      )}
      <Button disabled={busy} onClick={onCheck}>
        Check status
      </Button>
      <Button onClick={onClose}>Back to Matrix</Button>
    </Stack>
  );
}

function PendingMachineConflictView({
  savedMachine,
  targetMachine,
  busy,
  onContinue,
  onClose,
}: {
  savedMachine: string;
  targetMachine: string;
  busy: boolean;
  onContinue: () => void;
  onClose: () => void;
}): React.JSX.Element {
  return (
    <Stack spacing={1.5}>
      <Alert severity="warning">
        Another sign-in for {savedMachine} is already saved in this tab. Continue or cancel it
        before starting a sign-in on {targetMachine}. No new login has been started.
      </Alert>
      <Button variant="contained" disabled={busy} onClick={onContinue}>
        Continue saved sign-in
      </Button>
      <Button onClick={onClose}>Back to Matrix</Button>
    </Stack>
  );
}

function SubscriptionLoginPendingStatus({
  c,
  label,
  scope,
  loginAllowed,
  done,
  failure,
  link,
  cancelling,
  cancellationAcknowledged,
  codeState,
  verifying,
}: {
  c: LoginController;
  label: string;
  scope: LoginScope;
  loginAllowed: boolean;
  done: boolean;
  failure: string | undefined;
  link: string | undefined;
  cancelling: boolean | undefined;
  cancellationAcknowledged: boolean;
  codeState: string | undefined;
  verifying: boolean;
}): React.JSX.Element {
  const { view, checksPaused, challenge, clock, owner, sharedCodex, zh } = c;
  const code = sharedCodex && link && challenge ? deviceCode(challenge) : undefined;
  const expired = challenge && challenge.expires_at_ms <= Math.max(clock, Date.now()) &&
    view.observation?.status === "active";
  return (
    <>
      {done && (
        <Alert severity="success" role="status">
          {sharedCodex ? (zh ? "Codex 登录成功。" : "Signed in to Codex.") :
            c.shared ? (zh ? "共享登录成功。" : "Shared sign-in complete.") : "Signed in on this Machine"}
          {c.shared && c.confirmed && (
            <Typography variant="body2">
              {c.confirmed.length ? (zh ? "已确认登录的机器：" : "Confirmed by ") + c.confirmed.join(", ")
                : zh ? "正在等待机器确认。" : "Waiting for Machine confirmation."}
            </Typography>
          )}
        </Alert>
      )}
      {code && loginAllowed && (
        <Typography role="status" variant="body2" fontWeight={600}>
          {zh ? "正在等待 Codex 登录…" : "Waiting for Codex sign-in…"}
        </Typography>
      )}
      {view.pending && !failure && !done && !code && !(sharedCodex && expired) && (
        <Stack direction="row" alignItems="center" spacing={1} role="status">
          {verifying && !checksPaused && (
            <CircularProgress size={desktopSize(16)} aria-label="Checking sign-in" />
          )}
          <Typography variant="body2">
            {cancelling
              ? stateLabel[cancellationAcknowledged ? "cancellation_requested" : "cancelling"]
              : verifying
                ? codeState === "submitting"
                  ? "Submitting authorization code…"
                  : codeState === "unconfirmed"
                    ? "Code delivery is unconfirmed. Checking this sign-in…"
                    : "Verifying sign-in…"
                : !view.observation && view.checking
                  ? "Checking sign-in…"
                  : view.observation?.status === "active" && !challenge
                    ? "Preparing authorization link…"
                    : (stateLabel[view.observation?.status ?? "unknown"] ??
                      "Sign-in needs reconciliation")}
          </Typography>
        </Stack>
      )}
      {checksPaused && !done && !cancelling && (
        <Typography variant="caption" color="text.secondary">
          {zh ? "自动检查已暂停。请选择“检查状态”继续。" : "Automatic checks paused. Choose Check status to continue."}
        </Typography>
      )}
      {codeState === "unconfirmed" && !done && !cancelling && !failure && (
        <Typography variant="caption" color="text.secondary">
          Check status before trying again. If verification does not finish, choose Cancel sign-in,
          then Start again for a new authorization link.
        </Typography>
      )}
      {!failure &&
        !cancelling &&
        !codeState &&
        expired && (
          <Alert severity="info">
            {sharedCodex
              ? zh ? "代码已过期，请重新开始。" : "Code expired. Choose Start again for a new code."
              : "The authorization link has expired. Choose Start again to request a new one."}
          </Alert>
        )}
      {loginAllowed && code && challenge && (
        <CodexDeviceSignIn key={challenge.request_id} label={label} code={code}
          until={challenge.expires_at_ms} zh={zh} />
      )}
      {loginAllowed && !code && link && challenge && (
        <SubscriptionAuthorization
          key={JSON.stringify([challenge.request_id, link, challenge.expires_at_ms])}
          label={label}
          scope={scope}
          machine={view.pending?.machine}
          link={link}
          challenge={challenge}
          busy={view.busy}
          checking={view.checking === true}
          submit={(code) => owner.submit(code)}
        />
      )}
    </>
  );
}

function SubscriptionLoginActions({
  c,
  loginAllowed,
  onClose,
  done,
  alreadySignedIn,
  showLoginSetup,
  cancellationAcknowledged,
  codeState,
}: {
  c: LoginController;
  loginAllowed: boolean;
  onClose: () => void;
  done: boolean;
  alreadySignedIn: boolean;
  showLoginSetup: boolean;
  cancellationAcknowledged: boolean;
  codeState: string | undefined;
}): React.JSX.Element {
  const {
    view,
    reference,
    options,
    method,
    renewing,
    setRenewing,
    setOptions,
    setMethod,
    setMachine,
    setNewSignIn,
    setReadinessRevision,
    owner,
    resetChecks,
    checkStatus,
  } = c;
  return (
    <Stack direction="row" spacing={1} flexWrap="wrap" useFlexGap>
      {alreadySignedIn && !renewing && (
        <>
          <Button variant="contained" onClick={onClose}>
            Close
          </Button>
          <Button
            disabled={!loginAllowed || view.busy || !options?.available}
            onClick={() => setRenewing(true)}
          >
            Sign in again…
          </Button>
        </>
      )}
      {!reference && !view.pending && showLoginSetup && (
        <Button
          variant="contained"
          disabled={!loginAllowed || view.busy || !options?.available || !method}
          onClick={() => {
            if (options)
              void (async () => {
                resetChecks();
                await owner.start(options, method);
              })();
          }}
        >
          {options?.native_profile ? (c.zh ? "重新登录" : "Sign in again") : (c.zh ? "开始登录" : "Start sign-in")}
        </Button>
      )}
      {alreadySignedIn && renewing && <Button onClick={() => setRenewing(false)}>Back</Button>}
      {canReplaceLogin(view) && (
        <Button
          variant="contained"
          disabled={!loginAllowed || view.busy}
          onClick={() =>
            void (async () => {
              const previousMachine = owner.snapshot.pending?.machine;
              await owner.prepareNew();
              if (!owner.snapshot.pending) {
                setOptions(undefined);
                setMethod("");
                setMachine(previousMachine ?? "");
                setNewSignIn(true);
                setReadinessRevision((value) => value + 1);
                resetChecks();
              }
            })()
          }
        >
          {c.zh ? "重新开始" : "Start again"}
        </Button>
      )}
      {view.pending && !done && (
        <Button disabled={view.busy} onClick={checkStatus}>
          {c.zh ? "检查状态" : "Check status"}
        </Button>
      )}
      {view.pending &&
        !view.pending.request &&
        !view.pending.cancelling &&
        !codeState &&
        view.error && (
          <Button disabled={!loginAllowed || view.busy} onClick={() => void owner.retry()}>
            Retry same sign-in
          </Button>
        )}
      {reference && !view.pending && (
        <Button disabled={view.busy} onClick={() => void owner.resume(reference)}>
          {c.zh ? "检查状态" : "Check status"}
        </Button>
      )}
      {view.pending && !done && !cancellationAcknowledged && (
        <Button disabled={view.busy} onClick={() => void owner.cancel()}>
          {view.pending.cancelling ? (c.zh ? "重试取消" : "Retry cancellation") : (c.zh ? "取消登录" : "Cancel sign-in")}
        </Button>
      )}
      {done && (
        <Button
          variant="contained"
          disabled={view.busy}
          onClick={() => {
            owner.finish();
            if (!owner.snapshot.pending) onClose();
          }}
        >
          {c.zh ? "完成" : "Done"}
        </Button>
      )}
      {done && c.shared && c.confirmed && (
        <Button disabled={view.busy} onClick={checkStatus}>
          {c.zh ? "刷新确认状态" : "Refresh confirmations"}
        </Button>
      )}
      {done && !c.shared && (
        <Button
          disabled={!loginAllowed || view.busy}
          onClick={() => {
            owner.finish();
            if (!owner.snapshot.pending) {
              setOptions(undefined);
              setMethod("");
              setMachine("");
              setNewSignIn(true);
              resetChecks();
            }
          }}
        >
          Sign in on another Machine
        </Button>
      )}
    </Stack>
  );
}

function SubscriptionLoginSetupFields({
  c,
  label,
  loginAllowed,
  machineName,
  done,
  cancelling,
  failure,
  alreadySignedIn,
  renewalRequired,
  showLoginSetup,
}: {
  c: LoginController;
  label: string;
  loginAllowed: boolean;
  machineName: string | undefined;
  done: boolean;
  cancelling: boolean | undefined;
  failure: string | undefined;
  alreadySignedIn: boolean;
  renewalRequired: boolean;
  showLoginSetup: boolean;
}): React.JSX.Element {
  const {
    machines,
    view,
    machine,
    setMachine,
    options,
    method,
    setMethod,
    error,
    setReadinessRevision,
    reference,
  } = c;
  return (
    <>
      {!loginAllowed && (
        <Alert severity="info">
          Sign-in changes are unavailable for this account. You can still check or cancel the
          existing sign-in.
        </Alert>
      )}
      {c.shared && !done && (
        <Typography variant="body2">
          {c.zh ? "登录一次，所有 Machine 都会使用此次登录。" : "Sign in once. All your Machines use this sign-in."}
        </Typography>
      )}
      {view.pending ? (
        <Typography variant="body2" color="text.secondary" sx={{ overflowWrap: "anywhere" }}>
          {label} · {machineName}
        </Typography>
      ) : !reference && c.placesLoaded && (
        <>
          {c.shared && c.localOnly && (
            <Alert severity="info">
              {c.zh ? "此账号尚未共享登录，当前只有旧的本机登录。" : "Shared sign-in is still missing. The existing sign-in is local only."}
            </Alert>
          )}
          {c.shared && machines.length === 1 ? (
            <Typography variant="body2">
              {c.zh ? `在 ${machines[0]?.display_name} 上完成登录` : `Runs on ${machines[0]?.display_name}`}
            </Typography>
          ) : machines.length > 0 && (
            <TextField
              select size="small" fullWidth
              label={c.shared ? (c.zh ? "用哪台 Machine 完成登录" : "Run the sign-in on") : (c.zh ? "机器" : "Machine")}
              value={machine}
              disabled={view.busy}
              helperText={c.shared ? (c.zh ? "所选 Machine 只负责登录，所有 Machine 使用相同的登录结果。" :
                "This Machine only runs the sign-in. The result is the same for all.") : undefined}
              onChange={(event) => setMachine(event.target.value)}
            >
              <MenuItem value="" disabled>{c.zh ? "请选择机器" : "Select a Machine"}</MenuItem>
              {machines.map((entry) => (
                <MenuItem key={entry.id} value={entry.id} disabled={!c.ready(entry.id)}>
                  {entry.display_name || entry.id}
                  {!entry.connected ? (c.zh ? ` · ${machineAway(entry) === "Asleep" ? "休眠中" : "离线"}` : ` · ${machineAway(entry).toLowerCase()}`) :
                    !c.ready(entry.id) ? (c.zh ? " · 暂不可用" : " · unavailable") : ""}
                </MenuItem>
              ))}
            </TextField>
          )}
        </>
      )}
      {!reference && !view.pending && (c.noPlace || c.placeError) && (
        <Alert severity="info">
          {c.placeError ? (c.zh ? "无法检查登录位置。" : "Could not check sign-in availability.")
            : machines.length === 1 && !machines[0]?.connected
              ? (c.zh ? `${machines[0]?.display_name} 已离线。` : `${machines[0]?.display_name} is offline.`)
              : c.zh ? "当前没有可登录此账号的机器。" : "No connected Machine can sign in to this account right now."}
        </Alert>
      )}
      {(error || view.error) && <Alert severity="warning">{error || view.error}</Alert>}
      {(error || c.noPlace || c.placeError || (options && !options.available)) && !reference && !view.pending && (
        <Button disabled={view.busy} onClick={() => setReadinessRevision((value) => value + 1)}>
          {c.zh ? "重新检查" : "Check readiness again"}
        </Button>
      )}
      {view.submissionError && !done && !cancelling && !failure && (
        <Alert severity="warning">{view.submissionError}</Alert>
      )}
      {failure && <Alert severity="error">{failure}</Alert>}
      {alreadySignedIn && (
        <Alert severity="success" role="status">
          Signed in on this Machine. No further action is needed.
        </Alert>
      )}
      {renewalRequired && (
        <Alert severity="warning" role="status">
          This Machine’s sign-in expired or needs renewal. Sign in again with the same account.
        </Alert>
      )}
      {options && !options.available && !view.pending && (
        <Alert severity="info">
          {c.shared ? (c.zh ? "暂时无法登录，请重新检查。" : "Sign-in is unavailable. Check again.")
            : loginReasonText(options.reason ?? "native_identity_verification_unavailable")}
        </Alert>
      )}
      {!reference && !view.pending && showLoginSetup && options && options.methods.length > 1 && (
        <TextField
          select
          label="Sign-in method"
          size="small"
          value={method}
          onChange={(event) => setMethod(event.target.value)}
        >
          {options.methods.map((entry) => (
            <MenuItem
              key={entry.id}
              value={entry.id}
              disabled={!entry.available}
              sx={{ whiteSpace: "normal" }}
            >
              {entry.label ?? entry.id}
              {!entry.available ? ` · ${loginReasonText(entry.reason)}` : ""}
            </MenuItem>
          ))}
        </TextField>
      )}
      {!reference && !view.pending && showLoginSetup && !c.shared && options?.methods.length === 1 && (
        <Typography variant="body2">
          {options.methods[0]!.label ?? options.methods[0]!.id}
        </Typography>
      )}
    </>
  );
}
