import { cssTint, tokenVar } from "../ui/themes/variables";
import { ComposerMobileActionRow } from "./ComposerMobileActionRow";
import { CloseFullscreen, KeyboardHide, OpenInFull } from "@mui/icons-material";
import { Box, IconButton, Paper, type Theme, Tooltip } from "@mui/material";
import { startTransition, useState, useSyncExternalStore } from "react";
import type React from "react";
import type { PointerEvent as ReactPointerEvent } from "react";
import { flushSync } from "react-dom";
import type { SessionAction } from "../agentCommands";
import type { Attachment } from "../attachments";
import { toggleComposerExpanded } from "../composerExpand";
import type { useComposerSurfaces } from "../composerSurfaces";
import type { useComposerToolbar } from "../composerToolbarConfig";
import { haptic } from "../haptic";
import {
  MobileComposerAccessoryButton,
  MobileComposerEditingBar,
  MobileComposerFixedActionSlot,
} from "../MobileComposerAccessoryDock";
import {
  mobileComposerFocusMotion,
  mobileComposerIdleEditorMinHeight,
  mobileComposerPanelFrameSx,
} from "../mobileComposerPrimitives";
import {
  mobileComposerHairlineColor,
  mobileFocusedComposerFill,
  mobileFocusedComposerSurfaceSx,
} from "../mobileComposerSurface";
import { MobileComposerFormatActions } from "../MobileComposerFormatActions";
import type { useNetworkActionState } from "../NetworkActionFeedback";
import { AttachmentPreviews, TOOLBAR_ICON_BTN } from "../PendingPanel";
import { dismissPromptSuggestion } from "../promptSuggestions";
import type { AvailableCommand } from "../protocol";
import type { QueuedMessage } from "../store";
import { SessionContextCue, SessionHandedOffDock } from "../SessionContextCue";
import type { useCompactionContext } from "../useCompactionContext";
import type { useReliableTouchTap, useRetargetedTouchClickGuard } from "../useReliableTouchTap";
import { setVimMode } from "../vimModeStore";
import type { useComposerFileDrop } from "./composerFileDrop";
import {
  beginMobileEditorFocusTransfer,
  clearMobileKeyboardDismissed,
  dismissMobileSoftwareKeyboard,
  noteMobileKeyboardDismissed,
  releaseMobileComposerFocus,
} from "./mobileComposerFocus";
import type { NativeClipboardImagePasteRequest } from "./nativeClipboardImagePaste";
import { type ComposerEditorHandle, PlatformComposerEditor } from "./PlatformComposerEditor";

