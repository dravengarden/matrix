import { test } from "bun:test";
import assert from "node:assert/strict";
import { createElement as h, type ReactElement, type ReactNode } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { ThemeProvider, type TooltipProps } from "@mui/material";
import { HintTooltip, HintTooltipContentOverride } from "../../HintTooltip";
import { createMatrixTheme } from "../../theme";
import { DesktopFocusLayerStore } from "../../desktop/desktopLayerFocusStore";
import { AgentsFoldedBadges, AgentsSummaryTooltip } from "../../desktop/tiling/DesktopAgentsGroup";
import type { StageAgent } from "../../desktop/tiling/agentsModel";
import { FolderIdentityTooltip, SessionIdentityTooltip } from "../../SessionRowTitle";
import { DesktopSidebarFolderActions } from "../../sessions/DesktopSidebarFolderActions";
import { ChildFoldTooltip } from "../../sessions/DesktopSessionChildFold";
import { DesktopSessionMetadataTooltip } from "../../sessions/DesktopSessionRowFacts";
import { FolderActivityTooltip } from "../../sessions/SessionListBadges";
import type { FolderRow } from "../../sessionTree";
import type { SessionFoldersValue } from "../../sessionFolders";
import type { SessionMeta } from "../../protocol";
import { QuotaStrip } from "../workbench/QuotaStrip";
import { resolvedTheme, themeForAppearance } from "../themes/registry";
import { UI_TYPE, uiSize } from "../tokens/designTokens";
import {
  ActionTooltipWidget,
  EntityTooltipWidget,
  MetricTooltipWidget,
  ShortcutGroupWidget,
  StatusDiagnosticWidget,
  TooltipCard,
  TooltipCodeBlock,
  TooltipFooter,
  TooltipHeader,
  TooltipKvList,
  TooltipMetaRow,
  TooltipMeter,
  TooltipSection,
  TooltipTag,
} from "../index";
import { QuotaMetricContent, QuotaMetricTooltip } from "./QuotaMetricTooltip";
import { watchLayerT } from "./layerT";
import { TooltipStorm } from "./tooltipStorm";
import {
  tooltipSurface,
  tooltipLayerZIndex,
  tooltipViewportModifiers,
  TOOLTIP_VIEWPORT_PADDING,
} from "./tooltipSurface";

const MODES = ["light", "dark"] as const;
function render(element: ReactElement, mode: (typeof MODES)[number] = "light"): string {
  // Product theme, not a substitute palette or custom test overrides.
  return renderToStaticMarkup(
    h(ThemeProvider, {
      theme: createMatrixTheme(resolvedTheme(themeForAppearance(mode))),
      children: element,
    }),
  );
}

const fixtures = {
  action: () =>
    h(ActionTooltipWidget, {
      title: "Send prompt",
      shortcut: ["⌘↵", "S"],
      detail: "Delivery mode",
      status: { label: "Session paused", tone: "warning" },
    }),
  entity: () =>
    h(EntityTooltipWidget, {
      title: "Full workspace title",
      subtitle: "Session",
      tone: "success",
      leading: h("span", null, "C"),
      trailing: "live",
      rows: [
        { label: "Project", value: "Matrix" },
        { label: "Model", value: "claude-opus-4-6", mono: true },
        { label: "Children", value: 12, mono: true },
      ],
      tags: h(TooltipTag, { tone: "info", children: "Account A" }),
      footer: "Open session",
      shortcut: "␣1",
    }),
  metric: () =>
    h(MetricTooltipWidget, {
      title: "Provider · Account",
      primary: "34%",
      primaryLabel: "remaining",
      primaryTone: "warning",
      meters: [
        { label: "5h", value: 34, tone: "warning", detail: "Resets in 2h14m" },
        { label: "Weekly", value: 72, valueLabel: "72 / 100", tone: "success" },
      ],
      rows: [{ label: "Workers", value: 5 }],
      footer: "Inspect",
      shortcut: "␣TU",
    }),
  diagnostic: () =>
    h(StatusDiagnosticWidget, {
      title: "Cannot connect",
      tone: "error",
      reason: "Check the network",
      node: "hawk",
      timing: "Retrying in 2 s",
      rows: [{ label: "Stage", value: "starting" }],
      snippet: "first\nsecond\nthird\nfourth",
    }),
  shortcuts: () =>
    h(ShortcutGroupWidget, {
      title: "Row actions",
      actions: [
        { label: "Move to", keys: "M" },
        { label: "Rename", keys: "R / I" },
      ],
      scope: "Focused row",
    }),
};

