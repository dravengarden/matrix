import { installModalCockpitPort, type ModalCockpitFocus } from "../ui/workbench/Overlay";
import { focusLayerStore, FOCUS_LAYER_ATTRIBUTE } from "../ui/primitives/KeyScope";
import { uiFocusItemSx } from "../ui/primitives/focusStyles";
import type { MatrixUiTokens } from "../ui/tokens/designTokens";
import { regionClaimsKey } from "./commands/desktopKeyOwnership";
import { shortcutKey } from "./commands/imeShortcut";
import { focusModalStop, modalStops } from "./commands/modalNavigation";
import { isModalEditableTarget, owningDialog } from "./commands/modalGuard";
import {
  regionInDirection,
  type RegionBox,
  type RegionDirection,
} from "./commands/regionNavigation";
import { subscribeInputVimMode } from "./vim/inputVim";

export const MODAL_PANE = "[data-modal-pane]";
export const MODAL_PANE_MOTIONS = "h j k l";
const DIRECTIONS = ["h", "j", "k", "l"] as const;
const LAYER = `[${FOCUS_LAYER_ATTRIBUTE}]`;
const cursorByPane = new WeakMap<HTMLElement, HTMLElement>();
const EDITABLE_SELECTOR = [
  "input:not([type='checkbox']):not([type='radio']):not([type='button']):not([type='submit']):not([type='reset']):not([type='range']):not([type='file']):not([type='color']):not([type='hidden']):not([readonly])",
  "input[data-vim-readonly]",
  "textarea:not([readonly])",
  "textarea[data-vim-readonly]",
  "[contenteditable='true']",
].join(", ");

export interface ModalPaneLayout {
  readonly id: string;
  readonly box: RegionBox;
  readonly column?: number | undefined;
  readonly row?: number | undefined;
  readonly order?: number | undefined;
}

function logicalBox(pane: ModalPaneLayout): RegionBox | undefined {
  if (pane.column === undefined || pane.row === undefined) return undefined;
  // Use a unit grid with the same scale as the physical navigator's slack.
  const top = pane.row * 100;
  const left = pane.column * 100;
  return { top, left, bottom: top + 100, right: left + 100 };
}

/** Actual screen geometry wins (including responsive stacks). A compact
 *  launcher may additionally declare a logical H/L reading order or grid. */
export function modalPaneInDirection(
  panes: readonly ModalPaneLayout[],
  current: string,
  direction: RegionDirection,
): string | null {
  const from = panes.find((pane) => pane.id === current);
  if (!from) return null;
  const candidates = panes.filter((pane) => pane !== from);
  const physical = regionInDirection(
    from.box,
    candidates.map((pane) => pane.box),
    direction,
  );
  if (physical !== null) return candidates[physical]?.id ?? null;
  const logical = logicalBox(from);
  if (logical) {
    const positioned = candidates.flatMap((pane) => {
      const box = logicalBox(pane);
      return box ? [{ pane, box }] : [];
    });
    const next = regionInDirection(
      logical,
      positioned.map(({ box }) => box),
      direction,
    );
    if (next !== null) return positioned[next]?.pane.id ?? null;
  }
  if (from.order === undefined || (direction !== "h" && direction !== "l")) return null;
  const ordered = panes
    .filter((pane) => pane.order !== undefined)
    .sort((a, b) => a.order! - b.order!);
  return ordered[ordered.indexOf(from) + (direction === "l" ? 1 : -1)]?.id ?? null;
}

/** Window motion is exact-Control and physical, but actual composition
 *  (including the post-commit hold) is always the input method's key. */
export function modalPaneMotion(event: KeyboardEvent): RegionDirection | null {
  if (!event.ctrlKey || event.metaKey || event.altKey || event.shiftKey) return null;
  const key = shortcutKey(event);
  return key && DIRECTIONS.includes(key as RegionDirection) ? (key as RegionDirection) : null;
}

export function freshModalEscape(event: KeyboardEvent): boolean {
  return (
    !event.metaKey &&
    !event.ctrlKey &&
    !event.altKey &&
    !event.shiftKey &&
    !event.repeat &&
    shortcutKey(event) === "Escape"
  );
}

export function modalLayerOwnsKeys(id: string | null): boolean {
  const top = focusLayerStore.top();
  return !top || top.id === id;
}

function reachable(node: HTMLElement): boolean {
  return (
    node.isConnected &&
    node.getClientRects().length > 0 &&
    !node.matches(":disabled, [aria-disabled='true']") &&
    !node.closest("[hidden], [inert], [aria-hidden='true']") &&
    getComputedStyle(node).visibility !== "hidden"
  );
}

function belongsToModal(root: HTMLElement, target: Element): boolean {
  return (
    root.contains(target) &&
    target.closest(LAYER) === root &&
    owningDialog(target) === owningDialog(root)
  );
}

