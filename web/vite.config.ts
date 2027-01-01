import { dirname, resolve } from "node:path";
import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { defineConfig } from "vite";
import react from "@vitejs/plugin-react";
import { splashLoadingCss } from "../components/app-shell/loading";
import { EDITOR_PLUGIN_SANDBOX_BOOT, EDITOR_PLUGIN_SANDBOX_BOOT_ID } from "./src/editorPlugins/sandboxBoot";
import { checkedBootAssets, commonLanguages, looseStylesheets, readingAssetPaths, repeatedReads, startAssetPaths } from "./bootAssets";
import { productName } from "./productName";

const webRoot = dirname(fileURLToPath(import.meta.url));

// In dev, proxy the WebSocket + health endpoints to a locally running daemon
// (`cowboy serve`). Override the target with COWBOY_DEV_BACKEND.
const devBackend = process.env.COWBOY_DEV_BACKEND ?? "http://127.0.0.1:3333";

const groups = new Map<string, string>();
const queueActions = resolve(webRoot, "src/store/queueActions.ts");
const turnSend = resolve(webRoot, "src/store/currentTurnSend.ts");
const steerQueue = resolve(webRoot, "steerQueue.ts");
const storeEntry = resolve(webRoot, "src/store.ts");
const queueRecovery = resolve(webRoot, "src/store/queueRecovery.ts");
const queueCore = resolve(webRoot, "src/store/queueCore.ts");
// Who sends a text, what it imports and what stands between them.
const composer = resolve(webRoot, "src/composer/useComposerDraftController.ts");
const presses = [
  [resolve(webRoot, "src/composer/ComposerWorkspaceStack.tsx"), "../TurnStatusOverlay", resolve(webRoot, "questionSlot.tsx")],
  [resolve(webRoot, "src/desktop/attention/DesktopAttentionRequestCard.tsx"), "../DesktopApprovalDockView", resolve(webRoot, "questionDock.tsx")],
  [resolve(webRoot, "src/draftStore.ts"), "./draftRestore", resolve(webRoot, "draftArrival.ts")],
  [composer, "./draftHandOff", resolve(webRoot, "composerDraft.ts")],
  [composer, "../draftStore", resolve(webRoot, "composerDraft.ts")],
  [storeEntry, "./store/queueActions", resolve(webRoot, "press.ts")],
  [queueActions, "./queueCore", resolve(webRoot, "pressedCore.ts")],
  [queueRecovery, "./queueCore", resolve(webRoot, "pressedCore.ts")],
  [queueCore, "../queueMutationCommand", resolve(webRoot, "pressedCommand.ts")],
  // What a press may count as seen: only what the page took over.
  [storeEntry, "./store/inbound", resolve(webRoot, "shown.ts")],
  [resolve(webRoot, "src/store/connection.ts"), "./inbound", resolve(webRoot, "shown.ts")],
  [resolve(webRoot, "src/store/state.ts"), "../replica", resolve(webRoot, "shownReplica.ts")],
] as const;
const listOrdering = resolve(webRoot, "src/sessions/useSessionListOrdering.ts");
const sidebarArrivals = resolve(webRoot, "sidebarArrivals.ts");
const fuzzyScore = resolve(webRoot, "src/ui/workbench/fuzzyScore.ts");
const pinyinLater = resolve(webRoot, "pinyinLater.ts");
const laterParts = [
  [fuzzyScore, "./fuzzyPinyin", pinyinLater],
  [resolve(webRoot, "src/app/AppDialogsHost.tsx"), "../SettingsShell", resolve(webRoot, "settingsLater.tsx")],
  [resolve(webRoot, "src/documents/WorkspaceDraft.tsx"), "./DraftEditor", resolve(webRoot, "draftEditorLater.tsx")],
  [resolve(webRoot, "src/app/AppMainPaneBody.tsx"), "../mobile/MobileComposer", resolve(webRoot, "composerLater.tsx")],
  [resolve(webRoot, "src/composer/ComposerSessionControls.tsx"), "../ComposerSheet", resolve(webRoot, "sessionSettingsLater.tsx")],
  [resolve(webRoot, "src/transcript/TranscriptEmptyViews.tsx"), "../SessionStartSettings", resolve(webRoot, "sessionSettingsLater.tsx")],
  [resolve(webRoot, "src/app/AppTopBar.tsx"), "../desktop/tiling/DesktopPinnedDocPill", resolve(webRoot, "pinnedDocLater.tsx")],
  [resolve(webRoot, "src/main.tsx"), "./editorExtensions/EditorExtensionsDialog", resolve(webRoot, "editorExtensionsLater.tsx")],
  [resolve(webRoot, "src/composer/ComposerOverlays.tsx"), "../ComposerSheet", resolve(webRoot, "src/composerSheet/ComposerSheetControls.tsx")],
  // These buttons do not need the message field they were exported beside.
  [resolve(webRoot, "src/app/AppTopBar.tsx"), "../Composer", resolve(webRoot, "src/composer/ComposerSessionControls.tsx")],
  [resolve(webRoot, "src/composer/ComposerSessionControls.tsx"), "../ComposerTextarea", resolve(webRoot, "touchComposer.ts")],
  [resolve(webRoot, "src/desktop/useDesktopSessionActions.tsx"), "../Composer", resolve(webRoot, "src/composer/ComposerSessionControls.tsx")],
] as const;
const usesPinyin = `import { usePinyin } from ${JSON.stringify(pinyinLater)};\n`;
const notesPinyin = `import { searchNote } from ${JSON.stringify(pinyinLater)};\n`;
const laterChanges = new Map<string, readonly (readonly [string, string])[]>([
  [resolve(webRoot, "src/mobile/review/MobileReviewPage.tsx"), [
    ['import { openMobileProduct }', `import { review } from ${JSON.stringify(resolve(webRoot, "reviewLater.ts"))};\nimport { openMobileProduct }`],
    ['  const module = await import("./ReviewApp");', "  const module = await review.here();"],
    ["  return (\n    <MobileReviewBoundary>", "  if (props.active) review.want();\n  return (\n    <MobileReviewBoundary>"],
  ]],
  [resolve(webRoot, "src/main.tsx"), [
    ['    : await import("./mobile/MobileApp");', '    : (await Promise.all([import("./mobile/MobileApp"), composerBeforeApp()]))[0];'],
    ['import { rememberBootSurface }', `import { composerBeforeApp } from ${JSON.stringify(resolve(webRoot, "composerPart.ts"))};\nimport { rememberBootSurface }`],
  ]],
  [resolve(webRoot, "src/app/AppDialogsHost.tsx"), [
    ["import { type DraftFlush }", "import type { DraftFlush }"],
  ]],
  // The message field does without the settings it passes on.
  [resolve(webRoot, "src/Composer.tsx"), [
    ['export { SessionProviderSection } from "./ComposerSheet";\n', ""],
  ]],
  // An answer without the dictionary is not kept.
  [fuzzyScore, [
    ['import { pinyinFields } from "./fuzzyPinyin";', 'import { pinyinFields, pinyinHere } from "./fuzzyPinyin";'],
    ["  field.pinyin = prepared;", "  if (pinyinHere()) field.pinyin = prepared;"],
  ]],
  [resolve(webRoot, "src/ui/workbench/FuzzyPicker.tsx"), [
    ['import { type FuzzyRankableItem,', usesPinyin + 'import { type FuzzyRankableItem,'],
    ["  const search = useMemo(\n", "  const pinyin = usePinyin();\n  const search = useMemo(\n"],
    ["    [items, now],\n  );\n  const state =", "    [items, now, pinyin],\n  );\n  const state ="],
  ]],
  [resolve(webRoot, "src/desktop/commands/usePaletteNavigation.ts"), [
    ["function usePaletteSearch(", usesPinyin + "function usePaletteSearch("],
    ["  const search = useMemo(\n", "  const pinyin = usePinyin();\n  const search = useMemo(\n"],
    ["    [items, openedAt, frecency],", "    [items, openedAt, frecency, pinyin],"],
  ]],
  [resolve(webRoot, "src/ui/workbench/FuzzyPickerViews.tsx"), [
    ['import { formatRecentAge } from "./fuzzyScore";', notesPinyin + 'import { formatRecentAge } from "./fuzzyScore";'],
    ["            Try fewer words, another scope (Tab), or remove a filter\n", '            {searchNote("Try fewer words, another scope (Tab), or remove a filter")}\n'],
  ]],
  [resolve(webRoot, "src/ui/workbench/FuzzyPickerCompactRows.tsx"), [
    ['import type { FuzzySearchResult } from "./fuzzyScore";', notesPinyin + 'import type { FuzzySearchResult } from "./fuzzyScore";'],
    ["            Try fewer words or another scope.\n", '            {searchNote("Try fewer words or another scope.")}\n'],
  ]],
]);
const readingFonts = resolve(webRoot, "src/fonts.ts");
/** Names the file of a font's stylesheet that nearly every text needs. */
function fontFile(css: string): string {
  const [, folder, name, sheet] = /^((?:@[\w-]+\/)([\w-]+))\/([\w-]+)\.css$/.exec(css) ?? [];
  if (!sheet) throw new Error("Unknown reading font: " + css);
  const part = sheet.startsWith("chinese-") ? sheet : `latin-${sheet}`;
  return `${folder}/files/${name}-${part}-normal.woff2?url`;
}
const workbenchEditor = "/ui/workbench/DraftEditor.tsx";
const shellEntries = [
  ["auth/passkeyExternalPage.ts", "shared-auth"],
  ["admin/main.tsx", "shared-admin"],
  ["main.tsx", "core"],
  // Only what both surfaces share (below).
  ["desktop/DesktopApp.tsx", "app"],
  ["mobile/MobileApp.tsx", "mobile"],
  // These import the editor. A phone reads them after the text (composerLater.tsx).
  ["mobile/MobileComposer.tsx", "composer"],
  ["documents/DraftEditor.tsx", "composer"],
  ["ComposerSheet.tsx", "session-settings"],
  ["SessionStartSettings.tsx", "session-settings"],
  ["desktop/DesktopApp.tsx", "desktop"],
  ["desktop/tiling/DesktopCockpitShell.tsx", "cockpit"],
] as const;