test("five standard widgets render in real light/dark themes with one semantic card vocabulary", () => {
  for (const mode of MODES) {
    const action = render(fixtures.action(), mode);
    assert.match(action, /data-ui-keycap=""/);
    assert.match(action, /Session paused/);
    assert.match(action, /var\(--cb-status-warning-(?:fg|bg)\)/);
    const entity = render(fixtures.entity(), mode);
    for (const value of [
      "Full workspace title",
      "claude-opus-4-6",
      "Account A",
      "Space 1",
      "Open session",
    ]) {
      assert.ok(entity.includes(value), value);
    }
    const metric = render(fixtures.metric(), mode);
    assert.equal((metric.match(/role="meter"/g) ?? []).length, 2);
    assert.match(metric, /aria-valuenow="34"/);
    assert.match(metric, /Resets in 2h14m/);
    assert.match(metric, /72 \/ 100/);
    const diagnostic = render(fixtures.diagnostic(), mode);
    assert.match(diagnostic, /<dt[^>]*>Reason<\/dt>/);
    assert.match(diagnostic, /Check the network/);
    assert.match(diagnostic, /hawk/);
    assert.match(diagnostic, /Retrying in 2 s/);
    assert.match(diagnostic, /-webkit-line-clamp:3/);
    const shortcuts = render(fixtures.shortcuts(), mode);
    assert.match(shortcuts, /aria-label="M"/);
    assert.match(shortcuts, /aria-label="R \/ I"/);
    for (const html of [action, entity, metric, diagnostic, shortcuts]) {
      assert.match(html, /data-ui-tooltip-card=""/);
      assert.match(html, /var\(--cb-text-primary\)/);
      assert.match(html, /data-ui-tooltip-section=""/);
    }
  }
});

test("composable primitive sections preserve semantic dividers, tabular values, and clamped preview", () => {
  for (const mode of MODES) {
    const html = render(
      h(TooltipCard, {
        children: [
          h(TooltipHeader, { key: "head", title: "Custom" }),
          h(TooltipSection, {
            key: "body",
            divider: true,
            children: [
              h(TooltipMetaRow, { key: "tags", children: h(TooltipTag, { children: "Tag" }) }),
              h(TooltipKvList, { key: "kv", rows: [{ label: "Count", value: 0, mono: true }] }),
              h(TooltipMeter, { key: "meter", label: "Capacity", value: 120, tone: "success" }),
              h(TooltipCodeBlock, { key: "code", code: "alpha\nbeta\ngamma", lines: 2 }),
            ],
          }),
          h(TooltipFooter, { key: "foot", children: "Footer", shortcut: "␣G" }),
        ],
      }),
      mode,
    );
    assert.match(html, /1px solid var\(--cb-border-subtle\)/);
    assert.match(html, /font-variant-numeric:tabular-nums/);
    assert.match(html, /<dt[^>]*>Count<\/dt>/);
    assert.match(html, /<dd[^>]*>0<\/dd>/);
    assert.match(html, /aria-valuenow="100"/);
    assert.match(html, /120%/);
    assert.match(html, /-webkit-line-clamp:2/);
    assert.match(html, /var\(--cb-surface-subtle\)/);
  }
});

// MUI does not mount a portal to an SSR node. This slot renders the actual
// Tooltip content/slot styling for unit assertions, without pretending to
// simulate pointer events or browser layout (TooltipBrowserChecks does that).
function InlinePopper({
  children,
}: {
  children: (args: { TransitionProps: { in: boolean } }) => ReactNode;
}) {
  return h("div", null, children({ TransitionProps: { in: true } }));
}
function InlineTransition({ children }: { children: ReactElement }) {
  return children;
}
const inlineSlots: TooltipProps["slots"] = { popper: InlinePopper, transition: InlineTransition };
const anchor = () => h("button", { type: "button", "aria-label": "Anchor" }, "Anchor");

