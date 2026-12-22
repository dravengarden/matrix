import { checkBrowserSection } from "../standaloneBrowser/sidebarBrowserChecks";
import { flushSync } from "react-dom";
import { createRoot } from "react-dom/client";
import { BrowserProductTheme } from "../browserProductTheme";
import { useSortable } from "../useSortable";
import { ReliableListItemButton } from "../ReliableListItemButton";
import { PICK_SESSION_EVENT, pickSessionDetail } from "../sessionPickRequest";
import {
  OPEN_SESSION_SETTINGS_EVENT,
  sessionSettingsFocusFromEvent,
  takeNewFromRequest,
} from "../sessionSettingsOpen";
import { renderDesktopSidebarPreview } from "./desktopSidebarPreviewBrowserConformance";
export { renderDesktopSidebarPreview } from "./desktopSidebarPreviewBrowserConformance";
import { rowPeekCard, rowPeekToggle, visibleActions, checkBounds } from "./desktopSidebarDockChecks";
import { sidebarPeekMode } from "./sidebarPeek";

const tick = () => new Promise<void>((resolve) => setTimeout(resolve, 220));
function check(value: unknown, message: string): asserts value {
  if (!value) throw new Error(message);
}

async function waitForPaint(condition: () => boolean, message: string): Promise<void> {
  const deadline = performance.now() + 3000;
  while (!condition() && performance.now() < deadline)
    await new Promise<void>((resolve) => setTimeout(resolve, 25));
  check(condition(), message);
}

function tokenColor(name: string, property: "backgroundColor" | "color" = "color"): string {
  const el = document.createElement("span");
  el.style[property] = `var(--cb-${name})`;
  document.body.append(el);
  const value = getComputedStyle(el)[property];
  el.remove();
  return value;
}
function near(a: number, b: number): boolean {
  return Math.abs(a - b) < 0.9;
}

function checkDesktopSidebarGeometry({
  host,
  row,
}: Awaited<ReturnType<typeof renderDesktopSidebarPreview>>) {
  const folder = row("folder:sidebar-cardea");
  const parent = row("sidebar-parent");
  const quiet = row("sidebar-quiet");
  const list = quiet.parentElement!;
  check(near(parseFloat(getComputedStyle(list).paddingLeft), 6), "Desktop list must be inset");
  check(near(parseFloat(getComputedStyle(list).paddingTop), 4), "Desktop list top breathing room");
  check(
    getComputedStyle(quiet).borderRadius === "4px" &&
      getComputedStyle(quiet).borderLeftWidth === "0px",
    "Desktop active row is fill-only",
  );
  check(
    getComputedStyle(quiet).backgroundColor === tokenColor("element-selectedHover", "backgroundColor"),
    "active fill is not semantic",
  );
  check(
    getComputedStyle(parent, "::before").backgroundImage === "none",
    "Desktop tree guide is still painted",
  );
  check(
    near(parent.getBoundingClientRect().left - folder.getBoundingClientRect().left, 12),
    "Desktop indentation must be 12 design px",
  );
  const folderIcon = folder.querySelector<SVGElement>("[data-desktop-folder-icon='bound']");
  check(
    folderIcon && getComputedStyle(folderIcon).color === tokenColor("accent-solid"),
    "bound folder icon is not accent",
  );
  check(
    row("folder:sidebar-release").querySelector("[data-desktop-folder-icon='folder']"),
    "plain folder icon missing",
  );
  const status = parent.querySelector<HTMLElement>("[data-desktop-row-leading]")!;
  const provider = parent.querySelector<HTMLElement>("[data-desktop-provider-icon='codex']")!;
  const title = parent.querySelector<HTMLElement>("[data-desktop-row-title]")!;
  check(
    provider.querySelector("svg[aria-label='codex fixture icon']"),
    "Provider manifest icon missing",
  );
  check(
    near(provider.getBoundingClientRect().width, 15) &&
      status.getBoundingClientRect().right < provider.getBoundingClientRect().left &&
      provider.getBoundingClientRect().right < title.getBoundingClientRect().left,
    "Provider logo must sit between status and title",
  );
  const quietTitleLine = quiet.querySelector<HTMLElement>("[data-desktop-row-line='title']")!;
  check(
    !quietTitleLine.querySelector("[data-desktop-session-subtitle]"),
    "session metadata should sit on Line 2, not crowd the title line",
  );
  const quietFacts = quiet.querySelector<HTMLElement>("[data-desktop-row-facts]")!;
  check(getComputedStyle(quietFacts).paddingLeft === "0px", "Line 2 must start flush left");
  check(
    !quietFacts.querySelector("[role='note']") &&
      quietFacts.querySelector("[data-desktop-session-subtitle]")?.textContent === "hawk",
    "quiet row should show compact machine metadata without extra badges on Line 2",
  );
  const line = parent.querySelector<HTMLElement>("[data-desktop-row-facts]")!;
  const note = line.querySelector("[role='note']")!;
  const parentMeta = line.querySelector<HTMLElement>("[data-desktop-session-subtitle]")!;
  const parentFold = line.querySelector<HTMLElement>("[data-session-child-fold]")!;
  check(
    Boolean(note) &&
      parentMeta.textContent === "hawk" &&
      parentFold.getBoundingClientRect().right <= parentMeta.getBoundingClientRect().left + 1,
    "facts line must place compact metadata after badges and fold control",
  );
  check(
    getComputedStyle(note).backgroundColor === tokenColor("status-warning-bg", "backgroundColor"),
    "attention badge is not tinted",
  );
  const draft = row("draft:sidebar-draft");
  check(
    draft.querySelector("[data-desktop-session-subtitle]")?.textContent === "Draft" &&
      !draft.querySelector(".MuiListItemText-root"),
    "Draft is not a compact single line",
  );
  checkBounds(host);

  return { folder, parent, title };
}