export interface ComposerMobileCardProps {
  sessionId: string;
  desktop: boolean;
  column: boolean;
  compact: boolean;
  touchInput: boolean;
  keyboardOpen: boolean;
  mobileKeyboardDismissed: boolean;
  mobileKeyboardPresentationOpen: boolean;
  setMobileKeyboardDismissed: (dismissed: boolean) => void;
  mobilePendingEditing: boolean;
  handedOff: boolean;
  composeFs: boolean;
  inlineExpanded: boolean;
  expanded: boolean;
  composerHeight: number;
  vim: boolean;
  preparing: boolean;
  busy: boolean;
  starting: boolean;
  dead: boolean;
  compacting: boolean;
  agentActionsDisabled: boolean;
  sendable: boolean;
  holding: boolean;
  readText: () => string;
  watchText: (listener: () => void) => () => void;
  setText: (next: string) => void;
  initialDraftText: React.MutableRefObject<string>;
  autoFocus: boolean;
  messagePlaceholder: string;
  mobilePromptSuggestion: string | null;
  availableCommands: AvailableCommand[];
  queue: QueuedMessage[];
  inlineAttachments: readonly Attachment[];
  compactTrayAttachments: Attachment[];
  removeAttachment: (id: string) => void;
  addFiles: (files: File[], options?: { preserveFocus?: boolean }) => void;
  pasteClipboardImages: (request: NativeClipboardImagePasteRequest) => Promise<void>;
  fileDrop: ReturnType<typeof useComposerFileDrop>;
  fileInputRef: React.RefObject<HTMLInputElement | null>;
  editorRef: React.RefObject<ComposerEditorHandle | null>;
  editorAreaRef: React.RefObject<HTMLDivElement | null>;
  queueBtnRef: React.RefObject<HTMLButtonElement | null>;
  mobileActionsRef: React.RefObject<HTMLDivElement | null>;
  mobileActionEdges: { left: boolean; right: boolean };
  mobileToolbarIds: ReturnType<typeof useComposerToolbar>;
  mobileToolbarSettingsOpen: boolean;
  mobileActionClickGuard: ReturnType<typeof useRetargetedTouchClickGuard<HTMLDivElement>>;
  sendTap: ReturnType<typeof useReliableTouchTap<HTMLButtonElement>>;
  submitFeedback: ReturnType<typeof useNetworkActionState>;
  surfaces: ReturnType<typeof useComposerSurfaces>;
  deliveryAnchor: HTMLElement | null;
  compactAction: SessionAction | null;
  clearAction: SessionAction | null;
  compactContext: ReturnType<typeof useCompactionContext>;
  contextRecordedAtMs: number | undefined;
  submitAndNotify: () => boolean;
  openDeliveryPicker: () => boolean;
  resumeMobileKeyboardSurface: () => void;
  onResizeStart: (e: ReactPointerEvent) => void;
  onQueueClick: () => void;
  onForcePointerDown: (e: ReactPointerEvent<HTMLButtonElement>) => void;
  onForcePointerMove: (e: ReactPointerEvent<HTMLButtonElement>) => void;
  clearLongPress: () => void;
}

