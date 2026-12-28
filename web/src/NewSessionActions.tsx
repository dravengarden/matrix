import { Action, ActionTooltipWidget, Text, uiSize } from "./ui";
import { Box, Tooltip } from "@mui/material";
import { tokenVar } from "./ui/themes/variables";
import { useEffect, useRef } from "react";
import { Button, Stack } from "@mui/material";
import { Kbd } from "./Kbd";
import { ServiceGate } from "./service/ServiceGate";
import { ENTER_LABEL, MOD_LABEL } from "./platform";

/** Replace or fork's two actions. Keyboard first on Desktop: from anywhere
 *  in the enclosing form, Mod+Enter replaces (or forks when Replace is not
 *  offered) and Mod+Shift+Enter forks. */
export function NewSessionActions({
  desktop,
  compact = false,
  replaceDetail,
  forkDetail,
  replaceReason,
  forkReason,
  forkOnly,
  allowFork,
  canReplace,
  canFork,
  emphasizeFork = false,
  busy,
  replaceSession,
  onReplace,
  onFork,
}: NewSessionActionsProps): React.JSX.Element {
  const own = useRef<HTMLDivElement>(null);
  const latest = useRef({ canReplace, canFork, onReplace, onFork, forkOnly, emphasizeFork });
  latest.current = { canReplace, canFork, onReplace, onFork, forkOnly, emphasizeFork };
  useEffect(() => {
    if (!desktop) return undefined;
    const onKey = (event: KeyboardEvent): void => {
      if (event.key !== "Enter" || event.isComposing || event.repeat || event.altKey) return;
      if (!(event.metaKey || event.ctrlKey)) return;
      const form =
        own.current?.closest("[data-new-session-editor]") ??
        own.current?.closest("[data-config-pane]")?.querySelector("[data-new-session-editor]");
      if (
        !form ||
        !(event.target instanceof Node) ||
        (!form.contains(event.target) && !own.current?.contains(event.target))
      )
        return;
      const current = latest.current;
      const fork = event.shiftKey || current.forkOnly || current.emphasizeFork;
      event.preventDefault();
      event.stopPropagation();
      if (fork && current.canFork) void current.onFork();
      else if (!fork && current.canReplace) void current.onReplace();
    };
    globalThis.addEventListener("keydown", onKey, true);
    return () => globalThis.removeEventListener("keydown", onKey, true);
  }, [desktop]);
  if (compact)
    return (
      <CompactSessionActions
        {...{
          own,
          forkOnly,
          emphasizeFork,
          canFork,
          canReplace,
          forkDetail,
          replaceDetail,
          forkReason,
          replaceReason,
          allowFork,
          busy,
          replaceSession,
          onReplace,
          onFork,
        }}
      />
    );
  return (
    <Stack ref={own} direction="row" spacing={1} useFlexGap flexWrap="wrap" alignItems="center">
      {!forkOnly && (
        <ServiceGate fn={replaceSession ? "session.replace" : undefined} session={replaceSession}><Button
          variant="contained"
          data-new-session-continue-run
          disabled={!canReplace}
          onClick={() => void onReplace()}
          sx={{ gap: 0.75, ...(desktop && { textTransform: "none" }) }}
        >
          {busy ? "Saving…" : "Replace this session"}
          <Kbd
            keys={`${MOD_LABEL}${ENTER_LABEL}`}
            availability={canReplace ? "available" : "inactive"}
          />
        </Button></ServiceGate>
      )}
      {allowFork && (
        <Button
          variant={forkOnly || emphasizeFork ? "contained" : "outlined"}
          data-new-session-fork-run
          disabled={!canFork}
          onClick={() => void onFork()}
          sx={{ gap: 0.75, ...(desktop && { textTransform: "none" }) }}
        >
          Fork to new session
          <Kbd
            keys={
              forkOnly || emphasizeFork
                ? `${MOD_LABEL}${ENTER_LABEL}`
                : `${MOD_LABEL}⇧${ENTER_LABEL}`
            }
            availability={canFork ? "available" : "inactive"}
          />
        </Button>
      )}
    </Stack>
  );
}

