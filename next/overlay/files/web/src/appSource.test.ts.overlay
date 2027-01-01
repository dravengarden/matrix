import { readFile } from "node:fs/promises";
import { test } from "bun:test";
import { assert } from "../../tools/test-assert.ts";

// Source-text assertions about the large shell modules predate their split
// (docs/structural-refactor-plan-2026-11.md, Phase 3). They read the
// combined source of a module and everything split out of it, so code moved
// unchanged keeps its assertions; behavioural tests replace them over time
// (slice 3.1). Add a file here when it is split out of one of these modules.
export const SPLIT_SOURCES = {
  "App.tsx": [
    "./App.tsx",
    "./app/AppWorkspacePrimitives.tsx",
    "./app/useAppLayoutState.ts",
    "./app/useAppDesktopTabs.tsx",
    "./app/useAppWorkspaceState.ts",
    "./app/AppSidebarAndDrawer.tsx",
    "./app/AppTopBar.tsx",
    "./app/AppMainPaneBody.tsx",
    "./app/AppDialogsHost.tsx",
    "./app/appDialogActions.ts",
    "./DeleteSessionShell.tsx",
    "./settings/DesktopSettingsPrimitives.tsx",
    "./api/machineApi.ts",
    "./settings/SettingsMachinesPanel.tsx",
    "./settings/useSettingsMachinesController.ts",
    "./settings/MobileSettingsRoutesView.tsx",
    "./settings/SettingsDesktopShortcutBar.tsx",
    "./SettingsShell.tsx",
    "./MobileSettingsNavigation.tsx",
    "./SessionList.tsx",
    "./sessions/useSessionListState.ts",
    "./sessions/useSessionListOrdering.ts",
    "./sessions/useSessionListCommands.ts",
    "./sessions/SessionListTopBar.tsx",
    "./sessions/sessionListRowStyles.ts",
    "./sessions/SessionListChildRows.tsx",
    "./sessions/SessionListRows.tsx",
    "./sessions/SessionListMenus.tsx",
    "./sessions/SessionListFolderMenus.tsx",
    "./sessions/SessionListOverlays.tsx",
    "./sessions/SessionListChrome.tsx",
    "./sessions/SessionListBadges.tsx",
    "./sessions/CreateSessionDialog.tsx",
    "./SessionOverviewRows.tsx",
    "./MobileSessionsDock.tsx",
    "./sessionFocusLifecycle.ts",
    "./desktopSplitters.tsx",
    "./mobileDrawerSurface.ts",
    "./desktop/desktopFocusPrimitives.ts",
  ],
  "Transcript.tsx": [
    "./Transcript.tsx",
    "./transcript/TranscriptTailIndicators.ts",
    "./transcript/TranscriptThinkingViews.tsx",
    "./transcript/useTranscriptSharedRefs.ts",
    "./transcript/useTranscriptPresentation.ts",
    "./transcript/transcriptHistoryHelpers.ts",
    "./transcript/useTranscriptHistoryPaging.ts",
    "./transcript/transcriptScrollCore.ts",
    "./transcript/transcriptScrollListeners.ts",
    "./transcript/useTranscriptAnchorEffects.ts",
    "./transcript/TranscriptContent.tsx",
    "./SessionStatusBar.tsx",
    "./SessionStatusBarView.tsx",
    "./ToolDetailsBrowser.tsx",
    "./tools/ToolTranscriptContext.tsx",
    "./tools/ToolDetailsDesktopDialog.tsx",
    "./tools/ToolDetailsPanels.tsx",
    "./transcript/TranscriptBubbleViews.tsx",
    "./TranscriptItems.tsx",
    "./transcript/TranscriptRecoveryViews.tsx",
    "./transcript/TranscriptRecoveryPrimitives.tsx",
    "./TranscriptPlaceholders.tsx",
    "./transcript/TranscriptEmptyViews.tsx",
  ],
  "Composer.tsx": [
    "./Composer.tsx",
    "./composer/useComposerStoreSlices.ts",
    "./composer/useComposerSessionActions.ts",
    "./composer/ComposerWorkspaceStack.tsx",
    "./composer/ComposerDesktopWorkbench.tsx",
    "./composer/ComposerMobileCard.tsx",
    "./composer/ComposerMobileActionRow.tsx",
    "./composer/ComposerOverlays.tsx",
    "./composer/ComposerSessionControls.tsx",
    "./pending/PendingComposeBar.tsx",
    "./pending/AttachmentPreviews.tsx",
    "./pending/OptimisticDraftRow.tsx",
    "./pending/OptimisticDraftRowView.tsx",
    "./pending/PendingPanelHeader.tsx",
    "./pending/PendingPanelListContent.tsx",
    "./pending/usePendingPanelController.ts",
    "./PendingPanel.tsx",
    "./pending/usePendingRowLifecycle.ts",
    "./pending/PendingRow.tsx",
    "./pending/PendingRowEditView.tsx",
    "./pending/pendingRowHelpers.ts",
    "./pending/PendingRowReadView.tsx",
    "./ComposerSheet.tsx",
    "./composerSheet/ComposerSheetControls.tsx",
    "./composerSheet/SessionInfoSection.tsx",
    "./composerSheet/SessionProviderSections.tsx",
    "./composerImageSelection.tsx",
    "./api/sessionApi.ts",
    "./ContextRolloverSettings.tsx",
    "./useContextRolloverController.ts",
  ],
  "desktop/DesktopTopBarControls.tsx": [
    "desktop/DesktopTopBarUsage.tsx",
    "desktop/DesktopTopBarSessionActions.tsx",
    "desktop/DesktopTopBarControls.tsx",
  ],
  "desktop/commands/DesktopCommandProvider.tsx": [
    "./desktop/commands/desktopCommandHelpers.ts",
    "./desktop/commands/DesktopCommandProvider.tsx",
    "./desktop/commands/desktopLeaderKeydown.ts",
    "./desktop/commands/desktopSurfaceKeydown.ts",
  ],
  "ComposerEditor.tsx": [
    "./composer/composerEditorHelpers.ts",
    "./ComposerEditor.tsx",
    "./composer/composerEditorHandle.ts",
  ],
  "ComposerTextarea.tsx": [
    "./composer/textareaPickerHelpers.ts",
    "./ComposerTextarea.tsx",
    "./composer/textareaEditorHandle.ts",
    "./composer/TextareaCompletionPopup.tsx",
  ],
  "ProviderManagement.tsx": [
    "ProviderManagement.tsx",
    "providerManagement/ProviderManagementCards.tsx",
    "providerManagement/providerManagementCopy.ts",
    "providerManagement/ProviderRowCard.tsx",
    "providerManagement/ProviderAuthenticationDialog.tsx",
  ],
  "ProviderSurface.tsx": [
    "ProviderSurface.tsx",
    "providerSurface/ProviderMarks.tsx",
    "providerSurface/ProviderActivity.tsx",
  ],
  "explore/ExploreSurface.tsx": [
    "explore/ExploreSurface.tsx",
    "explore/ExplorePageList.tsx",
    "explore/pageListVim.ts",
    "explore/ExploreMobilePageDock.tsx",
  ],
  "mobile/review/ReviewApp.tsx": [
    "./mobile/review/ReviewApp.tsx",
    "./mobile/review/ReviewContextSheet.tsx",
    "./mobile/review/ReviewBottomChrome.tsx",
    "./mobile/review/ReviewWorkspaceBody.tsx",
    "./mobile/review/useReviewBufferAndManifest.ts",
    "./mobile/review/useReviewCodeNavigation.ts",
    "./mobile/review/useReviewContextActions.ts",
    "./mobile/review/useReviewWorkspaceBinding.ts",
    "./mobile/review/useReviewEditorState.ts",
    "./mobile/review/ReviewModeSwitcher.tsx",
    "./mobile/review/ReviewMoreActions.tsx",
    "./mobile/review/ReviewContextButton.tsx",
    "./mobile/review/ReviewProjectCheckoutRow.tsx",
    "./mobile/review/DocumentView.tsx",
    "./mobile/review/useDocumentScrollRestoration.ts",
    "./mobile/review/documentViewTypes.ts",
    "./mobile/review/DocumentLoadErrorView.tsx",
    "./mobile/review/DocumentBodyContent.tsx",
    "./mobile/review/DocumentSymbolInspector.tsx",
    "./mobile/review/useDocumentSymbolInspect.ts",
    "./mobile/review/useDocumentBackgroundRefresh.ts",
    "./mobile/review/reviewMarkdownPreview.ts",
  ],
  "store.ts": [
    "./store.ts",
    "./store/types.ts",
    "./store/state.ts",
    "./store/replica.ts",
    "./store/workspace.ts",
    "./store/history.ts",
    "./store/queueCore.ts",
    "./store/queueRecovery.ts",
    "./store/queueActions.ts",
    "./store/currentTurnSend.ts",
    "./store/inbound.ts",
    "./store/connection.ts",
    "./store/inspectLegacyRecords.ts",
    "./store/sessionActions.ts",
  ],
} as const;

