// Use the same lock-pinned, checkout-local Vite builder as the product Web.
// No bundler download is permitted in the conformance network namespace.
import { build } from "../web/node_modules/vite/dist/node/index.js";

const outDir = process.argv[2];
const suite = process.argv[3] ?? "idb";
if (
  suite !== "rename" &&
  suite !== "desktop-palette" &&
  suite !== "desktop-viewport" &&
  suite !== "mobile-session-switch" &&
  suite !== "desktop-perf" &&
  suite !== "idb" &&
  suite !== "idb-outbox" &&
  suite !== "provider-ui" &&
  suite !== "provider-management" &&
  suite !== "plugin-lifecycle" &&
  suite !== "settings-recovery" &&
  suite !== "code-buffers" &&
  suite !== "code-buffer-context" &&
  suite !== "code-buffer-cleanup" &&
  suite !== "code-buffer-sync" &&
  suite !== "review-code" &&
  suite !== "review-document-refresh" &&
  suite !== "review-diff" &&
  suite !== "review-destination" &&
  suite !== "review-recovery" &&
  suite !== "workspace-extensions" &&
  suite !== "sheet-keyboard" &&
  suite !== "workspace-picker" &&
  suite !== "project-placement" &&
  suite !== "sign-in" &&
  suite !== "desktop-composer" &&
  suite !== "option-popups" &&
  suite !== "session-move" &&
  suite !== "session-fold" &&
  suite !== "startup-failed" &&
  suite !== "composer-surfaces" &&
  suite !== "draft-documents" &&
  suite !== "keyboard-acceptance" &&
  suite !== "editor-plugin-sandbox" &&
  suite !== "tool-inspector" &&
  suite !== "transcript-glyphs" &&
  suite !== "managed-calls" &&
  suite !== "session-maintenance" &&
  suite !== "dormant-session" &&
  suite !== "outgoing-delivery" &&
  suite !== "about-layout" &&
  suite !== "info-metrics" &&
  suite !== "review-context" &&
  suite !== "review-compare" &&
  suite !== "desktop-review" &&
  suite !== "delegation" &&
  suite !== "loading-progress" &&
  suite !== "subscriptions" &&
  suite !== "client-update" &&
  suite !== "session-context" &&
  suite !== "session-action-wait" &&
  suite !== "held-prompts" &&
  suite !== "boot-snapshot" &&
  suite !== "elicitation" &&
  suite !== "widgets" &&
  suite !== "widget-gallery" &&
  suite !== "attention" &&
  suite !== "subagents" &&
  suite !== "background-tasks"
) {
  throw new Error("unknown suite");
}
if (!outDir?.startsWith("/")) {
  throw new Error("expected an absolute fixture output directory");
}
const fixtureEntryUrl = (path, base) =>
  new URL(
    suite === "transcript-glyphs"
      ? "../web/src/transcript/transcriptGlyphBrowserConformance.tsx"
      : suite === "held-prompts"
        ? "../web/src/heldPromptsBrowserConformance.tsx"
        : suite === "session-action-wait"
          ? "../web/src/sessionActionWaitBrowserConformance.tsx"
          : suite === "widget-gallery"
            ? "../web/src/widgetGalleryBrowserFixture.tsx"
            : suite === "attention"
              ? "../web/src/desktop/attention/attentionBrowserConformance.tsx"
              : suite === "rename"
                ? "../web/src/rename/renameBrowserFixture.tsx"
                : suite === "desktop-palette"
                  ? "../web/src/desktop/commands/paletteBrowserConformance.tsx"
                  : suite === "delegation"
                    ? "../web/src/delegationBrowserConformance.tsx"
                    : suite === "option-popups"
                      ? "../web/src/desktop/optionPopupBrowserConformance.tsx"
                      : path,
    base,
  );

