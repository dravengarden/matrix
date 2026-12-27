import { heldMark } from "./service/serviceFunctions";
import { type RefObject, useRef, useState } from "react";
import { ContentPaste, Tune } from "@mui/icons-material";
import type {
  ComposerEditorHandle,
  ComposerEditorSelection,
} from "./composer/PlatformComposerEditor";
import type { NativeClipboardImagePasteRequest } from "./composer/nativeClipboardImagePaste";
import {
  type ClipboardAvailability,
  createClipboardPort,
  createPasteProbe,
} from "./composer/clipboardPort";
import {
  COMPOSER_COMMANDS_BY_ID,
  type ComposerCommand,
} from "./composerCommands";
import { MobileComposerAccessoryButton } from "./MobileComposerAccessoryDock";
import { haptic } from "./haptic";
import { flushObservability, reportClientLog } from "./observability";
import { useReliableTouchTap } from "./useReliableTouchTap";

const clipboardPort = createClipboardPort();

interface MobileComposerFormatActionsProps {
  commandIds: readonly string[];
  editorRef: RefObject<ComposerEditorHandle | null>;
  onAttach: () => void;
  onPasteImages: (
    request: NativeClipboardImagePasteRequest,
  ) => Promise<void> | void;
  onCustomize?: () => void;
  /** Why a command is held in its place, if it is. */
  readonly held?: ((id: string) => string | undefined) | undefined;
}

function MobileClipboardPasteButton({
  editorRef,
  onPasteImages,
}: Pick<
  MobileComposerFormatActionsProps,
  "editorRef" | "onPasteImages"
>): React.JSX.Element {
  // `images` keeps the button inert while their bytes arrive.
  const [reading, setReading] = useState<"text" | "images" | null>(null);
  const readingRef = useRef(false);
  const capturedSelectionRef = useRef<ComposerEditorSelection | null>(null);
  // This button mounts whenever the keyboard opens. Mounting, focus or a timer
  // must never ask the native pasteboard anything (see clipboardPort.ts).
  const probeRef = useRef<ReturnType<typeof createPasteProbe> | null>(null);
  probeRef.current ??= createPasteProbe(clipboardPort);
  const probe = probeRef.current;

  const press = (): void => {
    if (readingRef.current) return;
    const selection = capturedSelectionRef.current ??
      editorRef.current?.getSelection();
    capturedSelectionRef.current = null;
    if (!selection) {
      reportClientLog(
        "warn",
        "mobile_paste_blocked",
        "Mobile Paste had no editor selection",
        { reason: "no_selection" },
      );
      void flushObservability();
      return;
    }
    readingRef.current = true;
    // A known answer stages image placeholders inside the originating tap.
    const answer = probe.take();
    if (!(answer instanceof Promise)) {
      void paste(answer, selection);
      return;
    }
    answer.then(
      (availability) => paste(availability, selection),
      () => {
        readingRef.current = false;
      },
    );
  };

  const paste = async (
    availability: ClipboardAvailability,
    selection: ComposerEditorSelection,
  ): Promise<void> => {
    if (!availability.pasteAvailable) {
      readingRef.current = false;
      reportClientLog(
        "warn",
        "mobile_paste_blocked",
        "Mobile Paste was unavailable at activation",
        { reason: "unavailable", surface: availability.surface },
      );
      void flushObservability();
      return;
    }
    reportClientLog(
      "info",
      "mobile_paste_started",
      "Mobile Paste activation started",
      {
        path: availability.stageImagesFirst ? "image" : "auto",
        surface: availability.surface,
        advertised_images: availability.imageCount,
        selection_span: Math.abs(selection.anchor - selection.head),
      },
    );
    void flushObservability();
    haptic();
    try {
      if (availability.stageImagesFirst) {
        let fileCount = 0;
        // Native image paste must stage placeholders before the privacy-gated
        // read so textarea -> CM6 stays inside the originating UIKit tap.
        const completion = onPasteImages({
          expectedCount: Math.max(1, availability.imageCount),
          selection,
          read: async (): Promise<File[]> => {
            const contents = await clipboardPort.read();
            fileCount = contents.files.length;
            return contents.files;
          },
        });
        // Staging must happen before this state update can disable a button that
        // WebKit briefly made the accessibility focus owner during the tap.
        setReading("images");
        await completion;
        reportClientLog(
          fileCount > 0 ? "info" : "warn",
          "mobile_paste_finished",
          fileCount > 0
            ? "Mobile image Paste completed"
            : "Mobile image Paste returned no usable image",
          {
            path: "image",
            surface: availability.surface,
            advertised_images: availability.imageCount,
            file_count: fileCount,
          },
        );
      } else {
        // Web, and native text-only: read first, then insert. Images discovered
        // on the tap still go through the shared staging host.
        const editor = editorRef.current;
        if (!editor) return;
        editor.focusSelection(selection);
        setReading("text");
        const contents = await clipboardPort.read();
        if (contents.files.length > 0) {
          await onPasteImages({
            expectedCount: contents.files.length,
            selection,
            read: (): Promise<File[]> => Promise.resolve(contents.files),
          });
          reportClientLog(
            "info",
            "mobile_paste_finished",
            "Mobile image Paste completed",
            {
              path: "image",
              surface: availability.surface,
              file_count: contents.files.length,
            },
          );
        } else {
          if (contents.text.length > 0) {
            editorRef.current?.insertText(contents.text, selection);
          }
          reportClientLog(
            contents.text.length > 0 ? "info" : "warn",
            "mobile_paste_finished",
            contents.text.length > 0
              ? "Mobile text Paste completed"
              : "Mobile text Paste returned no text",
            {
              path: "text",
              surface: availability.surface,
              result: contents.text.length > 0 ? "ok" : "empty",
              text_length: contents.text.length,
            },
          );
        }
      }
    } finally {
      readingRef.current = false;
      setReading(null);
      void flushObservability();
    }
  };

  const pasteTap = useReliableTouchTap<HTMLButtonElement>(() => {
    press();
  });
  const pasteOffered = clipboardPort.offersPaste();

  return (
    <MobileComposerAccessoryButton
      title="Paste"
      disabled={!pasteOffered || reading === "images"}
      color={pasteOffered ? "primary" : "default"}
      onPointerDown={(event): void => {
        // Accessibility activation in iOS WebKit can focus the button even
        // though its pointer default is prevented. Preserve the textarea range
        // before that transfer; the reliable pointerup path restores/promotes
        // the editor before WebKit's mis-targeted compatibility click.
        capturedSelectionRef.current = editorRef.current?.getSelection() ??
          null;
        if (!readingRef.current) probe.start();
        pasteTap.onPointerDown(event);
      }}
      onPointerMove={pasteTap.onPointerMove}
      onPointerUp={pasteTap.onPointerUp}
      onPointerCancel={(event): void => {
        capturedSelectionRef.current = null;
        probe.cancel();
        pasteTap.onPointerCancel(event);
      }}
      onClick={(event): void => {
        // VoiceOver/XCUITest may issue a trusted click without Pointer Events.
        // Capture the editor's remembered range and cancel the button's default
        // focus action before it can end the native first-responder session.
        capturedSelectionRef.current ??=
          editorRef.current?.getSelection() ?? null;
        event.preventDefault();
        pasteTap.onClick(event);
      }}
    >
      <ContentPaste />
    </MobileComposerAccessoryButton>
  );
}

