import { presentUiResponse } from "@cowboy/app-shell";
import {
  createContext,
  type ReactNode,
  type RefObject,
  useContext,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
  useSyncExternalStore,
} from "react";

export type FocusLayerKind = "modal" | "popup" | "leader";

export interface FocusLayerEntry {
  readonly id: string;
  readonly kind: FocusLayerKind;
  readonly label: string;
  readonly subLabel?: string | undefined;
  readonly mode?: "NORMAL" | "INSERT" | undefined;
  readonly hints?: readonly { readonly keys: string; readonly label: string }[] | undefined;
}

export type FocusLayerPatch = Partial<Omit<FocusLayerEntry, "id">>;
type LayerRecord = {
  entry: FocusLayerEntry;
  order: number;
  explicit: boolean;
  root?: Element | undefined;
};
export interface DomFocusLayer {
  entry: FocusLayerEntry;
  root?: Element | undefined;
}

export const FOCUS_LAYER_ATTRIBUTE = "data-desktop-focus-layer";
export const MODAL_FOCUS_HOST_ATTRIBUTE = "data-desktop-modal-focus-host";
export const STATUS_CLEARANCE_PROPERTY = "--matrix-desktop-status-clearance";
export const STATUS_CLEARANCE = `var(${STATUS_CLEARANCE_PROPERTY}, 0px)`;

/** Placement hosts and their card share one logical layer, not two. */
export const ModalFocusHostContext = createContext<string | null>(null);

const EMPTY: readonly FocusLayerEntry[] = [];

function sameEntry(a: FocusLayerEntry, b: FocusLayerEntry): boolean {
  return (
    a.id === b.id &&
    a.kind === b.kind &&
    a.label === b.label &&
    a.subLabel === b.subLabel &&
    a.mode === b.mode &&
    (a.hints === b.hints ||
      (a.hints !== undefined &&
        b.hints !== undefined &&
        a.hints.length === b.hints.length &&
        a.hints.every(
          (hint, i) => hint.keys === b.hints![i]!.keys && hint.label === b.hints![i]!.label,
        )))
  );
}

/**
 * Ordered presentation layers, independent of native focus trapping. Patches
 * never promote an existing layer. Closing a covered layer cannot disturb
 * whichever layer owns the keys above it.
 */
export class FocusLayerStore {
  private readonly records = new Map<string, LayerRecord>();
  private readonly listeners = new Set<() => void>();
  private stack = EMPTY;
  private sequence = 0;

  constructor(private project?: (layers: readonly FocusLayerEntry[]) => void) {}

  setProjection(project: (layers: readonly FocusLayerEntry[]) => void): void {
    this.project = project;
  }

  readonly snapshot = (): readonly FocusLayerEntry[] => this.stack;
  readonly top = (): FocusLayerEntry | undefined => this.stack.at(-1);
  readonly subscribe = (listener: () => void): (() => void) => {
    this.listeners.add(listener);
    return () => this.listeners.delete(listener);
  };

  reserveOrder(): number {
    return ++this.sequence;
  }

  push(entry: FocusLayerEntry, order?: number): void {
    const previous = this.records.get(entry.id);
    if (previous) {
      previous.explicit = true;
      if (sameEntry(previous.entry, entry)) return;
      previous.entry = entry;
    } else {
      this.records.set(entry.id, { entry, order: order ?? this.reserveOrder(), explicit: true });
    }
    this.publish();
  }

  update(id: string, patch: FocusLayerPatch): void {
    const previous = this.records.get(id);
    if (!previous) return;
    const entry = { ...previous.entry, ...patch };
    if (sameEntry(previous.entry, entry)) return;
    previous.entry = entry;
    this.publish();
  }

  remove(id: string): void {
    if (this.records.delete(id)) this.publish();
  }

  contains(id: string, owner: Element | null): boolean {
    return !!owner && this.records.get(id)?.root?.contains(owner) === true;
  }

  /** Reconcile only DOM-backed membership. A controlled layer can predate its
   * portal or survive a portal move; DOM discovery must never pop or relabel it. */
  syncDom(layers: readonly DomFocusLayer[]): void {
    const seen = new Set(layers.map(({ entry }) => entry.id));
    let rootsChanged = false;
    for (const [id, record] of this.records) {
      if (seen.has(id)) continue;
      if (!record.explicit) this.records.delete(id);
      else if (record.root) {
        record.root = undefined;
        rootsChanged = true;
      }
    }
    for (const { entry, root } of layers) {
      const record = this.records.get(entry.id);
      if (!record) {
        this.records.set(entry.id, { entry, order: this.reserveOrder(), explicit: false, root });
      } else {
        if (!record.explicit && !sameEntry(record.entry, entry)) record.entry = entry;
        if (record.root !== root) {
          record.root = root;
          rootsChanged = true;
        }
      }
    }
    this.publish(rootsChanged);
  }

