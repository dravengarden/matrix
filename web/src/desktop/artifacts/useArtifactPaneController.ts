import { joinedSession } from "../../joinedSession";
import { usePinnedDocSwitcher } from "../../pinnedDocs/usePinnedDocSwitcher";
import { pinnedArtifactEntries, type BrowserEntry } from "./specArtifactModel";
import { useStageFilePin } from "../tiling/useStageSurfaces";
import { useOptionalStage } from "../tiling/stageContext";
import { useLayoutEffect, useRef, useState } from "react";
import { isEditableTarget } from "../commands/desktopKeyOwnership";
import { shortcutKey } from "../commands/imeShortcut";
import { desktopCompositionActive } from "../commands/keyIntent";
import { useOptionalDesktopWorkspace } from "../DesktopWorkspaceController";
import { reviewCommand, reviewLeader } from "../docReview/useReviewCommands";
import { compileArtifactNotes } from "./artifactModel";
import { useArtifactBrowserController } from "./useArtifactBrowserController";

function filterEntries(entries: BrowserEntry[], filter: string) {
  const query = filter.toLowerCase();
  return entries.filter((entry) =>
    `${entry.name} ${entry.path} ${entry.specGroup ?? ""} ${entry.specState ?? ""} ${entry.specId ?? ""}`
      .toLowerCase().includes(query));
}

export function useArtifactPaneController(sessionId: string, root: string, focused: boolean) {
  const browser = useArtifactBrowserController(sessionId, root);
  const pinned = usePinnedDocSwitcher(sessionId);
  const desktopStage = useOptionalStage();
  const pin = useStageFilePin(sessionId);
  const workspace = useOptionalDesktopWorkspace();
  const inScope = focused && (!workspace || workspace.focusedRegion === "cockpit.artifact");
  const files = useRef<HTMLDivElement>(null);
  const viewer = useRef<HTMLDivElement>(null);
  const focusViewer = useRef<string | null>(null);
  const [switcher, setSwitcher] = useState(false);
  const [more, setMore] = useState<HTMLElement | null>(null);
  const moreRef = useRef<HTMLButtonElement>(null);
  const [filter, setFilter] = useState("");
  const [comment, setComment] = useState<string | null>(null);
  const compiled = compileArtifactNotes(browser.notes);
  const entries = filterEntries([...(desktopStage ? pinnedArtifactEntries(pinned.pins) : []), ...browser.entries], filter);
  const preview = browser.preview?.value;
  const file = preview?.file;
  const markdown = file?.encoding === "utf8" && /\.md$/i.test(file.name);
  const included = Object.fromEntries(
    Object.entries(browser.notes).filter(([path]) => path !== browser.path),
  );
  const otherNotes = compileArtifactNotes(included);
  function step(direction: number) {
    const list = browser.localEntries.filter((e) => e.kind === "file");
    const index = list.findIndex((e) => e.path === browser.path);
    const next = list[Math.max(0, Math.min(list.length - 1, index + direction))];
    if (next) {
      focusViewer.current = next.path;
      browser.selectFile(next.path);
    }
  }
  const reveal = () => {
    setSwitcher(true);
    focusViewer.current = null;
    requestAnimationFrame(() => files.current?.focus());
  };
  const closeFiles = (nextPath = browser.path) => {
    setSwitcher(false);
    focusViewer.current = nextPath;
    requestAnimationFrame(() => {
      const owner =
        viewer.current?.querySelector<HTMLElement>("[data-desktop-focus-default]") ??
        viewer.current;
      owner?.focus();
      if (file?.path === nextPath) focusViewer.current = null;
    });
  };
  useLayoutEffect(() => {
    if (!focused || !file || focusViewer.current !== file.path) return;
    const owner =
      viewer.current?.querySelector<HTMLElement>("[data-desktop-focus-default]") ?? viewer.current;
    owner?.focus({ preventScroll: true });
    focusViewer.current = null;
  }, [file, focused]);
  const stage = () => {
    if (!desktopCompositionActive()) browser.target.stage(compiled);
  };
  const copy = () => {
    if (compiled) browser.target.copy(compiled);
  };
  function onKeyDown(e: React.KeyboardEvent) {
    const key = shortcutKey(e.nativeEvent);
    // Existing pane Tab navigation; text editors and IME retain their keys.
    if (
      key === null ||
      e.defaultPrevented ||
      isEditableTarget(e.target) ||
      e.metaKey ||
      e.ctrlKey ||
      e.altKey
    )
      return;
    if (key === "Tab") {
      if (files.current?.contains(e.target as Node)) closeFiles();
      else reveal();
    } else if (key === "Escape" && switcher) closeFiles();
    else return;
    e.preventDefault();
    e.stopPropagation();
  }
  const commands = artifactPaneCommands({
    reveal,
    step,
    more: () => setMore(moreRef.current),
    comment: () => setComment(""),
    copy,
    stage,
    canComment: Boolean(file && !markdown),
    canCopy: Boolean(compiled),
    canStage: Boolean(compiled && browser.target.target && comment === null),
    commenting: comment !== null,
  });
  return {
    browser,
    inScope,
    files,
    viewer,
    switcher,
    closeFiles,
    reveal,
    more,
    setMore,
    moreRef,
    filter,
    setFilter,
    comment,
    setComment,
    compiled,
    entries,
    file,
    preview,
    markdown,
    otherNotes,
    pinFile: desktopStage && markdown && file && !joinedSession(sessionId) ? () => pin({
      source_kind: /^specs\/changes\/[^/]+\/spec\.md$/.test(file.path) ? "vasco_spec" : "workspace_file", path: file.path,
    }) : undefined,
    onKeyDown,
    stage,
    copy,
    commands,
    openPath: (path: string) => {
      browser.selectFile(path);
      closeFiles(path);
    },
    select: (entry: (typeof entries)[number]) => {
      if (entry.pinnedDocId) {
        void pinned.open({ sessionId, docId: entry.pinnedDocId });
        setSwitcher(false);
        return;
      }
      if (entry.kind === "dir") {
        setFilter("");
        browser.selectDirectory(entry.path);
      } else {
        browser.selectFile(entry.path);
        closeFiles(entry.path);
      }
    },
    addNote: () => {
      if (comment === null || desktopCompositionActive()) return;
      void browser.addNote(preview, comment);
      setComment(null);
    },
  };
}

