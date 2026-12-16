import { Box, CssBaseline, Stack } from "@mui/material";
import { flushSync } from "react-dom";
import { createRoot } from "react-dom/client";
import { BrowserProductTheme } from "../browserProductTheme";
import { DesktopStatusLine } from "../desktop/DesktopStatusLine";
import { DesktopNavigator } from "../desktop/sidebar/DesktopNavigator";
import { DesktopWorkspaceProvider } from "../desktop/DesktopWorkspaceController";
import { DesktopCommandProvider } from "../desktop/commands/DesktopCommandProvider";
import { DesktopLeaderMenu } from "../desktop/commands/DesktopLeaderMenu";
import { desktopFocusRootSx } from "../desktop/desktopFocusPrimitives";
import { SessionList } from "../SessionList";
import { SurfaceScope, type SurfaceProfile } from "../surface/SurfaceProfile";
import { rt, setInteractiveState } from "../store/state";
import { loadProviderCatalog, resetProviderCatalog } from "../providerCatalogRegistry";
import type { MachineSummary } from "../protocol";
import { ServicesProvider } from "../services";
import { sidebarFixtureData, sidebarProviderFixtures } from "./desktopSidebar.fixture";
import { CURRENT_ROW_FILL } from "./sessionListRowStyles";

const tick = () => new Promise<void>((resolve) => setTimeout(resolve, 220));
function check(value: unknown, message: string): asserts value {
  if (!value) throw new Error(message);
}

const desktopProfile: SurfaceProfile = {
  kind: "desktop",
  input: "keyboard-pointer",
  touchCapable: false,
  finePointer: true,
  hover: true,
};
const mobileProfile: SurfaceProfile = {
  kind: "mobile",
  input: "touch",
  touchCapable: true,
  finePointer: false,
  hover: false,
};
const hibernatingMachine: MachineSummary = {
  id: "hawk",
  display_name: "Hawk",
  platform: "linux",
  architecture: "x86_64",
  status: "online",
  local: true,
  connected: true,
  schedulable: true,
  workspaces: [],
  components: [],
  plugins: [],
  capacity: { max_sessions: 20, draining: false },
  active_sessions: 0,
  capabilities: { hibernation: true },
};

export const PEEK_WORKSPACE =
  "/home/fixture/columbus/projects/product-monorepo/very-long-library/cowboy";
export const PEEK_EXECUTION =
  "/srv/storage/fast0/cowboy-machine/worktrees/synthetic-session-execution/ss-fixture";

