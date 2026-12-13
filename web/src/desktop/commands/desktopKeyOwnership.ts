import type { EditorView } from "@codemirror/view";
import { isMac } from "../../platform";
import { EXCLUSIVE_LAYER_SELECTOR } from "../../ui/primitives/KeyScope";
import { chromeShortcutConflict, INTENTIONAL_CHROME_VIM_OVERRIDES } from "./chromeShortcutPolicy";
import { desktopKeyIntent, physicalCommandKey } from "./keyIntent";
import { macShortcutConflict } from "./macShortcutPolicy";
import { matchesShortcut, parseShortcut } from "./shortcut";
export { jumplistDirection } from "../stage/jumplistStore";

/** L82: the same layer vocabulary for the hub and component-owned keymaps.
 * Keep the MUI/legacy selectors until those surfaces migrate to ModalLayer.
 * Inline listboxes are regions, not layers. */
export const DESKTOP_EXCLUSIVE_LAYER_SELECTOR = [
  EXCLUSIVE_LAYER_SELECTOR,
  "[data-ui-confirm-layer]",
  "[data-desktop-exclusive]",
  "[data-desktop-shortcut-scope='exclusive']",
  ".MuiModal-root",
  ".MuiPopover-root",
  ".MuiAutocomplete-popper",
  "[role='dialog']",
  "[role='alertdialog']",
  "[role='menu']",
].join(", ");

export const OWN_KEYS_SELECTOR = "[data-desktop-keys='own']";

function elementOf(target: EventTarget | null): Element | null {
  return typeof Element !== "undefined" && target instanceof Element ? target : null;
}

export function isBareKey(event: Pick<KeyboardEvent, "ctrlKey" | "metaKey" | "altKey">): boolean {
  return !event.ctrlKey && !event.metaKey && !event.altKey;
}

/** The base classifier retains the IME, Vim Normal and read-only exceptions.
 * Ask it even for a modified key when finding its underlying text owner. */
export function isEditableTarget(target: EventTarget | null): boolean {
  const element = elementOf(target);
  if (!element) return false;
  if (element.matches("[data-vim-command-sink], [data-vim-input-mode='normal'], [readonly]"))
    return false;
  if (element.matches("select, textarea")) return true;
  if (element.matches("input")) {
    return !element.matches(
      "input[type='button'], input[type='checkbox'], input[type='color'], input[type='file'], input[type='hidden'], input[type='image'], input[type='radio'], input[type='range'], input[type='reset'], input[type='submit']",
    );
  }
  return !!element.closest("[contenteditable='true'], [contenteditable=''], [role='textbox']");
}

/** Use the mounted editor's mode, not the status line's active buffer. A
 * Normal/Visual editor must never acquire editable focus on a region hop. */
export function composerEditableFocusTarget(
  scope: ParentNode,
  sink: HTMLElement | null,
): HTMLElement | null {
  if (sink) {
    const editor = sink.closest(".cm-editor");
    return sink.dataset.vimMode === "insert"
      ? (editor?.querySelector<HTMLElement>(".cm-content") ?? null)
      : null;
  }
  return scope.querySelector<HTMLElement>(".cm-content[contenteditable='true']");
}

/** Restore an exact, paintable native caret after a completed Vim command.
 *  CM6's focus() normally does this already. Check the round-trip rather than
 *  blindly selecting a DOM point in or beside an atomic widget. */
export function syncNativeInsertCaret(view: EditorView): boolean {
  if (view.root.activeElement !== view.contentDOM || view.compositionStarted || view.composing)
    return false;
  const main = view.state.selection.main;
  if (!main.empty) return true; // Preserve CM6's native range selection.
  const selection = view.dom.ownerDocument.getSelection();
  if (!selection) return false;
  const exact = (node: Node | null, offset: number): boolean => {
    if (!node || node === view.contentDOM || !view.contentDOM.contains(node)) return false;
    const element = node instanceof Element ? node : node.parentElement;
    if (element?.closest("[contenteditable='false']")) return false;
    try {
      return view.posAtDOM(node, offset) === main.head;
    } catch {
      return false;
    }
  };
  if (selection.isCollapsed && exact(selection.focusNode, selection.focusOffset)) return true;
  const side = main.assoc || 1;
  for (const bias of [side, side === 1 ? -1 : 1] as const) {
    const point = view.domAtPos(main.head, bias);
    if (exact(point.node, point.offset)) {
      selection.collapse(point.node, point.offset);
      return true;
    }
    // A block widget can map to a content-root child boundary. Prefer an
    // adjacent real line at that same document position, not the widget.
    if (point.node === view.contentDOM) {
      for (const [line, offset] of [
        [point.node.childNodes[point.offset], 0],
        [
          point.node.childNodes[point.offset - 1],
          point.node.childNodes[point.offset - 1]?.childNodes.length ?? 0,
        ],
      ] as const) {
        if (line instanceof Element && line.matches(".cm-line") && exact(line, offset)) {
          selection.collapse(line, offset);
          return true;
        }
      }
    }
  }
  return false;
}