async function checkLargeScaleFold(host: HTMLElement, parent: HTMLElement): Promise<void> {
  // At 125% the counts can scroll within their own lane, but the fold
  // chevron and S menu must still fit the narrow pane.
  const html = document.documentElement;
  html.style.fontSize = "125%";
  html.style.setProperty("--cowboy-font-scale", "1.25");
  html.style.setProperty("--cowboy-ui-unit", "20px");
  parent.focus();
  parent.scrollIntoView({ block: "nearest" });
  await tick();
  const foldChevron = parent.querySelector<HTMLElement>("[data-child-fold-chevron]")!;
  check(
    foldChevron.getBoundingClientRect().right <= parent.getBoundingClientRect().right + 1,
    "large text scale clipped the fold chevron",
  );
  checkBounds(host);
  const fold = parent.querySelector<HTMLElement>("[data-session-child-fold]")!;
  fold.click();
  await tick();
  const child = host.querySelector<HTMLElement>("[data-session-child-row='sidebar-worker']")!;
  child.scrollIntoView({ block: "nearest" });
  await tick();
  const childLogo = child.querySelector("[data-desktop-provider-icon]")!;
  const detach = child.querySelector("[data-session-child-detach]")!;
  check(
    childLogo.getBoundingClientRect().right <= detach.getBoundingClientRect().left + 1 &&
      detach.getBoundingClientRect().right <= child.getBoundingClientRect().right + 1,
    "large text scale overlaps attached child identity and detach control",
  );
  fold.click();
  await tick();
}

function sendKey(target: HTMLElement, key: string, code: string, init: KeyboardEventInit = {}) {
  const event = new KeyboardEvent("keydown", {
    key,
    code,
    bubbles: true,
    cancelable: true,
    ...init,
  });
  flushSync(() => target.dispatchEvent(event));
  return event.defaultPrevented;
}

const sessionMenu = () => document.querySelector<HTMLElement>("[data-desktop-session-menu]");

function menuItem(key: string): HTMLElement {
  const item = sessionMenu()?.querySelector<HTMLElement>(`[data-session-shortcut="${key}"]`);
  check(item, `menu is missing ${key}`);
  return item;
}

function menuKey(key: string, code: string, init?: KeyboardEventInit) {
  const active = document.activeElement;
  check(active instanceof HTMLElement && sessionMenu()?.contains(active), "focus escaped the menu");
  return sendKey(active, key, code, init);
}

function focusedMenuItem(key: string) {
  check(document.activeElement === menuItem(key), `expected menu cursor on ${key}`);
}

