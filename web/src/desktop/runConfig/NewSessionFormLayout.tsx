import { createPortal } from "react-dom";
import { Alert, Button, Stack, Typography } from "@mui/material";
import { Action, Notice, uiSize } from "../../ui";
import {
  ContextNotice,
  NewSessionFormFields,
  type NewSessionFormFieldsProps,
} from "./NewSessionFormFields";
export function NewSessionFormLayout({
  compact,
  changedElsewhere,
  onRestart,
  onTouched,
  fields,
  validPreset,
  full,
  forkOnly,
  submittedRunning,
  queued,
  forkMode,
  allowFork,
  samePlacement,
  selectedTurn,
  error,
  footerTarget,
  actions,
}: {
  compact: boolean;
  changedElsewhere: boolean;
  onRestart: () => void;
  onTouched: () => void;
  fields: NewSessionFormFieldsProps;
  validPreset: boolean;
  full: boolean;
  forkOnly: boolean;
  submittedRunning: boolean;
  queued: number;
  forkMode: "fork" | "linked";
  allowFork: boolean;
  samePlacement: boolean;
  selectedTurn: NewSessionFormFieldsProps["selectedTurn"];
  error: string;
  footerTarget?: HTMLElement | null | undefined;
  actions: React.ReactNode;
}) {
  return (
    <Stack
      spacing={compact ? uiSize(4) : 1.5}
      useFlexGap
      data-new-session-editor
      id={compact ? "run-config-replace-editor" : undefined}
      // React events bubble from the pickers' menu portals too.
      onClickCapture={() => onTouched()}
      onKeyDownCapture={(event) => {
        if (event.key === "Enter" || event.key === " ") onTouched();
      }}
    >
      {changedElsewhere &&
        (compact ? (
          <Notice
            tone="warning"
            compact
            action={
              <Action variant="ghost" onClick={onRestart}>
                Reload
              </Action>
            }
          >
            Context changed elsewhere. Reload to review it.
          </Notice>
        ) : (
          <Alert
            severity="warning"
            data-new-session-stale
            action={
              <Button color="inherit" size="small" onClick={onRestart}>
                Reload
              </Button>
            }
          >
            This session's context changed elsewhere. Reload to review it; your choices here have
            not been applied.
          </Alert>
        ))}
      <NewSessionFormFields {...fields} />
      {!validPreset && (
        <ContextNotice compact={compact} tone="warning">
          Choose an available preset for this Agent.
        </ContextNotice>
      )}
      {full && !forkOnly && (
        <ContextNotice compact={compact} tone="warning">
          Remove a linked session so this one can be linked.
        </ContextNotice>
      )}
      {!compact && submittedRunning && !forkOnly && (
        <Typography variant="caption" color="text.secondary" data-new-session-wait>
          Replace is available once the submitted message finishes.
        </Typography>
      )}
      {!compact && queued > 0 && allowFork && forkMode === "fork" && samePlacement && !selectedTurn && (
        <Typography variant="caption" color="text.secondary" data-new-session-wait>
          Fork is available once{" "}
          {queued === 1 ? "the queued message is" : `the ${queued} queued messages are`} sent or
          removed.
        </Typography>
      )}
      {error && (
        <ContextNotice compact={compact} tone="error">
          {error}
        </ContextNotice>
      )}
      {compact && footerTarget ? createPortal(actions, footerTarget) : actions}
    </Stack>
  );
}