/** Shared ordering for compact, fullscreen, Queue, and Draft touch editors. */
export function MobileComposerFormatActions({
  commandIds,
  editorRef,
  onAttach,
  onPasteImages,
  onCustomize,
  held,
}: MobileComposerFormatActionsProps): React.JSX.Element {
  const commands = commandIds
    .map((id) => COMPOSER_COMMANDS_BY_ID[id])
    .filter((command): command is ComposerCommand => command !== undefined);
  const redoIndex = commands.findIndex((command) => command.id === "redo");
  const pasteIndex = redoIndex >= 0
    ? redoIndex + 1
    : Math.min(2, commands.length);

  const renderCommand = (command: ComposerCommand): React.JSX.Element => (
    <MobileComposerAccessoryButton
      key={command.id}
      title={command.label}
      {...heldMark(held?.(command.id))}
      onClick={(): void => {
        const editor = editorRef.current;
        if (editor === null) return;
        haptic();
        command.run({ editor, attach: onAttach });
      }}
    >
      {command.icon}
    </MobileComposerAccessoryButton>
  );

  return (
    <>
      {commands.slice(0, pasteIndex).map(renderCommand)}
      <MobileClipboardPasteButton
        editorRef={editorRef}
        onPasteImages={onPasteImages}
      />
      {commands.slice(pasteIndex).map(renderCommand)}
      {onCustomize && (
        <MobileComposerAccessoryButton
          title="Customize toolbar"
          onClick={onCustomize}
        >
          <Tune />
        </MobileComposerAccessoryButton>
      )}
    </>
  );
}