async function openSessionMenu(row: HTMLElement, keyboard = false) {
  if (document.activeElement === row && !rowPeekToggle(row)) row.blur();
  row.focus({ preventScroll: true });
  await tick();
  const anchor = row.querySelector<HTMLElement>("[data-desktop-session-more]") ?? row;
  const triggerBounds = anchor.getBoundingClientRect();
  if (!keyboard && !row.querySelector("[data-desktop-session-more]") && !rowPeekCard(row)) {
    rowPeekToggle(row)?.click();
    await tick();
  }
  const more =
    rowPeekCard(row)?.querySelector<HTMLElement>('[data-ui-context-dock-action="S"]') ??
    row.querySelector<HTMLElement>("[data-desktop-session-more]");
  if (keyboard) sendKey(row, "Process", "KeyS", { keyCode: 229 });
  else {
    check(more, "missing More actions trigger");
    more.click();
  }
  await tick();
  const menu = sessionMenu();
  check(menu?.getAttribute("role") === "menu", "session actions must be an anchored menu");
  const paper = menu.closest<HTMLElement>(".MuiPopover-paper");
  check(paper && !paper.closest("[role='dialog']"), "session actions still open a dialog");
  // Grow starts on a painted frame. A fixed timer on a loaded build host can
  // expire before the CSS transform finishes; keep the exact final geometry
  // assertions, but measure only after the menu has finished its entrance.
  await waitForPaint(() => {
    const style = getComputedStyle(paper);
    return style.opacity === "1" &&
      (style.transform === "none" || new DOMMatrix(style.transform).isIdentity);
  }, "session actions menu did not finish its entrance");
  const menuBounds = paper.getBoundingClientRect();
  // Popover keeps its 16px viewport margin if a low row would make the
  // menu spill below the window (headless Chromium has a shorter viewport).
  const expectedTop = Math.max(
    16,
    Math.min(triggerBounds.bottom, window.innerHeight - 16 - menuBounds.height),
  );
  const expectedRight = Math.min(
    window.innerWidth - 16,
    Math.max(triggerBounds.right, 16 + menuBounds.width),
  );
  check(
    Math.abs(menuBounds.right - expectedRight) <= 1.5 &&
      Math.abs(menuBounds.top - expectedTop) <= 1.5,
    `menu not anchored to More actions: ${JSON.stringify({ triggerBounds, menuBounds })}`,
  );
  check(
    menuBounds.width < 320 &&
      getComputedStyle(paper).borderRadius === "8px" &&
      getComputedStyle(paper).backgroundColor === tokenColor("surface-panel", "backgroundColor"),
    "menu does not use compact v4 panel chrome",
  );
  focusedMenuItem(",");
  return menu;
}

async function checkMenuSettingsHandoff(parent: HTMLElement) {
  const requests: string[] = [];
  const onPick = (event: Event) => requests.push(`pick:${pickSessionDetail(event)}`);
  const onSettings = (event: Event) => {
    check(!sessionMenu(), "settings opened before its menu dismissed");
    event.preventDefault();
    requests.push(sessionSettingsFocusFromEvent(event));
  };
  globalThis.addEventListener(PICK_SESSION_EVENT, onPick);
  document.addEventListener(OPEN_SESSION_SETTINGS_EVENT, onSettings);
  try {
    await openSessionMenu(parent);
    menuKey("Process", "Comma", { keyCode: 229 });
    await tick();
    await openSessionMenu(parent);
    menuKey("F", "KeyF", { shiftKey: true });
    await tick();
    check(
      requests.join(",") === "pick:sidebar-parent,agent,pick:sidebar-parent,new_from" &&
        takeNewFromRequest("sidebar-parent"),
      "settings and fork menu actions did not request the focused session",
    );
  } finally {
    globalThis.removeEventListener(PICK_SESSION_EVENT, onPick);
    document.removeEventListener(OPEN_SESSION_SETTINGS_EVENT, onSettings);
    takeNewFromRequest("sidebar-parent");
  }
}

