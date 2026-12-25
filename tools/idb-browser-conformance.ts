/** Invoked by the loopback-only just recipe, with a pinned browser executable.
 * No normal browser profile, auth, environment or product endpoint is used.
 */
import { type FixtureServer, serveFixture } from "./lib/http-server.ts";
import { type ChildProcess, Command } from "./lib/command.ts";
import { join } from "node:path";
import { tmpdir } from "node:os";
import { mkdir, mkdtemp, readFile, rm } from "node:fs/promises";
const browser = process.argv.slice(2)[0];
const chromium = browser?.endsWith("/bin/chromium");
// Closed fixture selector; this runner never opens the deployed application.
const suite = process.argv.slice(2)[1] ?? "idb";
const themeMode = process.argv.slice(2)[2] ?? "light";
if (themeMode !== "light" && themeMode !== "dark") {
  throw new Error("unknown theme mode");
}
// Keep exact completion counts beside the entry point. An alias may share a
// bundle, but never its success count. New suites must opt into this gate.
const ENTRIES: Readonly<Record<string, [string, number, string?]>> = {
  idb: ["runIdbBrowserConformance", 8],
  "idb-outbox": ["runIdbOutboxBrowserConformance", 16],
  "provider-ui": ["runProviderUiBrowserConformance", 6],
  "provider-management": ["runProviderManagementBrowserConformance", 6],
  "plugin-lifecycle": ["runPluginLifecycleBrowserConformance", 6],
  "settings-recovery": ["runSettingsRecoveryBrowserConformance", 9],
  "code-buffers": ["runCodeBufferBrowserConformance", 24],
  "code-buffer-context": ["runCodeBufferContextBrowserConformance", 6],
  "code-buffer-cleanup": ["runCodeBufferCleanupBrowserConformance", 7],
  "code-buffer-sync": ["runCodeBufferSynchronizationBrowserConformance", 9],
  "review-code": ["runReviewCodeBrowserConformance", 6],
  "review-document-refresh": ["runReviewDocumentRefreshBrowserConformance", 5],
  "review-diff": ["runReviewDiffBrowserConformance", 8],
  "review-destination": ["runReviewDestinationBrowserConformance", 10],
  "review-recovery": ["runReviewRecoveryBrowserConformance", 17],
  "workspace-extensions": ["runWorkspaceExtensionsBrowserConformance", 25],
  "sheet-keyboard": ["runCoverKeyboardBrowserConformance", 4],
  "workspace-picker": ["runWorkspacePickerBrowserConformance", 11],
  "project-placement": ["runProjectPlacementBrowserConformance", 15],
  "sign-in": ["runSignInBrowserConformance", 5],
  "desktop-composer": ["runDesktopComposerBrowserConformance", 37],
  "desktop-composer-ime": ["runComposerImeBrowserConformance", 3, "desktop-composer"],
  "continuity-followups": ["runContinuityFollowupsBrowserConformance", 1, "desktop-viewport"],
  "streamed-message": ["runStreamedMessageBrowserConformance", 4, "desktop-viewport"],
  "reader-dock": ["runReaderDockBrowserConformance", 2, "desktop-viewport"],
  "successor-switch": ["runSuccessorSwitchBrowserConformance", 4, "desktop-viewport"],
  "mobile-successor-switch": ["runMobileSuccessorSwitchBrowserConformance", 4, "desktop-viewport"],
  "transcript-expansion-handoff": [
    "runTranscriptExpansionHandoffBrowserConformance",
    1,
    "desktop-viewport",
  ],
  "option-popups": ["runOptionPopupBrowserConformance", 9],
  "desktop-palette": ["runDesktopPaletteBrowserConformance", 8],
  rename: ["runRenameBrowserConformance", 6],
  "session-move": ["runSessionMoveBrowserConformance", 4],
  "session-fold": ["runSessionFoldBrowserConformance", 9],
  "sidebar-peek": ["runDesktopSidebarPeekBrowserConformance", 4, "session-fold"],
  "startup-failed": ["runStartupFailedChildRowsBrowserConformance", 2],
  "draft-documents": ["runDraftDocumentsBrowserConformance", 12],
  "editor-plugin-sandbox": ["runEditorPluginSandboxBrowserConformance", 4],
  "managed-calls": ["runManagedCallsBrowserConformance", 16],
  "child-resume": ["runChildResumeBrowserConformance", 8, "managed-calls"],
  "background-line": ["runBackgroundLineBrowserConformance", 6, "background-tasks"],
  "background-tasks": ["runBackgroundTasksBrowserConformance", 12],
  "session-maintenance": ["runSessionMaintenanceBrowserConformance", 9],
  "dormant-session": ["runDormantSessionBrowserConformance", 32],
  "outgoing-delivery": ["runOutgoingDeliveryBrowserConformance", 11],
  "about-layout": ["runAboutLayoutBrowserConformance", 15],
  "info-metrics": ["runInfoMetricsBrowserConformance", 38],
  "review-context": ["runReviewContextBrowserConformance", 8],
  "review-compare": ["runReviewCompareBrowserConformance", 4],
  subscriptions: ["runSubscriptionsBrowserConformance", 155],
  "held-prompts": ["runHeldPromptsBrowserConformance", 10],
  "session-action-wait": ["runSessionActionWaitBrowserConformance", 12],
  "session-context": ["runSessionContextBrowserConformance", 146],
  delegation: ["runDelegationBrowserConformance", 17],
  "tool-rows": ["runToolRowBrowserConformance", 3, "tool-inspector"],
  "transcript-glyphs": ["runTranscriptGlyphBrowserConformance", 6],
  "tool-inspector": ["runToolInspectorBrowserConformance", 14],
  "composer-surfaces": ["runComposerSurfacesBrowserConformance", 15],
  "message-documents": ["runMessageDocumentBrowserConformance", 3, "composer-surfaces"],
  elicitation: ["runElicitationBrowserConformance", 6],
  widgets: ["runWidgetsBrowserConformance", 17],
  attention: ["runAttentionBrowserConformance", 13],
};
const selected = Object.hasOwn(ENTRIES, suite) ? ENTRIES[suite] : undefined;
if (!selected) throw new Error("unknown suite");
const [entry, expectedTests, fixtureSuite = suite] = selected;
if (!browser?.startsWith("/nix/store/") || (!browser.endsWith("/bin/firefox") && !chromium)) {
  throw new Error("pass an absolute pinned /nix/store browser /bin/firefox or /bin/chromium path");
}
const temporary = await mkdtemp(join(tmpdir(), "cowboy-idb-browser-"));
let child: ChildProcess | undefined;
let server: FixtureServer | undefined;
let deadline: ReturnType<typeof setTimeout> | undefined;
try {
  const bundle = `${temporary}/fixture.js`;
  const built = await new Command("node", {
    args: ["tools/idb-browser-bundle.mjs", temporary, fixtureSuite],
    stdout: "null",
    stderr: "inherit",
  }).output();
  if (!built.success) throw new Error("browser fixture bundle failed");
  const script = await readFile(bundle, "utf8");
  // The Draft suite installs the example editor plugin from a file packed by
  // the same tool authors use, so packaging is part of the acceptance.
  let editorPlugin: string | null = null;
  if (suite === "draft-documents") {
    const packed = `${temporary}/text-tools.cowboy-plugin`;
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
    editorPlugin = await readFile(packed, "utf8");
  }
  const digest = Array.from(
    new Uint8Array(await crypto.subtle.digest("SHA-256", new TextEncoder().encode(script))),
  )
    .map((byte) => byte.toString(16).padStart(2, "0"))
    .join("");
  const profile = `${temporary}/profile`;
  await mkdir(profile);
  const token = crypto.randomUUID();
  const report = Promise.withResolvers<unknown>();
  server = serveFixture(async ({ request }) => {
    const url = new URL(request.url);
    if (request.method === "GET" && url.pathname === "/fixture.js") {
      return new Response(script, {
        headers: { "Content-Type": "text/javascript" },
      });
    }
    if (
      editorPlugin !== null &&
      request.method === "GET" &&
      url.pathname === "/editor-plugin.cowboy-plugin"
    ) {
      return new Response(editorPlugin, {
        headers: { "Content-Type": "application/json" },
      });
    }
    // The published widget image is a fixture artifact, not an external fetch.
    if (
      suite === "widgets" &&
      request.method === "GET" &&
      url.pathname === `/api/artifacts/${"a".repeat(64)}.png`
    ) {
      return new Response(
        Buffer.from(
          "iVBORw0KGgoAAAANSUhEUgAAADAAAAAgCAIAAADbtmxLAAAAN0lEQVR4nO3OQQ0AMAgEMEQhDrETMxccjyYV0Op5p1R8ICQkJJQeCAkJCaUHQkJCQumBkJDQsg8DHDCIME5CwwAAAABJRU5ErkJggg==",
          "base64",
        ),
        { headers: { "Content-Type": "image/png" } },
      );
    }
    if (suite === "idb-outbox" && request.method === "GET" && url.pathname === "/outbox-peer.js") {
      return new Response('import { runIdbOutboxPeer } from "/fixture.js"; runIdbOutboxPeer();', {
        headers: { "Content-Type": "text/javascript" },
      });
    }
    if (request.method === "POST" && url.pathname === `/report/${token}`) {
      report.resolve(await request.json());
      return new Response("ok");
    }
    if (request.method === "GET" && url.pathname === `/${token}`) {
      return new Response(
        `<!doctype html><script>
localStorage.setItem("cowboy:theme-system-default-v1", "1");
localStorage.setItem("cowboy-theme-mode", ${JSON.stringify(themeMode)});
// This HTTP fixture owns transport/authentication; real proofs run separately
// in device-browser-conformance against HTTPS and the Rust verifier.
globalThis.CowboyDeviceProof = { proof: async () => "fixture", resetChallenge() {}, install() {} };
</script><script type="module">
let result;
try { const { ${entry} } = await import("/fixture.js"); result = { ok: true, tests: await ${entry}() }; }
catch (error) { result = { ok: false, error: String(error) }; }
await fetch("/report/${token}", { method: "POST", body: JSON.stringify(result) });
</script>`,
        {
          headers: {
            "Content-Type": "text/html",
            "Content-Security-Policy":
              // Same-origin workers exercise peer IndexedDB owners; blob:
              // lets the editor plugin sandbox (a srcdoc
              // frame inheriting this policy) start its Worker. The production
              // policy is web_security.rs. Attachment previews use
              // data/blob URLs and must exercise actual browser decoding.
              "default-src 'self'; script-src 'self' 'unsafe-inline'; style-src 'self' 'unsafe-inline'; worker-src 'self' blob:; img-src 'self' data: blob:",
          },
        },
      );
    }
    return new Response("not found", { status: 404 });
  });
  const environment = {
    MOZ_HEADLESS: "1",
    ...(suite === "desktop-palette"
      ? { MOZ_HEADLESS_WIDTH: "1200", MOZ_HEADLESS_HEIGHT: "1050" }
      : {}),
    MOZ_CRASHREPORTER_DISABLE: "1",
    MOZ_NO_REMOTE: "1",
    XDG_CACHE_HOME: `${temporary}/cache`,
    XDG_CONFIG_HOME: `${temporary}/config`,
    XDG_DATA_HOME: `${temporary}/data`,
    XDG_RUNTIME_DIR: temporary,
  };
  const version = await new Command(browser, {
    args: ["--version"],
    clearEnv: true,
    env: environment,
    stdout: "piped",
    stderr: "null",
  }).output();
  if (!version.success) throw new Error("browser version probe failed");
  child = new Command(browser, {
    args: chromium
      ? [
          "--headless",
          "--no-sandbox",
          "--disable-gpu",
          // Match headless Firefox's 1366x768 Desktop viewport so both engines
          // exercise the same layout branch.
          suite === "desktop-palette" ? "--window-size=1200,1050" : "--window-size=1366,768",
          "--no-first-run",
          "--no-default-browser-check",
          "--disable-background-networking",
          "--disable-component-update",
          "--remote-debugging-port=0",
          `--user-data-dir=${profile}`,
          `http://127.0.0.1:${server.port}/${token}`,
        ]
      : [
          "--headless",
          "--no-remote",
          "--new-instance",
          "--profile",
          profile,
          `http://127.0.0.1:${server.port}/${token}`,
        ],
    clearEnv: true,
    env: environment,
    stdout: "null",
    stderr: "null",
  }).spawn();
  deadline = setTimeout(
    () => report.reject(new Error("browser conformance timed out")),
    // The integrated-App suite is long; a loaded build host must not turn
    // scheduling latency into a spurious failure.
    suite === "draft-documents" ? 150_000 : 90_000,
  );
  void child.status.then(() => report.reject(new Error("browser exited before report")));
  const result = await report.promise;
  if (
    typeof result !== "object" ||
    result === null ||
    !("ok" in result) ||
    result.ok !== true ||
    !("tests" in result) ||
    !Array.isArray(result.tests) ||
    result.tests.length !== expectedTests ||
    !result.tests.every((test) => typeof test === "string")
  ) {
    throw new Error(`browser conformance failed: ${JSON.stringify(result)}`);
  }
  console.log(
    JSON.stringify(
      {
        ok: true,
        suite,
        theme_mode: themeMode,
        browser: new TextDecoder().decode(version.stdout).trim(),
        executable: browser,
        fixture_sha256: digest,
        isolation: "fresh profile / private loopback namespace / no credentials",
        tests: result.tests,
        physical_device: "not_checked",
      },
      null,
      2,
    ),
  );
} finally {
  clearTimeout(deadline);
  if (chromium && child) {
    try {
      const [port, path] = (await readFile(`${temporary}/profile/DevToolsActivePort`, "utf8"))
        .trim()
        .split("\n");
      const socket = new WebSocket(`ws://127.0.0.1:${port}${path}`);
      await new Promise<void>((resolve) => {
        const timer = setTimeout(() => {
          socket.close();
          resolve();
        }, 2000);
        socket.onopen = () => socket.send(JSON.stringify({ id: 1, method: "Browser.close" }));
        socket.onclose = socket.onerror = () => {
          clearTimeout(timer);
          resolve();
        };
      });
    } catch {
      /* An already-exited browser needs no graceful close. */
    }
  }
  if (child) {
    try {
      child.kill("SIGKILL");
    } catch {
      /* already exited */
    }
    await child.status;
  }
  await server?.shutdown();
  // Only the exact directory exclusively created by this runner.
  await rm(temporary, { recursive: true, force: true });
}
