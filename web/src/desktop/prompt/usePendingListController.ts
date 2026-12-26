import { editablePendingRow, useQueueDrainControls } from "./useQueueDrainControls";
export {
  editablePendingRow,
  queueDrainState,
  stepPausedQueueHead,
  toggleQueueDrain,
} from "./useQueueDrainControls";
import { deliveryCaption, requestPromptDelivery, usePromptDestination } from "./nonMainSend";
import { loadRecoveredDraft } from "../../documents/loadRecoveredDraft";
import { useEffect, useRef, useState } from "react";
import { isRecoveryDraftId, recoveryDraftLabel } from "../../wrapUpDelivery";
import type { DeliveryTarget } from "../../currentTurnDelivery";
import { canCheckDelivery } from "../../nativeDeliveryState";
import { rt } from "../../store/state";
import { sameQueuedContent } from "../../store/types";

import { desktopCompositionActive } from "../commands/keyIntent";
import { desktopOverlayLayerActive } from "../desktopLayerFocusStore";
import {
  deliverDraftRow,
  notifyDeliveryFailure,
  type StagedDeliveryChoice,
  validateListedStagedTurn,
} from "../../pending/stagedRowDelivery";
import { retargetStagedPrompt } from "./usePromptBufferActions";
import { trashAllSessionDrafts, trashSessionDraft } from "../../documents/sessionDraftTrash";
import {
  currentTurnPrompt,
  discardQueued,
  notify,
  heldDeliveryDetails,
  saveHeldDeliveryAsDraft,
  queuedToDraft,
  removeQueued,
  reorderDrafts,
  reorderQueue,
  retryQueued,
  returnFailedQueued,
  setQueueEditing,
  wrapUpQueued,
  type QueuedMessage,
} from "../../store";
import { queueOrderFromPanel } from "../../outgoingDelivery";
import { clearPanelQueue, usePendingPanelSortable } from "../../useDeliveryAndQueueStore";
import {
  getConfirmedQueueEditHold,
  getQueueEditHoldId,
  getRemoteQueueEditing,
  useQueueEditHoldStatus,
  useRemoteQueueEditing,
} from "../../queueEditingHold";
import type { Status } from "../../protocol";
import type { SessionContext } from "../../sessionContext";
import { isConfirmedQueuedMessage, sendStagedQueuePrompt } from "../../stagedQueuePrompt";
import { DESKTOP_PENDING_ROW_EDIT_EVENT } from "../promptBuffer";
import { useDesktopCommandActions, type DesktopCommand } from "../commands/DesktopCommandProvider";
import { desktopLeaderSequence } from "../commands/workspaceShortcuts";
import { resolveShellAction } from "../shell/shellActionBindings";
import { requestPromptStop } from "./usePromptSessionActions";
import {
  cachedDeliveryOptions,
  useDeliveryOptions,
  releaseDeliveryHold,
} from "../../deliveryPolicy";
import { useConnected } from "../../store";

type Kind = "queued" | "draft";
export interface PendingListProps {
  kind: Kind;
  sessionId: string;
  status: Status;
  paused: boolean;
  items: readonly QueuedMessage[];
  open: boolean;
  activeEditId: string | null;
  preferredId?: string | null | undefined;
  /** Number of waiting queue rows when this is the Draft companion. */
  queueCount?: number | undefined;
  /** An outgoing head is absent from the list but still precedes its rows. */
  queueHeadOffset?: number;
  nextAgentContext?: SessionContext | undefined;
  canSteer: boolean;
  wrapUpAvailable: boolean;
  contextReady: boolean;
  onEdit: (row: QueuedMessage, mode: "normal" | "insert") => void;
  onFocusPrompt: () => void;
}