export async function readSplitSource(module: keyof typeof SPLIT_SOURCES): Promise<string> {
  const parts = await Promise.all(
    SPLIT_SOURCES[module].map((path) => readFile(new URL(path, import.meta.url), "utf8")),
  );
  // A split-out module repeats imports the original had once; keep only the
  // original module's imports so counts over the combined source still hold.
  return parts
    .map((part, index) => (index === 0 ? part : part.replace(/^import\b[\s\S]*?;\n/gm, "")))
    .join("\n");
}

/** One top-level declaration of a combined source: from `function name(` to
 *  the next top-level declaration, wherever the module split placed it. */
export function declarationSource(source: string, name: string): string {
  const start = source.indexOf(`function ${name}(`);
  if (start === -1) return "";
  const rest = source.slice(start + 1);
  const next = rest.search(/\n(?:export )?(?:async )?(?:function|const|let|class|type|interface) /);
  return source.slice(start, next === -1 ? source.length : start + 1 + next);
}

export function readAppSource(): Promise<string> {
  return readSplitSource("App.tsx");
}

export function readTranscriptSource(): Promise<string> {
  return readSplitSource("Transcript.tsx");
}

export function readComposerSource(): Promise<string> {
  return readSplitSource("Composer.tsx");
}

export function readReviewAppSource(): Promise<string> {
  return readSplitSource("mobile/review/ReviewApp.tsx");
}

