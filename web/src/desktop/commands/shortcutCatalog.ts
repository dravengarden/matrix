import {
  DESKTOP_APPROVAL_SHORTCUT,
  DESKTOP_APPROVAL_KEYS,
  DESKTOP_LAYOUT_KEYS,
  DESKTOP_DOCUMENT_KEYS,
  DESKTOP_FOCUS_CALLS_SHORTCUT,
  DESKTOP_FOCUS_PLAN_SHORTCUT,
  DESKTOP_RESIZE_SELECT_SHORTCUT,
  DESKTOP_SHORTCUTS,
  DESKTOP_WORKSPACE_KEYS,
  desktopLeaderGroupSequence,
  desktopWorkspaceSequence,
} from "./workspaceShortcuts";

export interface ShortcutRow {
  keys: string[];
  title: string;
  description?: string;
}

import { JUMPLIST_SHORTCUTS } from "../stage/jumplistStore";
import { OPEN_MESSAGE_DOCUMENT } from "../reader/messageDocumentAction";

export const NAVIGATION: ShortcutRow[] = [
  { keys: [DESKTOP_SHORTCUTS.focusSessions], title: "Focus Sessions / Sidebar" },
  {
    keys: [DESKTOP_SHORTCUTS.sessionsViewMenu],
    title: "Open sidebar view menu",
    description: "Reveal the sidebar when folded, then choose Workspaces, Automations or Trash",
  },
  {
    keys: [
      DESKTOP_WORKSPACE_KEYS.sessionsWorkspace,
      DESKTOP_WORKSPACE_KEYS.sessionsAutomations,
      DESKTOP_WORKSPACE_KEYS.sessionsTrash,
    ].map(desktopWorkspaceSequence),
    title: "Sessions group: Workspaces / Automations / Trash",
  },
  {
    keys: [DESKTOP_SHORTCUTS.sessionsFold],
    title: "Fold Sessions",
    description:
      "The fold button beside Create: focus the current session's folder path, expand every folder, or scroll back to the current row",
  },
  {
    keys: [
      desktopWorkspaceSequence(DESKTOP_WORKSPACE_KEYS.sessionsNewFolder),
      desktopWorkspaceSequence(DESKTOP_WORKSPACE_KEYS.sessionsMove),
      desktopWorkspaceSequence(DESKTOP_WORKSPACE_KEYS.sessionsOrganize),
    ],
    title: "New folder / Move pick / Organize by project",
    description:
      "Move pick labels valid folders and Top level; press a label to file the focused row (else the current item), Esc to cancel. M on a row starts it too",
  },
  {
    keys: [DESKTOP_SHORTCUTS.insertPrompt],
    title: "Write to the Agent (Insert)",
    description: "Primary Prompt entry: start typing at the caret",
  },
  {
    keys: [DESKTOP_SHORTCUTS.compact, DESKTOP_SHORTCUTS.clear],
    title: "Compact / Clear the conversation",
    description:
      "From the Conversation or its bound Prompt, including the editor; both confirm first",
  },
  { keys: [DESKTOP_FOCUS_PLAN_SHORTCUT], title: "Focus Plan" },
  { keys: ["a", "A"], title: "Acknowledge selected / all eligible Background blockers", description: "Only while the Background line owns focus; pending input is never acknowledged" },
  {keys: ["h", "l", "j", "k", "Enter", "L", "x", "Esc"], title: "Background line: previous/next, above/below, open, locate, stop, Prompt"},
  { keys: [DESKTOP_FOCUS_CALLS_SHORTCUT], title: "Focus Background line; open Agents when focused or hidden" },
  { keys: [DESKTOP_SHORTCUTS.focusConversation], title: "Focus Conversation Log" },
  { keys: [DESKTOP_SHORTCUTS.focusTopbar], title: "Focus Top Bar" },
  {
    keys: [DESKTOP_SHORTCUTS.newSession],
    title: "Create a new Session in the current directory",
    description:
      "The Sessions cursor row's directory, otherwise the open session's. The form shows it and can change it",
  },
  { keys: [DESKTOP_SHORTCUTS.settings], title: "Open Settings" },
  { keys: [DESKTOP_SHORTCUTS.extensions], title: "Extensions" },
  {
    keys: [DESKTOP_SHORTCUTS.toggleSourceMode],
    title: "Toggle composer Source mode",
    description:
      "Edit the literal markdown instead of the live preview. Obsidian's Mod+E is reserved by Chrome and macOS, so Source mode uses the workspace prefix",
  },
  // The Top bar group (FOCUS.md "Leader"): `␣T` then the key runs the
  // control from any focus; the bare letter works while the bar owns focus.
  ...(
    [
      ["R", "Open Run Configuration"],
      ["U", "Open Usage Limits"],
      ["A", "Verify Product Session (while it is requested)"],
      ["N", "Update Provider (while a newer release waits)"],
      ["L", "Reload Session Runtime"],
    ] as const
  ).map(
    ([key, title], index): ShortcutRow => ({
      keys: [desktopLeaderGroupSequence(DESKTOP_WORKSPACE_KEYS.focusTopbar, key), key],
      title: `${title} in Top Bar`,
      ...(index === 0
        ? {
            description:
              "The Top bar group runs from any focus; the bare letter works while the Top Bar owns focus",
          }
        : {}),
    }),
  ),
  {
    keys: [DESKTOP_SHORTCUTS.focusQueue, DESKTOP_SHORTCUTS.focusDrafts],
    title: "Queue / Drafts inside Prompt",
    description:
      "␣Q opens the queue; ␣D opens saved prompts (even when empty). Press I on a row to edit it, Esc or the same leader chord to return, or ␣I to write in New Prompt.",
  },
  {
    keys: ["Ctrl+H/J/K/L"],
    title: "Move to the region left / below / above / right",
    description:
      "By on-screen position, as LazyVim's window keys. Works from Vim Normal, Insert, and every list, reader, bar, and dialog; only a pending Vim command keeps its next key",
  },
  { keys: [DESKTOP_SHORTCUTS.cycleRegion], title: "Cycle visible workspace regions" },
  {
    keys: ["gs", DESKTOP_SHORTCUTS.spatialHintJump],
    title: "Spatial hint jump",
    description:
      "Label visible controls by distance from your focus. Type a label to jump; Esc cancels. From Insert or a text field, use the platform leader (Cmd/Alt+K) then ;. A modal limits labels to its own controls.",
  },
  {
    keys: [
      DESKTOP_SHORTCUTS.toggleSessions,
      DESKTOP_SHORTCUTS.togglePrompt,
      DESKTOP_SHORTCUTS.toggleConversation,
    ],
    title: "Collapse / expand Sessions, Prompt, Conversation",
    description:
      "Each pane takes its initial inside the Window group (␣W). Prompt and Conversation never both collapse: hiding the last one swaps them. Jumping to a collapsed pane expands it; dragging a splitter past a pane's minimum collapses it",
  },
  {
    keys: [DESKTOP_SHORTCUTS.toggleZoom, DESKTOP_SHORTCUTS.expandAllPanes],
    title: "Zoom focused pane / Expand all panes",
    description:
      "␣Z zooms the focused work pane or restores its earlier layout; ␣WA expands every pane",
  },
  {
    keys: [DESKTOP_RESIZE_SELECT_SHORTCUT],
    title: "Select the nearest layout resize bar",
    description:
      "Enter Resize mode without moving the bar. H/L then resizes, Shift+H/L uses a larger step, Tab selects the next visible bar, and Esc or Enter finishes",
  },
  {
    keys: Object.values(DESKTOP_LAYOUT_KEYS).map(desktopWorkspaceSequence),
    title: "Layout: single / horizontal / vertical / master + 2 / quad",
  },
  {
    keys: [
      DESKTOP_WORKSPACE_KEYS.promptTarget,
      DESKTOP_WORKSPACE_KEYS.paneSwap,
      DESKTOP_WORKSPACE_KEYS.paneDetach,
      DESKTOP_WORKSPACE_KEYS.paneClose,
      DESKTOP_WORKSPACE_KEYS.paneNew,
      DESKTOP_WORKSPACE_KEYS.panePlan,
    ].map(desktopWorkspaceSequence),
    title: "Window: Prompt target / swap / detach / close / new tab / Plan",
    description:
      "Prompt target: 1–9 choose, P pin/unpin. Stage actions are available when their surface is mounted.",
  },
  {
    keys: [DESKTOP_WORKSPACE_KEYS.stageZen, DESKTOP_WORKSPACE_KEYS.themePicker].map(
      desktopWorkspaceSequence,
    ),
    title: "Interface: Stage Zen / Theme picker",
  },
  {
    keys: [JUMPLIST_SHORTCUTS().back, JUMPLIST_SHORTCUTS().forward],
    title: "Jumplist: back / forward",
  },
  { keys: ["J/K"], title: "Move through items in list regions" },
  { keys: ["Shift+J/K"], title: "Reorder the focused item when supported" },
  { keys: ["O"], title: "Toggle continuous Order mode for list reordering" },
  {
    keys: ["gg"],
    title: "First item",
    description:
      "gg goes to the first item; gs opens spatial hints within 600ms. Other continuations retain the current region’s grammar",
  },
  {
    keys: ["Ctrl+D/U", "Ctrl+F/B"],
    title: "Half page / page down and up in a list, cursor and view together",
  },
  { keys: ["zz", "zt", "zb"], title: "Scroll the cursor row to the centre / top / bottom" },
  {
    keys: ["gh", "Esc"],
    title: "Sessions: toggle details peek / close peek",
    description: "The details card follows the cursor across rows while Peek is on; remembered on this device",
  },
  {
    keys: ["l", "zo", "h", "zc", "za"],
    title: "Sessions: expand / collapse / toggle linked children of the cursor row",
    description: "Enter opens the session. On other rows za invokes the sidebar fold button",
  },
  {
    keys: ["zM", "zR"],
    title: "Sessions: close every folder, open every folder",
  },
  { keys: ["A"], title: "Sessions: new session in the cursor row's directory" },
  {
    keys: ["R", "M", "X", ","],
    title: "Sessions: rename, move, move to Trash, open settings of the cursor row",
    description:
      "The same letters as the row's actions modal (S). Deletion asks first; Undo is extra. On a folder `,` opens its directory defaults",
  },
  { keys: ["Shift+G"], title: "Last item" },
  {
    keys: ["'"],
    title: "Label every visible row of the focused list, then press a label to jump",
    description:
      "Works in Sessions, the collapsed Sessions rail, Queue and Drafts. Labels start on the home row and disappear after the jump",
  },
  {
    keys: ["Space"],
    title: "Leader: which-key for every command in the current focus",
    description:
      "Cmd/Alt+K opens the same leader from a text field. Inside a legacy dialog it labels controls of that dialog; exclusive layers own their local grammar",
  },
  { keys: ["Enter"], title: "Open or activate the focused item" },
  { keys: ["I"], title: "Edit the focused item" },
  { keys: ["Esc"], title: "Leave the current Vim mode or close the active layer" },
];

