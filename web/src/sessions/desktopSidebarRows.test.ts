import { test } from "bun:test";
import { createElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { assert, assertEquals, assertStringIncludes } from "../../../tools/test-assert.ts";
import {
  DesktopFolderIdentity,
  folderIdentityHasInformation,
  SessionRowTitleView,
  SessionIdentityTooltip,
} from "../SessionRowTitle";
import { StatusDot } from "../SessionStatusDot";
import { accountIdentity } from "../accountIdentity";
import { loadProviderCatalog, resetProviderCatalog } from "../providerCatalogRegistry";
import { buildSessionTree, type FolderRow, type SessionChildRow } from "../sessionTree";
import { UI_RADIUS, uiSize } from "../ui/tokens/designTokens";
import { desktopItemFocusBoxShadow } from "../desktop/DesktopEmbeddedControl";
import {
  executeSessionRowCommand,
  SESSION_ROW_EVENTS,
  SESSION_ROW_KEY_COMMANDS,
  type SessionListCommandContext,
} from "./useSessionListCommands";
import {
  DesktopRowProviderIcon,
  desktopSessionDockActions,
  DesktopSessionRowActions,
  DesktopSidebarRowText,
} from "./DesktopSidebarRowChrome";
import { ContextDockActionStrip } from "../ui/primitives/ContextDock";
import { compactDesktopSessionMeta, compactSessionModelLabel } from "./desktopSessionMeta";
import { FolderActivityBadges } from "./SessionListBadges";
import { DesktopSessionFactLine, desktopSessionFacts } from "./DesktopSessionRowFacts";
import { SessionChildFoldBadge } from "./SessionListChildRows";
import { ChildLeadingGlyph, DesktopChildLeadingGlyph } from "./SessionChildGlyphs";
import { buildSessionListRowStyles, desktopInsetRowSx } from "./sessionListRowStyles";
import { desktopSidebarListSx } from "./desktopSidebarListSx";
import {
  quietSidebarSession,
  sidebarFixtureData,
  sidebarProviderFixtures,
} from "./desktopSidebar.fixture";
import type { DesktopSessionRowFacts } from "./useDesktopSessionRowFacts";

test("Desktop list rows are inset and fill-only, while Mobile keeps original geometry", () => {
  const desktop = buildSessionListRowStyles(true, false);
  assertEquals(desktop.treeGuideSx(3), {});
  assertEquals(desktop.rowIndentSx(2).ml, uiSize(24));
  assertEquals(desktop.rowIndentSx(2).pl, uiSize(6));
  assertEquals(desktop.ROW_END_PR, uiSize(6));
  assertEquals(desktop.flushRowSx.borderRadius, `${UI_RADIUS.inset}px`);
  const sx = desktopInsetRowSx();
  assertEquals(sx.border, 0);
  assertEquals(
    sx["&&.Mui-selected, &&[data-desktop-current='true']"].bgcolor,
    // Stronger than the cursor's fill below, so the open session stays visible.
    "var(--cb-element-selectedHover)",
  );
  assertEquals(sx["&:focus-within, &.Mui-focusVisible"].bgcolor, "var(--cb-element-selected)");
  assertEquals(sx["&:focus-within, &.Mui-focusVisible"].boxShadow, desktopItemFocusBoxShadow);
  assertEquals(
    sx["&&.Mui-selected:focus-within, &&[data-desktop-current='true']:focus-within"].bgcolor,
    "var(--cb-element-selectedHover)",
  );
  assertEquals(desktopSidebarListSx(false).px, uiSize(6));
  assertEquals(desktopSidebarListSx(false).py, uiSize(4));

  const mobile = buildSessionListRowStyles(false, true);
  assertEquals(mobile.flushRowSx, {});
  assertEquals(mobile.ROW_END_PR, 0);
  assertEquals(mobile.rowIndentSx(2, 10, 8), {
    pl: "calc(0px + 10px)",
    ml: "calc(2 * calc(0px + 14px))",
    "@media (pointer: fine) and (hover: hover)": { pl: "8px", ml: "24px" },
  });
  assert(mobile.treeGuideSx(2)["&::before"]);
});

test("Desktop folder icons reflect binding and use the semantic accent", () => {
  const folder = { id: "f", name: "Cardea", project: null, parent: null, position: 0 };
  const row: FolderRow = {
    kind: "folder",
    folder,
    depth: 0,
    expanded: true,
    sessionCount: 4,
    status: null,
    activity: { working: 0, attention: 0, live: 0 },
  };
  for (const project of [null, "cardea"]) {
    const markup = renderToStaticMarkup(
      createElement(DesktopFolderIdentity, { row: { ...row, folder: { ...folder, project } } }),
    );
    assertStringIncludes(markup, `data-desktop-folder-icon="${project ? "bound" : "folder"}"`);
    assertStringIncludes(markup, "var(--cb-accent-solid)");
    assertStringIncludes(markup, "data-desktop-folder-count");
    assert(markup.indexOf(">Cardea</") < markup.indexOf("data-desktop-folder-count"));
  }
});

test("Desktop renders the validated Provider logo beside its own stable slot; Mobile keeps its existing Provider title", async () => {
  const originalFetch = globalThis.fetch;
  resetProviderCatalog();
  const providers = sidebarProviderFixtures();
  const provider = providers[0]!;
  const session = {
    ...quietSidebarSession,
    provider: provider.provider_id,
    provider_version: provider.provider_version,
    provider_generation_digest: provider.artifact_digest,
  };
  try {
    globalThis.fetch = async () =>
      Response.json({ providers, authentications: [], authentication_executors: [] });
    await loadProviderCatalog();
    const desktop = renderToStaticMarkup(createElement(DesktopRowProviderIcon, { session }));
    assertStringIncludes(desktop, 'data-desktop-provider-icon="codex"');
    assertStringIncludes(desktop, uiSize(15));
    const child = renderToStaticMarkup(
      createElement(DesktopRowProviderIcon, { session, size: 13.5 }),
    );
    assertStringIncludes(child, uiSize(13.5));
    assertStringIncludes(desktop, 'aria-label="codex fixture icon"');
    assertStringIncludes(desktop, 'd="M12 2L22 12L12 22L2 12Z"');
    const mobile = renderToStaticMarkup(createElement(SessionRowTitleView, { session }));
    assertStringIncludes(mobile, 'aria-label="codex fixture icon"');
    assertStringIncludes(mobile, ">Release notes</");
    assert(!mobile.includes("data-desktop-provider-icon"));
    assert(!mobile.includes("data-desktop-row-facts"));
  } finally {
    globalThis.fetch = originalFetch;
    resetProviderCatalog();
  }
});

function factInputs(): DesktopSessionRowFacts {
  return {
    awaiting: undefined,
    attention: null,
    attentionCount: 0,
    account: accountIdentity(undefined, "codex", "default"),
    cue: null,
    projection: "history",
    pending: 0,
    runningCalls: 0,
    uncached: false,
  };
}

const quietIdentity = () => ({ session: quietSidebarSession, account: factInputs().account });

test("Only actual facts produce Line 2, with tinted semantic chips and counts", () => {
  const empty = desktopSessionFacts(quietSidebarSession, factInputs(), false);
  assertEquals(empty, []);
  assertEquals(
    renderToStaticMarkup(
      createElement(DesktopSessionFactLine, { badges: empty, identity: quietIdentity() }),
    ),
    "",
  );
  const facts = desktopSessionFacts(
    {
      ...quietSidebarSession,
      next_schedule_ms: 123456,
      paused: true,
      provider_update_available: { version: "2.0", digest: "next" },
    },
    {
      ...factInputs(),
      attention: "Approval needed",
      attentionCount: 2,
      uncached: true,
    },
    false,
  );
  assertEquals(
    facts.map(({ id, tone }) => [id, tone ?? "neutral"]),
    [
      ["attention", "warning"],
      ["paused", "warning"],
      ["offline", "error"],
      ["update", "accent"],
    ],
  );
  const markup = renderToStaticMarkup(
    createElement(DesktopSessionFactLine, { badges: facts, identity: quietIdentity() }),
  );
  assert(!markup.includes("Scheduled"));
  for (const value of [
    "data-desktop-row-facts",
    "data-session-action-needed",
    "var(--cb-status-warning-bg)",
    "var(--cb-status-error-bg)",
    "var(--cb-accent-bg)",
    "data-session-update-badge",
  ])
    assertStringIncludes(markup, value);
});

test("Both fold surfaces retain the live relation counts, spinner and expanded contract", () => {
  const summary = { tasks: 6, forks: 1, active: 1, attention: 1 };
  for (const desktop of [true, false]) {
    for (const expanded of [true, false]) {
      const markup = renderToStaticMarkup(
        createElement(SessionChildFoldBadge, {
          parentId: "parent",
          summary,
          expanded,
          desktop,
          onToggle: () => {},
        }),
      );
      for (const value of [
        'data-session-child-fold="parent"',
        'data-session-child-fold-tone="warning"',
        `aria-expanded="${expanded}"`,
        'data-session-child-fold-spinner="true"',
        "↳ 6",
        "⑂ 1",
      ])
        assertStringIncludes(markup, value);
      if (desktop) {
        assertEquals(markup.match(/data-ui-tooltip-group="list"/g)?.length, 1);
        for (const [id, tone] of [
          ["running", "accent"],
          ["attention", "warning"],
          ["workers", "neutral"],
          ["forks", "neutral"],
        ]) {
          assertStringIncludes(
            markup,
            `data-ui-micro-badge="${tone}" data-ui-micro-badge-id="${id}"`,
          );
        }
        assert(
          markup.indexOf('data-ui-micro-badge-id="running"') <
            markup.indexOf('data-ui-micro-badge-id="workers"'),
        );
        assert(!markup.includes('data-ui-micro-badge="info"'));
      }
      assertEquals(markup.includes("data-child-fold-chevron"), desktop);
      assertEquals(markup.includes('aria-keyshortcuts="H L Enter Space"'), desktop);
      assertEquals(markup.includes('aria-label="za"'), desktop);
    }
  }
});

test("Desktop fold puts the za slot on its chevron, including when idle", () => {
  for (const desktop of [true, false]) {
    const markup = renderToStaticMarkup(
      createElement(SessionChildFoldBadge, {
        parentId: "parent",
        summary: { tasks: 2, forks: 0, active: 0, attention: 0 },
        expanded: false,
        desktop,
        onToggle: () => {},
      }),
    );
    assertEquals(markup.includes('aria-label="za"'), desktop);
    assertEquals(markup.includes("data-child-fold-slot"), desktop);
  }
});

test("Expanded card footer advertises live row bindings without reserving title space", () => {
  const markup = renderToStaticMarkup(
    createElement(ContextDockActionStrip, {
      actions: desktopSessionDockActions(() => {}),
      focused: true,
      onInvoke: () => {},
    }),
  );
  for (const [key, command, label] of [
    ["r", "rename", "Rename"],
    ["m", "move", "Move to folder"],
    [",", "preferences", "Session settings"],
    ["f", "replaceOrFork", "Replace or fork"],
    ["x", "trash", "Move to Trash"],
    ["s", "settings", "More actions"],
  ] as const) {
    assertEquals(SESSION_ROW_KEY_COMMANDS[key], command);
    assertStringIncludes(markup, `aria-label="${label} (${key.toUpperCase()})"`);
  }
  assertEquals(markup.match(/<button[^>]*data-ui-context-dock-action=/g)?.length, 6);
  assertStringIncludes(markup, "data-ui-dropdown-caret");
  assertStringIncludes(markup, "data-ui-context-dock-actions");
  assert(!markup.includes("title="));
  const idle = renderToStaticMarkup(
    createElement(DesktopSessionRowActions, {
      session: quietSidebarSession,
      runCommand: () => {},
      tooltipContent: () => "Full identity",
    }),
  );
  assertStringIncludes(idle, 'data-ui-context-dock-keys="R M , F X S gh"');
  const handedOffIdle = renderToStaticMarkup(
    createElement(DesktopSessionRowActions, {
      session: quietSidebarSession,
      handedOff: true,
      runCommand: () => {},
      tooltipContent: () => "Full identity",
    }),
  );
  assertStringIncludes(handedOffIdle, 'data-ui-context-dock-keys="R M , X S gh"');
  assert(!idle.includes("<button"));
  assertStringIncludes(idle, "data-sidebar-peek-host");
  assert(!idle.includes("Full identity"));
  const title = renderToStaticMarkup(
    createElement(DesktopSidebarRowText, {
      title: "Long session title",
      active: true,
    }),
  );
  assert(!title.includes("data-desktop-row-actions"));
  assert(!title.includes("padding-right"));
});

test("The child-toggle row event folds the root group without selecting it", () => {
  const { sessions, folders, draft } = sidebarFixtureData();
  const tree = buildSessionTree(sessions, folders, new Set(), [draft], [], {});
  const calls: string[] = [];
  const ctx = {
    desktop: true,
    byId: new Map(sessions.map((s) => [s.id, s])),
    sessionFolders: folders,
    drafts: [draft],
    tree,
    listRef: { current: null },
    toggleChildExpanded: (id: string) => calls.push(`toggle:${id}`),
    focusRow: (id: string) => calls.push(`focus:${id}`),
  } as SessionListCommandContext;
  const command = SESSION_ROW_EVENTS["cowboy:desktop-toggle-children"]!;
  assertEquals(command, "toggleChildren");
  for (const id of [
    "sidebar-parent",
    "sidebar-worker",
    "sidebar-fork",
    "sidebar-quiet",
    "folder:sidebar-cardea",
    "draft:sidebar-draft",
  ]) {
    executeSessionRowCommand(ctx, command, id, {} as HTMLElement);
  }
  assertEquals(calls, [
    "toggle:sidebar-parent",
    "toggle:sidebar-parent",
    "focus:sidebar-parent",
    "toggle:sidebar-parent",
    "focus:sidebar-parent",
  ]);
});

test("Compact sidebar model labels drop zero-value provider noise and version boilerplate", () => {
  const cases: readonly [string | null | undefined, string][] = [
    ["gemini-4-neon", "neon"],
    ["gemini-4-neon-xhigh", "neon"],
    ["gemini-3.1-pro-high", "pro"],
    ["gemini-2.5-flash-lite", "flash-lite"],
    ["claude-opus-4-6", "opus"],
    ["claude-opus-4-6[1m]", "opus"],
    ["claude-sonnet-4-5-20250929", "sonnet"],
    ["claude-haiku-4-5", "haiku"],
    ["sol-6-2-max", "sol"],
    ["sol-6-2/xhigh", "sol"],
    ["astra-max", "astra"],
    ["gpt-5.3-codex", "gpt-5.3"],
    ["gpt-5-mini", "gpt-5-mini"],
    ["deepseek-reasoner", "reasoner"],
    ["deepseek-r1", "r1"],
    ["grok-4", "grok-4"],
    ["antigravity", ""],
    ["agy", ""],
    ["Claude Code", ""],
    ["Codex", ""],
    ["Gemini", ""],
    [null, ""],
  ];
  for (const [input, expected] of cases) {
    assertEquals(compactSessionModelLabel(input), expected);
  }
});

test("Compact desktop session metadata formats machine + model and renders before badges on Line 2", () => {
  const localMeta = compactDesktopSessionMeta(quietSidebarSession, "gemini-4-neon");
  assertEquals(localMeta?.label, "hawk neon");
  assertEquals(localMeta?.tooltipTitle, "hawk · gemini-4-neon");

  const dormantMeta = compactDesktopSessionMeta(quietSidebarSession, undefined);
  assertEquals(dormantMeta?.label, "hawk");
  assertStringIncludes(dormantMeta?.tooltipTitle ?? "", "hawk · ");

  const remoteSession = {
    ...quietSidebarSession,
    machine_id: "ovh",
    cwd: "/remote",
    execution_binding: {
      schema: 1,
      phase: "ready",
      runtime: { machine_id: "ovh", cwd: "/remote" },
      environment: { protocol: 1, machine_id: "hawk" },
      workspace: { cwd: "/srv/storage/fast0/agent/sessions/s1" },
    },
  };
  const remoteMeta = compactDesktopSessionMeta(remoteSession, "claude-opus-4-6");
  assertEquals(remoteMeta?.label, "ovh → hawk opus");
  assertEquals(remoteMeta?.tooltipTitle, "OVH → Hawk · claude-opus-4-6");
  assertStringIncludes(remoteMeta?.tooltipDetail ?? "", "Remote");

  const facts = desktopSessionFacts({ ...quietSidebarSession, paused: true }, factInputs(), false);
  const fold = createElement("span", { "data-session-child-fold": "parent" }, "↳ 9");
  const markup = renderToStaticMarkup(
    createElement(DesktopSessionFactLine, {
      badges: facts,
      fold,
      meta: localMeta,
      identity: quietIdentity(),
    }),
  );
  assertStringIncludes(markup, "data-desktop-session-subtitle");
  assertStringIncludes(markup, "padding-left:0");
  assertEquals(localMeta?.machineLabel, "hawk");
  assertEquals(localMeta?.modelLabel, "neon");
  assertEquals(remoteMeta?.machineLabel, "ovh → hawk");
  assertStringIncludes(markup, "data-desktop-machine-badge");
  assertStringIncludes(markup, "data-desktop-model-badge");
  assertStringIncludes(markup, ">hawk<");
  assertStringIncludes(markup, ">neon<");
  assert(markup.indexOf("data-session-child-fold") < markup.indexOf("data-desktop-machine-badge"));
  assert(markup.indexOf("data-desktop-model-badge") < markup.indexOf('role="note"'));
  assert(
    markup.indexOf("data-session-child-fold") < markup.indexOf("data-desktop-session-subtitle"),
  );
});

test("Desktop folder activity is working-first, with one aggregate hint and a 6px ready dot", () => {
  const html = renderToStaticMarkup(
    createElement(FolderActivityBadges, {
      activity: { working: 3, attention: 2, live: 1 },
      total: 72,
      desktop: true,
    }),
  );
  assertEquals(html.match(/data-ui-tooltip-group="list"/g)?.length, 1);
  const working = html.indexOf('data-ui-micro-badge-id="working"');
  const attention = html.indexOf('data-ui-micro-badge-id="attention"');
  const ready = html.indexOf('data-ui-micro-badge-id="live"');
  assert(working >= 0 && working < attention && attention < ready);
  assertStringIncludes(html, `width:${uiSize(6)};height:${uiSize(6)}`);
  assertStringIncludes(html, "background-color:currentColor");
});

test("Quiet unbound folder identity has no gain; a bound project, path or real activity does", () => {
  const folder = { id: "f", name: "Quiet", project: null, parent: null, position: 0 };
  const quiet: FolderRow = {
    kind: "folder",
    folder,
    depth: 0,
    expanded: false,
    sessionCount: 3,
    status: null,
    activity: { working: 0, attention: 0, live: 0 },
  };
  assertEquals(folderIdentityHasInformation(quiet, { folders: [folder], placement: {} }), false);
  assertEquals(
    folderIdentityHasInformation({ ...quiet, folder: { ...folder, project: "matrix" } }),
    true,
  );
  assertEquals(
    folderIdentityHasInformation({ ...quiet, activity: { working: 0, attention: 0, live: 1 } }),
    true,
  );
  const child = { ...folder, id: "child", parent: "f" };
  assertEquals(
    folderIdentityHasInformation(
      { ...quiet, folder: child },
      { folders: [folder, child], placement: {} },
    ),
    true,
  );
});

test("Desktop account badge is text-only and preserves the binding selector", () => {
  const badges = desktopSessionFacts(
    quietSidebarSession,
    {
      ...factInputs(),
      account: {
        id: "husky",
        label: "Husky",
        short: "Husky",
        description: "Account: Husky",
        named: true,
        available: true,
      },
    },
    false,
  );
  assertEquals(badges.find((badge) => badge.id === "account")?.icon, undefined);
  const markup = renderToStaticMarkup(
    createElement(DesktopSessionFactLine, {
      badges,
      identity: quietIdentity(),
      meta: compactDesktopSessionMeta(quietSidebarSession, "gemini-pro-orchestrator-neon"),
    }),
  );
  assertStringIncludes(markup, 'data-account-badge="husky"');
  assertStringIncludes(markup, "data-desktop-session-metadata");
  assertStringIncludes(markup, "data-desktop-machine-badge");
  assertStringIncludes(markup, "data-desktop-model-badge");
  assertEquals(markup.match(/data-ui-tooltip-group="list"/g)?.length, 1);
  assertStringIncludes(markup, "cursor:default");
  assertStringIncludes(markup, ">Husky<");
  assertStringIncludes(markup, ">orch-neon<");
  assert(!markup.includes("AccountCircleOutlined"));
});

test("Desktop activity uses the same scaled loading mark as the fold badge", () => {
  const row = renderToStaticMarkup(createElement(StatusDot, { status: "busy", desktop: true }));
  const fold = renderToStaticMarkup(
    createElement(SessionChildFoldBadge, {
      parentId: "parent",
      summary: { tasks: 1, forks: 0, active: 1, attention: 0 },
      expanded: false,
      desktop: true,
      onToggle: () => {},
    }),
  );
  assertStringIncludes(row, uiSize(13.5));
  assertStringIncludes(fold, uiSize(10.5));
  for (const markup of [row, fold]) {
    assertStringIncludes(markup, "data-mobile-css-animation");
    assertStringIncludes(markup, uiSize(1.75));
  }
});

test("fused identity contains full binding, raw model, facts and exact linked counts", () => {
  const account = {
    id: "husky",
    label: "Husky",
    short: "Husky",
    description: "Account: Husky",
    available: true,
    named: true,
  };
  const session = { ...quietSidebarSession, title: "Full identity", paused: true };
  const model = "gemini-pro-orchestrator-neon";
  const facts = desktopSessionFacts(session, { ...factInputs(), account }, false);
  const markup = renderToStaticMarkup(
    createElement(SessionIdentityTooltip, {
      session,
      metadata: { session, account, model },
      badges: facts,
      childCount: 3,
      childSummary: { tasks: 2, forks: 1, active: 1, attention: 1 },
    }),
  );
  for (const value of [
    "Full identity",
    "Husky",
    model,
    "Provider",
    "Machine route",
    "Workspace",
    "Queue paused",
    "Linked workers",
    "Linked forks",
    "Linked attention",
  ])
    assertStringIncludes(markup, value);
  const executed: string[] = [];
  const row = { focus: () => executed.push("focus") } as unknown as HTMLElement;
  for (const action of desktopSessionDockActions((command, target) => {
    assertEquals(target, row);
    executed.push(command);
  }))
    action.onInvoke(row);
  assertEquals(executed, [
    "focus",
    "rename",
    "focus",
    "move",
    "focus",
    "preferences",
    "focus",
    "replaceOrFork",
    "focus",
    "trash",
    "focus",
    "settings",
  ]);
});

test("passive daemons retain the total hourglass badge but not the waiting spinner", () => {
  for (const [total, passive, label] of [
    [1, 1, "1 background daemon"],
    [2, 2, "2 background daemons"],
    [3, 1, "3 background tasks (1 daemon)"],
    [3, 2, "3 background tasks (2 daemons)"],
    [3, 0, "Background tasks"],
  ] as const) {
    const badge = desktopSessionFacts({
      ...quietSidebarSession, background_tasks: total, passive_background_tasks: passive,
    }, factInputs(), false).find((fact) => fact.id === "background");
    assertEquals(badge?.count, total);
    assertEquals(badge?.label, label);
    const markup = renderToStaticMarkup(createElement(StatusDot, {
      status: "running", desktop: true, backgroundTasks: total, passiveBackgroundTasks: passive,
    }));
    assertEquals(markup.includes('data-session-activity="true"'), total > passive);
  }
});

test("both child glyphs distinguish a failed launch from a running-turn crash", () => {
  for (const Glyph of [ChildLeadingGlyph, DesktopChildLeadingGlyph]) {
    const row: SessionChildRow = {
      kind: "session-child",
      session: { ...quietSidebarSession, status: "crashed", startup_failed: true },
      parentId: "parent", relation: "delegation", needsAttention: false, depth: 1, folder: null,
    };
    const failed = renderToStaticMarkup(createElement(Glyph, { row }));
    assertStringIncludes(failed, 'data-session-startup-failed="true"');
    assertStringIncludes(failed, "Failed to start before first turn");
    assertStringIncludes(failed, "var(--cb-text-muted)");
    assert(!failed.includes('data-session-child-glyph="attention"'));
    assert(!failed.includes("PendingActionsOutlined"));
    const crashed = renderToStaticMarkup(createElement(Glyph, {
      row: { ...row, needsAttention: true, session: { ...row.session, startup_failed: false } },
    }));
    assertStringIncludes(crashed, 'data-session-child-glyph="attention"');
    assert(!crashed.includes("data-session-startup-failed"));
  }
});


test("Desktop leading status and grip visibility is controlled only by Order mode", () => {
  for (const pinned of [false, true]) {
    const sx = desktopSidebarListSx(pinned);
    const grip = "& .matrix-session-grip:not(.matrix-folder-chevron)";
    const status = "& [data-desktop-row-leading] [data-desktop-row-status]";
    assertEquals((sx[grip] as Record<string, unknown>).opacity, pinned ? 1 : 0);
    assertEquals((sx[grip] as Record<string, unknown>).pointerEvents, pinned ? "auto" : "none");
    assertEquals((sx[status] as Record<string, unknown>).opacity, pinned ? 0 : 1);
    for (const selector of Object.keys(sx)) {
      if (selector.includes(":hover") || selector.includes(":focus")) {
        assert(!selector.includes("matrix-session-grip"));
        assert(!selector.includes("data-desktop-row-status"));
      }
    }
  }
});

test("Desktop Enter opens browser workspace keys without running Session commands", () => {
  const picks: string[] = [];
  const ctx = { onPick: (key: string) => { picks.push(key); } } as SessionListCommandContext;
  const keys = [
    "browser:brw-abc123",
    "browser:account/11111111-1111-4111-8111-111111111111",
    "browser:shared/11111111-1111-4111-8111-111111111111",
  ];
  for (const key of keys) {
    executeSessionRowCommand(ctx, "open", key, {} as HTMLElement);
    executeSessionRowCommand(ctx, "toggleChildren", key, {} as HTMLElement);
  }
  assertEquals(picks, keys);
});