export function reorderedPending(
  items: readonly QueuedMessage[],
  id: string,
  delta: -1 | 1,
): string[] | null {
  const order = items.filter((row) => !row.currentTurn).map((row) => row.id);
  const from = order.indexOf(id);
  const next = from + delta;
  if (from < 0 || next < 0 || next >= order.length) return null;
  const row = items.find((item) => item.id === id);
  const neighbor = items.find((item) => item.id === order[next]);
  if (!row || !neighbor || !editablePendingRow(row) || !editablePendingRow(neighbor)) return null;
  [order[from], order[next]] = [order[next]!, order[from]!];
  return order;
}

export interface QueueRowBadge {
  label: string;
  tone: "neutral" | "accent" | "warning";
}

export function queueRowBadges(
  row: QueuedMessage,
  index: number | undefined,
  paused: boolean,
  held: boolean,
): QueueRowBadge[] {
  const badges: QueueRowBadge[] = [];
  if (row.currentTurn) badges.push({ label: "Steer", tone: "accent" });
  else {
    if (row.wrapUp) badges.push({ label: "Wrap up", tone: "accent" });
    if (index !== undefined)
      badges.push({
        label: index === 0 ? "Next #1" : `Queued #${index + 1}`,
        tone: index === 0 ? "accent" : "neutral",
      });
  }
  if (index === undefined && isRecoveryDraftId(row.id))
    badges.push({ label: recoveryDraftLabel(row), tone: "warning" });
  if (held) badges.push({ label: "Held (editing)", tone: "warning" });
  if (paused && !row.currentTurn && row.status !== "failed")
    badges.push({ label: "Paused", tone: "neutral" });
  return badges;
}

export function demotePendingRow(
  sessionId: string,
  row: QueuedMessage,
  move: typeof queuedToDraft = queuedToDraft,
  recover: typeof returnFailedQueued = returnFailedQueued,
): Promise<void> | undefined {
  if (row.currentTurn || row.schedule) return undefined;
  if (row.status === "failed" && row.cmid) return recover(sessionId, row.cmid);
  return editablePendingRow(row) ? move(sessionId, row.id) : undefined;
}

function run(action: () => Promise<unknown>): void {
  void action().catch((error: unknown) =>
    notifyDeliveryFailure(error, "Message action failed."),
  );
}

function useManualQueueHold(props: PendingListProps) {
  const held = useRemoteQueueEditing(props.sessionId);
  const holdStatus = useQueueEditHoldStatus(props.sessionId);
  const manual = useRef<string | null>(null);
  const release = (): void => {
    if (manual.current && getQueueEditHoldId(props.sessionId) === manual.current)
      setQueueEditing(props.sessionId, null);
    manual.current = null;
  };
  useEffect(() => release, [props.sessionId]);
  useEffect(() => {
    if (manual.current && !props.items.some((row) => row.id === manual.current)) release();
  }, [props.items]);
  const toggle = (row: QueuedMessage): void => {
    if (props.activeEditId !== null || !editablePendingRow(row)) return;
    if (manual.current === row.id) release();
    else if (!getQueueEditHoldId(props.sessionId) && !held) {
      manual.current = row.id;
      setQueueEditing(props.sessionId, row.id);
    }
  };
  return { held, holdStatus, toggle, release, manual };
}

