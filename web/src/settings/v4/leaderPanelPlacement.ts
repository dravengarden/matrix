import { useSyncExternalStore } from "react";
import { readDualStorage, writeDualStorage } from "../../storageCompat";

export const LEADER_PANEL_PLACEMENTS = [
  "bottom-right",
  "bottom-left",
  "bottom-center",
  "top-right",
] as const;
export type LeaderPanelPlacement = (typeof LEADER_PANEL_PLACEMENTS)[number];
const KEY = "matrix:leader-panel-placement";
const LEGACY_KEY = "cowboy:leader-panel-placement";
function read(): LeaderPanelPlacement {
  const value = readDualStorage(KEY, LEGACY_KEY);
  return LEADER_PANEL_PLACEMENTS.find((item) => item === value) ?? "bottom-right";
}
let current = read();
const listeners = new Set<() => void>();
export function setLeaderPanelPlacement(value: LeaderPanelPlacement) {
  current = value;
  writeDualStorage(KEY, value);
  for (const notify of listeners) notify();
}
export function useLeaderPanelPlacement() {
  return useSyncExternalStore(
    (notify) => {
      listeners.add(notify);
      return () => {
        listeners.delete(notify);
      };
    },
    () => current,
    () => current,
  );
}
