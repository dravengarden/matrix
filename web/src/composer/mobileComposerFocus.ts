// The last press or key went into a text field. An answer that comes later must
// not take the field from a person who has gone on writing.
let inField = false;
const isField = (target: unknown): boolean =>
  target instanceof Element && target.closest("textarea, input, [contenteditable='true']") !== null;
if (typeof document !== "undefined") {
  document.addEventListener("pointerdown", (event) => { inField = isField(event.target); }, true);
  document.addEventListener("keydown", (event) => {
    // This key sends the text and ends the writing.
    inField = isField(event.target) && !(event.key === "Enter" && (event.metaKey || event.ctrlKey));
  }, true);
}

export function personWritesOn(): boolean {
  return inField;
}

/** A text field has the focus and the person is writing in it. Code that runs
 *  after an answer must not move the focus then. */
export function writingHoldsFocus(): boolean {
  return inField && isField(document.activeElement);
}

/** For code that runs after an answer or on a later paint. */
export function endMobileWriting(): void {
  if (inField) return;
  dismissMobileSoftwareKeyboard();
  releaseMobileComposerFocus();
}

/**
 * End the active Mobile composer editing session without touching unrelated
 * inputs. iOS keeps the software keyboard open while the focused native
 * textarea/contenteditable survives, so delivery and full-cover configuration
 * actions must explicitly release that one focus owner.
 */
export function releaseMobileComposerFocus(): boolean {
  const active = document.activeElement;
  if (!(active instanceof HTMLElement)) return false;
  if (active.closest("[data-mobile-focus-composer='true']") === null) {
    return false;
  }

  // Opening the full-cover toolbar settings is a transition out of the whole
  // composer focus region, not merely out of its text node. By click time iOS
  // may already have moved document.activeElement from the editor to the Tune
  // button. Blur whichever focus owner remains so the sheet starts from a clean
  // boundary. The card itself promotes only from editor-area focus; utility
  // focus must never leave behind an expanded inert canvas.
  active.blur();
  return true;
}

/** End any text-entry focus owned by a confirmed Mobile delivery flow. */
export function dismissMobileSoftwareKeyboard(): boolean {
  const active = document.activeElement;
  if (!(active instanceof HTMLElement)) return false;
  if (
    active.tagName !== "INPUT" &&
    active.tagName !== "TEXTAREA" &&
    !active.isContentEditable &&
    active.closest(".cm-content") === null
  ) {
    return false;
  }
  active.blur();
  return true;
}

/**
 * Distinguish a real software-keyboard dismissal from the short interval
 * between editor focus and iOS publishing its first visualViewport resize.
 */
export function didMobileSoftwareKeyboardClose(
  wasOpen: boolean,
  isOpen: boolean,
): boolean {
  return wasOpen && !isOpen;
}

/**
 * Keep a pending-message editor mounted through WebKit's keyboard-geometry
 * settle window. iOS can briefly publish a closed visual viewport while it is
 * promoting a long press into the native Paste/Select menu; unmounting the
 * textarea in that frame cancels the menu.
 */
export const mobilePendingKeyboardCloseSettleMs = 550;

/** A context reset blocks stale WebKit focus restoration from re-promoting UI. */
export function shouldPresentMobileKeyboardSurface(
  keyboardOpen: boolean,
  resetBlocked: boolean,
  dismissed = isMobileKeyboardDismissed(),
): boolean {
  return keyboardOpen && !resetBlocked && !dismissed;
}

/** User hid the software keyboard. Keep the writing chrome collapsed until
 *  they tap the editor again — iOS can leave the textarea focused after a
 *  swipe-down or a preventDefault accessory tap. */
let mobileKeyboardDismissed = false;

export function noteMobileKeyboardDismissed(): void {
  inField = false;
  mobileKeyboardDismissed = true;
}

export function clearMobileKeyboardDismissed(): void {
  mobileKeyboardDismissed = false;
}

export function isMobileKeyboardDismissed(): boolean {
  return mobileKeyboardDismissed;
}

/**
 * Release first-responder when a Mobile spatial swipe is claimed or the
 * product pager settles onto Code. The software keyboard is a viewport
 * overlay and does not travel with `translate3d`, so leaving it up covers
 * Sessions and Code. Call after the first tracking transform so this
 * frame still writes `translate3d` first; keep the blur inside the same
 * `touchmove` so iOS treats it as the originating gesture.
 */
export function dismissMobileSoftwareKeyboardForSwipe(): boolean {
  noteMobileKeyboardDismissed();
  const dismissed = dismissMobileSoftwareKeyboard();
  const released = releaseMobileComposerFocus();
  return dismissed || released;
}

/** Compact ↔ fullscreen remounts the editor. A one-frame visualViewport
 *  close must not blur the surviving first-responder. */
let mobileEditorFocusTransferUntil = 0;

export function beginMobileEditorFocusTransfer(): void {
  mobileEditorFocusTransferUntil = Date.now() + 800;
}

export function isMobileEditorFocusTransferPending(): boolean {
  return Date.now() < mobileEditorFocusTransferUntil;
}
