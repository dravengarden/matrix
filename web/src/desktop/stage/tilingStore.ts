import { readDualStorage } from "../../storageCompat";
import {
  createStageStore,
  isRecord,
  type LocalStageStorage,
  stageStorage,
  type StageStore,
  validId,
} from "./deviceLocalStore";

export const TILING_PRESETS = ["1", "1x2", "2x1", "1+2", "2x2"] as const;
export type TilingPreset = (typeof TILING_PRESETS)[number];
export const PANE_SLOTS = [1, 2, 3, 4] as const;
export type PaneSlotId = (typeof PANE_SLOTS)[number];

const PANE_COUNTS: Record<TilingPreset, number> = {
  "1": 1,
  "1x2": 2,
  "2x1": 2,
  "1+2": 3,
  "2x2": 4,
};

/** A displayed session is not permission to write to it. The controller
 * projects writable targets separately, from current session authority. */
export type StageSurface =
  | { readonly kind: "session"; readonly sessionId: string }
  | {
      readonly kind:
        | "plan"
        | "review"
        | "doc"
        | "pinned_doc"
        | "draft"
        | "browser"
        | "call"
        | "tasks"
        | "artifact";
      readonly itemId: string;
      readonly sessionId?: string;
      readonly readingRequest?: number;
      readonly sourceRequest?: number;
      readonly readingMode?: "en" | "bilingual" | "zh";
      readonly line?: number;
    };

export interface WorkPaneTab {
  readonly id: string;
  readonly surface: StageSurface;
}

export interface PaneSlot {
  readonly id: PaneSlotId;
  readonly tabs: readonly WorkPaneTab[];
  readonly activeTabId: string | null;
}

export interface StageChrome {
  readonly sidebar: boolean;
  readonly prompt: boolean;
  readonly topTabs: boolean;
  readonly statusLine: boolean;
}

interface StageLayout {
  readonly preset: TilingPreset;
  /** All four slots survive a smaller preset. No surface/worker is closed by
   * changing the layout or hiding a slot. */
  readonly slots: readonly PaneSlot[];
  readonly focusedPaneId: PaneSlotId;
  readonly zoomedPaneId: PaneSlotId | null;
  readonly columnRatio: number;
  readonly rowRatio: number;
}

interface ShellGeometry {
  readonly chrome: StageChrome;
  readonly zenRestore: StageChrome | null;
  readonly sidebarWidth: number;
  readonly promptWidth: number;
}

/** The live stage combines a workspace's panes with the device's shell. */
export interface TilingState extends StageLayout, ShellGeometry {}

export const STAGE_MIN_WIDTH = 360;
export const SIDEBAR_MIN_WIDTH = 240;
export const PROMPT_MIN_WIDTH = 340;
export const SIDEBAR_DEFAULT_WIDTH = 272;
export const PROMPT_DEFAULT_WIDTH = 400;

const CHROME_VISIBLE: StageChrome = {
  sidebar: true,
  prompt: true,
  topTabs: true,
  statusLine: true,
};
const CHROME_HIDDEN: StageChrome = {
  sidebar: false,
  prompt: false,
  topTabs: false,
  statusLine: false,
};

export function emptyPaneSlot(id: PaneSlotId): PaneSlot {
  return { id, tabs: [], activeTabId: null };
}

function createStageLayout(): StageLayout {
  return {
    preset: "1",
    slots: PANE_SLOTS.map(emptyPaneSlot),
    focusedPaneId: 1,
    zoomedPaneId: null,
    columnRatio: 0.52,
    rowRatio: 0.5,
  };
}

function createShellGeometry(): ShellGeometry {
  return {
    chrome: { ...CHROME_VISIBLE },
    zenRestore: null,
    sidebarWidth: SIDEBAR_DEFAULT_WIDTH,
    promptWidth: PROMPT_DEFAULT_WIDTH,
  };
}

export function createTilingState(): TilingState {
  return { ...createStageLayout(), ...createShellGeometry() };
}

export function visiblePaneSlots(state: TilingState): readonly PaneSlot[] {
  const slots = state.slots.slice(0, PANE_COUNTS[state.preset]);
  return state.zoomedPaneId === null
    ? slots
    : slots.filter((slot) => slot.id === state.zoomedPaneId);
}

