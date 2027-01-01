import { readFile } from "node:fs/promises";
import { createElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { test } from "bun:test";
import { assert, assertEquals } from "../../tools/test-assert.ts";
import { readAppSource, readComposerSource } from "./appSource.test.ts";
import { BrowserProductTheme } from "./browserProductTheme.tsx";
import { FollowBar } from "./desktop/reader/DesktopConversationReader.tsx";
import { SessionStatusBarView } from "./SessionStatusBarView.tsx";

const appSource = await readAppSource();
const composerSource = await readComposerSource();
const dialogSource = await readFile(new URL("./SessionReloadDialog.tsx", import.meta.url), "utf8");
const statusBarSource = await readFile(new URL("./SessionStatusBar.tsx", import.meta.url), "utf8");
const workStageSource = await readFile(
  new URL("./desktop/tiling/DesktopTilingWorkStage.tsx", import.meta.url),
  "utf8",
);

test("desktop session dialog exposes confirmed runtime reload", () => {
  assert(appSource.includes('data-session-shortcut="l"'));
  // F opens Replace or fork in Session Settings.
  assert(/data-session-shortcut="f"\s+data-session-new-from/.test(appSource));
  assert(appSource.includes("data-session-new-from\n"));
  assert(appSource.includes("onRequestReload(menuAnchor.row)"));
  assert(appSource.includes("<SessionReloadDialog"));
});

test("a session row opens Replace or fork with the actions modal's own letter", () => {
  // The row letter matches the modal's `F` (single-home hint inside the actions menu).
  assert(appSource.includes('f: "replaceOrFork",'));
  assert(appSource.includes('case "replaceOrFork":'));
  assert(appSource.includes("Replace or fork"));
  // History, system and managed child conversations have no next agent; a
  // source kept open with Continue here is not history.
  assert(appSource.includes("!handedOff.has(session.id)"));
});

test("mobile reload is a labeled session action behind the shared confirmation", () => {
  assert(composerSource.includes('aria-label="reload session from session settings"'));
  assert(composerSource.includes("onReload={(): void => setReloadConfirm(true)}"));
  assert(composerSource.includes("<SessionReloadDialog"));
  assert(composerSource.includes("session={open && reloadConfirm ? session : null}"));
  assertEquals(composerSource.includes("data-session-provider-reload"), false);
  assertEquals(composerSource.includes("reloadSession(session.id)"), false);
});

test("desktop reload confirmation names every preserved session state", () => {
  for (const phrase of [
    "Conversation history",
    "session ID",
    "title",
    "working directory",
    "queue",
    "drafts",
    "saved agent configuration",
  ]) {
    assert(dialogSource.includes(phrase));
  }
  assert(dialogSource.includes("The current turn will stop"));
  assert(dialogSource.includes("confirmActiveTurn: activeTurn"));
  assert(dialogSource.includes('activeTurn ? "Stop & reload" : "Reload"'));
  assertEquals(dialogSource.match(/sx=\{\{ minHeight: 44 \}\}/g)?.length, 2);
});

test("mobile Provider update is badged on Options and offered in the session sheet", () => {
  assert(composerSource.includes("data-provider-update-badge"));
  assert(
    composerSource.includes("<ProviderUpdateCard session={session} onUpdate={onProviderUpdate} />"),
  );
  assert(composerSource.includes("session={open && updateConfirm ? session : null}"));
});

test("session rows show a passive Provider update badge beside placement", () => {
  assert(appSource.includes("<SessionUpdateBadge session={s} />"));
});

test("crashed status bar offers confirmed Reload only for non-recoverable crashes", () => {
  const noop = (): void => {};
  const render = (props: Parameters<typeof SessionStatusBarView>[0]): string =>
    renderToStaticMarkup(
      createElement(BrowserProductTheme, null, createElement(SessionStatusBarView, props)),
    );

  const start = { status: "crashed", crashDetail: null, crashKey: null, onReload: noop } as const;
  const failedStart = render({ ...start, start: "failed" });
  assert(failedStart.includes("The session did not start — reload or send a message to start it."));
  const checkedStart = render({ ...start, start: "checking" });
  assert(checkedStart.includes("Checking whether the session started."));
  assertEquals(checkedStart.includes("send a message"), false);

  const genericCrash = render({
    status: "crashed",
    desktop: true,
    crashDetail: null,
    crashKey: null,
    onReload: noop,
  });
  assert(genericCrash.includes("data-session-crash-reload"));
  assert(genericCrash.includes("Agent stopped unexpectedly — reload or send a message to restart it."));
  assert(genericCrash.includes("Reload"));

  const detailedCrash = render({
    status: "crashed",
    desktop: false,
    crashDetail: "worker exited with code 1",
    crashKey: "k1",
    onReload: noop,
  });
  assert(detailedCrash.includes("data-session-crash-reload"));

  const readOnlyCrash = render({
    status: "crashed",
    desktop: true,
    crashDetail: null,
    crashKey: null,
    recoveryEnabled: false,
    onReload: noop,
  });
  assertEquals(readOnlyCrash.includes("data-session-crash-reload"), false);
  assert(readOnlyCrash.includes("Agent stopped unexpectedly — send a message to restart it."));

  const interrupted = render({
    status: "interrupted",
    desktop: true,
    crashDetail: null,
    crashKey: null,
    onReload: noop,
  });
  assertEquals(interrupted.includes("data-session-crash-reload"), false);
  assert(interrupted.includes("send a message to start a new one."));

  // A new message would only join the queue.
  const interruptedWithQueue = render({
    status: "interrupted",
    queued: true,
    crashDetail: null,
    crashKey: null,
  });
  assert(interruptedWithQueue.includes("Press Send now on one of them to go on."));
  assertEquals(interruptedWithQueue.includes("send a message"), false);

  // SessionStatusBar always routes crash reload through SessionReloadDialog confirmation.
  assert(statusBarSource.includes("<SessionReloadDialog"));
  assertEquals(statusBarSource.includes("reloadSession("), false);
});

test("reader dock is the single always-visible Reload home with ␣TL", async () => {
  const noop = (): void => {};
  const renderDock = (withReload: boolean): string =>
    renderToStaticMarkup(
      createElement(
        BrowserProductTheme,
        null,
        createElement(FollowBar, {
          following: true,
          newCount: 0,
          onClick: noop,
          cursor: null,
          messages: [],
          onMessageAction: noop,
          onClearCursor: noop,
          onJump: noop,
          projection: "history",
          onToggleProjection: noop,
          lifecycle: {
            stop: { busy: false, open: noop },
            ...(withReload && { reload: { open: noop, inScope: true } }),
          },
        }),
      ),
    );

  const withReloadHtml = renderDock(true);
  assert(withReloadHtml.includes('data-dock-action="reload"'));
  assert(withReloadHtml.includes("Reload session runtime"));
  assert(withReloadHtml.includes("␣TL"));

  const withoutReloadHtml = renderDock(false);
  assertEquals(withoutReloadHtml.includes('data-dock-action="reload"'), false);

  // StageReaderLifecycle always provides reload for writable sessions via stage.reloadPane (which opens SessionReloadDialog),
  // and DesktopStagePrompt no longer duplicates the ␣TL button in the Prompt header.
  assert(workStageSource.includes("reload: {"));
  assert(workStageSource.includes("open: () => stage.reloadPane(paneId),"));
  assertEquals(workStageSource.includes("!promptVisible"), false);
  const promptSource = await readFile(
    new URL("./desktop/tiling/DesktopStagePrompt.tsx", import.meta.url),
    "utf8",
  );
  assertEquals(promptSource.includes('shortcut="␣TL"'), false);
});
