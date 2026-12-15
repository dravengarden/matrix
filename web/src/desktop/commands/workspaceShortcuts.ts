import { isMac } from "../../platform";
import { matchesShortcut, parseShortcut } from "./shortcut";
import { workspaceCommandKey } from "./workspaceCommandKey";

/**
 * The workspace prefix deliberately follows each platform's browser-safe path.
 * Chrome leaves Command-K available on macOS, while Ctrl-K focuses Search on
 * Windows/Linux, so those platforms use Alt-K instead.
 */
export function desktopWorkspacePrefix(mac: boolean): "Mod+K" | "Alt+K" {
  return mac ? "Mod+K" : "Alt+K";
}

export const DESKTOP_WORKSPACE_PREFIX = desktopWorkspacePrefix(isMac);

/**
 * The leader (FOCUS.md "Leader"). Space arms it wherever Matrix owns the key
 * (Vim Normal, lists, readers, chrome); the platform prefix above arms the
 * same layer from Insert and native fields. Every continuation is drawn as
 * one keycap: the leader glyph plus its key.
 */
export const DESKTOP_LEADER_GLYPH = "␣";

/** Tab inside a leader path (`␣⇥`); paths are one character per stroke. */
export const DESKTOP_LEADER_TAB = "\t";

function leaderPathLabel(key: string): string {
  if (key === " ") return DESKTOP_LEADER_GLYPH;
  if (key === DESKTOP_LEADER_TAB || key.toLowerCase() === "tab") return "⇥";
  return key.toUpperCase();
}

/** `␣N`, `␣SZ`, `␣␣`, `␣⇥`: the leader glyph and the path in one keycap. */
export function desktopLeaderLabel(path: string): string {
  const keys = path.toLowerCase() === "tab" ? [path] : [...path];
  return `${DESKTOP_LEADER_GLYPH}${keys.map(leaderPathLabel).join("")}`;
}

/** which-key groups: `␣` + group key opens a layer of related commands. */
export const DESKTOP_LEADER_GROUPS: Readonly<Record<string, string>> = {
  // The Sessions sidebar: focus it (`␣SS`), fold its tree, file folders.
  s: "Sessions",
  a: "Answer",
  t: "Top bar",
  // Layout: cycle regions and resize splits.
  w: "Window",
  wl: "Layout",
  // Presentation toggles.
  u: "Interface",
  // The tab strip, on LazyVim's buffer keys.
  b: "Tabs",
  // Code Review's own actions; only while Review is shown, so `␣V` on its
  // own opens Review (docs/desktop-code-review.md).
  v: "Review",
};

/** The Tabs group (FOCUS.md "Tabs"): LazyVim's `<leader>b` buffer keys. */
export const DESKTOP_TAB_GROUP = "B";
export const DESKTOP_TAB_KEYS = {
  close: "D",
  closeOthers: "O",
  closeRight: "R",
  closeLeft: "L",
  closeAll: "A",
  pin: "P",
  keep: "K",
  reopen: "U",
  moveLeft: "<",
  moveRight: ">",
} as const;

/**
 * The open Draft's own actions (FOCUS.md "Draft document"). While a Draft is
 * the workspace item they take root keys directly, like the Composer's
 * insert actions in a session: no group detour, because nothing else on the
 * Draft page wants these letters, including `H` for recovery History.
 */
export const DESKTOP_DOCUMENT_KEYS = {
  // The cursor to the title, in Vim Normal when Vim is on (`␣R` mirrors
  // Session Rename and leaves `␣T` free for Top bar everywhere).
  title: "R",
  history: "H",
  export: "E",
  readableWidth: "UW",
} as const;

/** Root keys whose meaning belongs to the Draft surface. */
export const DESKTOP_DOCUMENT_COMMANDS: Readonly<Record<string, string>> = {
  // On a Draft page `␣R` is the title (matching Session Rename); `␣T` stays Top bar.
  r: "document.title",
  h: "document.history",
  e: "document.export",
};

