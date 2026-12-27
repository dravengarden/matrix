import { afterEach, expect, spyOn, test } from "bun:test";
import { CompletionContext } from "@codemirror/autocomplete";
import { EditorState } from "@codemirror/state";
import { completionClass, fileCompletionSource } from "../composerCompletions";
import { heldReason } from "../service/serviceFunctions";
import { fetchFileOptions } from "./textareaPickerHelpers";

const calls = spyOn(globalThis, "fetch");
afterEach(() => calls.mockReset());
const answer = (body: unknown, status = 200) =>
  calls.mockImplementation((async () => Response.json(body, { status })) as unknown as typeof fetch);
const complete = (text: string) =>
  fileCompletionSource("n-one")(
    new CompletionContext(EditorState.create({ doc: text }), text.length, false),
  );

test("both editors insert the same reference", async () => {
  answer({ files: ["src/main.rs", "README.md"] });
  const touch = await fetchFileOptions("n-one", "m");
  const desktop = await complete("see @m");
  expect(touch.map((o) => o.apply)).toEqual(["@src/main.rs ", "@README.md "]);
  expect(desktop?.options.map((o) => o.apply)).toEqual(touch.map((o) => o.apply));
  expect(desktop?.from).toBe(4);
});

test("a reason is shown and cannot be chosen", async () => {
  answer({ files: [], notice: "The Machine is away" });
  expect(await fetchFileOptions("n-one", "m")).toEqual([
    { apply: "", primary: "The Machine is away", held: true },
  ]);
  const shown = (await complete("@m"))?.options[0];
  expect(shown?.label).toBe("The Machine is away");
  expect(typeof shown?.apply).toBe("function");
  expect(shown && completionClass(shown)).toBe("cm-completion-held");
});

test("a failed search shows nothing", async () => {
  answer({ error: "later" }, 409);
  expect(await fetchFileOptions("n-one", "m")).toEqual([]);
  expect(await complete("@m")).toBeNull();
});

test("held until the service offers it for the session", () => {
  expect(heldReason("composer.mention", "n-one", {})).toBeDefined();
  expect(heldReason("composer.mention", "n-one", { next_files: true })).toBeUndefined();
  expect(heldReason("composer.mention", "old", {})).toBeUndefined();
});
