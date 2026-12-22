import { readFileSync } from "node:fs";
import { readFile } from "node:fs/promises";
import { test } from "bun:test";
import { assert, assertEquals } from "../../tools/test-assert.ts";
import {
  tickUpdateCountdown,
  updateAllowed,
  updateReloadsNow,
} from "../../components/app-shell/update-policy.ts";
import {
  updateFillShare,
  updateFillSx,
  updateHairlineSx,
  updatePercentLabel,
  updateShowsHairline,
} from "../../components/app-shell/update-presentation.ts";

const bannerSource = await readFile(
  new URL("../../components/app-shell/connection-banner.tsx", import.meta.url),
  "utf8",
);
const mobileSource = await readFile(
  new URL("./mobile/MobileConnectionBanner.tsx", import.meta.url),
  "utf8",
);

test("busy work outranks every other reason to update", () => {
  const busy = { idle: false, visible: true, visibleForMs: 10 * 60_000 };
  assertEquals(updateAllowed(busy, 0), false);
  assertEquals(updateAllowed(busy, 60_000), false);
});

test("a surface without a dwell applies as soon as the user is idle", () => {
  assertEquals(updateAllowed({ idle: true, visible: false, visibleForMs: 0 }, 0), true);
});

test("a dwelling surface waits out its foreground minute", () => {
  const dwell = 60_000;
  assertEquals(updateAllowed({ idle: true, visible: true, visibleForMs: 59_999 }, dwell), false);
  assertEquals(updateAllowed({ idle: true, visible: true, visibleForMs: 60_000 }, dwell), true);
  // A backgrounded page cannot bank dwell it did not spend in front of anyone.
  assertEquals(
    updateAllowed({ idle: true, visible: false, visibleForMs: 10 * 60_000 }, dwell),
    false,
  );
});

test("the countdown rewinds whole rather than freezing mid-count", () => {
  assertEquals(tickUpdateCountdown({ secs: 3, held: false }, true, 3), {
    secs: 2,
    held: false,
  });
  assertEquals(tickUpdateCountdown({ secs: 1, held: false }, true, 3), {
    secs: 0,
    held: false,
  });
  assertEquals(tickUpdateCountdown({ secs: 1, held: false }, false, 3), {
    secs: 3,
    held: true,
  });
});

test("nothing replaces a running build before its replacement is here", () => {
  // Not even the press: the whole point of the control is that taking the
  // update is local and instant, which is only true once the bits are cached.
  assertEquals(updateReloadsNow({ downloaded: false, requested: true, countedDown: true }), false);
  assertEquals(
    updateReloadsNow({ downloaded: false, requested: false, countedDown: false }),
    false,
  );
});

test("a press outranks the idle gate the countdown answers to", () => {
  // The gate protects someone who did not ask. This someone is looking at the
  // control they just pressed, so they do not wait out a countdown as well.
  assertEquals(updateReloadsNow({ downloaded: true, requested: true, countedDown: false }), true);
  // And the automatic road still arrives for everyone who never presses.
  assertEquals(updateReloadsNow({ downloaded: true, requested: false, countedDown: true }), true);
  assertEquals(updateReloadsNow({ downloaded: true, requested: false, countedDown: false }), false);
});

test("a held countdown keeps re-arming its check", () => {
  // Rewinding to the same second leaves the effect's other dependencies
  // unchanged, so the timer is only rescheduled because `recheck` moves. Losing
  // it strands a busy page on the old build until it is reloaded by hand.
  const hook = bannerSource.slice(
    bannerSource.indexOf("export function useAutoUpdate"),
    bannerSource.indexOf("// Liveview's exact English labels"),
  );
  assert(hook.includes("setRecheck((value) => value + 1);"));
  assert(hook.includes("    recheck,\n"));
});

test("a crash inside a swap goes backward, never forward", () => {
  // Forward recovery exists for a stale window asking for a chunk a deploy
  // removed. During an unsigned swap the deployed build is the thing that just
  // crashed, so forward lands on it again; backward is the build known to run.
  const boundary =
    readFileSync(new URL("./AppErrorBoundary.tsx", import.meta.url), "utf8") +
    "\n" +
    readFileSync(new URL("./bundleRecovery.ts", import.meta.url), "utf8");
  assert(boundary.includes("rollbackToPreviousBuild"));
  assert(
    boundary.includes("if (updateSwapInFlight(globalThis.localStorage)) void this.rollBack();"),
  );
});

test("the download starts on detection, not on the idle gate", () => {
  // What interrupts someone is the reload, never the download. Gating the
  // fetch on idleness would put the wait back where the user can feel it and
  // leave the control unable to promise an instant swap.
  const effect = bannerSource.slice(
    bannerSource.indexOf("void store.downloadUpdate("),
    bannerSource.indexOf("}, [pending, banner?.version, attempt, store]);"),
  );
  assert(effect.length > 0);
  assert(!effect.includes("canApplyUpdate"));
  assert(!effect.includes("updateAllowed"));
});

