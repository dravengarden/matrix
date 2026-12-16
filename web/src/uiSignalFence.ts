// Non-secret origin-local epoch. A tab captures it before recording. Sign-out
// changes the epoch for every existing tab; a new page never adopts old spool
// records just because it later authenticates as the same principal.
import { newUuid } from "./uuid";
import { discardSignal } from "./discardSignal";
import { readDualStorage } from "./storageCompat";

export const SIGNAL_SPOOL_EPOCH_KEY = "matrix:signal-spool-epoch";
export const LEGACY_SIGNAL_SPOOL_EPOCH_KEY = "cowboy:signal-spool-epoch";
export interface SignalPageFence {
  readonly epoch: string | undefined;
  readonly allowLegacy: boolean;
  current(): boolean;
  advance(): string | undefined;
  end(): void;
}

type EpochStorage = Pick<Storage, "getItem" | "setItem">;
export function epochOrder(epoch: string): number | undefined {
  const value = /^([0-9]{1,12}):[A-Za-z0-9-]{1,128}$/.exec(epoch);
  if (!value) return undefined;
  const n = Number(value[1]);
  return Number.isSafeInteger(n) ? n : undefined;
}

export function createSignalPageFence(
  storage: () => EpochStorage | undefined = () => globalThis.localStorage,
): SignalPageFence {
  let epoch: string | undefined;
  let ended = false;
  let advanced = false;
  try {
    const store = storage();
    if (store) {
      const saved = readDualStorage(SIGNAL_SPOOL_EPOCH_KEY, LEGACY_SIGNAL_SPOOL_EPOCH_KEY, store);
      if (saved && epochOrder(saved) !== undefined) {
        epoch = saved;
        if (store.getItem(SIGNAL_SPOOL_EPOCH_KEY) === null) {
          store.setItem(SIGNAL_SPOOL_EPOCH_KEY, saved);
        }
      } else {
        const next = `0:${newUuid()}`;
        store.setItem(SIGNAL_SPOOL_EPOCH_KEY, next);
        if (store.getItem(SIGNAL_SPOOL_EPOCH_KEY) === next) epoch = next;
      }
    }
  } catch (error) {
    // With no shared epoch, the browser uses the bounded memory lane only.
    discardSignal("expected_absence", error);
  }
  const matches = (): boolean => {
    if (!epoch) return true;
    try {
      return readDualStorage(SIGNAL_SPOOL_EPOCH_KEY, LEGACY_SIGNAL_SPOOL_EPOCH_KEY, storage()) === epoch;
    } catch (error) {
      discardSignal("expected_absence", error);
      return false;
    }
  };
  return {
    epoch,
    allowLegacy: epoch !== undefined && epochOrder(epoch) === 0,
    current: () => !ended && matches(),
    advance: () => {
      ended = true;
      if (advanced || !epoch || !matches()) return undefined;
      advanced = true;
      const next = `${(epochOrder(epoch) ?? 0) + 1}:${newUuid()}`;
      try {
        storage()?.setItem(SIGNAL_SPOOL_EPOCH_KEY, next);
      } catch (error) {
        discardSignal("expected_absence", error);
      }
      // Even if localStorage failed at sign-out, the existing bound cache
      // can persist the higher epoch as a tombstone. An older writer refuses it.
      return next;
    },
    end: () => {
      ended = true;
    },
  };
}
