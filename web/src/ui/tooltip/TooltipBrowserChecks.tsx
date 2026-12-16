/** Real-browser fixture. No Controller, production account or network needed. */
import { Box, ButtonBase } from "@mui/material";
import { createRoot } from "react-dom/client";
import { flushSync } from "react-dom";
import { BrowserProductTheme } from "../../browserProductTheme";
import { HintTooltip } from "../../HintTooltip";
import { DesktopFolderIdentity } from "../../SessionRowTitle";
import { DesktopFolderActionsWithHint } from "../../sessions/SessionListRows";
import { sidebarPeekMode } from "../../sessions/sidebarPeek";
import {
  desktopStatusLineZIndex,
  getDesktopFocusLayerStack,
  pushDesktopFocusLayer,
  removeDesktopFocusLayer,
} from "../../desktop/desktopLayerFocusStore";
import { DesktopAgentsGroup } from "../../desktop/tiling/DesktopAgentsGroup";
import { DesktopStageContext } from "../../desktop/tiling/stageContext";
import { AgentsGroupContext } from "../../desktop/tiling/agentsContext";
import type { StageAgent } from "../../desktop/tiling/agentsModel";
import type { DesktopStageController } from "../../desktop/tiling/useDesktopStageController";
import type { AgentsGroupController } from "../../desktop/tiling/useAgentsGroupController";
import { createTilingState } from "../../desktop/stage/tilingStore";
import type { FolderRow } from "../../sessionTree";
import { Keycap } from "../primitives/Keycap";
import { QuotaStrip } from "../workbench/QuotaStrip";
import { EntityTooltipWidget } from "./TooltipWidgets";
import { tokenVar } from "../themes/variables";
import { TOOLTIP_COOLDOWN_MS } from "./tooltipStorm";

function requireCheck(condition: unknown, message: string): asserts condition {
  if (!condition) throw new Error(message);
}

const sleep = (ms: number) => new Promise<void>((resolve) => setTimeout(resolve, ms));

async function until<T>(read: () => T | null | undefined, message: string): Promise<T> {
  const deadline = performance.now() + 2500;
  do {
    const value = read();
    if (value != null) return value;
    await sleep(16);
  } while (performance.now() < deadline);
  throw new Error(message);
}

function tip() {
  return document.querySelector<HTMLElement>("[data-ui-layer-t][data-ui-tooltip-density]");
}

async function shown(text: string): Promise<HTMLElement> {
  return until(
    () => {
      const el = tip();
      return el?.textContent?.includes(text) ? el : undefined;
    },
    `tooltip did not show ${text}: ${tip()?.textContent ?? "(none)"}`,
  );
}

async function closed() {
  await until(() => (tip() === null ? true : undefined), "a Layer T hint stuck open");
}

function element(selector: string): HTMLElement {
  const el = document.querySelector<HTMLElement>(selector);
  requireCheck(el, `missing ${selector}`);
  return el;
}

function enter(el: HTMLElement, from = element("#tooltip-fixture-outside")) {
  el.dispatchEvent(
    new PointerEvent("pointerover", { bubbles: true, pointerType: "mouse", relatedTarget: from }),
  );
  el.dispatchEvent(new MouseEvent("mouseover", { bubbles: true, relatedTarget: from }));
}

function leave(el: HTMLElement, to = element("#tooltip-fixture-outside")) {
  el.dispatchEvent(new MouseEvent("mouseout", { bubbles: true, relatedTarget: to }));
  to.dispatchEvent(
    new PointerEvent("pointerover", { bubbles: true, pointerType: "mouse", relatedTarget: el }),
  );
}

const folder: FolderRow = {
  kind: "folder",
  folder: { id: "folder", name: "Carrack", project: "columbus", parent: null, position: 0 },
  status: "busy",
  depth: 0,
  expanded: true,
  sessionCount: 8,
  activity: { working: 2, attention: 1, live: 3 },
};

const agents = ["running", "running", "needs", "done"].map(
  (section, i) =>
    ({
      key: `agent-${i}`,
      title: `Agent ${i}`,
      detail: "",
      section,
      state: section,
      surface: { kind: "session", sessionId: `agent-${i}` },
    }) as StageAgent,
);

const quotaAccounts = [
  {
    id: "pika",
    accountName: "Pika",
    tooltipName: "OpenAI · Pika",
    groups: [
      {
        label: "",
        windows: [
          { windowLabel: "Weekly", remaining: 94, resetIn: "1h" },
          { windowLabel: "5h", remaining: 8, resetIn: "42m" },
        ],
      },
    ],
  },
  {
    id: "husky",
    accountName: "Husky",
    tooltipName: "Gemini · Husky",
    summary: { windowLabel: "W", remaining: 50, resetIn: "3d1h" },
  },
];

