import { persisted, useStore } from "@cowboy/state-store";
import { createDualKeyStorage } from "./storageCompat";

const composerDebug = persisted("matrix:debug", false, {
  ...createDualKeyStorage("matrix:debug", "cowboy:debug"),
  serialize: (on) => (on ? "1" : "0"),
  deserialize: (s) => s === "1",
});

export function useComposerDebugSetting(): boolean {
  return useStore(composerDebug);
}

export function getComposerDebugSetting(): boolean {
  return composerDebug.get();
}

export function setComposerDebugSetting(on: boolean): void {
  composerDebug.set(on);
}
