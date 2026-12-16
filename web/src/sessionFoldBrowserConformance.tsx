import { useLayoutEffect, useRef, useState } from "react";
import { flushSync } from "react-dom";
import { createRoot } from "react-dom/client";
import { Box, CssBaseline, IconButton } from "@mui/material";
import { Add, Close, InfoOutlined, Settings } from "@mui/icons-material";
import { MobileSheetActionGroup } from "@cowboy/app-shell";
import { BrowserProductTheme } from "./browserProductTheme";
import { COARSE_POINTER_ROOT_CLASS } from "./platform";
import { SurfaceProvider } from "./surface/SurfaceProfile";
import { SessionFoldIcon, useSessionFoldControl } from "./SessionFoldControl";
import { MobileSessionsDock } from "./MobileSessionsDock";
import { CreateDialog } from "./App";
import { SessionAttentionMenu } from "./SessionAttention";
import { SessionList } from "./SessionList";
import { runFolderCreationBrowserChecks } from "./folderCreationBrowserChecks";
import { checkSessionAttention } from "./sessionAttentionBrowserChecks";
import { checkDesktopSidebarRows } from "./sessions/desktopSidebarBrowserChecks";
export { runDesktopSidebarPeekBrowserConformance } from "./sessions/desktopSidebarPeekConformance";
export { renderDesktopSidebarPreview } from "./sessions/desktopSidebarBrowserChecks";
export { renderMovePickPreview } from "./sessions/movePickBrowserFixture";
export { renderSessionAttentionPreview } from "./sessionAttentionBrowserChecks";
export { renderFolderCreationPreview } from "./folderCreationBrowserChecks";
import {
  SESSION_FOLDER_CREATED_EVENT,
  type SessionFolderCreated,
} from "./SessionFolderUi";
import { sessionDrawerTargetScroll } from "./mobileDrawerMotion";
import type { SessionFoldersValue } from "./sessionFolders";
import { buildSessionTree, sessionTreeRowKey } from "./sessionTree";
import type { SessionMeta } from "./protocol";

const tick = () => new Promise<void>((resolve) => setTimeout(resolve, 60));
function check(value: unknown, message: string): asserts value {
  if (!value) throw new Error(message);
}

const INSET = 84;

function makeChildFoldFixtureSessions(): SessionMeta[] {
  // Creation time, not array order or ID, orders each activity bucket.
  const fixtures: SessionMeta[] = [
    { id: "child-idle-1", title: "Idle task 1", provider: "codex", cwd: "/tmp/f", status: "exited", parent_session_id: "parent-main", parent_relation: "delegation", delegation_task_id: "t1" },
    { id: "child-idle-2", title: "Idle task 2", provider: "codex", cwd: "/tmp/f", status: "running", parent_session_id: "parent-main", parent_relation: "delegation", delegation_task_id: "t2" },
    { id: "child-idle-3", title: "Idle spawned 3", provider: "codex", cwd: "/tmp/f", status: "running", parent_session_id: "parent-main", parent_relation: "spawned" },
    { id: "child-idle-4", title: "Idle task 4", provider: "codex", cwd: "/tmp/f", status: "exited", parent_session_id: "parent-main", parent_relation: "delegation" },
    { id: "child-fork", title: "Fork branch", provider: "claude-code", cwd: "/tmp/f", status: "running", forked_from: "parent-main" },
    { id: "child-busy", title: "Running worker", provider: "codex", cwd: "/tmp/f", status: "busy", parent_session_id: "parent-main", parent_relation: "delegation", delegation_task_id: "t5" },
    { id: "child-attn", title: "Blocked worker", provider: "codex", cwd: "/tmp/f", status: "busy", parent_session_id: "parent-main", parent_relation: "delegation", delegation_task_id: "t6", attention: { approvals: 1, questions: 0 } },
    { id: "parent-main", title: "Main planner", provider: "claude-code", cwd: "/tmp/f", status: "running" },
  ];
  return fixtures.map((session, index) => ({ ...session, created_at_ms: index + 1 }));
}