export function modalPanes(root: HTMLElement): HTMLElement[] {
  return [...root.querySelectorAll<HTMLElement>(MODAL_PANE)].filter(
    (pane) => belongsToModal(root, pane) && reachable(pane),
  );
}

export function modalPaneFor(root: HTMLElement, target: EventTarget | null): HTMLElement | null {
  if (!(target instanceof HTMLElement) || !belongsToModal(root, target)) return null;
  return target.closest<HTMLElement>(MODAL_PANE);
}

/** The pane itself declares H/J/K/L for the outer router's handoff. Only
 *  claims strictly *inside* the pane can override its directional motion.
 *  This includes a focused SessionContextPicker or combobox's search. */
export function modalPickerClaimsMotion(
  root: HTMLElement,
  target: EventTarget | null,
  direction: RegionDirection,
): boolean {
  const pane = modalPaneFor(root, target);
  // The outlined Normal cursor is outside its search input's keymap.
  if (target instanceof HTMLElement && target.hasAttribute("data-desktop-field-cursor"))
    return false;
  // A declared, read-only catalog is a pane in its own right. Its legacy
  // row claims can be narrowed without affecting nested input pickers.
  if (pane?.dataset.modalPaneRouteMotions?.split(" ").includes(direction)) return false;
  return regionClaimsKey(target, direction, pane ?? root);
}

function layoutOf(pane: HTMLElement): ModalPaneLayout {
  const numeric = (value: string | undefined) => (value === undefined ? undefined : Number(value));
  return {
    id: pane.dataset.modalPane!,
    box: pane.getBoundingClientRect(),
    column: numeric(pane.dataset.modalPaneColumn),
    row: numeric(pane.dataset.modalPaneRow),
    order: numeric(pane.dataset.modalPaneOrder),
  };
}

/** Pane changes restore the actual DOM cursor, not a selected option's index.
 *  A removed/disabled control falls back to the pane's usable entry. */
export function focusModalPane(pane: HTMLElement): void {
  const remembered = cursorByPane.get(pane);
  if (remembered && pane.contains(remembered) && reachable(remembered)) {
    if (pane.dataset.modalPaneEntryMode === "normal") focusModalStop(remembered);
    else {
      remembered.focus({ preventScroll: true });
      remembered.scrollIntoView({ block: "nearest", inline: "nearest" });
    }
    return;
  }
  const selector = pane.dataset.modalPaneEntry;
  const declared =
    selector === "self"
      ? pane
      : selector
        ? [...pane.querySelectorAll<HTMLElement>(selector)].find(reachable)
        : undefined;
  const stops = declared ? [] : modalStops(pane);
  const entry =
    declared ??
    stops.find((stop) =>
      stop.matches("[aria-current='page'], [aria-selected='true'], [aria-pressed='true']"),
    ) ??
    stops[0] ??
    pane;
  if (pane.dataset.modalPaneEntryMode === "input" || entry === pane) {
    entry.focus({ preventScroll: true });
    entry.scrollIntoView({ block: "nearest", inline: "nearest" });
  } else focusModalStop(entry);
}

export function moveModalPaneFocus(
  root: HTMLElement,
  target: EventTarget | null,
  direction: RegionDirection,
): boolean {
  const panes = modalPanes(root);
  if (panes.length < 2) return false;
  const current = modalPaneFor(root, target);
  if (!current) {
    // Dialog chrome (or a temporary focus-trap stop) has no pane. Enter
    // the first pane rather than letting its window chord escape the modal.
    const next = panes.find((pane) => pane.hasAttribute("data-modal-pane-initial")) ?? panes[0];
    if (next) focusModalPane(next);
    return true;
  }
  const destination = modalPaneInDirection(
    panes.map(layoutOf),
    current.dataset.modalPane!,
    direction,
  );
  const next = panes.find((pane) => pane.dataset.modalPane === destination);
  if (next) focusModalPane(next);
  // A clamped edge still belongs to the modal, never the browser/workspace.
  return true;
}

export function handleModalPaneMotion(
  event: KeyboardEvent,
  root: HTMLElement,
  id: string,
): boolean {
  if (event.defaultPrevented || !modalLayerOwnsKeys(id)) return false;
  if (!(event.target instanceof HTMLElement) || !belongsToModal(root, event.target)) return false;
  const direction = modalPaneMotion(event);
  if (!direction || modalPickerClaimsMotion(root, event.target, direction)) return false;
  if (moveModalPaneFocus(root, event.target, direction)) {
    event.preventDefault();
    event.stopPropagation();
    return true;
  }
  return false;
}

/** Fixed workbenches keep all panes visible even in their stacked layout.
 * Hints need only the count. Actual motion always checks live geometry. */
