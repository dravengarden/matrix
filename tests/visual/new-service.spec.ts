import type { Page } from "@playwright/test";
import { OPEN_APP_SETTINGS_EVENT } from "../../web/src/appSettings.ts";
import type { NewServiceBoot } from "./app/contract.ts";
import { desktop, settle } from "./app.ts";
import { expect, test } from "./harness.ts";
import { commands, dispatch, loseNext, openNewService, requests } from "./newService.ts";

// The page of the new service keeps every function of the present page in its
// place. What the service cannot do yet is held: visible, disabled, with its
// reason, and without any request. `web/src/service/serviceFunctions.ts` decides.

const LATER = "Not available in the new Matrix yet";
const HELD = "[data-service-later]";

/** All that this page asks for by itself. Sign-in, list, conversation, push. */
const READS =
  /^(GET \/v1\/(me|projects|push)|POST \/v1\/(watch|transcript)|POST \/v1\/commands (list|history))$/;
async function expectQuiet(page: Page): Promise<void> {
  expect((await requests(page)).filter((name) => !READS.test(name))).toEqual([]);
}

async function start(page: Page, boot: NewServiceBoot = {}, path?: string): Promise<void> {
  await openNewService(page, boot, path);
  await expect(page.getByText("Step 1 is done").first()).toBeVisible();
  await page.evaluate(() => document.fonts.ready);
  await settle(page, 2_500);
}
async function openList(page: Page): Promise<void> {
  if (desktop()) return;
  await page.getByRole("button", { name: "Open sessions" }).first().tap();
  await settle(page, 900);
}
async function openSettings(page: Page): Promise<void> {
  await openList(page);
  const settings = page.getByRole("button", { name: "Settings", exact: true });
  await (desktop()
    ? page.locator("[data-desktop-global-action=settings]")
    : settings.last()
  ).click();
  await settle(page, 1_200);
}
const SURFACES: Record<string, (page: Page) => Promise<void>> = {
  conversation: async () => {},
  message: async (page) => {
    await page.getByText("Step 1 is done").first().click();
    await settle(page, 700);
  },
  queue: async (page) => {
    if (desktop()) await page.getByRole("button", { name: /^Queue · messages waiting/ }).click();
    await settle(page, 700);
  },
  sessions: openList,
  "session-menu": async (page) => {
    await openList(page);
    if (desktop()) {
      await page.locator("[data-desktop-session-row]").nth(1).hover();
    } else {
      await page.locator("button[aria-label='row actions n-second']").tap();
    }
    await settle(page, 900);
  },
  create: async (page) => {
    await openList(page);
    await page
      .getByRole("button", { name: desktop() ? /^New session/ : "Create" })
      .first()
      .click();
    await settle(page, 1_200);
  },
  delivery: async (page) => {
    if (desktop()) {
      await page.locator(".cm-content").first().click();
      await page.keyboard.press("i");
    } else await page.locator("textarea:visible").first().click();
    await page.keyboard.type("half a thought");
    await settle(page, 700);
    const send = page.getByRole("button", { name: desktop() ? /Choose delivery mode/ : /^send$/i });
    if (desktop()) await send.first().click();
    else await send.last().tap();
    await settle(page, 900);
  },
  settings: openSettings,
  account: async (page) => {
    await openSettings(page);
    await page
      .locator(desktop() ? "[data-settings-section='10']" : "[data-mobile-settings-route=account]")
      .click();
    await settle(page, 900);
  },
  notifications: async (page) => {
    await openSettings(page);
    await page
      .locator(
        desktop() ? "[data-settings-section='3']" : "[data-mobile-settings-route=notifications]",
      )
      .click();
    await settle(page, 900);
  },
  session: async (page) => {
    await page
      .getByRole("button", { name: desktop() ? "Open session run configuration" : /^options/ })
      .click();
    await settle(page, 1_200);
  },
};

test.beforeEach(() => {
  test.skip(test.info().project.name === "ipad", "phone and desktop show every held control");
});

