import type { BrowserStateEvent } from "../machineBrowser/api";
import { reopensByItself } from "../machineBrowser/browserModel";

export function resumeHiddenStandalone(state: BrowserStateEvent | null) {
  if (state?.state === "detached") return "attach";
  if (state?.state === "hibernated" && reopensByItself(state.reason)) return "open";
  return "stop";
}
