import {
  BedtimeOutlined,
  CloseRounded,
  ContentCopyOutlined,
  ContentPasteOutlined,
  LinkOffRounded,
  SaveOutlined,
  SyncRounded,
} from "@mui/icons-material";
import { Divider, IconButton, Stack, Tooltip } from "@mui/material";
import { type ComponentProps, type ReactNode, useLayoutEffect, useRef, useState } from "react";
import {
  BrowserNavigationButtons,
  BrowserMenu,
  type BrowserMenuItem,
  DESKTOP_TARGET,
} from "./MachineBrowserToolbar";

const ACTIONS = [
  ["paste", ContentPasteOutlined],
  ["copy", ContentCopyOutlined],
  ["snapshot", SaveOutlined],
  ["hibernate", BedtimeOutlined],
  ["detach", LinkOffRounded],
  ["refresh", SyncRounded],
  ["close", CloseRounded],
] as const;

const GAP = 4;
const DIVIDER = 1;

/** Width left after identity, navigation and any window controls. Count More
 * only if needed: the final action can take its place at the same width. */
export function splitBrowserActions(items: readonly BrowserMenuItem[], width: number) {
  const candidates = ACTIONS.flatMap(([key, Icon]) => {
    const item = items.find((entry) => entry.key === key && !entry.destructive);
    return item ? [{ item, Icon }] : [];
  });
  const slots = Math.floor((width - DIVIDER) / (DESKTOP_TARGET + GAP));
  const count = slots >= items.length ? items.length : Math.max(0, slots - 1);
  const inline = candidates.slice(0, count);
  const overflow = items.filter((entry) => !inline.some(({ item }) => item === entry));
  return { inline, overflow };
}

const NAV_WIDTH = 3 * (DESKTOP_TARGET + GAP);

export function DesktopBrowserActions({
  items = [],
  chrome,
  onChord,
  menu,
}: Omit<ComponentProps<typeof BrowserNavigationButtons>, "touch"> & {
  items?: readonly BrowserMenuItem[] | undefined;
  menu?: ReactNode;
}) {
  const slot = useRef<HTMLDivElement>(null);
  const [width, setWidth] = useState(0);
  useLayoutEffect(() => {
    const element = slot.current;
    if (!element) return;
    setWidth(element.getBoundingClientRect().width);
    const observer = new ResizeObserver(([entry]) => {
      if (entry) setWidth(entry.contentRect.width);
    });
    observer.observe(element);
    return () => observer.disconnect();
  }, []);
  const { inline, overflow } = splitBrowserActions(items, width - NAV_WIDTH);
  return (
    <Stack
      ref={slot}
      direction="row"
      alignItems="center"
      justifyContent="flex-end"
      sx={{ flex: "1 0 0px", minWidth: NAV_WIDTH + DESKTOP_TARGET, gap: `${GAP}px` }}
    >
      <BrowserNavigationButtons chrome={chrome} touch={false} onChord={onChord} />
      {menu}
      {inline.length > 0 && (
        <Divider orientation="vertical" sx={{ height: 20, borderRightWidth: DIVIDER }} />
      )}
      {inline.map(({ item, Icon }) => (
        <Tooltip key={item.key} title={item.label}>
          <span>
            <IconButton
              aria-label={item.label}
              disabled={item.disabled}
              onClick={() => item.onSelect()}
              sx={{ width: DESKTOP_TARGET, height: DESKTOP_TARGET }}
            >
              <Icon />
            </IconButton>
          </span>
        </Tooltip>
      ))}
      {overflow.length > 0 && <BrowserMenu items={overflow} touch={false} upward={false} />}
    </Stack>
  );
}
