import { test } from "bun:test";
import assert from "node:assert/strict";
import { createElement as h } from "react";
import { renderToStaticMarkup as render } from "react-dom/server";
import { DesktopShellResilienceHost } from "../DesktopShellResilienceHost";
import { DesktopTabStripView } from "../DesktopTabStripMenus";
import { ConnectionNoticeStrip } from "../ConnectionNoticeStrip";
import { DesktopHoldUnconfirmedNotice, DesktopPriorSendModal, DesktopUncertainEffectModal } from "./ResilienceSurfaces";
import {
  desktopConnectionPresentation,
  shellConnectionNotice,
  type DesktopConnectionPresentation,
} from "./resilienceModel";
import {
  SYNC_OUTAGE_NOTICE_FAILURES,
  SYNC_OUTAGE_NOTICE_MS,
  SYNC_RECOVERED_FLASH_MS,
  type SyncStatus,
} from "../../syncStatus";
import { AppErrorSnackbar, isRedundantConnectionError } from "../../app/AppDialogsHost";
import { NETWORK_FAILURE_MESSAGE } from "../../actionErrorMessage";

const noop = () => {};
const messages = [
  { id: "1", text: "one", attachments: 2 },
  { id: "2", text: "two" },
  { id: "3", text: "three" },
];
test("P-01 exposes the Layer N stack and session-lock mount slot", () => {
  const html = render(
    h(DesktopShellResilienceHost, {
      sessionGuardTrigger: h("button", { "data-desktop-topbar-action": "reauth" }, "Passkey ␣TA"),
      update: {
        update: { phase: "countdown", version: "1.0", seconds: 3, reload: noop, pause: noop },
      },
      account: {
        recovery: {
          kind: "exhausted",
          account: "Claude",
          detail: "Waiting for capacity",
          manage: noop,
          refresh: noop,
        },
      },
      hold: { message: messages[0]!, reason: "timeout", retry: noop, draft: noop, discard: noop },
      readOnly: true,
      empty: { newSession: noop, commands: noop, settings: noop, readiness: "3 machines online" },
    }),
  );
  for (const label of [
    "Passkey",
    'data-ui-toast-placement="bottom-left"',
    'data-ui-toast="info"',
    'data-ui-toast="warning"',
    "New version ready",
    "Reloading in 3 s",
    "data-update-action",
    "Switch account",
    "Refresh",
    "HOLD UNCONFIRMED",
    "Return to drafts",
    "View-only system session",
    "Start your first session",
    "3 machines online",
  ])
    assert.ok(html.includes(label), label);
});
test("all recovery kinds show truthful actions", () => {
  for (const kind of ["parked", "uncertain"] as const) {
    const html = render(
      h(DesktopShellResilienceHost, {
        account: {
          recovery: {
            kind,
            account: "Account",
            detail: "Waiting",
            manage: noop,
            acknowledge: noop,
          },
        },
      }),
    );
    assert.ok(html.includes("Manage"));
    assert.equal(html.includes("Acknowledge"), kind === "uncertain");
  }
});