async function checkDesktopSessionMenu(
  parent: HTMLElement,
  quiet: HTMLElement,
  commands: string[],
) {
  const menu = await openSessionMenu(parent);
  const items = [...menu.querySelectorAll<HTMLElement>("[data-session-shortcut]")];
  check(
    items.map((item) => item.dataset.sessionShortcut).join(",") === ",,r,m,z,f,l,n,h,c,p,x",
    "parent menu must group all its commands; Z is fold, H is hibernate",
  );
  for (const item of items) {
    check(
      item.getAttribute("role") === "menuitem" &&
        item.querySelector("kbd")?.textContent === item.dataset.sessionShortcut?.toUpperCase() &&
        near(item.getBoundingClientRect().height, 28),
      `menu item lacks its compact row/keycap: ${item.textContent} (role ${item.getAttribute("role")}, keycap ${item.querySelector("kbd")?.textContent}, height ${item.getBoundingClientRect().height})`,
    );
  }
  check(
    menuItem("m").textContent?.includes("Move to folder or tab") &&
      menuItem("z").textContent?.includes("Expand sub-sessions") &&
      menuItem("h").getAttribute("aria-disabled") === "true" &&
      getComputedStyle(menuItem("x")).color === tokenColor("status-error-fg"),
    "menu actions lack their live labels, disabled state or danger tone",
  );
  check(!menuKey("Process", "KeyJ", { isComposing: true }), "menu intercepted IME composition");
  focusedMenuItem(",");
  menuKey("Process", "KeyJ", { keyCode: 229 });
  focusedMenuItem("r");
  menuKey("ArrowDown", "ArrowDown");
  focusedMenuItem("m");
  menuKey("Process", "KeyK", { keyCode: 229, ctrlKey: true });
  focusedMenuItem("r");
  menuKey("Process", "KeyJ", { keyCode: 229, ctrlKey: true });
  focusedMenuItem("m");
  menuKey("ArrowUp", "ArrowUp");
  focusedMenuItem("r");
  menuKey("k", "KeyK");
  focusedMenuItem(",");
  menuKey("G", "KeyG", { shiftKey: true });
  focusedMenuItem("x");
  menuKey("g", "KeyG");
  menuKey("g", "KeyG");
  focusedMenuItem(",");
  menuItem("n").focus();
  menuKey("j", "KeyJ");
  focusedMenuItem("c"); // busy hibernation is skipped
  menuKey("h", "KeyH");
  focusedMenuItem("c"); // disabled H must not escape or activate
  menuKey("Process", "KeyL", { keyCode: 229 });
  await tick();
  check(!sessionMenu() && commands.at(-1) === "reload:sidebar-parent", "L did not reload directly");
  check(document.activeElement === parent, "menu action did not restore its row");

  await openSessionMenu(parent, true);
  menuKey("j", "KeyJ");
  menuKey("Process", "Enter", { keyCode: 229, isComposing: true });
  focusedMenuItem("r");
  menuKey("Process", "Enter", { keyCode: 229 });
  await tick();
  check(
    !sessionMenu() && commands.at(-1) === "rename:sidebar-parent",
    "Enter did not select cursor",
  );

  await openSessionMenu(parent, true);
  menuKey("Process", "Escape", { keyCode: 229 });
  await tick();
  check(!sessionMenu() && document.activeElement === parent, "Esc did not restore row focus");

  await openSessionMenu(parent);
  const backdrop = sessionMenu()
    ?.closest(".MuiMenu-root")
    ?.querySelector<HTMLElement>(".MuiBackdrop-root");
  check(backdrop, "missing menu dismissal backdrop");
  backdrop.click();
  await tick();
  check(!sessionMenu() && document.activeElement === parent, "outside click did not dismiss");

  await checkMenuSettingsHandoff(parent);

  await openSessionMenu(quiet);
  check(!sessionMenu()?.querySelector("[data-session-shortcut='z']"), "leaf row advertises fold");
  check(menuItem("h").getAttribute("aria-disabled") !== "true", "idle session cannot hibernate");
  menuKey("Process", "KeyH", { keyCode: 229 });
  await tick();
  check(!sessionMenu() && commands.at(-1) === "hibernate:sidebar-quiet", "H did not hibernate");

  await openSessionMenu(parent);
  menuKey("Process", "KeyM", { keyCode: 229 });
  await tick();
}