function buildMobileCardPaperSx({
  mobilePendingEditing,
  handedOff,
  column,
  touchInput,
}: Pick<
  ComposerMobileCardProps,
  "mobilePendingEditing" | "handedOff" | "column" | "touchInput"
>): Record<string, unknown> {
  return {
    position: "relative",
    display: mobilePendingEditing ? "none" : "flex",
    flexDirection: "column",
    ...(handedOff && { display: "none" }),
    bgcolor: column
      ? (t: Theme) => cssTint(tokenVar("surface.panel"), t.palette.mode === "dark" ? 0.18 : 0.34)
      : "transparent",
    ...(touchInput && {
      borderRadius: mobileComposerPanelFrameSx.borderRadius,
      transition: `border-color ${mobileComposerFocusMotion.duration} ${mobileComposerFocusMotion.easing}, background-color ${mobileComposerFocusMotion.duration} ${mobileComposerFocusMotion.easing}, box-shadow ${mobileComposerFocusMotion.duration} ${mobileComposerFocusMotion.easing}`,
      // visualViewport is the keyboard authority on iOS. WebKit can move
      // DOM focus to <body> while its keyboard and caret remain visible
      // (notably after an attachment/IME transition), so :focus-within
      // alone made this card transparent and let the transcript paint
      // legibly through the writing canvas. Keep the material whenever
      // the measured keyboard presentation is active; the more specific
      // editor-focus rule below still owns expansion geometry.
      "&[data-mobile-keyboard-open='true']": {
        ...mobileFocusedComposerSurfaceSx,
        backgroundImage: "none",
      },
      // Do not gate this fill on :focus-within. iOS can move DOM focus to
      // body while the keyboard stays up; the CM6 scroller would then
      // become a transparent hole over the transcript.
      "&[data-mobile-keyboard-open='true'] [data-mobile-editor-area], &[data-mobile-keyboard-open='true'] [data-mobile-action-row], &[data-mobile-keyboard-open='true'] [data-mobile-focus-format-row]":
        {
          bgcolor: mobileFocusedComposerFill,
          backgroundImage: "none",
        },
      "&[data-mobile-keyboard-open='true'] [data-mobile-editor-area] .cm-theme-none, &[data-mobile-keyboard-open='true'] [data-mobile-editor-area] .cm-editor, &[data-mobile-keyboard-open='true'] [data-mobile-editor-area] .cm-scroller, &[data-mobile-keyboard-open='true'] [data-mobile-editor-area] .cm-content":
        {
          bgcolor: mobileFocusedComposerFill,
          backgroundImage: "none",
          WebkitOverflowScrolling: "auto",
        },
      // Only the editor is allowed to promote the compact card. Utility
      // buttons also live inside this Paper, so plain :focus-within can
      // leave a tall, inert canvas after Settings or another action takes
      // focus while the native textarea has already blurred.
      "&[data-mobile-keyboard-open='true']:has([data-mobile-editor-area]:focus-within)": {
        flex: "0 1 auto",
        minHeight: 0,
        maxHeight: "100%",
        // Focus changes hierarchy inside the same card. Keep the outer
        // edge fixed so opening the keyboard does not look like a second
        // component replacing the compact composer.
        // Clip the filtered sample to the same rounded card. Without this,
        // WebKit leaves a sharp readable fringe around the glass edge.
        ...mobileFocusedComposerSurfaceSx,
      },
      "&[data-mobile-keyboard-open='true']:has([data-mobile-editor-area]:focus-within) [data-mobile-editor-area]":
        {
          flex: "0 1 auto",
          maxHeight: "min(42dvh, 22rem)",
          overflow: "hidden",
        },
      // Keep the compact native field content-tight. Filling leftover
      // viewport with height 100% left a blank band under short text
      // (and the Force-push row) whenever the transcript did not occupy
      // the rest of the screen.
      "&[data-mobile-keyboard-open='true']:has([data-mobile-editor-area]:focus-within) [data-mobile-native-editor]":
        {
          flex: "0 1 auto",
          minHeight: 0,
          height: "auto",
          maxHeight: "100%",
          overflow: "hidden",
          display: "flex",
          flexDirection: "column",
        },
      "&[data-mobile-keyboard-open='true']:has([data-mobile-editor-area]:focus-within) [data-mobile-native-editor] [data-mobile-native-textarea='true']":
        {
          height: "auto",
          minHeight: 48,
          maxHeight: "100%",
        },
      // An inline image promotes the compact native textarea to CM6.
      // Size that editor to its thumbnail + text, the same way the
      // native field hugs its lines. Stretching CM6 to the leftover
      // viewport left a tall empty canvas around an 80px image.
      "&[data-mobile-keyboard-open='true']:has([data-mobile-editor-area]:focus-within) [data-mobile-editor-area] .cm-theme-none, &[data-mobile-keyboard-open='true']:has([data-mobile-editor-area]:focus-within) [data-mobile-editor-area] .cm-editor":
        {
          flex: "0 1 auto",
          minHeight: 0,
          height: "auto",
          overflow: "hidden",
        },
      "&[data-mobile-keyboard-open='true']:has([data-mobile-editor-area]:focus-within) [data-mobile-editor-area] .cm-scroller":
        {
          flex: "0 1 auto",
          minHeight: 0,
          height: "auto",
          maxHeight: "min(42dvh, 22rem)",
          overflowX: "hidden",
          overflowY: "auto",
          scrollPaddingBlock: "12px",
          overscrollBehavior: "contain",
          // Ancestor drawer/pager listeners are non-passive. Without
          // pan-y, iOS waits on them and the overflow-y:auto scroller
          // never starts. Do not use -webkit-overflow-scrolling:touch
          // here: that compositor tile hides the native caret (#2).
          touchAction: "pan-y pinch-zoom",
        },
      "&[data-mobile-keyboard-open='true']:has([data-mobile-editor-area]:focus-within) [data-mobile-editor-area] .cm-content":
        {
          minHeight: 0,
        },
      // Two-track chrome is keyboard presentation, not DOM focus.
      // WKWebView can move activeElement to body during IME / 123-pad
      // while the caret stays; requiring :focus-within collapses this
      // row and parks the action rail under the iOS ∧∨✓ accessory.
      "&[data-mobile-keyboard-open='true'] [data-mobile-focus-format-row]": {
        maxHeight: 48,
        opacity: 1,
        transform: "translateY(0)",
        pointerEvents: "auto",
        borderTopColor: mobileComposerHairlineColor,
        transition: `max-height ${mobileComposerFocusMotion.duration} ${mobileComposerFocusMotion.easing}, opacity 110ms ease 55ms, transform ${mobileComposerFocusMotion.duration} ${mobileComposerFocusMotion.easing}, border-color 120ms ease`,
      },
      "@media (prefers-reduced-motion: reduce)": {
        transition: "none",
      },
    }),
  };
}

