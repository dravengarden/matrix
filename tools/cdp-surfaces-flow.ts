// The `surfaces` flow of tools/cdp-keyboard-acceptance.ts: the real Desktop
// App with trusted keys, for the Composer's surfaces and the work pane's
// Conversation/Review views.
import type { AcceptanceDriver } from "./cdp-run-config-flow.ts";

// Composer surfaces in the real Desktop App: a trusted Escape reaches each
// surface through the Desktop key dispatcher, as a physical key does.
async function checkFoldGroupFlow(
  driver: Pick<AcceptanceDriver, "key" | "until" | "results">,
  focusIn: (region: string) => string,
): Promise<void> {
  const { key, until, results } = driver;
  const sidebarFolded = 'document.querySelector("[data-cockpit-navigator][hidden]")';
  const promptFolded = 'document.querySelector("[data-desktop-pane=prompt][hidden]")';
  const panes = 'document.querySelectorAll("[data-desktop-stage-pane]").length';
  await key(" ");
  await key("w");
  await until(`document.querySelector('[data-desktop-leader-menu="group:w"]')`, "␣W opens the Window group");
  await key("s");
  await until(sidebarFolded, "␣WS collapses Sessions");
  await key(" ");
  await key("w");
  await key("s");
  await until("!(" + sidebarFolded + ")", "␣WS expands Sessions");
  // V4 pane zoom is independent of Stage Zen (L2).
  await key(" ");
  await key("c");
  await until(focusIn("conversation.transcript"), "␣C focuses Conversation before zoom");
  await key(" ");
  await key("w"); await key("l"); await key("2");
  await until(panes + " === 2", "␣WL2 splits the stage");
  await key(" "); await key("z");
  await until(panes + " === 1", "␣Z zooms the focused tile");
  await key(" ");
  await key("z");
  await until(panes + " === 2", "␣Z restores the split");
  await key(" "); await key("w"); await key("l"); await key("1");
  await until(panes + " === 1", "␣WL1 restores the single tile");
  await key(" "); await key("u"); await key("z");
  await until("(" + sidebarFolded + ") && (" + promptFolded + ")", "␣UZ hides shell chrome");
  await key(" "); await key("u"); await key("z");
  await until("!(" + sidebarFolded + ") && !(" + promptFolded + ")", "␣UZ restores shell chrome");
  await key(" ");
  await key("w");
  await key("p");
  await until(promptFolded, "␣WP collapses Prompt");
  await key(" ");
  await key("w");
  await key("a");
  await until("!(" + sidebarFolded + ") && !(" + promptFolded + ")", "␣WA expands all panes");
  results.push("V4: ␣WS/␣WP toggle chrome; ␣WL2/␣Z split, zoom and restore; ␣UZ Stage Zen; ␣WA restores chrome");
}

export async function checkDefaultVimJj(
  page: AcceptanceDriver["page"],
  key: AcceptanceDriver["key"],
  until: AcceptanceDriver["until"],
  check: AcceptanceDriver["check"],
  editorText: () => Promise<string>,
): Promise<void> {
  const before = await editorText();
  await key("j");
  await key("j");
  await until(
    "document.activeElement?.matches('[data-vim-command-sink]') === true",
    "jj enters Vim Normal",
  );
  const after = await editorText();
  check(after === before, `jj removes first j (got ${JSON.stringify(after)})`);
  // Under CJK IME composition (`j` → `j'j`), jj cancels marked text, enters
  // Normal cleanly, and immediately allows the next Space leader key.
  await key("A", 8);
  await until("document.activeElement?.matches('.cm-content') === true", "A re-enters Insert");
  await page.send("Input.imeSetComposition", { text: "j", selectionStart: 1, selectionEnd: 1 });
  await page.send("Input.imeSetComposition", { text: "j'j", selectionStart: 3, selectionEnd: 3 });
  await until(
    "document.activeElement?.matches('[data-vim-command-sink]') === true",
    "IME j'j aborts composition and enters Vim Normal",
  );
  const afterIme = await editorText();
  check(afterIme === before, `IME j'j leaves no marked text (got ${JSON.stringify(afterIme)})`);
  await key(" ");
  await until(
    "document.querySelector('[data-desktop-leader-menu]')",
    "Space immediately arms leader after IME j'j",
  );
  await key("Escape");
  await until(
    "!document.querySelector('[data-desktop-leader-menu]')",
    "Escape dismisses leader after IME j'j",
  );
}

