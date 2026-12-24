import { Box, CssBaseline } from "@mui/material";
import { useState } from "react";
import { createRoot } from "react-dom/client";
import { BrowserProductTheme } from "../../browserProductTheme";
import { draftMetadata, type DraftDocument } from "../../documents/model";
import { draftRepository } from "../../documents/store";
import { bindProductSyncPrincipal } from "../../productSyncIdentity";
import type { ConfigOption, Envelope, SessionMeta } from "../../protocol";
import { loadProviderCatalog, resetProviderCatalog } from "../../providerCatalogRegistry";
import { sidebarProviderFixtures } from "../../sessions/desktopSidebar.fixture";
import "../../store";
import { rt, setInteractiveState } from "../../store/state";
import { SurfaceProvider } from "../../surface/SurfaceProfile";
import { DesktopWorkspaceProvider } from "../DesktopWorkspaceController";
import { desktopRecentItems, recordDesktopVisit } from "../sessionVisits";
import { DesktopCommandProvider, useDesktopCommand } from "./DesktopCommandProvider";
import { DesktopCommandPalette } from "./DesktopCommandPalette";
import type { DesktopCommand } from "./desktopCommandHelpers";
import { DesktopRecentDialog } from "./DesktopRecentDialog";
import { desktopSwitcherItems, type DesktopSwitcherList } from "./desktopSwitcher";
import { desktopLeaderSequence } from "./workspaceShortcuts";

const TITLES = [
  "Zion memory service",
  "Frontend performance",
  "Vasco specs",
  "AI 登录管理",
  "Provider catalog",
  "Session recovery",
  "Model evidence",
  "Release notes",
  "Review navigation",
  "Desktop cockpit",
  "Workspace hierarchy",
  "Background dock",
  "Machine status",
  "Offline sync",
  "Composer density",
  "Context history",
  "Mobile review",
  "Draft lifecycle",
  "Calendar tools",
  "Keyboard acceptance",
  "Prompt caching",
  "Theme contrast",
  "Usage report",
  "Document library",
];

function seedSessions(now: number, providers: ReturnType<typeof sidebarProviderFixtures>) {
  const sessions: SessionMeta[] = TITLES.map((title, index) => {
    const provider = providers[index % providers.length]!;
    const project = ["columbus", "cowboy", "vasco", "zion"][index % 4]!;
    return {
      id: `palette-${index}`,
      title,
      provider: provider.provider_id,
      provider_version: provider.provider_version,
      ...(provider.artifact_digest ? { provider_generation_digest: provider.artifact_digest } : {}),
      cwd: `/fixture/worktrees/palette-${index}`,
      workspace_name: `columbus/${project}`,
      workspace_source_path: `/fixture/projects/${project}`,
      machine_id: index % 3 === 0 ? "hawk" : "ovh",
      origin: "web",
      status: (["busy", "running", "exited", "busy", "interrupted"] as const)[index % 5]!,
      ...(index % 5 === 3 ? { attention: { approvals: 1, questions: 0 } } : {}),
      created_at_ms: now - (index + 1) * 3600000,
    };
  });
  const configOptions = new Map<string, ConfigOption[]>(
    sessions.map((session, index) => [
      session.id,
      [
        {
          id: "model",
          name: "Model",
          category: "model",
          currentValue: ["gpt-6.2-sol", "claude-opus-5.5", "gemini-4-pro"][index % 3]!,
          options: [],
        },
        {
          id: "reasoning_effort",
          name: "Reasoning",
          category: "thought_level",
          currentValue: ["high", "medium", "max"][index % 3]!,
          options: [],
        },
      ],
    ]),
  );
  const timelines = new Map<string, Envelope[]>(
    sessions.map((session) => [
      session.id,
      [
        {
          session_id: session.id,
          seq: 1,
          kind: "update",
          update: {
            sessionUpdate: "user_message_chunk",
            content: {
              type: "text",
              text: `Please verify ${session.title} and report the results.`,
            },
          },
        },
        {
          session_id: session.id,
          seq: 2,
          kind: "update",
          update: {
            sessionUpdate: "agent_message_chunk",
            content: {
              type: "text",
              text: "The targeted checks are green. Next I will run the full gate.",
            },
          },
        },
      ],
    ]),
  );
  return { sessions, configOptions, timelines };
}