function renderFoldList(
  root: ReturnType<typeof createRoot>,
  onPick: (id: string) => void,
  rows: SessionMeta[],
  activeId: string,
  desktop: boolean,
): void {
  flushSync(() =>
    root.render(
      <BrowserProductTheme>
        <CssBaseline />
        <SurfaceProvider>
          <Box sx={{ width: desktop ? 340 : 375, height: 640 }}>
            <SessionList
              sessions={rows}
              drafts={[]}
              activeId={activeId}
              onDraftAction={() => {}}
              onPick={onPick}
              onNew={() => {}}
              onRequestDelete={() => {}}
              onRequestInfo={() => {}}
              onRequestReload={() => {}}
              onRequestRename={() => {}}
              loaded
              desktop={desktop}
            />
          </Box>
        </SurfaceProvider>
      </BrowserProductTheme>,
    ),
  );
}

async function checkStartupFailedChildRows(
  host: HTMLElement,
  renderList: (rows: SessionMeta[], activeId: string, desktop: boolean) => void,
): Promise<void> {
  for (const desktop of [true, false]) {
    const parent = desktop ? "launch-parent-desktop" : "launch-parent-mobile";
    const failed = `${parent}-failed`;
    const base: SessionMeta = { id: parent, title: "Planner", provider: "codex", cwd: "/tmp/f", status: "exited" };
    const rows: SessionMeta[] = [
      ...Array.from({ length: 5 }, (_, i): SessionMeta => ({
        ...base, id: `${parent}-done-${i}`, title: `Finished task ${i}`, parent_session_id: parent,
        created_at_ms: i + 1,
      })),
      {
        ...base, id: failed, title: "Launch failed", parent_session_id: parent, status: "crashed",
        startup_failed: true, created_at_ms: 99,
      },
      base,
    ];
    const pill = () => host.querySelector<HTMLElement>(`[data-session-child-fold="${parent}"]`);
    const overflow = () => host.querySelector<HTMLElement>(`[data-session-child-overflow="${parent}"]`);
    const failure = () => host.querySelector<HTMLElement>(`[data-session-child-row="${failed}"]`);
    renderList(rows, parent, desktop);
    await tick();
    check(pill()?.dataset.sessionChildFoldTone === "idle", "failed launch turned the fold pill amber");
    flushSync(() => pill()!.click());
    await tick();
    check(!failure(), "failed launch displaced a completed child in the first five slots");
    check(overflow()?.textContent?.includes("Show 1 more"), "failed launch missing behind overflow");
    flushSync(() => overflow()!.click());
    await tick();
    const glyph = failure()?.querySelector("[data-session-startup-failed]");
    check(glyph?.textContent?.includes("Failed to start before first turn"), "muted failure glyph missing");
    check(!failure()?.querySelector("[data-session-child-glyph='attention']"), "failed launch painted an amber clipboard");
    check(!failure()?.hasAttribute("data-session-child-attention"), "failed launch marked as needing attention");
    flushSync(() => overflow()!.click());
    await tick();
    renderList(rows, failed, desktop);
    await tick();
    check(failure() !== null, "selected failed launch was not auto-revealed");
    renderList(rows.map((row) => row.id === failed ? { ...row, startup_failed: false } : row), parent, desktop);
    await tick();
    check(pill()?.dataset.sessionChildFoldTone === "warning", "a real crashed turn lost its warning");
    if (pill()?.getAttribute("aria-expanded") === "false") {
      flushSync(() => pill()!.click());
      await tick();
    }
    check(failure()?.querySelector("[data-session-child-glyph='attention']"), "a real crashed turn lost its attention glyph");
  }
}

