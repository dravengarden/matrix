import { Box, CssBaseline } from "@mui/material";
import { flushSync } from "react-dom";
import { createRoot } from "react-dom/client";
import { BrowserProductTheme } from "./browserProductTheme";
import { buildComposerWorkspaceSx } from "./composer/ComposerWorkspaceStack";
import { composerStackExpandedStore } from "./composerStackAccordion";
import { DesktopWorkspaceProvider } from "./desktop/DesktopWorkspaceController";
import { DesktopCommandProvider } from "./desktop/commands/DesktopCommandProvider";
import { PendingPanel } from "./PendingPanel";
import { PlanDock } from "./PlanDock";
import type { SessionMeta } from "./protocol";
import { SessionList } from "./SessionList";
import { SurfaceScope } from "./surface/SurfaceProfile";

const frame = () => new Promise<void>((resolve) => requestAnimationFrame(() => resolve()));
const delay = (ms: number) => new Promise<void>((resolve) => setTimeout(resolve, ms));

function fixtureRenderer(root: ReturnType<typeof createRoot>) {
  const entries = Array.from({ length: 20 }, (_, i) => ({
    content: `Step ${i + 1}`,
    status: "pending",
  }));
  const items = entries.map((entry, i) => ({
    id: `queued-${i}`,
    text: entry.content,
    attachments: [],
  }));
  return (rows: SessionMeta[]) =>
    flushSync(() =>
      root.render(
        <BrowserProductTheme>
          <CssBaseline />
          <SurfaceScope
            profile={{
              kind: "desktop",
              input: "keyboard-pointer",
              touchCapable: false,
              finePointer: true,
              hover: true,
            }}
          >
            <DesktopWorkspaceProvider>
              <DesktopCommandProvider>
                <Box sx={{ display: "flex", gap: 3, p: 2 }}>
                  <Box sx={{ width: 320, height: 620 }}>
                    <SessionList
                      sessions={rows}
                      drafts={[]}
                      activeId={null}
                      desktop
                      loaded
                      onDraftAction={() => {}}
                      onPick={() => {}}
                      onNew={() => {}}
                      onRequestDelete={() => {}}
                      onRequestInfo={() => {}}
                      onRequestReload={() => {}}
                      onRequestRename={() => {}}
                    />
                  </Box>
                  <Box
                    sx={{
                      width: 480,
                      ...buildComposerWorkspaceSx({
                        desktop: true,
                        column: false,
                        navbarAtBottom: false,
                        padding: 12,
                      }),
                    }}
                  >
                    <div data-desktop-region="prompt.plan">
                      <PlanDock desktop entries={entries} onDismiss={() => {}} />
                    </div>
                    <div data-desktop-region="prompt.queued">
                      <PendingPanel
                        desktop
                        keyboardOpen={false}
                        kind="queued"
                        sessionId="continuity"
                        items={items}
                        status="running"
                        commands={() => []}
                      />
                    </div>
                    <div data-desktop-region="prompt.composer">
                      {/* The sink marks the editor as mounted. Without it the workspace
                          keeps re-marking this region on every DOM change, which
                          takes the focus mark off the queued region under test. */}
                      <textarea
                        aria-label="Composer fixture"
                        data-vim-command-sink=""
                        defaultValue="Unsent text"
                      />
                    </div>
                  </Box>
                </Box>
              </DesktopCommandProvider>
            </DesktopWorkspaceProvider>
          </SurfaceScope>
        </BrowserProductTheme>,
      ),
    );
}

export async function runContinuityFollowupsBrowserConformance(): Promise<string[]> {
  const host = document.createElement("div");
  document.body.append(host);
  const root = createRoot(host);
  const expanded = composerStackExpandedStore();
  const previous = expanded.get();
  const sessions: SessionMeta[] = ["a", "b", "c"].map((id) => ({
    id: `continuity-${id}`,
    title: `Session ${id}`,
    provider: "codex",
    cwd: "/fixture",
    status: "running",
  }));
  const render = fixtureRenderer(root);
  try {
    expanded.set("plan");
    render(sessions);
    await delay(180);
    const plan = host.querySelector<HTMLElement>("[data-desktop-plan-list]")!;
    const pending = host.querySelector<HTMLElement>("[data-desktop-pending-list]")!;
    const composer = host.querySelector<HTMLTextAreaElement>("textarea")!;
    composer.focus();
    composer.setSelectionRange(2, 5);
    const transition = (node: HTMLElement) => getComputedStyle(node).transitionProperty;
    const planTransition = transition(plan);
    const pendingTransition = transition(pending);
    expanded.set("queued");
    await delay(180);
    const region = pending.closest<HTMLElement>("[data-desktop-region]")!;
    const initial = pending.getBoundingClientRect().height;
    region.dataset.desktopFocused = "true";
    const heights = [pending.getBoundingClientRect().height];
    for (let i = 0; i < 12; i++) {
      await frame();
      heights.push(pending.getBoundingClientRect().height);
    }
    await delay(180);
    heights.push(pending.getBoundingClientRect().height);
    const focusOK =
      document.activeElement === composer &&
      composer.selectionStart === 2 &&
      composer.selectionEnd === 5;
    const list = host.querySelector("ul")!;
    const order = () =>
      [...list.querySelectorAll<HTMLElement>(":scope > [data-desktop-item^='continuity-']")]
        .map((el) => el.dataset.desktopItem)
        .join(",");
    const before = order();
    list.dispatchEvent(new PointerEvent("pointerenter", { pointerType: "mouse" }));
    render([...sessions].reverse());
    await frame();
    const hovered = order();
    const row = list.querySelector<HTMLElement>("[data-desktop-item^='continuity-']")!;
    row.focus();
    list.dispatchEvent(new PointerEvent("pointerleave", { pointerType: "mouse" }));
    await frame();
    const focused = order();
    composer.focus();
    await delay(180);
    const released = order();
    list.dispatchEvent(new Event("scroll"));
    render(sessions);
    await frame();
    const scrolling = order();
    await delay(180);
    const settled = order();
    list.dispatchEvent(new PointerEvent("pointerdown", { pointerType: "mouse", bubbles: true }));
    render([...sessions].reverse());
    await frame();
    const pressed = order();
    window.dispatchEvent(new PointerEvent("pointerup", { pointerType: "mouse" }));
    await delay(180);
    const dropped = order();
    const geometry = JSON.stringify({
      planTransition,
      pendingTransition,
      initial,
      heights,
      focusOK,
      before,
      hovered,
      focused,
      released,
      scrolling,
      settled,
      pressed,
      dropped,
    });
    if (
      /height|padding/.test(planTransition + pendingTransition) ||
      new Set(heights).size !== 1 ||
      !focusOK ||
      before !== hovered ||
      before !== focused ||
      released === before ||
      scrolling !== released ||
      settled !== before ||
      pressed !== settled ||
      dropped !== released
    ) {
      throw new Error(geometry);
    }
    return [geometry];
  } finally {
    root.unmount();
    host.remove();
    expanded.set(previous);
  }
}