function useListEvents(
  props: PendingListProps,
  listRef: React.RefObject<HTMLDivElement | null>,
  move: (row: QueuedMessage, delta: -1 | 1) => void,
  edit: (row: QueuedMessage, mode: "normal" | "insert") => void,
) {
  const [reordering, setReordering] = useState(false);
  const latest = useRef({ props, move, edit });
  latest.current = { props, move, edit };
  useEffect(() => {
    if (!props.open) setReordering(false);
  }, [props.open]);
  useEffect(() => {
    const el = listRef.current;
    if (!el) return;
    const rowFor = (event: Event) =>
      latest.current.props.items.find(
        (row) =>
          row.id ===
          (event.target as Element | null)?.closest<HTMLElement>("[data-desktop-item]")?.dataset
            .desktopItem,
      );
    const onEdit = (event: Event): void => {
      const row = rowFor(event);
      if (!row || !editablePendingRow(row) || desktopCompositionActive()) return;
      event.preventDefault();
      setReordering(false);
      latest.current.edit(
        row,
        (event as CustomEvent<{ entryMode: "normal" | "insert" }>).detail?.entryMode ?? "normal",
      );
    };
    const onReorder = (event: Event): void => {
      const row = rowFor(event);
      const delta = (event as CustomEvent<{ delta: number }>).detail?.delta;
      if (!row || desktopCompositionActive() || (delta !== 1 && delta !== -1)) return;
      latest.current.move(row, delta);
    };
    const toggle = () => setReordering((value) => !value);
    const release = () => setReordering(false);
    el.addEventListener(DESKTOP_PENDING_ROW_EDIT_EVENT, onEdit);
    el.addEventListener("cowboy:desktop-reorder", onReorder);
    el.addEventListener("cowboy:desktop-toggle-reorder", toggle);
    el.addEventListener("cowboy:desktop-release-reorder", release);
    return () => {
      el.removeEventListener(DESKTOP_PENDING_ROW_EDIT_EVENT, onEdit);
      el.removeEventListener("cowboy:desktop-reorder", onReorder);
      el.removeEventListener("cowboy:desktop-toggle-reorder", toggle);
      el.removeEventListener("cowboy:desktop-release-reorder", release);
    };
  }, [listRef]);
  return reordering;
}

function focusedRowAction(action: string): HTMLElement | null {
  return (
    document.activeElement
      ?.closest("[data-desktop-item]")
      ?.querySelector<HTMLElement>(`[data-desktop-item-action="${action}"]:not(:disabled)`) ?? null
  );
}

export function pendingRowCommands(
  kind: Kind,
  actionFor: (id: string) => Pick<HTMLElement, "click"> | null = focusedRowAction,
): DesktopCommand[] {
  const region = `prompt.${kind}`;
  const rowCommand = (
    id: string,
    title: string,
    shortcut: string,
    action: string,
  ): DesktopCommand => ({
    id: `pending.${kind}.${id}`,
    title,
    group: "Pending messages",
    contexts: ["prompt"],
    regions: [region],
    shortcut,
    run: () => {
      if (!desktopCompositionActive()) actionFor(action)?.click();
    },
    when: () => !desktopCompositionActive() && !!actionFor(action),
  });
  return [
    rowCommand("edit", "Edit message", "E", "edit"),
    rowCommand("primary", "Choose delivery mode", "S", "default"),
    rowCommand("deliverChord", "Choose delivery mode", "Mod+Shift+Enter", "default"),
    rowCommand("moveUp", "Move message up", "Shift+K", "up"),
    rowCommand("moveDown", "Move message down", "Shift+J", "down"),
    rowCommand("retry", "Retry delivery", "Y", "retry"),
    ...(kind === "queued" ? [rowCommand("hold", "Hold or release drain", "B", "hold")] : []),
    ...(kind === "queued" ? [rowCommand("demote", "Back to Draft", "D", "return")] : []),
    ...(kind === "draft" ? [rowCommand("copy", "Load copy in Composer", "C", "copy")] : []),
  ];
}

export function pendingPauseCommand(enabled: () => boolean, toggle: () => void): DesktopCommand {
  return {
    id: "pending.queued.pauseDrain",
    title: "Pause or resume drain",
    group: "Pending messages",
    contexts: ["prompt"],
    regions: ["prompt.queued"],
    shortcut: "P",
    when: () => !desktopCompositionActive() && enabled(),
    run: () => {
      if (!desktopCompositionActive() && enabled()) toggle();
    },
  };
}

