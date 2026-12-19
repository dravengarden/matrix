import { useLayoutEffect, useState } from "react";
import { Box } from "@mui/material";
import { expect, userEvent, within } from "storybook/test";
import preview from "../../../.storybook/preview";
import { DesktopPromptTargetMenu } from "@cowboy/web/desktop/tiling/DesktopStageMenus";
import { DesktopStageContext } from "@cowboy/web/desktop/tiling/stageContext";
import type { DesktopStageController } from "@cowboy/web/desktop/tiling/useDesktopStageController";
import type { PromptTarget } from "@cowboy/web/desktop/stage/promptTargetStore";
import type { SessionMeta } from "@cowboy/web/protocol";
import { installDesktopLiveCatalog } from "../../runtime/mockMatrixServer";

const main: SessionMeta = {
  id: "main",
  title: "Desktop workbench",
  provider: "codex",
  cwd: "/",
  status: "running",
};
const sessions = new Map<string, SessionMeta>([
  ["main", main],
  [
    "layout",
    {
      ...main,
      id: "layout",
      title:
        "Align the layout picker with the other desktop toolbar controls when the window is narrow",
    },
  ],
  ["tabs", { ...main, id: "tabs", provider: "claude-code", title: "Restore pinned tabs" }],
  [
    "focus",
    {
      ...main,
      id: "focus",
      title:
        "Verify keyboard focus and restore the selected session after switching between workspaces in a split pane",
    },
  ],
]);

function PromptTargetDemo({ split = false }: { split?: boolean }) {
  useLayoutEffect(installDesktopLiveCatalog, []);
  const targets = Array.from(
    sessions.keys(),
    (sessionId, index): PromptTarget => ({
      sessionId,
      paneId: split && index > 1 ? 2 : 1,
    }),
  );
  const [menu, setMenu] = useState<DesktopStageController["menu"]>("target");
  const [target, select] = useState(targets[0]);
  const [pinned, setPinned] = useState(false);
  const stage = {
    root: main,
    sessions,
    menu,
    setMenu,
    prompt: {
      targets,
      state: { target, pinned },
      select,
      togglePin: () => setPinned((previous) => !previous),
    },
  } as unknown as DesktopStageController;
  return (
    <DesktopStageContext.Provider value={stage}>
      <Box sx={{ p: 3, display: "flex" }}>
        <DesktopPromptTargetMenu />
      </Box>
    </DesktopStageContext.Provider>
  );
}

const meta = preview.meta({
  title: "Matrix/Desktop/Prompt Target",
  component: PromptTargetDemo,
  parameters: { appleDevice: { defaults: { device: "desktop" } } },
});

export const SinglePane = meta.story({
  play: async ({ canvasElement }) => {
    const menu = await within(canvasElement.ownerDocument.body).findByRole("menu", {
      name: "Prompt target",
    });
    await userEvent.keyboard("{ArrowDown}{ArrowDown}{ArrowDown}");
    const rows = within(menu).getAllByRole("menuitemradio");
    await expect(rows[0]).toHaveAttribute("aria-checked", "true");
    await expect(rows[3]).toHaveAttribute("data-choice-menu-cursor");
    await expect(rows[3]).toHaveAttribute("title", sessions.get("focus")!.title);
    await expect(rows[3]).toHaveAccessibleName(`${sessions.get("focus")!.title} Pane 1 · codex 4`);
    await expect(rows.map((row) => row.offsetHeight)).toEqual(Array(4).fill(rows[0]!.offsetHeight));
  },
});

export const SplitPanes = meta.story({ args: { split: true } });
