import { test, expect } from "bun:test";
import { DesktopSessionMenu, MobileSessionMenu } from "./sessions/SessionListMenus";
import { renderToStaticMarkup } from "react-dom/server";
import { JoinedQueue } from "./JoinedQueue";
import { unavailableLabel } from "./joinedSession";

test("new session rows omit the legacy action menu on both layouts", () => {
  for (const desktop of [true, false]) {
    const menu = desktop ? DesktopSessionMenu : MobileSessionMenu;
    const render = (id: string) => menu({
      desktop,
      parentOf: new Map(),
      folderOf: new Map(),
      menuAnchor: { row: { id }, el: null },
    } as unknown as Parameters<typeof menu>[0]);
    expect(render("n-new")).toBeNull();
    expect(render("session-old")).not.toBeNull();
  }
});

test("a local failure stays visible beside queued text without mutation buttons", () => {
  const html = renderToStaticMarkup(<JoinedQueue items={[
    { id: "a", text: "keep <this>", attachments: [] },
    { id: "b", text: "second", status: "failed", failure: "Confirmation unavailable", attachments: [] },
  ]} />);
  expect(html).toContain("keep &lt;this&gt;");
  expect(html).toContain("Confirmation unavailable");
  expect(html).toContain("second");
  expect(html).not.toContain("<button");
});

test("an outage names its side and leaves other row details alone", () => {
  for (const side of ["Old service", "New service"]) {
    const reason = side + " cannot be reached";
    expect(unavailableLabel(reason)).toBe(reason);
  }
  expect(unavailableLabel("other")).toBeUndefined();
});
