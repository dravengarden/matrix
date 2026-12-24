import { styleMutationAffectsLayer } from "./commands/desktopLayerState";
import { useSyncExternalStore } from "react";
import {
  type DomFocusLayer,
  type FocusLayerEntry,
  type FocusLayerKind,
  type FocusLayerPatch,
  FocusLayerStore,
  focusLayerStore,
  FOCUS_LAYER_ATTRIBUTE,
  installFocusLayerObserver,
  MODAL_FOCUS_HOST_ATTRIBUTE,
  useFocusLayer,
  useFocusLayerObservation,
} from "../ui/primitives/KeyScope";

// The neutral registry lives below the Desktop/UI boundary. This module
// owns its Desktop projection, DOM discovery and the public Desktop API.
export type DesktopFocusLayerKind = FocusLayerKind;
export type DesktopFocusLayerEntry = FocusLayerEntry;
export {
  FOCUS_LAYER_ATTRIBUTE as DESKTOP_FOCUS_LAYER_ATTRIBUTE,
  MODAL_FOCUS_HOST_ATTRIBUTE as DESKTOP_MODAL_HOST_ATTRIBUTE,
  ModalFocusHostContext as DesktopModalHostContext,
  STATUS_CLEARANCE as DESKTOP_STATUS_CLEARANCE,
  STATUS_CLEARANCE_PROPERTY as DESKTOP_STATUS_CLEARANCE_PROPERTY,
} from "../ui/primitives/KeyScope";

export const DESKTOP_LEADER_FOCUS_ID = "desktop-leader";
export const DESKTOP_STATUS_LINE_HEIGHT = 28;
const TOP_Z_PROPERTY = "--matrix-desktop-layer-top-z";

export function desktopStatusLineZIndex(snackbarZ: number): string {
  return `calc(max(${snackbarZ}, var(${TOP_Z_PROPERTY}, 0)) + 10)`;
}

const LAYER_PAINT_FLOOR = 1400;
const TOP_Z_HEADROOM = 32;

/** The published z-index every tooltip, hint and status line sits above. It is
 * rounded up, because writing an inherited property on `<html>` makes WebKit
 * recalculate the style of the whole document: opening and closing an ordinary
 * layer must leave it alone. */
export function layerTopReserve(top: number): number {
  return LAYER_PAINT_FLOOR +
    TOP_Z_HEADROOM * Math.max(1, Math.ceil((top - LAYER_PAINT_FLOOR) / TOP_Z_HEADROOM));
}

function projectDesktopLayer(
  dataset: DOMStringMap | undefined,
  layers: readonly DesktopFocusLayerEntry[],
): void {
  const kind = layers.at(-1)?.kind ?? "";
  if (dataset && dataset.desktopOverlayActive !== kind) dataset.desktopOverlayActive = kind;
}

const rootDataset = () => globalThis.document?.documentElement.dataset;

/** An isolated registry for tests/fixtures with the same Desktop projection. */
export class DesktopFocusLayerStore extends FocusLayerStore {
  constructor(dataset = rootDataset) {
    super((layers) => projectDesktopLayer(dataset(), layers));
  }
}

focusLayerStore.setProjection((layers) => projectDesktopLayer(rootDataset(), layers));

export function pushDesktopFocusLayer(entry: DesktopFocusLayerEntry): void {
  focusLayerStore.push(entry);
}

export function updateDesktopFocusLayer(id: string, patch: FocusLayerPatch): void {
  focusLayerStore.update(id, patch);
}

export function removeDesktopFocusLayer(id: string): void {
  focusLayerStore.remove(id);
}

export function useDesktopFocusLayer(entry: DesktopFocusLayerEntry, active: boolean): void {
  useFocusLayer(entry, active);
}

export const getDesktopFocusLayerStack = focusLayerStore.snapshot;
export const getTopDesktopFocusLayer = focusLayerStore.top;

export function desktopOverlayLayerActive(): boolean {
  return focusLayerStore.top() !== undefined;
}

const EXPLICIT_SELECTOR = `[${FOCUS_LAYER_ATTRIBUTE}]`;
const HOST_SELECTOR = `[${MODAL_FOCUS_HOST_ATTRIBUTE}]`;
const POPUP_ROOT_SELECTOR =
  ".MuiPopover-root, .MuiAutocomplete-popper, [data-ui-choice-menu-popup]";
