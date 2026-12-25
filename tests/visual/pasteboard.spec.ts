import type { Page } from "@playwright/test";
import { act, desktop, open, ready } from "./app.ts";
import { expect, test } from "./harness.ts";

// The iOS shell answers every pasteboard question on the app's main thread. The
// keyboard, touches and painting stand still until it does, and repeated
// questions queue up, so nothing but a press on Paste may ask.

const PIXEL =
  "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg==";

type ShellWindow = Window & { shellCalls: string[] };

/** The bridges of the iOS shell, with this on the pasteboard. */
async function openInShell(page: Page, content: "text" | "image"): Promise<void> {
  await page.addInitScript(
    ({ image, png }) => {
      const calls: string[] = [];
      const answer = (name: string, value: unknown) => () => {
        calls.push(name);
        return Promise.resolve(value);
      };
      const images = image ? [{ data: png, mimeType: "image/png", name: "shot.png" }] : [];
      Object.assign(window, {
        shellCalls: calls,
        __matrixNativeShell: true,
        __matrixClipboardImageStatus: answer("status", {
          changeCount: 1,
          hasImages: image,
          hasText: !image,
          imageCount: images.length,
        }),
        __matrixReadClipboard: answer("text", image ? "" : "pasted words"),
        __matrixReadClipboardImages: answer("images", { changeCount: 1, images }),
      });
    },
    { image: content === "image", png: PIXEL },
  );
  await open(page);
  await ready(page);
}

const calls = (page: Page): Promise<string[]> =>
  page.evaluate(() => (window as unknown as ShellWindow).shellCalls);

/** Ten agents work and report while the person writes. */
async function writeWhileAgentsReport(page: Page): Promise<void> {
  await act(page, "agents", 10, 1);
  if (desktop()) {
    await page.locator(".cm-content").first().click();
    await page.keyboard.press("i");
  } else {
    await page.locator("textarea:visible").first().tap();
    // The shell resizes the page itself when the keyboard opens.
    const { height, width } = page.viewportSize() ?? { height: 874, width: 402 };
    await page.setViewportSize({ height: height - 336, width });
    await expect(page.getByRole("button", { name: "Paste" })).toBeVisible();
  }
  await page.keyboard.type("half a thought ");
  for (let step = 2; step <= 12; step += 1) {
    await act(page, "agents", 10, step);
    await page.waitForTimeout(300);
  }
  await page.evaluate(() => {
    for (const name of ["focus", "pageshow", "matrix:native-resume", "matrix:clipboard-change"])
      window.dispatchEvent(new Event(name));
    document.dispatchEvent(new Event("visibilitychange"));
  });
  await page.waitForTimeout(300);
}

test("writing never asks the native pasteboard", async ({ page }) => {
  await openInShell(page, "image");
  await writeWhileAgentsReport(page);
  expect(await calls(page)).toEqual([]);
});

test("a press on Paste asks once and inserts the text", async ({ page }) => {
  test.skip(desktop(), "Desktop pastes with the keyboard");
  await openInShell(page, "text");
  await writeWhileAgentsReport(page);
  await page.getByRole("button", { name: "Paste" }).tap();
  await expect(page.locator("textarea:visible").first()).toHaveValue("half a thought pasted words");
  await expect(page.locator("textarea:visible").first()).toBeFocused();
  expect((await calls(page)).filter((name) => name === "status")).toHaveLength(1);
});

test("a press on Paste asks once and inserts the image", async ({ page }) => {
  test.skip(desktop(), "Desktop pastes with the keyboard");
  await openInShell(page, "image");
  await writeWhileAgentsReport(page);
  await page.getByRole("button", { name: "Paste" }).tap();
  const editor = page.locator("[data-mobile-editor-area] .cm-content");
  await expect(editor).toBeFocused();
  await expect(editor.getByRole("img", { name: "shot.png" })).toBeVisible();
  await expect.poll(() => calls(page)).toEqual(["status", "images"]);
});