export function activePaneSurface(slot: PaneSlot): StageSurface | null {
  return slot.tabs.find((tab) => tab.id === slot.activeTabId)?.surface ?? null;
}

export function setTilingPreset(state: TilingState, preset: TilingPreset): TilingState {
  if (state.preset === preset && state.zoomedPaneId === null) return state;
  const focusedPaneId = state.focusedPaneId <= PANE_COUNTS[preset] ? state.focusedPaneId : 1;
  return { ...state, preset, focusedPaneId, zoomedPaneId: null };
}

export function focusStagePane(state: TilingState, id: PaneSlotId): TilingState {
  if (!visiblePaneSlots(state).some((slot) => slot.id === id) || id === state.focusedPaneId)
    return state;
  return { ...state, focusedPaneId: id };
}

export function togglePaneZoom(state: TilingState): TilingState {
  return { ...state, zoomedPaneId: state.zoomedPaneId === null ? state.focusedPaneId : null };
}

/** Zen is orthogonal to zoom. Exit restores the exact earlier chrome flags. */
export function toggleStageZen(state: TilingState): TilingState {
  return state.zenRestore === null
    ? { ...state, chrome: { ...CHROME_HIDDEN }, zenRestore: state.chrome }
    : { ...state, chrome: state.zenRestore, zenRestore: null };
}

export function setStageChrome(
  state: TilingState,
  part: keyof StageChrome,
  visible: boolean,
): TilingState {
  return state.chrome[part] === visible
    ? state
    : { ...state, chrome: { ...state.chrome, [part]: visible } };
}

function updateSlot(
  state: TilingState,
  id: PaneSlotId,
  reduce: (slot: PaneSlot) => PaneSlot,
): TilingState {
  const slot = state.slots.find((pane) => pane.id === id);
  if (!slot) return state;
  const next = reduce(slot);
  return next === slot
    ? state
    : { ...state, slots: state.slots.map((pane) => (pane === slot ? next : pane)) };
}

/** Local work-tab registration/selection. No call to openSession, no wake. */
export function openPaneTab(state: TilingState, id: PaneSlotId, tab: WorkPaneTab): TilingState {
  return updateSlot(state, id, (slot) => ({
    ...slot,
    activeTabId: tab.id,
    tabs: slot.tabs.some((candidate) => candidate.id === tab.id)
      ? slot.tabs.map((candidate) => (candidate.id === tab.id ? tab : candidate))
      : [...slot.tabs, tab],
  }));
}

export function selectPaneTab(state: TilingState, id: PaneSlotId, tabId: string): TilingState {
  return updateSlot(state, id, (slot) =>
    slot.activeTabId !== tabId && slot.tabs.some((tab) => tab.id === tabId)
      ? { ...slot, activeTabId: tabId }
      : slot,
  );
}

export function closePaneTab(state: TilingState, id: PaneSlotId, tabId: string): TilingState {
  return updateSlot(state, id, (slot) => {
    const index = slot.tabs.findIndex((tab) => tab.id === tabId);
    if (index < 0) return slot;
    const tabs = slot.tabs.filter((tab) => tab.id !== tabId);
    return {
      ...slot,
      tabs,
      activeTabId:
        slot.activeTabId === tabId
          ? (tabs[Math.min(index, tabs.length - 1)]?.id ?? null)
          : slot.activeTabId,
    };
  });
}

/** Swap the contents while slot ids (and their geometry) stay stable. */
export function swapStagePanes(state: TilingState, a: PaneSlotId, b: PaneSlotId): TilingState {
  const left = state.slots.find((pane) => pane.id === a);
  const right = state.slots.find((pane) => pane.id === b);
  if (!left || !right || a === b) return state;
  return {
    ...state,
    slots: state.slots.map((pane) =>
      pane === left ? { ...right, id: a } : pane === right ? { ...left, id: b } : pane,
    ),
  };
}

/** Remove a layout slot rather than the session in it. Compact visible
 * slots; preserve slots hidden by the smaller layout. */
