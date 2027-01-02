// Controls with no capability bit in the original page. Keep the page intact
// and intercept only the actual action, never a transcript or a settings tab.
export const LATER = "Not available in the new Matrix yet";

export function heldAction(path: readonly EventTarget[], browsers = false): boolean {
  return path.some(
    (el) =>
      el instanceof Element &&
      el.matches(
        'button[aria-label="New Browser"],input[type="file"][aria-label="Automation folder"]' +
          (browsers ? "" : ',button[aria-label^="Open browser for "]'),
      ),
  );
}

/** The page would open a sheet that promises more than this service can do. */
export const removesAccount = (path: readonly EventTarget[]): boolean => path.some(
  (el) => el instanceof Element && el.matches("button") && el.textContent.trim() === "Remove account…");

// The legacy sheet moves kept drafts, pins and sessions before asking to
// trash the folder. Refusing only that final request would leave partial moves.
export function folderTrashConfirmation(path: readonly EventTarget[], keyboard = false): boolean {
  let submit = keyboard;
  for (const element of path) {
    if (!(element instanceof Element)) continue;
    if (element.matches("[data-session-action-primary]") ||
        (element.matches("button") && element.textContent.trim().startsWith("Move folder only to Trash")))
      submit = true;
    if (element.matches('[role="dialog"]'))
      return submit && element.matches(":has([data-delete-folder-item])");
  }
  return false;
}