export function modalHintPaneCount(root: HTMLElement, active: HTMLElement): number {
  const count = active.closest<HTMLElement>("[data-modal-pane-count]")?.dataset.modalPaneCount;
  return count === undefined ? modalPanes(root).length : Number(count);
}

function readModalFocus(root: HTMLElement): ModalCockpitFocus | null {
  const active = root.ownerDocument.activeElement;
  if (!(active instanceof HTMLElement) || !belongsToModal(root, active)) return null;
  const paneCount = modalHintPaneCount(root, active);
  const pane = modalPaneFor(root, active);
  const claimed = DIRECTIONS.filter((direction) =>
    modalPickerClaimsMotion(root, active, direction),
  );
  const editing = isModalEditableTarget(active);
  const picker = claimed.includes("j") && claimed.includes("k");
  const motions = DIRECTIONS.filter((direction) => !claimed.includes(direction));
  if (pane) cursorByPane.set(pane, active);
  return {
    pane: pane?.dataset.modalPane ?? null,
    paneLabel: pane?.dataset.modalPaneLabel ?? (paneCount > 0 ? "Actions" : "Body"),
    mode: picker ? "PICKER" : editing ? "INPUT" : "NORMAL",
    motionKeys:
      paneCount > 1 && motions.length > 0
        ? `⌃${motions.map((direction) => direction.toUpperCase()).join("/")}`
        : "",
    hasTextField: !!root.querySelector(EDITABLE_SELECTOR),
    tabs: root.querySelectorAll("[role='tablist'] [role='tab']").length,
    escapeClaim:
      active.closest("[data-modal-escape-claim]") !== null ||
      (editing &&
        !root.matches("[data-ui-overlay]") &&
        !active.closest("[data-desktop-escape='close']")),
  };
}

function sameFocus(a: ModalCockpitFocus | undefined, b: ModalCockpitFocus): boolean {
  return (
    a !== undefined &&
    a.pane === b.pane &&
    a.paneLabel === b.paneLabel &&
    a.mode === b.mode &&
    a.motionKeys === b.motionKeys &&
    a.hasTextField === b.hasTextField &&
    a.tabs === b.tabs &&
    a.escapeClaim === b.escapeClaim
  );
}

/** One open-modal listener, on the document before React's portal handlers.
 *  Window-capture legacy routers yield via the pane's declared motion claims.
 *  No listener or DOM query runs for a closed cockpit. */
function observeModalCockpit(id: string, report: (focus: ModalCockpitFocus) => void): () => void {
  const root = document.querySelector<HTMLElement>(
    `[${FOCUS_LAYER_ATTRIBUTE}="${CSS.escape(id)}"]`,
  );
  if (!root) return () => undefined;
  let previous: ModalCockpitFocus | undefined;
  const refresh = () => {
    if (!modalLayerOwnsKeys(id)) return;
    const focus = readModalFocus(root);
    if (focus && !sameFocus(previous, focus)) {
      previous = focus;
      report(focus);
    }
  };
  const keydown = (event: KeyboardEvent) => handleModalPaneMotion(event, root, id);
  const mutation = new MutationObserver(refresh);
  mutation.observe(root, {
    childList: true,
    subtree: true,
    attributes: true,
    attributeFilter: [
      "data-modal-pane-label",
      "data-modal-pane",
      "hidden",
      "aria-hidden",
      "data-desktop-claims",
      "data-modal-escape-claim",
    ],
  });
  document.addEventListener("keydown", keydown, true);
  root.addEventListener("focusin", refresh);
  const unsubscribeMode = subscribeInputVimMode(refresh);
  let wasLive = modalLayerOwnsKeys(id);
  const unsubscribeLayer = focusLayerStore.subscribe(() => {
    const live = modalLayerOwnsKeys(id);
    if (live && !wasLive) refresh();
    wasLive = live;
  });
  refresh();
  return () => {
    mutation.disconnect();
    document.removeEventListener("keydown", keydown, true);
    root.removeEventListener("focusin", refresh);
    unsubscribeMode();
    unsubscribeLayer();
  };
}

installModalCockpitPort({ observe: observeModalCockpit, freshEscape: freshModalEscape });

/** Selection is persistence; focus is the transient keyboard cursor.
 * Both may tint the row, but only the cursor paints the luminous item ring. */
export function modalItemPaint(tokens: MatrixUiTokens, focused: boolean, selected: boolean) {
  return {
    // The focus-visible touch-reset also matches hybrid Desktop devices.
    // The real modal cursor must retain its fill there.
    bgcolor: focused ? `${tokens.accent.softBg} !important` : selected ? tokens.accent.softBg : "transparent",
    ...uiFocusItemSx(true, focused),
  } as const;
}