async function checkDesktopSessionChildFold(host: HTMLElement, row: (id: string) => HTMLElement) {
  const parent = row("sidebar-parent");
  parent.focus();
  await tick();
  const fold = parent.querySelector<HTMLElement>("[data-session-child-fold='sidebar-parent']")!;
  const expanded = () => fold.getAttribute("aria-expanded") === "true";
  check(
    parent.dataset.sessionHasChildren === "true" && !expanded(),
    "missing folded parent contract",
  );
  check(!row("sidebar-quiet").dataset.sessionHasChildren, "leaf row has fold marker");

  check(!sendKey(parent, "Process", "KeyZ", { isComposing: true }), "IME Z was consumed");
  check(!expanded(), "composing Z changed fold");
  check(!sendKey(parent, "z", "KeyZ", { repeat: true }), "held Z was consumed");
  check(!expanded(), "held Z changed fold");
  sendKey(parent, "Process", "KeyZ", { keyCode: 229 });
  check(!expanded(), "Z alone must arm the fold prefix, not expand");
  sendKey(parent, "Process", "KeyA", { keyCode: 229 });
  check(expanded(), "physical za did not expand");
  const worker = row("sidebar-worker");
  check(
    worker.dataset.sessionParentId === "sidebar-parent" &&
      worker.querySelector("[data-session-child-detach='sidebar-worker']"),
    "worker parent marker or detach lost",
  );
  check(
    row("sidebar-fork").querySelector("[data-session-child-glyph='forked']"),
    "fork glyph lost",
  );
  check(
    near(worker.getBoundingClientRect().left - parent.getBoundingClientRect().left, 12),
    "child is not indented",
  );
  worker.focus();
  await openSessionMenu(worker, true);
  check(menuItem("d").textContent?.includes("Detach to top-level"), "child menu lost detach");
  check(
    !sessionMenu()?.querySelector("[data-session-shortcut='z']"),
    "child menu has a root-only fold item",
  );
  menuKey("Escape", "Escape");
  await tick();
  check(document.activeElement === worker, "child menu did not restore child focus");
  sendKey(worker, "h", "KeyH");
  check(document.activeElement === parent && expanded(), "child h must focus its parent");
  sendKey(parent, "h", "KeyH");
  await tick();
  check(
    !expanded() && document.activeElement === parent,
    `parent h must collapse its children without moving (expanded=${expanded()}, cursor=${(document.activeElement as HTMLElement)?.dataset.desktopItem})`,
  );

  // The row fold takes precedence over the global fold button only on a parent.
  sendKey(parent, "z", "KeyZ");
  sendKey(parent, "a", "KeyA");
  check(expanded(), "za did not expand");
  sendKey(parent, "z", "KeyZ");
  sendKey(parent, "a", "KeyA");
  check(!expanded(), "second za did not collapse");
  sendKey(parent, "l", "KeyL");
  sendKey(parent, "l", "KeyL");
  check(expanded() && document.activeElement === parent, "l must expand, not open the parent session");
  sendKey(parent, "z", "KeyZ");
  sendKey(parent, "c", "KeyC");
  check(!expanded(), "zc did not collapse");
  sendKey(parent, "z", "KeyZ");
  sendKey(parent, "o", "KeyO");
  check(expanded(), "zo did not expand");
  sendKey(parent, "h", "KeyH");
  sendKey(parent, "h", "KeyH");
  check(!expanded() && document.activeElement === parent, "h must collapse idempotently");
  await openSessionMenu(parent);
  menuKey("Process", "KeyZ", { keyCode: 229 });
  check(expanded() && !sessionMenu(), "menu Z did not expand");
  await openSessionMenu(parent, true);
  check(
    menuItem("z").textContent?.includes("Collapse sub-sessions"),
    "expanded menu label is stale",
  );
  menuItem("z").click();
  await tick();
  check(!expanded() && !sessionMenu(), "menu fold click did not collapse");

  fold.focus();
  sendKey(fold, "Process", "Enter", { isComposing: true });
  check(!expanded(), "composing Enter toggled fold");
  sendKey(fold, "Process", "Enter", { keyCode: 229 });
  check(expanded(), "keyboard fold did not expand");
  sendKey(fold, "Process", "Space", { keyCode: 229 });
  check(!expanded(), "Space fold did not collapse");
  fold.click();
  await tick();
  check(expanded(), "fold click did not expand");
  fold.click();
  await tick();

  parent.focus();
  sendKey(parent, "o", "KeyO");
  await tick();
  check(host.querySelector("[data-desktop-pinned='true']"), "order mode did not pin");
  sendKey(parent, "z", "KeyZ");
  check(!expanded(), "Z must not fold in order mode");
  sendKey(parent, "Escape", "Escape");
  await tick();

  // A leaf session and a folder still arm the existing z-prefix commands.
  const quiet = row("sidebar-quiet");
  quiet.focus();
  sendKey(quiet, "z", "KeyZ");
  sendKey(quiet, "M", "KeyM", { shiftKey: true });
  check(
    row("folder:sidebar-cardea").getAttribute("aria-expanded") === "false",
    "leaf zM lost folder collapse",
  );
  const folder = row("folder:sidebar-cardea");
  folder.focus();
  sendKey(folder, "z", "KeyZ");
  sendKey(folder, "R", "KeyR", { shiftKey: true });
  check(folder.getAttribute("aria-expanded") === "true", "folder zR lost folder expansion");
}