function artifactPaneCommands(a: {
  reveal: () => void;
  step: (direction: number) => void;
  more: () => void;
  comment: () => void;
  copy: () => void;
  stage: () => void;
  canComment: boolean;
  canCopy: boolean;
  canStage: boolean;
  commenting: boolean;
}) {
  const both = (
    id: string,
    title: string,
    binding: Parameters<typeof reviewCommand>[3],
    run: () => void,
  ) => ({
    ...reviewCommand("cockpit.artifact", id, title, binding, run),
    regions: ["cockpit.artifact", "cockpit.doc"],
  });
  return [
    both("files", "Switch spec or artifact file", reviewLeader("F"), a.reveal),
    both("previousFile", "Previous artifact file", { vimSequence: ["[", "f"] }, () => a.step(-1)),
    both("nextFile", "Next artifact file", { vimSequence: ["]", "f"] }, () => a.step(1)),
    both("revealFiles", "Reveal artifact files", { vimSequence: ["-"] }, a.reveal),
    reviewCommand("cockpit.artifact", "more", "Artifact actions", { vimSequence: ["m"] }, a.more),
    reviewCommand(
      "cockpit.artifact",
      "comment",
      "Annotate artifact file",
      { vimSequence: ["c"] },
      a.comment,
      () => a.canComment,
    ),
    reviewCommand(
      "cockpit.artifact",
      "copyNotes",
      "Copy artifact notes",
      reviewLeader("Y"),
      a.copy,
      () => a.canCopy,
    ),
    {
      ...reviewCommand(
        "cockpit.artifact",
        "stageNotes",
        "Stage artifact notes",
        { shortcut: "Mod+Enter" },
        a.stage,
        () => a.canStage,
      ),
      consumeWhenDisabled: !a.commenting,
    },
  ];
}
