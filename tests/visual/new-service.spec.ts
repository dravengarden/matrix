import type { Page } from "@playwright/test";
import { OPEN_APP_SETTINGS_EVENT } from "../../web/src/appSettings.ts";
import type { NewServiceBoot } from "./app/contract.ts";
import { desktop, settle } from "./app.ts";
import { expect, test } from "./harness.ts";
import { commands, dispatch, loseNext, openNewService, requests } from "./newService.ts";

// Looking around must never submit a command or contact the old service.
async function expectQuiet(page: Page): Promise<void> {
  const reads =
    /^(GET \/v1\/|POST \/v1\/(watch|transcript|session-tools|commands (list|history|drafts|lookup))$)/;
  expect((await requests(page)).filter((name) => !reads.test(name))).toEqual([]);
  expect(await commands(page)).toEqual([]);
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
  queue: async (page) => {
    if (desktop()) await page.getByRole("button", { name: /^Queue · messages waiting/ }).click();
    else await page.getByRole("button", { name: /^Expand queued messages/i }).tap();
    await expect(page.getByText("Waiting prompt 2", { exact: true }).first()).toBeVisible();
    await settle(page, 700);
  },
  sessions: openList,
  "session-menu": async (page) => {
    await openList(page);
    if (desktop()) {
      await page.locator('[data-desktop-item="n-second"]').first().focus();
      await page.keyboard.press("s");
      await expect(
        page.getByRole("menu", { name: "Write the release notes actions" }),
      ).toBeVisible();
    } else {
      await page.locator("button[aria-label='row actions n-second']").tap();
    }
    await expect(page.getByRole("menuitem", { name: /^Rename/ })).toBeVisible();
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
    const send = page.getByRole("button", {
      name: desktop() ? /Choose delivery mode/ : "Choose delivery",
    });
    if (desktop()) await send.first().click();
    else await send.last().tap();
    await expect(page.locator("[data-delivery-command=next]").first()).toBeVisible();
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
  test.skip(test.info().project.name === "ipad", "these surfaces have phone and desktop layouts");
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
      await start(
        page,
        name === "queue" || name === "delivery"
          ? { queued: 2, running: true, offers: true }
          : { offers: true, quota: name === "session" },
      );
      await SURFACES[name]?.(page);
      if (name === "account" && !desktop())
        await expect(page.getByText(/This browser · Expires/)).toBeVisible();
      if (name === "session") {
        await expect(
          page.getByText(/Tools unavailable|Could not load registered accounts/),
        ).toHaveCount(0);
        await expect(page.getByText("Memory", { exact: true }).first()).toBeVisible();
      }
      await page.mouse.move(0, 0);
      await expectQuiet(page);
      await expect(page).toHaveScreenshot(`new-service-${name}-${theme}.png`);
    });

test("opening settings and deep links never changes service state", async ({ page }) => {
  test.setTimeout(120_000);
  await start(page, { queued: 1, running: true });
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
    await expect.poll(() => requests(page), { message: path }).toContain("POST /v1/commands list");
    await settle(page, 1_000);
    await expectQuiet(page);
  }
});

