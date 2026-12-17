import { Alert, Stack, Typography } from "@mui/material";
import { useCallback, useEffect, useState } from "react";
import { type EnvironmentDocument, projectEnvironmentsApi } from "../api/projectEnvironments";
import { ConfirmSheet } from "../Sheet";
import { EnvironmentRows } from "./EnvironmentRows";
import {
  clearEnvironmentRequest,
  type EnvironmentRequest,
  environmentRows,
  hasEnvironmentRequest,
  parseEnvironmentRequest,
} from "./model";

const message = (cause: unknown, fallback: string): string =>
  cause instanceof Error && cause.message ? cause.message : fallback;

/** Opens when an agent's approval link is followed. */
export function EnvironmentRequestDialog(): React.JSX.Element | null {
  const [hash, setHash] = useState(() => globalThis.location?.hash ?? "");
  useEffect(() => {
    const read = (): void => setHash(globalThis.location.hash);
    globalThis.addEventListener("hashchange", read);
    return () => globalThis.removeEventListener("hashchange", read);
  }, []);
  const close = useCallback((): void => {
    const { pathname, search } = globalThis.location;
    globalThis.history.replaceState(
      null,
      "",
      `${pathname}${search}${clearEnvironmentRequest(globalThis.location.hash)}`,
    );
    setHash(globalThis.location.hash);
  }, []);
  if (!hasEnvironmentRequest(hash)) return null;
  return <OpenRequest key={hash} request={parseEnvironmentRequest(hash)} onClose={close} />;
}

function OpenRequest({
  request,
  onClose,
}: {
  request: EnvironmentRequest | null;
  onClose: () => void;
}): React.JSX.Element {
  const [operation] = useState(() => crypto.randomUUID());
  const [current, setCurrent] = useState<EnvironmentDocument | null>();
  const [error, setError] = useState("");
  const [busy, setBusy] = useState(false);
  const [done, setDone] = useState(false);
  useEffect(() => {
    if (!request) return;
    let live = true;
    projectEnvironmentsApi.get(request.slug).then(
      (document) => live && setCurrent(document),
      (cause: unknown) => live && setError(message(cause, "Could not load the current settings")),
    );
    return () => {
      live = false;
    };
  }, [request]);
  const approve = async (): Promise<void> => {
    if (!request) return;
    setBusy(true);
    setError("");
    try {
      await projectEnvironmentsApi.save(request.slug, request.revision, request.fields, operation);
      setDone(true);
    } catch (cause) {
      setError(message(cause, "Could not save the change"));
    } finally {
      setBusy(false);
    }
  };
  return (
    <EnvironmentRequestView
      request={request}
      current={current}
      error={error}
      busy={busy}
      done={done}
      onApprove={() => void approve()}
      onClose={onClose}
    />
  );
}

export function EnvironmentRequestView({
  request,
  current,
  error,
  busy,
  done,
  onApprove,
  onClose,
}: {
  request: EnvironmentRequest | null;
  /** `undefined` while loading. */
  current: EnvironmentDocument | null | undefined;
  error: string;
  busy: boolean;
  done: boolean;
  onApprove: () => void;
  onClose: () => void;
}): React.JSX.Element {
  const stale =
    request !== null && current !== undefined && (current?.revision ?? 0) !== request.revision;
  const before = current && !current.archived ? current.payload : null;
  const ready = request !== null && current !== undefined && !stale && !done;
  return (
    <ConfirmSheet
      open
      onClose={() => !busy && onClose()}
      title={done ? "Environment changed" : "Change project environment?"}
      confirm={
        done
          ? { label: "Done", onConfirm: onClose }
          : {
              label: busy ? "Confirming" : "Approve",
              busy,
              disabled: !ready,
              onConfirm: onApprove,
            }
      }
    >
      <Stack spacing={2} sx={{ pt: 0.5 }}>
        {request === null && (
          <Alert severity="error">This link is damaged. Ask the agent for a new one.</Alert>
        )}
        {stale && !done && (
          <Alert severity="warning">
            These settings changed after the agent made this request. Ask it for a new link.
          </Alert>
        )}
        {error && <Alert severity="error">{error}</Alert>}
        {request && current === undefined && !error && (
          <Typography variant="body2">Loading the current settings…</Typography>
        )}
        {request && current !== undefined && !stale && (
          <EnvironmentRows rows={environmentRows(before, request.fields)} />
        )}
        {request && !stale && (
          <Typography variant="caption" color="text.secondary">
            {done
              ? `New sessions in ${request.fields.project} use these settings. Running sessions keep theirs.`
              : "An agent asked for this. Approving needs your passkey and applies to new sessions in this project on every Machine. A Machine may allow less memory."}
          </Typography>
        )}
      </Stack>
    </ConfirmSheet>
  );
}