function useListCommands(
  props: PendingListProps,
  togglePause: () => void,
  retryHeld: () => void,
  canRetry: () => boolean,
  canPause: boolean,
) {
  const { register } = useDesktopCommandActions();
  const latest = useRef({ props, togglePause, retryHeld, canRetry, canPause });
  latest.current = { props, togglePause, retryHeld, canRetry, canPause };
  const { kind } = props;
  useEffect(() => {
    const region = `prompt.${kind}`;
    const headerCommand = (id: string, title: string, path: string): DesktopCommand => {
      const button = () =>
        document.querySelector<HTMLButtonElement>(
          `[data-desktop-region="${region}"] [data-composer-action="${id}"]:not(:disabled)`,
        );
      return {
        id: `pending.${kind}.${id}`,
        title,
        group: "Pending messages",
        contexts: ["prompt"],
        regions: [region],
        sequence: desktopLeaderSequence(path),
        when: () => latest.current.props.open && !!button(),
        run: () => button()?.click(),
      };
    };
    const commands: DesktopCommand[] = [
      headerCommand("clear-all", kind === "queued" ? "Clear queue" : "Trash all", "TC"),
      ...(kind === "queued"
        ? [
            headerCommand("queue-settings", "Queue delivery", "TD"),
            headerCommand("release-hold", "Release delivery hold", "TH"),
            headerCommand("queue-step", "Send #1 now (keep drain paused)", "TS"),
            pendingPauseCommand(
              () => latest.current.props.open && latest.current.canPause,
              () => latest.current.togglePause(),
            ),
          ]
        : []),
      ...pendingRowCommands(kind),
      {
        id: `pending.${kind}.retryHeld`,
        title: "Retry or check held message",
        group: "Pending messages",
        contexts: ["prompt"],
        regions: [region],
        sequence: desktopLeaderSequence("."),
        fallback: true,
        when: () => latest.current.canRetry(),
        run: () => latest.current.retryHeld(),
      },
      ...(kind === "queued"
        ? [
            {
              id: "prompt.pauseQueue",
              title: "Pause or resume drain",
              group: "Prompt",
              sequence: desktopLeaderSequence("TP"),
              leaderAnywhere: true,
              run: () => latest.current.togglePause(),
            } satisfies DesktopCommand,
          ]
        : []),
    ];
    const cleanup = commands.map(register);
    return () => cleanup.forEach((remove) => remove());
  }, [kind, register]);
}

function confirmPendingAction(
  props: PendingListProps,
  captured: { row: QueuedMessage | null; action: "remove" | "clear" } | null,
): void {
  const { sessionId, items, kind } = props;
  const queued = kind === "queued";
  if (!captured) return;
  if (captured.action === "clear") {
    if (props.activeEditId || (queued && items.some((item) => item.currentTurn))) return;
    run(() =>
      queued ? clearPanelQueue(sessionId, items) : trashAllSessionDrafts(sessionId, items),
    );
  } else if (captured.row) {
    const row = captured.row;
    const live = items.find((item) => item.id === row.id && item.cmid === row.cmid);
    if (!live || props.activeEditId === row.id) return;
    if (
      live.text !== row.text ||
      JSON.stringify(live.schedule) !== JSON.stringify(row.schedule) ||
      JSON.stringify(live.attachments) !== JSON.stringify(row.attachments)
    ) {
      notify("This message changed. Review it before removing it.", "info");
      return;
    }
    run(() =>
      row.currentTurn || (queued && row.status !== undefined)
        ? row.cmid
          ? discardQueued(sessionId, row.cmid)
          : Promise.resolve()
        : queued
          ? removeQueued(sessionId, row.id)
          : trashSessionDraft(sessionId, row),
    );
  }
}

type DeliverySource = { anchor: HTMLElement; row: QueuedMessage; index: number };

function sourceStillAvailable(props: PendingListProps, row: QueuedMessage): boolean {
  const { sessionId, kind } = props;
  const live =
    (kind === "queued" ? rt.state.queues : rt.state.drafts).get(sessionId) ?? props.items;
  return live.some(
    (item) =>
      item.id === row.id &&
      item.cmid === row.cmid &&
      editablePendingRow(item) &&
      item.status === row.status &&
      (item === row || sameQueuedContent(item, row)),
  );
}

