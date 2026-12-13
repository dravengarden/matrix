// The Run configuration workbench keymap (FOCUS.md "Run configuration").
//
// The panel is split into panes (Agent, Context, Tools). Inside a pane the
// fields run top to bottom: a `[data-config-row]` (a Provider option or the
// recommended presets) is one field whose choices `H/L` apply at once; every
// other control joins a row read from geometry, as in the shared modal
// grammar, where `H/L` set the value of what the cursor is on (a switch off
// or on, a disclosure closed or open) before moving beside it.

import { type RefObject, useEffect } from "react";
import {
  enterModalNormal,
  focusModalStop,
  isModalTextField,
  modalRows,
  modalStops,
} from "./commands/modalNavigation";
import { isTopmostDialog } from "./commands/modalGuard";
import { regionClaimsKey } from "./commands/desktopKeyOwnership";
import { shortcutKey } from "./commands/imeShortcut";
import { regionMotionKey } from "./commands/regionNavigation";
import {
  nextRunConfigChoiceIndex,
  type RunConfigKeyAction,
  runConfigKeyAction,
  runConfigMotionAction,
} from "./runConfigKeyboard";

/** Dispatched on a `[data-config-row]` whose control is a Select: the row
 *  steps its own value and cancels the event. `detail.delta` is -1 or 1. */
export const RUN_CONFIG_STEP_EVENT = "cowboy:run-config-step";

const PANE = "[data-config-pane]";

/** Regions inside the panel that keep their own keys once focused. */
export const RUN_CONFIG_OWN_KEYS = [
  "[role='tree']",
  "[role='listbox']",
  "[role='menu']",
  ".cm-editor",
  "[data-desktop-keys='own']",
].join(", ");
const ROW = "[data-config-row]";

interface Field {
  /** The config row, or the first control of a geometric row. */
  readonly element: HTMLElement;
  readonly stops: readonly HTMLElement[];
  readonly config: boolean;
}

function usable(element: HTMLElement): boolean {
  return !element.matches(":disabled, [aria-disabled='true']");
}

function shown(element: HTMLElement): boolean {
  return element.getClientRects().length > 0;
}

function isSelected(choice: HTMLElement): boolean {
  return (
    choice.classList.contains("Mui-selected") ||
    choice.getAttribute("aria-selected") === "true" ||
    choice.getAttribute("aria-pressed") === "true"
  );
}

export function configChoices(row: HTMLElement): HTMLElement[] {
  return [...row.querySelectorAll<HTMLElement>("[data-config-choice]")].filter(usable);
}

function selectedChoice(choices: readonly HTMLElement[]): number {
  return choices.findIndex(isSelected);
}

/** Focus a config row on its selected choice. */
export function focusConfigRow(row: HTMLElement): boolean {
  const choices = configChoices(row);
  const choice = choices[Math.max(0, selectedChoice(choices))];
  if (!choice) {
    const stop = modalStops(row)[0];
    if (!stop) return false;
    focusModalStop(stop);
    return true;
  }
  choice.focus();
  return true;
}

export function runConfigPanes(panel: HTMLElement): HTMLElement[] {
  return [...panel.querySelectorAll<HTMLElement>(PANE)].filter(shown);
}

/** A pane's fields top to bottom. */
export function paneFields(pane: HTMLElement): Field[] {
  type Item = { element: HTMLElement; config: boolean };
  const stops = modalStops(pane);
  const items: Item[] = [
    ...[...pane.querySelectorAll<HTMLElement>(ROW)]
      .filter((row) => shown(row) && (configChoices(row).length > 0 || modalStops(row).length > 0))
      .map((element) => ({ element, config: true })),
    ...stops
      .filter((stop) => stop.closest(ROW) === null)
      .map((element) => ({ element, config: false })),
    // A tree's rows are not buttons; the tree is one stop at its roving row.
    ...[...pane.querySelectorAll<HTMLElement>("[role='tree']")]
      .map(
        (tree) =>
          tree.querySelector<HTMLElement>("[role='treeitem'][tabindex='0']") ??
          tree.querySelector<HTMLElement>("[role='treeitem']"),
      )
      .filter((row): row is HTMLElement => row !== null && shown(row))
      .filter((row) => !stops.includes(row))
      .map((element) => ({ element, config: false })),
  ];
  const box = ({ element }: Item): DOMRect =>
    (isModalTextField(element)
      ? (element.closest<HTMLElement>(".MuiFormControl-root, .MuiInputBase-root") ?? element)
      : element
    ).getBoundingClientRect();
  return modalRows(items, box).flatMap((row): Field[] => {
    const loose = row.filter((item) => !item.config).map((item) => item.element);
    return [
      ...row
        .filter((item) => item.config)
        .map((item) => ({
          element: item.element,
          stops: configChoices(item.element).length ? configChoices(item.element) : modalStops(item.element),
          config: true,
        })),
      ...(loose.length > 0 ? [{ element: loose[0]!, stops: loose, config: false }] : []),
    ];
  });
}

