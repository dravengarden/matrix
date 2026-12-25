/** Run an existing browser conformance fixture in an already running Chrome
 * over a loopback DevTools endpoint; isolation is described in cdp-fixture.ts.
 *
 * Usage: bun tools/cdp-browser-conformance.ts http://127.0.0.1:9223 <suite> [light|dark]
 */
import { join } from "node:path";
import { tmpdir } from "node:os";
import { randomUUID } from "node:crypto";
import { Command } from "./lib/command.ts";
import { readFile, rm, writeFile } from "node:fs/promises";
import { openFixturePage } from "./cdp-fixture.ts";

const endpoint = process.argv.slice(2)[0] ?? "";
const suite = process.argv.slice(2)[1] ?? "desktop-composer";
const themeMode = process.argv.slice(2)[2] ?? "light";
const ENTRIES: Readonly<Record<string, [string, number]>> = {
  "boot-snapshot": ["runBootSnapshotBrowserConformance", 4],
  "client-update": ["runClientUpdateFixture", 9],
  subscriptions: ["runSubscriptionsBrowserConformance", 155],
  "session-action-wait": ["runSessionActionWaitBrowserConformance", 12],
  "session-context": ["runSessionContextBrowserConformance", 146],
  "desktop-viewport": ["runDesktopViewportBrowserConformance", 22],
  "transcript-restore-deadline": ["runTranscriptRestoreDeadlineBrowserConformance", 2],
  "transcript-long-touch": ["runTranscriptLongTouchBrowserConformance", 1],
  "transcript-expansion-handoff": ["runTranscriptExpansionHandoffBrowserConformance", 1],
  "continuity-followups": ["runContinuityFollowupsBrowserConformance", 1],
  "reader-dock": ["runReaderDockBrowserConformance", 2],
  "mobile-session-switch": ["runMobileSessionSwitchBrowserConformance", 3],
  "loading-progress": ["runLoadingProgressBrowserConformance", 12],
  "review-context": ["runReviewContextBrowserConformance", 8],
  "review-compare": ["runReviewCompareBrowserConformance", 4],
  "info-metrics": ["runInfoMetricsBrowserConformance", 38],
  "about-layout": ["runAboutLayoutBrowserConformance", 15],
  "desktop-composer": ["runDesktopComposerBrowserConformance", 37],
  "desktop-composer-ime": ["runComposerImeBrowserConformance", 3],
  "option-popups": ["runOptionPopupBrowserConformance", 9],
  "desktop-palette": ["runDesktopPaletteBrowserConformance", 8],
  "draft-queue-lifecycle": ["runDraftQueueLifecycleBrowserConformance", 4],
  "draft-documents": ["runDraftDocumentsBrowserConformance", 12],
  "editor-plugin-sandbox": ["runEditorPluginSandboxBrowserConformance", 4],
  "managed-calls": ["runManagedCallsBrowserConformance", 16],
  "child-resume": ["runChildResumeBrowserConformance", 4],
  "session-fold": ["runSessionFoldBrowserConformance", 9],
  "sidebar-peek": ["runDesktopSidebarPeekBrowserConformance", 4],
  "startup-failed": ["runStartupFailedChildRowsBrowserConformance", 2],
  "session-move": ["runSessionMoveBrowserConformance", 4],
  "composer-surfaces": ["runComposerSurfacesBrowserConformance", 15],
  "message-documents": ["runMessageDocumentBrowserConformance", 3],
  "sheet-keyboard": ["runCoverKeyboardBrowserConformance", 4],
  "tool-inspector": ["runToolInspectorBrowserConformance", 14],
  "tool-rows": ["runToolRowBrowserConformance", 3],
  "transcript-glyphs": ["runTranscriptGlyphBrowserConformance", 6],
  "workspace-picker": ["runWorkspacePickerBrowserConformance", 11],
  "project-placement": ["runProjectPlacementBrowserConformance", 15],
  "session-maintenance": ["runSessionMaintenanceBrowserConformance", 8],
  "dormant-session": ["runDormantSessionBrowserConformance", 32],
  "outgoing-delivery": ["runOutgoingDeliveryBrowserConformance", 10],
  attention: ["runAttentionBrowserConformance", 13],
  elicitation: ["runElicitationBrowserConformance", 6],
  widgets: ["runWidgetsBrowserConformance", 17],
  subagents: ["runSubagentsBrowserConformance", 7],
  "background-line": ["runBackgroundLineBrowserConformance", 6],
  "background-tasks": ["runBackgroundTasksBrowserConformance", 12],
};
const selected = ENTRIES[suite];
if (!selected) throw new Error("unknown suite");
if (themeMode !== "light" && themeMode !== "dark") {
  throw new Error("unknown theme mode");
}
const [entry, expectedTests] = selected;

