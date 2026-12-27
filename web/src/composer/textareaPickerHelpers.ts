import type { AvailableCommand } from "../protocol";
import { searchFiles } from "./fileSearch";

export interface PickerOption {
  /** Text to splice in (replaces the trigger token); includes a trailing space. */
  apply: string;
  primary: string;
  secondary?: string;
  slashCommand?: string;
  /** Shown only, with its reason. It cannot be chosen. */
  held?: true;
}

// The active `@`/`/` trigger token at the caret, if any.
export interface Trigger {
  type: "@" | "/";
  from: number;
  query: string;
}

// Find an active trigger token immediately before the caret — mirrors the desktop
// CodeMirror rules (composerCompletions.ts): `/` only at the very start of the
// input; `@` at the start or after whitespace. Returns null when neither applies
// (caret moved / a space ended the token / the trigger was deleted), which
// dismisses the popup.
export function computeTrigger(value: string, caret: number): Trigger | null {
  const before = value.slice(0, caret);
  // A second `/` makes it a path, not a command (Obsidian's slash rule).
  const slash = /^\/([^\s/]*)$/u.exec(before);
  if (slash) return { type: "/", from: 0, query: slash[1] ?? "" };
  const at = /(?:^|\s)@(\S*)$/u.exec(before);
  if (at) {
    const q = at[1] ?? "";
    return { type: "@", from: caret - q.length - 1, query: q };
  }
  return null;
}

// Caret line top inside a textarea (relative to its border box, after its own
// scroll), measured with an off-screen mirror. Read-only: it never touches the
// textarea's value, selection, or focus.
export function nativeTextareaCaretTop(
  ta: HTMLTextAreaElement,
): { top: number; lineHeight: number } | null {
  const doc = ta.ownerDocument;
  const view = doc.defaultView;
  if (!view) return null;
  const style = view.getComputedStyle(ta);
  const mirror = doc.createElement("div");
  for (const property of [
    "boxSizing",
    "width",
    "paddingTop",
    "paddingRight",
    "paddingBottom",
    "paddingLeft",
    "borderTopWidth",
    "borderRightWidth",
    "borderBottomWidth",
    "borderLeftWidth",
    "borderStyle",
    "fontFamily",
    "fontSize",
    "fontWeight",
    "fontStyle",
    "letterSpacing",
    "lineHeight",
    "textTransform",
    "wordSpacing",
    "tabSize",
  ] as const) {
    mirror.style[property] = style[property];
  }
  mirror.style.position = "absolute";
  mirror.style.visibility = "hidden";
  mirror.style.top = "0";
  mirror.style.left = "-9999px";
  mirror.style.whiteSpace = "pre-wrap";
  mirror.style.overflowWrap = "break-word";
  mirror.textContent = ta.value.slice(0, ta.selectionStart ?? ta.value.length);
  const marker = doc.createElement("span");
  marker.textContent = "\u200b";
  mirror.appendChild(marker);
  doc.body.appendChild(mirror);
  const top = marker.offsetTop - ta.scrollTop;
  const lineHeight = marker.offsetHeight || Number.parseFloat(style.lineHeight) || 24;
  mirror.remove();
  return { top, lineHeight };
}

export async function fetchFileOptions(sessionId: string, query: string): Promise<PickerOption[]> {
  const { files, notice } = await searchFiles(sessionId, query);
  if (notice) return [{ apply: "", primary: notice, held: true }];
  return files.map((path) => {
    const slash = path.lastIndexOf("/");
    return {
      apply: `@${path} `,
      primary: slash >= 0 ? path.slice(slash + 1) : path,
      ...(slash >= 0 ? { secondary: path.slice(0, slash) } : {}),
    };
  });
}

export function slashOptions(commands: AvailableCommand[], query: string): PickerOption[] {
  const q = query.toLowerCase();
  return commands
    .filter((c) => c.name.toLowerCase().includes(q))
    .map((c) => c.held ? {
      apply: `/${c.name} `,
      primary: c.name ? `/${c.name}` : c.held,
      ...(c.name && { secondary: c.held }),
      held: true,
    } : ({
      apply: `/${c.name} `,
      primary: `/${c.name}`,
      secondary: c.description,
      slashCommand: c.name,
    }));
}
