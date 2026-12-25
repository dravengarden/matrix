import { expect, test } from "bun:test";
import { markPlaceholder } from "../ui/primitives/loadingMarks";
import { UI_MOTION } from "../ui/tokens/designTokens";
import { continuityPage, type ContinuityPage, workspace } from "./continuityFixture";
import { markSurface, noteNavigation } from "./marks";
import { SIGNAL_COOLDOWN_MS, SIGNAL_PAGE_CAP } from "./reporter";

async function withPage(body: (page: ContinuityPage) => Promise<void>): Promise<void> {
  const page = continuityPage();
  const stop = page.start();
  try {
    await body(page);
  } finally {
    stop();
    expect(page.pending()).toBe(0);
    expect(page.watching()).toBe(0);
  }
}
const press = (page: ContinuityPage): void => {
  page.fire(page.document, "pointerdown");
  page.fire(page.document, "pointerup");
};

test("a blank page is reported once, a shell or content never", async () => {
  await withPage(async (page) => {
    page.root.paint = false;
    await page.run(5_000);
    expect(page.signals).toEqual([
      { signal: "blank_page", fields: { phase: "boot", elapsed_ms: 1_000, count: 1 } },
    ]);
  });
  // The document's own splash, before React commits anything.
  await withPage(async (page) => {
    await page.run(5_000);
    expect(page.signals).toEqual([]);
  });
  // A mark answers without one DOM lookup for this check.
  await withPage(async (page) => {
    page.root.paint = false;
    const unmount = markSurface();
    await page.run(5_000);
    unmount();
    expect(page.signals).toEqual([]);
  });
  // Nobody was looking, for all of the second or a part of it.
  await withPage(async (page) => {
    page.root.paint = false;
    await page.run(500);
    page.document.visibilityState = "hidden";
    page.fire(page.document, "visibilitychange");
    await page.run(100);
    page.document.visibilityState = "visible";
    page.fire(page.document, "visibilitychange");
    await page.run(5_000);
    expect(page.signals).toEqual([]);
  });
});

test("a navigation whose reading area stays empty is blank, a late skeleton is not", async () => {
  await withPage(async (page) => {
    await page.run(2_000);
    const area = page.element();
    page.show("data-cockpit-work-area", area);
    area.paint = false;
    // Stepping through a list: only where the reader stops is judged.
    noteNavigation("session");
    await page.run(300);
    noteNavigation("workspace");
    await page.run(3_000);
    expect(page.signals).toEqual([
      { signal: "blank_page", fields: { phase: "workspace", elapsed_ms: 1_000, count: 1 } },
    ]);
    page.clearSignals();
    noteNavigation("session");
    await page.run(180);
    area.paint = true;
    await page.run(3_000);
    expect(page.signals).toEqual([]);
  });
});

test("a placeholder that blinks is reported, the documented timings never", async () => {
  await withPage(async (page) => {
    let gone = markPlaceholder("explore_page");
    await page.run(48);
    gone();
    await page.run(16);
    expect(page.signals).toEqual([
      { signal: "placeholder_flash", fields: { region: "explore_page", visible_ms: 50, count: 1 } },
    ]);
    page.clearSignals();

    // Mounted hidden and gone before its 180 ms delay: nobody saw it.
    gone = markPlaceholder("viewport_restore", UI_MOTION.asyncSpinnerDelayMs);
    await page.run(150);
    gone();
    // Shown for the 280 ms minimum.
    gone = markPlaceholder("branches");
    await page.run(UI_MOTION.asyncSpinnerMinMs);
    gone();
    // Mounted and removed between two frames, as StrictMode does.
    markPlaceholder("tool_details")();
    gone = markPlaceholder("tool_details");
    await page.run(200);
    gone();
    // Gone before the busy page could paint one frame of it.
    gone = markPlaceholder("session_pane");
    page.block(60);
    gone();
    // The reader moved on.
    gone = markPlaceholder("config_bar");
    await page.run(48);
    press(page);
    gone();
    await page.run(16);
    expect(page.signals).toEqual([]);

    // Revealed after its delay, then gone at once: seen, and a flash.
    gone = markPlaceholder("ancestor_history", UI_MOTION.asyncSpinnerDelayMs);
    await page.run(UI_MOTION.asyncSpinnerDelayMs + 60);
    gone();
    await page.run(16);
    expect(page.signals.map(({ signal }) => signal)).toEqual(["placeholder_flash"]);
  });
});

test("a placeholder handed over in one commit is one placeholder", async () => {
  await withPage(async (page) => {
    let gone = markPlaceholder("conversation");
    await page.run(60);
    gone();
    gone = markPlaceholder("conversation");
    await page.run(60);
    gone();
    await page.run(16);
    expect(page.signals).toEqual([]);
  });
});

