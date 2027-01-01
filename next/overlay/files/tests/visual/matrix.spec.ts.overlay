import type { Page } from "@playwright/test";
import type { Boot } from "./app/contract.ts";
import { act, desktop, open, ready, settle } from "./app.ts";
import { expectLastRowClear, expectSoundGeometry } from "./geometry.ts";
import { type Backend, expect, NOW, test } from "./harness.ts";
import { expectNoDisplacement, type Moved, startTracking } from "./tracker.ts";

const THEMES = ["light", "dark"] as const;

/** Touch controls that were under 44px before this check: specs/ui/design.md,
 * open questions. Do not add to it. */
const KNOWN_SMALL_TARGETS = [
  /^Machine: /,
  / is ready\. Reload /,
  /^Shell · /,
  /^Replace or fork /,
  /^Reload /,
  /^(Allow once|Always allow|Deny|Decline|Submit) /,
];

async function openSessions(page: Page): Promise<void> {
  if (desktop()) return;
  await page.getByRole("button", { name: "Open sessions" }).first().click();
  await settle(page, 900);
}

/** A reader who went back two screens' worth of lines. */
async function scrollUp(page: Page): Promise<void> {
  await page.evaluate(() => {
    let node: HTMLElement | null =
      [...document.querySelectorAll<HTMLElement>("*")]
        .filter((item) => /Step 7: check/.test(item.textContent ?? ""))
        .at(-1) ?? null;
    while (
      node &&
      !(
        node.scrollHeight > node.clientHeight + 100 &&
        /auto|scroll/.test(getComputedStyle(node).overflowY)
      )
    )
      node = node.parentElement;
    node?.dispatchEvent(new WheelEvent("wheel", { bubbles: true, deltaY: -300 }));
    node?.dispatchEvent(new Event("touchstart", { bubbles: true }));
    node?.scrollBy(0, -300);
    node?.dispatchEvent(new Event("touchend", { bubbles: true }));
  });
  await settle(page, 700);
}

async function type(page: Page): Promise<void> {
  if (desktop()) {
    await page.locator(".cm-content").first().click();
    await page.keyboard.press("i");
  } else {
    await page.locator("textarea:visible").first().click();
  }
  await page.keyboard.type("half a thought");
  await settle(page, 700);
}

async function announceBuild(page: Page, backend: Backend): Promise<void> {
  backend.newBuild = true;
  // The probe is throttled by the clock.
  await page.clock.setFixedTime(NOW + 60_000);
  await page.evaluate(() => window.dispatchEvent(new Event("focus")));
  await settle(page, 3_000);
}

/** Long enough, and with enough failed retries, that the app says so. */
async function lose(page: Page): Promise<void> {
  // The retry countdown is on screen, and its delay carries jitter.
  await page.evaluate(() => {
    Math.random = () => 0.5;
  });
  await act(page, "disconnect");
  await settle(page, 6_000);
  await page.clock.setFixedTime(NOW + 30_000);
  await settle(page, 6_000);
}

/** With automatic updates the idle page would reload at once. */
const MANUAL_UPDATES = {
  "matrix:client-update-mode": "manual",
};
const OTHER_SESSION_ASKS = { attention: { approvals: 1, questions: 0 }, status: "busy" };
const PROVIDER_UPDATE = {
  provider_update_available: { digest: `sha256:${"a".repeat(64)}`, version: "9.9.9" },
};

/** Everything that appears on screen by itself. */
const notices: Record<string, (page: Page, backend: Backend) => Promise<void>> = {
  "approval-request": async (page) => {
    await act(page, "approval");
    await expect(page.getByText("Permission required").first()).toBeVisible();
  },
  "account-hold": async (page) => {
    await act(page, "accountWait", "hold");
    await expect(page.getByText(/Verification required/).first()).toBeVisible();
    if (desktop()) await expect(page.getByRole("button", { name: "Manage" })).toBeVisible();
  },
  "attention-elsewhere": (page) => act(page, "session", "sess-live-review", OTHER_SESSION_ASKS),
  "connection-lost": lose,
  "machine-offline": async (page) => {
    await act(page, "machineOffline");
    await expect(page.getByText(/Waiting for Machine/).first()).toBeVisible();
  },
  "new-version": announceBuild,
  "provider-update": (page) => act(page, "session", "sess-live-ui", PROVIDER_UPDATE),
  "question-request": async (page) => {
    await act(page, "question");
    await expect(page.getByText("Answer needed").first()).toBeVisible();
  },
  "queue-row": (page) => act(page, "queue", 2),
  "session-crashed": (page) => act(page, "runState", "error"),
  "start-wait": async (page) => {
    await act(page, "accountWait", "start_turn");
    await expect(page.getByText("Waiting for another session to start").first()).toBeVisible();
    // It is no problem of the account.
    await expect(page.getByText(/start first/)).toHaveCount(0);
    await expect(page.getByRole("button", { name: "Manage" })).toHaveCount(0);
    await expect(page.locator("[data-account-parked-status]")).toHaveCount(0);
  },
  toast: async (page) => {
    await act(page, "toast", "The file could not be saved.");
    await expect(page.getByText("The file could not be saved.").first()).toBeVisible();
  },
};