/** Labels for Sessions → Jump (`␣SJ`): home row first, then the rest. */
export const DESKTOP_JUMP_LABELS = "asdfghjklqwertyuiopzxcvbnm";

/**
 * Leader paths: one character is a root key (`␣N`), two are a group and its
 * key (`␣MB`). Every slot, sequence and help row derives from these.
 */
export const DESKTOP_WORKSPACE_KEYS = {
  // LazyVim's <leader><leader>: global fuzzy search, not a row label layer.
  switchSession: " ",
  // Alt-Tab: back to the previous Session or Draft; `␣O` lists the rest.
  alternateSession: DESKTOP_LEADER_TAB,
  // Open recent, Vim's jump list (`Ctrl-O`): the last Sessions and Drafts.
  recentSessions: "O",
  // Undo history: every undoable change this device made in the last day.
  // LazyVim's `<leader>su`; `␣I` is the Prompt in Insert.
  undoHistory: "SU",
  // Step through the tab strip (Vim's `[b` / `]b`).
  previousTab: "[",
  nextTab: "]",
  pinTab: "P",
  // Rename the current Session (a Draft's name is its title, also `␣R`).
  rename: "R",
  commandPalette: "K",
  spatialHintJump: ";",
  // The Sessions group mirrors Top bar: the doubled key focuses the surface,
  // the rest act on its tree from any focus. `Z` is Vim's fold prefix.
  focusSessions: "SS",
  sessionsViewMenu: "SV",
  sessionsWorkspace: "S1",
  sessionsAutomations: "S2",
  sessionsTrash: "S3",
  sessionsJump: "SJ",
  sessionsFold: "SZ",
  sessionsNewFolder: "SN",
  sessionsOrganize: "SP",
  sessionsMove: "SM",
  sessionsReplaceOrFork: "SF",
  sessionsBranches: "SB",
  // `␣I` enters Prompt ready to type, as Vim's `i`. Compact and Clear
  // are Conversation/Prompt chords, not a leader group.
  btw: "?",
  insertPrompt: "I",
  focusTopbar: "T",
  focusConversation: "C",
  // `V` for View: `R` renames. Root `␣V` opens Review; once it is shown
  // `␣V` is the Review group and `␣VV` focuses it, as `␣SS`/`␣TT` do.
  review: "V",
  focusReview: "VV",
  // Review's classic (phone) layout, until the workbench covers it.
  focusPlan: "L",
  // Managed calls delegated to other Agents: `G` for aGents.
  focusCalls: "G",
  focusQueue: "Q",
  focusDrafts: "D",
  newSession: "N",
  // VS Code opens Extensions with Ctrl+Shift+X; the leader keeps the letter.
  extensions: "X",
  cycleRegion: "WW",
  resize: "WR",
  settings: ",",
  // Only while a Retry control is on screen (the server is unreachable).
  // Vim's `.` repeats the last action; here it repeats the connection.
  reconnect: ".",
  // Obsidian binds live-preview ↔ source to Mod+E, which Matrix cannot have:
  // Chrome owns it for the address bar and macOS apps for a common editor
  // action (chromeShortcutPolicy / macShortcutPolicy both reject it). The
  // workspace prefix is FOCUS.md's documented fallback, and it keeps the same
  // E mnemonic while working from Vim Insert, Normal and native inputs.
  toggleSourceMode: "UE",
  composerSlash: "/",
  // The legacy separate @ reference control remains pointer/palette-only.
  // The one file picker owns F; never show two live F keycaps.
  composerReference: "",
  composerAttach: "F",
  composerJumpFront: "J",
  composerMore: "M",
  // Window owns pane folding; zoom is a single root stroke.
  toggleSessions: "WS",
  togglePrompt: "WP",
  toggleConversation: "WC",
  toggleZoom: "Z",
  stageZen: "UZ",
  themePicker: "UT",
  promptTarget: "WT",
  paneSwap: "WM",
  paneDetach: "WD",
  paneClose: "WX",
  paneNew: "WN",
  panePlan: "WO",
  layout: "WL",
  runConfig: "TR",
  approval: "A",
  expandAllPanes: "WA",
} as const;