/** Run against the real Navigator, themes, row controller and command owner. */
export async function checkDesktopSidebarRows(): Promise<string> {
  checkWholeRowDrag();
  checkBrowserSection();
  const previousPeek = sidebarPeekMode.get();
  sidebarPeekMode.set(false);
  const fixture = await renderDesktopSidebarPreview();
  const { host, row, commands, render } = fixture;
  try {
    host.focus();
    await tick();
    const { folder, parent, title } = checkDesktopSidebarGeometry(fixture);
    const before = title.getBoundingClientRect();
    const rowHeight = parent.getBoundingClientRect().height;
    parent.focus();
    await tick();
    const selectedFill = tokenColor("element-selected", "backgroundColor");
    await waitForPaint(
      () => getComputedStyle(parent).backgroundColor === selectedFill,
      "cursor fill does not match semantic selected",
    );
    const open = row("sidebar-quiet");
    check(
      open.dataset.desktopCurrent === "true" &&
        getComputedStyle(open).backgroundColor ===
          tokenColor("element-selectedHover", "backgroundColor"),
      "the open session lost its fill when the cursor left it",
    );
    for (const item of [parent, row("draft:sidebar-draft")]) {
      const status = item.querySelector<HTMLElement>("[data-desktop-row-status]")!;
      const grip = item.querySelector<HTMLElement>(".matrix-session-grip")!;
      check(getComputedStyle(status).opacity === "1", "normal status must remain visible");
      check(
        getComputedStyle(grip).opacity === "0" && getComputedStyle(grip).pointerEvents === "none",
        "normal grip must not obscure status",
      );
    }
    const after = title.getBoundingClientRect();
    check(
      near(before.left, after.left) &&
        near(before.width, after.width) &&
        near(rowHeight, parent.getBoundingClientRect().height),
      "cursor actions reflowed title or row",
    );
    check(
      !rowPeekCard(parent) && rowPeekToggle(parent)?.getAttribute("aria-pressed") === "false",
      "focused row must have only its inline gh hint",
    );
    check(
      !parent.querySelector("[data-ui-context-dock-action]"),
      "action chrome still consumes row space",
    );
    // The same live commands are available without any expanded surface.
    sendKey(parent, "r", "KeyR");
    sendKey(parent, "x", "KeyX");
    check(commands.join(",") === "rename:sidebar-parent,trash:sidebar-parent" &&
      !rowPeekCard(parent), "collapsed row verbs stopped working or opened Peek");
    commands.length = 0;
    rowPeekToggle(parent)!.click();
    await tick();
    check(rowPeekCard(parent)?.querySelector("[data-sidebar-peek-footer]"), "gh did not expand the row footer");
    checkBounds(host);
    check(
      visibleActions(parent)
        .map((b) => b.getAttribute("aria-label"))
        .join(",") === "Rename (R),Move to folder (M),Session settings (,),Replace or fork (F),Move to Trash (X),More actions (S)",
      "wide expanded card must have the complete R/M/,/F/X/S footer",
    );
    visibleActions(parent)
      .find((b) => b.getAttribute("aria-label") === "Rename (R)")!
      .click();
    visibleActions(parent)
      .find((b) => b.getAttribute("aria-label") === "Move to Trash (X)")!
      .click();
    check(
      commands.join(",") === "rename:sidebar-parent,trash:sidebar-parent",
      "row action bypassed its live command or selected the parent",
    );
    await checkDesktopSessionMenu(parent, row("sidebar-quiet"), commands);
    check(
      !sessionMenu() && host.querySelector("[data-move-picking='true']"),
      "Move menu action did not enter the live Move pick",
    );
    sendKey(parent, "Escape", "Escape");
    await tick();
    check(!host.querySelector("[data-move-picking='true']"), "Move pick did not cancel");
    // Move picking projects out unrelated rows; reacquire the current DOM row.
    sidebarPeekMode.set(false);
    const current = row("sidebar-quiet");
    current.focus();
    await tick();
    const currentFill = tokenColor("element-selectedHover", "backgroundColor");
    await waitForPaint(
      () => getComputedStyle(current).backgroundColor === currentFill,
      "current + cursor fill must be deeper",
    );
    folder.focus();
    await tick();
    rowPeekToggle(folder)!.click();
    await tick();
    visibleActions(folder)
      .find((b) => b.getAttribute("aria-label")?.endsWith("(A)"))!
      .click();
    check(
      commands.at(-1) === "new:sidebar-cardea" && folder.getAttribute("aria-expanded") === "true",
      "folder New action toggled or selected its row",
    );
    await checkDesktopSessionChildFold(host, row);
    const foldedParent = row("sidebar-parent");
    for (const width of [272, 240]) {
      host.style.width = `${width}px`;
      if (document.activeElement === foldedParent && !rowPeekToggle(foldedParent)) foldedParent.blur();
      foldedParent.focus();
      await tick();
      if (!rowPeekCard(foldedParent) && !sidebarPeekMode.get()) {
        rowPeekToggle(foldedParent)!.click();
        await tick();
      }
      check(
        visibleActions(foldedParent).some(
          (b) => b.getAttribute("aria-label") === "More actions (S)",
        ),
        "narrow row lost its action menu",
      );
      checkBounds(host);
    }
    await checkLargeScaleFold(host, foldedParent);
    host.style.width = "375px";
    render(false);
    await tick();
    check(
      !host.querySelector(
        "[data-desktop-provider-icon], [data-desktop-row-facts], [data-desktop-row-actions], [data-sidebar-peek-host], [data-session-has-children], [data-session-parent-id]",
      ),
      "Desktop-only chrome leaked onto Mobile",
    );
    check(
      row("draft:sidebar-draft").querySelector(".MuiListItemText-root"),
      "Mobile draft lost its two-line row",
    );
    check(
      row("folder:sidebar-cardea").querySelector(".MuiChip-root"),
      "Mobile folder lost its project chip",
    );
    return "Desktop inset sidebar, Provider logos, inline gh and joined action footer, anchored action menu, IME-safe child folds and Mobile parity";
  } finally {
    fixture.cleanup();
    sidebarPeekMode.set(previousPeek);
  }
}

