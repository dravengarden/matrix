import { useRunConfigFork } from "./desktop/runConfig/useRunConfigFork";
import { rt } from "./store/state";
import { expect, test } from "bun:test";
import { createElement } from "react";
import { scaleMutationHandler } from "./ui/primitives/useUiScale";
import { modalHintPaneCount } from "./desktop/modalCockpit";
import { renderToStaticMarkup } from "react-dom/server";
import { ForkPointPicker, LATEST_FORK_POINT_KEY } from "./ForkPointPicker";
import { modalRows } from "./desktop/commands/modalNavigation";

test("ci-count: opening Replace or fork, changing Agent and submitting never build closed history options", () => {
  let previews = 0;
  const turns = Array.from({ length: 500 }, (_, index) => ({
    turnNumber: index + 1,
    itemKey: String(index),
    beforeSeq: index + 2,
    get promptPreview() {
      previews++;
      return "Prompt";
    },
    answerPreview: "Answer",
  }));
  const counts = [];
  for (const [selectedTurn, disabled] of [
    [null, false],
    [turns[9]!, false],
    [turns[9]!, true],
  ] as const) {
    previews = 0;
    const html = renderToStaticMarkup(
      createElement(ForkPointPicker, {
        compact: true,
        desktop: true,
        turns,
        selectedTurn,
        selectedKey: selectedTurn?.itemKey ?? LATEST_FORK_POINT_KEY,
        disabled,
        sourceBusy: false,
        onChange: () => {},
      }),
    );
    expect(html).toContain(selectedTurn ? "Turn 10" : "Whole conversation (latest)");
    counts.push(previews);
  }
  expect(counts).toEqual([0, 0, 0]);
});

test("ci-count: navigating Agent fields reads each layout box once", () => {
  let reads = 0;
  const controls = Array.from({ length: 24 }, (_, i) => 23 - i);
  const rows = modalRows(controls, (i) => {
    reads++;
    const top = Math.floor(i / 3) * 20;
    return { top, bottom: top + 18, left: i % 3, right: (i % 3) + 1 };
  });
  expect(rows.flat()).toEqual(controls.toReversed());
  expect(reads).toBe(24);
});

test("ci-count: dialog open, Agent popup, dismissal and submit do not flush computed scale", () => {
  const properties = new Map<string, string>();
  const root = {
    className: "",
    style: { fontSize: "", getPropertyValue: (key: string) => properties.get(key) ?? "" },
  };
  let reads = 0;
  const notify = scaleMutationHandler(root as unknown as HTMLElement, () => reads++);
  for (const z of ["1401", "1402", "1401", ""]) {
    properties.set("--matrix-desktop-layer-top-z", z);
    notify();
  }
  expect(reads).toBe(0);
  properties.set("--cowboy-font-scale", "0.8");
  notify();
  properties.set("--apple-dynamic-type-scale", "1.2");
  notify();
  root.style.fontSize = "14px";
  notify();
  root.className = "compact";
  notify();
  expect(reads).toBe(4);
});

test("ci-count: fixed workbench focus hints never measure panes as form content changes", () => {
  let scans = 0;
  const root = {
    querySelectorAll: () => {
      scans++;
      return [];
    },
  } as unknown as HTMLElement;
  const active = {
    closest: () => ({ dataset: { modalPaneCount: "3" } }),
  } as unknown as HTMLElement;
  for (let i = 0; i < 12; i++) expect(modalHintPaneCount(root, active)).toBe(3);
  expect(scans).toBe(0);
  expect(modalHintPaneCount(root, { closest: () => null } as unknown as HTMLElement)).toBe(0);
  expect(scans).toBe(1);
});

test("ci-count: the Agent pane's whole-session fork never reads history on mount or draft edits", () => {
  const previous = rt.presentedState;
  let reads = 0;
  rt.presentedState = {
    ...previous,
    get timelines() {
      reads++;
      return previous.timelines;
    },
  };
  function Agent({ model }: { model: string }) {
    useRunConfigFork("fixture", undefined, [{ configId: "model", value: model }], () => {});
    return null;
  }
  try {
    for (const model of ["a", "b", "c"]) renderToStaticMarkup(createElement(Agent, { model }));
    expect(reads).toBe(0);
  } finally {
    rt.presentedState = previous;
  }
});
