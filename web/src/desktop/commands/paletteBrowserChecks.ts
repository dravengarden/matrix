import type { mountDesktopPaletteFixture } from "./paletteBrowserConformance";
import { rt } from "../../store/state";

const PALETTE = "[data-desktop-palette]";
const q = <T extends Element = HTMLElement>(selector: string): T | null =>
  document.querySelector<T>(`${PALETTE} ${selector}`);
const rows = () => [...document.querySelectorAll<HTMLElement>(`${PALETTE} [data-palette-index]`)];
const selected = () => q<HTMLElement>('[data-ui-fuzzy-row][aria-selected="true"]');
const selection = () => selected()?.dataset.uiFuzzyRow;
const currentScope = () =>
  q<HTMLElement>('[data-ui-fuzzy-scope][aria-selected="true"]')?.dataset.uiFuzzyScope;
const input = () => q<HTMLInputElement>('input[aria-label="Search"]')!;
const mode = () => q<HTMLElement>("[data-ui-fuzzy-mode]")?.dataset.uiFuzzyMode;
const preview = () => q<HTMLElement>("[data-ui-fuzzy-preview]");
const delay = (ms = 60) => new Promise<void>((resolve) => setTimeout(resolve, ms));

function check(value: unknown, message: string): asserts value {
  if (!value) throw new Error(message);
}
async function until(predicate: () => unknown, message: string) {
  const deadline = performance.now() + 7000;
  while (performance.now() < deadline) {
    if (predicate()) return;
    await delay();
  }
  throw new Error(message);
}
function press(key: string, code: string, init: KeyboardEventInit = {}) {
  const event = new KeyboardEvent("keydown", {
    key,
    code,
    bubbles: true,
    cancelable: true,
    ...init,
  });
  document.activeElement?.dispatchEvent(event);
  return event.defaultPrevented;
}
function query(value: string) {
  const field = input();
  check(field, "Search input is missing");
  Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")?.set?.call(field, value);
  field.dispatchEvent(new Event("input", { bubbles: true }));
}
function size(el: Element) {
  const { x, y, width, height } = el.getBoundingClientRect();
  return [x, y, width, height].map((v) => Math.round(v * 10) / 10).join(",");
}
function footprint() {
  return [q("[role=dialog]")!, q("[data-palette-results]")!, q("[data-picker-preview-slot]")!]
    .map(size)
    .join("|");
}
function scopeClick(scope: string) {
  q<HTMLElement>(`[data-ui-fuzzy-scope="${scope}"]`)?.click();
}
function rowColumn(row: Element | null, name: string) {
  return row?.querySelector<HTMLElement>(`[data-picker-column="${name}"]`);
}
function rendered(el: HTMLElement | null | undefined): boolean {
  return !!el && getComputedStyle(el).display !== "none" && el.getBoundingClientRect().width > 0;
}
type Fixture = Awaited<ReturnType<typeof mountDesktopPaletteFixture>>;

