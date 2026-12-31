import { useLayoutEffect, useState } from "react";
import { Box } from "@mui/material";
import { userEvent, within } from "@construct/react/testing";
import { check } from "../../runtime/check";
import preview from "../../../.construct/preview";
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
});

export const SinglePane = meta.story({
  play: async ({ canvasElement }) => {
    const menu = await within(canvasElement.ownerDocument.body).findByRole("menu", {
      name: "Prompt target",
    });
    await userEvent.keyboard("{ArrowDown}{ArrowDown}{ArrowDown}");
    const rows = within(menu).getAllByRole("menuitemradio");
    const { title } = sessions.get("focus")!;
    check(rows.length === 4, `${rows.length} rows instead of 4`);
    check(rows[0]?.getAttribute("aria-checked") === "true", "the first row is not checked");
    check(rows[3]?.hasAttribute("data-choice-menu-cursor"), "the cursor is not on the last row");
    check(rows[3]?.title === title, "the last row has no title");
    within(menu).getByRole("menuitemradio", { name: `${title} Pane 1 · codex 4` });
    check(rows.every((row) => row.offsetHeight === rows[0]?.offsetHeight), "the rows differ in height");
  },
});

export const SplitPanes = meta.story({ args: { split: true } });