function fieldHolds(field: Field, active: Element | null): boolean {
  if (!active) return false;
  if (field.config) return field.element.contains(active);
  const region = active.closest(RUN_CONFIG_OWN_KEYS);
  return field.stops.some(
    (stop) =>
      stop === active ||
      stop.contains(active) ||
      active.contains(stop) ||
      (region !== null && region.contains(stop)),
  );
}

function centreX(element: HTMLElement): number {
  const rect = element.getBoundingClientRect();
  return (rect.left + rect.right) / 2;
}

function focusField(field: Field, from: HTMLElement | null): void {
  if (field.config) {
    focusConfigRow(field.element);
    return;
  }
  const x = from ? centreX(from) : null;
  const stop =
    x === null
      ? field.stops[0]!
      : field.stops.reduce((best, next) =>
          Math.abs(centreX(next) - x) < Math.abs(centreX(best) - x) ? next : best,
        );
  focusModalStop(stop);
}

/** Where each pane's cursor was when the user left it. */
const paneCursor = new WeakMap<HTMLElement, HTMLElement>();

function enterPane(pane: HTMLElement): void {
  const remembered = paneCursor.get(pane);
  if (
    remembered?.isConnected &&
    pane.contains(remembered) &&
    shown(remembered) &&
    usable(remembered)
  ) {
    remembered.focus();
    return;
  }
  const first = paneFields(pane)[0];
  if (first) focusField(first, null);
  else pane.focus({ preventScroll: true });
}

function switchState(element: HTMLElement): boolean | null {
  if (element instanceof HTMLInputElement && element.type === "checkbox") {
    return element.checked;
  }
  if (element.matches("[role='switch'], [role='checkbox']")) {
    return element.getAttribute("aria-checked") === "true";
  }
  return null;
}

/** `H/L` on a geometric row: set what the cursor is on, else move beside. */
function changeLoose(field: Field, active: HTMLElement | null, delta: -1 | 1): void {
  const current =
    field.stops.find((stop) => active !== null && (stop === active || stop.contains(active))) ??
    field.stops[0]!;
  const want = delta > 0;
  const checked = switchState(current);
  if (checked !== null && checked !== want) {
    current.click();
    return;
  }
  const expanded = current.getAttribute("aria-expanded");
  if (expanded !== null && (expanded === "true") !== want) {
    current.click();
    return;
  }
  if (current.matches("[role='combobox']") && want) {
    openSelect(current);
    return;
  }
  const index = field.stops.indexOf(current);
  const next = field.stops[Math.max(0, Math.min(field.stops.length - 1, index + delta))]!;
  focusModalStop(next);
}

function openSelect(display: HTMLElement): void {
  // MUI Select opens from its display's primary mousedown, not click.
  display.focus();
  display.dispatchEvent(
    new MouseEvent("mousedown", {
      bubbles: true,
      cancelable: true,
      button: 0,
    }),
  );
}

/** Step a config row: apply the next choice, or let a Select step itself. */
function changeConfig(row: HTMLElement, delta: -1 | 1, wrap: boolean): boolean {
  const choices = configChoices(row);
  if (choices.length === 0) {
    const stops = modalStops(row);
    const stop = stops[0];
    if (!stop) return false;
    stop.focus();
    if (stop.matches("[role='combobox']")) {
      const open = wrap || row.dispatchEvent(new CustomEvent(RUN_CONFIG_STEP_EVENT, { cancelable: true, detail: { delta, wrap } }));
      if (open) {
        if (stop instanceof HTMLInputElement) stop.click();
        else openSelect(stop);
      }
    } else {
      changeLoose({ element: row, stops, config: false }, stop, delta);
    }
    return true;
  }
  const select = choices.find((choice) => choice.hasAttribute("data-config-select"));
  if (select) {
    select.focus();
    const handled = !row.dispatchEvent(
      new CustomEvent(RUN_CONFIG_STEP_EVENT, {
        cancelable: true,
        detail: { delta, wrap },
      }),
    );
    if (!handled) openSelect(select);
    return true;
  }
  const active = document.activeElement instanceof HTMLElement ? document.activeElement : null;
  const focused = active ? choices.indexOf(active) : -1;
  const current = focused >= 0 ? focused : selectedChoice(choices);
  const next = nextRunConfigChoiceIndex(choices.length, current, delta, wrap);
  const choice = choices[next];
  if (!choice) return false;
  choice.focus();
  if (next !== current || !isSelected(choice)) choice.click();
  return true;
}