test("both surfaces update themselves, and both offer to be pressed", () => {
  assert(bannerSource.includes("useAutoUpdate(store, {"));
  // Both surfaces use the same configured mode and countdown.
  assert(!bannerSource.includes("minVisibleMs: "));
  assert(mobileSource.includes('automatic: settings.mode === "automatic"'));
  assert(mobileSource.includes("countdownSecs: settings.countdownSecs"));
  assert(mobileSource.includes("onClick={update.requestUpdate}"));
  assert(bannerSource.includes("onClick={update.requestUpdate}"));
  // The control is never withheld while the bits are still coming: a press
  // then means "as soon as it lands", and a disabled bar on a phone reads as
  // broken. Only the swap itself, which cannot be taken back, stops answering.
  assert(mobileSource.includes('disabled={update.phase === "reloading"}'));
  assert(bannerSource.includes('disabled={update.phase === "reloading"}'));
});

test("the page asks for progress rather than assuming it", () => {
  // The worker on the other end may predate progress entirely, and the worker
  // this page talks to has the previous build as its other caller. Opting in by
  // flag keeps both directions of that transition working.
  assert(bannerSource.includes(`{ type: "cowboy.refresh-shell", progress: true, retry }`));
});

test("all downloads stay a hairline until ready, regardless of update intent", () => {
  // It is not news and it is not actionable: the bits arrive at the speed of
  // the network, and a slab of text the user can only watch is screen taken
  // for nothing.
  assertEquals(updateShowsHairline("downloading"), true);
  // Everything else is the bar: it arrives with the thing it announces.
  for (const phase of ["ready", "reloading", "failed", "rejected"] as const) {
    assertEquals(updateShowsHairline(phase), false);
  }
});

test("the hairline is translucent, and it is the same one element", () => {
  const seen: string[] = [];
  const line = updateHairlineSx(
    (opacity) => {
      seen.push(String(opacity));
      return `rgba(2,136,209,${String(opacity)})`;
    },
    0.5,
    true,
  );
  // Fill over a much fainter track: present, not chrome.
  assertEquals(seen, ["0.55", "0.14"]);
  assertEquals(line.backgroundSize, "50% 100%");
  assertEquals(
    Object.keys(line).some((key) => key.includes("transform")),
    false,
  );
});

test("a rollback notice is whole, not a progress bar that stopped", () => {
  assertEquals(updateFillShare("rejected", 0.3), 1);
});

test("a stalled download keeps the ground it took", () => {
  assertEquals(updateFillShare("downloading", 0.4), 0.4);
  assertEquals(updateFillShare("failed", 0.4), 0.4);
  // Ready fills whole even where there was no progress to report: a page no
  // service worker controls has nothing to pre-fetch, and an empty bar over a
  // pressable control would misread as unfinished.
  assertEquals(updateFillShare("ready", undefined), 1);
  assertEquals(updateFillShare("reloading", undefined), 1);
  assertEquals(updateFillShare("downloading", undefined), 0);
});

test("the bar never reads 100% before the bits are here", () => {
  assertEquals(updatePercentLabel(0.999, false), "99%");
  assertEquals(updatePercentLabel(1, false), "99%");
  assertEquals(updatePercentLabel(1, true), "100%");
  assertEquals(updatePercentLabel(0.62, false), "62%");
  assertEquals(updatePercentLabel(undefined, false), undefined);
});

test("the fill is one paint-only background, and it never sweeps a lie", () => {
  const streamed = updateFillSx("#0288d1", "#01579b", 0.5, true);
  assertEquals(streamed.backgroundSize, "50% 100%");
  assertEquals(streamed.backgroundColor, "#01579b");
  assert(streamed.transition.startsWith("background-size 400ms"));
  // A build that was already cached resolves at once; sweeping it through
  // progress it never spent would be theatre in an offline-first app.
  assertEquals(updateFillSx("#0288d1", "#01579b", 1, false).transition, "none");
  // No transform, no shadow: the phone's moving chrome forbids both.
  const keys = Object.keys(updateFillSx("#0288d1", "#01579b", 1, false));
  assertEquals(
    keys.some((key) => key.includes("transform") || key.includes("Shadow")),
    false,
  );
});

test("the bar shows its press as a control, not as a sentence", () => {
  // A full-width tinted slab at the top of the screen is what this app has
  // always used to *tell* the user something. An imperative sentence inside
  // one does not read as a button, so the verb leaves the sentence.
  assert(bannerSource.includes("export function UpdateActionPill"));
  assert(bannerSource.includes("<UpdateActionPill\n          action={copy.action}"));
  // A keyboard surface may name its key inside the pill; the bar stays the
  // one control, marked for that surface's command.
  assert(bannerSource.includes("data-update-action="));
  assert(mobileSource.includes("<UpdateActionPill action={copy.action} />"));

  // Decoration, not a nested button: the whole bar takes the touch, so the
  // target stays screen-wide and a screen reader hears one control.
  const pill = bannerSource.slice(
    bannerSource.indexOf("export function UpdateActionPill"),
    bannerSource.indexOf("export interface ConnectionBannerProps"),
  );
  assert(pill.includes('pointerEvents: "none"'));
  assert(pill.includes("aria-hidden"));
  // Paint-only, like everything else that may sit over the moving chrome.
  assert(!pill.includes("boxShadow"));
  assert(!pill.includes("transform"));
});