export const DISCOVERY: ShortcutRow[] = [
  { keys: [DESKTOP_SHORTCUTS.shortcuts], title: "Open this shortcut guide" },
  {
    keys: [
      DESKTOP_SHORTCUTS.commands,
      desktopWorkspaceSequence(DESKTOP_WORKSPACE_KEYS.commandPalette),
    ],
    title: "Global fuzzy search (sessions, docs, commands, :theme)",
  },
];

export const DIRECT_ACTIONS: ShortcutRow[] = [
  {
    keys: ["Mod+Enter"],
    title: "Send or deliver prompt",
    description:
      "In New Prompt: send or choose delivery. In a Queue edit: save and choose delivery as needed. Existing drafts can be saved or recovered separately.",
  },
  {
    keys: [DESKTOP_SHORTCUTS.saveDraft],
    title: "Save to Drafts or save existing edits",
    description:
      "In New Prompt: save an unsent prompt to Drafts. In a Queue edit: save changes, close editor, and release hold. In a draft or independent document: save edits.",
  },
  { keys: ["Alt+Enter"], title: "Choose delivery mode" },
  {
    keys: [desktopWorkspaceSequence(DESKTOP_WORKSPACE_KEYS.composerJumpFront)],
    title: "Run next · queue first",
    description:
      "When a sendable prompt has queued work ahead; inside the Send picker, capital J chooses the same action while busy.",
  },
  {
    keys: [desktopWorkspaceSequence("TF")],
    title: "Fork session",
    description:
      "Open Replace or Fork; also available from Branches & lineage and the command palette.",
  },
  {
    keys: ["↑ / K", "[q / ]q", "ZZ / ZQ"],
    title: "Prompt workbench editing motions",
    description:
      "↑ (or Vim Normal k) on an empty New Prompt recalls the just-queued message into Insert. [q / ]q walk send order across Queue items and New Prompt. ZZ saves and closes; ZQ discards changes",
  },
  { keys: [DESKTOP_SHORTCUTS.stop], title: "Stop the current turn" },
  {
    keys: [DESKTOP_SHORTCUTS.reconnect],
    title: "Reconnect now",
    description: "Only while the status line shows a Retry control",
  },
  {
    keys: ["Mod+R"],
    title: "Reload into a ready new version",
    description:
      "While the update bar shows Reload (or Retry, Cancel). Otherwise the browser reloads as usual",
  },
  {
    keys: [DESKTOP_SHORTCUTS.switchSession],
    title: "Switch session: visible letter labels, otherwise fuzzy search",
  },
  {
    keys: [DESKTOP_SHORTCUTS.alternateSession],
    title: "Return to the previous Session or Draft (Alt-Tab)",
  },
  {
    keys: [DESKTOP_SHORTCUTS.recentSessions],
    title: "Recent: the Sessions and Drafts you opened, newest first",
    description:
      "1–9 open a row at once; J/K move, L or Enter open, H or Esc close. It opens on the previous item",
  },
  {
    keys: ["Shift Shift"],
    title: "Switch: sessions waiting for you, then Recent",
    description:
      "Tap Shift twice, also while typing. Enter returns to the previous item. Turn it off in Editor & Keys",
  },
  {
    keys: [DESKTOP_SHORTCUTS.undoNotice],
    title: "Undo the active notification",
    description: "Only outside text fields and editors. Inside an editor, Undo stays native.",
  },
  {
    keys: [DESKTOP_SHORTCUTS.undoHistory],
    title: "Undo history: changes from the last 24 hours you can still undo",
  },
  {
    keys: [DESKTOP_SHORTCUTS.rename],
    title: "Rename the current Session",
  },
  {
    keys: [DESKTOP_SHORTCUTS.previousTab, DESKTOP_SHORTCUTS.nextTab, desktopWorkspaceSequence("1")],
    title: "Previous / next tab; a digit opens that tab",
    description: "Digits 1–9, 0 for tenth; approval answers are always under ␣A.",
  },
  {
    keys: [DESKTOP_SHORTCUTS.pinTab],
    title: "Pin or Unpin Tab",
    description:
      "Toggle the current top tab. Pinned tabs survive bulk close. ␣BP also toggles the pin.",
  },
  {
    keys: [desktopWorkspaceSequence("B")],
    title: "Tabs: D close, O others, R right, L left, A all",
    description: "P pin/unpin, K keep the preview tab, U reopen the last closed, < > move",
  },
  {
    keys: [
      desktopWorkspaceSequence(DESKTOP_DOCUMENT_KEYS.title),
      desktopWorkspaceSequence(DESKTOP_DOCUMENT_KEYS.history),
      desktopWorkspaceSequence(DESKTOP_DOCUMENT_KEYS.export),
      desktopWorkspaceSequence(DESKTOP_DOCUMENT_KEYS.readableWidth),
    ],
    title: "On a recovered document: title, history, export, readable width",
    description: "␣R focuses the title (matching Session Rename); ␣H opens recovery history",
  },
];

