import type { Locator, Page } from "@playwright/test";
import { act, desktop, open, ready, settle } from "./app.ts";
import { expect, test, type VisualWindow } from "./harness.ts";

// A request that appears by itself must not be answered by a press that was
// not meant for it: web/src/arrivalPressGuard.ts, 600ms.

/** Leaves room for the real pointer to be read inside the 600ms. */
const EARLY_MS = 450;
const PAST_GUARD_MS = 900;

interface Request {
  readonly show: "approval" | "callApproval" | "delegatedApproval" | "question";
  readonly button: RegExp;
  readonly answer: string;
}

const requests: Record<string, Request> = {
  approval: { answer: "sess-live-ui:allow_once", button: /^Allow once/, show: "approval" },
  "call approval": { answer: "sess-live-ui:once", button: /^Allow once/, show: "callApproval" },
  "delegated approval": {
    answer: "sess-visual-1:allow_once",
    button: /^Allow once/,
    show: "delegatedApproval",
  },
  question: { answer: "sess-live-ui:decline", button: /^Decline/, show: "question" },
};

interface Point {
  readonly x: number;
  readonly y: number;
}

const answerButton = (page: Page, { button }: Request): Locator =>
  page.getByRole("button", { name: button }).filter({ visible: true }).last();

const answers = (page: Page): Promise<string[]> =>
  page.evaluate(() => [...(window as unknown as VisualWindow).matrixVisual.answers()]);

async function middle(button: Locator): Promise<Point> {
  const box = await button.boundingBox();
  if (box === null) throw new Error("the button is not on screen");
  return { x: box.x + box.width / 2, y: box.y + box.height / 2 };
}

/** Times each press before the application can swallow it. */
async function start(page: Page): Promise<void> {
  await page.addInitScript(() => {
    const seen = { leaked: [] as string[], pressedAt: 0, shownAt: 0 };
    Object.assign(window, { matrixPresses: seen });
    const time = (event: Event): void => void (seen.pressedAt = event.timeStamp);
    window.addEventListener("pointerdown", time, true);
  });
  await open(page);
}

/** Where the answer will appear: shown once, then the page starts over. */
async function foresee(page: Page, request: Request): Promise<Point> {
  await start(page);
  await ready(page);
  await act(page, request.show);
  await expect(answerButton(page, request)).toBeVisible();
  await settle(page);
  return middle(answerButton(page, request));
}

async function startOver(page: Page): Promise<void> {
  await page.reload();
  await ready(page);
}

/** Notes when the button first covers `at`, and what a press leaks from then on. */
async function watch(page: Page, at: Point, button: RegExp): Promise<void> {
  await page.evaluate(
    ([{ x, y }, source]) => {
      const name = new RegExp(source);
      const { matrixPresses: seen } = window as unknown as {
        matrixPresses: { leaked: string[]; shownAt: number };
      };
      const look = (): void => {
        const text = document.elementFromPoint(x, y)?.closest("button")?.textContent ?? "";
        if (name.test(text)) seen.shownAt = performance.now();
        else requestAnimationFrame(look);
      };
      look();
      const leak = (event: Event): void => {
        if (seen.shownAt > 0) seen.leaked.push(event.type);
      };
      for (const type of ["pointerdown", "mousedown", "touchstart", "click"])
        window.addEventListener(type, leak);
    },
    [at, button.source] as const,
  );
}

const watched = (page: Page) =>
  page.evaluate(
    () =>
      (
        window as unknown as {
          matrixPresses: { leaked: string[]; pressedAt: number; shownAt: number };
        }
      ).matrixPresses,
  );

/** What a swallowed press must leave as it was. */
const scene = (page: Page): Promise<string> =>
  page.evaluate(() => {
    const places = [...document.body.querySelectorAll("button, p, li, pre, textarea")].map(
      (node) => {
        const { height, left, top, width } = node.getBoundingClientRect();
        return `${left},${top},${width},${height}`;
      },
    );
    const ripples = document.querySelectorAll(".MuiTouchRipple-rippleVisible").length;
    const focus = document.activeElement?.outerHTML.slice(0, 200) ?? "";
    return [ripples, focus, String(getSelection()), ...places].join("|");
  });

/** The scene once the arrival itself has come to rest: message actions follow
 * the pointer a few frames after the held press ends. */
async function rest(page: Page): Promise<string> {
  let last = await scene(page);
  for (let calm = 0; calm < 3; ) {
    await page.evaluate(() => new Promise(requestAnimationFrame));
    const now = await scene(page);
    calm = now === last ? calm + 1 : 0;
    last = now;
  }
  return last;
}

/** A press the person starts now: a finger on touch devices, else the mouse. */
const press = (page: Page, { x, y }: Point): Promise<void> =>
  desktop() ? page.mouse.click(x, y) : page.touchscreen.tap(x, y);

/** Runs `early` right after the request appeared. A busy host can be too slow
 * to press in time; such a round proves nothing and is played again. */