async function deliverListRow(
  sessionId: string,
  kind: Kind,
  row: QueuedMessage,
  mode: StagedDeliveryChoice,
  target: DeliveryTarget | undefined,
  checkpoint: boolean,
  ownsSource: () => boolean,
) {
  const queued = kind === "queued";
  if (mode === "steer" || mode === "wrap_up") {
    target = await validateListedStagedTurn(sessionId, kind, mode, target, checkpoint);
    if (!ownsSource()) return;
  }
  if (!queued)
    await deliverDraftRow(sessionId, () => (ownsSource() ? row : null), mode, target, checkpoint);
  else if (mode === "wrap_up") {
    const hold = getConfirmedQueueEditHold(sessionId);
    await wrapUpQueued(sessionId, row.id, target, hold?.id === row.id ? hold.token : undefined);
  } else if (mode === "steer") {
    await currentTurnPrompt(
      sessionId,
      row.text,
      structuredClone(row.attachments),
      target,
      checkpoint,
      { kind: "queued", id: row.id },
    );
  }
}

function useListDelivery(
  props: PendingListProps,
  listRef: React.RefObject<HTMLDivElement | null>,
  manual: ReturnType<typeof useManualQueueHold>,
) {
  const destination = usePromptDestination();
  const [delivery, setDelivery] = useState<DeliverySource | null>(null);
  const latest = useRef(props);
  latest.current = props;
  const inFlight = useRef(false);
  const { kind, sessionId } = props;
  const queued = kind === "queued";
  const heldByOther = (row: QueuedMessage) => {
    const held = getRemoteQueueEditing(sessionId) ?? getQueueEditHoldId(sessionId);
    return held === row.id && manual.manual.current !== row.id;
  };
  const available = (row: QueuedMessage) =>
    !desktopCompositionActive() &&
    latest.current.activeEditId !== row.id &&
    !heldByOther(row) &&
    editablePendingRow(row) &&
    sourceStillAvailable(latest.current, row);
  const restore = (source: Pick<DeliverySource, "row" | "index">) =>
    requestAnimationFrame(() => {
      const list = listRef.current;
      if (!latest.current.open || !list?.isConnected || desktopOverlayLayerActive()) return;
      const active = document.activeElement;
      if (active && active !== document.body && !list.contains(active)) return;
      // If the user already moved to a different row, leave their cursor alone.
      const focusedId = active?.closest<HTMLElement>("[data-desktop-item]")?.dataset.desktopItem;
      if (focusedId && focusedId !== source.row.id) return;
      const rows = Array.from(list.querySelectorAll<HTMLElement>("[data-desktop-item]"));
      const row =
        rows.find((item) => item.dataset.desktopItem === source.row.id) ??
        rows[Math.max(0, Math.min(source.index, rows.length - 1))];
      if (row) {
        row.focus({ preventScroll: true });
        row.scrollIntoView({ block: "nearest" });
      } else latest.current.onFocusPrompt();
    });
  const closeDelivery = (): void => {
    setDelivery(null);
    if (delivery) restore(delivery);
  };
  const primary = (row: QueuedMessage, anchor: HTMLElement): void => {
    if (inFlight.current || !available(row)) return;
    if (queued && props.nextAgentContext) {
      if (isConfirmedQueuedMessage(sessionId, row))
        run(() => sendStagedQueuePrompt(sessionId, props.nextAgentContext!.revision, row));
      return;
    }
    anchor.scrollIntoView({ block: "nearest", inline: "nearest" });
    setDelivery({ anchor, row, index: props.items.findIndex((item) => item.id === row.id) });
  };
  const chooseDelivery = (
    mode: StagedDeliveryChoice,
    target?: DeliveryTarget,
    checkpoint = false,
  ): void => {
    const source = delivery;
    closeDelivery();
    if (!source || !available(source.row) || inFlight.current) return;
    const { row } = source;
    const commit = () => {
      if (queued && mode === "front") {
        // Priority conversion is not Send now. In particular it must not turn
        // a paused queue into a one-shot forced dispatch.
        const live = rt.state.queues.get(sessionId) ?? props.items;
        reorderQueue(sessionId, [
          row.id,
          ...live.filter((item) => !item.currentTurn && item.id !== row.id).map((item) => item.id),
        ]);
        return;
      }
      inFlight.current = true;
      const ownsSource = () => available(row) && latest.current.sessionId === sessionId;
      run(async () => {
        try {
          await deliverListRow(sessionId, kind, row, mode, target, checkpoint, ownsSource);
        } finally {
          inFlight.current = false;
          restore(source);
        }
      });
    };
    const mainTarget = destination
      ? (cachedDeliveryOptions(destination.main.id)?.target ?? undefined)
      : undefined;
    requestPromptDelivery(destination, {
      sessionId,
      text: row.text,
      attachmentCount: row.attachments.length,
      mode: queued && mode === "front" ? "Move to #1" : deliveryCaption(mode, checkpoint),
      valid: () => available(row) && !inFlight.current && latest.current.sessionId === sessionId,
      send: commit,
      sendMain: (id) => {
        inFlight.current = true;
        run(async () => {
          try {
            await retargetStagedPrompt(sessionId, id, kind, row, mode, mainTarget, checkpoint);
            destination?.retargetMain?.();
          } finally {
            inFlight.current = false;
            restore(source);
          }
        });
      },
      cancel: () => restore(source),
    });
  };
  const ownHold =
    delivery && manual.manual.current === delivery.row.id
      ? getConfirmedQueueEditHold(sessionId)
      : null;
  return {
    delivery,
    primary,
    chooseDelivery,
    closeDelivery,
    ownHold,
    restoreAfter: (row: QueuedMessage) =>
      restore({ row, index: props.items.findIndex((item) => item.id === row.id) }),
    stop: () => {
      setDelivery(null);
      requestPromptStop(sessionId);
    },
  };
}