await build({
  root: new URL("../web", import.meta.url).pathname,
  configFile: false,
  // Dependency "use client" diagnostics can exceed the remote output budget.
  // Keep build failures visible; the runner reports the actual browser result.
  logLevel: "error",
  envDir: false,
  publicDir: false,
  define: {
    "process.env.NODE_ENV": JSON.stringify(
      suite === "rename" ||
        suite === "desktop-palette" ||
        suite === "desktop-viewport" ||
        suite === "mobile-session-switch" ||
        suite === "provider-ui" ||
        suite === "provider-management" ||
        suite === "plugin-lifecycle" ||
        suite === "settings-recovery" ||
        suite === "code-buffers" ||
        suite === "code-buffer-context" ||
        suite === "code-buffer-cleanup" ||
        suite === "code-buffer-sync" ||
        suite === "review-code" ||
        suite === "review-document-refresh" ||
        suite === "review-diff" ||
        suite === "review-destination" ||
        suite === "review-recovery" ||
        suite === "workspace-extensions" ||
        suite === "sheet-keyboard" ||
        suite === "workspace-picker" ||
        suite === "project-placement" ||
        suite === "desktop-composer" ||
        suite === "option-popups" ||
        suite === "session-move" ||
        suite === "session-fold" ||
        suite === "startup-failed" ||
        suite === "composer-surfaces" ||
        suite === "draft-documents" ||
        suite === "keyboard-acceptance" ||
        suite === "tool-inspector" ||
        suite === "transcript-glyphs" ||
        suite === "managed-calls" ||
        suite === "session-maintenance" ||
        suite === "dormant-session" ||
        suite === "outgoing-delivery" ||
        suite === "about-layout" ||
        suite === "info-metrics" ||
        suite === "delegation" ||
        suite === "loading-progress" ||
        suite === "review-context" ||
        suite === "review-compare" ||
        suite === "desktop-review" ||
        suite === "subscriptions" ||
        suite === "client-update" ||
        suite === "session-context" ||
        suite === "session-action-wait" ||
        suite === "held-prompts" ||
        suite === "elicitation" ||
        suite === "widget-gallery" ||
        suite === "attention" ||
        suite === "subagents" ||
        suite === "background-tasks"
        ? "development"
        : "production",
    ),
  },
  resolve: {
    // Match the product's app-shell peer resolution; Sheet crosses the Web /
    // component boundary and must use this checkout's UI singletons.
    dedupe: [
      "@cowboy/state-store",
      "react",
      "react-dom",
      "@mui/material",
      "@mui/icons-material",
      "@emotion/react",
      "@emotion/styled",
    ],
    alias: {
      "@cowboy/provider-ui": new URL("../components/provider-ui/src/index.ts", import.meta.url)
        .pathname,
      "@cowboy/provider-authoring": new URL(
        "../components/provider-authoring/index.ts",
        import.meta.url,
      ).pathname,
      "@cowboy/state-store/scope": new URL(
        "../components/state-store/owned-scope.ts",
        import.meta.url,
      ).pathname,
    },
  },
  build: {
    outDir,
    emptyOutDir: false,
    // The fixture serves one artifact: the app runtime's wasm rides inline.
    minify: false,
    // The runner serves this one file, so a shared chunk (CodeMirror's language
    // loaders, a lazily imported database) would be a module it cannot load.
    rolldownOptions: { output: { codeSplitting: false } },
    lib: {
      entry: fixtureEntryUrl(
        suite === "session-context"
          ? "../web/src/sessionContextBrowserConformance.tsx"
          : suite === "elicitation"
            ? "../web/src/elicitationBrowserConformance.tsx"
            : suite === "widgets"
              ? "../web/src/widgetsBrowserConformance.tsx"
              : suite === "subagents"
                ? "../web/src/subagentsBrowserConformance.tsx"
                : suite === "background-tasks"
                  ? "../web/src/backgroundTasksBrowserConformance.tsx"
                  : suite === "boot-snapshot"
                    ? "../web/src/bootSnapshotBrowserConformance.ts"
                    : suite === "client-update"
                      ? "../web/src/clientUpdateBrowserFixture.tsx"
                      : suite === "desktop-viewport" || suite === "mobile-session-switch"
                        ? "../web/src/desktopViewportBrowserConformance.tsx"
                        : suite === "desktop-perf"
                          ? "../web/src/desktopPerfBrowserFixture.tsx"
                          : suite === "loading-progress"
                            ? "../web/src/loadingProgressBrowserConformance.tsx"
                            : suite === "review-context"
                              ? "../web/src/reviewContextBrowserConformance.tsx"
                              : suite === "desktop-review"
                                ? "../web/src/desktop/review/desktopReviewBrowserFixture.tsx"
                                : suite === "review-compare"
                                  ? "../web/src/reviewContextBrowserConformance.tsx"
                                  : suite === "info-metrics"
                                    ? "../web/src/infoMetricsBrowserConformance.tsx"
                                    : suite === "outgoing-delivery"
                                      ? "../web/src/outgoingDeliveryBrowserConformance.tsx"
                                      : suite === "dormant-session"
                                        ? "../web/src/dormantSessionBrowserConformance.tsx"
                                        : suite === "subscriptions"
                                          ? "../web/src/subscriptionsBrowserConformance.tsx"
                                          : suite === "about-layout"
                                            ? "../web/src/aboutLayoutBrowserConformance.tsx"
                                            : suite === "session-maintenance"
                                              ? "../web/src/sessionMaintenanceBrowserConformance.tsx"
                                              : suite === "editor-plugin-sandbox"
                                                ? "../web/src/editorPlugins/editorPluginSandboxBrowserConformance.ts"
                                                : suite === "tool-inspector"
                                                  ? "../web/src/toolInspectorBrowserConformance.tsx"
                                                  : suite === "managed-calls"
                                                    ? "../web/src/managedCallsBrowserConformance.tsx"
                                                    : suite === "keyboard-acceptance"
                                                      ? "../web/src/desktop/keyboardAcceptanceFixture.tsx"
                                                      : suite === "draft-documents"
                                                        ? "../web/src/draftDocumentsBrowserConformance.tsx"
                                                        : suite === "session-fold" ||
                                                            suite === "startup-failed"
                                                          ? "../web/src/sessionFoldBrowserConformance.tsx"
                                                          : suite === "session-move"
                                                            ? "../web/src/sessionMoveBrowserConformance.tsx"
                                                            : suite === "composer-surfaces"
                                                              ? "../web/src/composerSurfacesBrowserConformance.tsx"
                                                              : suite === "desktop-composer"
                                                                ? "../web/src/desktopComposerBrowserConformance.tsx"
                                                                : suite === "sign-in"
                                                                  ? "../web/src/auth/signInBrowserConformance.tsx"
                                                                  : suite === "project-placement"
                                                                    ? "../web/src/projectPlacementBrowserConformance.tsx"
                                                                    : suite === "workspace-picker"
                                                                      ? "../web/src/workspacePickerBrowserConformance.tsx"
                                                                      : suite === "sheet-keyboard"
                                                                        ? "../web/src/coverKeyboardBrowserConformance.tsx"
                                                                        : suite ===
                                                                            "workspace-extensions"
                                                                          ? "../web/src/extensions/WorkspaceExtensionsBrowserConformance.tsx"
                                                                          : suite === "provider-ui"
                                                                            ? "../web/src/providerUiBrowserConformance.ts"
                                                                            : suite ===
                                                                                "provider-management"
                                                                              ? "../web/src/providerManagementBrowserConformance.ts"
                                                                              : suite ===
                                                                                  "plugin-lifecycle"
                                                                                ? "../web/src/pluginLifecycleBrowserConformance.ts"
                                                                                : suite ===
                                                                                    "settings-recovery"
                                                                                  ? "../web/src/settingsRecoveryBrowserConformance.ts"
                                                                                  : suite ===
                                                                                      "code-buffers"
                                                                                    ? "../web/src/codeBufferBrowserConformance.ts"
                                                                                    : suite ===
                                                                                        "code-buffer-context"
                                                                                      ? "../web/src/codeBufferContextBrowserConformance.ts"
                                                                                      : suite ===
                                                                                          "code-buffer-cleanup"
                                                                                        ? "../web/src/codeBufferCleanupBrowserConformance.tsx"
                                                                                        : suite ===
                                                                                            "code-buffer-sync"
                                                                                          ? "../web/src/codeBufferSynchronizationBrowserConformance.tsx"
                                                                                          : suite ===
                                                                                              "review-code"
                                                                                            ? "../web/src/reviewCodeBrowserConformance.tsx"
                                                                                            : suite ===
                                                                                                "review-document-refresh"
                                                                                              ? "../web/src/reviewDocumentRefreshBrowserConformance.tsx"
                                                                                              : suite ===
                                                                                                  "review-diff"
                                                                                                ? "../web/src/reviewDiffBrowserConformance.tsx"
                                                                                                : suite ===
                                                                                                    "review-destination"
                                                                                                  ? "../web/src/reviewDestinationBrowserConformance.tsx"
                                                                                                  : suite ===
                                                                                                      "review-recovery"
                                                                                                    ? "../web/src/reviewRecoveryBrowserConformance.tsx"
                                                                                                    : suite ===
                                                                                                        "idb-outbox"
                                                                                                      ? "../web/src/idbOutboxBrowserConformance.ts"
                                                                                                      : "../web/src/idbBrowserConformance.ts",
        import.meta.url,
      ).pathname,
      formats: ["es"],
      fileName: () => "fixture.js",
    },
  },
});