test("held native delivery distinguishes receipt observation, refusal and saved-source ownership", () => {
  const paint = (message: Parameters<typeof DesktopHoldUnconfirmedNotice>[0]["message"]) =>
    render(h(DesktopHoldUnconfirmedNotice, { message, reason: "stalled", retry: noop, draft: noop, discard: noop }));
  const legacy = paint({ ...messages[0]!, currentTurn: true });
  assert.ok(legacy.includes("Check receipt"));
  assert.ok(!legacy.includes("Retry send"));
  assert.ok(legacy.includes("check the transcript before sending it again"));
  const refused = paint({ ...messages[0]!, currentTurn: true, nativeReceipt: "not_delivered" });
  assert.ok(refused.includes("NOT DELIVERED"));
  assert.ok(refused.includes("choose Next turn"));
  assert.ok(!refused.includes("Check receipt"));
  const source = paint({ ...messages[0]!, currentTurn: true, nativeReceipt: "unknown", nativeConsumeSource: {kind: "queued", id: "q1"} });
  assert.ok(!source.includes("Return to drafts"));
  assert.ok(!source.includes("Check receipt"));
  assert.ok(source.includes("server-owned"));
});
test("prior-send modal bounds previews, reports errors, and locks dismissal while saving", () => {
  const paint = (saving: boolean) =>
    render(
      h(DesktopPriorSendModal, {
        rows: messages,
        saving,
        error: "Failed to preserve",
        retry: noop,
        ignore: noop,
        dismiss: noop,
      }),
    );
  const idle = paint(false);
  assert.ok(idle.includes("Previous messages unconfirmed"));
  assert.ok(idle.includes("And 1 more unconfirmed"));
  assert.ok(idle.includes("Failed to preserve"));
  assert.ok(idle.includes("Retry old"));
  assert.ok(idle.includes("2 attachment(s)"));
  assert.ok(idle.includes("Ignore &amp; send"));
  assert.ok(!paint(true).includes('aria-label="Close'));
});
test("uncertain effect changed while open disables confirmation", () => {
  const captured = { session: "s", method: "edit", sequence: "7" };
  const paint = (sequence: string) =>
    render(
      h(DesktopUncertainEffectModal, {
        captured,
        current: { ...captured, sequence },
        dismiss: noop,
        confirm: noop,
      }),
    );
  assert.ok(!paint("7").includes("The uncertain effect changed"));
  assert.ok(paint("8").includes("The uncertain effect changed"));
  assert.ok(paint("8").includes('disabled=""'));
});
test("fenced connection exposes reload, never a sync retry target", () => {
  const html = render(
    h(ConnectionNoticeStrip, {
      notice: {
        tone: "error",
        title: "Stale authority",
        hint: null,
        meta: null,
        countdown: null,
        canRetry: false,
        detail: "Reload required",
        glyph: "failed",
      },
      fenced: true,
      onRetry: noop,
    }),
  );
  assert.ok(html.includes("Reload"));
  assert.ok(!html.includes("data-desktop-sync-retry"));
});
test("Desktop outages, degraded waits and recovery share the semantic notification grammar", () => {
  const cases = [
    ["offline", "Offline", "error"],
    ["unreachable", "Can't reach Matrix server", "error"],
    ["degraded", "Connection unstable", "warning"],
    ["waiting", "Waiting for a seat", "warning"],
    ["live", "Reconnected", "success"],
  ] as const;
  for (const [phase, title, tone] of cases) {
    const status: SyncStatus = {
      phase,
      since: 0,
      outbox: { pending: 0, held: 0, sessions: [] },
      updateReady: false,
    };
    const notice = shellConnectionNotice(status, phase === "live" ? "recovered" : phase, 2000);
    assert.ok(notice);
    const html = render(h(ConnectionNoticeStrip, { notice, onRetry: noop }));
    assert.ok(html.includes(`data-ui-toast="${tone}"`));
    assert.equal(notice.title, title);
    assert.equal(html.includes("data-desktop-sync-retry"), phase !== "live");
    assert.ok(html.includes('data-ui-toast-persistent="true"'));
    assert.ok(html.includes(`data-ui-status-glyph="${notice.glyph}"`));
    assert.ok(html.includes("font-variant-numeric:tabular-nums"));
    assert.ok(html.includes("white-space:nowrap"));
    assert.ok(!html.includes("CloudOffOutlinedIcon"));
    if (notice.hint) assert.ok(!html.includes(notice.hint));
  }
});