export function closeStagePane(state: TilingState, id: PaneSlotId): TilingState {
  const count = PANE_COUNTS[state.preset];
  if (id > count) return state;
  const remaining = state.slots.slice(0, count).filter((slot) => slot.id !== id);
  const presets: readonly TilingPreset[] = ["1", "1", "1x2", "1+2"];
  const preset = presets[remaining.length] ?? "1";
  const slots = [
    ...remaining.map((slot, index) => ({ ...slot, id: PANE_SLOTS[index]! })),
    emptyPaneSlot(PANE_SLOTS[count - 1]!),
    ...state.slots.slice(count),
  ];
  const focusedPaneId = PANE_SLOTS[Math.min(id - 1, Math.max(0, remaining.length - 1))]!;
  return { ...state, slots, preset, focusedPaneId, zoomedPaneId: null };
}

function positive(value: unknown, fallback: number): number {
  return typeof value === "number" && Number.isFinite(value) && value >= 0 ? value : fallback;
}

function ratio(value: unknown, fallback: number): number {
  return Math.min(0.75, Math.max(0.25, positive(value, fallback)));
}

export function resizeStage(
  state: TilingState,
  patch: Partial<Pick<TilingState, "sidebarWidth" | "promptWidth" | "columnRatio" | "rowRatio">>,
): TilingState {
  return {
    ...state,
    sidebarWidth: positive(patch.sidebarWidth, state.sidebarWidth),
    promptWidth: positive(patch.promptWidth, state.promptWidth),
    columnRatio: ratio(patch.columnRatio, state.columnRatio),
    rowRatio: ratio(patch.rowRatio, state.rowRatio),
  };
}

export interface SidePaneFitInput {
  /** Available inner width excluding splitters/margins, in design px. */
  readonly viewportW: number;
  /** Preferred widths; zero means folded/absent. Never overwrite them with
   * the computed effective widths when the window gets narrower. */
  readonly sidebarW: number;
  readonly promptW: number;
  readonly sidebarMin?: number;
  readonly promptMin?: number;
  readonly stageMin?: number;
  /** Explicit reopen (␣ZS) at this width wins over automatic fold. */
  readonly forceSidebarOpen?: boolean;
}

export interface SidePaneFit {
  readonly sidebarW: number;
  readonly promptW: number;
  readonly stageW: number;
  readonly sidebarAutoFolded: boolean;
}

/** Fit Sidebar and Prompt beside a reserved stage (L82). Auto-fold only if
 * the minima cannot fit. On explicit reopen they share the budget even
 * below the minima. Below 360px total the entire window belongs to stage. */
export function fitSidePanes(input: SidePaneFitInput): SidePaneFit {
  const width = positive(input.viewportW, 0);
  const budget = Math.max(0, width - positive(input.stageMin, STAGE_MIN_WIDTH));
  let sidebarW = positive(input.sidebarW, 0);
  const promptW = positive(input.promptW, 0);
  let floorS = Math.min(sidebarW, positive(input.sidebarMin, SIDEBAR_MIN_WIDTH));
  let floorP = Math.min(promptW, positive(input.promptMin, PROMPT_MIN_WIDTH));
  const sidebarAutoFolded = sidebarW > 0 && !input.forceSidebarOpen && floorS + floorP > budget;
  if (sidebarAutoFolded) {
    sidebarW = 0;
    floorS = 0;
  }
  if (floorS + floorP > budget) {
    const scale = budget / (floorS + floorP);
    floorS *= scale;
    floorP *= scale;
  }
  const growS = sidebarW - floorS;
  const growP = promptW - floorP;
  const scale =
    growS + growP === 0 ? 0 : Math.min(1, Math.max(0, budget - floorS - floorP) / (growS + growP));
  // Round down and clamp the second width against the remaining budget, so
  // rounding cannot take pixels from the Work Stage.
  const side = Math.min(budget, Math.floor(floorS + growS * scale));
  const prompt = Math.min(budget - side, Math.floor(floorP + growP * scale));
  return { sidebarW: side, promptW: prompt, stageW: width - side - prompt, sidebarAutoFolded };
}

function isPaneSlotId(value: unknown): value is PaneSlotId {
  return PANE_SLOTS.some((id) => id === value);
}