export async function renderDesktopSidebarPreview(movePick = false, peekExample = false) {
  const originalFetch = globalThis.fetch;
  const previousState = rt.state;
  const previousAbandoned = rt.productSessionAbandoned;
  const previousCached = rt.cachedTailSessions;
  const html = document.documentElement;
  const previousStyle = html.getAttribute("style");
  const foldKey = "cowboy:session-children:expanded";
  const previousFold = localStorage.getItem(foldKey);
  localStorage.removeItem(foldKey);
  const { sessions, folders: sourceFolders, draft } = sidebarFixtureData();
  const folders = { ...sourceFolders, placement: { ...sourceFolders.placement } };
  if (peekExample) {
    const parent = sessions.find((session) => session.id === "sidebar-parent")!;
    // Keep real neighboring rows above and below the rich example so both
    // vertical edges can be exercised in a short scrollport.
    for (const [id, title] of [
      ["sidebar-peek-audit", "Provider audit"],
      ["sidebar-peek-plan", "Workspace plan"],
    ] as const) {
      sessions.push({
        id,
        title,
        status: "running",
        provider: "codex",
        cwd: "/fixture",
        machine_id: "hawk",
        origin: "web",
      });
      folders.placement[id] = "sidebar-cardea";
    }
    Object.assign(parent, {
      provider: "claude-code",
      machine_id: "ovh",
      workspace_name: "columbus/cowboy",
      workspace_source_path: PEEK_WORKSPACE,
      execution_binding: {
        schema: 1,
        phase: "ready",
        runtime: { machine_id: "ovh", cwd: parent.cwd },
        environment: { protocol: 1, machine_id: "hawk" },
        workspace: { cwd: PEEK_EXECUTION },
      },
    });
  }
  const providers = sidebarProviderFixtures();
  const commands: string[] = [];
  globalThis.fetch = async (input, init) => {
    const path = new URL(String(input instanceof Request ? input.url : input), location.href)
      .pathname;
    if (path === "/api/plugins")
      return Response.json({ providers, authentications: [], authentication_executors: [] });
    if (path === "/api/sessions/sidebar-quiet/hibernate" && init?.method === "POST") {
      commands.push("hibernate:sidebar-quiet");
      return new Response(null, { status: 204 });
    }
    return originalFetch(input, init);
  };
  rt.productSessionAbandoned = true;
  rt.cachedTailSessions = new Set(
    sessions.filter((s) => s.id !== "sidebar-offline").map((s) => s.id),
  );
  setInteractiveState({
    ...rt.state,
    sessionFolders: folders,
    sessionFoldersReady: true,
    machines: [hibernatingMachine],
    ...(peekExample && {
      configOptions: new Map([
        ...rt.state.configOptions,
        [
          "sidebar-parent",
          [
            { id: "model", name: "Model", currentValue: "opus", options: [] },
            { id: "effort", name: "Effort", currentValue: "high", options: [] },
          ],
        ],
      ]),
    }),
  });
  resetProviderCatalog();
  await loadProviderCatalog();
  const host = document.createElement("div");
  host.dataset.sidebarPreview = "true";
  host.tabIndex = -1;
  host.style.cssText = movePick ? "width:100vw;height:100dvh" : "width:360px;height:640px";
  document.body.append(host);
  const root = createRoot(host);
  const props = {
    sessions,
    drafts: [draft],
    activeId: "sidebar-quiet",
    onDraftAction: () => {
      commands.push("draft");
    },
    onPick: (id: string) => {
      commands.push(`pick:${id}`);
    },
    onNew: () => {},
    onNewInFolder: (id: string | null) => {
      commands.push(`new:${id}`);
    },
    onRequestDelete: (session: { id: string }) => {
      commands.push(`trash:${session.id}`);
    },
    onRequestInfo: () => {},
    onRequestReload: (session: { id: string }) => {
      commands.push(`reload:${session.id}`);
    },
    onRequestRename: (session: { id: string }) => {
      commands.push(`rename:${session.id}`);
    },
    loaded: true,
  };
  const render = (desktop: boolean): void => {
    const scale = desktop ? 0.65 : 1;
    html.style.fontSize = `${scale * 100}%`;
    html.style.setProperty("--cowboy-font-scale", String(scale));
    html.style.setProperty("--cowboy-ui-unit", `${16 * scale}px`);
    html.style.setProperty(
      "--cowboy-desktop-size-unit",
      desktop ? "var(--matrix-ui-unit, var(--cowboy-ui-unit))" : "16px",
    );
    flushSync(() =>
      root.render(
        <BrowserProductTheme>
          <ServicesProvider
            services={{
              clipboard: {
                copyText: async (text) => {
                  commands.push(`copy:${text}`);
                  return true;
                },
              },
            }}
          >
            <CssBaseline />
            <SurfaceScope profile={desktop ? desktopProfile : mobileProfile}>
              {desktop ? (
                <DesktopWorkspaceProvider>
                  <DesktopCommandProvider>
                    <Box
                      data-desktop-workspace-root
                      sx={{ height: "100%", ...desktopFocusRootSx(CURRENT_ROW_FILL) }}
                    >
                      <Stack
                        data-desktop-pane="sessions"
                        data-desktop-region="sessions.list"
                        data-desktop-reorderable="true"
                        tabIndex={-1}
                        sx={{
                          height: movePick || peekExample ? "calc(100% - 42px)" : "100%",
                          width: movePick ? "32em" : undefined,
                          bgcolor: "var(--cb-surface-subtle)",
                          overflow: "hidden",
                        }}
                      >
                        <DesktopNavigator
                          {...props}
                          desktop
                          onCreate={() => commands.push("create:session")}
                        />
                      </Stack>
                      {(movePick || peekExample) && (
                        <Box sx={{ width: "100vw" }}>
                          <DesktopStatusLine />
                        </Box>
                      )}
                    </Box>
                    <DesktopLeaderMenu />
                  </DesktopCommandProvider>
                </DesktopWorkspaceProvider>
              ) : (
                <SessionList {...props} desktop={false} mobileDrawer />
              )}
            </SurfaceScope>
          </ServicesProvider>
        </BrowserProductTheme>,
      ),
    );
  };
  render(true);
  await tick();
  const row = (id: string): HTMLElement => {
    const result = host.querySelector<HTMLElement>(`[data-desktop-item="${id}"]`);
    check(result, `missing sidebar row ${id}`);
    return result;
  };
  // Use actual list geometry, including the real header and optional
  // Status Bar, instead of assuming a browser's flex/scroll rounding.
  const placeNearBottom = async (id: string) => {
    host.focus();
    const list = host.querySelector<HTMLElement>("ul.MuiList-root")!;
    list.scrollTop = 0;
    await tick();
    const extra = list.getBoundingClientRect().bottom - row(id).getBoundingClientRect().bottom - 2;
    host.style.height = `${host.getBoundingClientRect().height - extra}px`;
    await tick();
    list.scrollTop = 0;
    await tick();
    row(id).focus({ preventScroll: true });
    await tick();
  };
  const cleanup = () => {
    root.unmount();
    host.remove();
    if (previousStyle === null) html.removeAttribute("style");
    else html.setAttribute("style", previousStyle);
    if (previousFold === null) localStorage.removeItem(foldKey);
    else localStorage.setItem(foldKey, previousFold);
    rt.cachedTailSessions = previousCached;
    rt.productSessionAbandoned = previousAbandoned;
    setInteractiveState(previousState);
    globalThis.fetch = originalFetch;
    resetProviderCatalog();
  };
  return { host, row, commands, render, cleanup, placeNearBottom };
}
