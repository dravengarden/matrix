// Controls with no capability bit in the original page. Keep the page intact
// and intercept only the actual action, never a transcript or a settings tab.
export const LATER = "Not available in the new Matrix yet";

export function heldAction(path: readonly EventTarget[]): boolean {
  return path.some((el) => el instanceof Element && el.matches(
    'button[aria-label="New Browser"],button[aria-label^="Open browser for "],input[type="file"][aria-label="Automation folder"]',
  ));
}

export function confirmLeave(title:string, text:string, signal:AbortSignal, ask:(message:string)=>boolean): boolean {
  if (signal.aborted) return false;
  try {
    return ask(title + "\n\n" + text) && !signal.aborted;
  } catch {
    return false;
  }
}