function readSurface(value: unknown): StageSurface | null {
  if (!isRecord(value)) return null;
  if (value.kind === "session")
    return validId(value.sessionId) ? { kind: "session", sessionId: value.sessionId } : null;
  const kind = value.kind;
  if (
    (kind === "plan" ||
      kind === "review" ||
      kind === "doc" ||
      kind === "pinned_doc" ||
      kind === "draft" ||
      kind === "browser" ||
      kind === "call" ||
      kind === "tasks" ||
      kind === "artifact") &&
    validId(value.itemId)
  ) {
    return {
      kind,
      itemId: value.itemId,
      ...(validId(value.sessionId) ? { sessionId: value.sessionId } : {}),
      ...(typeof value.sourceRequest === "number" && Number.isSafeInteger(value.sourceRequest) ? { sourceRequest: value.sourceRequest } : {}),
      ...(typeof value.readingRequest === "number" && Number.isSafeInteger(value.readingRequest) ? { readingRequest: value.readingRequest } : {}),
      ...(value.readingMode === "en" || value.readingMode === "bilingual" || value.readingMode === "zh" ? { readingMode: value.readingMode } : {}),
      ...(typeof value.line === "number" && Number.isSafeInteger(value.line) && value.line > 0 ? { line: value.line } : {}),
    };
  }
  return null;
}

function readSlot(id: PaneSlotId, value: unknown): PaneSlot {
  if (!isRecord(value) || !Array.isArray(value.tabs)) return emptyPaneSlot(id);
  const tabs: WorkPaneTab[] = [];
  const seen = new Set<string>();
  for (const candidate of value.tabs) {
    if (!isRecord(candidate) || !validId(candidate.id) || seen.has(candidate.id)) continue;
    const surface = readSurface(candidate.surface);
    if (!surface) continue;
    tabs.push({ id: candidate.id, surface });
    seen.add(candidate.id);
  }
  return {
    id,
    tabs,
    activeTabId:
      validId(value.activeTabId) && seen.has(value.activeTabId) ? value.activeTabId : null,
  };
}

function readChrome(value: unknown): StageChrome | null {
  if (!isRecord(value)) return null;
  const { sidebar, prompt, topTabs, statusLine } = value;
  return typeof sidebar === "boolean" &&
    typeof prompt === "boolean" &&
    typeof topTabs === "boolean" &&
    typeof statusLine === "boolean"
    ? { sidebar, prompt, topTabs, statusLine }
    : null;
}

function decodeStageLayout(raw: unknown): StageLayout {
  const initial = createStageLayout();
  if (!isRecord(raw)) return initial;
  const preset = TILING_PRESETS.find((candidate) => candidate === raw.preset) ?? initial.preset;
  const slots = Array.isArray(raw.slots) ? raw.slots : [];
  const zoomedPaneId =
    isPaneSlotId(raw.zoomedPaneId) && raw.zoomedPaneId <= PANE_COUNTS[preset]
      ? raw.zoomedPaneId
      : null;
  const focusedPaneId =
    isPaneSlotId(raw.focusedPaneId) && raw.focusedPaneId <= PANE_COUNTS[preset]
      ? raw.focusedPaneId
      : 1;
  return {
    preset,
    slots: PANE_SLOTS.map((id) =>
      readSlot(
        id,
        slots.find((slot: unknown) => isRecord(slot) && slot.id === id),
      ),
    ),
    focusedPaneId: zoomedPaneId ?? focusedPaneId,
    zoomedPaneId,
    columnRatio: ratio(raw.columnRatio, initial.columnRatio),
    rowRatio: ratio(raw.rowRatio, initial.rowRatio),
  };
}

function decodeShellGeometry(raw: unknown): ShellGeometry {
  const initial = createShellGeometry();
  if (!isRecord(raw)) return initial;
  return {
    chrome: readChrome(raw.chrome) ?? initial.chrome,
    zenRestore: readChrome(raw.zenRestore),
    sidebarWidth: positive(raw.sidebarWidth, initial.sidebarWidth),
    promptWidth: positive(raw.promptWidth, initial.promptWidth),
  };
}