async function checkSidebarViewFlow(driver: AcceptanceDriver): Promise<void> {
  const { page, key, until, check, shot, results, mac } = driver;
  const leader = async (...keys: string[]) => {
    await key("k", mac ? 4 : 1);
    for (const value of keys) await key(value);
  };
  const sidebar = 'document.querySelector("[data-cockpit-navigator]")';
  const viewTrigger = `${sidebar}.querySelector('[data-ui-choice-menu="Navigator"]')`;
  const viewMenu = "document.querySelector('[data-ui-choice-menu-popup=\"Navigator\"]')";
  await leader("s", "1");
  await until(`!${sidebar}.hidden && ${viewTrigger}`, "Workspace Navigator is visible");
  check(
    await page.evaluate<boolean>(`Boolean(${viewTrigger}.textContent.trim() === "SV" &&
    ${viewTrigger}.querySelector('kbd[aria-label="Space SV"]') &&
    ${viewTrigger}.querySelector('[data-testid="FolderOutlinedIcon"]') &&
    ${viewTrigger}.querySelector('[data-ui-dropdown-caret]'))`),
    "Navigator trigger is the view glyph, caret and ␣SV without a text label",
  );
  await leader("w", "s");
  await until(`${sidebar}.hidden`, "Sidebar folds");
  await leader("s", "v");
  await until(
    `!${sidebar}.hidden && ${viewMenu}`,
    "␣SV reveals the folded sidebar and opens its menu",
  );
  await shot("surfaces-sidebar-view");
  await key("2");
  await until(
    `!${viewMenu} && ${viewTrigger}.querySelector('[data-testid="BoltOutlinedIcon"]')`,
    "Menu 2 selects Automations",
  );
  await leader("s", "3");
  await until(
    `${viewTrigger}.querySelector('[data-testid="DeleteOutlineIcon"]')`,
    "␣S3 still selects Trash",
  );
  await leader("s", "2");
  await until(
    `${viewTrigger}.querySelector('[data-testid="BoltOutlinedIcon"]')`,
    "␣S2 still selects Automations",
  );
  await leader("s", "1");
  await until(
    `${viewTrigger}.querySelector('[data-testid="FolderOutlinedIcon"]')`,
    "␣S1 still selects Workspaces",
  );
  results.push(
    "Icon-only sidebar view menu: ␣SV unfolds and opens it, menu digits and direct ␣S1/S2/S3 choose views",
  );
}

async function checkTopTabPinFlow(driver: AcceptanceDriver): Promise<void> {
  const { page, key, until, shot, results, mac } = driver;
  const tab = `document.querySelector('[data-desktop-tab][aria-selected="true"]')`;
  const id = await page.evaluate<string>(`${tab}.dataset.desktopTab`);
  const initialPinned = await page.evaluate<boolean>(`${tab}.dataset.desktopTabState === "pinned"`);
  const toggle = async (keys: string, pinned: boolean) => {
    await key("k", mac ? 4 : 1);
    for (const value of keys) await key(value);
    await until(
      `${tab}.dataset.desktopTab === ${JSON.stringify(id)} &&
       (${tab}.dataset.desktopTabState === "pinned") === ${pinned} &&
       document.activeElement?.closest('[data-desktop-region="prompt.draft"]') &&
       document.querySelector('[data-desktop-prompt-layout]')?.dataset.desktopPromptState === "browse"`,
      `␣${keys.toUpperCase()} toggles only the selected top tab and keeps Drafts focus`,
    );
  };
  await toggle("p", !initialPinned);
  await shot("surfaces-pin-tab");
  await toggle("p", initialPinned);
  await toggle("bp", !initialPinned);
  await toggle("p", initialPinned);
  results.push(
    "␣P pins/unpins the current top tab without returning to Compose; ␣BP is the same toggle",
  );
}