for (const theme of ["light", "dark"] as const)
  for (const name of [
    "queue",
    "sessions",
    "session-menu",
    "delivery",
    "settings",
    "account",
    "notifications",
    "session",
    "create",
  ])
    test(`new service ${name} ${theme}`, async ({ page }) => {
      await page.emulateMedia({ colorScheme: theme, reducedMotion: "reduce" });
      await start(page, { queued: 2 });
      await SURFACES[name]?.(page);
      await page.mouse.move(0, 0);
      await expect(page).toHaveScreenshot(`new-service-${name}-${theme}.png`);
    });

interface Seen {
  name: string;
  reason: string;
  focusable: boolean;
  x: number;
  y: number;
  hit: boolean;
}
/** Every held control on screen, brought into view and aimed at. */
const heldControls = (page: Page, index: number): Promise<Seen | null> =>
  page.evaluate(
    ([selector, at]) => {
      const controls =
        "button, a[href], input, select, [role='button'], [role='menuitem'], [role='menuitemradio']";
      const all = [...document.querySelectorAll<HTMLElement>(controls)].filter((node) => {
        const box = node.getBoundingClientRect();
        return (
          node.closest(selector) !== null &&
          node.closest("[aria-hidden='true'], [inert]") === null &&
          box.width > 0 &&
          getComputedStyle(node).opacity !== "0"
        );
      });
      const node = all[at];
      if (!node) return null;
      node.scrollIntoView({ block: "nearest", inline: "nearest" });
      const box = node.getBoundingClientRect();
      const x = box.left + box.width / 2;
      const y = box.top + box.height / 2;
      const top = document.elementFromPoint(x, y);
      return {
        name: (node.getAttribute("aria-label") ?? node.textContent ?? "").trim().slice(0, 60),
        reason: node.closest(selector)?.getAttribute("data-service-later") ?? "",
        focusable: !node.matches(":disabled"),
        x,
        y,
        hit: top !== null && (node.contains(top) || top.contains(node)),
      };
    },
    [HELD, index] as const,
  );
/** What a control could have opened or changed. */
const shape = (page: Page): Promise<string> =>
  page.evaluate(() =>
    [
      location.href,
      ...[...document.querySelectorAll("[role='dialog'], [role='menu'], [role='listbox']")].map(
        (node) => node.getAttribute("aria-label") ?? node.getAttribute("role"),
      ),
      document
        .querySelector("[data-mobile-settings-level]")
        ?.getAttribute("data-mobile-settings-level"),
      document.querySelector("[data-settings-section][aria-current]")?.getAttribute("aria-label"),
    ].join("|"),
  );

// The notifications of this browser work, so nothing there is held.
for (const name of Object.keys(SURFACES).filter((surface) => surface !== "notifications"))
  test(`held controls on ${name} say why and send nothing`, async ({ page }) => {
    test.setTimeout(120_000);
    await start(page, { queued: 2 });
    await SURFACES[name]?.(page);
    if (process.env.OUT)
      await page.screenshot({ path: `${process.env.OUT}/${test.info().project.name}-${name}.png` });
    const before = await shape(page);
    let used = 0;
    for (let index = 0; index < 60; index += 1) {
      const held = await heldControls(page, index);
      if (held === null) break;
      expect(held.focusable, `${held.name} can be reached`).toBe(true);
      if (!held.hit) continue;
      // Bringing it into view scrolls, and a scroll takes an open reason away.
      await page.waitForTimeout(80);
      if (desktop()) await page.mouse.click(held.x, held.y);
      else await page.touchscreen.tap(held.x, held.y);
      await expect(page.locator("[data-service-reason]").first(), held.name).toContainText(
        held.reason,
      );
      if (desktop()) {
        await page.keyboard.press("Enter");
        await page.keyboard.press(" ");
      }
      expect(await shape(page), held.name).toBe(before);
      used += 1;
    }
    expect(used, "the surface holds something").toBeGreaterThan(0);
    await expectQuiet(page);
  });

