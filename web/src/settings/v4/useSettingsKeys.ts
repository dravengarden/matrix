import { heldSection } from "../../service/serviceFunctions";
import { useEffect, useLayoutEffect, useRef, type RefObject } from "react";
import { regionClaimsKey } from "../../desktop/commands/desktopKeyOwnership";
import {
  adjacentSettingsV4Section,
  settingsV4SectionForShortcut,
} from "../../desktop/controlCenterTabs";
import { isModalEditableTarget } from "../../desktop/commands/modalGuard";
import { shortcutKey } from "../../desktop/commands/imeShortcut";
import {
  freshModalEscape,
  modalLayerOwnsKeys,
  modalPaneFor,
  moveModalPaneFocus,
  focusModalPane,
} from "../../desktop/modalCockpit";
import {
  matchingSettingsSections,
  nextSettingsMatch,
  nextSettingsValueIndex,
} from "./settingsSearch";

const ROW = "[data-settings-row]";
const CONTROL =
  "button, a[href], input:not([type='hidden']), textarea, select, [role='combobox'], [tabindex='0']";
const CHOICE = "[data-settings-choice], [data-settings-select-trigger]";

/** Hidden/collapsed menu options and disabled controls never receive the cursor. */
function reachable(node: HTMLElement): boolean {
  return (
    Boolean(node.getClientRects().length) &&
    !node.matches(":disabled, [aria-disabled='true']:not([data-service-later])") &&
    !node.closest("[hidden], [inert], [aria-hidden='true']")
  );
}

function rowControls(row: HTMLElement): HTMLElement[] {
  return [...row.querySelectorAll<HTMLElement>(CHOICE)].filter(reachable);
}

/**
 * A settings row is one motion stop, even when it has several choices.
 * Existing embedded production panels also contribute their native controls
 * (and their existing data-settings-row groups) in DOM order.
 */
function navigationRows(body: HTMLElement): HTMLElement[] {
  return [...body.querySelectorAll<HTMLElement>(`${ROW}, ${CONTROL}`)].filter((node) => {
    if (!reachable(node) || node.hasAttribute("data-settings-reset")) return false;
    return node.matches(ROW) || !node.closest(ROW);
  });
}

function focusRow(row: HTMLElement | undefined | null) {
  if (!row) return;
  if (row.matches(ROW) && !row.matches(CONTROL) && !row.hasAttribute("tabindex")) row.tabIndex = -1;
  row.focus({ preventScroll: true });
  row.scrollIntoView({ block: "nearest", inline: "nearest" });
}

function searchRows(body: HTMLElement): HTMLElement[] {
  return [...body.querySelectorAll<HTMLElement>("[data-settings-shortcut]")].filter(reachable);
}

function currentRow(body: HTMLElement, active: HTMLElement | null): HTMLElement | null {
  if (!active || !body.contains(active)) return null;
  return active.closest<HTMLElement>(ROW) ?? (active.matches(CONTROL) ? active : null);
}

function moveRow(
  body: HTMLElement,
  active: HTMLElement | null,
  direction: -1 | 1 | "first" | "last",
) {
  const rows = navigationRows(body);
  const index = rows.indexOf(currentRow(body, active)!);
  const next =
    direction === "first"
      ? 0
      : direction === "last"
        ? rows.length - 1
        : index < 0
          ? direction === 1
            ? 0
            : rows.length - 1
          : Math.max(0, Math.min(rows.length - 1, index + direction));
  focusRow(rows[next]);
}

/** Step the *selected* value, never a stale DOM-focus position. Menu choices
 * use the same click callbacks as the pointer; a native select uses change. */