test("HintTooltip compact and card contracts share a crisp surface, widget slot and v4 caps", () => {
  const compact = tooltipSurface("compact");
  const card = tooltipSurface("card");
  assert.equal(compact.backgroundColor, "var(--cb-surface-elevated)");
  assert.equal(compact.border, "1px solid var(--cb-border-default)");
  assert.equal(compact.boxShadow, "var(--cb-shadow-overlay)");
  assert.equal(compact.borderRadius, uiSize(6));
  assert.equal(compact.fontSize, UI_TYPE.xs);
  assert.equal(compact.padding, `${uiSize(4)} ${uiSize(8)}`);
  assert.equal(compact.maxWidth, uiSize(280));
  assert.equal(card.borderRadius, uiSize(8));
  assert.equal(card.padding, 0);
  assert.equal(card.maxWidth, uiSize(340));
  assert.deepEqual(TOOLTIP_VIEWPORT_PADDING, { top: 8, right: 8, bottom: 36, left: 8 });
  const modifiers = tooltipViewportModifiers({ ...TOOLTIP_VIEWPORT_PADDING, bottom: 56 });
  assert.deepEqual(
    modifiers.map(({ name }) => name),
    ["flip", "preventOverflow"],
  );
  for (const { options } of modifiers) {
    assert.deepEqual(options.padding, { top: 8, right: 8, bottom: 56, left: 8 });
    assert.equal(options.rootBoundary, "viewport");
  }
  assert.equal(
    tooltipLayerZIndex(1400),
    "calc(max(1400, var(--matrix-desktop-layer-top-z, 0)) + 1)",
  );

  for (const mode of MODES) {
    const plain = render(
      h(HintTooltip, {
        title: "Inspect",
        shortcut: "Mod+K",
        detail: "Legacy detail",
        slots: inlineSlots,
        children: anchor(),
      }),
      mode,
    );
    assert.match(plain, /data-ui-tooltip-density="compact"/);
    assert.match(plain, /Legacy detail/);
    assert.match(plain, /data-ui-keycap=""/);
    assert.match(plain, /var\(--cb-keycap-bg\)/);
    assert.match(plain, /var\(--cb-keycap-border\)/);
    const rich = render(
      h(HintTooltip, {
        title: "Legacy fallback",
        density: "card",
        widget: fixtures.entity(),
        slots: inlineSlots,
        children: anchor(),
      }),
      mode,
    );
    assert.match(rich, /data-ui-tooltip-density="card"/);
    assert.match(rich, /Full workspace title/);
    assert.doesNotMatch(rich, /Legacy fallback/);
    const scoped = render(
      h(HintTooltipContentOverride.Provider, {
        value: { title: "Name", detail: "Project", widget: fixtures.entity() },
        children: [
          h(HintTooltip, {
            title: "Name",
            detail: "Project",
            slots: inlineSlots,
            key: "name",
            children: anchor(),
          }),
          h(HintTooltip, {
            title: "Other",
            detail: "Project",
            slots: inlineSlots,
            key: "other",
            children: anchor(),
          }),
        ],
      }),
      mode,
    );
    assert.equal((scoped.match(/data-ui-tooltip-density="card"/g) ?? []).length, 1);
    assert.equal((scoped.match(/data-ui-tooltip-density="compact"/g) ?? []).length, 1);
  }
});

function layerFixture(layers = new DesktopFocusLayerStore(() => undefined)) {
  const document = new EventTarget();
  const window = new EventTarget();
  const events: string[] = [];
  let timer: (() => void) | undefined;
  const storm = new TooltipStorm({
    now: () => 0,
    schedule: (_delay, run) => {
      timer = run;
      return () => {
        timer = undefined;
      };
    },
  });
  const stop = watchLayerT({ document, window, layers, storm });
  const show = () => {
    assert.equal(
      storm.enter({
        id: "fixture",
        group: "toolbar",
        leaveDelay: 0,
        containsPointer: () => false,
        onShow: () => {},
        onDismiss: (event) => events.push(event.type),
      }),
      true,
    );
    timer?.();
  };
  show();
  return { document, window, layers, events, stop, storm };
}

test("Layer T auto-dismisses on keyboard, pointer, scroll, wheel, blur and lost leave; cleans observer", () => {
  for (const type of ["keydown", "pointerdown", "scroll", "wheel", "blur", "pointerover"]) {
    const f = layerFixture();
    assert.deepEqual(f.layers.snapshot(), [], "watching is not a focus layer");
    const event = type === "blur" ? f.window : f.document;
    event.dispatchEvent(new Event(type));
    assert.deepEqual(f.events, [type]);
    f.document.dispatchEvent(new Event("keydown"));
    f.layers.push({ id: "after-dismiss", kind: "popup", label: "Popup" });
    assert.deepEqual(f.events, [type], "only one dismissal");
    f.stop();
  }
  const unmounted = layerFixture();
  unmounted.stop();
  unmounted.layers.push({ id: "modal", kind: "modal", label: "Modal" });
  unmounted.document.dispatchEvent(new Event("scroll"));
  unmounted.window.dispatchEvent(new Event("blur"));
  assert.deepEqual(unmounted.events, []);
  unmounted.storm.release("fixture");
});

