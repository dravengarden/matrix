import { Alert, Stack, Typography } from "@mui/material";
import { useCallback, useEffect, useState } from "react";
import type { EnvironmentDocument } from "../api/projectEnvironments";
import { ConfirmSheet } from "../Sheet";
import { EnvironmentRows } from "./EnvironmentRows";
import {
  clearEnvironmentRequest,
  type EnvironmentRequest,
  environmentRows,
  hasEnvironmentRequest,
  parseEnvironmentRequest,
  readFields,
} from "./model";
import { useEnvironmentRequest } from "./useProjectEnvironments";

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
  const { current, error, busy, done, inBrowser, approve } = useEnvironmentRequest(request);
  return (
    <EnvironmentRequestView
      request={request}
      current={current}
      error={error}
      busy={busy}
      done={done}
      inBrowser={inBrowser}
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
  inBrowser = false,
  onApprove,
  onClose,
}: {
  request: EnvironmentRequest | null;
  /** `undefined` while loading. */
  current: EnvironmentDocument | null | undefined;
  error: string;
  busy: boolean;
  done: boolean;
  /** This app cannot ask for the passkey, so a browser does the last step. */
  inBrowser?: boolean;
  onApprove: () => void;
  onClose: () => void;
}): React.JSX.Element {
  const stale =
    !done && request !== null && current !== undefined && (current?.revision ?? 0) !== request.revision;
  const before = current && !current.archived ? current.payload : null;
  // A stored field that this client does not know would disappear unseen.
  const unreadable = before !== null && readFields(before) === null;
  const ready = request !== null && current !== undefined && !stale && !unreadable && !done;
  return (
    <ConfirmSheet
      open
      onClose={() => !busy && onClose()}
      title={done ? "Environment changed" : "Change project environment?"}
      confirm={
        done
          ? { label: "Done", onConfirm: onClose }
          : {
              label: busy ? "Confirming" : inBrowser ? "Approve in browser" : "Approve",
              busy,
              disabled: !ready,
              onConfirm: onApprove,
            }
      }
    >
      <Stack spacing={2} sx={{ pt: 0.5 }}>
        {request === null && (
          <Alert severity="error">Matrix cannot read this link. Reload, then ask the agent for a new one.</Alert>
        )}
        {stale && !done && (
          <Alert severity="warning">
            These settings changed after the agent made this request. Ask it for a new link.
          </Alert>
        )}
        {unreadable && !stale && !done && (
          <Alert severity="warning">
            The stored settings need a newer version of this page. Reload it first.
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
