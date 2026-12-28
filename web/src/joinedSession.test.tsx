import { fromWire } from "./queueWire";
import { recoveryDraftCmid } from "./localFirstDelivery";
import { test, expect } from "bun:test";
import { DesktopSessionMenu, MobileSessionMenu } from "./sessions/SessionListMenus";
import { renderToStaticMarkup } from "react-dom/server";
import { JoinedQueue, UnsentPrompt, promptReason } from "./JoinedQueue";
import { unavailableLabel } from "./joinedSession";
import { SurfaceContext, type SurfaceProfile } from "./surface/SurfaceProfile";

test("new session rows keep the action menu on both layouts", () => {
  for (const desktop of [true, false]) {
    const menu = desktop ? DesktopSessionMenu : MobileSessionMenu;
    const render = (id: string) => menu({
      desktop,
      parentOf: new Map(),
      folderOf: new Map(),
      menuAnchor: { row: { id }, el: null },
    } as unknown as Parameters<typeof menu>[0]);
    expect(render("n-new")).not.toBeNull();
    expect(render("session-old")).not.toBeNull();
  }
});

test("a local failure stays visible beside queued text and offers no change without the service", () => {
  const html = renderToStaticMarkup(<SurfaceContext.Provider value={{ kind: "desktop" } as SurfaceProfile}><JoinedQueue session="n-new" items={[
    { id: "a", text: "keep <this>", attachments: [] },
    { id: "b", text: "second", status: "failed", failure: "Confirmation unavailable", attachments: [] },
  ]} /></SurfaceContext.Provider>);
  expect(html).toContain("keep &lt;this&gt;");
  expect(html).toContain("Confirmation unavailable");
  expect(html).toContain("second");
  const buttons = html.match(/<button[^>]*>/g) ?? [];
  expect(buttons.length).toBeGreaterThan(0);
  for (const button of buttons) expect(button).toContain('aria-disabled="true"');
});

test("an outage names its side and leaves other row details alone", () => {
  for (const side of ["Old service", "New service"]) {
    const reason = side + " cannot be reached";
    expect(unavailableLabel(reason)).toBe(reason);
  }
  expect(unavailableLabel("other")).toBeUndefined();
});

test("kept prompts and unresolved local copies show the full text, reason and copy action", () => {
  const reason = "Worker did not send this prompt";
  const text = "start" + "x".repeat(9000) + "<end>";
  const wire = { id: "p", cmid: "p", content: [], text, kept_reason: reason };
  const items = [...fromWire([wire]), {
    id: "local", cmid: recoveryDraftCmid("lost"), text: "earlier text", attachments: [],
    status: "failed" as const, failure: "Unsupported draft action",
  }];
  const html = renderToStaticMarkup(<JoinedQueue session="n-new" items={items} retained />);
  expect(html).toContain(reason);
  expect(html).toContain("start" + "x".repeat(9000) + "&lt;end&gt;");
  expect(html).toContain("Not confirmed");
  expect(html).toContain("earlier text");
  expect(html).not.toContain("Unsupported draft action");
  expect(html.match(/>Copy</g)).toHaveLength(2);
  expect(html).not.toMatch(/>Queued<|>Retry<|>Send</);
});

test("only a known body refusal above the scalar limit explains the length limit", () => {
  const limit = "🦀".repeat(8192);
  expect(promptReason("text: Body", limit)).toBe("text: Body");
  expect(promptReason("text: Body", limit + "!")).toContain("8192 characters");
  expect(promptReason(undefined, limit + "!")).toContain("Not confirmed");
});

test("only the phone offers to send again below a prompt that never arrived", () => {
  const shown = (kind: string, failure: string) =>
    renderToStaticMarkup(<SurfaceContext.Provider value={{ kind } as SurfaceProfile}>
      <UnsentPrompt message={{ text: "kept", failure }} retry={() => undefined} />
    </SurfaceContext.Provider>).includes("Retry send");
  const missing = "Your message did not arrive. Nothing was sent.";
  expect(shown("mobile", missing)).toBe(true);
  const upload = "Attachment upload not confirmed. Nothing sent. Keep the attachments and try again.";
  expect(shown("mobile", upload)).toBe(true);
  expect(shown("desktop", upload)).toBe(false);
  expect(shown("desktop", missing)).toBe(false);
  expect(shown("mobile", "Delivery unconfirmed. Check the conversation first.")).toBe(false);
});