function Fixtures({
  closeControlled,
  suppressed,
  controlled,
}: {
  closeControlled: () => void;
  suppressed: boolean;
  controlled: boolean;
}) {
  return (
    <BrowserProductTheme>
      <Box sx={{ display: "grid", gap: "20px", justifyItems: "start", p: 4 }}>
        <button id="tooltip-fixture-outside" type="button">
          Outside
        </button>
        <HintTooltip
          title="Inspect actions"
          shortcut="Mod+K"
          detail="Action detail"
          suppressed={suppressed}
        >
          <ButtonBase id="tooltip-fixture-compact">
            Compact anchor <span id="tooltip-fixture-nested">nested</span>
          </ButtonBase>
        </HintTooltip>
        <Keycap keys="␣G" sx={{}} />
        <HintTooltip
          title="Full card"
          density="card"
          interactive
          widget={
            <EntityTooltipWidget
              title="Full card title"
              rows={[{ label: "Model", value: "claude-opus-4-6", mono: true }]}
            />
          }
        >
          <ButtonBase id="tooltip-fixture-card">Card anchor</ButtonBase>
        </HintTooltip>
        {controlled && (
          <HintTooltip
            open
            title="Externally controlled"
            onClose={closeControlled}
            disableFocusListener
            disableHoverListener
            disableTouchListener
            slotProps={{ popper: { anchorEl: () => element("#tooltip-fixture-outside") } }}
          >
            <span style={{ display: "none" }} />
          </HintTooltip>
        )}
        <Box
          id="tooltip-fixture-folder"
          data-desktop-item="fixture-folder"
          tabIndex={-1}
          sx={{
            display: "flex",
            alignItems: "center",
            containerType: "inline-size",
            containerName: "sidebar-folder",
            width: "280px",
            gap: "12px",
          }}
        >
          <DesktopFolderIdentity
            row={folder}
            folders={{ folders: [folder.folder], placement: {} }}
          />
          <DesktopFolderActionsWithHint
            row={folder}
            folders={{ folders: [folder.folder], placement: {} }}
            canCreate
            movePicking={false}
            onNew={() => {}}
            onMenu={() => {}}
            runCommand={() => {}}
          />
        </Box>
        <DesktopStageContext.Provider
          value={{ state: createTilingState(), agentsPane: null } as DesktopStageController}
        >
          <AgentsGroupContext.Provider
            value={{ rows: agents, all: agents } as AgentsGroupController}
          >
            <DesktopAgentsGroup paneId={1} />
          </AgentsGroupContext.Provider>
        </DesktopStageContext.Provider>
      </Box>
      <Box
        component="footer"
        data-desktop-status-line=""
        sx={{
          position: "fixed",
          bottom: 0,
          left: 0,
          right: 0,
          height: "48px",
          display: "flex",
          justifyContent: "flex-end",
          alignItems: "center",
          bgcolor: tokenVar("surface.canvas"),
          zIndex: (theme) => desktopStatusLineZIndex(theme.zIndex.snackbar),
        }}
      >
        <QuotaStrip density="compact" accounts={quotaAccounts} />
      </Box>
    </BrowserProductTheme>
  );
}

