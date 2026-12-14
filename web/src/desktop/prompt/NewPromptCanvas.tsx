import { memo, useCallback, useRef } from "react";
import { Box } from "@mui/material";
import type { useDesktopPromptController } from "./useDesktopPromptController";
import { PlatformComposerEditor } from "../../composer/PlatformComposerEditor";
import { AttachmentPreviews } from "../../PendingPanel";
import { dismissPromptSuggestion } from "../../promptSuggestions";
import { setVimMode } from "../../vimModeStore";
import { useUiTokens } from "../../ui";

export const NewPromptCanvas = memo(function NewPromptCanvas({
  sessionId,
  ctrl,
  autoFocus,
}: {
  sessionId: string;
  ctrl: ReturnType<typeof useDesktopPromptController>;
  autoFocus: boolean;
}) {
  const tokens = useUiTokens();
  const addFiles = useRef(ctrl.draft.addFiles);
  addFiles.current = ctrl.draft.addFiles;
  const onPasteFiles = useCallback((files: File[]) => addFiles.current(files, { preserveFocus: true }), []);
  const onPromptSuggestionDismiss = useCallback(() => dismissPromptSuggestion(sessionId), [sessionId]);
  return (
    <Box
      {...ctrl.fileDrop.handlers}
      onBlurCapture={ctrl.binding.onBlur}
      onFocusCapture={ctrl.binding.onFocus}
      onPointerDownCapture={ctrl.binding.onPointerDown}
      onKeyUpCapture={ctrl.binding.onSelection}
      onPointerUpCapture={ctrl.binding.onSelection}
      sx={{
        flex: 1,
        minHeight: 0,
        minWidth: 0,
        position: "relative",
        display: "flex",
        flexDirection: "column",
      }}
    >
      {ctrl.trayAttachments.length > 0 && (
        <AttachmentPreviews
          attachments={ctrl.trayAttachments}
          onRemove={ctrl.draft.removeAttachment}
        />
      )}
      <input
        ref={ctrl.fileInputRef}
        type="file"
        multiple
        hidden
        onChange={(event) => {
          ctrl.draft.addFiles(Array.from(event.target.files ?? []), { preserveFocus: true });
          event.target.value = "";
        }}
      />
      {ctrl.fileDrop.active && (
        <Box
          data-composer-file-drop="true"
          aria-hidden
          sx={{
            position: "absolute",
            inset: 0,
            zIndex: 5,
            display: "grid",
            placeItems: "center",
            border: `2px dashed ${tokens.border.focus}`,
            bgcolor: tokens.accent.softBg,
            color: tokens.accent.fg,
            pointerEvents: "none",
          }}
        >
          Drop files to attach
        </Box>
      )}
      <Box sx={{ display: "flex", flexDirection: "column", minHeight: 0, flex: 1 }}>
        <PlatformComposerEditor
          ref={ctrl.editorRef}
          autoFocus={autoFocus}
          value={ctrl.draft.initialText.current}
          inlineAttachments={ctrl.draft.attachments}
          onChange={ctrl.draft.setText}
          borderless
          fill
          flushRightScrollbar
          endInset={0}
          sessionId={sessionId}
          commands={ctrl.commands}
          placeholder={ctrl.placeholder}
          vim={ctrl.vim}
          onVimMode={setVimMode}
          onPasteFiles={onPasteFiles}
          promptSuggestion={ctrl.offeredPrompt}
          onPromptSuggestionDismiss={onPromptSuggestionDismiss}
        />
      </Box>
    </Box>
  );
});