test("Layer T dismisses on any focus-stack membership change, not label patches", () => {
  const f = layerFixture();
  f.layers.push({ id: "popup", kind: "popup", label: "Popup" });
  assert.deepEqual(f.events, ["tooltip-focus-plane-change"]);
  f.stop();
  assert.deepEqual(
    f.layers.snapshot().map(({ id }) => id),
    ["popup"],
  );
  const second = layerFixture(f.layers);
  f.layers.update("popup", { label: "Renamed popup" });
  assert.deepEqual(second.events, []);
  f.layers.push({ id: "leader", kind: "leader", label: "Leader" });
  assert.deepEqual(second.events, ["tooltip-focus-plane-change"]);
  second.stop();
  const covered = layerFixture(f.layers);
  f.layers.remove("popup");
  assert.deepEqual(covered.events, ["tooltip-focus-plane-change"]);
  assert.deepEqual(
    f.layers.snapshot().map(({ id }) => id),
    ["leader"],
  );
  covered.stop();
});

const folder = { id: "f", name: "Carrack", project: "columbus", parent: null, position: 0 };
const folderRow: FolderRow = {
  kind: "folder",
  folder,
  depth: 0,
  expanded: true,
  sessionCount: 9,
  status: "busy",
  activity: { working: 2, attention: 0, live: 3 },
};
const folders: SessionFoldersValue = { folders: [folder], placement: {} };
const session: SessionMeta = {
  id: "session",
  title: "Full session title",
  status: "running",
  provider: "codex",
  cwd: "/isolated/session",
  workspace_name: "Matrix",
  workspace_source_path: "/projects/matrix",
  machine_id: "hawk",
};

test("folder/session entity showcase preserves full identity, zero counts and raw model", () => {
  const markup = render(h(FolderIdentityTooltip, { row: folderRow, folders }));
  for (const part of [
    "Carrack",
    "columbus",
    "Global › Carrack",
    "Sessions",
    "Active",
    "Attention",
    "Ready",
  ]) {
    assert.ok(markup.includes(part), part);
  }
  assert.match(markup, /<dd[^>]*>0<\/dd>/);
  const sessionMarkup = render(
    h(SessionIdentityTooltip, {
      session,
      model: "sol-6-2-max",
      account: "Pika",
      childCount: 3,
      shortcut: "␣2",
    }),
  );
  for (const part of [
    "Full session title",
    "Matrix",
    "/projects/matrix",
    "hawk",
    "sol-6-2-max",
    "Pika",
    "Linked sessions",
    "Space 2",
  ]) {
    assert.ok(sessionMarkup.includes(part), part);
  }
});

test("Line 2 metadata opens one useful entity with full route, source workspace and raw model", () => {
  const remote = {
    ...session,
    machine_id: "ovh",
    execution_binding: {
      schema: 1,
      phase: "ready",
      runtime: { machine_id: "ovh", cwd: session.cwd },
      environment: { protocol: 1, machine_id: "hawk" },
      workspace: { cwd: "/isolated/remote" },
    },
  };
  const markup = render(
    h(DesktopSessionMetadataTooltip, {
      session: remote,
      model: "gemini-4-neon-xhigh",
      account: {
        id: "husky",
        named: true,
        label: "Gemini · Husky",
        short: "Husky",
        available: true,
        description: "Account: Gemini · Husky",
      },
    }),
  );
  for (const fact of [
    "Session metadata",
    "Account",
    "Gemini · Husky",
    "Provider",
    "codex",
    "Machine route",
    "OVH → Hawk",
    "Workspace",
    "/projects/matrix",
    "Execution directory",
    "/isolated/remote",
    "gemini-4-neon-xhigh",
  ])
    assert.ok(markup.includes(fact), fact);
  assert.equal((markup.match(/data-ui-tooltip-card=""/g) ?? []).length, 1);
});

test("folder and child-fold metrics report live counts and structural totals without mixing states", () => {
  const folder = render(
    h(FolderActivityTooltip, {
      activity: { working: 3, attention: 5, live: 1 },
      total: 72,
    }),
  );
  for (const label of ["Folder activity", "Running", "Attention", "Ready", "Dormant", "63"])
    assert.ok(folder.includes(label), label);
  const fold = render(
    h(ChildFoldTooltip, {
      summary: { tasks: 72, forks: 2, active: 3, attention: 5 },
      label: "Expand 74 linked sessions",
    }),
  );
  for (const label of [
    "Running",
    "Attention",
    "Idle",
    "Workers",
    "Forks",
    "66",
    "Expand 74 linked sessions",
    'aria-label="za"',
  ])
    assert.ok(fold.includes(label), label);
});