function requestPendingRetry(destination: ReturnType<typeof usePromptDestination>, sessionId: string, row: QueuedMessage, id: string): void {
  if (row.currentTurn) {
    retryQueued(sessionId, id);
    return;
  }
  if (!row.schedule)
    requestPromptDelivery(destination, {
      sessionId,
      text: row.text,
      attachmentCount: row.attachments.length,
      mode: deliveryCaption("retry"),
      valid: () =>
        (rt.state.queues.get(sessionId) ?? []).some(
          (live) => live.id === row.id && sameQueuedContent(live, row),
        ),
      send: () => retryQueued(sessionId, id),
    });
}

export function usePendingListController(props: PendingListProps) {
  const { sessionId, kind, items } = props;
  const queued = kind === "queued";
  const manual = useManualQueueHold(props);
  const [confirmation, setConfirmation] = useState<{
    row: QueuedMessage | null;
    action: "remove" | "clear";
  } | null>(null);
  const listRef = useRef<HTMLDivElement>(null);
  const connected = useConnected();
  const { options } = useDeliveryOptions(sessionId, props.open && queued && connected);
  const reorder = (order: string[]) => {
    if (queued) order = queueOrderFromPanel(rt.state.queues.get(sessionId) ?? items, order);
    return queued ? reorderQueue(sessionId, order) : reorderDrafts(sessionId, order);
  };
  const heldByOther = (row: QueuedMessage) =>
    getRemoteQueueEditing(sessionId) === row.id && manual.manual.current !== row.id;
  const edit = (row: QueuedMessage, mode: "normal" | "insert") => {
    if (editablePendingRow(row) && !heldByOther(row) && !desktopCompositionActive()) {
      manual.release();
      props.onEdit(row, mode);
    }
  };
  const move = (row: QueuedMessage, delta: -1 | 1): void => {
    if (desktopCompositionActive() || heldByOther(row) || row.id === props.activeEditId) return;
    const order = reorderedPending(items, row.id, delta);
    if (order) reorder(order);
  };
  const reordering = useListEvents(props, listRef, move, edit);
  const sortable = usePendingPanelSortable({
    sessionId,
    kind,
    items,
    scrollContainer: () => listRef.current,
    canHold: !manual.held && props.activeEditId === null,
  });
  const drain = useQueueDrainControls(props, connected, manual);
  const destination = usePromptDestination();
  const requestRetry = (row: QueuedMessage, id: string) => requestPendingRetry(destination, sessionId, row, id);
  const retry = (row: QueuedMessage): void => {
    if (row.cmid && !row.schedule) requestRetry(row, row.cmid);
  };
  const remove = (row: QueuedMessage): void => setConfirmation({ row, action: "remove" });
  const delivery = useListDelivery(props, listRef, manual);
  const returnToDrafts = (row: QueuedMessage): void => {
    if (row.currentTurn) {
      if (row.status === "failed" && row.cmid && !row.nativeConsumeSource)
        run(() => saveHeldDeliveryAsDraft(sessionId, row.cmid!));
      return;
    }
    if (
      !queued ||
      desktopCompositionActive() ||
      row.schedule ||
      row.id === props.activeEditId ||
      (getRemoteQueueEditing(sessionId) === row.id && manual.manual.current !== row.id)
    )
      return;
    if (row.status !== "failed" && !sourceStillAvailable(props, row)) return;
    run(async () => {
      const demotion = demotePendingRow(sessionId, row);
      if (demotion) {
        await demotion;
        delivery.restoreAfter(row);
      }
    });
  };
  const loadCopy = (row: QueuedMessage): void => {
    if (
      !queued &&
      editablePendingRow(row) &&
      !desktopCompositionActive() &&
      loadRecoveredDraft(sessionId, row)
    )
      props.onFocusPrompt();
  };
  const focusedFailed = (): QueuedMessage | undefined => {
    const id =
      document.activeElement?.closest<HTMLElement>("[data-desktop-item]")?.dataset.desktopItem;
    return items.find((row) => row.status === "failed" && !row.schedule && row.id === id);
  };
  const holdNotice = (row: QueuedMessage) => {
    const opId = row.id.startsWith("opt-") ? row.id.slice(4) : row.cmid;
    const heldId = heldDeliveryDetails(sessionId).find(
      (held) => held.id === opId || held.id === row.cmid,
    )?.id;
    return {
      message: {
        id: heldId ?? row.cmid ?? row.id,
        text: row.text,
        attachments: row.attachments.length,
      },
      reason: row.failure ? ("refused" as const) : ("timeout" as const),
      retry: () => (heldId ? requestRetry(row, heldId) : retry(row)),
      draft: () =>
        heldId ? run(() => saveHeldDeliveryAsDraft(sessionId, heldId)) : returnToDrafts(row),
      discard: () => remove(row),
    };
  };
  useListCommands(
    props,
    drain.togglePause,
    () => {
      const row = focusedFailed();
      if (row?.currentTurn && canCheckDelivery(row)) retry(row);
      else if (row && !row.currentTurn) resolveShellAction({ hold: holdNotice(row) }, "␣.").action?.();
    },
    () => {
      const row = focusedFailed();
      return props.open && row !== undefined && canCheckDelivery(row);
    },
    connected,
  );
  const confirm = (): void => {
    confirmPendingAction(props, confirmation);
    setConfirmation(null);
  };
  return {
    listRef,
    manual,
    reordering,
    sortable,
    ...drain,
    move,
    connected,
    options,
    edit,
    loadCopy,
    retry,
    returnToDrafts,
    remove,
    holdNotice,
    confirmation,
    confirm,
    cancelConfirm: () => setConfirmation(null),
    openClear: () => setConfirmation({ row: null, action: "clear" }),
    ...delivery,
    releaseNativeHold: options?.hold
      ? () => run(() => releaseDeliveryHold(sessionId, options.hold!))
      : undefined,
  };
}