async function verifyCompact(compact: HTMLElement) {
  compact.focus();
  enter(compact);
  await sleep(200);
  requireCheck(!tip(), "default compact hint opened too early");
  const el = await shown("Inspect actions");
  const style = getComputedStyle(el);
  requireCheck(el.dataset.uiTooltipDensity === "compact", "wrong density");
  requireCheck(
    style.borderTopWidth === "1px" && Math.abs(parseFloat(style.borderRadius) - 6) < 0.1,
    "compact border/radius",
  );
  requireCheck(
    Math.abs(parseFloat(style.paddingTop) - 4) < 0.1 &&
      Math.abs(parseFloat(style.paddingRight) - 8) < 0.1,
    "compact padding",
  );
  const keycap = el.querySelector("kbd");
  requireCheck(
    keycap && Math.abs(parseFloat(getComputedStyle(keycap).borderRadius) - 4) < 0.1,
    "v4 keycap",
  );
  const expectedColorProbe = document.createElement("span");
  expectedColorProbe.style.backgroundColor = tokenVar("surface.elevated");
  document.body.append(expectedColorProbe);
  const expectedColor = getComputedStyle(expectedColorProbe).backgroundColor;
  expectedColorProbe.remove();
  requireCheck(style.backgroundColor === expectedColor, "tooltip surface not semantic");
  requireCheck(
    getComputedStyle(el.closest("[role=tooltip]")!).pointerEvents === "none",
    "compact hint intercepts clicks",
  );
  requireCheck(
    document.activeElement === compact && getDesktopFocusLayerStack().length === 0,
    "a tooltip stole focus",
  );
  const event = new KeyboardEvent("keydown", { key: "j", bubbles: true, cancelable: true });
  compact.dispatchEvent(event);
  await closed();
  requireCheck(
    !event.defaultPrevented && document.activeElement === compact,
    "Layer T consumed a key",
  );
  // Moving among the same anchor's descendants must not resurrect the hint.
  enter(element("#tooltip-fixture-nested"), compact);
  await sleep(600);
  requireCheck(!tip(), "dismissed hover re-opened inside its anchor");
  leave(compact);
}

async function verifyDismissal(compact: HTMLElement) {
  enter(compact);
  await shown("Inspect actions");
  pushDesktopFocusLayer({ id: "fixture-popup", kind: "popup", label: "Popup" });
  await closed();
  requireCheck(getDesktopFocusLayerStack().length === 1, "tooltip added a focus layer");
  removeDesktopFocusLayer("fixture-popup");
  leave(compact);
  await sleep(TOOLTIP_COOLDOWN_MS);

  enter(compact);
  await sleep(30);
  compact.dispatchEvent(new PointerEvent("pointerdown", { bubbles: true }));
  await sleep(650);
  requireCheck(!tip(), "a pending hint opened after pointerdown");
  leave(compact);
  for (const event of [new Event("scroll"), new Event("blur")]) {
    enter(compact);
    await shown("Inspect actions");
    (event.type === "scroll" ? element("#tooltip-fixture-outside") : window).dispatchEvent(event);
    await closed();
    leave(compact);
    await sleep(TOOLTIP_COOLDOWN_MS);
  }
}

async function verifyInteractive() {
  const cardAnchor = element("#tooltip-fixture-card");
  enter(cardAnchor);
  const card = await shown("Full card title");
  requireCheck(card.dataset.uiTooltipDensity === "card", "rich density");
  const style = getComputedStyle(card);
  requireCheck(
    style.paddingTop === "0px" && Math.abs(parseFloat(style.borderRadius) - 8) < 0.1,
    "card radius/padding",
  );
  leave(cardAnchor, card);
  enter(card, cardAnchor);
  await sleep(350);
  requireCheck(tip() === card, "interactive card could not be hovered");
  card.dispatchEvent(new PointerEvent("pointerdown", { bubbles: true }));
  card.dispatchEvent(new Event("scroll"));
  await closed();
  await sleep(TOOLTIP_COOLDOWN_MS);
}

async function verifyFolderPeek() {
  const folderRow = element("#tooltip-fixture-folder");
  enter(folderRow);
  const hint = await until(
    () => folderRow.querySelector<HTMLElement>("[data-sidebar-peek-toggle]"),
    "folder gh hint did not appear",
  );
  requireCheck(!tip() && !document.querySelector("[data-sidebar-peek-card]"), "early independent or expanded tooltip");
  await sleep(1500);
  requireCheck(!tip() && !document.querySelector("[data-sidebar-peek-card]"), "folder hover expanded Peek");
  flushSync(() => hint.click());
  const joined = await until(
    () => document.querySelector<HTMLElement>("[data-sidebar-peek-card][data-sidebar-peek-placement]"),
    "folder toggle did not open the card",
  );
  requireCheck(folderRow.contains(hint), "expansion replaced the row hint");
  requireCheck(
    joined.textContent?.includes("Global › Carrack") &&
      joined.textContent?.includes("Attention") &&
      joined.querySelector('[data-sidebar-peek-footer] kbd[aria-label="M"]'),
    "joined folder identity and action footer",
  );
  const action = joined.querySelector<HTMLElement>('[data-ui-context-dock-action="S"]')!;
  requireCheck(!action.hasAttribute("title"), "duplicate native action title");
  leave(folderRow, action);
  enter(action, folderRow);
  await sleep(100);
  requireCheck(
    document.querySelector("[data-sidebar-peek-card]") === joined && !tip(),
    "joined footer broke ownership",
  );
  leave(action);
  await sleep(1500);
  requireCheck(
    document.querySelector("[data-sidebar-peek-card]") === joined && document.activeElement === folderRow,
    "leaving the folder card moved or closed the cursor-owned Peek",
  );
  flushSync(() => hint.click());
  await until(
    () => (!document.querySelector("[data-sidebar-peek-card]") ? true : undefined),
    "folder toggle did not collapse the card",
  );
  element("#tooltip-fixture-outside").focus();
}

