import { Alert, Box, Paper, Stack, Typography } from "@mui/material";
import { useCallback, useEffect, useState } from "react";
import { type EnvironmentDocument, projectEnvironmentsApi } from "../api/projectEnvironments";
import { ConfirmSheet } from "../Sheet";
import { Action } from "../ui/primitives";
import { EnvironmentRows } from "./EnvironmentRows";
import { environmentRows } from "./model";

const message = (cause: unknown, fallback: string): string =>
  cause instanceof Error && cause.message ? cause.message : fallback;

/** Projects whose environment differs from the default. */
export function ProjectEnvironmentsSection(): React.JSX.Element {
  const [documents, setDocuments] = useState<EnvironmentDocument[]>();
  const [loadError, setLoadError] = useState("");
  const [target, setTarget] = useState<{ document: EnvironmentDocument; operation: string }>();
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const load = useCallback(async (): Promise<void> => {
    try {
      setDocuments(await projectEnvironmentsApi.list());
      setLoadError("");
    } catch (cause) {
      setLoadError(message(cause, "Could not load project environments"));
    }
  }, []);
  useEffect(() => {
    void load();
  }, [load]);
  const remove = async (): Promise<void> => {
    if (!target) return;
    setBusy(true);
    setError("");
    try {
      await projectEnvironmentsApi.remove(target.document, target.operation);
      setTarget(undefined);
      await load();
    } catch (cause) {
      setError(message(cause, "Could not remove the settings"));
    } finally {
      setBusy(false);
    }
  };
  return (
    <ProjectEnvironmentsView
      documents={documents}
      loadError={loadError}
      target={target?.document}
      busy={busy}
      error={error}
      onSelect={(document) => {
        setError("");
        setTarget(document && { document, operation: crypto.randomUUID() });
      }}
      onRemove={() => void remove()}
    />
  );
}

export function ProjectEnvironmentsView({
  documents,
  loadError,
  target,
  busy,
  error,
  onSelect,
  onRemove,
}: {
  documents: EnvironmentDocument[] | undefined;
  loadError: string;
  target: EnvironmentDocument | undefined;
  busy: boolean;
  error: string;
  onSelect: (document: EnvironmentDocument | undefined) => void;
  onRemove: () => void;
}): React.JSX.Element {
  return (
    <Stack spacing={1.25}>
      <Box>
        <Typography fontWeight={760}>Project environments</Typography>
        <Typography variant="caption" color="text.secondary">
          Projects with their own tools, limits or variables. Ask an agent to change one; raising a
          limit needs your passkey.
        </Typography>
      </Box>
      {loadError && <Alert severity="error">{loadError}</Alert>}
      {documents?.length === 0 && (
        <Typography variant="body2" color="text.secondary">
          Every project uses the defaults.
        </Typography>
      )}
      {documents?.map((document) => (
        <Paper key={document.slug} variant="outlined" sx={{ borderRadius: 1.5, p: 1.5 }}>
          <Stack spacing={1.25} alignItems="flex-start">
            <Box sx={{ width: "100%" }}>
              <EnvironmentRows rows={environmentRows(document.payload, document.payload)} />
            </Box>
            <Action
              variant="danger"
              ariaLabel={`Remove settings of ${document.payload.project}`}
              onClick={() => onSelect(document)}
            >
              Remove
            </Action>
          </Stack>
        </Paper>
      ))}
      <ConfirmSheet
        open={target !== undefined}
        onClose={() => !busy && onSelect(undefined)}
        title="Return to the defaults?"
        confirm={{
          label: busy ? "Confirming" : "Remove",
          color: "error",
          busy,
          onConfirm: onRemove,
        }}
      >
        <Stack spacing={1.5} sx={{ pt: 0.5 }}>
          <Typography variant="body2">
            New sessions in {target?.payload.project} will use the standard profile and the
            project&apos;s own tools. Running sessions keep their settings. Removing needs your passkey.
          </Typography>
          {error && <Alert severity="error">{error}</Alert>}
        </Stack>
      </ConfirmSheet>
    </Stack>
  );
}