test("one Desktop outage presentation latches across attempts/backoff and recovers even with held rows", () => {
  let presented: DesktopConnectionPresentation = null;
  const lostAt = 1000;
  const shownAt = lostAt + SYNC_OUTAGE_NOTICE_MS;
  const advance = (status: Partial<SyncStatus>, now: number) => {
    const current: SyncStatus = {
      phase: "connecting",
      since: lostAt,
      outageSince: lostAt,
      failures: SYNC_OUTAGE_NOTICE_FAILURES,
      updateReady: false,
      outbox: { pending: 2, held: 1, sessions: ["other"] },
      ...status,
    };
    presented = desktopConnectionPresentation(current, presented, now);
    return shellConnectionNotice(current, presented, now);
  };
  assert.equal(advance({}, shownAt - 1), null);
  assert.equal(advance({ failures: SYNC_OUTAGE_NOTICE_FAILURES - 1 }, shownAt), null);
  const retryAt = shownAt + 13_000;
  const backoff = advance({ phase: "unreachable", retryAt }, shownAt)!;
  assert.equal(backoff.detail, "Retrying in 13 s");
  assert.equal(backoff.glyph, "waiting");
  // The countdown keeps its last second; a fresh phase cannot re-debounce.
  assert.equal(advance({ phase: "unreachable", retryAt }, retryAt - 1)?.detail, "Retrying in 1 s");
  const attempting = advance({ phase: "connecting", since: retryAt }, retryAt)!;
  assert.equal(attempting.detail, "Retrying now…");
  assert.equal(attempting.glyph, "running");
  const again = advance(
    { phase: "unreachable", since: retryAt + 250, retryAt: retryAt + 13_250 },
    retryAt + 250,
  )!;
  assert.equal(again.detail, "Retrying in 13 s");
  const recoveredAt = retryAt + 2000;
  const recovered = advance({ phase: "live", since: recoveredAt }, recoveredAt)!;
  assert.equal(recovered.title, "Reconnected");
  assert.equal(recovered.glyph, "done");
  assert.equal(recovered.canRetry, false);
  assert.equal(
    advance({ phase: "live", since: recoveredAt }, recoveredAt + SYNC_RECOVERED_FLASH_MS - 1)
      ?.title,
    "Reconnected",
  );
  assert.equal(
    advance({ phase: "live", since: recoveredAt }, recoveredAt + SYNC_RECOVERED_FLASH_MS),
    null,
  );
  assert.equal(
    advance({ phase: "connecting", since: 90_000, outageSince: 90_000, failures: 1 }, 90_100),
    null,
  );
});

