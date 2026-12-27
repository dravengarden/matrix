import {
  closeCompletion,
  type Completion,
  type CompletionContext,
  type CompletionResult,
} from "@codemirror/autocomplete";
import type { EditorView } from "@codemirror/view";
import { searchFiles } from "./composer/fileSearch";
import type { AvailableCommand } from "./protocol";

/** A row that only says why something is missing. Taking it closes the list. */
const HELD = "held";
export const completionClass = (option: Completion): string =>
  option.type === HELD ? "cm-completion-held" : "";

// `@path` file references. Async fuzzy search against the daemon — the same
// gitignore-aware `/api/sessions/{id}/files` endpoint the old Popper picker
// used. Triggers on an `@` at start-of-input or after whitespace; the server
// already ranks, so `filter: false` keeps its order. (Plan Step 8.)
export function fileCompletionSource(
  sessionId: string,
): (context: CompletionContext) => Promise<CompletionResult | null> {
  return async (
    context: CompletionContext,
  ): Promise<CompletionResult | null> => {
    const match = context.matchBefore(/(?:^|\s)@\S*/);
    if (!match) return null;
    const atOffset = match.text.indexOf("@");
    if (atOffset < 0) return null;
    const from = match.from + atOffset;
    const query = match.text.slice(atOffset + 1);
    const { files, notice } = await searchFiles(sessionId, query);
    // CM discards results for a superseded query, but bail early if the doc
    // already moved on.
    if (context.aborted) return null;
    if (notice) {
      return {
        from,
        to: match.to,
        filter: false,
        options: [{ label: notice, type: HELD, apply: closeCompletion }],
      };
    }
    if (files.length === 0) return null;
    return {
      from,
      to: match.to,
      filter: false,
      options: files.map((path) => {
        const slash = path.lastIndexOf("/");
        const dir = slash >= 0 ? path.slice(0, slash) : "";
        return {
          label: `@${path}`,
          displayLabel: slash >= 0 ? path.slice(slash + 1) : path,
          apply: `@${path} `,
          type: "text",
          ...(dir ? { detail: dir } : {}),
        };
      }),
    };
  };
}

// `/skill` command picker. Mirrors the old first-position-only rule: only fires
// when the slash token starts at the very beginning of the input. Options come
// from the agent-advertised `availableCommands` (read fresh via the thunk so a
// late `available_commands_update` is reflected). (Plan Step 9.)
//
// Like Obsidian's slash suggest, a second `/` ends the query: `/tmp/x` is a
// path. Matching is the same case-insensitive substring filter as the native
// touch picker, so both engines offer the same commands for the same text;
// CM6's fuzzy filter used to offer `/test-mcp-plugin` for a typed `/tmp`.
export function slashCompletionSource(
  commands: () => AvailableCommand[],
  onSelect?: (command: string) => void,
): (context: CompletionContext) => CompletionResult | null {
  return (context: CompletionContext): CompletionResult | null => {
    const match = context.matchBefore(/^\/[^\s/]*/);
    if (!match || match.from !== 0) return null;
    if (context.state.sliceDoc(match.to, match.to + 1) === "/") return null;
    const query = match.text.slice(1).toLowerCase();
    const cmds = commands().filter((c) =>
      c.name.toLowerCase().includes(query)
    );
    if (cmds.length === 0) return null;
    return {
      from: match.from,
      to: match.to,
      filter: false,
      options: cmds.map((c) => c.held ? {
        label: c.name ? `/${c.name}` : c.held,
        ...(c.name && { detail: c.held }),
        type: HELD,
        apply: closeCompletion,
      } : ({
        label: `/${c.name}`,
        detail: c.description,
        apply: (
          view: EditorView,
          _completion: Completion,
          from: number,
          to: number,
        ): void => {
          const insert = `/${c.name} `;
          onSelect?.(c.name);
          view.dispatch({
            changes: { from, to, insert },
            selection: { anchor: from + insert.length },
            userEvent: "input.complete",
          });
        },
        type: "keyword",
      })),
    };
  };
}

export function btwCommands(commands: AvailableCommand[], supported: boolean | undefined) {
  const available = commands.filter((command) => command.name !== "btw");
  if (supported === true) available.push({ name: "btw", description: "Ask a temporary side question" });
  return available;
}