async function onArrival(
  page: Page,
  at: Point,
  request: Request,
  early: () => Promise<void>,
): Promise<void> {
  await expect(async () => {
    await startOver(page);
    await watch(page, at, request.button);
    await page.mouse.move(at.x, at.y);
    await early();
    const { pressedAt, shownAt } = await watched(page);
    expect(shownAt, "the button appeared under the pointer").toBeGreaterThan(0);
    expect(pressedAt).toBeGreaterThan(shownAt);
    expect(pressedAt - shownAt, "pressed in time").toBeLessThan(EARLY_MS);
  }).toPass({ timeout: 45_000 });
}

const appears = (page: Page): Promise<unknown> =>
  page.waitForFunction(
    () => (window as unknown as { matrixPresses: { shownAt: number } }).matrixPresses.shownAt > 0,
  );

test.describe("a press never answers a request it was not meant for", () => {
  test.setTimeout(120_000);

  for (const [name, request] of Object.entries(requests)) {
    test(`${name}: held while it arrives, and pressed right after`, async ({ page }) => {
      const at = await foresee(page, request);
      let before = "";
      await onArrival(page, at, request, async () => {
        await page.mouse.down();
        await act(page, request.show);
        await appears(page);
        await page.mouse.up();
        before = await rest(page);
        // The held press ended outside the panel, where it began.
        await page.evaluate(() => {
          const { matrixPresses } = window as unknown as { matrixPresses: { leaked: string[] } };
          matrixPresses.leaked = [];
        });
        await press(page, at);
      });
      const after = await scene(page);
      await settle(page, PAST_GUARD_MS);
      expect(await answers(page), "nothing was sent, then or later").toEqual([]);
      expect(after, "nothing moved, took focus or lit up").toBe(before);
      expect((await watched(page)).leaked, "no press passed the panel").toEqual([]);

      await press(page, at);
      await expect.poll(() => answers(page)).toEqual([request.answer]);
    });

    test(`${name}: pressed right after it arrives, released late`, async ({ page }) => {
      const at = await foresee(page, request);
      await onArrival(page, at, request, async () => {
        await act(page, request.show);
        await appears(page);
        await page.mouse.down();
      });
      await settle(page, PAST_GUARD_MS);
      await page.mouse.up();
      await settle(page, 300);
      expect(await answers(page)).toEqual([]);

      await press(page, at);
      await expect.poll(() => answers(page)).toEqual([request.answer]);
    });
  }

  test("a press on one approval does not answer the one that replaces it", async ({ page }) => {
    const request = requests.approval as Request;
    const at = await foresee(page, request);
    await settle(page, PAST_GUARD_MS);
    await page.mouse.move(at.x, at.y);
    await page.mouse.down();
    await act(page, "approvalReplaced");
    await expect(page.getByText(/replacement\.example/).last()).toBeVisible();
    await settle(page, PAST_GUARD_MS);
    await page.mouse.up();
    // Touch engines send the click to whatever is under the finger by now.
    await answerButton(page, request).evaluate((button) =>
      button.dispatchEvent(
        new PointerEvent("click", { bubbles: true, cancelable: true, detail: 1, pointerId: 1 }),
      ),
    );
    await settle(page, 300);
    expect(await answers(page)).toEqual([]);

    await press(page, await middle(answerButton(page, request)));
    await expect.poll(() => answers(page)).toEqual([request.answer]);
  });

  test("a click without a pointer, as assistive technology sends, answers at once", async ({
    page,
  }) => {
    const request = requests.approval as Request;
    const at = await foresee(page, request);
    await startOver(page);
    await watch(page, at, request.button);
    await act(page, request.show);
    await page.evaluate(async ({ x, y }) => {
      const { matrixPresses: seen } = window as unknown as { matrixPresses: { shownAt: number } };
      while (seen.shownAt === 0) await new Promise(requestAnimationFrame);
      document.elementFromPoint(x, y)?.closest("button")?.click();
    }, at);
    await expect.poll(() => answers(page)).toEqual([request.answer]);
  });

  test("Peek, opened on purpose, answers at once", async ({ page }) => {
    test.skip(!desktop(), "Peek is a desktop control");
    const request = { ...(requests.approval as Request), answer: "sess-visual-1:allow_once" };
    await start(page);
    await ready(page);
    await act(page, "approvalElsewhere");
    const peek = page.getByRole("button", { name: /^Peek/ });
    await peek.click();
    const at = await middle(answerButton(page, request));
    await expect(async () => {
      await startOver(page);
      await act(page, "approvalElsewhere");
      await expect(peek).toBeVisible();
      await watch(page, at, request.button);
      await peek.click();
      await appears(page);
      await page.mouse.click(at.x, at.y);
      const { pressedAt, shownAt } = await watched(page);
      expect(pressedAt - shownAt, "pressed in time").toBeLessThan(EARLY_MS);
    }).toPass({ timeout: 45_000 });
    await expect.poll(() => answers(page)).toEqual([request.answer]);
  });
});