async function checkChrome() {
  await until(
    () => q('[data-ui-fuzzy-scope="all"] [data-picker-scope-count]')?.textContent === "29",
    "Palette registry/library did not mount",
  );
  await until(() => document.activeElement === input(), "Palette did not focus the native search");
  check(mode() === "insert" && currentScope() === "all", "Palette did not open in Insert/All");
  check(
    q("[data-input-picker-search]") && q("[data-input-picker-footer]"),
    "Shared picker chrome missing",
  );
  const bar = q("[data-input-picker-search]")!.getBoundingClientRect();
  const tabs = q("[role=tablist]")!.getBoundingClientRect();
  check(
    Math.abs(bar.y + bar.height / 2 - tabs.y - tabs.height / 2) <= 2,
    "Search and scopes are not in one compact row",
  );
  check(bar.height <= 35, "Search is not compact");
  check(
    q('[data-picker-group="recent"]') &&
      q('[data-picker-group="sessions"]') &&
      q('[data-picker-group="docs"]') &&
      q('[data-picker-group="commands"]') &&
      q('[data-picker-group="settings"]'),
    "All lost a group",
  );
  const ids = rows().map((row) => row.dataset.uiFuzzyRow);
  check(new Set(ids).size === ids.length, "Recent was duplicated in a category");
  check(
    q('[data-picker-group="recent"]')?.textContent?.replace(/\s/g, "") === "Recent12" &&
      rows()[12]?.previousElementSibling?.getAttribute("data-picker-group") === "sessions" &&
      ids.slice(0, 12).includes("draft:palette-release-guide"),
    "Empty All did not show twelve mixed recents before the category groups",
  );
  const row = selected();
  check(selection() === "session:palette-0", "Recent no longer leads");
  check(
    row && Math.abs(row.getBoundingClientRect().height - 28) < 1,
    "Result rows are not dense, single-line options",
  );
  const scroll = q("[data-palette-results]")!.getBoundingClientRect();
  const visible = rows().filter((entry) => {
    const box = entry.getBoundingClientRect();
    return box.top >= scroll.top && box.bottom <= scroll.bottom;
  });
  check(
    visible.length >= 18,
    `Only ${visible.length} visible rows in desktop picker (${innerWidth}×${innerHeight}, list height ${scroll.height})`,
  );
  for (const name of ["icon", "title", "secondary", "status", "model", "reasoning", "age"]) {
    check(rendered(rowColumn(row, name)), `Wide row lost ${name}`);
  }
  check(
    row.querySelector("[data-palette-provider='codex'] svg[aria-label]"),
    "Signed Provider logo is absent",
  );
  check(
    rowColumn(row, "model")?.dataset.pickerModelId === "gpt-6.2-sol",
    "Raw model identity missing",
  );
  check(
    row.querySelector("[data-palette-status='Running'] [data-mobile-css-animation]"),
    "Busy session lost shared loading glyph",
  );
  check(
    rows().some((item) => item.querySelector("[data-palette-status='Needs you']")),
    "Attention tone absent",
  );
  // Shared grid aligns actual cells, not just a nominal row height.
  check(
    Math.abs(
      rowColumn(rows()[0]!, "status")!.getBoundingClientRect().x -
        rowColumn(rows()[1]!, "status")!.getBoundingClientRect().x,
    ) < 1,
    "Status column not aligned",
  );
  await until(
    () => preview()?.textContent?.includes("feature/palette"),
    "Branch preview not loaded",
  );
  check(
    rowColumn(selected(), "branch")?.textContent?.includes("feature/palette"),
    "Selected branch not in row",
  );
  const text = preview()!.textContent!;
  for (const value of [
    "gpt-6.2-sol",
    "high",
    "hawk",
    "/fixture/projects/columbus",
    "Running",
    "Queued",
    "Drafts",
    "Please verify Zion memory service",
    "The targeted checks are green.",
  ]) {
    check(text.includes(value), `Session preview missing ${value}`);
  }
}

async function checkModes(fixture: Fixture) {
  check(press("j", "KeyJ", { ctrlKey: true }), "Ctrl-J was not claimed");
  await until(() => selection() === "session:palette-1", "Ctrl-J did not move in Insert");
  check(document.activeElement === input(), "Ctrl-J moved the search caret");
  await until(
    () => preview()?.textContent?.includes("Please verify Frontend performance"),
    "Cold session preview failed",
  );
  check(
    fixture.previewRequests.some((path) => path.endsWith("/palette-1/bootstrap")),
    "Cold preview did not read the bounded tail",
  );
  check(
    !rt.state.hydrated.has("palette-1") && !rt.state.timelines.has("palette-1"),
    "Preview installed a Session bootstrap",
  );
  check(press("k", "KeyK", { ctrlKey: true }), "Ctrl-K was not claimed");
  await until(() => selection() === "session:palette-0", "Ctrl-K did not move in Insert");
  check(
    !press("j", "KeyJ", { ctrlKey: true, isComposing: true }),
    "IME Control key was improperly consumed",
  );
  check(selection() === "session:palette-0", "IME moved the cursor");
  check(press("d", "KeyD", { ctrlKey: true }), "Ctrl-D was not claimed");
  await until(() => selection() !== "session:palette-0", "Half page did not move");
  check(press("u", "KeyU", { ctrlKey: true }), "Ctrl-U was not claimed");
  await until(() => selection() === "session:palette-0", "Half page return did not clamp");
  check(press("[", "BracketLeft", { ctrlKey: true }), "Ctrl-[ did not enter Normal");
  await until(
    () => mode() === "normal" && document.activeElement === q("[role=listbox]"),
    "Normal lost the results focus",
  );
  check(press("j", "KeyJ"), "Normal j was not claimed");
  await until(() => selection() === "session:palette-1", "Normal j did not move");
  check(press("k", "KeyK"), "Normal k was not claimed");
  await until(() => selection() === "session:palette-0", "Normal k did not move");
  check(press("j", "KeyJ", { ctrlKey: true }), "Normal Ctrl-J was not claimed");
  await until(() => selection() === "session:palette-1", "Normal Ctrl-J did not move");
  check(press("k", "KeyK", { ctrlKey: true }), "Normal Ctrl-K was not claimed");
  await until(() => selection() === "session:palette-0", "Normal Ctrl-K did not move");
}