/**
 * Rich-text formatting uses direct chords, never the leader (FOCUS.md "Rich
 * text"), active only while an editor owns focus. Obsidian and Google Docs
 * conventions, filtered through the Chrome/macOS audits: Mod+K is the macOS
 * leader (and Chrome search elsewhere), so links take Mod+Shift+K; Mod+E is
 * Chrome's, so inline code takes Mod+Shift+E; Mod+Shift+H is Chrome Home on
 * macOS, so highlight stays in More and the palette. Undo/redo stay with the
 * editor (`u`/`Ctrl-R`, `Mod+Z`/`Mod+Shift+Z`).
 */
export const DESKTOP_COMPOSER_FORMAT_CHORDS: Readonly<Record<string, string>> = {
  bold: "Mod+B",
  italic: "Mod+I",
  strikethrough: "Mod+Shift+X",
  code: "Mod+Shift+E",
  link: "Mod+Shift+K",
  numberedList: "Mod+Shift+7",
  bulletList: "Mod+Shift+8",
  checklist: "Mod+Shift+9",
  heading1: "Mod+Alt+1",
  heading2: "Mod+Alt+2",
  heading3: "Mod+Alt+3",
};

/** The strokes of a leader path, for `DesktopCommand.sequence`. */
export function desktopLeaderSequence(path: string): string[] {
  return [
    DESKTOP_WORKSPACE_PREFIX,
    ...[...path].map((key) => (key === DESKTOP_LEADER_TAB ? "Tab" : key)),
  ];
}

export function desktopWorkspaceSequence(path: string): string {
  return desktopLeaderSequence(path).join(" → ");
}

export function desktopLeaderGroupSequence(group: string, key: string): string {
  return `${DESKTOP_WORKSPACE_PREFIX} → ${group} → ${key}`;
}

/** One source of truth for shortcut registration and every visible hint. */
/**
 * Leaves the Machine browser's remote frame for Matrix's chrome. While the
 * frame has focus every other key, Esc and browser shortcuts included,
 * belongs to the remote browser, so this chord must be one neither browsers
 * nor sites use: Command-Shift-Esc has no macOS meaning, while
 * Ctrl-Shift-Esc (Task Manager) and Alt-[Shift-]Esc (window cycling) are
 * taken by the system elsewhere, where Alt-Shift-Q is free in Chrome.
 */
export function desktopBrowserReleaseShortcut(mac: boolean): "Mod+Shift+Escape" | "Alt+Shift+Q" {
  return mac ? "Mod+Shift+Escape" : "Alt+Shift+Q";
}

