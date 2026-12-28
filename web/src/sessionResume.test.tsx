import { expect, test } from "bun:test";
import { renderToStaticMarkup } from "react-dom/server";
import { fromWire } from "./queueWire";
import { heldAccountText, heldBack, heldSessionText, waitingText } from "./service/accountHold";
import { ReleaseHold } from "./settings/ServiceAccounts";
import { RESUME_NEEDED } from "./service/startRetry";
import { SessionStatusBarView } from "./SessionStatusBarView";
import { SurfaceContext, type SurfaceProfile } from "./surface/SurfaceProfile";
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
  const html = bar({ text: heldSessionText([], "codex"), error: "", busy: false });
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

const release = (reason: string, provider = "antigravity") => {
  const row = { label: "main", provider, primary: false, signed_in: true, generation: 1, pending: false, uncertain: false, can_login: false, can_logout: false, holds: ["x"], release: [{ id: "1", reason }] };
  return renderToStaticMarkup(
    <SurfaceContext.Provider value={{ kind: "desktop" } as SurfaceProfile}>
      <ReleaseHold row={row} busy={false} release={async () => {}} />
    </SurfaceContext.Provider>,
  );
};
const DECISION = "Do not release this account here. Google asks for a decision by the account holder; check it in the provider's own program first.";

for (const reason of ["verification_required", "suspended", "policy_violation", "end_account_workers"])
  test(`${reason}: nobody is told to release or resume, and Release stays in place but closed`, () => {
    expect(heldBack({ next_holds: [reason] })).toBe(true);
    expect(heldSessionText([reason], "antigravity")).toBe(DECISION);
    expect(heldAccountText([reason, "unknown_refusal"], "antigravity")).toBe(DECISION);
    expect(heldSessionText([reason], "codex")).toBe(DECISION.replace("Google", "The provider"));
    expect(waitingText("Resume ends it", [reason])).toBe("The account is on hold. Nothing is sent.");
    expect(release(reason)).toMatch(/<button[^>]* disabled=""[^>]*><span>Release</);
  });

test("unknown_refusal: the account is checked first, then Release is possible", () => {
  const first = "Check the account in the provider's own program before you release it.";
  expect(heldBack({ next_holds: ["unknown_refusal"] })).toBe(false);
  expect(heldAccountText(["unknown_refusal"], "antigravity")).toBe(first);
  expect(heldSessionText(["unknown_refusal"], "antigravity")).toBe(
    `The account is on hold. ${first} Release it in Settings, Accounts & sign-in, then press Resume here.`,
  );
  expect(release("unknown_refusal")).not.toMatch(/<button[^>]* disabled=/);
});

test("unlisted_signal: as before", () => {
  expect(heldSessionText(["unlisted_signal"], "codex")).toBe(
    "The account is on hold. Release it in Settings, Accounts & sign-in. Then press Resume here.",
  );
  expect(release("unlisted_signal", "codex")).not.toMatch(/<button[^>]* disabled=/);
});
