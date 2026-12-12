import { useState } from "react";
import { PREFERRED_SCALE } from "./api";
import { type ViewerControls, chromeState, controlsFor } from "./browserChrome";
import type { BrowserModel } from "./browserModel";
import type { BrowserMenuItem } from "./MachineBrowserToolbar";

/** The per-viewer chrome state: viewer controls bound to the
 * shown browser and the keyboard. New incarnations always run at
 * `PREFERRED_SCALE`; only an older one at another scale offers a restart. */
export function useBrowserChrome(account: string, model: BrowserModel) {
  const [published, setPublished] = useState<ViewerControls | undefined>(undefined);
  const [keyboardOpen, setKeyboardOpen] = useState(false);
  const controls = controlsFor(published, account, model);
  return {
    controls,
    chrome: chromeState(model, controls !== undefined, PREFERRED_SCALE),
    keyboardOpen: controls !== undefined && keyboardOpen,
    setPublished,
    setKeyboardOpen,
  };
}

export function clipboardMenuItems(
  held: number,
  canPaste: boolean,
  onPaste: () => void,
  onClipboard: () => void,
): BrowserMenuItem[] {
  return [
    {
      key: "paste",
      label: "Paste from this device…",
      group: true,
      disabled: !canPaste,
      onSelect: onPaste,
    },
    {
      key: "copy",
      label: held === 0 ? "Remote clipboard…" : `Remote clipboard (${String(held)})…`,
      onSelect: onClipboard,
    },
  ];
}