test("no shortcut, address or event gets around a held function", async ({ page }) => {
  test.setTimeout(120_000);
  await start(page, { queued: 1 });
  const before = await shape(page);
  if (desktop()) {
    await page.keyboard.press("Escape");
    for (const chord of [
      ["Control+Shift+Period"],
      ["Control+Shift+L"],
      ["Control+s"],
      [" ", "t", "u"],
      [" ", "t", "a"],
      [" ", "t", "n"],
      [" ", "t", "l"],
      [" ", "t", "f"],
      [" ", "w", "n"],
      [" ", "x"],
      [" ", "?"],
    ]) {
      for (const key of chord) await page.keyboard.press(key);
      await settle(page, 250);
      expect(await shape(page), chord.join(" ")).toBe(before);
    }
  }
  for (const tab of [
    "machines",
    "providers",
    "integration",
    "info",
    "experiments",
    "evals",
    "usage",
  ]) {
    await page.evaluate(
      ([name, value]) => window.dispatchEvent(new CustomEvent(name, { detail: { tab: value } })),
      [OPEN_APP_SETTINGS_EVENT, tab] as const,
    );
    await settle(page, 600);
  }
  await expectQuiet(page);
  for (const path of [
    "/?session=n-first#evals",
    "/?session=n-first&evals=1",
    "/?session=n-first#drafts",
    "/?session=n-first#drafts/d-1",
    "/?session=n-first#browser/b-1",
    "/?session=n-first#pinned-docs/doc-1",
    "/?session=n-first&automation=a-1&run=r-1",
  ]) {
    await page.goto("about:blank");
    await page.goto(path);
    await expect(page.getByText("Step 1 is done").first(), path).toBeVisible();
    await settle(page, 1_000);
    await expectQuiet(page);
  }
});

test("the list shows the mark of each provider", async ({ page }) => {
  await start(page);
  await openList(page);
  for (const name of ["Codex", "Antigravity"])
    // A row is one button, so the mark has no role of its own there.
    await expect(
      page.locator(`svg[aria-label="${name}"]`).filter({ visible: true }).first(),
    ).toBeVisible();
});

test("both windows of an account show, and an old reading says that it is old", async ({
  page,
}) => {
  await start(page, { quota: true });
  const bar = page.locator("[data-desktop-quota]");
  if (desktop()) {
    await expect(bar).toContainText("personal");
    await expect(bar).toContainText("39%");
    await expect(bar).toContainText(/research5h88%.*W56%/);
    await expect(bar).not.toContainText("stale");
  }
  await start(page, { quota: true, quotaOld: true });
  if (desktop()) {
    // The ended window is not shown as current. The old one is marked.
    await expect(bar).toContainText(/research · staleW56%/);
    await expect(bar).not.toContainText("88%");
  }
  await openSettings(page);
  await page.getByText("Usage").filter({ visible: true }).first().click();
  await settle(page, 900);
  await expect(page.getByRole("img", { name: "Cached usage" })).toHaveCount(1);
  if (desktop()) return;
  await page.getByText("research", { exact: true }).filter({ visible: true }).last().click();
  await expect(page.getByText("Gemini Models · 5h")).toBeVisible();
  await expect(page.getByText("Gemini Models · Weekly")).toBeVisible();
  await expect(page.getByText("The native quota query failed.")).toBeVisible();
});

test("a starting worker is progress and a refused one tells its reason", async ({ page }) => {
  await start(page, { waking: "starting" });
  await expect(page.getByText("Starting the agent…").first()).toBeVisible();
  await expect(page.getByText("Waiting for worker readiness.")).toHaveCount(0);
  await start(page, { waking: "refused" });
  await expect(page.getByText("The worker could not start.").first()).toBeVisible();
});

test("a lost connection is not called a missing function", async ({ page }) => {
  // The pinned WebKit has no push of its own.
  await page.addInitScript(() => {
    if (!("PushManager" in window)) Object.assign(window, { PushManager: class {} });
  });
  await start(page, { pushLost: true });
  await SURFACES["notifications"]?.(page);
  await expect(page.getByText("Session notifications").first()).toBeVisible();
  await expect(page.getByText(/^Connection problem/).first()).toBeVisible();
});

