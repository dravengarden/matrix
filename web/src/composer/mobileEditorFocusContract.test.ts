import { readFile } from "node:fs/promises";
import { test } from "bun:test";
import { assertEquals } from "../../../tools/test-assert.ts";
import {
  beginMobileEditorFocusTransfer,
  didMobileSoftwareKeyboardClose,
  isMobileEditorFocusTransferPending,
  mobilePendingKeyboardCloseSettleMs,
  shouldPresentMobileKeyboardSurface,
} from "./mobileComposerFocus.ts";
import { mobileComposerStackGap } from "../mobileComposerPrimitives.ts";
import {
  readAppSource,
  readComposerSource,
  readComposerTextareaSource,
  readTranscriptSource,
  readComposerEditorSource,
} from "../appSource.test.ts";

const composerSource = await readComposerSource();
const textareaSource = await readComposerTextareaSource();
const appSource = await readAppSource();
const fullscreenComposerSource = await readFile(
  new URL("../FullscreenComposer.tsx", import.meta.url),
  "utf8",
);
const platformEditorSource = await readFile(
  new URL("./PlatformComposerEditor.tsx", import.meta.url),
  "utf8",
);
const accessoryDockSource = await readFile(
  new URL("../MobileComposerAccessoryDock.tsx", import.meta.url),
  "utf8",
);
const formatActionsSource = await readFile(
  new URL("../MobileComposerFormatActions.tsx", import.meta.url),
  "utf8",
);
const editorSource = await readComposerEditorSource();
const composerFocusSource = await readFile(
  new URL("./mobileComposerFocus.ts", import.meta.url),
  "utf8",
);
const codePointerDown = appSource.lastIndexOf("openCodeTap.onPointerDown");
const mobileCodeStart = appSource.lastIndexOf("<IconButton", codePointerDown);
const mobileCodeEnd = appSource.indexOf("</IconButton>", codePointerDown);
const mobileCodeSource = appSource.slice(mobileCodeStart, mobileCodeEnd);

test("spatial swipe latches keyboard dismissal without waiting for settle", () => {
  const helperStart = composerFocusSource.indexOf(
    "export function dismissMobileSoftwareKeyboardForSwipe",
  );
  const helperEnd = composerFocusSource.indexOf(
    "export function beginMobileEditorFocusTransfer",
    helperStart,
  );
  const helper = composerFocusSource.slice(helperStart, helperEnd);
  assertEquals(helperStart >= 0 && helperEnd > helperStart, true);
  assertEquals(helper.includes("noteMobileKeyboardDismissed();"), true);
  assertEquals(helper.includes("dismissMobileSoftwareKeyboard();"), true);
  assertEquals(helper.includes("releaseMobileComposerFocus();"), true);
});

test("mobile composer promotion requires a visible keyboard and real editor focus", () => {
  assertEquals(
    composerSource.includes(
      "\"&[data-mobile-keyboard-open='true']:has([data-mobile-editor-area]:focus-within)\"",
    ),
    true,
  );
  assertEquals(composerSource.includes("data-mobile-keyboard-open={"), true);
  assertEquals(composerSource.includes('"&:has([data-mobile-editor-area]:focus-within)"'), false);
});