const surfaces: Record<string, (page: Page) => Promise<void>> = {
  dialog: async (page) => {
    if (desktop()) {
      await page
        .getByRole("button", { name: /^Clear conversation/ })
        .first()
        .click();
    } else {
      await page.getByRole("button", { exact: true, name: "clear conversation" }).click();
    }
    await expect(page.getByRole("dialog").last()).toBeVisible();
  },
  review: async (page) => {
    if (desktop()) {
      await page.keyboard.press("Escape");
      await page.keyboard.press("Space");
      await page.keyboard.type("v");
      await expect(page.getByText(/3 changed files/).first()).toBeVisible();
    } else {
      await page.getByRole("button", { name: "Open code" }).click();
      await expect(page.getByText("mockMatrixServer.ts").first()).toBeVisible();
    }
  },
  session: async () => {},
  sessions: openSessions,
  sheet: async (page) => {
    if (desktop()) {
      await page.getByRole("button", { name: "Open session run configuration" }).click();
    } else {
      await page.getByRole("button", { exact: true, name: "options" }).click();
    }
  },
};

for (const theme of THEMES) {
  test.describe(theme, () => {
    test.use({ colorScheme: theme });
    for (const [name, show] of Object.entries({ ...surfaces, ...notices })) {
      test(name, async ({ page, backend }) => {
        test.skip(desktop() && name === "sessions", "the desktop list is already in session");
        test.skip(
          test.info().project.name === "iphone" && name === "attention-elsewhere",
          "the closed phone list leaves the session unchanged, covered by the motion check",
        );
        await open(page, {}, MANUAL_UPDATES);
        await ready(page);
        await show(page, backend);
        await settle(page);
        await expect(page).toHaveScreenshot(`${name}-${theme}.png`);
        if (theme === "light") await expectSoundGeometry(page, name, KNOWN_SMALL_TARGETS);
      });
    }
  });
}

test("last rows stay clear of bottom chrome", async ({ page }) => {
  await open(page);
  await ready(page);
  await expectLastRowClear(page, "The reader keeps its place while new output", "transcript");
  await act(page, "queue", 2);
  await settle(page);
  await expectLastRowClear(page, "The reader keeps its place while new output", "with a queue");
  await openSessions(page);
  await expectLastRowClear(page, desktop() ? "Browsers" : "Trash", "session list");
});

// ——— Displacement ———

interface Case {
  readonly boot?: Boot;
  readonly before?: (page: Page) => Promise<void>;
  readonly change: (page: Page, backend: Backend) => Promise<void>;
  /** Follow elements from their own first frame: a load. */
  readonly load?: boolean;
  /** Movement that is meant; everything else must hold still. */
  readonly meant?: (moved: Moved) => boolean;
}

/** A reader at the end keeps the end in view when something joins below it. */
const followsEnd = ({ region }: Moved): boolean => region === "transcript";
/** The status text itself: its longer reading opens on the free side. */
const syncReading = ({ element, region }: Moved): boolean =>
  region === "footer" && element === 'span "LIVE"';

async function stream(page: Page): Promise<void> {
  for (let part = 0; part < 8; part += 1) {
    await act(page, "stream", "A streamed sentence that adds one more line to the reply.\n\n");
    await settle(page, 120);
  }
  await settle(page, 600);
  await act(page, "endTurn");
  await settle(page, 1_200);
}
const both =
  (...steps: ((page: Page) => Promise<void>)[]) =>
  async (page: Page): Promise<void> => {
    for (const step of steps) await step(page);
  };