async function checkDraftCompanionFlow(
  driver: AcceptanceDriver,
  click: (selector: string) => Promise<void>,
  editorText: string,
): Promise<void> {
  const { page, key, until, check, shot, results, mac } = driver;
  const prefix = () => key("k", mac ? 4 : 1);
  const draftsChip = '[data-composer-action="companion-drafts"]';
  const emptyDrafts = `document.querySelector('[data-desktop-region="prompt.draft"]:not([hidden])')`;
  await until(
    `document.querySelector('${draftsChip}')?.textContent === "0D"`,
    "Drafts is present at zero count",
  );
  await click(draftsChip);
  await until(
    `${emptyDrafts}?.textContent.includes("No drafts yet") && document.activeElement?.closest('[data-desktop-region="prompt.draft"]')`,
    "Click opens the focused empty Drafts companion",
  );
  await shot("surfaces-empty-drafts");
  await prefix();
  await key("d");
  await until(`!${emptyDrafts}`, "␣D closes Drafts");
  await prefix();
  await key("d");
  await until(emptyDrafts, "␣D opens empty Drafts");
  await checkTopTabPinFlow(driver);
  await prefix();
  await key("i");
  await until(
    `!${emptyDrafts} && document.activeElement?.closest('[data-desktop-region="prompt.composer"]')`,
    "␣I returns to Composer",
  );
  check(
    (await page.evaluate<string>(editorText)).includes("surface keys"),
    "Browsing Drafts kept the unsent Prompt",
  );
  await key("s", mac ? 4 : 2);
  await until(
    `document.querySelector('${draftsChip}')?.textContent === "1D"`,
    "Mod+S saves the Prompt to Drafts",
  );
  await until(
    `globalThis.__surfaceSent.some((frame) => frame.type === "add_draft")`,
    "Save issues a draft staging mutation",
  );
  check(
    !(await page.evaluate<boolean>(
      `globalThis.__surfaceSent.some((frame) => ["schedule_draft", "move_draft", "activate_draft"].includes(frame.type))`,
    )),
    "No retired draft or scheduling mutation",
  );
  await shot("surfaces-2-drafts");
  results.push(
    "Drafts is visible at zero; click and ␣D browse it; ␣I preserves Prompt; Mod+S saves a draft without scheduling or delivery",
  );
}