function ComposerMobileExpandControl({
  column,
  touchInput,
  expanded,
  editorRef,
  surfaces,
}: Pick<
  ComposerMobileCardProps,
  "column" | "touchInput" | "expanded" | "editorRef" | "surfaces"
>): React.JSX.Element {
  return (
    <>
      {!column &&
        (touchInput ? (
          <MobileComposerFixedActionSlot region="primary" overlay>
            <Tooltip title="Fullscreen editor">
              <IconButton
                size="small"
                aria-label="fullscreen editor"
                sx={{
                  ...TOOLBAR_ICON_BTN,
                  color: "text.secondary",
                  "& .MuiSvgIcon-root": { fontSize: "1.25rem" },
                }}
                onPointerDown={(event): void => event.preventDefault()}
                onMouseDown={(event): void => event.preventDefault()}
                onClick={(): void => {
                  // Snapshot the logical selection before replacing the compact
                  // editor. Pointer-down keeps the old editor focused, then the
                  // same tap mounts and focuses fullscreen exactly once so UIKit
                  // retains both its keyboard transaction and caret/range.
                  const selection = editorRef.current?.getSelection();
                  beginMobileEditorFocusTransfer();
                  flushSync(() => surfaces.setFullscreen(true));
                  if (selection) {
                    editorRef.current?.focusSelection(selection);
                  } else editorRef.current?.focusEnd();
                }}
              >
                <OpenInFull />
              </IconButton>
            </Tooltip>
          </MobileComposerFixedActionSlot>
        ) : (
          <Tooltip title={expanded ? "Collapse editor" : "Expand editor"}>
            <IconButton
              data-desktop-item-action="default"
              size="small"
              aria-label={expanded ? "collapse editor" : "expand editor"}
              onClick={toggleComposerExpanded}
              sx={{
                position: "absolute",
                top: 2,
                right: 2,
                zIndex: 1,
                color: "text.secondary",
                "& .MuiSvgIcon-root": { fontSize: "1.25rem" },
              }}
            >
              {expanded ? <CloseFullscreen /> : <OpenInFull />}
            </IconButton>
          </Tooltip>
        ))}
      {/* Mobile retains its keyboard-aware input-card controls; Desktop
            owns its unified workbench above. */}
    </>
  );
}

const noopTextWatch = (): (() => void) => () => {};
const noopTextRead = (): string => "";