test("folded Agents badges show running/attention and +history independently, with no inner hints", () => {
  const mixed = render(
    h(AgentsFoldedBadges, { counts: { running: 3, attention: 2, history: 56 } }),
  );
  for (const part of [
    'data-ui-micro-badge="warning" data-ui-micro-badge-id="attention"',
    'data-ui-micro-badge="accent" data-ui-micro-badge-id="running"',
    'data-ui-micro-badge="neutral" data-ui-micro-badge-id="history"',
    ">+56<",
  ])
    assert.ok(mixed.includes(part), part);
  assert.doesNotMatch(mixed, /data-ui-tooltip-group/);
  const idle = render(h(AgentsFoldedBadges, { counts: { running: 0, attention: 0, history: 59 } }));
  assert.match(idle, />59</);
  assert.doesNotMatch(idle, /\+59|data-ui-micro-badge="accent"|data-ui-micro-badge="warning"/);
});

test("folder Peek host registers only supported footer verbs, without a second shortcut group", () => {
  const markup = (canCreate: boolean) => render(h(DesktopSidebarFolderActions, {
    row: folderRow,
    canCreate,
    movePicking: false,
    onNew: () => {},
    onMenu: () => {},
    runCommand: () => {},
  }));
  assert.match(markup(true), /data-ui-context-dock-keys="A R M , X S gh"/);
  assert.match(markup(false), /data-ui-context-dock-keys="R M , X S gh"/);
  assert.doesNotMatch(markup(true), /data-ui-context-dock-action=|<kbd/);
});

test("Agents metric reports the whole flyout breakdown, even zero states", () => {
  const rows = ["running", "running", "needs", "done"].map(
    (section, i) =>
      ({
        key: String(i),
        title: `Agent ${i}`,
        detail: "",
        section,
        state: section,
        surface: { kind: "session", sessionId: String(i) },
      }) as StageAgent,
  );
  const html = render(
    h(AgentsSummaryTooltip, {
      rows,
      foldedCount: 2,
      foldedCounts: { running: 1, attention: 0, history: 1 },
    }),
  );
  for (const label of [
    "Running",
    "Attention",
    "Failed",
    "Completed",
    "Folded into Agents",
    "Folded running",
    "Folded attention",
    "Folded completed",
    "Open Agents",
  ]) {
    assert.ok(html.includes(label), label);
  }
  assert.match(html, /<dd[^>]*>2<\/dd>/);
  assert.match(html, /<dd[^>]*>0<\/dd>/);
  assert.doesNotMatch(html, /Space G/);
});

test("quota metric retains every window/reset and account behind responsive folds", () => {
  const accounts = [
    {
      id: "pika",
      accountName: "Pika",
      tooltipName: "OpenAI · Pika",
      groups: [
        {
          label: "",
          windows: [
            { windowLabel: "W", remaining: 94, resetIn: "1h" },
            { windowLabel: "5h", remaining: 8, resetIn: "42m" },
          ],
        },
      ],
    },
    { id: "husky", accountName: "Husky", tooltipName: "Gemini · Husky", balance: "$18.42" },
  ];
  const html = render(h(QuotaMetricContent, { accounts, shortcut: "␣TU" }));
  for (const label of [
    "OpenAI · Pika",
    "Gemini · Husky",
    "94% left",
    "8% left",
    "Resets in 1h",
    "Resets in 42m",
    "$18.42",
    "Space TU",
  ]) {
    assert.ok(html.includes(label), label);
  }
  assert.match(html, /var\(--cb-status-error-solid\)/);
  const theme = createMatrixTheme(resolvedTheme(themeForAppearance("dark")));
  assert.equal(theme.components?.MatrixQuotaStrip?.defaultProps?.tooltip, QuotaMetricTooltip);
  const themedStrip = render(h(QuotaStrip, { accounts, density: "compact" }));
  assert.match(themedStrip, /data-ui-quota-strip="compact"/);
  assert.doesNotMatch(themedStrip, /title="OpenAI · Pika/);
  // Explicit Mobile pill remains a single touch target without a rich portal.
  assert.doesNotMatch(render(h(QuotaStrip, { accounts, density: "pill" })), /data-ui-tooltip-card/);
});
