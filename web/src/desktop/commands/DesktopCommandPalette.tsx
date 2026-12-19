import { Box } from "@mui/material";
import { useCallback, useRef } from "react";
import { createPortal } from "react-dom";
import { CompactFuzzyPicker, type CompactPickerMode } from "../../ui/workbench/FuzzyPickerCompact";
import { rememberUse } from "../../ui/workbench/fuzzyPickerSearch";
import type { InputPickerHint } from "../../ui/workbench/InputPickerChrome";
import { ModalLayer } from "../../ui/workbench/Overlay";
import { isBrowserChord } from "./desktopKeyOwnership";
import type { DesktopPaletteItem } from "./desktopPaletteItems";
import { DesktopPalettePreview, paletteRowColumns, PaletteHint } from "./DesktopPalettePreview";
import { desktopImeOwnsKey, shortcutKey } from "./imeShortcut";
import {
  consumeInputPickerKey,
  inputPickerMotionDelta,
  inputPickerMotionKey,
} from "./inputPickerNavigation";
import { PALETTE_SCOPES } from "./paletteResults";
import { useDesktopPaletteItems } from "./useDesktopPaletteItems";
import { paletteBranch, usePaletteBranches } from "./usePalettePreview";
import { usePaletteNavigation, type PaletteControls } from "./usePaletteNavigation";

function handlePaletteKeyDown(
  event: React.KeyboardEvent<HTMLDivElement>,
  controls: PaletteControls,
): void {
  if (event.defaultPrevented) return;
  const native = event.nativeEvent;
  if (desktopImeOwnsKey(native)) {
    event.stopPropagation();
    return;
  }
  const key = shortcutKey(native);
  if (key === null) return;
  const consume = () => consumeInputPickerKey(event);
  const modified = event.ctrlKey || event.metaKey || event.altKey;
  const bare = !modified && !event.shiftKey;
  const ctrlNav = event.ctrlKey && !event.metaKey && !event.altKey && !event.shiftKey;
  if (controls.mode === "insert" && ctrlNav && key === "[" && !isBrowserChord(native)) {
    consume();
    if (!event.repeat) controls.normal();
    return;
  }
  const motion = inputPickerMotionKey(native);
  if (!motion && isBrowserChord(native)) return;
  if (bare && key === "Escape") {
    consume();
    if (event.repeat) return;
    controls.pendingG.current = 0;
    if (controls.mode === "labels") controls.cancelLabels();
    else controls.onClose(); // FOCUS.md launcher exception: one Esc closes from search.
    return;
  }
  // Label continuations are not list motions or command shortcuts.
  if (controls.mode === "labels" && !modified) {
    if (["Shift", "Control", "Alt", "Meta", "AltGraph"].includes(key)) return;
    consume();
    if (!event.repeat) controls.label(key);
    return;
  }
  // Retain the native macOS Ctrl+N/P aliases (Chrome owns them on other OSs).
  const fromSearch = controls.mode === "insert";
  const down = ctrlNav && (event.code === "KeyJ" || event.code === "KeyN");
  const up = ctrlNav && (event.code === "KeyK" || event.code === "KeyP");
  if (motion || (fromSearch && (down || up))) {
    consume();
    controls.pendingG.current = 0;
    if (controls.mode === "labels") controls.cancelLabels();
    if (motion === "h") {
      if (!event.repeat) {
        if (controls.query) controls.clearQuery();
        else controls.onClose();
      }
    } else if (motion === "l") {
      if (!event.repeat) controls.activate();
    } else if (down || up) controls.move(down ? 1 : -1);
    else if (motion) controls.move(inputPickerMotionDelta(motion, controls.halfPage()));
    return;
  }
  // Tab is a scope cycle, not a second focus grammar for the tab bar.
  if (!modified && key === "Tab") {
    consume();
    controls.pendingG.current = 0;
    controls.cycle(event.shiftKey ? -1 : 1);
    return;
  }
  if (key === "Enter" && !event.altKey && !event.shiftKey) {
    consume();
    if (!event.repeat) controls.activate();
    return;
  }
  if (modified) return;
  if (key === "ArrowDown" || key === "ArrowUp") {
    consume();
    controls.move(key === "ArrowDown" ? 1 : -1);
    return;
  }
  if (controls.mode !== "normal") return;
  if (["Shift", "Control", "Alt", "Meta", "AltGraph"].includes(key)) return;
  const gArmed = controls.pendingG.current > 0 && Date.now() - controls.pendingG.current < 1000;
  controls.pendingG.current = 0;
  if (gArmed) {
    consume();
    if (key === "g" && !event.repeat) controls.end(false);
    return;
  }
  if (bare && key === "g") {
    consume();
    if (!event.repeat) controls.pendingG.current = Date.now();
  } else if (key === "G") {
    consume();
    controls.end(true);
  } else if (key === "j" || key === "k") {
    consume();
    controls.move(key === "j" ? 1 : -1);
  } else if (bare && key === "h") {
    consume();
    if (!event.repeat) controls.onClose();
  } else if (bare && key === "l") {
    consume();
    if (!event.repeat) controls.activate();
  } else if (bare && (key === "/" || key === "i" || key === "a")) {
    consume();
    if (!event.repeat) controls.insert();
  } else if (bare && key === "'") {
    consume();
    if (!event.repeat) controls.armLabels();
  } else if (bare && /^[1-5]$/.test(key)) {
    consume();
    if (!event.repeat) controls.scope(Number(key) - 1);
  }
}