test("each combined source includes every module split out of it", async () => {
  const app = await readAppSource();
  assert(app.includes("export function App("));
  assert(app.includes("export function SettingsShell("));
  assert(app.includes("export function SessionList("));
  const dialog = declarationSource(app, "CreateDialog");
  assert(dialog.length > 0 && !dialog.slice(1).includes("\nexport function "));
  const transcript = await readTranscriptSource();
  assert(transcript.includes("export function Transcript("));
  assert(transcript.includes("export function ToolDetailsBrowser("));
  const composer = await readComposerSource();
  assert(composer.includes("export function PendingPanel("));
  const review = await readReviewAppSource();
  assert(review.includes("export function DocumentView("));
});

export function readExploreSource(): Promise<string> {
  return readSplitSource("explore/ExploreSurface.tsx");
}

export function readProviderSurfaceSource(): Promise<string> {
  return readSplitSource("ProviderSurface.tsx");
}

export function readDesktopTopBarSource(): Promise<string> {
  return readSplitSource("desktop/DesktopTopBarControls.tsx");
}

export function readProviderManagementSource(): Promise<string> {
  return readSplitSource("ProviderManagement.tsx");
}

export function readDesktopCommandProviderSource(): Promise<string> {
  return readSplitSource("desktop/commands/DesktopCommandProvider.tsx");
}

export function readComposerTextareaSource(): Promise<string> {
  return readSplitSource("ComposerTextarea.tsx");
}

export function readComposerEditorSource(): Promise<string> {
  return readSplitSource("ComposerEditor.tsx");
}

export function readStoreSource(): Promise<string> {
  return readSplitSource("store.ts");
}