const running = (page: Page): Promise<void> => act(page, "runState", "running");
/** Desktop shows the list all the time; it is held while the pointer is in it. */
const readList = async (page: Page): Promise<void> => {
  await openSessions(page);
  if (desktop()) await page.getByText("Theme contrast").first().hover();
  await settle(page, 300);
};

const cases: Record<string, Case> = {
  "approval arrives, reader at the end": {
    change: (page) => act(page, "approval"),
    meant: followsEnd,
  },
  "approval arrives, reader scrolled up": {
    before: scrollUp,
    change: (page) => act(page, "approval"),
  },
  "approval arrives while typing": {
    before: both(scrollUp, type),
    change: (page) => act(page, "approval"),
  },
  "attention elsewhere": {
    change: (page) => act(page, "session", "sess-live-review", OTHER_SESSION_ASKS),
  },
  "connection lost": { change: lose, meant: syncReading },
  "connection lost, session list open": { before: openSessions, change: lose, meant: syncReading },
  "connection restored": {
    before: lose,
    change: async (page) => {
      await act(page, "connect");
      await settle(page, 9_000);
    },
  },
  "draft added elsewhere": { change: (page) => act(page, "drafts", 3) },
  "first draft, reader at the end": {
    before: async (page) => {
      await act(page, "drafts", 0);
      await settle(page);
    },
    change: (page) => act(page, "drafts", 1),
    meant: followsEnd,
  },
  "first draft, reader scrolled up": {
    before: both(async (page) => {
      await act(page, "drafts", 0);
      await settle(page);
    }, scrollUp),
    change: (page) => act(page, "drafts", 1),
  },
  "load finishes": {
    boot: { offline: true },
    change: async (page) => {
      await settle(page, 1_500);
      await act(page, "connect");
      await page.evaluate(() => window.dispatchEvent(new Event("online")));
      await settle(page, 9_000);
    },
    load: true,
    // The reader is at the end. Above it, plain text becomes rich text once the
    // Markdown chunk is in (first load only), and the first draft row joins below.
    // Desktop's "—/0" message count gains a digit.
    meant: (moved) =>
      followsEnd(moved) || (moved.region === "conversation.transcript" && moved.pixels < 7),
  },
  "machine offline": { change: (page) => act(page, "machineOffline") },
  "new version": { change: announceBuild },
  "plan appears": { before: scrollUp, change: (page) => act(page, "plan", 5) },
  "provider update": { change: (page) => act(page, "session", "sess-live-ui", PROVIDER_UPDATE) },
  "question arrives, reader scrolled up": {
    before: scrollUp,
    change: (page) => act(page, "question"),
  },
  "queue row, reader at the end": { change: (page) => act(page, "queue", 3), meant: followsEnd },
  "queue row, reader scrolled up": {
    before: both(running, scrollUp),
    change: (page) => act(page, "queue", 3),
  },
  "session crashes": { before: scrollUp, change: (page) => act(page, "runState", "error") },
  "own prompt waits for its turn": {
    change: (page) => act(page, "accountWait", "start_turn"),
    meant: followsEnd,
  },
  "sessions change status": {
    before: readList,
    change: async (page) => {
      await act(page, "session", "sess-live-review", { status: "busy" });
      await settle(page, 500);
      await act(page, "session", "sess-visual-2", OTHER_SESSION_ASKS);
      await settle(page, 500);
      await act(page, "session", "sess-visual-3", { status: "crashed" });
    },
  },
  "sessions reordered and added elsewhere": {
    before: readList,
    change: async (page) => {
      await act(page, "addSession", "sess-visual-new", "Made elsewhere");
      await act(page, "order", ["sess-visual-1", "sess-live-review"]);
    },
  },
  "reply streams, reader at the end": { change: stream, meant: followsEnd },
  "reply streams, reader scrolled up": { before: scrollUp, change: stream },
  "reply streams while typing": { before: both(type, scrollUp), change: stream },
  toast: { change: (page) => act(page, "toast", "The file could not be saved.") },
};

for (const [name, { boot, before, change, load = false, meant }] of Object.entries(cases)) {
  test(`nothing moves: ${name}`, async ({ page, backend }) => {
    test.skip(
      desktop() && name === "connection lost, session list open",
      "the desktop list is always open",
    );
    await open(page, boot, MANUAL_UPDATES);
    if (!load) await ready(page);
    await before?.(page);
    await startTracking(page, load);
    await change(page, backend);
    await settle(page);
    await expectNoDisplacement(page, name, meant);
  });
}