async function checkRecentScroll() {
  const dialog = q<HTMLElement>("[role=dialog]")!;
  const list = q<HTMLElement>("[data-palette-results]")!;
  const originalHeight = dialog.style.height;
  try {
    dialog.style.height = "300px";
    await delay();
    check(list.clientHeight < 12 * rows()[0]!.offsetHeight, "Short fixture fits all recents");
    const header = size(q("[data-input-picker-search]")!);
    const footer = size(q("[data-input-picker-footer]")!);
    for (let index = 1; index < 12; index++) {
      check(press("ArrowDown", "ArrowDown"), "Recent ArrowDown was not claimed");
      await until(
        () => selected()?.dataset.paletteIndex === String(index),
        `ArrowDown did not reach recent row ${index + 1}`,
      );
    }
    const cursor = selected()!.getBoundingClientRect();
    const viewport = list.getBoundingClientRect();
    check(
      list.scrollTop > 0 && cursor.top >= viewport.top - 1 && cursor.bottom <= viewport.bottom + 1,
      "Twelfth recent did not scroll into view inside the picker",
    );
    check(
      size(q("[data-input-picker-search]")!) === header &&
        size(q("[data-input-picker-footer]")!) === footer,
      "Scrolling recents moved the fixed search or footer",
    );
    press("9", "Digit9");
    await delay();
    check(
      selected()?.dataset.paletteIndex === "11" && currentScope() === "all",
      "A row digit was introduced into the palette's scope-key grammar",
    );
    for (let index = 10; index >= 0; index--) {
      check(press("ArrowUp", "ArrowUp"), "Recent ArrowUp was not claimed");
      await until(
        () => selected()?.dataset.paletteIndex === String(index),
        `ArrowUp did not return to recent row ${index + 1}`,
      );
    }
  } finally {
    dialog.style.height = originalHeight;
  }
}

async function checkLabels() {
  const first = rows()[0]!;
  const before = size(first);
  check(!q('[data-picker-column="label"] kbd'), "Labels visible at rest");
  check(press("'", "Quote"), "Label arm was not claimed");
  await until(() => mode() === "labels", "Labels did not arm");
  check(size(first) === before, "Label slot reflowed the row");
  const labelled = rows().find(
    (row) => row !== selected() && rowColumn(row, "label")?.querySelector("kbd"),
  );
  check(labelled, "No additional visible row labels");
  const cap = rowColumn(labelled, "label")!.querySelector<HTMLElement>("kbd")!;
  check(cap.dataset.shortcutState === "active", "Armed label is not live");
  const id = labelled.dataset.uiFuzzyRow;
  for (const letter of cap.textContent!.toLowerCase()) {
    press(letter, `Key${letter.toUpperCase()}`);
    await delay();
  }
  await until(
    () => selection() === id && mode() === "normal",
    "Label did not move the exact cursor",
  );
  check(
    q("[role=dialog]") && !q('[data-picker-column="label"] kbd'),
    "Label executed or failed to disarm",
  );
  press("'", "Quote");
  await until(() => mode() === "labels", "Second label arm failed");
  press("Escape", "Escape");
  await until(() => mode() === "normal", "Esc did not only cancel labels");
}

async function checkScopes() {
  const geometry = footprint();
  press("Tab", "Tab");
  await until(() => currentScope() === "sessions", "Tab did not advance scope");
  check(
    rows().every((row) => row.dataset.paletteScope === "sessions"),
    "Sessions scope includes other kinds",
  );
  check(footprint() === geometry, "Scope switch reflowed the modal/list/preview");
  press("Tab", "Tab", { shiftKey: true });
  await until(() => currentScope() === "all", "Shift-Tab did not return to All");
  press("3", "Digit3");
  await until(() => currentScope() === "docs", "Normal scope cap did not select Docs");
  await until(
    () => preview()?.textContent?.includes("Verify the artifact"),
    "Draft preview did not show actual excerpt",
  );
  check(preview()?.textContent?.includes("Releases/Release guide"), "Draft path absent");
  check(footprint() === geometry, "Document preview reflowed the modal");
  press("4", "Digit4");
  await until(() => currentScope() === "commands", "Normal scope cap did not select Commands");
  check(
    rows().length === 2 && rows()[1]?.getAttribute("aria-disabled") === "true",
    "Unavailable command was lost",
  );
  check(
    q('[data-picker-column="shortcut"] kbd')?.getAttribute("aria-label")?.includes("TR"),
    "Leader keycap absent",
  );
  press("j", "KeyJ");
  await delay();
  check(
    selection() === "command:run-config",
    "Keyboard picked the disabled command despite available results",
  );
  press("5", "Digit5");
  await until(() => currentScope() === "settings", "Normal scope cap did not select Settings");
  check(
    preview()?.textContent?.includes("Current value"),
    "Setting preview did not read current value",
  );
  scopeClick("all");
  await until(() => currentScope() === "all", "Scope click failed");
  check(press("/", "Slash"), "Normal / was not claimed");
  await until(
    () => mode() === "insert" && document.activeElement === input(),
    "Search did not reacquire Insert",
  );
}