type NewSessionActionsProps = {
  desktop: boolean;
  compact?: boolean;
  replaceDetail?: string | undefined;
  forkDetail?: string | undefined;
  replaceReason?: string | undefined;
  forkReason?: string | undefined;
  forkOnly: boolean;
  allowFork: boolean;
  canReplace: boolean;
  canFork: boolean;
  emphasizeFork?: boolean;
  busy: boolean;
  /** The session Replace would end, held where that is not possible yet. */
  replaceSession?: string | undefined;
  onReplace: () => Promise<void>;
  onFork: () => Promise<void>;
};
function CompactSessionActions({
  own,
  forkOnly,
  emphasizeFork = false,
  canFork,
  canReplace,
  forkDetail,
  replaceDetail,
  forkReason,
  replaceReason,
  allowFork,
  busy,
  replaceSession,
  onReplace,
  onFork,
}: Omit<NewSessionActionsProps, "desktop"> & { own: React.RefObject<HTMLDivElement | null> }) {
  const forkPrimary = forkOnly || emphasizeFork;
  const replaceKeys = `${MOD_LABEL}${ENTER_LABEL}`;
  const forkKeys = forkPrimary ? replaceKeys : `${MOD_LABEL}⇧${ENTER_LABEL}`;
  const action = (fork: boolean) => {
    const enabled = fork ? canFork : canReplace;
    const detail = fork ? forkDetail : replaceDetail;
    const reason = (fork ? forkReason : replaceReason) ?? "Check the target settings";
    const keys = fork ? forkKeys : forkPrimary ? undefined : replaceKeys;
    return (
      <Tooltip
        title={
          <ActionTooltipWidget
            title={fork ? "Fork" : "Replace"}
            detail={detail}
            shortcut={keys}
            status={!enabled ? { label: reason, tone: "warning" } : undefined}
          />
        }
      >
        <Box
          component="span"
          data-new-session-fork-run={fork || undefined}
          data-new-session-continue-run={!fork || undefined}
          sx={{ display: "inline-flex" }}
        >
          <Action
            variant={fork === forkPrimary ? "primary" : "secondary"}
            disabled={!enabled}
            shortcut={keys}
            onClick={() => void (fork ? onFork() : onReplace())}
          >
            {fork ? "Fork" : busy ? "Saving…" : "Replace"}
          </Action>
        </Box>
      </Tooltip>
    );
  };
  const details = [!forkOnly && replaceDetail, allowFork && forkDetail].filter(
    (item): item is string => Boolean(item),
  );
  const blockers = Array.from(
    new Set(
      [!forkOnly && !canReplace && replaceReason, allowFork && !canFork && forkReason].filter(
        (item): item is string => Boolean(item),
      ),
    ),
  );
  return (
    <Stack
      ref={own}
      data-new-session-footer
      direction="column"
      alignItems="stretch"
      gap={uiSize(4)}
      sx={{
        px: uiSize(12),
        py: uiSize(6),
        borderTop: `1px solid ${tokenVar("border.subtle")}`,
        bgcolor: tokenVar("surface.panel"),
      }}
    >
      {details.length > 0 && (
        <Box sx={{ minWidth: 0 }} title={details.join(" · ")}>
          <Text role="caption" tone="muted" truncate as="div">
            {details.join(" · ")}
          </Text>
        </Box>
      )}
      {blockers.length > 0 && (
        <Box data-new-session-blocker sx={{ minWidth: 0 }} title={blockers.join(" · ")}>
          <Text role="caption" tone="warning" as="div">
            {blockers.join(" · ")}
          </Text>
        </Box>
      )}
      <Stack direction="row" justifyContent="flex-end" alignItems="center" gap={uiSize(8)}>
        {!forkOnly && (
          <ServiceGate fn={replaceSession ? "session.replace" : undefined} session={replaceSession}>
            {action(false)}
          </ServiceGate>
        )}
        {allowFork && action(true)}
      </Stack>
    </Stack>
  );
}