let goPending = false;
let goTimer: ReturnType<typeof setTimeout> | undefined;

/** The last control the cursor was on. A switch that is disabled while its
 *  change saves drops DOM focus to the body; the cursor stays here. */
let lastCursor: HTMLElement | null = null;

/** Follow the cursor inside the panel. The panel is read per event: a
 *  dialog portal mounts its content after the opening effect runs. */
export function trackRunConfigCursor(panel: () => HTMLElement | null): () => void {
  const track = (event: FocusEvent): void => {
    if (event.target instanceof HTMLElement && panel()?.contains(event.target) === true) {
      lastCursor = event.target;
    }
  };
  // When the control under the cursor is disabled for a moment (a switch
  // while its change saves) focus falls to the dialog frame; put it back as
  // soon as the control is usable again, unless the user moved meanwhile.
  let restore = 0;
  const lost = (event: FocusEvent): void => {
    const root = panel();
    if (!root || !(event.target instanceof HTMLElement)) return;
    if (!root.contains(event.target)) return;
    const next = event.relatedTarget;
    if (next instanceof Node && !(next as Node).contains(root)) return;
    cancelAnimationFrame(restore);
    let frames = 0;
    const retry = (): void => {
      // An open list or menu owns focus until it closes.
      if (popupOpen()) return;
      const active = document.activeElement;
      if (active !== null && !active.contains(root)) return;
      const cursor = lastCursorIn(root);
      if (cursor && usable(cursor)) {
        cursor.focus({ preventScroll: true });
        return;
      }
      if (++frames < 120) restore = requestAnimationFrame(retry);
    };
    restore = requestAnimationFrame(retry);
  };
  document.addEventListener("focusin", track, true);
  document.addEventListener("focusout", lost, true);
  return (): void => {
    cancelAnimationFrame(restore);
    document.removeEventListener("focusin", track, true);
    document.removeEventListener("focusout", lost, true);
    lastCursor = null;
  };
}

/** A Select list or menu above the panel. Check MUI portal children of
 *  document.body first so we never walk the whole transcript DOM tree. */
function popupOpen(): boolean {
  const active = document.activeElement;
  if (active instanceof Element && active.closest("[role='listbox'], [role='menu']") !== null) {
    return true;
  }
  const body = document.body;
  if (!body) return false;
  const appRoot = document.getElementById("root");
  for (let i = body.children.length - 1; i >= 0; i -= 1) {
    const child = body.children[i];
    if (!child || child === appRoot) continue;
    if (
      child.matches("[role='listbox'], [role='menu']") ||
      child.querySelector("[role='listbox'], [role='menu']") !== null
    )
      return true;
  }
  return false;
}

/** The last cursor, or its replacement when a save re-rendered it. */
function lastCursorIn(panel: HTMLElement): HTMLElement | null {
  if (!lastCursor) return null;
  if (lastCursor.isConnected && panel.contains(lastCursor)) return lastCursor;
  const label = lastCursor.getAttribute("aria-label");
  return label ? panel.querySelector<HTMLElement>(`[aria-label="${CSS.escape(label)}"]`) : null;
}

function cursorIn(panel: HTMLElement): HTMLElement | null {
  const active = document.activeElement;
  if (active instanceof HTMLElement && panel.contains(active)) return active;
  // Focus that fell back to the body or the dialog's own frame.
  if (active !== null && !active.contains(panel)) return null;
  const cursor = lastCursorIn(panel);
  if (cursor && usable(cursor)) cursor.focus({ preventScroll: true });
  return cursor;
}