export async function surfacesFlow(
  driver: AcceptanceDriver,
  click: (selector: string) => Promise<void>,
): Promise<void> {
  const { page, key, until, sleep, check, shot, results, mac } = driver;
  const prefix = () => key("k", mac ? 4 : 1);
  const mounted = await page.evaluate<string>(
    `import("/fixture.js").then((m) => m.mountComposerSurfacesKeyboardAcceptance()).then(() => "mounted", (e) => String(e && e.stack || e))`,
  );
  check(mounted === "mounted", `surfaces fixture mounts: ${mounted}`);
  await page.send("Emulation.setDeviceMetricsOverride", { width: 1920, height: 1080, deviceScaleFactor: 1, mobile: false });
  await checkSidebarViewFlow(driver);
  // The Prompt editor is a textarea or a contenteditable surface.
  const editor =
    "[data-desktop-pane='prompt'] textarea, [data-desktop-pane='prompt'] [contenteditable=true]";
  const editorText = `(() => { const e = document.querySelector(${JSON.stringify(editor)}); return e.value ?? e.textContent; })()`;
  await until(`document.querySelector(${JSON.stringify(editor)})`, "composer editor", 20_000);
  await page.evaluate(`(() => {
    const editor = document.querySelector(${JSON.stringify(editor)});
    editor.focus();
    document.execCommand("selectAll");
    document.execCommand("insertText", false, "surface keys");
  })()`);
  // Retired scheduling must not return through a keyboard-only action,
  // even when the Prompt is wide enough to show secondary controls.
  await prefix();
  await until(`document.querySelector('[data-desktop-leader-menu]')`, "Prompt which-key opens");
  check(
    !(await page.evaluate<boolean>(`/schedule send|schedule prompt/i.test(document.querySelector('[data-desktop-leader-menu]')?.textContent ?? "")`)),
    "The Prompt's which-key omits scheduling",
  );
  await key("h");
  await sleep(150);
  check(!(await page.evaluate<boolean>(`Boolean(document.querySelector("[aria-label='Send time']"))`)), "The retired scheduling chord opens no sheet");
  await key("Escape");
  await until(
    `!document.querySelector('[data-desktop-leader-menu]')`,
    "Escape dismisses which-key",
  );
  results.push("Scheduling is absent from which-key and the retired leader chord opens no sheet");

  // Alt+Enter remains an explicit delivery picker entry.
  await key("Enter", 1);
  await until(`document.querySelector("[aria-label='Choose delivery']")`, "delivery picker opens");
  await shot("surfaces-1-picker");
  await key("Escape");
  await until(
    `!document.querySelector("[aria-label='Choose delivery']")`,
    "Escape closes the delivery picker",
  );
  await until(
    `document.activeElement?.closest("[data-cockpit-prompt-editor]")`,
    "focus returns to the Prompt editor after the picker closes",
  );
  check(
    (await page.evaluate<string>(editorText)).includes("surface keys"),
    "closing the picker keeps the draft",
  );
  results.push(
    "Delivery picker: a trusted Escape closes it, returns focus to the Prompt editor and keeps the draft",
  );

  await checkDraftCompanionFlow(driver, click, editorText);

  // Code Review is a T2 tab of the Work Stage:
  // ␣V shows it, Escape never leaves it, ␣V V focuses it and ␣C returns.
  const reviewShown = `document.querySelector("[data-desktop-review-workbench]")`;
  const focusIn = (region: string) =>
    `document.activeElement?.closest("[data-desktop-region='${region}']")`;
  const statusPane = `[...document.querySelectorAll("[data-desktop-status-line] span")].map((s) => s.textContent).join(" ")`;
  await click("[data-desktop-region='conversation.transcript']");
  await key(" ");
  await key("v");
  await until(reviewShown, "␣V shows Review");
  // Review owns focus in either layout: the workbench's Document region, or
  // the classic layout's single region.
  const inReview = `document.activeElement?.closest("[data-desktop-review-workbench]")`;
  await until(inReview, "␣V focuses Review");
  check(
    await page.evaluate<boolean>(
      `document.querySelector("[data-cockpit-work-tabs] [data-ui-tab='review'] [role='tab']")?.getAttribute("aria-selected") === "true"`,
    ),
    "the Review view tab is selected",
  );
  check((await page.evaluate<string>(statusPane)).includes("REVIEW"), "the status line names Review");
  await shot("surfaces-3-review");
  for (let i = 0; i < 3; i++) await key("Escape");
  check(await page.evaluate<boolean>(`Boolean(${reviewShown})`), "Escape never leaves Review");
  results.push("Review: ␣V shows and focuses it, its tab and status segment say so, Escape keeps it");

  await click(editor);
  await prefix();
  await key("v");
  await until(`document.querySelector('[data-desktop-leader-menu="group:v"]')`, "␣V opens the Review group while Review is shown");
  await shot("surfaces-4-review-group");
  await key("v");
  await until(inReview, "␣V V focuses Review");
  results.push(`Review group: ${mac ? "⌘K" : "Alt+K"} V opens it from the Prompt, V focuses Review`);

  await key(" ");
  await key("c");
  await until(`!${reviewShown}`, "␣C returns to the Conversation");
  await until(focusIn("conversation.transcript"), "␣C focuses the transcript");
  check(
    await page.evaluate<boolean>(`Boolean(document.querySelector("[data-cockpit-work-tabs] [data-ui-tab='review']"))`),
    "Code tab remains in this stage's working set",
  );
  results.push("␣C returns to the same transcript and keeps the Code tab in the working set");

  // The Sessions row of the current session is the pointer route back to Main.
  const currentRow = "[data-desktop-session-row][data-desktop-current='true']";
  await key(" ");
  await key("v");
  await until(reviewShown, "␣V shows Review again");
  await click(`${currentRow} [data-desktop-row-facts]`);
  await until(`!${reviewShown}`, "clicking the current session's row leaves Review");
  await until(
    `document.querySelector("[data-desktop-region='conversation.transcript']")`,
    "the current session's row shows its conversation",
  );
  await shot("surfaces-5-row-returns-main");
  results.push("Sessions: clicking the current session's row returns the stage to Main");
  await click("[data-desktop-region='conversation.transcript']");

  await checkFoldGroupFlow(driver, focusIn);
}