function fixtureDrafts(now: number): DraftDocument[] {
  return [
    {
      id: "palette-release-guide",
      title: "Release guide",
      kind: "document",
      parent_id: "palette-folder",
      body: "# Release guide\n\nVerify the artifact and record the receipt before publishing.",
      attachments: [],
      revision: 1,
      body_revision: 1,
      metadata_revision: 1,
      updated_at_ms: now - 900000,
      deleted: false,
    },
    {
      id: "palette-archive",
      title: "Archived notes",
      kind: "document",
      parent_id: null,
      body: "# Archived notes",
      attachments: [],
      revision: 1,
      body_revision: 1,
      metadata_revision: 1,
      updated_at_ms: now - 3600000,
      deleted: false,
    },
  ];
}

export async function mountDesktopPaletteFixture() {
  // Headless engines may report no primary pointer even though CDP sends
  // trusted mouse events. Exercise the actual Desktop hover policy, as the
  // other keyboard acceptance fixtures do.
  const originalMedia = globalThis.matchMedia;
  globalThis.matchMedia = (query) => {
    if (!["(hover: hover)", "(pointer: fine)", "(any-pointer: coarse)"].includes(query))
      return originalMedia.call(globalThis, query);
    return {
      matches: query !== "(any-pointer: coarse)",
      media: query,
      onchange: null,
      addListener() {},
      removeListener() {},
      addEventListener() {},
      removeEventListener() {},
      dispatchEvent: () => true,
    };
  };
  const now = Date.now();
  const providers = sidebarProviderFixtures();
  const { sessions, configOptions, timelines } = seedSessions(now, providers);
  const docs = fixtureDrafts(now);
  for (const [index, session] of [...sessions.entries()].reverse()) {
    recordDesktopVisit(session.id, now - (index + 1) * 120000);
    if (index === 5) recordDesktopVisit(`draft:${docs[0]!.id}`, now - 660000);
  }
  const originalFetch = globalThis.fetch;
  const opened: string[] = [];
  const commandsRun: string[] = [];
  const previewRequests: string[] = [];
  bindProductSyncPrincipal("palette-fixture");
  globalThis.fetch = (input, init) => {
    const path = String(input);
    if (!path.startsWith("/api/")) return originalFetch(input, init);
    if (path === "/api/plugins")
      return Promise.resolve(
        Response.json({ providers, authentications: [], authentication_executors: [] }),
      );
    if (path === "/api/sync/dataset")
      return Promise.resolve(
        Response.json({
          schema: "dravengarden.cowboy.product-sync-dataset/v1",
          dataset_id: `dataset-${"a".repeat(64)}`,
          user_id: "palette-fixture",
          database_version: 2,
          outbox_contract: "atomic-delta-v1",
        }),
      );
    if (path.startsWith("/api/pinned-docs")) return Promise.resolve(Response.json({ docs: [] }));
    if (path === "/api/drafts")
      return Promise.resolve(Response.json({ entries: docs.map(draftMetadata) }));
    if (path.startsWith("/api/drafts/")) {
      previewRequests.push(path);
      return Promise.resolve(
        Response.json(docs.find((doc) => doc.id === path.split("/").at(-1)) ?? null),
      );
    }
    if (path.endsWith("/bootstrap")) {
      previewRequests.push(path);
      const id = path.split("/").at(-2)!;
      return Promise.resolve(
        Response.json({
          messages: [
            {
              type: "snapshot",
              session_id: id,
              events: timelines.get(id) ?? [],
              reached_start: true,
            },
            { type: "config_options", session_id: id, options: configOptions.get(id) ?? [] },
            {
              type: "sync_patch",
              state: `queue:${id}`,
              version: 1,
              value: { queue: [{ id: "q1" }, { id: "q2" }], drafts: [] },
              confirmed: [],
            },
          ],
        }),
      );
    }
    if (path.endsWith("/repository")) {
      previewRequests.push(path);
      return Promise.resolve(
        Response.json({
          apiVersion: 1,
          commits: [],
          historyTruncated: false,
          target: { branch: "feature/palette", changeCount: 0 },
          worktrees: sessions.map((session, index) => ({
            path: session.cwd,
            branch: index === 0 ? "feature/palette" : `feature/task-${index}`,
            bare: false,
            detached: false,
            current: index === 0,
          })),
        }),
      );
    }
    return Promise.resolve(new Response("Fixture route unavailable", { status: 404 }));
  };
  rt.productSessionAbandoned = true;
  setInteractiveState({
    ...rt.state,
    sessions,
    sessionsById: new Map(sessions.map((session) => [session.id, session])),
    sessionsLoaded: true,
    sessionsSource: "live",
    connected: true,
    configOptions,
    timelines: new Map([...timelines].filter(([id]) => id !== "palette-1")),
    hydrated: new Set(
      sessions.filter((session) => session.id !== "palette-1").map((session) => session.id),
    ),
    queues: new Map([["palette-0", [{ id: "queued", text: "Next steps", attachments: [] }]]]),
    drafts: new Map([["palette-0", [{ id: "draft", text: "Draft prompt", attachments: [] }]]]),
    sessionFolders: {
      folders: [
        { id: "palette-folder", name: "Releases", parent: null, position: 0, project: null },
      ],
      placement: {},
    },
    trashFolders: {
      folders: [
        { id: "palette-folder", name: "Releases", parent: null, position: 0, project: null },
      ],
      placement: {},
    },
  });
  resetProviderCatalog();
  await loadProviderCatalog();
  await draftRepository().refresh();
  const commands: DesktopCommand[] = [
    {
      id: "run-config",
      title: "Run configuration",
      description: "Choose the model and reasoning effort.",
      group: "Top bar",
      sequence: desktopLeaderSequence("TR"),
      run: () => commandsRun.push("run-config"),
    },
    {
      id: "blocked",
      title: "Unavailable action",
      description: "Requires an open review.",
      group: "Review",
      sequence: desktopLeaderSequence("RA"),
      when: () => false,
      disabledReason: "No review is open",
      run: () => commandsRun.push("blocked"),
    },
    {
      id: "stage.ut",
      title: "Theme and appearance",
      description: "Choose an appearance theme",
      group: "Settings",
      sequence: desktopLeaderSequence("UT"),
      run: () => commandsRun.push("theme"),
    },
  ];
  document.documentElement.style.fontSize = "10.4px";
  const host = document.createElement("div");
  document.body.append(host);
  const root = createRoot(host);
  let reopen: (scope: "all" | "sessions", includeWorkspace?: boolean) => void = () => {};
  let showSwitcher: (list: DesktopSwitcherList) => void = () => {};
  function Registration({ command }: { command: DesktopCommand }) {
    useDesktopCommand(command);
    return null;
  }
  function Surface() {
    const [scope, setScope] = useState<"all" | "sessions" | null>("all");
    const [includeWorkspace, setIncludeWorkspace] = useState(true);
    const [switcher, setSwitcher] = useState<DesktopSwitcherList | null>(null);
    showSwitcher = (list) => {
      setScope(null);
      setSwitcher(list);
    };
    reopen = (next, include = true) => {
      setIncludeWorkspace(include);
      setScope(next);
    };
    return (
      <Box sx={{ height: "100vh", display: "flex", flexDirection: "column" }}>
        {commands.map((command) => (
          <Registration key={command.id} command={command} />
        ))}
        <Box sx={{ p: 2, borderBottom: 1, borderColor: "divider" }}>
          Matrix · Desktop command palette
        </Box>
        <Box sx={{ flex: 1, display: "flex" }}>
          <Box
            sx={{ width: 240, p: 2, borderRight: 1, borderColor: "divider" }}
            data-desktop-pane="sessions"
            data-desktop-region="sessions.list"
          >
            Sessions
          </Box>
          <Box sx={{ p: 2, flex: 1 }}>Conversation</Box>
        </Box>
        <button data-palette-fixture-open="" onClick={() => reopen("all")}>
          Open palette
        </button>
        {scope !== null && (
          <DesktopCommandPalette
            initialScope={scope}
            onOpenItem={includeWorkspace ? (key) => opened.push(key) : undefined}
            onClose={() => setScope(null)}
          />
        )}
        <DesktopRecentDialog
          switcher
          open={switcher !== null}
          items={switcher?.items ?? []}
          initial={switcher?.initial ?? 0}
          onClose={() => setSwitcher(null)}
          onOpen={(key) => opened.push(key)}
        />
      </Box>
    );
  }
  root.render(
    <BrowserProductTheme>
      <CssBaseline />
      <SurfaceProvider>
        <DesktopWorkspaceProvider>
          <DesktopCommandProvider>
            <Surface />
          </DesktopCommandProvider>
        </DesktopWorkspaceProvider>
      </SurfaceProvider>
    </BrowserProductTheme>,
  );
  return {
    opened,
    commandsRun,
    previewRequests,
    reopen: (scope: "all" | "sessions", includeWorkspace = true) => reopen(scope, includeWorkspace),
    /** Shift Shift over the same sessions: two wait, one visit is a Draft. */
    openSwitcher: () => {
      // No live Hub here: cached tails keep "not cached" to the one real case.
      rt.cachedTailSessions = new Set(
        sessions.filter((row) => row.id !== "palette-8").map((row) => row.id),
      );
      const visits = [0, 1, 2, 4, 5, 6, 7, 8].map((index) => ({
        key: `palette-${index}`,
        at: now - index * 1500000,
      }));
      visits.splice(3, 0, { key: `draft:${docs[0]!.id}`, at: now - 5400000 });
      const waiting = ([3, 13] as const).map((index) => ({
        kind: index === 3 ? ("permission" as const) : ("question" as const),
        sinceMs: now - index * 60000,
        owner: {
          sessionId: sessions[index]!.id,
          sessionLabel: sessions[index]!.title,
          provider: sessions[index]!.provider,
          where: sessions[index]!.workspace_name!,
          who: "",
        },
      }));
      showSwitcher(
        desktopSwitcherItems(
          waiting,
          desktopRecentItems(visits, null, sessions, docs.map(draftMetadata)),
        ),
      );
    },
    setStatus: (id: string, status: SessionMeta["status"]) => {
      const rows = rt.state.sessions.map((row) => (row.id === id ? { ...row, status } : row));
      setInteractiveState({
        ...rt.state,
        sessions: rows,
        sessionsById: new Map(rows.map((row) => [row.id, row])),
      });
    },
    addMoreSessions: () => {
      const more = Array.from(
        { length: 82 },
        (_, index): SessionMeta => ({
          ...sessions[0]!,
          id: `extra-palette-${index}`,
          title: `Unvisited task ${String(index).padStart(2, "0")}`,
          cwd: `/fixture/other/${index}`,
          created_at_ms: now - (index + 48) * 3600000,
          status: "exited",
        }),
      );
      const rows = [...sessions, ...more];
      setInteractiveState({
        ...rt.state,
        sessions: rows,
        sessionsById: new Map(rows.map((row) => [row.id, row])),
      });
    },
    cleanup: () => {
      root.unmount();
      host.remove();
      globalThis.fetch = originalFetch;
      globalThis.matchMedia = originalMedia;
    },
  };
}

export async function runDesktopPaletteBrowserConformance(): Promise<string[]> {
  const fixture = await mountDesktopPaletteFixture();
  const { runDesktopPaletteBrowserChecks } = await import("./paletteBrowserChecks");
  return runDesktopPaletteBrowserChecks(fixture);
}