/** Run one resolved key on the panel. Returns true when it was consumed. */
export function runConfigKey(panel: HTMLElement, action: RunConfigKeyAction): boolean {
  if (action.type !== "go") goPending = false;
  const panes = runConfigPanes(panel);
  if (panes.length === 0) return false;
  const active = cursorIn(panel);
  const pane = active?.closest<HTMLElement>(PANE) ?? panes[0]!;
  // Presets and option letters act strictly within the focused pane, matching
  // the active/inactive keycap state advertised on each pane's controls.
  const scoped = (selector: string): HTMLElement | null =>
    pane.querySelector<HTMLElement>(selector);
  if (action.type === "preset") {
    const preset = scoped(`[data-config-preset="${String(action.index)}"]`);
    if (!preset || !usable(preset)) return false;
    preset.focus();
    preset.click();
    return true;
  }
  if (action.type === "direct") {
    const row = scoped(`[data-config-shortcut="${action.shortcut}"]`);
    if (!row) return false;
    const select = row.querySelector<HTMLElement>("[data-config-select]");
    if (select && usable(select)) {
      openSelect(select);
      return true;
    }
    return changeConfig(row, 1, true);
  }
  if (action.type === "pane") {
    const index = panes.indexOf(pane);
    const target = action.wrap
      ? panes[(index + action.delta + panes.length) % panes.length]!
      : panes[Math.max(0, Math.min(panes.length - 1, index + action.delta))]!;
    if (target === pane && active) return true;
    if (active) paneCursor.set(pane, active);
    enterPane(target);
    return true;
  }
  if (action.type === "go") {
    if (!goPending) {
      goPending = true;
      globalThis.clearTimeout(goTimer);
      goTimer = globalThis.setTimeout(() => {
        goPending = false;
      }, 1000);
      return true;
    }
    goPending = false;
  }
  const fields = paneFields(pane);
  if (fields.length === 0) return false;
  if (action.type === "go" || action.type === "edge") {
    const edge = action.type === "go" ? "first" : action.edge;
    focusField(edge === "first" ? fields[0]! : fields.at(-1)!, active);
    return true;
  }
  const index = fields.findIndex((field) => fieldHolds(field, active));
  if (action.type === "field") {
    const next =
      index < 0
        ? action.delta > 0
          ? fields[0]!
          : fields.at(-1)!
        : fields[Math.max(0, Math.min(fields.length - 1, index + action.delta))]!;
    focusField(next, active);
    return true;
  }
  const field = fields[index] ?? fields[0]!;
  if (field.config) return changeConfig(field.element, action.delta, false);
  changeLoose(field, index < 0 ? null : active, action.delta);
  return true;
}

function watchInitialRunConfigCursor(
  panelRef: RefObject<HTMLDivElement | null>,
  start: "first" | "new_from" | "cache" | "questions",
): { settle: () => void; cleanup: () => void } {
  let settled = false;
  let focusFirst = 0;
  let observer: MutationObserver | null = null;
  const stopObserving = (): void => {
    cancelAnimationFrame(focusFirst);
    focusFirst = 0;
    observer?.disconnect();
    observer = null;
    document.removeEventListener("focusin", onFocusTrap, true);
  };
  const schedule = (): void => {
    if (settled || focusFirst !== 0) return;
    focusFirst = requestAnimationFrame(placeCursor);
  };
  const placeCursor = (): void => {
    focusFirst = 0;
    if (settled || popupOpen()) return;
    const panel = panelRef.current;
    if (!panel) {
      focusFirst = requestAnimationFrame(placeCursor);
      return;
    }
    if (!observer) {
      observer = new MutationObserver(schedule);
      observer.observe(panel, {
        childList: true,
        subtree: true,
        attributes: true,
        attributeFilter: ["disabled", "aria-disabled", "aria-pressed", "aria-selected"],
      });
    }
    if (start === "questions") {
      const context = panel.querySelector<HTMLElement>('[data-config-pane="context"]');
      const questions = context?.querySelector<HTMLElement>("[data-run-config-questions]");
      const stop = questions && modalStops(questions)[0];
      if (stop) focusModalStop(stop);
      else context?.focus();
    } else if (start === "new_from") {
      const form = panel.querySelector<HTMLElement>("[data-new-session-editor]");
      if (form && !form.contains(document.activeElement)) {
        const stop = modalStops(form)[0];
        if (stop) focusModalStop(stop);
      }
    } else if (start === "cache") {
      const card = panel.querySelector<HTMLElement>("[data-prompt-cache-card]");
      if (card && !card.contains(document.activeElement)) {
        const stop = modalStops(card)[0];
        if (stop) focusModalStop(stop);
        else card.focus();
        card.scrollIntoView({ block: "nearest" });
      }
    } else {
      const firstRow = panel.querySelector<HTMLElement>("[data-config-row]");
      if (firstRow && !firstRow.contains(document.activeElement)) {
        focusConfigRow(firstRow);
      }
    }
  };
  const onFocusTrap = (event: FocusEvent): void => {
    const panel = panelRef.current;
    const target = event.target;
    if (!settled && panel && target instanceof Node) {
      const selector =
        start === "questions"
          ? "[data-config-pane='context']"
          : start === "new_from"
            ? "[data-new-session-editor]"
            : start === "cache"
              ? "[data-prompt-cache-card]"
              : "[data-config-row]";
      const want = panel.querySelector<HTMLElement>(selector);
      if (want && !want.contains(target)) schedule();
    }
  };
  document.addEventListener("focusin", onFocusTrap, true);
  focusFirst = requestAnimationFrame(placeCursor);
  const maxWait = setTimeout(
    stopObserving,
    start === "new_from" ? 10_000 : start === "cache" ? 6_000 : 4_000,
  );
  const settle = (): void => {
    settled = true;
    stopObserving();
  };
  return {
    settle,
    cleanup: (): void => {
      clearTimeout(maxWait);
      stopObserving();
    },
  };
}

