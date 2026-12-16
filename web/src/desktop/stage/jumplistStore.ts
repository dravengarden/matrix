import { isMac } from "../../platform";
import {
  createStageStore,
  isRecord,
  type LocalStageStorage,
  stageStorage,
  type StageStore,
  validId,
} from "./deviceLocalStore";
import { PANE_SLOTS, type PaneSlotId } from "./tilingStore";

export const JUMPLIST_LIMIT = 60;
export const JUMPLIST_SHORTCUTS = (mac = isMac) =>
  ({
    back: mac ? "Ctrl+-" : "Alt+-",
    forward: mac ? "Ctrl+Shift+-" : "Alt+Shift+-",
  }) as const;

export function jumplistDirection(
  event: Pick<KeyboardEvent, "code" | "key" | "ctrlKey" | "metaKey" | "altKey" | "shiftKey">,
  mac = isMac,
): -1 | 1 | null {
  const chord = mac
    ? event.ctrlKey && !event.metaKey && !event.altKey
    : event.altKey && !event.ctrlKey && !event.metaKey;
  if (!chord || (event.code !== "Minus" && event.key !== "-" && event.key !== "_")) return null;
  return event.shiftKey ? 1 : -1;
}

/** itemId identifies the open item even for a standalone document. Scroll
 * offsets are signed: a column-reverse transcript can have negative scroll. */
export interface JumpLocation {
  readonly sessionId: string | null;
  readonly paneId: PaneSlotId | null;
  readonly scrollTop: number;
  readonly itemId: string | null;
}

interface ArmedReturn {
  readonly requestKey: string;
  readonly destinationSessionId: string;
  readonly origin: JumpLocation;
}

export interface JumplistState {
  readonly back: readonly JumpLocation[];
  readonly forward: readonly JumpLocation[];
  readonly autoReturn: ArmedReturn | null;
}

export const EMPTY_JUMPLIST: JumplistState = { back: [], forward: [], autoReturn: null };

function equalLocation(a: JumpLocation, b: JumpLocation): boolean {
  return (
    a.sessionId === b.sessionId &&
    a.paneId === b.paneId &&
    a.itemId === b.itemId &&
    a.scrollTop === b.scrollTop
  );
}

function append(stack: readonly JumpLocation[], location: JumpLocation): readonly JumpLocation[] {
  const last = stack.at(-1);
  return last && equalLocation(last, location)
    ? stack
    : [...stack, { ...location }].slice(-JUMPLIST_LIMIT);
}

/** Called before a jump, not on every focus or scroll event. A new branch of
 * navigation discards forward history and cancels any automatic return. */
export function pushJump(state: JumplistState, origin: JumpLocation): JumplistState {
  return { back: append(state.back, origin), forward: [], autoReturn: null };
}

export function cancelAutoReturn(state: JumplistState): JumplistState {
  return state.autoReturn === null ? state : { ...state, autoReturn: null };
}

export interface JumpResult {
  readonly state: JumplistState;
  readonly location: JumpLocation | null;
}

function stepJump(
  state: JumplistState,
  current: JumpLocation,
  from: "back" | "forward",
  available: (location: JumpLocation) => boolean,
): JumpResult {
  const to = from === "back" ? "forward" : "back";
  const stack = [...state[from]];
  let location = stack.pop();
  while (location && (equalLocation(location, current) || !available(location)))
    location = stack.pop();
  if (!location) return { state: { ...state, [from]: stack, autoReturn: null }, location: null };
  return {
    state: { ...state, [from]: stack, [to]: append(state[to], current), autoReturn: null },
    location,
  };
}

export function jumpBack(
  state: JumplistState,
  current: JumpLocation,
  available: (location: JumpLocation) => boolean = () => true,
): JumpResult {
  return stepJump(state, current, "back", available);
}

export function jumpForward(
  state: JumplistState,
  current: JumpLocation,
  available: (location: JumpLocation) => boolean = () => true,
): JumpResult {
  return stepJump(state, current, "forward", available);
}

/** Begin an attention jump. Only the confirmed answer to this exact request
 * from the visited session can return; manual navigation must cancel it. */
export function armAutoReturn(
  state: JumplistState,
  origin: JumpLocation,
  requestKey: string,
  destinationSessionId: string,
): JumplistState {
  if (!validId(requestKey) || !validId(destinationSessionId)) return state;
  return {
    ...pushJump(state, origin),
    autoReturn: { requestKey, destinationSessionId, origin: { ...origin } },
  };
}

export function completeAutoReturn(
  state: JumplistState,
  current: JumpLocation,
  requestKey: string,
  stay = false,
): JumpResult {
  const armed = state.autoReturn;
  if (!armed || armed.requestKey !== requestKey) return { state, location: null };
  const cleared = cancelAutoReturn(state);
  if (stay || current.sessionId !== armed.destinationSessionId)
    return { state: cleared, location: null };
  // Restore the exact saved origin, never an unrelated earlier entry
  // (e.g. if the approval was in the same pane/location).
  const last = cleared.back.at(-1);
  if (!last || !equalLocation(last, armed.origin)) return { state: cleared, location: null };
  const back = cleared.back.slice(0, -1);
  if (equalLocation(armed.origin, current)) return { state: { ...cleared, back }, location: null };
  return {
    state: { ...cleared, back, forward: append(cleared.forward, current) },
    location: { ...armed.origin },
  };
}

function decodeLocation(value: unknown): JumpLocation | null {
  if (!isRecord(value)) return null;
  const sessionId = validId(value.sessionId) ? value.sessionId : null;
  const itemId = validId(value.itemId) ? value.itemId : null;
  if (sessionId === null && itemId === null) return null;
  return {
    sessionId,
    paneId: PANE_SLOTS.find((id) => id === value.paneId) ?? null,
    scrollTop:
      typeof value.scrollTop === "number" && Number.isFinite(value.scrollTop) ? value.scrollTop : 0,
    itemId,
  };
}

function decodeStack(value: unknown): JumpLocation[] {
  if (!Array.isArray(value)) return [];
  return value
    .flatMap((entry: unknown) => {
      const location = decodeLocation(entry);
      return location ? [location] : [];
    })
    .slice(-JUMPLIST_LIMIT);
}

export function decodeJumplist(raw: unknown): JumplistState {
  if (!isRecord(raw)) return EMPTY_JUMPLIST;
  return { back: decodeStack(raw.back), forward: decodeStack(raw.forward), autoReturn: null };
}

export function createJumplistStore(
  storage: LocalStageStorage | null = stageStorage(),
): StageStore<JumplistState> {
  return createStageStore(EMPTY_JUMPLIST, {
    key: "matrix.desktop.jumplist.v1",
    legacyKey: "cowboy.desktop.jumplist.v1",
    storage,
    decode: decodeJumplist,
    // An in-flight return belongs to this mounted window, never a reload.
    encode: ({ back, forward }) => ({ back, forward }),
  });
}
