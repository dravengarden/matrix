import type { FixturePage } from "./cdp-fixture";

type Mode = "normal" | "insert";
type Driver = {
  page: FixturePage;
  key: (key: string, modifiers?: number) => Promise<void>;
  prefix: () => Promise<void>;
  results: string[];
};

export async function checkComposerCursor({ page, key, prefix, results }: Driver): Promise<void> {
  const settle = () => new Promise<void>((resolve) => setTimeout(resolve, 350));
  const probe = async (label: string, expected: Mode) => {
    await settle();
    const state = await page.evaluate<{
      owner: string;
      mode: string;
      nativeClass: boolean;
      focusedClass: boolean;
      block: boolean;
      pieces: number;
      selection: boolean;
      rectHeight: number;
      empty: boolean;
    }>(`(() => {
      const root = document.querySelector(".cm-editor");
      const content = root.querySelector(".cm-content");
      const sink = root.querySelector("[data-vim-command-sink]");
      const layer = root.querySelector(".cm-vimCursorLayer");
      const selection = getSelection();
      const line = content.querySelector(".cm-line");
      const block = line && getComputedStyle(line, "::before");
      const anchored = block && block.content === '""' && block.visibility === "visible" &&
        parseFloat(block.width) > 0 && parseFloat(block.height) > 0;
      return {
        owner: document.activeElement === sink ? "sink" : document.activeElement === content ? "content" : "other",
        mode: sink.dataset.vimMode,
        nativeClass: root.classList.contains("cm-vim-native-caret"),
        focusedClass: root.classList.contains("cm-focused"),
        block: anchored || getComputedStyle(layer).display !== "none" && [...layer.children].some(p => {
          const r = p.getBoundingClientRect();
          return r.width > 0 && r.height > 0 && getComputedStyle(p).visibility === "visible" && +getComputedStyle(p).opacity > 0;
        }),
        pieces: layer.children.length,
        empty: content.innerText.trim() === "",
        selection: selection.isCollapsed && content.contains(selection.anchorNode),
        rectHeight: selection.rangeCount ? selection.getRangeAt(0).getBoundingClientRect().height : 0,
      };
    })()`);
    const ok =
      expected === "normal"
        ? state.owner === "sink" && state.mode === expected && !state.nativeClass && state.block
        : state.owner === "content" &&
          state.mode === expected &&
          state.nativeClass &&
          !state.block &&
          state.selection &&
          (state.empty || state.rectHeight > 0);
    if (!ok) throw new Error(`Cursor ${label}: ${JSON.stringify(state)}`);
    results.push(`Cursor ${label}: ${JSON.stringify(state)}`);
  };
  await page.evaluate("document.querySelector('.cm-content').focus()");
  await probe("empty Normal", "normal");
  await key("i");
  await probe("empty Insert", "insert");
  await key("x");
  await probe("typed", "insert");
  // Same CM6 clear operation as the acknowledged send settlement.
  await page.evaluate("globalThis.__acceptance.editor.current.clear()");
  await probe("clear after send", "insert");
  await key("y");
  await key("Escape");
  await probe("Escape", "normal");
  await key("a");
  await page.send("Input.imeSetComposition", { text: "ni", selectionStart: 2, selectionEnd: 2 });
  await settle();
  await key("Escape");
  await probe("Escape during IME", "insert");
  await page.send("Input.insertText", { text: "你" });
  await settle();
  await key("Escape");
  await probe("IME then Escape", "normal");
  await key(" ");
  await key("Escape");
  await probe("leader close", "normal");
  await prefix();
  await key("s");
  await prefix();
  await key("p");
  await probe("pane return", "normal");
  await page.evaluate("globalThis.__acceptance.editor.current.clear()");
  await probe("empty Normal after clear", "normal");
}
