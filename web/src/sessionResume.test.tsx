import { expect, test } from "bun:test";
import { renderToStaticMarkup } from "react-dom/server";
import { fromWire } from "./queueWire";
import { RESUME_HELD, RESUME_NEEDED } from "./service/startRetry";
import { SessionStatusBarView } from "./SessionStatusBarView";
import { TurnFailureRecoveryView } from "./transcript/TranscriptRecoveryPrimitives";

const bar = (resume?: React.ComponentProps<typeof SessionStatusBarView>["resume"], status: "running" | "exited" = "running") =>
  renderToStaticMarkup(<SessionStatusBarView status={status} crashDetail={null} crashKey={null} resume={resume} />);

test("a session that only a person starts again has one Resume, also while it seems to run", () => {
  for (const status of ["running", "exited"] as const) {
    const html = bar({ text: RESUME_NEEDED, error: "", busy: false, resume: () => {} }, status);
    expect(html).toContain(RESUME_NEEDED);
    expect(html.match(/data-session-resume/g)).toHaveLength(1);
    expect(html).not.toContain("Sending wakes the agent");
  }
  expect(bar()).toBe("");
});

test("while the account is held nobody can press it", () => {
  const html = bar({ text: RESUME_HELD, error: "", busy: false });
  expect(html).toContain("Release it in Settings");
  expect(html).not.toContain("data-session-resume");
});

test("the failed turn asks for Resume, not for a message or Continue", () => {
  const view = (resume?: string) =>
    renderToStaticMarkup(
      <TurnFailureRecoveryView itemKey="k" detail="x" sessionId="n-a" status="running" provider="codex" resume={resume} />,
    );
  expect(view(RESUME_NEEDED)).toContain("until you press Resume");
  expect(view(RESUME_NEEDED)).not.toContain("Continue");
  expect(view()).toContain("Continue");
});

test("a waiting prompt keeps the reason of the service", () => {
  expect(fromWire([{ id: "a", content: [], text: "later", wait_reason: "on hold" }])[0]?.waitReason).toBe("on hold");
});