function ComposerMobileNativeEditor(props: ComposerMobileCardProps): React.JSX.Element {
  const {
    sessionId,
    touchInput,
    inlineExpanded,
    composerHeight,
    vim,
    preparing,
    sendable,
    setText,
    initialDraftText,
    autoFocus,
    messagePlaceholder,
    availableCommands,
    addFiles,
    editorRef,
    queueBtnRef,
    submitAndNotify,
    openDeliveryPicker,
    watchText,
    readText,
  } = props;
  const text = useSyncExternalStore(
    touchInput ? watchText : noopTextWatch,
    touchInput ? readText : noopTextRead,
    touchInput ? readText : noopTextRead,
  );
  return (
    <PlatformComposerEditor
      ref={editorRef}
      autoFocus={autoFocus}
      value={initialDraftText.current}
      inlineAttachments={props.inlineAttachments}
      {...(touchInput ? { nativeValue: text } : {})}
      onChange={setText}
      onSubmit={submitAndNotify}
      borderless
      expanded={inlineExpanded}
      heightPx={inlineExpanded ? composerHeight : 0}
      fill={false}
      flushRightScrollbar={false}
      endInset={36}
      holdToForce={false}
      onForceHold={(): void => {
        if (!sendable || queueBtnRef.current === null) return;
        haptic();
        openDeliveryPicker();
      }}
      sessionId={sessionId}
      commands={(): AvailableCommand[] => availableCommands}
      placeholder={
        preparing ? "You can start typing while this session prepares…" : messagePlaceholder
      }
      vim={touchInput ? false : vim}
      onVimMode={setVimMode}
      onPasteFiles={(files): void => addFiles(files, { preserveFocus: true })}
      promptSuggestion={null}
      onPromptSuggestionDismiss={(): void => dismissPromptSuggestion(sessionId)}
    />
  );
}

function ComposerMobileEditorAndExpand(props: ComposerMobileCardProps): React.JSX.Element {
  const {
    column,
    touchInput,
    mobileKeyboardDismissed,
    setMobileKeyboardDismissed,
    composeFs,
    expanded,
    editorRef,
    editorAreaRef,
    surfaces,
  } = props;
  return (
    <>
      {!composeFs && (
        // PlatformComposerEditor owns the compact-touch hybrid: native textarea
        // for UIKit long-press editing while there is no inline image token,
        // CM6 as soon as a token needs its widget. The fullscreen touch surface
        // follows the same rule so its distant blank canvas remains a reliable
        // native Paste-menu target.
        <Box
          ref={editorAreaRef}
          data-mobile-editor-area={touchInput ? "true" : undefined}
          onPointerDown={
            touchInput
              ? (): void => {
                  if (!mobileKeyboardDismissed) return;
                  setMobileKeyboardDismissed(false);
                  clearMobileKeyboardDismissed();
                }
              : undefined
          }
          sx={{
            display: "flex",
            flexDirection: "column",
            minHeight: 0,
            ...(touchInput && {
              minHeight: mobileComposerIdleEditorMinHeight,
              transition: `min-height ${mobileComposerFocusMotion.duration} ${mobileComposerFocusMotion.easing}`,
              "@media (prefers-reduced-motion: reduce)": {
                transition: "none",
              },
            }),
          }}
        >
          <ComposerMobileNativeEditor {...props} />
        </Box>
      )}
      {/* Expand toggle, top-right INSIDE the card. DESKTOP: Zed-style inline
            expand — toggles a taller editor in place (flows through the
            floating-stack ResizeObserver). MOBILE: space is tight inline, so ↗ goes
            straight to the FULLSCREEN compose sheet (the first-class long-form /
            future-markdown editor). The editor reserves a right gutter (endInset)
            so text never runs under it. Glyph sized at the BUTTON level so it
            beats the global MuiIconButton `& .MuiSvgIcon-root: 1.5rem` override
            (a per-icon sx loses that specificity); rem so it tracks the font scale.
            Dropped in column mode — the editor already fills the column. */}
      <ComposerMobileExpandControl
        column={column}
        touchInput={touchInput}
        expanded={expanded}
        editorRef={editorRef}
        surfaces={surfaces}
      />
    </>
  );
}