export const DESKTOP_SHORTCUTS = {
  shortcuts: "Mod+/",
  browserRelease: desktopBrowserReleaseShortcut(isMac),
  commands: "Mod+Shift+P",
  stop: "Mod+.",
  // Conversation actions beside Stop, while the Prompt owns focus: Shift
  // marks the heavier sibling of Stop's `.`, and `L` is the terminal's
  // clear screen (Ctrl-L).
  compact: "Mod+Shift+.",
  clear: "Mod+Shift+L",
  saveDraft: "Mod+S",
  undoNotice: "Mod+Z",
  newSession: desktopWorkspaceSequence(DESKTOP_WORKSPACE_KEYS.newSession),
  settings: desktopWorkspaceSequence(DESKTOP_WORKSPACE_KEYS.settings),
  extensions: desktopWorkspaceSequence(DESKTOP_WORKSPACE_KEYS.extensions),
  focusTopbar: desktopLeaderGroupSequence(
    DESKTOP_WORKSPACE_KEYS.focusTopbar,
    DESKTOP_WORKSPACE_KEYS.focusTopbar,
  ),
  focusSessions: desktopWorkspaceSequence(DESKTOP_WORKSPACE_KEYS.focusSessions),
  sessionsFold: desktopWorkspaceSequence(DESKTOP_WORKSPACE_KEYS.sessionsFold),
  sessionsViewMenu: desktopWorkspaceSequence(DESKTOP_WORKSPACE_KEYS.sessionsViewMenu),
  sessionsWorkspace: desktopWorkspaceSequence(DESKTOP_WORKSPACE_KEYS.sessionsWorkspace),
  sessionsAutomations: desktopWorkspaceSequence(DESKTOP_WORKSPACE_KEYS.sessionsAutomations),
  sessionsTrash: desktopWorkspaceSequence(DESKTOP_WORKSPACE_KEYS.sessionsTrash),
  sessionsJump: desktopWorkspaceSequence(DESKTOP_WORKSPACE_KEYS.sessionsJump),
  commandPalette: desktopWorkspaceSequence(DESKTOP_WORKSPACE_KEYS.commandPalette),
  spatialHintJump: desktopWorkspaceSequence(DESKTOP_WORKSPACE_KEYS.spatialHintJump),
  runConfig: desktopWorkspaceSequence(DESKTOP_WORKSPACE_KEYS.runConfig),
  stageZen: desktopWorkspaceSequence(DESKTOP_WORKSPACE_KEYS.stageZen),
  themePicker: desktopWorkspaceSequence(DESKTOP_WORKSPACE_KEYS.themePicker),
  promptTarget: desktopWorkspaceSequence(DESKTOP_WORKSPACE_KEYS.promptTarget),
  sessionsReplaceOrFork: desktopWorkspaceSequence(DESKTOP_WORKSPACE_KEYS.sessionsReplaceOrFork),
  sessionsBranches: desktopWorkspaceSequence(DESKTOP_WORKSPACE_KEYS.sessionsBranches),
  reconnect: desktopWorkspaceSequence(DESKTOP_WORKSPACE_KEYS.reconnect),
  insertPrompt: desktopWorkspaceSequence(DESKTOP_WORKSPACE_KEYS.insertPrompt),
  focusConversation: desktopWorkspaceSequence(DESKTOP_WORKSPACE_KEYS.focusConversation),
  review: desktopWorkspaceSequence(DESKTOP_WORKSPACE_KEYS.review),
  focusReview: desktopWorkspaceSequence(DESKTOP_WORKSPACE_KEYS.focusReview),
  reviewChanges: desktopWorkspaceSequence("VC"),
  reviewMark: desktopWorkspaceSequence("VM"),
  reviewContext: desktopWorkspaceSequence("VX"),
  focusPlan: desktopWorkspaceSequence(DESKTOP_WORKSPACE_KEYS.focusPlan),
  focusCalls: desktopWorkspaceSequence(DESKTOP_WORKSPACE_KEYS.focusCalls),
  focusQueue: desktopWorkspaceSequence(DESKTOP_WORKSPACE_KEYS.focusQueue),
  focusDrafts: desktopWorkspaceSequence(DESKTOP_WORKSPACE_KEYS.focusDrafts),
  cycleRegion: desktopWorkspaceSequence(DESKTOP_WORKSPACE_KEYS.cycleRegion),
  resize: desktopWorkspaceSequence(DESKTOP_WORKSPACE_KEYS.resize),
  toggleSourceMode: desktopWorkspaceSequence(DESKTOP_WORKSPACE_KEYS.toggleSourceMode),
  toggleSessions: desktopWorkspaceSequence(DESKTOP_WORKSPACE_KEYS.toggleSessions),
  togglePrompt: desktopWorkspaceSequence(DESKTOP_WORKSPACE_KEYS.togglePrompt),
  toggleConversation: desktopWorkspaceSequence(DESKTOP_WORKSPACE_KEYS.toggleConversation),
  toggleZoom: desktopWorkspaceSequence(DESKTOP_WORKSPACE_KEYS.toggleZoom),
  expandAllPanes: desktopWorkspaceSequence(DESKTOP_WORKSPACE_KEYS.expandAllPanes),
  switchSession: desktopWorkspaceSequence(DESKTOP_WORKSPACE_KEYS.switchSession),
  alternateSession: desktopWorkspaceSequence(DESKTOP_WORKSPACE_KEYS.alternateSession),
  previousTab: desktopWorkspaceSequence(DESKTOP_WORKSPACE_KEYS.previousTab),
  nextTab: desktopWorkspaceSequence(DESKTOP_WORKSPACE_KEYS.nextTab),
  pinTab: desktopWorkspaceSequence(DESKTOP_WORKSPACE_KEYS.pinTab),
  recentSessions: desktopWorkspaceSequence(DESKTOP_WORKSPACE_KEYS.recentSessions),
  undoHistory: desktopWorkspaceSequence(DESKTOP_WORKSPACE_KEYS.undoHistory),
  rename: desktopWorkspaceSequence(DESKTOP_WORKSPACE_KEYS.rename),
} as const;

