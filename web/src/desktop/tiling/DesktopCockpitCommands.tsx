import { DesktopCommandPalette } from "../commands/DesktopCommandPalette";
import { DesktopHintLayer } from "../commands/DesktopHintLayer";
import { DesktopSpatialHintOverlay } from "../commands/DesktopSpatialHintOverlay";
import { DesktopRecentDialog } from "../commands/DesktopRecentDialog";
import { DesktopLeaderMenu } from "../commands/DesktopLeaderMenu";
import { DesktopShortcutsDialog } from "../commands/DesktopShortcutsDialog";
import type { ReactNode } from "react";
import { Box } from "@mui/material";
import { useCockpitCommands, type CockpitCommandOptions } from "./useCockpitCommands";

/** Production host. The same registry/leader/palette as the existing shell;
 * replace its scene-specific actions before registering them, never install
 * a competing command owner. */
export function DesktopCockpitCommands({
  children,
  ...options
}: CockpitCommandOptions & { children: ReactNode }) {
  const ctrl = useCockpitCommands(options);
  return (
    <Box {...ctrl.steps} sx={{ display: "contents" }}>
      <DesktopSpatialHintOverlay command={ctrl.spatialHintCommand} />
      {children}
      <DesktopLeaderMenu />
      <DesktopHintLayer />
      <DesktopShortcutsDialog
        open={ctrl.shortcutsOpen}
        onClose={() => ctrl.setShortcutsOpen(false)}
      />
      <DesktopRecentDialog
        open={ctrl.recentOpen}
        items={options.recent}
        onClose={() => ctrl.setRecentOpen(false)}
        onOpen={ctrl.pick}
      />
      <DesktopRecentDialog
        switcher
        open={ctrl.switcher !== null}
        items={ctrl.switcher?.items ?? []}
        initial={ctrl.switcher?.initial ?? 0}
        onClose={ctrl.closeSwitcher}
        onOpen={ctrl.pick}
      />
      {ctrl.paletteScope !== null && (
        <DesktopCommandPalette
          initialScope={ctrl.paletteScope}
          onOpenItem={ctrl.pick}
          onClose={() => ctrl.setPaletteScope(null)}
        />
      )}
    </Box>
  );
}