async function verifyShowcases() {
  const previous = sidebarPeekMode.get();
  sidebarPeekMode.set(false);
  try {
    await verifyFolderPeek();
  } finally {
    sidebarPeekMode.set(previous);
  }

  const trigger = element('button[aria-label$="(␣G)"]');
  enter(trigger);
  const summary = await shown("Completed");
  requireCheck(
    summary.textContent?.includes("Attention") &&
      summary.textContent?.includes("Folded into Agents"),
    "agents metric facts",
  );
  leave(trigger);
  await closed();

  const quota = element('[data-ui-quota-strip="compact"]');
  const before = quota.getBoundingClientRect();
  enter(quota);
  const metric = await shown("OpenAI · Pika");
  requireCheck(
    metric.querySelectorAll('[role="meter"]').length === 3 &&
      metric.textContent?.includes("Resets in 42m"),
    "quota meters/reset",
  );
  requireCheck(metric.textContent?.includes("Gemini · Husky"), "folded account missing");
  await sleep(150);
  const footer = element("[data-desktop-status-line]");
  const rect = metric.getBoundingClientRect();
  requireCheck(
    rect.bottom <= footer.getBoundingClientRect().top - 7.5,
    `quota hint overlaps status bar: ${rect.bottom}`,
  );
  requireCheck(
    rect.top >= 7.5 && rect.left >= 7.5 && rect.right <= window.innerWidth - 7.5,
    "quota hint clips viewport",
  );
  requireCheck(
    Number(getComputedStyle(metric.closest("[role=tooltip]")!).zIndex) <
      Number(getComputedStyle(footer).zIndex),
    "tooltip paints over Status Bar",
  );
  requireCheck(before.width === quota.getBoundingClientRect().width, "quota hint caused reflow");
  return metric;
}

/** Headless browsers may expose pointer:none even with a Desktop viewport.
 * Emulate only pointer capability, not theme rules or component styles. */
function desktopPointer() {
  const original = window.matchMedia.bind(window);
  window.matchMedia = (query) => {
    const result = original(query);
    if (!query.includes("(hover: hover)") && !query.includes("(pointer: fine)")) return result;
    return {
      matches: true,
      media: query,
      onchange: null,
      addListener() {},
      removeListener() {},
      addEventListener() {},
      removeEventListener() {},
      dispatchEvent: () => true,
    };
  };
}

/** Mount in an anonymous isolated browser and return small receipts. */
export async function runTooltipBrowserChecks() {
  desktopPointer();
  const host = document.createElement("div");
  document.body.append(host);
  document.documentElement.style.setProperty("--cowboy-ui-unit", "10.4px");
  document.documentElement.style.setProperty("--matrix-desktop-status-clearance", "48px");
  const root = createRoot(host);
  let suppressed = false;
  let controlled = false;
  let closeCount = 0;
  const paint = () =>
    flushSync(() =>
      root.render(
        <Fixtures
          suppressed={suppressed}
          controlled={controlled}
          closeControlled={() => {
            closeCount++;
          }}
        />,
      ),
    );
  paint();
  const compact = element("#tooltip-fixture-compact");
  await verifyCompact(compact);
  await verifyDismissal(compact);
  await verifyInteractive();
  enter(compact);
  await shown("Inspect actions");
  suppressed = true;
  paint();
  await closed();
  suppressed = false;
  paint();
  await sleep(600);
  requireCheck(!tip(), "unsuppressed hint resurrected without fresh entry");
  leave(compact);

  controlled = true;
  paint();
  await shown("Externally controlled");
  document.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true }));
  await closed();
  requireCheck(closeCount === 1, "controlled hint did not notify its owner once");
  controlled = false;
  paint();
  await sleep(TOOLTIP_COOLDOWN_MS);
  await verifyShowcases();
  // Leave the quota card mounted for an optional screenshot.
  return [
    "compact",
    "ephemeral",
    "interactive",
    "suppressed",
    "controlled",
    "folder",
    "actions",
    "agents",
    "quota",
    "viewport",
  ];
}