async function checkSessionChildFolding(): Promise<void> {
  const storageKey = "cowboy:session-children:expanded";
  const previousStorage = localStorage.getItem(storageKey);
  localStorage.removeItem(storageKey);
  const originalFetch = globalThis.fetch;
  const detachCalls: { path: string; body: unknown }[] = [];
  globalThis.fetch = (async (input: RequestInfo | URL, init?: RequestInit) => {
    const path = String(input);
    if (path.endsWith("/sidebar-detach") && init?.method === "POST") {
      detachCalls.push({ path, body: JSON.parse(String(init.body ?? "{}")) });
      return new Response(null, { status: 204 });
    }
    return originalFetch(input, init);
  }) as typeof fetch;
  const host = document.createElement("div");
  document.body.append(host);
  const root = createRoot(host);
  const picked: string[] = [];
  const revealed: string[] = [];
  const onReveal = (event: Event): void => {
    const id = (event as CustomEvent<{ sessionId?: string }>).detail?.sessionId;
    if (id) revealed.push(id);
  };
  globalThis.addEventListener("cowboy:reveal-delegated-inputs", onReveal);
  const renderList = (rows: SessionMeta[], activeId: string, desktop: boolean): void =>
    renderFoldList(root, (id) => { picked.push(id); }, rows, activeId, desktop);
  const childIds = (): string[] =>
    [...host.querySelectorAll<HTMLElement>("[data-session-child-row]")].map(
      (el) => el.dataset.sessionChildRow ?? "",
    );
  try {
    let rows = makeChildFoldFixtureSessions();
    renderList(rows, "parent-main", true);
    await tick();
    // 1. Working children (even those waiting for an approval) occupy
    // the working bucket. The parent's separate attention badge still
    // advertises its pending delegated inputs.
    check(childIds().length === 0, "folded children should be collapsed by default");
    const pill = (): HTMLElement | null =>
      host.querySelector<HTMLElement>('[data-session-child-fold="parent-main"]');
    check(
      pill()?.getAttribute("aria-expanded") === "false" &&
        pill()?.dataset.sessionChildFoldTone === "active" &&
        pill()?.querySelector("[data-session-child-fold-spinner='true']") !== null &&
        pill()?.textContent?.includes("↳ 6") === true &&
        pill()?.textContent?.includes("⑂ 1") === true,
      `unexpected parent fold pill: ${pill()?.textContent}`,
    );
    const parentRow = host.querySelector<HTMLElement>('[data-desktop-item="parent-main"]');
    check(
      parentRow?.querySelector("[data-session-action-needed]")?.textContent?.includes("Sub-task input needed") === true,
      "parent row badge did not aggregate folded child attention",
    );
    // 2. Clicking fold pill expands without selecting parent, enforces 3-bucket order & 5-item cap.
    flushSync(() => pill()!.click());
    await tick();
    check(picked.length === 0, "clicking fold pill must not select the parent session");
    check(pill()?.getAttribute("aria-expanded") === "true", "fold pill did not toggle aria-expanded");
    check(
      JSON.stringify(childIds()) ===
        JSON.stringify(["child-attn", "child-busy", "child-fork", "child-idle-4", "child-idle-3"]),
      `unexpected 3-bucket / 5-cap child order: ${JSON.stringify(childIds())}`,
    );
    check(
      host.querySelector('[data-session-child-row="child-attn"] [data-session-child-task-id="t6"]') !== null,
      "delegation_task_id cue missing on child row",
    );
    // 3. Overflow row toggles Show N more / Show fewer.
    const overflow = (): HTMLElement | null =>
      host.querySelector<HTMLElement>('[data-session-child-overflow="parent-main"]');
    check(overflow()?.textContent?.includes("Show 2 more") === true, `unexpected overflow label: ${overflow()?.textContent}`);
    flushSync(() => overflow()!.click());
    await tick();
    check(childIds().length === 7, `Show more should reveal all 7 children, got ${childIds().length}`);
    check(overflow()?.textContent?.includes("Show fewer") === true, `expected Show fewer, got ${overflow()?.textContent}`);
    flushSync(() => overflow()!.click());
    await tick();
    check(childIds().length === 5 && overflow()?.textContent?.includes("Show 2 more") === true, "Show fewer did not restore 5-item cap");
    // 4. Active child beyond the 5-item cap auto-expands parent and reveals itself.
    flushSync(() => pill()!.click());
    await tick();
    check(childIds().length === 0, "clicking fold pill did not collapse children");
    renderList(rows, "child-idle-1", true);
    await tick();
    check(
      childIds().includes("child-idle-1") &&
        host.querySelector('[data-session-child-row="child-idle-1"]')?.getAttribute("data-desktop-current") === "true",
      `active child beyond cap was not auto-revealed: ${JSON.stringify(childIds())}`,
    );
    // 5. Desktop keyboard l/h/j/k on parent and child rows.
    renderList(rows, "parent-main", true);
    await tick();
    flushSync(() => pill()!.click());
    await tick();
    check(childIds().length === 0, "parent should be collapsed before keyboard check");
    const parentEl = host.querySelector<HTMLElement>('[data-desktop-item="parent-main"]')!;
    parentEl.focus();
    const sendKey = (target: HTMLElement, key: string): void => {
      flushSync(() => {
        target.dispatchEvent(new KeyboardEvent("keydown", { key, bubbles: true, cancelable: true }));
      });
    };
    sendKey(parentEl, "l");
    await tick();
    check(childIds().length === 5 && picked.length === 0, "pressing l on collapsed parent should expand without opening");
    sendKey(parentEl, "j");
    await tick();
    const firstChildEl = host.querySelector<HTMLElement>('[data-desktop-item="child-attn"]')!;
    check(document.activeElement === firstChildEl, "pressing j from parent did not focus first child");
    sendKey(firstChildEl, "h");
    await tick();
    check(document.activeElement === parentEl, "pressing h on child did not focus parent");
    sendKey(parentEl, "h");
    await tick();
    check(childIds().length === 0, "pressing h on expanded parent did not collapse it");
    // 6. Detach action: Desktop hover button + Mobile session menu.
    flushSync(() => pill()!.click());
    await tick();
    const detachBtn = host.querySelector<HTMLButtonElement>('[data-session-child-detach="child-busy"]');
    check(detachBtn !== null, "Desktop child row missing hover/focus detach button");
    flushSync(() => detachBtn.click());
    await tick();
    check(
      detachCalls.length === 1 &&
        detachCalls[0]?.path === "/api/sessions/child-busy/sidebar-detach" &&
        JSON.stringify(detachCalls[0].body) === JSON.stringify({ detached: true }),
      `unexpected Desktop detach call: ${JSON.stringify(detachCalls)}`,
    );
    rows = rows.map((s) => (s.id === "child-busy" ? { ...s, sidebar_detached: true } : s));
    renderList(rows, "parent-main", true);
    await tick();
    check(
      host.querySelector('[data-session-child-row="child-busy"]') === null &&
        host.querySelector('[data-desktop-item="child-busy"]') !== null &&
        pill()?.textContent?.includes("↳ 5") === true,
      "detached child did not hoist to top-level",
    );
    // Mobile session menu detach.
    renderList(rows, "parent-main", false);
    await tick();
    const forkActions = host.querySelector<HTMLButtonElement>('[aria-label="row actions child-fork"]');
    check(forkActions !== null, "Mobile child row missing actions menu button");
    flushSync(() => forkActions.click());
    await tick();
    const mobileDetach = document.querySelector<HTMLElement>("[data-session-menu-detach]");
    check(mobileDetach !== null && mobileDetach.textContent?.includes("Detach to top-level") === true, "Mobile menu missing Detach to top-level");
    flushSync(() => mobileDetach.click());
    await tick();
    check(
      detachCalls.at(-1)?.path === "/api/sessions/child-fork/sidebar-detach" &&
        detachCalls.length > 1,
      `unexpected Mobile detach call: ${JSON.stringify(detachCalls)}`,
    );
    // 7. Attention Inbox routes folded child entry to its root parent and dispatches strip reveal.
    const inboxPicked: string[] = [];
    flushSync(() =>
      root.render(
        <BrowserProductTheme>
          <CssBaseline />
          <SessionAttentionMenu sessions={rows} onPick={(id) => { inboxPicked.push(id); }} />
        </BrowserProductTheme>,
      ),
    );
    await tick();
    const inboxBtn = host.querySelector<HTMLButtonElement>('[data-session-attention-inbox="all"]');
    check(inboxBtn !== null && inboxBtn.textContent?.includes("1 need action") === true, `unexpected folded inbox count: ${inboxBtn?.textContent}`);
    flushSync(() => inboxBtn.click());
    await tick();
    const childMenuItem = document.querySelector<HTMLElement>('[data-session-attention-session="child-attn"]');
    check(childMenuItem?.dataset.sessionAttentionTarget === "parent-main", "folded child attention item did not target root parent");
    flushSync(() => childMenuItem!.click());
    await tick();
    check(
      inboxPicked[0] === "parent-main" && revealed.includes("parent-main"),
      `attention routing failed: picked=${JSON.stringify(inboxPicked)} revealed=${JSON.stringify(revealed)}`,
    );

  } finally {
    globalThis.removeEventListener("cowboy:reveal-delegated-inputs", onReveal);
    globalThis.fetch = originalFetch;
    if (previousStorage === null) localStorage.removeItem(storageKey);
    else localStorage.setItem(storageKey, previousStorage);
    root.unmount();
    host.remove();
  }
}