async function checkSearch() {
  query("@denglu");
  await until(
    () => currentScope() === "sessions" && selection() === "session:palette-3",
    "Pinyin/prefix search failed",
  );
  check(selected()?.querySelector("mark"), "Fuzzy title match is not highlighted");
  scopeClick("all");
  await until(
    () => currentScope() === "all" && input().value === "denglu",
    "Explicit scope did not supersede the prefix",
  );
  query("p:codex !p:claude is:approval");
  await until(
    () =>
      rows().some((row) => row.dataset.uiFuzzyRow === "session:palette-3") &&
      rows().every(
        (row) =>
          row.querySelector("[data-palette-provider='codex']") &&
          row.querySelector("[data-palette-status='Needs you']"),
      ),
    "Provider/status facets not projected",
  );
  query("there-is-no-such-item-948");
  await until(
    () => q("[data-palette-empty]") && preview()?.dataset.uiFuzzyPreview === "empty",
    "Empty result/preview state missing",
  );
  check(press("j", "KeyJ", { ctrlKey: true }), "Empty list leaked Control motion");
  query(">unavailable");
  await until(() => selection() === "command:blocked", "Unavailable command cannot be inspected");
  check(
    preview()?.textContent?.includes("No review is open"),
    "Disabled reason missing from preview",
  );
  check(selected()?.getAttribute("aria-disabled") === "true", "Inactive row is not accessible");
  check(press("Enter", "Enter"), "Enter leaked on disabled row");
  selected()?.click();
  await delay();
  check(q("[role=dialog]") && selection() === "command:blocked", "Disabled row closed the palette");
}

async function checkWidths(fixture: Fixture) {
  const dialog = q<HTMLElement>("[role=dialog]")!;
  const before = fixture.previewRequests.filter((path) => path.startsWith("/api/drafts/")).length;
  dialog.style.width = "700px";
  await until(
    () => !rendered(q("[data-picker-preview-slot]")) && !preview(),
    "Narrow palette kept the preview mounted",
  );
  query("#release");
  await until(() => currentScope() === "docs", "Narrow Docs scope did not filter");
  await delay(400);
  check(
    fixture.previewRequests.filter((path) => path.startsWith("/api/drafts/")).length === before,
    "Hidden preview initiated a document read",
  );
  query("@zion");
  await until(() => currentScope() === "sessions" && !!selection(), "Narrow session search failed");
  for (const name of ["icon", "title", "status"])
    check(rendered(rowColumn(selected(), name)), `Narrow row lost ${name}`);
  dialog.style.width = "425px";
  await delay();
  for (const name of ["icon", "title", "status"])
    check(rendered(rowColumn(selected(), name)), `Compact tier lost ${name}`);
  check(!rendered(rowColumn(selected(), "reasoning")), "Compact tier did not shed reasoning");
  // The palette also has to fit the user's enlarged UI scale. The
  // available scope strip scrolls in place instead of pushing Close off
  // the right edge or squeezing the native search caret out of existence.
  const originalScale = document.documentElement.style.fontSize;
  document.documentElement.style.fontSize = "16px";
  dialog.style.width = "702px";
  await delay();
  const dialogBounds = dialog.getBoundingClientRect();
  const searchBounds = q("[data-input-picker-search]")!.getBoundingClientRect();
  const tabs = q<HTMLElement>("[role=tablist]")!;
  const close = q<HTMLElement>('[aria-label^="Close search"]');
  check(
    close &&
      close.getBoundingClientRect().right <= dialogBounds.right &&
      searchBounds.width > 0 &&
      tabs.getBoundingClientRect().right <= dialogBounds.right,
    "Scaled narrow header overflowed the dialog",
  );
  scopeClick("settings");
  await until(() => currentScope() === "settings", "Scaled scope switch failed");
  await until(() => {
    const active = q("[data-ui-fuzzy-scope='settings']")!.getBoundingClientRect();
    const host = tabs.getBoundingClientRect();
    return active.left >= host.left - 1 && active.right <= host.right + 1;
  }, "Selected scaled scope was scrolled out of view");
  document.documentElement.style.fontSize = originalScale;
  query("@zion");
  dialog.style.removeProperty("width");
  await until(
    () => rendered(q("[data-picker-preview-slot]")) && !!preview(),
    "Wide preview did not restore",
  );
}