function checkWholeRowDrag(): void {
  const host = document.createElement("div");
  document.body.append(host);
  const root = createRoot(host);
  const calls: string[] = [];
  function Rows() {
    const sortable = useSortable({ ids: ["a", "b"], onReorder: (ids) => calls.push(ids.join(",")) });
    return <div data-lifted={sortable.draggingId}>{sortable.order.map(id => (
      <ReliableListItemButton key={id} ref={sortable.registerItem(id)} style={{ height: 40, ...sortable.itemStyle(id) }}
        {...sortable.rowDragProps(id)} onActivate={() => calls.push("pick:" + id)}>
        {id}<button type="button" onClick={e => e.stopPropagation()}>Fold</button>
      </ReliableListItemButton>
    ))}</div>;
  }
  try {
    flushSync(() => root.render(<BrowserProductTheme><Rows /></BrowserProductTheme>));
    const row = host.querySelector<HTMLElement>("[role='button']")!;
    const y = row.getBoundingClientRect().top + 10;
    const pointer = (target: EventTarget, type: string, delta: number) =>
      flushSync(() => target.dispatchEvent(new PointerEvent(type, {
        bubbles: true, pointerType: "mouse", pointerId: 1, isPrimary: true,
        button: 0, clientX: 10, clientY: y + delta,
      })));
    pointer(row, "pointerdown", 0);
    window.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape" }));
    pointer(window, "pointermove", 40);
    check(!host.firstElementChild?.getAttribute("data-lifted"), "Escape must cancel pending drag");
    for (const [target, delta] of [[row, 5], [row.querySelector("button")!, 40], [row, 6]] as const) {
      pointer(target, "pointerdown", 0);
      pointer(window, "pointermove", delta);
      const lifted = host.firstElementChild?.getAttribute("data-lifted");
      check(delta === 6 ? lifted === "a" : !lifted, "whole row drag threshold or nested control");
      pointer(window, "pointerup", delta === 6 ? 45 : delta);
      target.click();
    }
    check(calls.join("|") === "pick:a|b,a", "drag must reorder without activating the row");
  } finally {
    root.unmount();
    host.remove();
  }
}