export function nativeToggleOwnsSpace(target: EventTarget | null): boolean {
  return !!elementOf(target)?.closest(
    "input[type='checkbox'], input[type='radio'], select, [role='checkbox'], [role='radio'], [role='switch']",
  );
}

export function layerVisible(layer: Element): boolean {
  if (layer.isConnected === false) return false;
  for (let node: Element | null = layer; node; node = node.parentElement) {
    const style = (node as HTMLElement).style;
    if (style?.display === "none" || (node === layer && style?.visibility === "hidden"))
      return false;
  }
  if (
    layer.closest(
      "[hidden], [inert], [aria-hidden='true'], .MuiModal-hidden, [data-ui-modal-top='false']",
    )
  )
    return false;
  // A MUI MenuList inside a form (e.g. folder defaults) is an in-place
  // choice region, not a new popup above its search field. Actual menus
  // identify their popup or exclusive-layer ancestors.
  if (
    layer.matches("[role='menu']") &&
    layer.closest("[role='dialog']") &&
    !layer.closest("[data-ui-exclusive-layer], .MuiPopover-root, .MuiMenu-root")
  )
    return false;
  if (typeof getComputedStyle === "function") {
    const style = getComputedStyle(layer);
    if (style.visibility === "hidden" || style.display === "none") return false;
    if (
      style.display !== "contents" &&
      typeof layer.getClientRects === "function" &&
      layer.getClientRects().length === 0
    )
      return false;
  }
  // display:contents wrappers can have no box of their own.
  return true;
}

// The mounted provider tracks visibility outside key dispatch. Its reader
// drains pending DOM mutations first, including a popup mounted this turn.
let liveLayers: (() => Element[]) | undefined;
export function trackExclusiveLayers(read: () => Element[]): () => void {
  liveLayers = read;
  return () => { if (liveLayers === read) liveLayers = undefined; };
}

export function exclusiveLayers(root?: ParentNode): Element[] {
  if (!root && liveLayers) return liveLayers();
  const scope = root ?? (typeof document === "undefined" ? null : document);
  if (!scope) return [];
  return [...scope.querySelectorAll(DESKTOP_EXCLUSIVE_LAYER_SELECTOR)].filter(layerVisible);
}

/** Is something covering the router? A scoped router can own its popup
 * descendants; a lower sibling modal must never silence the top one. */
export function layerAbove(
  owner: Element | null | undefined,
  scope: "self" | "subtree" = "self",
  root?: ParentNode,
): boolean {
  if (!owner) return false;
  return exclusiveLayers(root).some(
    (layer) =>
      !layer.contains(owner) &&
      !(scope === "subtree" && owner.contains(layer)) &&
      Boolean(owner.compareDocumentPosition(layer) & Node.DOCUMENT_POSITION_FOLLOWING),
  );
}

export function exclusiveLayerOpen(owner?: Element | null, ownsDescendantLayers = false): boolean {
  if (typeof document === "undefined") return false;
  if (owner && owner.closest(DESKTOP_EXCLUSIVE_LAYER_SELECTOR)) {
    return layerAbove(owner, ownsDescendantLayers ? "subtree" : "self");
  }
  return exclusiveLayers().some(
    (layer) =>
      !owner || (!layer.contains(owner) && !(ownsDescendantLayers && owner.contains(layer))),
  );
}

/** Claims use keycap spellings, even though KeyboardEvent uses Escape and a
 * literal space. Preserve the case of actual Vim letters. */