const DIALOG_SELECTOR = "[role='dialog'], [role='alertdialog']";
const LEGACY_SELECTOR = [
  POPUP_ROOT_SELECTOR,
  DIALOG_SELECTOR,
  "[role='menu']",
  ".MuiModal-root",
  "[data-ui-exclusive-layer]",
  "[data-ui-confirm-layer]",
  "[data-desktop-exclusive]",
].join(", ");
const LAYER_SELECTOR = [EXPLICIT_SELECTOR, HOST_SELECTOR, LEGACY_SELECTOR].join(", ");
const LEADER_MENU_SELECTOR = "[data-desktop-leader-menu]";

let domId = 0;
const domIds = new WeakMap<Element, string>();

function idFor(element: Element): string {
  const explicit =
    element.getAttribute(FOCUS_LAYER_ATTRIBUTE) ?? element.getAttribute(MODAL_FOCUS_HOST_ATTRIBUTE);
  if (explicit) return explicit;
  let id = domIds.get(element);
  if (!id) {
    id = `legacy-focus-${++domId}`;
    domIds.set(element, id);
  }
  return id;
}

/** Only count the logical surface, not the Popup/Modal paper, list and
 * backdrop separately. A MenuList embedded in a dialog form is a region. */
function layerKind(element: Element): DesktopFocusLayerKind | null {
  if (element.matches(EXPLICIT_SELECTOR) || element.matches(HOST_SELECTOR)) return "modal";
  if (element.matches(POPUP_ROOT_SELECTOR)) return "popup";
  if (element.parentElement?.closest(POPUP_ROOT_SELECTOR)) return null;
  if (element.matches("[role='menu']")) {
    return element.matches(".MuiList-root") && element.closest(DIALOG_SELECTOR) ? null : "popup";
  }
  if (element.matches(DIALOG_SELECTOR)) {
    const host = element.closest(HOST_SELECTOR);
    if (host?.querySelector(DIALOG_SELECTOR) === element) return null;
    return element.matches("[aria-modal='true'], [role='alertdialog']") ? "modal" : "popup";
  }
  // MUI roots and generic exclusive wrappers normally host a semantic
  // surface. Only use the wrapper itself for a bare modal or popup.
  if (element.querySelector(LAYER_SELECTOR)) return null;
  if (
    element.parentElement?.closest(".MuiModal-root, [role='menu']") &&
    !element.matches(".MuiModal-root")
  )
    return null;
  return element.matches(".MuiModal-root, [data-ui-confirm-layer]") ? "modal" : "popup";
}

export function visibleLayer(element: Element): boolean {
  // MUI marks covered dialogs aria-hidden, without closing them. Keep those
  // stack entries so exposing one restores its position rather than pushing it.
  if (!element.isConnected) return false;
  if (element.closest("[hidden], .MuiModal-hidden, [data-ui-overlay-surface='mobile']"))
    return false;
  const inline = (element as HTMLElement).style;
  if (inline?.display === "none" || inline?.visibility === "hidden") return false;
  const style = getComputedStyle(element);
  return (
    style.visibility !== "hidden" &&
    style.display !== "none" &&
    (style.display === "contents" || element.getClientRects().length > 0)
  );
}

function accessibleLayerLabel(element: Element): string | undefined {
  const label =
    element.getAttribute("data-ui-choice-menu-popup") ?? element.getAttribute("aria-label");
  const labelledBy = element.getAttribute("aria-labelledby");
  const text = labelledBy
    ?.split(/\s+/)
    .map((id) => element.ownerDocument.getElementById(id)?.textContent ?? "")
    .join(" ");
  return label?.trim() || text?.trim() || undefined;
}

function domLayerLabel(element: Element, kind: DesktopFocusLayerKind): string {
  if (element.matches("[data-message-jump-popover]")) return "Message jump";
  const child = element.querySelector(`${DIALOG_SELECTOR}, [role='menu'], [role='listbox']`);
  return (
    accessibleLayerLabel(element) ||
    (child && accessibleLayerLabel(child)) ||
    element.querySelector(".MuiDialogTitle-root, h1, h2")?.textContent?.trim() ||
    (kind === "modal" ? "Dialog" : "Menu")
  );
}

function readDomLayers(doc: Document, candidates: readonly Element[]): DomFocusLayer[] {
  const layers = new Map<string, DomFocusLayer>();
  for (const element of candidates) {
    const kind = layerKind(element);
    if (!kind || !visibleLayer(element)) continue;
    const id = idFor(element);
    // An explicitly registered card inside a ModalLayer has the same ID.
    // Keep the host as its owner (the header, card and close chrome).
    if (layers.has(id)) continue;
    layers.set(id, { entry: { id, kind, label: domLayerLabel(element, kind) }, root: element });
  }
  if (doc.documentElement.dataset.desktopLeader === "armed") {
    layers.set(DESKTOP_LEADER_FOCUS_ID, {
      entry: { id: DESKTOP_LEADER_FOCUS_ID, kind: "leader", label: "␣" },
      root: doc.querySelector(LEADER_MENU_SELECTOR) ?? undefined,
    });
  }
  return [...layers.values()];
}