for (const theme of ["light", "dark"] as const)
  test(`new service login ${theme}`, async ({ page }) => {
    await page.emulateMedia({ colorScheme: theme, reducedMotion: "reduce" });
    await openNewService(page, { signedOut: true });
    await expect(page.getByText("Sign in", { exact: true }).last()).toBeVisible();
    await page.evaluate(() => document.fonts.ready);
    await settle(page, 1_000);
    await expect(page).toHaveScreenshot(`new-service-login-${theme}.png`, {
      // The port of this run.
      mask: [page.getByText(/^127\.0\.0\.1:\d+$/)],
    });
  });

test("an ended sign-in locks the page and keeps the typed text", async ({ page }) => {
  await start(page);
  if (desktop()) {
    await page.locator(".cm-content").first().click();
    await page.keyboard.press("i");
  } else await page.locator("textarea:visible").first().click();
  await page.keyboard.type("half a thought");
  await page.evaluate(() => {
    (window as unknown as { matrixNewService: { signOut(): void } }).matrixNewService.signOut();
  });
  await expect(page.getByRole("dialog").getByText("Sign in again")).toBeVisible();
  await expect(page.getByText("half a thought").first()).toBeAttached();
});

test("Start session stays within reach on a small phone", async ({ page }) => {
  test.skip(desktop(), "a desktop window has room");
  await page.setViewportSize({ width: 320, height: 568 });
  await start(page, { offers: true });
  await SURFACES["create"]?.(page);
  const send = page.getByRole("button", { name: /^Start/ }).last();
  await expect(send).toBeInViewport({ ratio: 1 });
  await page.getByRole("dialog").getByRole("textbox").first().click();
  await page.setViewportSize({ width: 320, height: 330 });
  await settle(page, 500);
  await expect(send).toBeInViewport({ ratio: 1 });
});

test("the account card invents nothing", async ({ page }) => {
  test.skip(!desktop(), "the phone has no such card");
  await start(page);
  await SURFACES["account"]?.(page);
  const card = page.locator("[data-section-8-identity]");
  await expect(card).toContainText("Full sign-in");
  await expect(card).toContainText("Primary sign-in · Matrix");
  await expect(card).not.toContainText(/Signed in as|Passkey|Idle|Password/);
});

test("a waiting message is edited, moved and withdrawn, one command each", async ({ page }) => {
  await start(page, { queued: 3 });
  await SURFACES["queue"]?.(page);
  const list = page.getByRole("region", { name: "Queued messages" });
  const press = (name: string, index: number) =>
    list.getByRole("button", { name, exact: true }).nth(index).click();
  await press("Edit message", 0);
  await list.getByRole("textbox", { name: "Edit message" }).fill("Better words");
  await loseNext(page, "replace");
  await list.getByRole("button", { name: "Save" }).click();
  // The answer was lost: look the change up, never send it again.
  await list.getByRole("button", { name: "Check again" }).click();
  await expect(list.getByText("Better words")).toBeVisible();
  await expect(list.getByRole("textbox")).toHaveCount(0);
  await press("Move down", 0);
  await expect(list.getByText(/Better words|Waiting prompt/)).toHaveText([
    "Waiting prompt 2",
    "Better words",
    "Waiting prompt 3",
  ]);
  await press("Withdraw message", 2);
  await expect(list.getByText("Waiting prompt 3")).toHaveCount(0);
  expect((await commands(page)).map(({ tag }) => tag)).toEqual(["replace", "reorder", "withdraw"]);

  // The worker is faster than the person: the typed text stays readable.
  await press("Edit message", 1);
  await list.getByRole("textbox", { name: "Edit message" }).fill("Too late");
  await dispatch(page, "q-1");
  await list.getByRole("button", { name: "Save" }).click();
  await expect(page.getByRole("textbox", { name: "Unsaved change" })).toHaveValue("Too late");
});