export function canonicalKeyName(key: string): string {
  switch (key.toLowerCase()) {
    case "esc":
    case "escape":
      return "Esc";
    case " ":
    case "space":
    case "spacebar":
    case "␣":
      return "Space";
    case "enter":
    case "return":
    case "↵":
    case "⏎":
      return "Enter";
    default:
      return key;
  }
}

export function desktopClaims(
  ...keys: ReadonlyArray<string | false | null | undefined>
): string | undefined {
  const names = keys
    .filter((key): key is string => typeof key === "string" && key.length > 0)
    .map(canonicalKeyName);
  return names.length > 0 ? [...new Set(names)].join(" ") : undefined;
}

export function regionClaimsKey(
  target: EventTarget | null,
  key: string,
  owner?: Element | null,
): boolean {
  const element = elementOf(target);
  if (!element) return false;
  const wanted = canonicalKeyName(key);
  // Transitional review regions own the bracket prefix until T3.1/T4.3 add
  // their explicit claims. All new consumers use data-desktop-claims.
  if (
    (wanted === "[" || wanted === "]") &&
    element.closest("[data-ui-code-review], [data-artifact-browser]")
  )
    return true;
  for (
    let el = element.closest("[data-desktop-claims]");
    el && (!owner || (el !== owner && owner.contains(el)));
    el = el.parentElement?.closest("[data-desktop-claims]") ?? null
  ) {
    if (
      (el.getAttribute("data-desktop-claims") ?? "")
        .split(/\s+/)
        .map(canonicalKeyName)
        .includes(wanted)
    )
      return true;
  }
  return false;
}

export function inOwnKeysRegion(target: EventTarget | null, owner?: Element | null): boolean {
  const region = elementOf(target)?.closest(OWN_KEYS_SELECTOR);
  return !!region && (!owner || !region.contains(owner));
}

export interface KeyOwnershipOptions {
  readonly owner?: Element | null;
  readonly ownsDescendantLayers?: boolean;
  readonly yieldChordsInText?: boolean;
  readonly ignoreOwnRegions?: boolean;
  /** Space, Peek Esc and agent bracket prefixes pass through unrelated own
   * regions unless there is an explicit claim for that key. */
  readonly appLevelKey?: string;
  /** The central router may already have checked the layer boundary. */
  readonly layerChecked?: boolean;
  /** The central hub's active leader has already locked its editor. */
  readonly leaderArmed?: boolean;
}

export function isKeyOwnedElsewhere(
  event: KeyboardEvent,
  options: KeyOwnershipOptions = {},
): boolean {
  const intent = desktopKeyIntent(event);
  if (intent.owner === "ime") return true;
  if (!options.layerChecked && exclusiveLayerOpen(options.owner, options.ownsDescendantLayers))
    return true;
  const bare = isBareKey(event);
  if (
    !options.leaderArmed &&
    (intent.owner === "text" ||
      (isEditableTarget(event.target) && (bare || options.yieldChordsInText)))
  )
    return true;
  if (
    bare &&
    options.appLevelKey !== undefined &&
    regionClaimsKey(event.target, options.appLevelKey, options.owner)
  )
    return true;
  if (options.ignoreOwnRegions || !bare || !inOwnKeysRegion(event.target, options.owner))
    return false;
  return options.appLevelKey === undefined;
}

/** Browser and OS ownership, from the checked-in shortcut policies rather
 * than another independently maintained inventory. Layout-independent and
 * exact about modifiers so Mac Control-minus remains a jumplist key. */