function containsLayer(node: Node): boolean {
  return (
    node instanceof Element &&
    (node.matches(LAYER_SELECTOR + ", " + LEADER_MENU_SELECTOR) ||
      node.querySelector(LAYER_SELECTOR + ", " + LEADER_MENU_SELECTOR) !== null)
  );
}

/** Resolve the actual paint host of a portaled surface. An inline popup
 * (e.g. message jump inside its reader) keeps its pane-local placement. */
function paintHost(root: Element | undefined): HTMLElement | null {
  if (!root) return null;
  const portal = root.closest<HTMLElement>(
    ".MuiModal-root, .MuiPopper-root, .MuiAutocomplete-popper",
  );
  if (portal) return portal;
  for (
    let node = root as HTMLElement | null;
    node && node !== root.ownerDocument.body;
    node = node.parentElement
  ) {
    if (node.matches("[data-desktop-workspace-root]")) break;
    if (node.style.position === "fixed" || getComputedStyle(node).position === "fixed") return node;
  }
  return root.matches(HOST_SELECTOR) ? (root as HTMLElement) : null;
}

interface PaintSlot {
  readonly original: string;
  readonly priority: string;
  readonly floor: number;
  applied?: string | undefined;
}

type StyleWrite = (host: HTMLElement, write: () => void) => void;

function restorePaintSlot(host: HTMLElement, slot: PaintSlot, write: StyleWrite): void {
  // Do not undo a concurrent application style change.
  if (slot.applied === undefined || host.style.zIndex !== slot.applied) return;
  write(host, () => {
    if (slot.original) host.style.setProperty("z-index", slot.original, slot.priority);
    else host.style.removeProperty("z-index");
  });
}

interface PreparedPaintHost {
  readonly host: HTMLElement;
  readonly floor: number;
}

/** MUI Dialog and Popover use different z-index bands; a ChoiceMenu's
 * Popper otherwise sits behind a modal that opened it. The same stack now
 * projects paint order onto independent portal hosts as well. A host shared
 * by nested inline layers takes the highest of their stack slots. */
function layerPaintProjection(doc: Document, write: StyleWrite) {
  const saved = new Map<HTMLElement, PaintSlot>();
  const style = doc.documentElement.style;
  const previousTop = style.getPropertyValue(TOP_Z_PROPERTY);
  // Read all paint hosts and computed z-index values BEFORE focusLayerStore
  // mutates `html.dataset.desktopOverlayActive`, avoiding forced full-document
  // style recalculation between write and read.
  const prepare = (layers: readonly DomFocusLayer[]): Map<string, PreparedPaintHost> => {
    const resolved = new Map<string, PreparedPaintHost>();
    for (const { entry, root } of layers) {
      const host = paintHost(root);
      if (!host) continue;
      const existing = saved.get(host);
      const floor = existing
        ? existing.floor
        : Number.parseInt(host.style.zIndex || getComputedStyle(host).zIndex, 10) || 0;
      resolved.set(entry.id, { host, floor });
    }
    return resolved;
  };
  const sync = (prepared: ReadonlyMap<string, PreparedPaintHost>): void => {
    const hosts = new Set<HTMLElement>();
    for (const entry of focusLayerStore.snapshot()) {
      const info = prepared.get(entry.id);
      if (!info) continue;
      hosts.delete(info.host);
      hosts.add(info.host);
      if (!saved.has(info.host)) {
        saved.set(info.host, {
          original: info.host.style.zIndex,
          priority: info.host.style.getPropertyPriority("z-index"),
          floor: info.floor,
        });
      }
    }
    for (const [host, slot] of saved) {
      if (!hosts.has(host)) {
        restorePaintSlot(host, slot, write);
        saved.delete(host);
      }
    }
    const floor = Math.max(LAYER_PAINT_FLOOR, ...[...saved.values()].map((slot) => slot.floor));
    let z = floor;
    for (const host of hosts) {
      const slot = saved.get(host)!;
      const next = String(++z);
      if (host.style.zIndex !== next) write(host, () => host.style.setProperty("z-index", next));
      slot.applied = next;
    }
    const top = String(layerTopReserve(z));
    if (style.getPropertyValue(TOP_Z_PROPERTY) !== top) {
      write(doc.documentElement, () => style.setProperty(TOP_Z_PROPERTY, top));
    }
  };
  return {
    prepare,
    sync,
    dispose() {
      for (const [host, slot] of saved) restorePaintSlot(host, slot, write);
      if (previousTop) style.setProperty(TOP_Z_PROPERTY, previousTop);
      else style.removeProperty(TOP_Z_PROPERTY);
    },
  };
}