/** Window capture must yield to an inline Input-with-Options picker before
 * applying the panel's pane/field motions. Brackets still leave its tree
 * in Normal mode. */
export function handleRunConfigKeyDown(event: KeyboardEvent, panel: HTMLElement): void {
  const key = shortcutKey(event);
  if (key === null || !isTopmostDialog(panel)) return;
  // A picker, menu or nested dialog above the panel keeps its own keys.
  if (popupOpen()) return;
  const target = event.target instanceof HTMLElement ? event.target : null;
  // The dialog's frame (or the body) holds focus when the control under
  // the cursor was disabled; the panel still owns the key.
  if (target && !panel.contains(target) && !target.contains(panel)) return;
  const motion = regionMotionKey(event);
  // SessionContextPicker (including its search) owns these exact Control
  // motions. Its claims do not take bare J/K away from the Normal cursor
  // on the search field's outline (which is outside the picker keymap).
  if (motion !== null && regionClaimsKey(event.target, motion, panel)) return;
  const region = target?.closest<HTMLElement>(RUN_CONFIG_OWN_KEYS);
  if (
    target &&
    region &&
    panel.contains(region) &&
    // The Normal cursor on a text field sits on its box, not inside.
    !target.hasAttribute("data-desktop-field-cursor")
  ) {
    const leave =
      motion !== null
        ? runConfigMotionAction(motion)
        : !isModalTextField(target) &&
            !event.metaKey &&
            !event.ctrlKey &&
            !event.altKey &&
            (key === "[" || key === "]")
          ? runConfigKeyAction(key)
          : null;
    if (leave === null || !runConfigKey(panel, leave)) return;
    event.preventDefault();
    event.stopPropagation();
    return;
  }
  // Insert: a text field owns every key; Esc leaves it for Normal.
  if (target && isModalTextField(target)) {
    const escape =
      (key === "Escape" &&
        !event.ctrlKey &&
        !event.metaKey &&
        !event.altKey &&
        !event.shiftKey) ||
      (event.ctrlKey && !event.metaKey && !event.altKey && event.code === "BracketLeft");
    if (!escape) return;
    enterModalNormal(target);
    event.preventDefault();
    event.stopPropagation();
    return;
  }
  if (
    key === "Enter" &&
    !event.metaKey &&
    !event.ctrlKey &&
    !event.altKey &&
    target instanceof HTMLInputElement &&
    target.type === "checkbox"
  ) {
    target.click();
    event.preventDefault();
    event.stopPropagation();
    return;
  }
  if (motion === null && (event.metaKey || event.ctrlKey || event.altKey)) return;
  const action = motion !== null ? runConfigMotionAction(motion) : runConfigKeyAction(key);
  if (action === null || !runConfigKey(panel, action)) return;
  event.preventDefault();
  event.stopPropagation();
}

/** The panel's keymap while the dialog is open: the cursor starts on the
 *  first field (or, for Replace or fork, on its form). */
export function useRunConfigKeyboard(
  open: boolean,
  panelRef: RefObject<HTMLDivElement | null>,
  start: "first" | "new_from" | "cache" | "questions" = "first",
): void {
  useEffect(() => {
    if (!open) return undefined;
    const { settle, cleanup } = watchInitialRunConfigCursor(panelRef, start);
    globalThis.addEventListener("pointerdown", settle, true);
    const untrack = trackRunConfigCursor(() => panelRef.current);
    const onKeyDown = (event: KeyboardEvent): void => {
      settle();
      const panel = panelRef.current;
      if (panel) handleRunConfigKeyDown(event, panel);
    };
    globalThis.addEventListener("keydown", onKeyDown, true);
    return (): void => {
      cleanup();
      globalThis.removeEventListener("pointerdown", settle, true);
      untrack();
      globalThis.removeEventListener("keydown", onKeyDown, true);
    };
  }, [open, panelRef, start]);
}