function stepValue(row: HTMLElement, direction: -1 | 1): boolean {
  if (row.hasAttribute("data-settings-card-toggle")) {
    const expanded = row.getAttribute("aria-expanded") === "true";
    if (expanded !== (direction === 1)) row.click();
    else if (expanded && direction === 1) {
      const body = row
        .closest("[data-settings-card]")
        ?.querySelector<HTMLElement>("[data-settings-card-body]");
      if (body) focusRow(navigationRows(body)[0]);
    }
    return true;
  }
  const select = row.querySelector<HTMLSelectElement>("select[data-settings-choice]");
  if (select && !select.disabled && select.options.length) {
    const index = nextSettingsValueIndex(select.selectedIndex, select.options.length, direction);
    if (index !== select.selectedIndex) {
      select.selectedIndex = index;
      select.dispatchEvent(new Event("change", { bubbles: true }));
    }
    return true;
  }
  const activeEl = document.activeElement instanceof HTMLElement ? document.activeElement : null;
  const activeTrigger =
    activeEl &&
    activeEl.matches("[data-settings-select-trigger]") &&
    (row === activeEl || row.contains(activeEl))
      ? activeEl
      : row.matches("[data-settings-select-trigger]")
        ? row
        : row.querySelector<HTMLElement>("[data-settings-select-trigger]");
  if (activeTrigger?.matches(":disabled, [aria-disabled='true']")) return false;
  const trigger = activeTrigger;
  const menu = trigger && document.getElementById(trigger.getAttribute("aria-controls") ?? "");
  const options = (
    menu ? [...menu.querySelectorAll<HTMLElement>("[data-settings-choice]")] : rowControls(row)
  ).filter(
    (node) =>
      node.hasAttribute("aria-pressed") && !node.matches(":disabled, [aria-disabled='true']"),
  );
  if (options.length) {
    const current = options.findIndex((node) => node.getAttribute("aria-pressed") === "true");
    const cyclic = !!row.querySelector("[data-settings-segments]");
    const next = nextSettingsValueIndex(current, options.length, direction, cyclic);
    if (next !== current || options.length === 1) options[next]?.click();
    return true;
  }
  if (row.matches("input[type='checkbox'], [role='switch'], [role='checkbox']") && reachable(row)) {
    row.click();
    return true;
  }
  const choices = row.matches(ROW)
    ? [...row.querySelectorAll<HTMLElement>(CONTROL)].filter(
        (node) => reachable(node) && !node.hasAttribute("data-settings-reset"),
      )
    : [];
  if (choices.length > 1) {
    const current = choices.indexOf(document.activeElement as HTMLElement);
    focusRow(choices[Math.max(0, Math.min(choices.length - 1, current + direction))]);
    return true;
  }
  return false;
}

function activateRow(row: HTMLElement): boolean {
  if (row.matches(CONTROL) && !row.hasAttribute("data-settings-value")) {
    if (isModalEditableTarget(row)) row.focus();
    else row.click();
    return true;
  }
  const controls = rowControls(row);
  const options = controls.filter((node) => node.hasAttribute("aria-pressed"));
  if (options.length) return stepValue(row, 1);
  const target =
    controls[0] ??
    [...row.querySelectorAll<HTMLElement>(CONTROL)].find(
      (node) => reachable(node) && !node.hasAttribute("data-settings-reset"),
    );
  if (!target) return false;
  target.focus();
  if (target instanceof HTMLSelectElement) {
    // Native select pickers need a trusted gesture. Focus is still the
    // correct fallback on engines that do not expose showPicker().
    try {
      target.showPicker?.();
    } catch {
      /* the engine owns its picker */
    }
  } else if (!isModalEditableTarget(target)) target.click();
  return true;
}

/** Escape and h return to the closest expanded disclosure from its body. */
function closeDisclosure(active: HTMLElement | null): boolean {
  const card = active?.closest("[data-settings-card]");
  const toggle = card?.querySelector<HTMLElement>(
    "[data-settings-card-toggle][aria-expanded='true']",
  );
  if (!toggle) return false;
  toggle.click();
  focusRow(toggle);
  return true;
}

type SettingsKeys = {
  order?: number[];
  matches?: number[];
  root: RefObject<HTMLDivElement | null>;
  scroll: RefObject<HTMLDivElement | null>;
  search: RefObject<HTMLInputElement | null>;
  help: boolean;
  setHelp: (value: boolean) => void;
  query: string;
  setQuery: (value: string) => void;
  section: number;
  setSection: (value: number) => void;
  localOwner: boolean;
  onClose: () => void;
};

function navigationPane(root: HTMLElement): HTMLElement | null {
  return root.querySelector<HTMLElement>("[data-modal-pane='navigation']");
}