/** Approval never borrows a top-tab digit (L64/D05). */
export const DESKTOP_APPROVAL_SHORTCUT = desktopWorkspaceSequence(DESKTOP_WORKSPACE_KEYS.approval);
export const DESKTOP_APPROVAL_KEYS = {
  allow_once: "Y",
  allow_always: "A",
  reject_once: "N",
  change_course: "C",
  reject_always: "X",
  expand: "E",
} as const;

export const DESKTOP_LAYOUT_KEYS = {
  "1": "WL1",
  "1x2": "WL2",
  "2x1": "WL3",
  "1+2": "WL4",
  "2x2": "WL5",
} as const;

export function desktopTabLeaderKey(index: number): string | null {
  return Number.isInteger(index) && index >= 0 && index < 10 ? String((index + 1) % 10) : null;
}

// The legacy Prompt header advertises the primary editor entry too.
export const DESKTOP_FOCUS_PROMPT_SHORTCUT = DESKTOP_SHORTCUTS.insertPrompt;
export const DESKTOP_FOCUS_PLAN_SHORTCUT = DESKTOP_SHORTCUTS.focusPlan;
export const DESKTOP_FOCUS_CALLS_SHORTCUT = DESKTOP_SHORTCUTS.focusCalls;
export const DESKTOP_RESIZE_SELECT_SHORTCUT = DESKTOP_SHORTCUTS.resize;
export const DESKTOP_RESIZE_HINT = DESKTOP_SHORTCUTS.resize;

/** Legacy workspace-prefix fallbacks in a Session; the Draft surface adds
 *  DESKTOP_DOCUMENT_COMMANDS. New host commands (including spatial hint jump)
 *  resolve directly from their registered sequences. */
export const DESKTOP_WORKSPACE_COMMANDS: Readonly<Record<string, string>> = {
  // A group: `␣SS` focuses Sessions, `␣SZ` folds its tree.
  s: "group:s",
  p: "tabs.pin",
  i: "workspace.insertPrompt",
  // A group, not a command: `␣T` opens the Top bar layer (`␣TT` focuses it).
  t: "group:t",
  c: "workspace.focusConversation",
  v: "review.open",
  l: "prompt.focusPlan",
  g: "prompt.focusCalls",
  q: "prompt.focusQueue",
  d: "prompt.focusDrafts",
  n: "session.new",
  m: "composer.more",
  // Groups, not commands: their layers hold layout, folding and toggles.
  w: "group:w",
  z: "workspace.toggleZoom",
  u: "group:u",
  b: "group:b",
  "[": "tabs.previous",
  "]": "tabs.next",
  "/": "composer.slash",
  f: "composer.attach",
  a: "group:a",
  j: "composer.jumpFront",
  ",": "settings.open",
  x: "workspace.extensions",
  ".": "sync.retry",
  r: "item.rename",
  o: "session.recent",
  " ": "workspace.fuzzySearch",
  tab: "session.alternate",
  k: "commandPalette.open",
};