  private publish(rootsChanged = false): void {
    const ordered = [...this.records.values()].sort((a, b) => a.order - b.order);
    // A legacy parent and its explicitly registered child can appear in the
    // same commit. Parent containment takes precedence over discovery timing.
    for (const record of [...ordered].reverse()) {
      const index = ordered.indexOf(record);
      const firstChild = ordered.findIndex(
        (other, i) =>
          i < index &&
          record.root &&
          other.root &&
          record.root !== other.root &&
          record.root.contains(other.root),
      );
      if (firstChild !== -1) {
        ordered.splice(index, 1);
        ordered.splice(firstChild, 0, record);
      }
    }
    const next = ordered.map(({ entry }) => entry);
    const changed =
      next.length !== this.stack.length || next.some((entry, i) => entry !== this.stack[i]);
    if (changed) this.stack = next;
    this.project?.(this.stack);
    if (changed || rootsChanged) {
      for (const listener of this.listeners) listener();
    }
  }
}

/** The application owns optional DOM discovery. UI primitives share the
 * registry without importing a product controller or observing touch menus. */
export const focusLayerStore = new FocusLayerStore();

let observerFactory: (() => () => void) | undefined;
let observerUsers = 0;
let stopObserver: (() => void) | undefined;

export function installFocusLayerObserver(start: () => () => void): void {
  observerFactory = start;
  if (observerUsers > 0 && !stopObserver) stopObserver = start();
}

function acquireFocusLayerObservation(): () => void {
  if (++observerUsers === 1) stopObserver = observerFactory?.();
  return () => {
    if (--observerUsers === 0) {
      stopObserver?.();
      stopObserver = undefined;
    }
  };
}

export function useFocusLayerObservation(active: boolean): void {
  useLayoutEffect(() => {
    if (!active) return undefined;
    return acquireFocusLayerObservation();
  }, [active]);
}

/** Reserve the activation order during render (parents render before their
 * children, but layout effects run child-first). Updates do not re-mount the
 * layer, even when a caller supplies new hint arrays on every render. */
export function useFocusLayer(entry: FocusLayerEntry, active: boolean): void {
  const latest = useRef(entry);
  latest.current = entry;
  const id = entry.id;
  const [activation, setActivation] = useState(() =>
    active ? { id, order: focusLayerStore.reserveOrder() } : null,
  );
  if (active ? activation?.id !== id : activation !== null) {
    setActivation(active ? { id, order: focusLayerStore.reserveOrder() } : null);
  }
  useLayoutEffect(() => {
    if (!active || !activation) return;
    focusLayerStore.push(latest.current, activation.order);
    presentUiResponse("overlay");
    const release = acquireFocusLayerObservation();
    return () => {
      focusLayerStore.remove(id);
      release();
    };
  }, [active, activation, id]);
  useLayoutEffect(() => {
    if (active) focusLayerStore.update(id, entry);
  });
}

/** Presentation owners often render the portal before its KeyLayerGate.
 * Read the same top-layer registry directly so a covered card drops its
 * halo without moving or re-registering the layer. */
export function useFocusLayerTop(id: string, active = true): boolean {
  const snapshot = () => {
    const top = focusLayerStore.top();
    return active && (!top || top.id === id);
  };
  return useSyncExternalStore(focusLayerStore.subscribe, snapshot, snapshot);
}

const NATIVE_TEXT_SERVICE_KEYS = new Set([
  "AllCandidates",
  "Alphanumeric",
  "CodeInput",
  "Compose",
  "Convert",
  "Dead",
  "Eisu",
  "FinalMode",
  "GroupFirst",
  "GroupLast",
  "GroupNext",
  "GroupPrevious",
  "Hankaku",
  "HangulMode",
  "HanjaMode",
  "Hiragana",
  "HiraganaKatakana",
  "JunjaMode",
  "KanaMode",
  "KanjiMode",
  "Katakana",
  "ModeChange",
  "NextCandidate",
  "NonConvert",
  "PreviousCandidate",
  "Process",
  "Romaji",
  "SingleCandidate",
  "Unidentified",
  "Zenkaku",
  "ZenkakuHankaku",
]);