function moveSectionCursor(
  root: HTMLElement,
  active: HTMLElement | null,
  direction: -1 | 1 | "first" | "last",
): void {
  const rows = [
    ...(navigationPane(root)?.querySelectorAll<HTMLElement>("[data-settings-section]") ?? []),
  ].filter(reachable);
  const index = rows.indexOf(active!);
  const next =
    direction === "first"
      ? 0
      : direction === "last"
        ? rows.length - 1
        : Math.max(0, Math.min(rows.length - 1, index + direction));
  focusRow(rows[next]);
}

type PendingSettingsCursor = "first" | "last" | "section" | "row";
type CursorState = {
  pendingFocus: RefObject<PendingSettingsCursor | null>;
  pendingG: RefObject<number>;
};

function focusSection(root: HTMLElement, section: number) {
  const row = root.querySelector<HTMLElement>(`[data-settings-section="${section + 1}"]`);
  if (row && reachable(row)) focusRow(row);
}

function moveMatch(
  body: HTMLElement,
  row: HTMLElement | null,
  direction: -1 | 1,
  props: SettingsKeys,
  cursor: CursorState,
) {
  const rows = searchRows(body);
  const index = rows.indexOf(row!);
  const next = rows[index + direction];
  if (next) focusRow(next);
  else if (index < 0) focusRow(direction === 1 ? rows[0] : rows.at(-1));
  else {
    const nextSection = nextSettingsMatch(
      props.matches ?? matchingSettingsSections(props.query, props.localOwner),
      props.section,
      direction,
    );
    if (nextSection === props.section) focusRow(direction === 1 ? rows[0] : rows.at(-1));
    else {
      cursor.pendingFocus.current = direction === 1 ? "first" : "last";
      props.setSection(nextSection);
    }
  }
}

function leaveSettingsMode(
  own: HTMLElement,
  active: HTMLElement | null,
  row: HTMLElement | null,
  props: SettingsKeys,
) {
  if (active === props.search.current) {
    props.setQuery("");
    const nav = navigationPane(own);
    if (nav) focusModalPane(nav);
  } else if (isModalEditableTarget(active)) {
    if (row && row !== active && row.matches(ROW)) focusRow(row);
    else own.focus({ preventScroll: true });
  } else if (props.query) props.setQuery("");
  else if (!closeDisclosure(active)) props.onClose();
}

/** Settings has a local Normal map, but the shared cockpit navigator owns
 *  Control motions (including from a text field). The arrow keys retain the
 *  row's existing value and disclosure actions. */