/** Retain the legacy combined-state decoder for standalone callers. */
export function decodeTilingState(raw: unknown): TilingState {
  return { ...decodeStageLayout(raw), ...decodeShellGeometry(raw) };
}

const SHELL_GEOMETRY_KEY = "matrix.desktop.shellGeometry.v1";
const LEGACY_SHELL_GEOMETRY_KEY = "cowboy.desktop.shellGeometry.v1";

function tilingKey(workspaceId: string): string {
  return `matrix.desktop.tiling.v1:${encodeURIComponent(workspaceId)}`;
}

function legacyTilingKey(workspaceId: string): string {
  return `cowboy.desktop.tiling.v1:${encodeURIComponent(workspaceId)}`;
}

function readStoredDual(
  storage: LocalStageStorage | null,
  canonicalKey: string,
  legacyKey: string,
): string | null {
  return readDualStorage(canonicalKey, legacyKey, storage);
}

function readLegacyShell(storage: LocalStageStorage | null, workspaceId: string) {
  try {
    const raw: unknown = JSON.parse(
      readStoredDual(storage, tilingKey(workspaceId), legacyTilingKey(workspaceId)) ?? "null",
    );
    if (
      isRecord(raw) &&
      ["sidebarWidth", "promptWidth", "chrome", "zenRestore"].some((key) => key in raw)
    )
      return decodeShellGeometry(raw);
  } catch {
    // Like the layout decoder, recover from unusable local snapshots.
  }
  return null;
}

function readPersistedShell(raw: string): ShellGeometry {
  try {
    return decodeShellGeometry(JSON.parse(raw));
  } catch {
    return createShellGeometry();
  }
}

interface SharedShell {
  store: StageStore<ShellGeometry>;
  seed: (workspaceId: string) => void;
}

function createSharedShell(storage: LocalStageStorage | null, firstWorkspace: string): SharedShell {
  let needsSeed = readStoredDual(storage, SHELL_GEOMETRY_KEY, LEGACY_SHELL_GEOMETRY_KEY) === null;
  let seeding = false;
  const initial =
    (needsSeed ? readLegacyShell(storage, firstWorkspace) : null) ?? createShellGeometry();
  const backing = createStageStore(initial, {
    storage,
    key: SHELL_GEOMETRY_KEY,
    legacyKey: LEGACY_SHELL_GEOMETRY_KEY,
    decode: decodeShellGeometry,
  });
  return {
    store: {
      ...backing,
      update: (reduce) => {
        const current = backing.get();
        const next = reduce(current);
        if (next === current) return current;
        // An explicit shell edit also establishes the device preference.
        needsSeed = false;
        return backing.update(() => next);
      },
      subscribe: (listener) => {
        let subscribed = true;
        const off = backing.subscribe(() => {
          if (!seeding) {
            listener();
            return;
          }
          // The first actual workspace can be resolved during render. Its
          // snapshot is already seeded, but notify any boot subscribers
          // outside that render, before the next frame.
          const seeded = backing.get();
          queueMicrotask(() => {
            if (subscribed && backing.get() === seeded) listener();
          });
        });
        return () => {
          subscribed = false;
          off();
        };
      },
    },
    seed: (workspaceId) => {
      // On boot the shell may briefly have no selected workspace. Do not
      // let that placeholder's defaults eat the real workspace's migration.
      if (!needsSeed || workspaceId === "__empty__") return;
      needsSeed = false;
      // A second window may have already migrated while this was booting.
      const saved = readStoredDual(storage, SHELL_GEOMETRY_KEY, LEGACY_SHELL_GEOMETRY_KEY);
      const seed =
        saved !== null
          ? readPersistedShell(saved)
          : workspaceId === firstWorkspace
            ? initial
            : readLegacyShell(storage, workspaceId);
      seeding = true;
      try {
        backing.update((current) => ({ ...(seed ?? current) }));
      } finally {
        seeding = false;
      }
    },
  };
}

// One shared live shell per device storage, including the in-memory fallback
// when localStorage is blocked. Injected stores stay isolated in tests.
const sharedShells = new WeakMap<LocalStageStorage, SharedShell>();
let memoryShell: SharedShell | undefined;

