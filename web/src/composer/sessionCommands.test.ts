import { expect, test } from "bun:test";
import { CompletionContext } from "@codemirror/autocomplete";
import { EditorState } from "@codemirror/state";
import { completionClass, slashCompletionSource } from "../composerCompletions";
import type { AvailableCommand, SessionMeta } from "../protocol";
import { heldReason, SERVICE_LATER } from "../service/serviceFunctions";
import { sessionCommands } from "../service/sessionOffers";
import { slashOptions } from "./textareaPickerHelpers";

const row = (next_commands?: SessionMeta["next_commands"]) =>
  ({ id: "n-one", ...(next_commands !== undefined && { next_commands }) }) as SessionMeta;
const listed: AvailableCommand[] = [
  { name: "status", description: "Show the status" },
  { name: "logout", description: "Sign out", held: "This would sign the account out" },
];
const desktop = (commands: AvailableCommand[], text: string) =>
  slashCompletionSource(() => commands)(
    new CompletionContext(EditorState.create({ doc: text }), text.length, false),
  )?.options ?? [];

test("a held command is listed with its reason and cannot be chosen", () => {
  const commands = sessionCommands("n-one", row(listed));
  expect(slashOptions(commands, "")).toEqual([
    { apply: "/status ", primary: "/status", secondary: "Show the status", slashCommand: "status" },
    { apply: "/logout ", primary: "/logout", secondary: "This would sign the account out", held: true },
  ]);
  const [status, logout] = desktop(commands, "/");
  expect(status && completionClass(status)).toBe("");
  expect(logout && completionClass(logout)).toBe("cm-completion-held");
  expect(logout?.detail).toBe("This would sign the account out");
});

test("without a list the reason stands in its place and on the button", () => {
  const reason = "The agent has not reported its commands yet";
  expect(heldReason("composer.slash", "n-one", row(reason))).toBe(reason);
  expect(heldReason("composer.slash", "n-one", row(listed))).toBeUndefined();
  for (const [shown, said] of [[row(reason), reason], [row(), SERVICE_LATER]] as const) {
    const commands = sessionCommands("n-one", shown);
    expect(slashOptions(commands, "")).toEqual([{ apply: "/ ", primary: said, held: true }]);
    expect(desktop(commands, "/").map((o) => o.label)).toEqual([said]);
    // An ordinary path or word is not disturbed.
    expect(slashOptions(commands, "tmp")).toEqual([]);
  }
});