export function isBrowserChord(
  event: KeyboardEvent,
  { mac = isMac, normal = false }: { mac?: boolean; normal?: boolean } = {},
): boolean {
  if (
    !mac &&
    normal &&
    INTENTIONAL_CHROME_VIM_OVERRIDES.some((chord) =>
      matchesShortcut(parseShortcut(chord), event, false, true),
    )
  )
    return false;
  const key = physicalCommandKey(event).toLowerCase();
  // FOCUS.md's Ctrl-[ is an Insert → Normal transition, not a global
  // history or Normal-mode close shortcut. The compact palette (T14) and
  // widget form (T15) explicitly own it while their actual field is focused,
  // just like the legacy modal field cursor.
  if (
    !mac &&
    !normal &&
    key === "[" &&
    event.ctrlKey &&
    !event.metaKey &&
    !event.altKey &&
    !event.shiftKey &&
    isEditableTarget(event.target)
  ) {
    const field = elementOf(event.target);
    if (
      (field?.closest("[data-desktop-palette]") &&
        field.closest("[data-ui-fuzzy-mode='insert']")) ||
      (field?.closest("[data-ui-widget-field]") &&
        field.closest("[data-desktop-keys='own']"))
    )
      return false;
    const dialog = field?.closest("[role='dialog']");
    if (
      dialog &&
      !dialog.querySelector("[data-desktop-modal-keys='own']") &&
      !field?.closest("[data-ui-exclusive-layer],[data-desktop-shortcut-scope='exclusive']")
    )
      return false;
  }
  // Most unmodified keys cannot be browser/OS chords. Avoid filling the
  // shortcut parser cache with arbitrary inserted Unicode text.
  if (isBareKey(event) && !/^f(?:[1-9]|1[0-2])$/.test(key) && !(event.shiftKey && key === "escape"))
    return false;
  const primary = mac ? event.metaKey : event.ctrlKey;
  if (event.ctrlKey && !event.metaKey && !event.altKey && key === "tab") return true;
  if (!mac && event.metaKey) return true;
  if (
    primary &&
    !event.altKey &&
    !event.shiftKey &&
    !((mac && event.ctrlKey) || (!mac && event.metaKey))
  ) {
    if (["c", "v", "x", "a", "z"].includes(key)) return true;
  }
  // Equal/Minus keys can report a shifted symbol or Process under an IME.
  if (
    primary &&
    !event.altKey &&
    (["=", "+", "-", "_"].includes(key) ||
      ["Equal", "Minus", "NumpadAdd", "NumpadSubtract"].includes(event.code))
  )
    return true;
  const stroke = [
    mac && event.ctrlKey ? "Ctrl" : null,
    event.altKey ? "Alt" : null,
    event.shiftKey ? "Shift" : null,
    primary ? "Mod" : null,
    key === " " ? "Space" : key,
  ]
    .filter(Boolean)
    .join("+");
  if (chromeShortcutConflict("browser", stroke, mac) !== null) return true;
  if (mac && !isBareKey(event) && macShortcutConflict("workspace.prefix", stroke) !== null)
    return true;
  return false;
}

/** Shared layout-independent key identity; no second IME classifier. */
export const physicalKey = physicalCommandKey;
export function imeOwnsKey(event: KeyboardEvent): boolean {
  return desktopKeyIntent(event).owner === "ime";
}

export const LEADER_DISARM_EVENT = "cockpit:leader-disarm";
export function dispatchLeaderDisarm(): void {
  globalThis.dispatchEvent?.(new Event(LEADER_DISARM_EVENT));
}

export const SIDEBAR_LEADER_EVENT = "cockpit:sidebar-leader";
export type SidebarLeaderChord =
  | {
      readonly kind:
        | "jump"
        | "recent"
        | "previous"
        | "tabs-group"
        | "rename"
        | "move"
        | "new-folder"
        | "fold-all";
    }
  | { readonly kind: "view"; readonly view: "workspace" | "automations" | "trash" }
  | { readonly kind: "step-tab"; readonly dir: -1 | 1 }
  | { readonly kind: "nth-tab"; readonly index: number };

export function dispatchSidebarLeader(chord: SidebarLeaderChord): boolean {
  return !globalThis.dispatchEvent(
    new CustomEvent(SIDEBAR_LEADER_EVENT, { detail: chord, cancelable: true }),
  );
}

export const STAGE_LEADER_EVENT = "cockpit:stage-leader";
export type StageLeaderChord =
  | "g"
  | "gp"
  | "wo"
  | "wd"
  | "wn"
  | "wm"
  | "wx"
  | "wz"
  | "wp"
  | "wt"
  | "uz"
  | "ut"
  | "wl"
  | "wl1"
  | "wl2"
  | "wl3"
  | "wl4"
  | "wl5";
export function dispatchStageLeader(chord: StageLeaderChord): boolean {
  return !globalThis.dispatchEvent(
    new CustomEvent(STAGE_LEADER_EVENT, { detail: { chord }, cancelable: true }),
  );
}