// Some WebKit IMEs clear `isComposing` before dispatching the keydown that
// accepts a candidate. They retain either the legacy 229 keyCode or a native
// text-service key such as `Process`, so all three signals belong to the IME.
function isImeKeyEvent(event: Pick<KeyboardEvent, "isComposing" | "key" | "keyCode">): boolean {
  return event.isComposing || event.keyCode === 229 || NATIVE_TEXT_SERVICE_KEYS.has(event.key);
}

/**
 * Key scope (requirements L70): a region's own keys only work while that
 * region holds focus, so their keycaps render `inactive` whenever it does not.
 * Provided by every `FocusFrame`; read by `Keycap`.
 *
 * Scope is a property of the binding, not of its glyphs: `⇧J`, `⌃D`, `⌘B`,
 * `⌘⇧.` and `⌘↵` in a pane are as region-bound as `j` or `Esc`. Only two
 * kinds of keys are global within the live layer and ignore region focus:
 *
 * - leader slots (`␣…`), which the leader routes from any focus;
 * - the app-global direct chords declared in `GLOBAL_CHORDS` (FOCUS.md
 *   "Direct chords" and the workspace prefix).
 *
 * Anything else that is global must say so at the call site
 * (`<Keycap scope="global">`, `ChromeAction scope="global"`).
 */
const KeyScopeContext = createContext<{ focused: boolean } | null>(null);

/** A local gate can narrow its own layer's keys. A new overlay ID resets
 * that gate, so a nested popup is never disabled by its covered parent. */
interface LayerGate {
  readonly layerId: string | null;
  readonly live: boolean;
  /** The status bar's hints project the top layer without joining its DOM. */
  readonly reference?: boolean | undefined;
}

const KeyLayerLiveContext = createContext<LayerGate>({ layerId: null, live: true });

export function KeyLayerGate({
  live,
  layerId,
  reference,
  children,
}: {
  live: boolean;
  layerId?: string | undefined;
  reference?: boolean | undefined;
  children: ReactNode;
}): React.JSX.Element {
  const outer = useContext(KeyLayerLiveContext);
  const value = useMemo(
    () =>
      layerId === undefined ? { ...outer, live: outer.live && live } : { layerId, live, reference },
    [outer, layerId, live, reference],
  );
  return <KeyLayerLiveContext.Provider value={value}>{children}</KeyLayerLiveContext.Provider>;
}

export type KeyLayerAccess =
  | "workspace"
  | "layer"
  | "implicit"
  | "reference"
  | "leader-slot"
  | "covered";

function accessForLayer(
  top: FocusLayerEntry | undefined,
  gate: LayerGate,
  owns: (id: string) => boolean,
): KeyLayerAccess {
  if (!top) return gate.live && !gate.reference ? "workspace" : "covered";
  if (gate.layerId === top.id) {
    return gate.live ? (gate.reference ? "reference" : "layer") : "covered";
  }
  // A legacy MUI/ChoiceMenu portal inherits the trigger's React context,
  // not its own. The observed layer's DOM root acts as its implicit gate.
  if (!gate.reference && owns(top.id)) return "implicit";
  return "covered";
}

export function keyLayerAccess(
  stack: readonly FocusLayerEntry[],
  gate: LayerGate,
  owns: (id: string) => boolean,
  leaderSlot = false,
): KeyLayerAccess {
  const top = stack.at(-1);
  const access = accessForLayer(top, gate, owns);
  if (
    access === "covered" &&
    leaderSlot &&
    top?.kind === "leader" &&
    accessForLayer(stack.at(-2), gate, owns) !== "covered"
  ) {
    // The leader routes its reachable global slots on the surface below
    // it. This exception belongs to keycaps, not general region liveness.
    return "leader-slot";
  }
  return access;
}

export function useKeyLayerAccess(
  owner?: RefObject<HTMLElement | null>,
  leaderSlot = false,
): KeyLayerAccess {
  const gate = useContext(KeyLayerLiveContext);
  const snapshot = (): KeyLayerAccess =>
    keyLayerAccess(
      focusLayerStore.snapshot(),
      gate,
      (id) => focusLayerStore.contains(id, owner?.current ?? null),
      leaderSlot,
    );
  // Subscribe to the small access value, not the full stack. A title or
  // mode change in a modal should not re-render every workspace keycap.
  return useSyncExternalStore(focusLayerStore.subscribe, snapshot, snapshot);
}