export const CONVERSATION: ShortcutRow[] = [
  { keys: ["J/K"], title: "Scroll down / up by one reading line" },
  { keys: ["Ctrl+D/U"], title: "Scroll down / up by half a page" },
  { keys: ["Ctrl+F/B"], title: "Scroll down / up by a page" },
  { keys: ["gg"], title: "Jump to the oldest loaded message" },
  { keys: ["Shift+G"], title: "Jump to latest and enable Following" },
  { keys: ["F"], title: "Toggle automatic Following" },
  { keys: ["y", "Shift+Y"], title: "Copy the message in view / Copy as Markdown" },
  { keys: ["M"], title: "Jump to message" },
  { keys: ["T"], title: "Branches & lineage" },
  {
    keys: ["Shift+V"],
    title: "Switch History / Explore (outside Caret mode)",
  },
  {
    keys: ["v"],
    title: "Select transcript text",
    description: "Enter Caret on the focused or nearest visible message; adopts a mouse selection in that message",
  },
  { keys: ["v", "Shift+V"], title: "Caret: Visual character / visual-line selection" },
  {
    keys: ["h/j/k/l", "0/^/$", "w/b/e", "W/B/E", "gg/G", "{/}"],
    title: "Caret / Visual: character, painted line, word and block motions",
    description: "Counts like 3w and 5j; Ctrl+D/U moves half a page within the message",
  },
  {
    keys: ["f/F/t/T", ";/,", "%"],
    title: "Caret / Visual: find character, repeat / reverse, match delimiter",
  },
  {
    keys: ["iw/aw", "iW/aW", "i(/a(", "ip/ap"],
    title: "Visual: inner / around word, delimiters or paragraph",
    description: "Also quotes, backticks, square brackets and braces; o swaps selection endpoints",
  },
  { keys: ["/", "n/N"], title: "Caret / Visual: find in this message and repeat / reverse" },
  {
    keys: ["y", "Enter", "Esc", "q"],
    title: "Yank line or selection; unwind text mode",
    description: "Yank to clipboard and Vim register (paste with p in Prompt). Visual Enter/y leaves selection mode; Esc returns to Caret then exits",
  },
  { keys: ["Tab / Shift+Tab"], title: "Select the next / previous expandable widget" },
  {
    keys: ["h/l"],
    title: "Close / open the selected widget",
    description: `Shift+L on a focused message: ${OPEN_MESSAGE_DOCUMENT.title}`,
  },
  { keys: ["Enter"], title: "Toggle the selected widget" },
  {
    keys: ["P"],
    title: "Explore: open or close the Page Index",
    description: "J/K move, L or Enter opens, / searches, H or Esc closes",
  },
  { keys: ["[", "]"], title: "Explore: previous / next page" },
  { keys: ["N"], title: "Explore: new page, focusing the Prompt editor" },
  {
    keys: [DESKTOP_APPROVAL_SHORTCUT],
    title: "Answer group (only while an approval is waiting)",
    description: Object.entries(DESKTOP_APPROVAL_KEYS)
      .map(([kind, letter]) => `${letter} ${kind.replaceAll("_", " ")}`)
      .join(" · "),
  },
];