test("mobile keyboard keeps the writing material opaque across transient WebKit focus loss", () => {
  assertEquals(
    /"&\[data-mobile-keyboard-open='true'\]":\s*\{\s*\.\.\.mobileFocusedComposerSurfaceSx/.test(
      composerSource,
    ),
    true,
  );
});

test("IME focus loss must not collapse the keyboard-up formatting row", () => {
  assertEquals(
    composerSource.includes(
      "\"&[data-mobile-keyboard-open='true'] [data-mobile-focus-format-row]\"",
    ),
    true,
  );
  assertEquals(
    composerSource.includes(
      "\"&[data-mobile-keyboard-open='true']:has([data-mobile-editor-area]:focus-within) [data-mobile-focus-format-row]\"",
    ),
    false,
  );
});

test("multi-image mobile composers scroll the focused caret above the keyboard", () => {
  assertEquals(composerSource.includes('maxHeight: "min(42dvh, 22rem)"'), true);
  assertEquals(composerSource.includes('touchAction: "pan-y pinch-zoom"'), true);
  assertEquals(
    composerSource.includes("never starts. Do not use -webkit-overflow-scrolling:touch"),
    true,
  );
  assertEquals(composerSource.includes("editorRef.current.revealSelection();"), true);
  assertEquals(composerSource.includes("const timer = globalThis.setTimeout(reveal, 260);"), true);
  assertEquals(editorSource.includes("revealSelection: (): void =>"), true);
  assertEquals(
    editorSource.includes("function revealFocusedSelection(view: EditorView): void"),
    true,
  );
  assertEquals(
    editorSource.includes("EditorView.scrollIntoView(view.state.selection.main.head"),
    true,
  );
  assertEquals(
    editorSource.includes("globalThis.requestAnimationFrame(() => revealFocusedSelection(view));"),
    true,
  );
  assertEquals(editorSource.includes("if (!touchInput || !view.hasFocus) return false;"), true);
  assertEquals(textareaSource.includes("revealSelection: (): void => undefined"), true);
});

test("native fullscreen keyboard spacing follows measured keyboard state", () => {
  assertEquals(fullscreenComposerSource.includes("const keyboardOpen = useKeyboardOpen();"), true);
  assertEquals(
    fullscreenComposerSource.includes(
      'data-mobile-keyboard-open={keyboardOpen ? "true" : undefined}',
    ),
    true,
  );
  assertEquals(
    fullscreenComposerSource.includes(
      "nativeShell\n          ? keyboardOpen\n            ? `${mobileComposerKeyboardGap}px`",
    ),
    true,
  );
  assertEquals(fullscreenComposerSource.includes('"&:focus-within": { pb:'), false);
});

test("mobile session navigation stays tappable after keyboard dismissal", () => {
  assertEquals(
    appSource.includes(
      "[data-mobile-focus-composer='true'][data-mobile-keyboard-open='true']:focus-within) [data-mobile-session-nav='true']",
    ),
    true,
  );
  assertEquals(
    appSource.includes(
      "[data-mobile-focus-composer='true']:focus-within) [data-mobile-session-nav='true']",
    ),
    false,
  );
});

test("mobile Code commits touch taps when Safari drops synthetic click", () => {
  assertEquals(mobileCodeStart >= 0 && mobileCodeEnd > mobileCodeStart, true);
  assertEquals(mobileCodeSource.includes("openCodeTap.onPointerUp"), true);
  assertEquals(mobileCodeSource.includes("openCodeTap.onPointerCancel"), true);
  assertEquals(mobileCodeSource.includes("openCodeTap.onClick"), true);
});

test("mobile Code does not retain synthetic touch hover paint", () => {
  assertEquals(
    mobileCodeSource.includes('event.currentTarget.dataset.touchActivated = "true"'),
    true,
  );
  assertEquals(
    mobileCodeSource.includes(
      "&[data-touch-activated='true']:hover, &[data-touch-activated='true'].Mui-focusVisible",
    ),
    true,
  );
  assertEquals(
    mobileCodeSource.match(/delete event\.currentTarget\.dataset\.touchActivated/g)?.length,
    3,
  );
  assertEquals(mobileCodeSource.includes("&[data-touch-activated='true']:active"), true);
});

test("Machine npm updates survive a swallowed Safari click", () => {
  const updateButtonStart = appSource.indexOf("function MachineNpmUpdateButton");
  const updateButtonEnd = appSource.indexOf("function MachinesContent", updateButtonStart);
  const updateButton = appSource.slice(updateButtonStart, updateButtonEnd);

  assertEquals(updateButtonStart >= 0 && updateButtonEnd > updateButtonStart, true);
  assertEquals(updateButton.includes("useReliableTouchTap<HTMLButtonElement>(onUpdate)"), true);
  assertEquals(updateButton.includes("{...updateTap}"), true);
});

test("mobile recommended presets survive a swallowed Safari click", () => {
  const presetsStart = composerSource.indexOf("function RecommendedRunConfigPresetButton");
  const presetsEnd = composerSource.indexOf(
    "// Unified bottom sheet for touch viewports",
    presetsStart,
  );
  const presets = composerSource.slice(presetsStart, presetsEnd);

  assertEquals(presetsStart >= 0 && presetsEnd > presetsStart, true);
  assertEquals(presets.includes("useReliableTouchTap<HTMLButtonElement>(onActivate)"), true);
  assertEquals(presets.includes("{...activateTap}"), true);
  assertEquals(presets.includes("aria-busy={pending || undefined}"), true);
  assertEquals(composerSource.includes("pending={pendingPresetId === preset.id}"), true);
  assertEquals(presets.includes('touchAction: "manipulation"'), true);
  assertEquals(presets.includes("borderRadius: 1,"), true);
  assertEquals(presets.includes("borderRadius: 2,"), false);
});

test("mobile column and pending ownership cannot fill the viewport without a keyboard", () => {
  assertEquals(/\.\.\.\(desktop &&\s*column && \{/.test(composerSource), true);
  assertEquals(composerSource.includes("...(column && { flex: 1 })"), false);
  assertEquals(composerSource.includes("fill={desktop && column}"), true);
  assertEquals(
    composerSource.includes('maxHeight: mobilePendingKeyboardEditing ? "none" : "40vh"'),
    false,
  );
  assertEquals(
    /\.\.\.\(!desktop\s*&&\s*!mobileFloatingEdit\s*&&\s*\{\s*maxHeight: "30vh",\s*overflowY: visuallyCollapsed \? "hidden" : "auto",/u.test(
      composerSource,
    ),
    true,
  );
});

test("Plan plus Queue or Draft editing cannot promote mobile geometry after keyboard dismissal", () => {
  assertEquals(/\.\.\.\(desktop &&\s*column && \{/.test(composerSource), true);
  assertEquals(composerSource.includes('mobilePendingEditing ? "56vh" : "40vh"'), false);
  assertEquals(composerSource.includes('mobilePendingKeyboardEditing ? "none" : "40vh"'), false);
});

test("native textarea owns a content-sized mobile canvas", () => {
  assertEquals(textareaSource.includes("data-mobile-native-editor"), true);
  assertEquals(composerSource.includes("[data-mobile-native-editor] textarea"), false);
  assertEquals(composerSource.includes("minHeight: mobileComposerIdleEditorMinHeight"), true);
  assertEquals(composerSource.includes("minHeight: MOBILE_COMPOSER_INPUT_EDITOR_MIN_H"), false);
  assertEquals(
    composerSource.includes(
      "data-mobile-editor-area] > *, &:has([data-mobile-editor-area]:focus-within)",
    ),
    false,
  );
  assertEquals(composerSource.includes('"& > *": { flex: 1 }'), false);
  assertEquals(textareaSource.includes('component="textarea"'), true);
  assertEquals(textareaSource.includes("<TextField"), false);
});

test("mobile pending edit stays mounted when the keyboard never reports an open frame", () => {
  assertEquals(
    composerSource.includes("void persistEditRef.current().catch(() => undefined);") &&
      composerSource.includes("700,"),
    true,
  );
  assertEquals(
    composerSource.includes("if (!mobileEditSawKeyboardRef.current) return undefined"),
    false,
  );
  assertEquals(
    /\{!desktop && \(?\s*<Paper/.test(composerSource) &&
      composerSource.includes('display: mobilePendingEditing ? "none" : "flex"'),
    true,
  );
  assertEquals(composerSource.includes("const keyboardBoundEditing = editing && !message.schedule;"), true);
  assertEquals(composerSource.includes("if (keyboardBoundEditing) {"), true);
  assertEquals(composerSource.includes("onClick={hideMobileEditKeyboard}"), true);
  assertEquals(composerSource.includes("const finishMobileEdit = (): void =>"), true);
});

test("mobile pending editor survives the native long-press keyboard settle window", () => {
  assertEquals(mobilePendingKeyboardCloseSettleMs, 550);
  assertEquals(
    composerSource.includes(
      "() => finishMobileEditRef.current(),\n      mobilePendingKeyboardCloseSettleMs,",
    ),
    true,
  );
  assertEquals(
    composerSource.includes("const finishMobileEditRef = useRef(finishMobileEdit);"),
    true,
  );
});

test("fullscreen pending edit distinguishes collapse from keyboard dismissal", () => {
  assertEquals(
    composerSource.includes('submitLabel={touchInput ? "Collapse editor" : "Save changes"}'),
    true,
  );
  assertEquals(
    composerSource.includes("submitIcon={touchInput ? <CloseFullscreen /> : <Check />}"),
    true,
  );
});

test("mobile compact and fullscreen handoffs preserve selection with one focus transfer", () => {
  assertEquals(
    /const selection = editorRef\.current\?\.getSelection\(\);\s*beginMobileEditorFocusTransfer\(\);\s*flushSync\(\(\) => surfaces\.setFullscreen\(true\)\);/.test(
      composerSource,
    ),
    true,
  );
  assertEquals(composerSource.includes("editorRef.current?.focusSelection(selection);"), true);
  assertEquals(composerSource.includes("if (!overlayOpen || touchInput) return undefined;"), true);
  assertEquals(
    composerSource.includes("overlayEditorRef.current?.focusSelection(selection);"),
    true,
  );
});

test("pending-row image paste stages synchronously before encoding", () => {
  const pendingStart = composerSource.indexOf("if (keyboardBoundEditing) {");
  const pendingEnd = composerSource.indexOf("// Secondary actions", pendingStart);
  const pending = composerSource.slice(pendingStart, pendingEnd);

  assertEquals(pending.includes("pendingImageAttachment(file)"), true);
  assertEquals(
    pending.includes("activeEditEditor()?.insertImages(pending, options.selection)"),
    true,
  );
  assertEquals(pending.includes("addEditFiles(files, { preserveFocus: true })"), true);
  assertEquals(pending.includes("!editAttachmentsPending"), true);
});

test("native image and text paste action is shared by every mobile editor surface", () => {
  assertEquals(composerSource.match(/<MobileComposerFormatActions/g)?.length, 2);
  assertEquals(fullscreenComposerSource.includes("<MobileComposerFormatActions"), true);
  assertEquals(
    formatActionsSource.includes(
      "capturedSelectionRef.current ??\n      editorRef.current?.getSelection()",
    ),
    true,
  );
  assertEquals(formatActionsSource.includes("pasteTap.onPointerUp"), true);
  assertEquals(formatActionsSource.includes("createClipboardPort"), true);
  assertEquals(formatActionsSource.includes("clipboardPort.read()"), true);
  assertEquals(formatActionsSource.includes("insertText(contents.text, selection)"), true);
  assertEquals(
    formatActionsSource.includes("event.preventDefault();\n        pasteTap.onClick(event)"),
    true,
  );
  assertEquals(formatActionsSource.includes('reading === "images"'), true);
  assertEquals(
    textareaSource.includes("attachments.some((attachment) => attachment.pending === true)"),
    true,
  );
  assertEquals(
    /event\.preventDefault\(\);\s+onPointerDown\?\.\(event\);/.test(accessoryDockSource),
    true,
  );
  assertEquals(
    accessoryDockSource.match(/if \(preserveEditorFocus\) event\.preventDefault\(\);/g)?.length,
    4,
  );
  assertEquals(
    textareaSource.includes(
      "ta.focus();\n        // The editing command, not a value write: a paste can land while\n        // pinyin is still marked, and a value write kills the keyboard.\n        writeUndoableNativeEdit(ta",
    ),
    true,
  );
});

test("deleting the last inline image transfers CM6 focus to native text", () => {
  assertEquals(
    platformEditorSource.includes(
      "demotionSelectionRef.current = childEditorRef.current?.getSelection()",
    ),
    true,
  );
  assertEquals(
    platformEditorSource.includes(
      "demotionFocusPendingRef.current = childEditorRef.current?.hasFocus()",
    ),
    true,
  );
  assertEquals(
    platformEditorSource.includes("autoFocus={props.autoFocus || focusDemotedEditor}"),
    true,
  );
  assertEquals(platformEditorSource.includes("initialSelection: demotionSelection"), true);
  assertEquals(
    textareaSource.includes("const initialSelectionRef = useRef(initialSelection)"),
    true,
  );
  assertEquals(
    textareaSource.includes("ta.setSelectionRange(\n      Math.min(anchor, head)"),
    true,
  );
});

test("fullscreen keeps view chrome fixed right and send with message actions", () => {
  assertEquals(
    fullscreenComposerSource.includes('title={submitLabel}\n                color="primary"'),
    true,
  );
  assertEquals(accessoryDockSource.includes("data-mobile-composer-primary-actions"), true);
  assertEquals(fullscreenComposerSource.includes("primaryLabel={showCollapse"), true);
  assertEquals(accessoryDockSource.includes("primaryCompanion"), false);
});

test("fullscreen primary action survives a swallowed Safari click", () => {
  const primaryStart = accessoryDockSource.indexOf("aria-label={primaryLabel.toLowerCase()}");
  const primaryEnd = accessoryDockSource.indexOf("</IconButton>", primaryStart);
  const primaryButton = accessoryDockSource.slice(primaryStart, primaryEnd);

  assertEquals(primaryStart >= 0 && primaryEnd > primaryStart, true);
  assertEquals(
    accessoryDockSource.includes("useReliableTouchTap<HTMLButtonElement>(onPrimary)"),
    true,
  );
  assertEquals(
    primaryButton.includes(
      "event.preventDefault();\n                  primaryTap.onPointerDown(event);",
    ),
    true,
  );
  assertEquals(primaryButton.includes("primaryTap.onPointerMove"), true);
  assertEquals(primaryButton.includes("primaryTap.onPointerUp"), true);
  assertEquals(primaryButton.includes("primaryTap.onPointerCancel"), true);
  assertEquals(primaryButton.includes("primaryTap.onClick"), true);
});

test("retired move and schedule surfaces cannot acquire Composer focus", () => {
  assertEquals(composerSource.includes("<DraftMoveSurfaces"), false);
  assertEquals(composerSource.includes("<DraftDestinationPicker"), false);
  assertEquals(composerSource.includes("<ScheduleSheet"), false);
});

test("fullscreen hide keyboard stays expanded and resumes at the document end", () => {
  assertEquals(fullscreenComposerSource.includes("if (showCollapse) onCollapse()"), false);
  assertEquals(fullscreenComposerSource.includes("sawKeyboardRef.current && !keyboardOpen"), true);
  assertEquals(
    fullscreenComposerSource.includes('title={resumeEditing ? "Edit" : "Hide keyboard"}'),
    true,
  );
  assertEquals(
    fullscreenComposerSource.includes("{resumeEditing ? <Edit /> : <KeyboardHide />}"),
    true,
  );
  assertEquals(fullscreenComposerSource.includes("editorRef.current?.focusEnd()"), true);
  assertEquals(fullscreenComposerSource.includes("dismissMobileSoftwareKeyboard()"), true);
  assertEquals(fullscreenComposerSource.includes("noteMobileKeyboardDismissed()"), true);
  const hideClick = fullscreenComposerSource.slice(
    fullscreenComposerSource.indexOf('title={resumeEditing ? "Edit" : "Hide keyboard"}'),
    fullscreenComposerSource.indexOf("primaryLabel={showCollapse"),
  );
  assertEquals(hideClick.includes("onCollapse()"), false);
});

test("every focused mobile editor uses two semantic bars with a fixed keyboard action", () => {
  assertEquals(accessoryDockSource.includes("data-mobile-composer-utility-actions"), true);
  assertEquals(accessoryDockSource.includes("data-mobile-composer-editing-bar"), true);
  assertEquals(accessoryDockSource.includes("data-mobile-composer-fixed-action"), true);
  assertEquals(accessoryDockSource.includes("<MobileComposerEditingBar"), true);
  assertEquals(composerSource.includes("<MobileComposerEditingBar"), true);
  assertEquals(composerSource.includes("data-mobile-keyboard-hide"), false);
  assertEquals(
    fullscreenComposerSource.includes(
      'fixedAction={\n          <MobileComposerAccessoryButton\n            title={resumeEditing ? "Edit" : "Hide keyboard"}',
    ),
    true,
  );
  assertEquals(
    composerSource.includes('primaryLabel="Expand editor"'),
    true,
  );
  assertEquals(formatActionsSource.includes('title="Customize toolbar"'), true);
});

test("expanded mobile rails align while compact overlay stays undivided", () => {
  assertEquals(accessoryDockSource.match(/<MobileComposerFixedActionSlot region=/g)?.length, 2);
  assertEquals(accessoryDockSource.includes("data-mobile-composer-fixed-slot"), true);
  assertEquals(
    accessoryDockSource.includes('data-mobile-composer-primary-actions={region === "primary"'),
    true,
  );
  assertEquals(
    accessoryDockSource.includes(
      'data-mobile-composer-fixed-action={region === "editing" ? "" : undefined}',
    ),
    true,
  );
  assertEquals(accessoryDockSource.includes("px: 0.5"), false);
  assertEquals(accessoryDockSource.includes("borderLeft: overlay ? 0 : 1"), true);
  assertEquals(
    composerSource.includes('<MobileComposerFixedActionSlot region="primary" overlay>'),
    true,
  );
  assertEquals(
    accessoryDockSource.includes('data-mobile-composer-utility-rail={overlay ? "" : undefined}'),
    true,
  );
});

test("fullscreen delivery uses the shared picker and closes after durable ownership", () => {
  assertEquals(
    composerSource.includes("requestDelivery(() => surfaces.setFullscreen(false))"),
    true,
  );
  assertEquals(
    /await confirmation;\s*dismissAfterMobileDelivery\(\);\s*surfaces\.setFullscreen\(false\)/.test(
      composerSource,
    ),
    true,
  );
  assertEquals(
    composerSource.includes("submitAndNotify();\n            surfaces.setFullscreen(false);"),
    false,
  );
});

test("mobile composer keeps one boundary gap across focus transitions", () => {
  assertEquals(mobileComposerStackGap, 4);
  assertEquals(
    composerSource.includes('pt: desktop ? 0 : "var(--mobile-composer-boundary-gap)"'),
    true,
  );
  assertEquals(
    composerSource.includes('rowGap: desktop ? 0 : "var(--mobile-composer-stack-gap)"'),
    true,
  );
  assertEquals(
    composerSource.includes('"--mobile-composer-boundary-gap": `${mobileComposerStackGap}px`'),
    true,
  );
  assertEquals(
    composerSource.includes('"--mobile-composer-stack-gap": `${mobileComposerStackGap}px`'),
    true,
  );
  assertEquals(composerSource.includes('paddingTop: "4px"'), false);
  assertEquals(composerSource.includes('alignItems: "stretch"'), true);
  assertEquals(/"& > \*": \{\s*width: "100%",\s*minWidth: 0,/.test(composerSource), true);
});

test("long touch prompts scroll inside the editor without hiding chrome", () => {
  const actionRowStart = composerSource.indexOf("data-mobile-action-row={");
  const actionRowSource = composerSource.slice(actionRowStart, actionRowStart + 420);

  assertEquals(
    /maxHeight: "100%",\s+display: "flex",\s+flexDirection: "column"/u.test(appSource),
    true,
  );
  assertEquals(
    composerSource.includes(
      "\"&[data-mobile-keyboard-open='true']:has([data-mobile-editor-area]:focus-within) [data-mobile-native-editor] [data-mobile-native-textarea='true']\"",
    ),
    true,
  );
  assertEquals(composerSource.includes('height: "100% !important"'), false);
  assertEquals(textareaSource.includes("nativeTextareaFittedHeight"), true);
  assertEquals(textareaSource.includes("ta.ownerDocument.activeElement === ta"), true);
  assertEquals(textareaSource.includes("nativeTextareaNeedsScroll"), true);
  assertEquals(textareaSource.includes("overflowY: nativeScrollable"), true);
  assertEquals(actionRowStart >= 0, true);
  assertEquals(actionRowSource.includes("flexShrink: 0"), true);
});

test("cleared touch prompts fit the native textarea exactly on blur", () => {
  const exactFitStart = textareaSource.indexOf("const fitNativeTextareaExactly");
  const exactFitEnd = textareaSource.indexOf("const syncNativeScrollable", exactFitStart);
  const exactFitSource = textareaSource.slice(exactFitStart, exactFitEnd);
  const blurStart = textareaSource.indexOf("onBlur={(e): void => {");
  const blurEnd = textareaSource.indexOf("onPaste=", blurStart);
  const blurSource = textareaSource.slice(blurStart, blurEnd);

  assertEquals(exactFitStart >= 0, true);
  assertEquals(exactFitEnd > exactFitStart, true);
  assertEquals(
    exactFitSource.indexOf('ta.style.height = "auto"') < exactFitSource.indexOf("ta.scrollHeight"),
    true,
  );
  assertEquals(blurStart >= 0, true);
  assertEquals(blurEnd > blurStart, true);
  assertEquals(blurSource.includes("fitNativeTextareaExactly(ta)"), true);
  assertEquals(blurSource.includes("syncNativeScrollable(ta)"), true);
});

test("mobile keyboard focus presents one floating composer surface", () => {
  assertEquals(composerSource.includes("data-mobile-composer-clear"), false);
  assertEquals(
    composerSource.indexOf("data-mobile-composer-utility-rail") <
      composerSource.indexOf("<MobileSessionActivityButton"),
    true,
  );
  assertEquals(composerSource.includes("data-mobile-primary-composer"), true);
  assertEquals(
    /> \[data-composer-stack-slot\]:not\(\[data-composer-stack-slot='primary'\]\)":\s*{\s*display: "none"/.test(
      composerSource,
    ),
    true,
  );
  assertEquals(
    /> \[data-composer-stack-slot\]:not\(\[data-composer-stack-slot='pending'\]\)":\s*{\s*display: "none"/.test(
      composerSource,
    ),
    true,
  );
  assertEquals(
    composerSource.includes(
      "const mobileFloatingEdit = !desktop && editingId !== null && keyboardOpen;",
    ),
    true,
  );
  assertEquals(
    composerSource.includes('data-mobile-floating-edit={mobileFloatingEdit ? "true" : undefined}'),
    true,
  );
  assertEquals(
    composerSource.includes(
      "& [data-mobile-pending-row]:not([data-mobile-pending-row-editing='true'])",
    ),
    true,
  );
  assertEquals(
    composerSource.includes('data-mobile-pending-editor={touchInput ? "true" : undefined}'),
    true,
  );
  assertEquals(appSource.includes('data-mobile-composer-shell-material="true"'), true);
  assertEquals(
    /\[data-mobile-composer-shell-material='true'\]":\s*\{\s*opacity: "0 !important"/u.test(
      appSource,
    ),
    true,
  );
  assertEquals(
    composerSource.includes(
      "[data-mobile-primary-composer='true'][data-mobile-keyboard-open='true']:has(",
    ),
    false,
  );
  assertEquals(
    appSource.includes(
      "[data-mobile-focus-composer='true'][data-mobile-keyboard-open='true']:focus-within) [data-mobile-composer-shell-material='true']",
    ),
    true,
  );
  assertEquals(composerSource.match(/\.\.\.mobileFocusedComposerSurfaceSx/g)?.length, 3);
});

test("mobile pending editing retains expansion, attachment and keyboard focus without draft delivery", async () => {
  const pending = await readFile(new URL("../pending/PendingRowEditView.tsx", import.meta.url), "utf8");
  assertEquals(pending.includes('title="Attach file"'), true);
  assertEquals(pending.includes('primaryLabel="Expand editor"'), true);
  assertEquals(pending.includes('onPrimary={expandMobileEdit}'), true);
  assertEquals(pending.includes('primaryIcon={<OpenInFull />}'), true);
  assertEquals(pending.includes('title="Hide keyboard"'), true);
  assertEquals(pending.includes('preserveEditorFocus={false}'), true);
  for (const retired of ["Send draft", "Schedule send", "Reschedule send", "sendDraftFromEdit", "scheduleDraftFromEdit"]) {
    assertEquals(pending.includes(retired), false);
  }
  assertEquals(accessoryDockSource.includes('flex: "0 0 auto"'), true);
});

test("delivery picker dismisses mobile keyboard and restores the captured selection on cancel", () => {
  assertEquals(composerSource.includes("<InterruptDeliveryConfirm"), false);
  assertEquals(composerSource.includes("if (!desktop) dismissMobileSoftwareKeyboard();"), true);
  assertEquals(composerSource.includes("selection: editorRef.current?.getSelection()"), true);
  const close = composerSource.slice(
    composerSource.indexOf("const closeDeliveryPicker ="),
    composerSource.indexOf("const deliverySourceCurrent ="),
  );
  assertEquals(close.includes("flushSync("), true);
  assertEquals(close.includes("focusSelection(source.selection)"), true);
  assertEquals(
    close.indexOf('surfaces.close("delivery")') >= 0 &&
      close.indexOf('surfaces.close("delivery")') < close.indexOf("focusSelection"),
    true,
  );
});

test("mobile keyboard dismissal belongs to the fixed lower editing rail", () => {
  const utilityStart = composerSource.indexOf(
    '<MobileComposerFixedActionSlot region="primary" overlay>',
  );
  const utilityEnd = composerSource.indexOf(
    '<Tooltip title={expanded ? "Collapse editor"',
    utilityStart,
  );
  const actionStart = composerSource.indexOf("data-mobile-action-row={touchInput");
  const editingStart = composerSource.indexOf("data-mobile-focus-format-row\n");
  const actionEnd = composerSource.indexOf("<ComposerToolbarSettings", actionStart);
  const utilityRail = composerSource.slice(utilityStart, utilityEnd);
  const editingRail = composerSource.slice(editingStart, actionStart);
  const actionRow = composerSource.slice(actionStart, actionEnd);

  assertEquals(utilityStart >= 0 && utilityEnd > utilityStart, true);
  assertEquals(editingStart >= 0 && actionStart > editingStart, true);
  assertEquals(actionStart >= 0 && actionEnd > actionStart, true);
  assertEquals(utilityRail.includes('title="Hide keyboard"'), false);
  assertEquals(editingRail.includes("<MobileComposerEditingBar"), true);
  assertEquals(editingRail.includes('title="Hide keyboard"'), true);
  assertEquals(composerSource.includes("preserveEditorFocus={false}"), true);
  assertEquals(accessoryDockSource.includes("preserveEditorFocus = true"), true);
  assertEquals(actionRow.includes('title="Hide keyboard"'), false);
  assertEquals(actionRow.includes("data-mobile-composer-clear"), false);
  assertEquals(actionRow.includes("data-mobile-scrollable-actions"), true);
  assertEquals(actionRow.includes('justifyContent: "flex-start"'), true);
  assertEquals(actionRow.includes("WebkitMaskImage:"), true);
  assertEquals(actionRow.includes('columnGap: "clamp(2px, 1vw, 5px)"'), true);
  assertEquals(actionRow.includes('position: "sticky"'), false);
  assertEquals(actionRow.includes('<Tooltip title="Force push">'), false);
  assertEquals(
    actionRow.indexOf('<Tooltip title="Schedule send">') <
      actionRow.indexOf("<MobileSessionActivityButton"),
    true,
  );
});

test("mobile delivery taps preserve native editor focus until click", () => {
  const sendStart = composerSource.indexOf('aria-label="send"');
  const sendEnd = composerSource.indexOf("</IconButton>", sendStart);
  const sendButton = composerSource.slice(sendStart, sendEnd);

  assertEquals(sendStart >= 0 && sendEnd > sendStart, true);
  assertEquals(
    /event\.preventDefault\(\);\s+sendTap\.onPointerDown\(event\);/.test(sendButton),
    true,
  );
  assertEquals(sendButton.includes("onPointerUp={sendTap.onPointerUp}"), true);
  assertEquals(
    composerSource.includes(
      "// Keep the native textarea as iOS's first responder until the tap/hold is",
    ),
    true,
  );
});

test("mobile send quarantines its compatibility click across action-row reflow", () => {
  const sendTapStart = composerSource.indexOf(
    "const mobileActionClickGuard = useRetargetedTouchClickGuard",
  );
  const sendTapEnd = composerSource.indexOf("const fileInputRef", sendTapStart);
  const sendTap = composerSource.slice(sendTapStart, sendTapEnd);
  const actionRowStart = composerSource.indexOf("data-mobile-action-row={touchInput");
  const actionRowEnd = composerSource.indexOf("<Stack", actionRowStart);
  const actionRow = composerSource.slice(actionRowStart, actionRowEnd);

  assertEquals(sendTapStart >= 0 && sendTapEnd > sendTapStart, true);
  assertEquals(sendTap.includes("mobileActionClickGuard.arm"), true);
  assertEquals(actionRowStart >= 0 && actionRowEnd > actionRowStart, true);
  assertEquals(
    actionRow.includes("onPointerDownCapture={mobileActionClickGuard.onPointerDownCapture}"),
    true,
  );
  assertEquals(actionRow.includes("onClickCapture={mobileActionClickGuard.onClickCapture}"), true);
});

test("Page delivery closes only after the authoritative acknowledgement", () => {
  const submitStart = composerSource.indexOf("const submitWithFeedback");
  const submitEnd = composerSource.indexOf("const sendTap", submitStart);
  const submit = composerSource.slice(submitStart, submitEnd);
  const actionStart = submit.indexOf("submitFeedback.run(() => {");
  const actionEnd = submit.indexOf("if (submitted && succeeded)", actionStart);
  assertEquals(actionStart >= 0 && actionEnd > actionStart, true);
  assertEquals(submit.slice(actionStart, actionEnd).includes("onSubmitted?.()"), false);
  assertEquals(
    /dismissAfterMobileDelivery\(\);\s*\/\/ Explore\/Page/.test(submit.slice(actionEnd)),
    true,
  );
  assertEquals(submit.slice(actionEnd).includes("onSubmitted?.();"), true);
});

test("mobile composer releases stale focus only after a visible keyboard closes", () => {
  assertEquals(didMobileSoftwareKeyboardClose(false, false), false);
  assertEquals(didMobileSoftwareKeyboardClose(false, true), false);
  assertEquals(didMobileSoftwareKeyboardClose(true, true), false);
  assertEquals(didMobileSoftwareKeyboardClose(true, false), true);
  assertEquals(composerSource.includes("mobileComposerKeyboardWasOpenRef"), true);
  assertEquals(composerSource.includes("releaseMobileComposerFocus();"), true);
  assertEquals(composerSource.includes("isMobileEditorFocusTransferPending()"), true);
  assertEquals(composerSource.includes("beginMobileEditorFocusTransfer()"), true);
  beginMobileEditorFocusTransfer();
  assertEquals(isMobileEditorFocusTransferPending(), true);
});

test("clearing session context always ends the mobile input interaction", () => {
  assertEquals(composerSource.includes("timelineState.contextClearedSeq <= previous.seq"), true);
  assertEquals(composerSource.includes('if (touchInput && action.kind === "reset")'), true);
  assertEquals(
    composerSource.includes("requestAnimationFrame(() => releaseMobileComposerFocus())"),
    true,
  );
  assertEquals(composerSource.includes("setMobileInputResetBlocked(true)"), true);
  assertEquals(composerSource.includes("disableRestoreFocus={"), true);
  assertEquals(composerSource.includes("data-pending-edit-target"), true);
});

test("a context reset gate can only reopen from a new input interaction", () => {
  assertEquals(shouldPresentMobileKeyboardSurface(false, false, false), false);
  assertEquals(shouldPresentMobileKeyboardSurface(true, false, false), true);
  assertEquals(shouldPresentMobileKeyboardSurface(false, true, false), false);
  assertEquals(shouldPresentMobileKeyboardSurface(true, true, false), false);
  assertEquals(shouldPresentMobileKeyboardSurface(true, false, true), false);
});

test("successful mobile delivery latches the compact surface closed until a new editor touch", () => {
  const dismissStart = composerSource.indexOf("const dismissAfterMobileDelivery = useCallback");
  const dismissEnd = composerSource.indexOf("const submitWithFeedback", dismissStart);
  const dismissal = composerSource.slice(dismissStart, dismissEnd);
  assertEquals(dismissal.includes("noteMobileKeyboardDismissed();"), true);
  assertEquals(dismissal.includes("setMobileKeyboardDismissed(true);"), true);
  assertEquals(
    composerSource.includes("if (keyboardOpen) {\n      if (mobileKeyboardDismissed)"),
    false,
  );
  assertEquals(
    /if \(!mobileKeyboardDismissed\) return;\s*setMobileKeyboardDismissed\(false\);\s*clearMobileKeyboardDismissed\(\);/.test(
      composerSource,
    ),
    true,
  );
});

test("queue and draft edit taps reopen the keyboard-up two-track chrome", () => {
  const pendingStart = composerSource.indexOf("if (keyboardBoundEditing) {");
  const pendingEnd = composerSource.indexOf("// Secondary actions", pendingStart);
  const pending = composerSource.slice(pendingStart, pendingEnd);
  const beginEditStart = composerSource.indexOf("const beginEdit = (): void => {");
  const beginEdit = composerSource.slice(
    beginEditStart,
    composerSource.indexOf("const pendingEditTap", beginEditStart),
  );

  assertEquals(pendingStart >= 0 && pendingEnd > pendingStart, true);
  assertEquals(beginEditStart >= 0, true);
  assertEquals(
    composerSource.includes(
      "const resumeMobileKeyboardSurface = useCallback((): void => {\n    clearMobileKeyboardDismissed();\n    setMobileKeyboardDismissed(false);",
    ),
    true,
  );
  assertEquals(
    composerSource.includes("onResumeKeyboardSurface={resumeMobileKeyboardSurface}"),
    true,
  );
  assertEquals(beginEdit.includes("beginMobileEditorFocusTransfer();"), true);
  assertEquals(beginEdit.includes("onResumeKeyboardSurface?.();"), true);
  assertEquals(pending.includes('data-mobile-editor-area={touchInput ? "true" : undefined}'), true);
  assertEquals(pending.includes("onResumeKeyboardSurface?.();"), true);
  assertEquals(
    /"& \[data-mobile-composer-accessory\]":\s*\{\s*flexShrink: 0,/u.test(pending),
    true,
  );
  assertEquals(
    /"&\[data-mobile-keyboard-open='true'\]":\s*\{\s*\.\.\.mobileFocusedComposerSurfaceSx/u.test(
      pending,
    ),
    true,
  );
  assertEquals(
    pending.includes(
      "\"&[data-mobile-keyboard-open='true']:has([data-mobile-editor-area]:focus-within)\":\n                mobileFocusedComposerSurfaceSx",
    ),
    false,
  );
});

test("pending kebab menus pin to the tap instead of a live button node", () => {
  assertEquals(composerSource.includes('anchorReference="anchorPosition"'), true);
  assertEquals(composerSource.includes("disableScrollLock"), true);
  assertEquals(composerSource.includes("rect.height > 0 ? rect.bottom : e.clientY"), true);
});

test("clearing a pending edit removes the row instead of restoring it", () => {
  assertEquals(composerSource.includes("function pendingContentCleared"), true);
  assertEquals(composerSource.includes("if (pendingContentCleared(text, editAttachments))"), true);
  assertEquals(composerSource.includes("pendingEditLiveText("), true);
  assertEquals(composerSource.includes("hideMobileEditKeyboard"), true);
  assertEquals(composerSource.includes("setCommittedText(text)"), true);
  assertEquals(
    composerSource.includes(
      "if (draft.trim() || editAttachments.length > 0) saveEdit();\n    else discardEdit();",
    ),
    false,
  );
});