export default defineConfig({
  build: {
    // Built SPA is embedded into the cowboy binary via rust-embed (folder =
    // "web/dist"); see src/server.rs.
    outDir: "dist",
    emptyOutDir: true,
    // Mobile-first: keep initial entry chunk small (<250 KB pre-gzip) by
    // splitting heavy libs into their own chunks. The browser parallelises
    // chunk fetches, and the syntax-highlighter chunk only loads once a
    // message bubble renders (Markdown is React.lazy'd).
    rollupOptions: {
      treeshake: {
        // This workbench re-export has no registration side effects. The
        // shared UI barrel must not initialize CodeMirror for every reader.
        moduleSideEffects: (id) => !id.endsWith(workbenchEditor),
      },
      input: {
        main: resolve(webRoot, "index.html"),
        admin: resolve(webRoot, "admin.html"),
        passkey: resolve(webRoot, "passkey.html"),
      },
      output: {
        codeSplitting: {
          includeDependenciesRecursively: false,
          groups: [
            { name: "react-vendor", priority: 10, test: /\/node_modules\/(react|react-dom|scheduler)\// },
            { name: "preload", priority: 10, test: /vite\/preload-helper|\/web\/lazyParts\.ts$|\.woff2\?url$/ },
            { name: "babel-runtime", priority: 10, test: /\/node_modules\/@babel\/runtime\// },
            { name: "mui", test: /\/node_modules\/(@mui|@emotion)\// },
            // Shell and JSON are part of every conversation (cowboyShellGrammar.ts).
            { name: "languages", priority: 7, test: commonLanguages },
            { name: "languages-rare", priority: 6, test: /\/node_modules\/refractor\/lang\/(?!(bash|json)\.js)/ },
            { name: "highlighter", priority: 5, includeDependenciesRecursively: true, test: /\/node_modules\/(react-syntax-highlighter|refractor|highlight\.js|prismjs)\// },
            // Markdown embeds HTML, CSS and JS parsers. Keep their static dependencies
            // together with Lezer to prevent a parser ↔ editor initialization cycle.
            { name: "editor", test: /\/node_modules\/(@codemirror\/(lang-(markdown|html|javascript|css)|(?!language-data|lang-|legacy-modes)[^/]+)|@uiw\/(react-codemirror|codemirror-extensions-basic-setup)|@lezer\/(common|highlight|lr|markdown|html|javascript|css)|crelt|style-mod|w3c-keyname)\// },
            { name: "markdown", includeDependenciesRecursively: true, test: /\/node_modules\/(react-markdown|remark[^/]*|rehype[^/]*|micromark[^/]*|mdast[^/]*|hast[^/]*|unified)\// },
            {
              // Coalesce shared local modules by the earliest static shell
              // that reaches them. Leave entry modules, dynamic imports and
              // vendor dependencies to Rolldown to preserve evaluation order.
              debugName: "shell",
              minShareCount: 2,
              name(id, ctx) {
                if (!groups.size) {
                  const local = (root: string, stop: (id: string) => boolean): Set<string> => {
                    const found = new Set<string>();
                    const imports = (id: string) => ctx.getModuleInfo(id)?.importedIds ?? [];
                    const pending = [...imports(resolve(webRoot, "src", root))];
                    while (pending.length) {
                      const next = pending.pop()!;
                      if (found.has(next) || stop(next) || next.includes("node_modules") || !next.startsWith("/")) continue;
                      if (next.endsWith(workbenchEditor)) continue;
                      found.add(next);
                      pending.push(...imports(next));
                    }
                    return found;
                  };
                  const phone = local("mobile/MobileApp.tsx", () => false);
                  for (const [root, name] of shellEntries) {
                    const stop = (id: string): boolean => groups.has(id) || (name === "app" && !phone.has(id));
                    for (const module of local(root, stop)) groups.set(module, name);
                  }
                }
                return groups.get(id);
              },
            },
          ],
        },
      },
    },
    chunkSizeWarningLimit: 800,
  },
  // App-shell components share the application's React/MUI/Emotion singletons.
  // Keep the dedupe contract explicit so future plugin-facing component entry
  // points cannot introduce a second renderer instance.
  resolve: {
    // Keep the shared reader unchanged. Only bold Chinese serif needs
    // Fontsource's unicode-range sheet instead of the whole 1.56 MB face.
    alias: {
      "@fontsource/noto-serif-sc/chinese-simplified-700.css": "@fontsource/noto-serif-sc/700.css",
    },
    dedupe: [
      // File-linked state components share the Web owner's exact peer package.
      // Resolve runtime subpaths from web/node_modules, not a sibling checkout
      // or a component-local ambient dependency tree.
      "@cowboy/state-store",
      "react",
      "react-dom",
      "@mui/material",
      "@mui/icons-material",
      "@emotion/react",
      "@emotion/styled",
    ],
  },
  plugins: [
    {
      name: "matrix-device-boot",
      enforce: "pre",
      transform(code, id) {
        if (id !== resolve(webRoot, "src/auth/ProductAuthGate.tsx")) return;
        const boot = "const boot = bootAuthDecision();";
        if (!code.includes(boot)) throw Error("Missing cached identity decision");
        // The new adapter has checked the local owner. Use the page's offline
        // decision even on a phone that still reports a network connection.
        return code.replace(boot, "const boot = bootAuthDecision(undefined, undefined, newServiceOnly() ? false : undefined);");
      },
    },
    {
      name: "matrix-product-name",
      enforce: "pre",
      transform(code, id) {
        const root = webRoot + "/src/";
        if (!id.startsWith(root)) return;
        const updated = productName(id.slice(root.length), code);
        if (updated !== code) return updated;
      },
    },
    {
      name: "matrix-selection-reviewer",
      enforce: "pre",
      transform(code, id) {
        const mobile = id === resolve(webRoot, "src/mobile/review/DocumentView.tsx");
        if (!mobile && id !== resolve(webRoot, "src/desktop/review/DesktopReviewDocument.tsx")) return;
        const anchor = mobile ? "{lineSelection && onSendSelection && (" : "<DelegateButtons delegation={delegation} />";
        if (code.split(anchor).length !== 2) this.error("Review action moved");
        const label = mobile
          ? "{lineSelection && onSendSelection && onExplainSelection && <ReviewModel session={sessionId} />}"
          : "<ReviewModel session={agentSessionId} />";
        return 'import { ReviewModel } from "../../../ReviewModel";\n' + code.replace(anchor, mobile ? label + anchor : anchor + label);
      },
    },
    {
      name: "matrix-waiting-decision",
      enforce: "pre",
      transform(code, id) {
        if (id !== resolve(webRoot, "src/main.tsx")) return;
        const host = "<SessionActionWaitDialog />";
        if (!code.includes(host)) throw new Error("Missing session dialog host");
        return 'import { WaitingDecision } from "../WaitingDecision";\n' +
          code.replace(host, host + "<WaitingDecision />");
      },
    },
    {
      name: "matrix-trash-copy",
      enforce: "pre",
      transform(code, id) {
        // Keep the page's components and deletion controls. Supply copy only.
        if (id === resolve(webRoot, "src/SessionTrashSheets.tsx")) {
          const item = "{trashDeleteConfirmationCopy(row, descendants)}";
          const all = /[{](`[^\n]+ folders are deleted now[.] This cannot be undone[.]`)[}]/;
          if (!code.includes(item) || !all.test(code)) this.error("Trash confirmation changed");
          return 'import { checkoutCopy } from "../checkoutText";\n' +
            code.replace(item, "{checkoutCopy(trashDeleteConfirmationCopy(row, descendants))}")
              .replace(all, "{checkoutCopy($1)}");
        }
        if (id === resolve(webRoot, "src/SessionTrash.tsx")) {
          const open = "const open = expanded.has(TRASH_ROOT_KEY);";
          const root = code.indexOf("data-session-trash-root");
          const text = code.indexOf("<ListItemText", root);
          if (!code.includes(open) || root < 0 || text < 0) this.error("Trash root changed");
          return 'import { useCheckoutStatus } from "../checkoutText";\n' +
            (code.slice(0, text) + code.slice(text).replace("<ListItemText", "<ListItemText secondary={checkoutStatus || undefined}"))
              .replace(open, open + " const checkoutStatus = useCheckoutStatus(open);");
        }
        return null;
      },
    },
    {
      name: "matrix-steer-queue",
      enforce: "pre",
      resolveId(source, importer) {
        if ((source === "../queueWire" && importer === resolve(webRoot, "src/store/queueRecovery.ts")) ||
            (source === "../wrapUpDelivery" && importer === resolve(webRoot, "src/pending/PendingRowReadView.tsx")))
          return resolve(webRoot, "steerDraft.ts");
        if (importer === queueActions && source === "./queueRecovery") return resolve(webRoot, "checkedPrompt.ts");
        if (importer === turnSend && (source === "./queueActions" || source === "./queueRecovery"))
          return steerQueue;
        return null;
      },
      generateBundle() {
        // A renamed import must not silently re-enable automatic queueing.
        const imports = this.getModuleInfo(turnSend)?.importedIds;
        if (!imports) return;
        const bypass = imports.some((id) => /\/store\/queue(Actions|Recovery)\.ts$/.test(id));
        if (bypass || !imports.includes(steerQueue))
          this.error("Current-turn fallback bypasses the Steer queue guard");
        for (const file of ["src/store/queueRecovery.ts", "src/pending/PendingRowReadView.tsx"]) {
          const deps = this.getModuleInfo(resolve(webRoot, file))?.importedIds;
          if (!deps?.includes(resolve(webRoot, "steerDraft.ts")))
            this.error(`Steer draft explanation bypassed in ${file}`);
        }
      },
    },
    {
      name: "matrix-composer-restore",
      enforce: "pre",
      transform(code, id) {
        if (id !== composer) return;
        const open = "subscribeDraftRestore(sessionId, (restored) => {";
        const cleanup = "if (!restoredIds.has(token.id)";
        const close = "editorRef.current?.refreshImages();\n      }),";
        const remove = "const removeAttachment = (id: string): void => {";
        for (const anchor of [open, cleanup, close, remove]) {
          if (code.split(anchor).length !== 2) this.error("Composer restore effect changed");
        }
        return 'import { removeCardToken } from "../../composerDraft";\n' + code
          .replace(remove, remove + "\n    removeCardToken(id, draftText.read(), editorRef.current, setText);")
          .replace(open, "subscribeDraftRestore(sessionId, (restored, allowCleanup = true) => {")
          .replace(cleanup, "if (allowCleanup && !restoredIds.has(token.id)")
          .replace(close, "editorRef.current?.refreshImages();\n      }, seed.attachments, attachmentsRef.current),");
      },
    },
    {
      // What the first conversation does not need (later.ts).
      name: "matrix-later",
      enforce: "pre",
      resolveId(source, importer) {
        return laterParts.find(([from, name]) => importer === from && source === name)?.[2] ?? null;
      },
      transform(code, id) {
        if (id === readingFonts) {
          const files: string[] = [];
          code = code.replace(/import\("(@fontsource[^"]+)"\)/g, (load, css: string) =>
            `readingFont(() => ${load}, fontFile${String(files.push(fontFile(css)))})`);
          if (files.length !== 11) this.error("The reading fonts have changed");
          return [
            `import { readingFont } from ${JSON.stringify(resolve(webRoot, "fontsLater.ts"))};`,
            ...files.map((file, index) => `import fontFile${String(index + 1)} from ${JSON.stringify(file)};`),
            code,
          ].join("\n");
        }
        const changes = laterChanges.get(id);
        if (!changes) return null;
        for (const [text, changed] of changes) {
          if (code.split(text).length !== 2) this.error("A later part has lost its place: " + text);
          code = code.replace(text, () => changed);
        }
        return code;
      },
      generateBundle() {
        for (const [from, name, later] of laterParts) {
          const imports = this.getModuleInfo(from)?.importedIds;
          if (imports && !imports.includes(later)) this.error("A later part is back in the start: " + name);
        }
      },
    },
    {
      name: "matrix-highlighter",
      enforce: "pre",
      resolveId(source) {
        return source === "react-syntax-highlighter" ? resolve(webRoot, "highlighter.ts") : null;
      },
    },
    {
      name: "matrix-press-order",
      enforce: "pre",
      resolveId(source, importer) {
        return presses.find(([from, name]) => importer === from && source === name)?.[2] ?? null;
      },
      generateBundle() {
        for (const [from, name, wrapper] of presses) {
          const imports = this.getModuleInfo(from)?.importedIds;
          if (imports && !imports.includes(wrapper))
            this.error("A text leaves without its press: " + name);
        }
      },
    },
    {
      name: "matrix-sidebar-arrivals",
      enforce: "pre",
      resolveId(source, importer) {
        return importer === listOrdering && source === "./useDeferredSidebarOrder" ? sidebarArrivals : null;
      },
      generateBundle() {
        const imports = this.getModuleInfo(listOrdering)?.importedIds;
        if (imports && !imports.includes(sidebarArrivals))
          this.error("The session list bypasses the return from Trash");
      },
    },
    {
      name: "cowboy-splash-loading",
      transformIndexHtml: () => [{ tag: "style", children: splashLoadingCss, injectTo: "head" as const }],
    },
    {
      name: "cowboy-device-proof-worker",
      generateBundle() {
        this.emitFile({
          type: "asset",
          fileName: "device-proof.js",
          source: readFileSync(resolve(webRoot, "device-proof.js"), "utf8"),
        });
      },
    },
    react(),
    {
      name: "cowboy-lazy-parts",
      apply: "build",
      transform(code, id) {
        if (!id.includes("vite/preload-helper")) return null;
        return { code: repeatedReads(looseStylesheets(code), resolve(webRoot, "lazyParts.ts")), map: null };
      },
    },
    {
      // The service worker promotes a freshly deployed shell only after the
      // assets it needs to paint are cached (web/public/sw.js). The document
      // names its entry and static preloads, but the app surfaces are lazy
      // chunks (including Desktop's nested Cockpit and the small recovery
      // facades), so list their static and CSS closure for both surfaces.
      name: "cowboy-boot-assets",
      buildStart() {
        groups.clear();
      },
      apply: "build",
      transformIndexHtml: {
        order: "post",
        handler(html, ctx): string {
          if (!ctx.bundle || !ctx.filename.endsWith("index.html")) return html;
          const chunks = Object.values(ctx.bundle).filter((output) => output.type === "chunk");
          const list = (id: string, assets: readonly string[] | string[][]): string =>
            `<script type="application/json" id="${id}">${JSON.stringify(assets)}</script>`;
          return html.replace(
            "</head>",
            `${list("start-files", startAssetPaths(chunks))}${list("cowboy-boot-assets", checkedBootAssets(chunks))}${list("cowboy-reading-assets", readingAssetPaths(chunks))}</head>`,
          );
        },
      },
    },
    {
      // Never executed here. Its hash in the served CSP is what lets the same
      // text run inside the srcdoc sandbox (src/editorPlugins/sandboxBoot.ts).
      name: "cowboy-editor-sandbox-boot",
      apply: "build",
      transformIndexHtml: {
        order: "post",
        handler(html, ctx): string {
          if (!ctx.filename.endsWith("index.html")) return html;
          return html.replace(
            "</head>",
            () =>
              `<script type="text/plain" id="${EDITOR_PLUGIN_SANDBOX_BOOT_ID}">${EDITOR_PLUGIN_SANDBOX_BOOT}</script></head>`,
          );
        },
      },
    },
    {
      name: "cowboy-admin-routes",
      configureServer(server) {
        server.middlewares.use((request, _response, next) => {
          const url = request.url?.split("?")[0] ?? "";
          if (url === "/admin" || url === "/admin/" || url.startsWith("/admin/")) {
            request.url = "/admin.html";
          }
          next();
        });
      },
    },
  ],
  server: {
    fs: { allow: [".", ".."] },
    proxy: {
      "/ws": { target: devBackend, ws: true },
      "/healthz": devBackend,
      "/version": devBackend,
      "/api": { target: devBackend, ws: true },
    },
  },
});