function sharedShell(workspaceId: string, storage: LocalStageStorage | null) {
  let shared = storage ? sharedShells.get(storage) : memoryShell;
  if (!shared) {
    shared = createSharedShell(storage, workspaceId);
    if (storage) sharedShells.set(storage, shared);
    else memoryShell = shared;
  }
  shared.seed(workspaceId);
  return shared.store;
}

function retainProjection<T extends object>(current: T, next: T): T {
  return (Object.keys(next) as (keyof T)[]).every((key) => Object.is(current[key], next[key]))
    ? current
    : next;
}

export interface TilingStore extends StageStore<TilingState> {
  readonly layout: Pick<StageStore<StageLayout>, "get" | "subscribe">;
  readonly shell: Pick<StageStore<ShellGeometry>, "get" | "subscribe">;
}

/** Keep the combined reducer API, but persist only the changed partition.
 * This also covers actions such as reopening Sidebar that restore global
 * chrome and clear only the current workspace's zoom. */
function composeTilingStore(
  layout: StageStore<StageLayout>,
  shell: StageStore<ShellGeometry>,
): TilingStore {
  let layoutSnapshot = layout.get();
  let shellSnapshot = shell.get();
  let snapshot: TilingState = { ...layoutSnapshot, ...shellSnapshot };
  const get = () => {
    const nextLayout = layout.get();
    const nextShell = shell.get();
    if (nextLayout !== layoutSnapshot || nextShell !== shellSnapshot) {
      layoutSnapshot = nextLayout;
      shellSnapshot = nextShell;
      snapshot = { ...layoutSnapshot, ...shellSnapshot };
    }
    return snapshot;
  };
  const listeners = new Set<() => void>();
  let detach: (() => void) | undefined;
  let updating = false;
  const notify = () => {
    if (!updating) for (const listener of listeners) listener();
  };
  return {
    layout,
    shell,
    get,
    update: (reduce) => {
      const previous = get();
      const next = reduce(previous);
      if (next === previous) return previous;
      const { sidebarWidth, promptWidth, chrome, zenRestore, ...panes } = next;
      updating = true;
      try {
        shell.update((current) =>
          retainProjection(current, { sidebarWidth, promptWidth, chrome, zenRestore }),
        );
        layout.update((current) => retainProjection(current, panes));
      } finally {
        updating = false;
      }
      if (get() !== previous) notify();
      return get();
    },
    subscribe: (listener) => {
      // Do not hold shell subscriptions for cached/inactive layouts. Existing
      // combined subscribers receive one notification even for mixed updates.
      if (listeners.size === 0) {
        const offLayout = layout.subscribe(notify);
        const offShell = shell.subscribe(notify);
        detach = () => {
          offLayout();
          offShell();
        };
      }
      listeners.add(listener);
      return () => {
        listeners.delete(listener);
        if (listeners.size === 0) {
          detach?.();
          detach = undefined;
        }
      };
    },
  };
}

/** Each workspace owns its panes, but reads and edits the same shell. */
export function createTilingStore(
  workspaceId: string,
  storage: LocalStageStorage | null = stageStorage(),
): TilingStore {
  if (!validId(workspaceId)) throw new Error("A tiling layout needs an explicit workspace id");
  const shell = sharedShell(workspaceId, storage);
  // If storage could not accept the new key (e.g. quota), do not erase the
  // old saved geometry when a later, smaller layout write does succeed.
  let legacy =
    readStoredDual(storage, SHELL_GEOMETRY_KEY, LEGACY_SHELL_GEOMETRY_KEY) === null
      ? readLegacyShell(storage, workspaceId)
      : null;
  const layout = createStageStore(createStageLayout(), {
    storage,
    key: tilingKey(workspaceId),
    legacyKey: legacyTilingKey(workspaceId),
    decode: decodeStageLayout,
    encode: (state) => {
      if (legacy && readStoredDual(storage, SHELL_GEOMETRY_KEY, LEGACY_SHELL_GEOMETRY_KEY) === null)
        return { ...state, ...legacy };
      legacy = null;
      return state;
    },
  });
  return composeTilingStore(layout, shell);
}