function settingsKey(
  event: KeyboardEvent,
  key: string,
  own: HTMLElement,
  body: HTMLElement,
  active: HTMLElement | null,
  props: SettingsKeys,
  cursor: CursorState,
): boolean {
  const pane = modalPaneFor(own, active)?.dataset.modalPane;
  const nav = pane === "navigation";
  const digitSection = nav ? settingsV4SectionForShortcut(key) : null;
  const row = currentRow(body, active);
  const lower = key.toLowerCase();
  const wasG = cursor.pendingG.current;
  cursor.pendingG.current = 0;
  if (key === "Escape") {
    if (!freshModalEscape(event)) return false;
    leaveSettingsMode(own, active, row, props);
  } else if (isModalEditableTarget(active)) {
    if (key !== "Enter" || active !== props.search.current || event.repeat) return false;
    moveRow(body, null, "first");
    if (document.activeElement === active) body.focus({ preventScroll: true });
  } else if (digitSection !== null && heldSection(digitSection)) {
    focusSection(own, digitSection);
  } else if (digitSection !== null || key === "[" || key === "]") {
    props.setQuery("");
    const next =
      digitSection ??
      (props.order
        ? nextSettingsMatch(props.order, props.section, key === "]" ? 1 : -1)
        : adjacentSettingsV4Section(props.section, key === "]" ? 1 : -1));
    if (next === props.section) focusSection(own, next);
    else cursor.pendingFocus.current = nav ? "section" : "row";
    props.setSection(next);
  } else if (key === "/") {
    props.search.current?.focus();
    props.search.current?.select();
  } else if (key === "?") props.setHelp(true);
  else if (lower === "h" || lower === "l") {
    return moveModalPaneFocus(own, active, lower);
  } else if (["j", "k", "arrowdown", "arrowup", "home", "end", "g"].includes(lower)) {
    let direction: -1 | 1 | "first" | "last";
    if (key === "G" || lower === "end") direction = "last";
    else if (lower === "g" || lower === "home") {
      if (lower === "home" || (wasG && event.timeStamp - wasG < 1000)) direction = "first";
      else {
        if (!event.repeat) cursor.pendingG.current = event.timeStamp;
        return true;
      }
    } else direction = lower === "j" || lower === "arrowdown" ? 1 : -1;
    if (nav) moveSectionCursor(own, active, direction);
    else moveRow(body, active, direction);
  } else if (lower === "n" && props.query) {
    moveMatch(body, row, event.shiftKey ? -1 : 1, props, cursor);
  } else if (nav) {
    // Only the focused navigation pane's digits and native activation apply.
    // Content row mnemonics must not operate an off-pane control.
    return false;
  } else if ((key === "ArrowLeft" || key === "ArrowRight") && row) {
    if (event.repeat && row.hasAttribute("data-settings-card-toggle")) return false;
    const direction = key === "ArrowLeft" ? -1 : 1;
    return stepValue(row, direction) || (direction === -1 && closeDisclosure(active));
  } else if (
    lower === "enter" &&
    row &&
    active === row &&
    row.matches(`${ROW},input[type='checkbox'],[role='switch'],[role='checkbox']`)
  ) {
    return !event.repeat && activateRow(row);
  } else if (lower === "u" && row) {
    if (!event.repeat) row.querySelector<HTMLElement>("[data-settings-reset]")?.click();
  } else if (/^[a-z]$/.test(lower) && pane === "content") {
    const target = body.querySelector<HTMLElement>(`[data-settings-shortcut="${lower}"]`);
    if (!target || !reachable(target)) return false;
    focusRow(target);
    if (!event.repeat && target.hasAttribute("data-settings-card-toggle")) target.click();
  } else return false;
  return true;
}

function handleSettingsKeyDown(event: KeyboardEvent, props: SettingsKeys, cursor: CursorState) {
  const own = props.root.current;
  const body = props.scroll.current;
  if (
    !own ||
    !body ||
    props.help ||
    event.defaultPrevented ||
    !modalLayerOwnsKeys(own.getAttribute("data-desktop-focus-layer"))
  )
    return;
  if (event.metaKey || event.ctrlKey || event.altKey) return;
  const active = document.activeElement instanceof HTMLElement ? document.activeElement : null;
  if (!active || !own.contains(active) || active.closest("[data-desktop-focus-layer]") !== own)
    return;
  const key = shortcutKey(event);
  if (!key || regionClaimsKey(event.target, key, modalPaneFor(own, active) ?? own)) return;
  if (settingsKey(event, key, own, body, active, props, cursor)) {
    event.preventDefault();
    event.stopPropagation();
  }
}

export function useSettingsKeys(props: SettingsKeys) {
  const latest = useRef(props);
  latest.current = props;
  const pendingFocus = useRef<PendingSettingsCursor | null>(null);
  const pendingG = useRef(0);

  useLayoutEffect(() => {
    const root = props.root.current;
    if (root && !root.contains(document.activeElement)) {
      const nav = navigationPane(root);
      if (nav) focusModalPane(nav);
    }
  }, [props.root]);

  useLayoutEffect(() => {
    const edge = pendingFocus.current;
    pendingFocus.current = null;
    if (edge === "section" && props.root.current) focusSection(props.root.current, props.section);
    else if (props.scroll.current && edge) {
      if (edge === "row") moveRow(props.scroll.current, null, "first");
      else {
        const matches = searchRows(props.scroll.current);
        focusRow(edge === "first" ? matches[0] : matches.at(-1));
      }
    }
  }, [props.section, props.query, props.scroll, props.root]);

  useEffect(() => {
    const keydown = (event: KeyboardEvent) =>
      handleSettingsKeyDown(event, latest.current, { pendingFocus, pendingG });
    window.addEventListener("keydown", keydown, true);
    return () => window.removeEventListener("keydown", keydown, true);
  }, []);
}