test("the disconnect toast detail stays short and generic errors are consumed only for an outage", () => {
  const status: SyncStatus = {
    phase: "unreachable",
    since: 0,
    outageSince: 0,
    failures: 2,
    retryAt: 15_000,
    outbox: { pending: 1, held: 0, sessions: ["s"] },
    updateReady: false,
  };
  const backoff = shellConnectionNotice(status, "unreachable", 2000)!;
  const attempting = shellConnectionNotice({ ...status, retryAt: 2000 }, "unreachable", 2000)!;
  for (const notice of [backoff, attempting]) {
    const html = render(h(ConnectionNoticeStrip, { notice, onRetry: noop }));
    assert.match(html, /data-desktop-connection-detail/);
    assert.ok(html.includes(notice.detail));
    assert.ok(!html.includes(notice.hint!));
    assert.ok(!html.includes("will send automatically"));
    assert.match(html, /width:min\([^;]+, min\(440px/);
  }
  for (const phase of [
    "connecting",
    "offline",
    "unreachable",
    "waiting",
    "degraded",
    "fenced",
  ] as const) {
    for (const message of [
      "Connection lost",
      "Failed to fetch",
      "TypeError: Failed to fetch",
      "NetworkError when attempting to fetch resource.",
      NETWORK_FAILURE_MESSAGE,
    ]) {
      const notice = { seq: 1, message };
      assert.equal(isRedundantConnectionError(notice, phase, false), true);
      assert.equal(isRedundantConnectionError(notice, phase, true), false);
      assert.equal(isRedundantConnectionError({ ...notice, sessionId: "s" }, phase, false), false);
    }
    for (const message of [
      "Provider sign-in expired",
      "Could not save draft: connection lost",
      "Needs a connection to stop this subagent.",
      "Retry limit reached",
    ]) {
      assert.equal(isRedundantConnectionError({ seq: 2, message }, phase, false), false);
    }
  }
  for (const phase of ["live", "auth_required"] as const)
    assert.equal(
      isRedundantConnectionError({ seq: 1, message: "Network error" }, phase, false),
      false,
    );
});

test("update notification keeps the build in metadata, not headline or detail", () => {
  const version = "/assets/main-CU_zI0Zg.js";
  const html = render(
    h(DesktopShellResilienceHost, {
      update: { update: { phase: "held", version, reload: noop } },
    }),
  );
  assert.ok(html.includes('data-ui-toast="info"'));
  assert.match(html, /data-ui-toast-title[^>]*>New version ready<\/div>/);
  assert.ok(html.includes("Held while typing or active"));
  assert.ok(html.includes(`data-ui-toast-metadata="${version}"`));
  assert.ok(html.includes('data-update-action="Reload"'));
  assert.doesNotMatch(html, />[^<]*\/assets\/main[^<]*</);

  const downloading = render(
    h(DesktopShellResilienceHost, {
      update: { update: { phase: "downloading", version, progress: 55, reload: noop } },
    }),
  );
  assert.match(downloading, /aria-valuenow="55"/);
  const paused = render(
    h(DesktopShellResilienceHost, {
      update: { update: { phase: "countdown", version, paused: true, reload: noop, pause: noop } },
    }),
  );
  assert.match(paused, /data-ui-toast="warning"/);
  assert.match(paused, /Resume/);
});

test("app errors use Layer N, with a visible auth action and explicit dismissal", () => {
  const props = {
    mobile: false,
    errorOpen: true,
    setShownErrorSeq: noop,
    providerAuthShortcut: null,
    openSettings: noop,
  };
  for (const severity of ["error", "warning", "info", "success"] as const) {
    const html = render(
      h(AppErrorSnackbar, { ...props, lastError: { seq: 1, message: "Notice", severity } }),
    );
    assert.ok(html.includes(`data-ui-toast="${severity}"`));
    assert.match(html, /aria-label="Dismiss"/);
  }
  const auth = render(
    h(AppErrorSnackbar, {
      ...props,
      lastError: { seq: 2, message: "Auth required" },
      providerAuthShortcut: {
        providerId: "example",
        actionLabel: "Sign in",
        message: "Sign in required",
      },
    }),
  );
  assert.match(auth, /data-ui-toast="error"/);
  assert.match(auth, /aria-label="Sign in"/);
  assert.match(auth, /aria-label="Dismiss"/);
  const mobile = render(
    h(AppErrorSnackbar, {
      ...props,
      mobile: true,
      lastError: { seq: 3, message: "Mobile notice" },
    }),
  );
  assert.match(mobile, /MuiSnackbar/);
  assert.doesNotMatch(mobile, /data-ui-toast-stack/);
});

test("tab preview, pinned, tenth digit and selected-only close", () => {
  const items = Array.from({ length: 10 }, (_, i) => ({
    key: String(i),
    title: `Tab ${i}`,
    kind: "session" as const,
    leading: null,
    pinned: i === 0,
    preview: i === 8,
  }));
  const html = render(
    h(DesktopTabStripView, {
      items,
      currentKey: "9",
      onOpen: noop,
      onClose: noop,
      onTogglePin: noop,
    }),
  );
  assert.ok(html.includes('data-desktop-tab-state="preview"'));
  assert.ok(html.includes('data-desktop-tab-state="pinned"'));
  assert.ok(html.includes('aria-label="Close Tab 9"'));
  assert.ok(!html.includes('aria-label="Close Tab 8"'));
  assert.ok(html.includes('data-desktop-tab-digit="0"'));
});
