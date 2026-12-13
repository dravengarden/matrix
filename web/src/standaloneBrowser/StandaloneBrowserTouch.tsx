import { Box, Typography } from "@mui/material";
import { useReducer, type ComponentType } from "react";
import { standaloneBrowserEndpoint } from "../machineBrowser/api";
import {
  INITIAL_BROWSER_MODEL,
  reduceBrowser,
  type BrowserModel,
} from "../machineBrowser/browserModel";
import { useRemoteClipboard } from "../machineBrowser/MachineBrowserClipboard";
import { useDevicePaste } from "../machineBrowser/MachineBrowserPaste";
import { BrowserMenu, MobileBrowserToolbar } from "../machineBrowser/MachineBrowserToolbar";
import type { MachineBrowserViewerProps } from "../machineBrowser/MachineBrowserViewer";
import { clipboardMenuItems, useBrowserChrome } from "../machineBrowser/useBrowserChrome";
import type { ViewerCallbacks } from "../machineBrowser/useViewerSession";

/** Keyed by browser and attachment. The shared chrome sees only the standalone
 * target and clips, never an account read, identity or lifecycle commands. */
export function StandaloneBrowserTouch({
  id,
  label,
  machine,
  viewer,
  touch,
  Viewer,
  onHibernate,
  onClose,
  ...callbacks
}: Omit<ViewerCallbacks, "onRemoteClipboard"> & {
  id: string;
  label: string;
  machine?: string;
  viewer: NonNullable<BrowserModel["viewer"]>;
  touch: boolean;
  Viewer: ComponentType<MachineBrowserViewerProps>;
  onHibernate: () => void;
  onClose: () => void;
}) {
  const { ui, paste, clipboard, items, onRemoteClipboard } = useStandaloneChrome(id, viewer);
  return (
    <Box sx={{ flex: 1, minHeight: 0, minWidth: 0, display: "flex", flexDirection: "column" }}>
      <Box sx={{ flex: 1, minHeight: 0, display: "flex", position: "relative" }}>
        <Viewer
          {...callbacks}
          account={id}
          endpoint={standaloneBrowserEndpoint(id)}
          target={viewer.target}
          takeover={viewer.takeover}
          touch={touch}
          onControls={ui.setPublished}
          onKeyboard={ui.setKeyboardOpen}
          onRemoteClipboard={onRemoteClipboard}
        />
        {clipboard.prompt}
      </Box>
      <MobileBrowserToolbar
        chrome={{ ...ui.chrome, keyboard: ui.chrome.keyboard && touch }}
        keyboardOpen={ui.keyboardOpen}
        identity={
          <Typography
            noWrap
            component="div"
            align="center"
            variant="caption"
            color="text.secondary"
          >
            {label} · {machine ?? viewer.target.machine_id}
          </Typography>
        }
        onChord={(chord) => ui.controls?.chord(chord)}
        onKeyboard={() => ui.controls?.toggleKeyboard()}
        onClose={onClose}
        menu={
          <BrowserMenu
            touch
            upward
            items={[{ key: "hibernate", label: "Hibernate", onSelect: onHibernate }, ...items]}
          />
        }
      />
      {paste.dialog}
      {clipboard.dialog}
    </Box>
  );
}

export function useStandaloneChrome(id: string, viewer: BrowserModel["viewer"]) {
  const [clips, dispatch] = useReducer(reduceBrowser, INITIAL_BROWSER_MODEL);
  const model = { ...clips, viewer };
  const ui = useBrowserChrome(id, model);
  const paste = useDevicePaste(ui.controls);
  const clipboard = useRemoteClipboard(model, dispatch);
  const items = clipboardMenuItems(
    model.clips?.items.length ?? 0,
    ui.chrome.paste,
    paste.start,
    clipboard.openSheet,
  );
  const onRemoteClipboard = (text: string) =>
    dispatch({ type: "remote_clipboard", text, now: Date.now() });
  return { ui, paste, clipboard, items, onRemoteClipboard };
}