/** Only discard the record for a projection's own style write. Preserve
 * queued application changes, including changes made by synchronous listeners. */
export function projectedStyleWriter(
  observer: Pick<MutationObserver, "takeRecords">,
  pending: MutationRecord[],
): StyleWrite {
  return (host, write) => {
    pending.push(...observer.takeRecords());
    write();
    let own = true;
    for (const record of observer.takeRecords()) {
      if (own && record.target === host && record.attributeName === "style") own = false;
      else pending.push(record);
    }
  };
}

export function relevantLayerMutation(
  doc: Document,
  candidates: readonly Element[],
  record: MutationRecord,
): boolean {
  if (record.type === "childList") {
    // Editor composition spans and streaming prose cannot host Desktop layers.
    if (
      record.target instanceof Element &&
      record.target.closest(".cm-content, [data-transcript-message-body]")
    )
      return false;
    for (const node of record.addedNodes) if (containsLayer(node)) return true;
    for (const node of record.removedNodes) if (containsLayer(node)) return true;
    return false;
  }
  const target = record.target as Element;
  const attribute = record.attributeName;
  if (attribute === "data-desktop-leader") return target === doc.documentElement;
  // Root theme variables and body scroll-lock styles do not change the
  // layer stack. Explicit hidden still needs to propagate to descendants.
  if (
    (target === doc.documentElement || target === doc.body) &&
    (attribute === "class" || attribute === "style")
  )
    return false;
  if (attribute === "style" && record.oldValue !== undefined && !styleMutationAffectsLayer(record))
    return false;
  return (
    target.matches(LAYER_SELECTOR + ", " + LEADER_MENU_SELECTOR) ||
    candidates.includes(target) ||
    ((attribute === "hidden" || attribute === "class" || attribute === "style") &&
      candidates.some((layer) => target.contains(layer)))
  );
}

/** One observer for Desktop, including legacy MUI menus and the router's
 * immediate leader arm (before its delayed which-key panel is mounted).
 * Ignore ordinary transcript/text mutations and observe only layer changes. */
function observeDomLayers(doc: Document): () => void {
  let candidates: Element[] = [];
  const pending: MutationRecord[] = [];
  const observer = new MutationObserver((records) => {
    pending.push(...records);
    while (pending.length) {
      const batch = pending.splice(0);
      if (batch.some((record) => relevantLayerMutation(doc, candidates, record))) sync();
    }
  });
  const paint = layerPaintProjection(doc, projectedStyleWriter(observer, pending));
  const sync = (): void => {
    candidates = [...doc.querySelectorAll(LAYER_SELECTOR)];
    const layers = readDomLayers(doc, candidates);
    const prepared = paint.prepare(layers);
    focusLayerStore.syncDom(layers);
    paint.sync(prepared);
  };
  sync();
  observer.observe(doc.documentElement, {
    subtree: true,
    childList: true,
    attributes: true,
    attributeOldValue: true,
    attributeFilter: [
      FOCUS_LAYER_ATTRIBUTE,
      MODAL_FOCUS_HOST_ATTRIBUTE,
      "data-desktop-leader",
      "data-desktop-leader-menu",
      "data-ui-choice-menu-popup",
      "data-ui-exclusive-layer",
      "data-ui-confirm-layer",
      "data-desktop-exclusive",
      "role",
      "aria-modal",
      "aria-label",
      "aria-labelledby",
      "hidden",
      "class",
      "style",
    ],
  });
  return () => {
    observer.disconnect();
    paint.dispose();
    focusLayerStore.syncDom([]);
  };
}

installFocusLayerObserver(() =>
  globalThis.document?.documentElement && typeof MutationObserver !== "undefined"
    ? observeDomLayers(document)
    : () => undefined,
);

export function useDesktopFocusLayerStack(): readonly DesktopFocusLayerEntry[] {
  useFocusLayerObservation(true);
  return useSyncExternalStore(
    focusLayerStore.subscribe,
    focusLayerStore.snapshot,
    focusLayerStore.snapshot,
  );
}

export function useTopDesktopFocusLayer(): DesktopFocusLayerEntry | undefined {
  useFocusLayerObservation(true);
  return useSyncExternalStore(focusLayerStore.subscribe, focusLayerStore.top, focusLayerStore.top);
}