export const CODE_REVIEW: ShortcutRow[] = [
  {
    keys: [desktopWorkspaceSequence(DESKTOP_WORKSPACE_KEYS.review)],
    title: "Open Code Review (or open the Review group once shown)",
    description: "While Review is shown, ␣VV focuses it",
  },
  {
    keys: [
      desktopLeaderGroupSequence("V", "C"),
      desktopLeaderGroupSequence("V", "F"),
      desktopLeaderGroupSequence("V", "H"),
      desktopLeaderGroupSequence("V", "W"),
      desktopLeaderGroupSequence("V", "G"),
    ],
    title: "Navigator: Changes / Files / History / Worktrees / Pull request",
    description: "Inside Navigator: [ / ] switch tabs, / filters, L or Enter opens, H collapses",
  },
  {
    keys: [
      desktopLeaderGroupSequence("V", "X"),
      desktopLeaderGroupSequence("V", "A"),
      desktopLeaderGroupSequence("V", "U"),
    ],
    title: "Choose context / Compare against / Only unreviewed files",
  },
  {
    keys: [
      desktopLeaderGroupSequence("V", "M"),
      desktopLeaderGroupSequence("V", "D"),
      desktopLeaderGroupSequence("V", "Z"),
    ],
    title: "Mark reviewed / Unified or split diff / Whole file or patch context",
  },
  {
    keys: [
      desktopLeaderGroupSequence("V", "L"),
      desktopLeaderGroupSequence("V", "I"),
      desktopLeaderGroupSequence("V", "O"),
      desktopLeaderGroupSequence("V", "K"),
    ],
    title: "Fold Navigator / Fold Inspector / Outline / Run project check",
  },
  {
    keys: [desktopLeaderGroupSequence("V", "Q"), desktopLeaderGroupSequence("V", "P"), "gt / gT"],
    title: "Close file tab / Keep preview tab / Next or previous file tab",
  },
  {
    keys: [
      desktopLeaderGroupSequence("V", "S"),
      desktopLeaderGroupSequence("V", "E"),
      desktopLeaderGroupSequence("V", "R"),
      "Enter",
    ],
    title: "Send to Prompt / Explain in a fork / Review in a fork",
  },
  {
    keys: ["]c / [c", "]f / [f", "]u / [u", "]d / [d"],
    title: "Document: next / previous hunk, file, unreviewed file, or problem",
  },
  {
    keys: ["gd / gD / gy / gI / gr", "K", "gO"],
    title: "Document: language navigation, symbol hover, and outline",
  },
];

export function filterShortcutRows(
  sectionTitle: string,
  rows: readonly ShortcutRow[],
  tokens: readonly string[],
): ShortcutRow[] {
  if (tokens.length === 0) return [...rows];
  const section = sectionTitle.toLowerCase();
  if (tokens.every((token) => section.includes(token))) return [...rows];
  return rows.filter((row) => {
    const haystack =
      `${section} ${row.keys.join(" ")} ${row.title} ${row.description ?? ""}`.toLowerCase();
    return tokens.every((token) => haystack.includes(token));
  });
}