function paletteHints(mode: CompactPickerMode, query: string): InputPickerHint[] {
  if (mode === "labels") return [{ keys: "Esc", label: "Cancel labels" }];
  return [
    { keys: mode === "insert" ? "⌃J/K" : "j/k", label: "Move" },
    { keys: "⌃D/U", label: "Half page" },
    { keys: "Tab", label: "Scope" },
    { keys: "⌃H", label: query ? "Clear" : "Close" },
    ...(mode === "normal" ? [{ keys: "h", label: "Close" }] : []),
    { keys: mode === "insert" ? "↵/⌃L" : "l/↵", label: "Run" },
    ...(mode === "insert"
      ? [{ keys: "⌃[", label: "Normal" }]
      : [
          { keys: "/", label: "Search" },
          { keys: "'", label: "Label rows" },
        ]),
  ];
}

const isItemAvailable = (item: DesktopPaletteItem): boolean => item.available;

/** Product controller for the shared compact fuzzy picker. The same source
 * and execution checks are used by all palette entry points including Recent,
 * explicit commands, and the session-switch fallback. */
export function DesktopCommandPalette({
  onClose,
  onOpenItem,
  initialScope = "all",
}: {
  onClose: () => void;
  onOpenItem?: ((key: string) => void) | undefined;
  initialScope?: "all" | "sessions";
}): React.JSX.Element {
  const { registry, items, openPinnedReview } = useDesktopPaletteItems(!!onOpenItem);
  const runDeps = useRef({ registry, items, openPinnedReview, onClose, onOpenItem });
  runDeps.current = { registry, items, openPinnedReview, onClose, onOpenItem };
  const run = useCallback((item: DesktopPaletteItem): void => {
    const deps = runDeps.current;
    if (!item.available || !deps.items.includes(item)) return;
    if (item.kind === "review") {
      rememberUse(item.id, Date.now());
      deps.onClose();
      void deps.openPinnedReview(item.pick);
    } else if (item.kind === "workspace") {
      rememberUse(item.id, Date.now());
      deps.onClose();
      deps.onOpenItem?.(item.key);
    } else if (
      deps.registry.list().find((command) => command.id === item.command.id) === item.command &&
      deps.registry.execute(item.command.id, { anyScope: true })
    ) {
      // Stale command identities never execute; registry rechecks availability.
      rememberUse(item.id, Date.now());
      deps.onClose();
    }
  }, []);
  const nav = usePaletteNavigation(items, initialScope, run, onClose);
  const branches = usePaletteBranches(nav.current?.session);
  const columns = useCallback(
    (item: DesktopPaletteItem) =>
      paletteRowColumns(
        item,
        nav.openedAt,
        item.session ? paletteBranch(branches, item.session) : undefined,
      ),
    [branches, nav.openedAt],
  );
  return createPortal(
    <Box
      data-desktop-palette=""
      sx={{ position: "fixed", inset: 0, zIndex: (theme) => theme.zIndex.modal + 1 }}
    >
      <ModalLayer onDismiss={onClose} closeOnEscape>
        <CompactFuzzyPicker
          state={nav.found}
          scopes={PALETTE_SCOPES}
          scope={nav.scope}
          query={nav.query}
          resetKey={nav.resetKey}
          mode={nav.mode}
          entries={nav.entries}
          activeIndex={nav.selected}
          total={items.length}
          labels={nav.labels}
          rootRef={nav.rootRef}
          inputRef={nav.inputRef}
          listRef={nav.listRef}
          hints={paletteHints(nav.mode, nav.query)}
          Hint={PaletteHint}
          available={isItemAvailable}
          columns={columns}
          renderPreview={(result) => (
            <DesktopPalettePreview
              result={result}
              now={nav.openedAt}
              branch={
                nav.current?.session ? paletteBranch(branches, nav.current.session) : undefined
              }
            />
          )}
          onKeyDown={(event) => handlePaletteKeyDown(event, nav.controls)}
          onQueryChange={nav.changeQuery}
          onScopeChange={nav.changeScope}
          onInputFocus={nav.inputFocus}
          onInputBlur={nav.inputBlur}
          onHover={nav.choose}
          onSelect={run}
          onClose={onClose}
          onScrollCancelLabels={nav.cancelLabelsOnScroll}
        />
      </ModalLayer>
    </Box>,
    document.body,
  );
}