export function ComposerMobileCard(props: ComposerMobileCardProps): React.JSX.Element {
  const {
    sessionId,
    desktop,
    column,
    touchInput,
    mobileKeyboardPresentationOpen,
    setMobileKeyboardDismissed,
    mobilePendingEditing,
    handedOff,
    compactTrayAttachments,
    removeAttachment,
    addFiles,
    pasteClipboardImages,
    fileDrop,
    fileInputRef,
    editorRef,
    mobileToolbarIds,
    surfaces,
  } = props;
  // Keep the animated row in layout, but build its actions only for editing.
  // Focus can precede the viewport resize or come from a hardware keyboard.
  const [editingStarted, setEditingStarted] = useState(false);
  return (
    <>
      {!desktop && !mobilePendingEditing && compactTrayAttachments.length > 0 && (
        <AttachmentPreviews attachments={compactTrayAttachments} onRemove={removeAttachment} />
      )}
      {!desktop && (
        <input
          ref={fileInputRef}
          type="file"
          multiple
          hidden
          onChange={(e): void => {
            addFiles(Array.from(e.target.files ?? []));
            e.target.value = "";
          }}
        />
      )}
      {!desktop && <SessionContextCue sessionId={sessionId} desktop={false} />}
      {!desktop && handedOff && <SessionHandedOffDock sessionId={sessionId} desktop={false} />}
      {!desktop && (
        <Paper
          data-composer-stack-slot="primary"
          onFocusCapture={touchInput && !editingStarted ? (event): void => {
            if (event.target.closest("[data-mobile-editor-area]")) {
              startTransition(() => setEditingStarted(true));
            }
          } : undefined}
          data-mobile-focus-composer={touchInput ? "true" : undefined}
          data-mobile-primary-composer={touchInput ? "true" : undefined}
          data-mobile-keyboard-open={
            touchInput && mobileKeyboardPresentationOpen ? "true" : undefined
          }
          variant="outlined"
          elevation={0}
          {...fileDrop.handlers}
          sx={buildMobileCardPaperSx({
            mobilePendingEditing,
            handedOff,
            column,
            touchInput,
          })}
        >
          <ComposerMobileEditorAndExpand {...props} />
          <>
            {touchInput && (
              <Box
                data-mobile-focus-format-row
                sx={{
                  order: 2,
                  flexShrink: 0,
                  maxHeight: 0,
                  minHeight: 0,
                  opacity: 0,
                  overflow: "hidden",
                  pointerEvents: "none",
                  transform: "translateY(8px)",
                  borderTop: 1,
                  borderTopColor: "transparent",
                  transition: `max-height ${mobileComposerFocusMotion.duration} ${mobileComposerFocusMotion.easing}, opacity 90ms ease, transform ${mobileComposerFocusMotion.duration} ${mobileComposerFocusMotion.easing}, border-color 120ms ease`,
                  "@media (prefers-reduced-motion: reduce)": {
                    transition: "none",
                    transform: "none",
                  },
                }}
              >
                {(editingStarted || mobileKeyboardPresentationOpen) && (
                  <MobileComposerEditingBar
                    actions={
                      <MobileComposerFormatActions
                        commandIds={mobileToolbarIds}
                        editorRef={editorRef}
                        onAttach={(): void => fileInputRef.current?.click()}
                        onPasteImages={pasteClipboardImages}
                        onCustomize={(): void => {
                          releaseMobileComposerFocus();
                          surfaces.open({ kind: "toolbarSettings" });
                        }}
                      />
                    }
                    fixedAction={
                      <MobileComposerAccessoryButton
                        title="Hide keyboard"
                        preserveEditorFocus={false}
                        onClick={(): void => {
                          noteMobileKeyboardDismissed();
                          setMobileKeyboardDismissed(true);
                          dismissMobileSoftwareKeyboard();
                          releaseMobileComposerFocus();
                        }}
                      >
                        <KeyboardHide />
                      </MobileComposerAccessoryButton>
                    }
                  />
                )}
              </Box>
            )}

            <ComposerMobileActionRow {...props} />
          </>
          {/* (Vim status moved to the app-wide bottom status bar — see App's
            StatusBar at the very bottom of the window, Zed/VSCode style.) */}
        </Paper>
      )}
    </>
  );
}