// The Draft suite installs the example editor plugin packed by the same tool
// authors use (see idb-browser-conformance.ts).
const files: Record<string, { type: string; body: Uint8Array }> = {};
// The widgets suite loads a published image the way the Controller serves it.
if (suite === "widgets") {
  files[`/api/artifacts/${"a".repeat(64)}.png`] = {
    type: "image/png",
    body: Buffer.from(
      "iVBORw0KGgoAAAANSUhEUgAAADAAAAAgCAIAAADbtmxLAAAAN0lEQVR4nO3OQQ0AMAgEMEQhDrETMxccjyYV0Op5p1R8ICQkJJQeCAkJCaUHQkJCQumBkJDQsg8DHDCIME5CwwAAAABJRU5ErkJggg==",
      "base64",
    ),
  };
}
if (suite === "draft-documents") {
  const packed = join(tmpdir(), `cowboy-${randomUUID()}.cowboy-plugin`);
  await writeFile(packed, "", { flag: "wx", mode: 0o600 });
  try {
    const pack = await new Command(process.execPath, {
      args: [
        "run",
        "--allow-read",
        `--allow-write=${packed}`,
        "tools/editor-plugin-pack.ts",
        "examples/editor-plugins/text-tools",
        packed,
      ],
      stdout: "null",
      stderr: "inherit",
    }).output();
    if (!pack.success) throw new Error("editor plugin pack failed");
    files["/editor-plugin.cowboy-plugin"] = {
      type: "application/json",
      body: await readFile(packed),
    };
  } finally {
    await rm(packed);
  }
}

const page = await openFixturePage(
  endpoint,
  suite === "background-line"
    ? "background-tasks"
    : suite === "draft-queue-lifecycle" || suite === "desktop-composer-ime"
      ? "desktop-composer"
      : suite === "sidebar-peek"
        ? "session-fold"
        : suite === "tool-rows"
          ? "tool-inspector"
          : suite === "continuity-followups" ||
              suite === "reader-dock" ||
              suite === "transcript-restore-deadline" ||
              suite === "transcript-long-touch" ||
              suite === "transcript-expansion-handoff"
            ? "desktop-viewport"
            : suite === "message-documents"
              ? "composer-surfaces"
              : suite === "child-resume"
                ? "managed-calls"
                : suite,
  (token) =>
    `<!doctype html><script>
localStorage.setItem("cowboy:theme-system-default-v1", "1");
localStorage.setItem("cowboy-theme-mode", ${JSON.stringify(themeMode)});
globalThis.CowboyDeviceProof = { proof: async () => "fixture", resetChallenge() {}, install() {} };
</script><script type="module">
let result;
try { const { ${entry} } = await import("/fixture.js"); result = { ok: true, tests: await ${entry}() }; }
catch (error) { result = { ok: false, error: String(error) }; }
await fetch("/report/${token}", { method: "POST", body: JSON.stringify(result) });
</script>`,
  files,
);
try {
  let timer: ReturnType<typeof setTimeout> | undefined;
  const result = (await Promise.race([
    page.report,
    new Promise((_, reject) => {
      timer = setTimeout(
        () => reject(new Error("browser conformance timed out")),
        suite === "draft-documents" ? 180_000 : 90_000,
      );
    }),
  ]).finally(() => clearTimeout(timer))) as {
    ok?: boolean;
    tests?: unknown[];
  } | null;
  if (
    result?.ok !== true ||
    !Array.isArray(result.tests) ||
    result.tests.length !== expectedTests
  ) {
    throw new Error(`browser conformance failed: ${JSON.stringify(result)}`);
  }
  console.log(
    JSON.stringify(
      {
        ok: true,
        suite,
        theme_mode: themeMode,
        browser: page.browser,
        endpoint,
        fixture_sha256: page.digest,
        isolation: "disposable browser context / intercepted fictitious origin / no credentials",
        tests: result.tests,
      },
      null,
      2,
    ),
  );
} finally {
  await page.close();
}