test("loading shown again over content is reported, a session switch never", async () => {
  await withPage(async (page) => {
    const load = async (ms: number): Promise<void> => {
      const gone = markPlaceholder("conversation");
      await page.run(ms);
      gone();
      await page.run(16);
    };
    // Slow network: a skeleton, then content.
    const leave = markSurface();
    await load(2_500);
    await page.run(20_000);
    expect(page.signals).toEqual([]);
    // A reconnect puts the skeleton back over the same conversation.
    await load(400);
    expect(page.signals.map(({ signal, fields }) => [signal, fields.region])).toEqual([
      ["placeholder_reentry", "conversation"],
    ]);
    page.clearSignals();
    await page.run(SIGNAL_COOLDOWN_MS);

    // Another session, opened by the reader or by the app itself.
    noteNavigation("session");
    await load(400);
    await page.run(5_000);
    const gone = markPlaceholder("conversation");
    await page.run(300);
    gone();
    leave();
    markSurface()();
    await page.run(200);
    await load(400);
    // The reader asked for the reload.
    await page.run(5_000);
    press(page);
    await page.run(200);
    await load(400);
    expect(page.signals).toEqual([]);
  });
});

test("a region that moves by itself is reported, with where it came to rest", async () => {
  await withPage(async (page) => {
    const { list, rows, header } = workspace(page);
    await page.run(1_500);
    // A banner above the list and the pane pushes both down.
    page.move(list, { y: 28 });
    for (const row of rows) page.move(row, { y: 28 });
    await page.run(100);
    page.move(header, { y: 28 });
    await page.run(1_000);
    expect(page.signals).toEqual([
      {
        signal: "layout_jump",
        fields: { region: "sidebar_row", shift_px: 28, returned: false, count: 1 },
      },
      {
        signal: "layout_jump",
        fields: { region: "pane_header", shift_px: 28, returned: false, count: 1 },
      },
    ]);
    page.clearSignals();
    await page.run(SIGNAL_COOLDOWN_MS);
    // There and back within the settle time.
    page.move(header, { y: 40 });
    await page.run(60);
    page.move(header, { y: -40 });
    await page.run(1_000);
    expect(page.signals.map(({ fields }) => fields)).toEqual([
      { region: "pane_header", shift_px: 40, returned: true, count: 1 },
    ]);
  });
});

test("a move the reader or the window caused is not a jump", async () => {
  await withPage(async (page) => {
    const { list, rows, header, composer } = workspace(page);
    const still = async (name: string, cause: () => void, change: () => void): Promise<void> => {
      await page.run(3_000);
      cause();
      await page.run(200);
      change();
      await page.run(3_000);
      expect({ [name]: page.signals }).toEqual({ [name]: [] });
    };
    // Rows trade places, by the reader's drag or by themselves: the first
    // row's place stays where it is.
    const swap = (): void => {
      page.move(rows[0]!, { y: 30 });
      page.move(rows[1]!, { y: -30 });
      list.firstElementChild = rows[1]!;
    };
    await still("drag a row", () => page.fire(page.document, "pointerdown"), swap);
    page.fire(page.document, "pointerup");
    await still(
      "reorder elsewhere",
      () => {},
      () => {
        page.move(rows[1]!, { y: 30 });
        page.move(rows[0]!, { y: -30 });
        list.firstElementChild = rows[0]!;
      },
    );
    await still(
      "scroll the list",
      () => page.fire(page.document, "scroll"),
      () => rows.forEach((row) => page.move(row, { y: -30 })),
    );
    await still(
      "keyboard opens",
      () => page.fire(page.visualViewport, "resize"),
      () => page.move(composer, { y: -290 }),
    );
    await still(
      "window resizes",
      () => page.fire(page.window, "resize"),
      () => page.move(header, { x: -200 }),
    );
    await still(
      "session switch",
      () => noteNavigation("session"),
      () => page.move(composer, { y: 120 }),
    );
    await still(
      "typed lines grow the Prompt",
      () => page.fire(page.document, "beforeinput"),
      () => page.move(composer, { y: -20 }),
    );
    await still(
      "a few pixels",
      () => {},
      () => page.move(header, { y: 6 }),
    );
    await still(
      "a pane closes",
      () => {},
      () => {
        header.isConnected = false;
        page.show("data-cockpit-pane-header", null);
      },
    );
  });
});

test("a long pane drag explains the move for as long as it is held", async () => {
  await withPage(async (page) => {
    const { header } = workspace(page);
    await page.run(1_500);
    page.fire(page.document, "touchstart", { touches: [{}] });
    page.fire(page.document, "pointercancel");
    for (let step = 0; step < 20; step += 1) {
      page.move(header, { x: 15 });
      await page.run(300);
    }
    page.fire(page.document, "touchend", { touches: [] });
    await page.run(3_000);
    expect(page.signals).toEqual([]);
  });
});

test("reports are bounded: a cooldown per place and a cap per page", async () => {
  await withPage(async (page) => {
    const { header } = workspace(page);
    const jump = async (rest: number): Promise<void> => {
      page.move(header, { y: header.rect.top > 100 ? -40 : 40 });
      await page.run(rest);
    };
    await page.run(1_500);
    for (let turn = 0; turn < 5; turn += 1) await jump(1_000);
    expect(page.signals.length).toBe(1);
    // The ones held back are counted in the next report.
    await page.run(SIGNAL_COOLDOWN_MS);
    await jump(1_000);
    expect(page.signals.map(({ fields }) => fields.count)).toEqual([1, 5]);
    for (let turn = 0; turn < 2 * SIGNAL_PAGE_CAP; turn += 1) {
      // The reader's next action takes a new reference.
      press(page);
      await page.run(SIGNAL_COOLDOWN_MS + 2_000);
      await jump(1_000);
    }
    expect(page.signals.length).toBe(SIGNAL_PAGE_CAP);
  });
});