/** The leader key a command answers to, derived from its declared sequence. */
export function desktopLeaderKey(command: { sequence?: readonly string[] }): string | null {
  const sequence = command.sequence ?? [];
  const [prefix, key] = sequence;
  return sequence.length === 2 && prefix === DESKTOP_WORKSPACE_PREFIX && key !== undefined
    ? key.toLowerCase()
    : null;
}

/** Group paths can nest: WL3 is a member of group "wl". */
export function desktopLeaderGroupKey(command: {
  sequence?: readonly string[];
}): { group: string; key: string } | null {
  const sequence = command.sequence ?? [];
  const [prefix] = sequence;
  const key = sequence.at(-1);
  return sequence.length >= 3 && prefix === DESKTOP_WORKSPACE_PREFIX && key !== undefined
    ? { group: sequence.slice(1, -1).join("").toLowerCase(), key: key.toLowerCase() }
    : null;
}

/** Space arms the leader only where Matrix, not a text field, owns the key. */
export function isDesktopLeaderSpace(
  event: Pick<KeyboardEvent, "code" | "metaKey" | "ctrlKey" | "altKey" | "shiftKey" | "repeat">,
): boolean {
  return (
    event.code === "Space" &&
    !event.metaKey &&
    !event.ctrlKey &&
    !event.altKey &&
    !event.shiftKey &&
    !event.repeat
  );
}

type WorkspaceKeyEvent = Pick<
  KeyboardEvent,
  "key" | "code" | "metaKey" | "ctrlKey" | "shiftKey" | "altKey" | "isComposing"
>;

export function matchesDesktopWorkspacePrefix(event: WorkspaceKeyEvent, mac = isMac): boolean {
  return matchesShortcut(parseShortcut(desktopWorkspacePrefix(mac)), event, mac, true);
}

/**
 * Return the physical continuation key while allowing the prefix modifier to
 * remain held. Any other modifier combination belongs to a fresh shortcut.
 */
export function desktopWorkspaceContinuationKey(
  event: WorkspaceKeyEvent,
  mac = isMac,
): string | null {
  const noPrefixModifier = !event.metaKey && !event.ctrlKey && !event.altKey;
  const prefixModifierHeld = mac
    ? event.metaKey && !event.ctrlKey && !event.altKey
    : event.altKey && !event.metaKey && !event.ctrlKey;
  if (!noPrefixModifier && !prefixModifierHeld) return null;
  return workspaceCommandKey(event);
}

/** Resolve ownership before the generic IME-marker guard. A selected macOS
 * input source can label an otherwise ordinary physical shortcut key as
 * Process/229 while no marked-text transaction exists. The workspace sequence
 * may preempt those idle markers, but never a real browser/shared composition. */
export function desktopWorkspaceSequenceOwnsKey(
  event: WorkspaceKeyEvent,
  armed: boolean,
  sharedComposition: boolean,
  mac = isMac,
): boolean {
  if (sharedComposition || event.isComposing) return false;
  if (matchesDesktopWorkspacePrefix(event, mac)) return true;
  return armed && desktopWorkspaceContinuationKey(event, mac) !== null;
}

/** Display both registered grammars without reinterpreting a Vim prefix as a leader. */
export function desktopCommandShortcut(command: {
  shortcut?: string;
  sequence?: readonly string[];
  vimSequence?: readonly string[];
}): string | undefined {
  return command.shortcut ??
    command.vimSequence?.map(key => /^[A-Z]$/.test(key) ? `Shift+${key}` : key).join(" → ") ??
    command.sequence?.join(" → ");
}