/** False on every surface below the top layer, including the workspace. */
export function useKeyLayerLive(owner?: RefObject<HTMLElement | null>): boolean {
  return useKeyLayerAccess(owner) !== "covered";
}

export function KeyScope({
  focused,
  children,
}: {
  focused: boolean;
  children: ReactNode;
}): React.JSX.Element {
  // Shared values: a parent render must not re-render every keycap below.
  return (
    <KeyScopeContext.Provider value={focused ? FOCUSED : UNFOCUSED}>
      {children}
    </KeyScopeContext.Provider>
  );
}

/**
 * The focus of the nearest region; `null` outside any. Inside a covered
 * layer every region reads unfocused, whatever its own KeyScope says.
 */
export function useKeyScope(): { focused: boolean } | null {
  return useKeyScopeForLayer(useKeyLayerAccess());
}

export function useKeyScopeForLayer(access: KeyLayerAccess): { focused: boolean } | null {
  const scope = useContext(KeyScopeContext);
  if (access === "covered") return UNFOCUSED;
  // An implicit portal gate must not inherit the focus of its launcher.
  if (access === "implicit") return FOCUSED;
  return scope;
}

const UNFOCUSED = { focused: false } as const;
const FOCUSED = { focused: true } as const;

/**
 * A plain `Esc` press a layer or field may consume (L72/L82): no modifier (so
 * the app-global `⌘⇧Esc` and OS chords pass through), not an auto-repeat (a
 * held `Esc` never closes a stack of modals), and not an IME candidate key.
 */
export function isBareEscape(
  event: Pick<
    KeyboardEvent,
    "key" | "metaKey" | "ctrlKey" | "altKey" | "shiftKey" | "repeat" | "isComposing" | "keyCode"
  >,
): boolean {
  return (
    event.key === "Escape" &&
    !event.metaKey &&
    !event.ctrlKey &&
    !event.altKey &&
    !event.shiftKey &&
    !event.repeat &&
    !isImeKeyEvent(event)
  );
}

/** Where a binding fires: from any focus, or only while its region has focus. */
export type KeyScopeKind = "global" | "region";

/**
 * App-global direct chords ignore pane focus, but yield to exclusive layers.
 * Keep in sync with FOCUS.md ("Direct chords", workspace prefix, jump
 * list): `Mod+K` / `Alt+K` prefix, `Mod+.` stop from anywhere, `Mod+Shift+P`
 * palette, `Mod+/` help, `Ctrl-O` / `Ctrl-I` jump back / forward, and
 * `Mod+Shift+Esc` to release a captured browser.
 */
export const GLOBAL_CHORDS: ReadonlySet<string> = new Set([
  "⌘K",
  "⌥K",
  "⌘.",
  "⌘⇧P",
  "⌘/",
  // Jumplist back / forward (L78/L81; ⌃O is Chrome's Open File).
  "⌃-",
  "⌃⇧-",
  // …and their Windows/Linux form (Chrome zooms on Ctrl+-).
  "⌥-",
  "⌥⇧-",
  "⌘⇧Esc",
]);

/**
 * Global keys ignore region focus within the live layer; other keys belong
 * to their region.
 * An explicit `scope` always wins over the glyph-based default.
 */
export function isGlobalKey(keys: string, scope?: KeyScopeKind): boolean {
  if (scope !== undefined) return scope === "global";
  const k = keys.trim();
  if (k.startsWith("␣")) return true;
  return GLOBAL_CHORDS.has(k.toUpperCase().replace("ESC", "Esc"));
}

/**
 * The one marker every popup / overlay primitive sets on its root while open
 * (`ModalLayer`, `Overlay` dialogs, `ChoiceMenu` popups, `TabStrip` menus): the
 * layer owns the keyboard, so page-level key handlers must stand down for any
 * key whose target is outside it (L72/L74, FOCUS.md "nothing leaking behind
 * modals/popovers"). App key routing keys on this selector, never on a list
 * of component names.
 */
export const EXCLUSIVE_LAYER_ATTRIBUTE = "data-ui-exclusive-layer";
export const EXCLUSIVE_LAYER_SELECTOR = `[${EXCLUSIVE_LAYER_ATTRIBUTE}]`;
