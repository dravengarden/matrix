import { useSyncExternalStore } from "react";
import { readDualStorage, writeDualStorage } from "../../storageCompat";
import { createStageStore, stageStorage } from "../stage/deviceLocalStore";

export type AttentionReturn = "return" | "stay";
export const ATTENTION_RETURN_OPTIONS = [
  { id: "return", label: "Return" },
  { id: "stay", label: "Stay" },
] as const;

const RETURN_KEY = "matrix:attention-return";
const LEGACY_RETURN_KEY = "cowboy:attention-return";

function initialReturn(): AttentionReturn {
  return readDualStorage(RETURN_KEY, LEGACY_RETURN_KEY, stageStorage()) === "stay"
    ? "stay"
    : "return";
}

const preference = createStageStore<AttentionReturn>(initialReturn());

export const getAttentionReturn = preference.get;

/** Device-local Editor & Keys preference. Works without localStorage too. */
export function setAttentionReturn(value: AttentionReturn): void {
  preference.update(() => value);
  writeDualStorage(RETURN_KEY, value, stageStorage());
}

export function useAttentionReturn(): AttentionReturn {
  return useSyncExternalStore(preference.subscribe, preference.get, preference.get);
}