test("the list shows the mark of each provider", async ({ page }) => {
  await start(page);
  await openList(page);
  // A row is one button, so the mark has no role of its own there.
  for (const name of ["Codex", "Antigravity"])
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
  const editor = page.locator(desktop() ? ".cm-content:visible" : "textarea:visible").first();
  const text = () => (desktop() ? editor.innerText() : editor.inputValue());
  await expect.poll(text).toBe("half a thought");
  await page.evaluate(() => {
    (window as unknown as { matrixNewService: { signOut(): void } }).matrixNewService.signOut();
    window.dispatchEvent(new Event("online"));
  });
  await expect(
    page.locator("a[href='/auth/sign-in']").filter({ visible: true }).last(),
  ).toBeVisible();
  await expect(editor).toHaveCount(0);
  await expect(page.getByText("Step 1 is done").first()).toHaveCount(0);
  await expectQuiet(page);
  // The same person returns after the service refreshes the sign-in.
  await page.evaluate(() => sessionStorage.removeItem("visual-expired"));
  await page.goto("/?session=n-first");
  await expect.poll(text).toBe("half a thought");
  await expectQuiet(page);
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

async function editFirst(page: Page, late = false) {
  const before = "Waiting prompt 1";
  const text = before + " revised";
  if (desktop()) {
    await page.getByRole("button", { name: "Edit message", exact: true }).first().click();
    const editor = page.locator(".cm-content:visible").first();
    await expect(editor).toContainText(before);
    await editor.click();
    await editor.press("i");
    await editor.press("End");
    await expect(editor).toBeFocused();
    await page.keyboard.insertText(" revised");
    await expect(editor).toHaveText(text);
    if (late) await dispatch(page, "q-1");
    await page.locator('[data-composer-action="save-edit"]').click();
  } else {
    await page.getByRole("button", { name: "message actions", exact: true }).first().tap();
    await page.getByRole("menuitem", { name: "Edit", exact: true }).tap();
    const editor = page.locator("[data-mobile-pending-editor] textarea:visible").first();
    await expect(editor).toHaveValue(before);
    await editor.fill(text);
    if (late) await dispatch(page, "q-1");
    await page.getByRole("button", { name: "Hide keyboard" }).first().click();
  }

  return text;
}
test("an edit with a lost answer is looked up once", async ({ page }) => {
  await start(page, { queued: 3, running: true, offers: true });
  await SURFACES["queue"]?.(page);
  await loseNext(page, "replace");
  const text = await editFirst(page);
  await expect
    .poll(async () => (await requests(page)).filter((r) => r.endsWith(" lookup")))
    .toHaveLength(1);
  expect(await commands(page)).toMatchObject([
    { tag: "replace", prompt: "q-1", session: "n-first", text },
  ]);
  if (desktop()) {
    const items = page.locator("[data-desktop-pending-list] [data-desktop-item]");
    await expect(items.first()).toContainText(text);
    const row = (id: string) => page.locator('[data-desktop-item="' + id + '"]');
    await row("q-1").focus();
    await row("q-1").getByRole("button", { name: "Move down" }).click();
    await expect(items).toContainText(["Waiting prompt 2", text, "Waiting prompt 3"]);
    await row("q-3").focus();
    await row("q-3").getByRole("button", { name: "Remove message" }).click();
    await page
      .getByRole("dialog", { name: /Remove queued/ })
      .getByRole("button", { name: /^Remove/ })
      .click();
    await expect(items).toHaveCount(2);
    await expect(items).toContainText(["Waiting prompt 2", text]);
    await page.getByRole("button", { name: /^Drafts · saved prompts/ }).click();
    await expect(page.getByText(/No drafts yet/).first()).toBeVisible();
    await expect(row("q-3")).toHaveCount(0);
    expect(await commands(page)).toMatchObject([
      { tag: "replace" },
      { tag: "reorder", prompts: ["q-2", "q-1", "q-3"] },
      { tag: "withdraw", prompt: "q-3" },
    ]);
  } else {
    await expect(page.getByText(text, { exact: true }).first()).toBeVisible();
    await expect(page.locator("[data-mobile-pending-editor]")).toHaveCount(0);
    expect(await commands(page)).toHaveLength(1);
  }
});
test("when the worker takes the row first, the edit stays readable", async ({ page }) => {
  await start(page, { queued: 2, running: true, offers: true });
  await SURFACES["queue"]?.(page);
  const text = await editFirst(page, true);
  await expect(
    page.getByText("That message was already sent. Your edit is saved as a draft.").first(),
  ).toBeVisible();
  if (desktop()) await page.getByRole("button", { name: /^Drafts · saved prompts/ }).click();
  await expect(page.getByText(text, { exact: true }).filter({ visible: true })).toHaveCount(1);
  await expect
    .poll(() => commands(page))
    .toMatchObject([
      { tag: "replace", prompt: "q-1", session: "n-first", text },
      { tag: "save_draft", session: "n-first", text },
    ]);
});