async function checkActivation(fixture: Fixture) {
  query(">tr");
  await until(
    () => selection() === "command:run-config",
    "Exact leader chord did not outrank text matches",
  );
  check(
    preview()?.textContent?.includes("Choose the model and reasoning effort."),
    "Command description absent",
  );
  press("[", "BracketLeft", { ctrlKey: true });
  await until(() => mode() === "normal", "Could not enter Normal before activation");
  press("l", "KeyL");
  await until(() => !q("[role=dialog]"), "Normal l did not run");
  check(fixture.commandsRun.join(",") === "run-config", "Wrong or repeated command executed");
  const usage = JSON.parse(localStorage.getItem("matrix:picker-frecency") ?? "{}");
  check(usage["command:run-config"]?.count === 1, "Command MRU was not recorded");
  fixture.reopen("sessions");
  await until(
    () => currentScope() === "sessions" && document.activeElement === input(),
    "initialScope did not open Sessions",
  );
  check(
    rows().every((row) => row.dataset.paletteScope === "sessions"),
    "Session-only launch lost its scope",
  );
  query("@vasco specs");
  await until(
    () => selection() === "session:palette-2",
    "Session query did not select intended row",
  );
  press("Enter", "Enter");
  await until(() => !q("[role=dialog]"), "Session open did not close");
  check(fixture.opened.join(",") === "palette-2", "onOpenItem was not called exactly once");
  fixture.reopen("all", false);
  await until(
    () => currentScope() === "all" && !!selection(),
    "Command-only embedding did not open",
  );
  check(
    rows().every((row) => ["commands", "settings"].includes(row.dataset.paletteScope ?? "")),
    "Command-only embedding leaked workspace rows",
  );
  press("Escape", "Escape");
  await until(() => !q("[role=dialog]"), "Launcher no longer closes on one Esc from Insert");
}

async function checkProgressive(fixture: Fixture) {
  fixture.addMoreSessions();
  fixture.reopen("sessions");
  await until(
    () => currentScope() === "sessions" && rows().length >= 60,
    "Large picker did not mount its bounded prefix",
  );
  check(rows().length < 106, "Large picker mounted every row");
  press("[", "BracketLeft", { ctrlKey: true });
  await until(() => mode() === "normal", "Could not enter Normal");
  press("G", "KeyG", { shiftKey: true });
  await until(
    () => Number(selected()?.dataset.paletteIndex ?? 0) > 60,
    "G did not mount a destination beyond the prefix",
  );
  const box = selected()!.getBoundingClientRect();
  const list = q("[data-palette-results]")!.getBoundingClientRect();
  check(
    box.top >= list.top - 1 && box.bottom <= list.bottom + 1,
    "Far keyboard target was not scrolled into view",
  );
  press("g", "KeyG");
  await delay();
  press("g", "KeyG");
  await until(
    () => selected()?.dataset.paletteIndex === "0",
    "gg did not return to first available row",
  );
  press("h", "KeyH");
  await until(() => !q("[role=dialog]"), "Normal h did not close the picker");
}

export async function runDesktopPaletteBrowserChecks(fixture: Fixture): Promise<string[]> {
  const tests: string[] = [];
  try {
    await checkChrome();
    tests.push(
      "compact shared header, counted groups, aligned 28px rows, Provider/status/model/time and wide Session preview",
    );
    await checkModes(fixture);
    await checkRecentScroll();
    tests.push("Insert/Normal Control motions, native focus, cold preview, IME ownership and twelve recents scrolling");
    await checkLabels();
    tests.push("visible row labels, no reflow, jump without activation and Esc cancellation");
    await checkScopes();
    tests.push("Tab and direct scope keys, docs/commands/settings preview and fixed footprint");
    await checkSearch();
    tests.push("prefixes, pinyin highlights, facets, empty state and disabled commands");
    await checkWidths(fixture);
    tests.push("actual width tiers retain core columns and suppress hidden preview reads");
    await checkActivation(fixture);
    tests.push("shortcut ranking, command invocation, MRU, initialScope and onOpenItem");
    await checkProgressive(fixture);
    tests.push("progressive rows and far-end keyboard destinations");
    return tests;
  } finally {
    fixture.cleanup();
  }
}