/** Isolated acceptance of the failed-launch lifecycle projection on both
 * products, using exactly the normal SessionList and product theme. */
export async function runStartupFailedChildRowsBrowserConformance(): Promise<string[]> {
  const storageKey = "cowboy:session-children:expanded";
  const previousStorage = localStorage.getItem(storageKey);
  localStorage.removeItem(storageKey);
  const host = document.createElement("div");
  document.body.append(host);
  const root = createRoot(host);
  try {
    await checkStartupFailedChildRows(host, (rows, activeId, desktop) => {
      renderFoldList(root, () => {}, rows, activeId, desktop);
    });
    return ["Desktop startup failure folding", "Mobile startup failure folding"];
  } finally {
    root.unmount();
    host.remove();
    if (previousStorage === null) localStorage.removeItem(storageKey);
    else localStorage.setItem(storageKey, previousStorage);
  }
}

/** Real fold hook, tree projection and action island; isolated data. */
export async function runSessionFoldBrowserConformance(): Promise<string[]> {
  const sidebar = await checkDesktopSidebarRows();
  await runFolderCreationBrowserChecks();
  await checkSessionAttention();
  await checkSessionChildFolding();
  await runStartupFailedChildRowsBrowserConformance();
  const container = document.createElement("div");
  document.body.append(container);
  const root = createRoot(container);
  const results: string[] = [sidebar];
  const placement: Record<string, string> = {};
  const nested: SessionFoldersValue = {
    folders: [
      ...Array.from({ length: 30 }, (_, i) => ({
        id: `f${i}`,
        name: `Folder ${i}`,
        parent: null,
        project: null,
        position: i,
      })),
      { id: "inner", name: "Inner", parent: "f20", project: null, position: 0 },
    ],
    placement,
  };
  const sessions: SessionMeta[] = [];
  for (let i = 0; i < 30; i++) {
    for (let j = 0; j < 3; j++) {
      const id = `s${i}-${j}`;
      sessions.push({
        id,
        title: id,
        provider: "codex",
        cwd: "/tmp/fixture",
        status: "running",
      });
      placement[id] = i === 20 && j === 1 ? "inner" : `f${i}`;
    }
  }
  let collapsedNow: ReadonlySet<string> = new Set();
  const collapsedCount = () => collapsedNow.size;
  function Fixture(
    { folders, activeId }: {
      folders: SessionFoldersValue;
      activeId: string;
    },
  ) {
    const listRef = useRef<HTMLDivElement>(null);
    const [collapsed, setCollapsed] = useState<ReadonlySet<string>>(new Set());
    collapsedNow = collapsed;
    const [moved, setMoved] = useState<string | null>(null);
    const tree = buildSessionTree(sessions, folders, collapsed);
    // Mirrors SessionList's moved-row scroll.
    useLayoutEffect(() => {
      const list = listRef.current;
      const item = moved
        ? list?.querySelector<HTMLElement>(`[data-desktop-item="${moved}"]`)
        : null;
      if (!list || !item) return;
      list.scrollTop = sessionDrawerTargetScroll({
        currentScroll: list.scrollTop,
        viewportHeight: list.clientHeight,
        contentHeight: list.scrollHeight,
        itemTop: item.getBoundingClientRect().top -
          list.getBoundingClientRect().top + list.scrollTop,
        itemHeight: item.offsetHeight,
      });
      setMoved(null);
    }, [moved, tree]);
    const fold = useSessionFoldControl({
      listRef,
      tree,
      folders,
      collapsed,
      setCollapsed,
      activeId,
      bottomInset: INSET,
      onLocate: setMoved,
    });
    return (
      <Box sx={{ position: "relative", width: 360, height: 640 }}>
        <Box
          ref={listRef}
          data-fold-list
          sx={{ height: "100%", overflow: "auto", pb: `${INSET}px` }}
        >
          {tree.rows.map((row) => {
            const key = sessionTreeRowKey(row);
            return (
              <Box
                key={key}
                data-desktop-item={row.kind === "empty" ? undefined : key}
                sx={{
                  height: 48,
                  pl: row.depth * 2,
                  display: "flex",
                  alignItems: "center",
                  ...(row.kind === "session" ? fold.pulseSx(key) : {}),
                }}
              >
                {key}
              </Box>
            );
          })}
        </Box>
        <Box sx={{ position: "absolute", left: 16, bottom: 16 }}>
          <MobileSheetActionGroup
            actions={[{
              key: "fold",
              label: fold.label,
              visible: fold.action !== null,
              onPress: fold.run,
              icon: fold.icon,
            }]}
          />
        </Box>
      </Box>
    );
  }
  const render = (folders: SessionFoldersValue, activeId: string) =>
    flushSync(() =>
      root.render(
        <BrowserProductTheme>
          <CssBaseline />
          <SurfaceProvider>
            <Fixture folders={folders} activeId={activeId} />
          </SurfaceProvider>
        </BrowserProductTheme>,
      )
    );
  const list = () => document.querySelector<HTMLElement>("[data-fold-list]")!;
  const button = () => {
    const found = document.querySelector<HTMLElement>(
      "[data-mobile-sheet-footer-shield] button",
    );
    check(found, "missing fold button");
    return found;
  };
  const icon = () =>
    document.querySelector<HTMLElement>("[data-session-fold-icon]")?.dataset
      .sessionFoldIcon;
  const rowTop = (key: string) => {
    const row = document.querySelector<HTMLElement>(
      `[data-desktop-item="${key}"]`,
    );
    check(row, `missing row ${key}`);
    return row.getBoundingClientRect().top - list().getBoundingClientRect().top;
  };
  const inView = (key: string) => {
    const top = rowTop(key);
    return top >= 0 && top + 48 <= list().clientHeight - INSET;
  };
  const press = async () => {
    flushSync(() => button().click());
    await tick();
    await tick();
  };
  try {
    const html = document.documentElement;
    const previousSize = html.style.fontSize;
    const previousScale = html.style.getPropertyValue("--cowboy-font-scale");
    // This is a Mobile footer contract. Headless Desktop browsers report a
    // fine pointer and choose Desktop's 18-design-px IconButton glyph unless
    // the test supplies the touch profile used on a phone.
    const previousTouch = Object.getOwnPropertyDescriptor(navigator, "maxTouchPoints");
    const previousCoarse = html.classList.contains(COARSE_POINTER_ROOT_CLASS);
    try {
      Object.defineProperty(navigator, "maxTouchPoints", { configurable: true, value: 1 });
      flushSync(() => root.render(
        <BrowserProductTheme key="mobile-footer">
          <CssBaseline />
          <MobileSheetActionGroup actions={[
            { key: "new", label: "Create", onPress: () => {}, icon: <Add sx={{ fontSize: "1.35em" }} /> },
            { key: "fold", label: "Fold", onPress: () => {}, icon: <SessionFoldIcon action="focus" /> },
            { key: "close", label: "Close", onPress: () => {}, icon: <Close sx={{ fontSize: "1.25em" }} /> },
            { key: "info", label: "About", onPress: () => {}, icon: <InfoOutlined sx={{ fontSize: "1.25em" }} /> },
            { key: "settings", label: "Settings", onPress: () => {}, icon: <Settings sx={{ fontSize: "1.25em" }} /> },
          ]} />
          <IconButton data-reference-icon aria-label="Reference"><Settings /></IconButton>
        </BrowserProductTheme>,
      ));
      for (const scale of [0.65, 1, 1.25]) {
        html.style.fontSize = `${scale * 100}%`;
        html.style.setProperty("--cowboy-font-scale", String(scale));
        await tick();
        const reference = container.querySelector("[data-reference-icon] svg")!
          .getBoundingClientRect().height;
        check(Math.abs(reference - 24 * scale) < 0.1, `reference size at ${scale}: ${reference}`);
        for (const button of container.querySelectorAll("[data-mobile-sheet-footer-shield] button")) {
          const glyph = button.querySelector("svg")!.getBoundingClientRect();
          check(
            Math.abs(glyph.height - reference) < 0.1 && Math.abs(glyph.width - reference) < 0.1,
            `${button.getAttribute("aria-label")} differs from IconButton at ${scale}: ${glyph.width}x${glyph.height} vs ${reference}`,
          );
          check(button.getBoundingClientRect().height === 46, "reading scale changed the touch target");
        }
      }
    } finally {
      if (previousTouch) Object.defineProperty(navigator, "maxTouchPoints", previousTouch);
      else Reflect.deleteProperty(navigator, "maxTouchPoints");
      html.classList.toggle(COARSE_POINTER_ROOT_CLASS, previousCoarse);
      html.style.fontSize = previousSize;
      if (previousScale) html.style.setProperty("--cowboy-font-scale", previousScale);
      else html.style.removeProperty("--cowboy-font-scale");
    }
    results.push("all five footer glyphs match IconButton at 65%, 100% and 125% with stable touch targets");

    // The drawer's islands share the sheet-footer edge and fade the rows out.
    flushSync(() => root.render(
      <BrowserProductTheme>
        <CssBaseline />
        <Box sx={{ position: "fixed", inset: 0 }}>
          <MobileSessionsDock phone fold={{ action: null, label: "Fold", icon: null, run: () => {} }} onNew={() => {}}
            onClose={() => {}} onOpenAbout={() => {}} onOpenSettings={() => {}} />
        </Box>
      </BrowserProductTheme>,
    ));
    await tick();
    const dock = document.querySelector<HTMLElement>("[data-sessions-floating-controls]")!;
    const islandBottom = Math.max(...[...dock.querySelectorAll<HTMLElement>("[data-mobile-sheet-footer-shield]")]
      .map((island) => island.getBoundingClientRect().bottom));
    check(Math.abs(innerHeight - islandBottom - 12) < 0.5, `Sessions islands sit ${innerHeight - islandBottom}px above the edge`);
    const frost = getComputedStyle(dock, "::before");
    check(frost.backdropFilter === "blur(8px)" && frost.maskImage.includes("linear-gradient"), "Sessions islands lack the footer frost");
    results.push("Sessions islands share the sheet footer edge and frost");

    render(nested, "s20-1");
    await tick();
    check(!inView("s20-1"), "fixture current row starts off screen");
    check(
      button().getAttribute("aria-label") === "Focus current session" &&
        icon() === "focus",
      `initial action ${button().getAttribute("aria-label")}`,
    );
    results.push("an off-screen current session arms Focus");

    await press();
    check(
      collapsedNow.size === 29 && !collapsedNow.has("f20") &&
        !collapsedNow.has("inner"),
      `focus collapsed ${[...collapsedNow].join(",")}`,
    );
    check(inView("s20-1"), "focus left the current row off screen");
    const pulsed = document.querySelector<HTMLElement>(
      '[data-desktop-item="s20-1"]',
    )!;
    check(
      getComputedStyle(pulsed).animationName.startsWith("session-locate-"),
      "focus did not pulse the current row",
    );
    check(
      button().getAttribute("aria-label") === "Expand all folders" &&
        icon() === "expand",
      `focused action ${button().getAttribute("aria-label")}`,
    );
    results.push("Focus folds off-path folders, scrolls and rings the row");

    list().scrollTop = list().scrollHeight;
    await tick();
    check(!inView("s20-1"), "the focused list could not scroll away");
    check(
      button().getAttribute("aria-label") === "Focus current session",
      "scrolling away did not re-arm Focus",
    );
    await press();
    check(inView("s20-1"), "a second Focus did not bring the row back");
    check(
      button().getAttribute("aria-label") === "Expand all folders",
      "a returned row did not arm Expand",
    );
    results.push("scrolling away re-arms Focus without unfolding");

    const before = rowTop("s20-1");
    await press();
    check(collapsedCount() === 0, "expand left folders collapsed");
    check(
      Math.abs(rowTop("s20-1") - before) <= 1,
      `expand moved the current row ${before} -> ${rowTop("s20-1")}`,
    );
    check(
      button().getAttribute("aria-label") === "Focus current session",
      "expanded list did not re-arm Focus",
    );
    results.push("Expand all keeps the current row anchored");

    render({ folders: [], placement: {} }, "s3-0");
    await tick();
    check(
      button().getAttribute("aria-label") === "Show current session" &&
        icon() === "locate",
      `flat action ${button().getAttribute("aria-label")}`,
    );
    list().scrollTop = list().scrollHeight;
    await press();
    check(inView("s3-0"), "locate did not bring the row into view");
    results.push("a flat list only locates");

    // "+" creates folders too: Create's Folder tab names and places one.
    const created: SessionFolderCreated[] = [];
    const onCreated = (event: Event) =>
      created.push((event as CustomEvent<SessionFolderCreated>).detail);
    globalThis.addEventListener(SESSION_FOLDER_CREATED_EVENT, onCreated);
    let closed = false;
    try {
      flushSync(() =>
        root.render(
          <SurfaceProvider>
            <BrowserProductTheme>
              <CssBaseline />
              <CreateDialog
                open
                onClose={() => {
                  closed = true;
                }}
                onCreated={() => {
                  throw new Error("Folder must not create a Session");
                }}
              />
            </BrowserProductTheme>
          </SurfaceProvider>,
        )
      );
      await tick();
      await tick();
      const tab = [...document.querySelectorAll<HTMLElement>("[role=tab]")]
        .find((element) => element.getAttribute("aria-label") === "Folder");
      check(tab, "Create has no Folder tab");
      flushSync(() => tab.click());
      await tick();
      const name = document.querySelector<HTMLInputElement>(
        'input[name="matrix-session-folder"]',
      );
      check(name, "Folder tab has no name field");
      check(document.activeElement === name, "Folder tab did not focus Name");
      check(
        name.autocomplete === "off" && name.value === "",
        "Folder name must start empty without contact AutoFill",
      );
      const confirm = () =>
        [...document.querySelectorAll<HTMLButtonElement>("button")].find((b) =>
          b.textContent?.startsWith("Create folder")
        );
      check(confirm()?.disabled, "an empty folder name can be created");
      check(
        document.body.textContent?.includes("Inside folder (optional)") &&
          !document.body.textContent.includes("AI installation"),
        "Folder tab shows session-only fields",
      );
      const setter = Object.getOwnPropertyDescriptor(
        HTMLInputElement.prototype,
        "value",
      )!.set!;
      setter.call(name, "  Research  ");
      name.dispatchEvent(new Event("input", { bubbles: true }));
      await tick();
      check(!confirm()?.disabled, "a named folder cannot be created");
      flushSync(() => confirm()!.click());
      await tick();
      check(closed, "Create stayed open after making a folder");
      check(
        created.length === 1 && created[0]!.id.startsWith("f-") &&
          created[0]!.parent === null,
        `folder announcement ${JSON.stringify(created)}`,
      );
    } finally {
      globalThis.removeEventListener(SESSION_FOLDER_CREATED_EVENT, onCreated);
    }
    results.push("Create's Folder tab names, places and announces a folder");
  } finally {
    root.unmount();
    container.remove();
  }
  return results;
}
