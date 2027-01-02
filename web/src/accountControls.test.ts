import { test } from "bun:test";
import { createElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { assert, assertEquals, assertStringIncludes } from "../../tools/test-assert.ts";
import {
  type AccountControl, accountPlanLabel, accountStateBadge, accountUsageSummary, acknowledgementTarget, acknowledgeUncertainEffect, anyOrchestratorPresetAccepted, controlActions, controlRequest, controlTime, isOrchestratorModel, logoutStatus,
  orchestratorPresetAccepted, pickerUnavailableReason, postAccountControl, quotaGroup, rateLimitScope, sessionParkedReason, sessionPlanKey, signInObservation, validAccountControls, withoutNamedOnly,
} from "./accountControls";
import { AccountControlsPanel } from "./AccountControlsPanel";
import { UncertainEffectAcknowledge } from "./SessionAccountControl";
import { namedOnlyLoginReason, subscriptionAllowed, subscriptionChoices, soleChoosableAccount } from "./SessionSubscription";
import { SurfaceProvider } from "./surface/SurfaceProfile";

const render = (element: React.ReactElement) => renderToStaticMarkup(createElement(SurfaceProvider, null, element));

const ACCOUNT = "11111111-1111-4111-8111-111111111111";
const OTHER = "22222222-2222-4222-8222-222222222222";

function control(overrides: Partial<AccountControl> = {}): AccountControl {
  return {
    account_id: ACCOUNT, provider_id: "antigravity", admitted: true, state: "ok", reason: null, until_ms: null,
    revision: 3, fences: [], stop_confirmed: false, uncertain_effects: [], logout: null, ...overrides,
  };
}

test("the account card names every state, its reason and the rate-limit end", () => {
  assertEquals(accountStateBadge(control(), "signed_in").label, "Signed in");
  assertEquals(accountStateBadge(control(), "not_signed_in").label, "Not signed in");
  for (const [state, label] of [
    ["verification_required", "Verification required"], ["location_unsupported", "Location unsupported"],
    ["suspended", "Suspended"], ["blocked", "Blocked"], ["needs_attention", "Needs attention"],
    ["unknown_refusal", "Unknown refusal"], ["something_new", "Unknown refusal"],
  ]) assertEquals(accountStateBadge(control({ state: state! }), "signed_in").label, label, state);
  const until = Date.UTC(2026, 10, 18, 15, 0);
  const limited = accountStateBadge(control({ state: "rate_limited", until_ms: until }), "signed_in", until - 1000);
  assertStringIncludes(limited.label, "Rate limited until");
  assertStringIncludes(accountStateBadge(control({ state: "rate_limited", until_ms: until }), undefined, until + 1).label, "resumes with the next prompt");
  assertEquals(accountStateBadge(control({ state: "needs_attention", reason: "policy_violation:read_file" }), undefined).detail,
    "A built-in tool ran (read_file)");
  // Signing in ends this hold; clearing it by hand is the exception.
  assertStringIncludes(accountStateBadge(control({ state: "verification_required", reason: "login_rejected:4:ovh" }), undefined).detail ?? "",
    "Sign in again to resume");
  assertStringIncludes(accountStateBadge(control({ state: "verification_required", reason: "unknown_login_rejected" }), undefined).detail ?? "",
    "Sign in again, then clear");
  assertStringIncludes(accountStateBadge(control({ state: "verification_required", reason: "restored_from_backup" }), undefined).detail ?? "",
    "then clear this hold");
  assertEquals(signInObservation({ reason: "native_login_required" }), "not_signed_in");
  assertEquals(signInObservation({ available: true }), "signed_in");
  assertEquals(signInObservation(undefined), undefined);
});

test("only an affirmative sign-in observation shows the account signed in", () => {
  // Loading, or a read without a resolved native login, is unknown.
  assertEquals(signInObservation({}), undefined);
  assertEquals(signInObservation({ reason: "account_disabled" }), undefined);
  assertEquals(signInObservation({ reason: "something_new", available: false }), undefined);
  const unknown = accountStateBadge(control(), signInObservation(undefined));
  assertEquals([unknown.label, unknown.tone], ["Sign-in unknown", "default"]);
  assertEquals(accountStateBadge(control(), signInObservation({ available: true })).label, "Signed in");
});

test("an acknowledgement sheet acknowledges only the effect it showed", () => {
  const shown = { session: "s1", method: "fs/write_text_file", sequence: 2 };
  const effect = (sequence: number, method = "fs/write_text_file") => ({ session_id: "s1", method, sequence });
  assertEquals(acknowledgementTarget(shown, "s1", effect(2)), shown);
  // Nothing shown yet, the effect resolved, a newer sequence, another
  // method, or the sheet now rendered for another session: stale.
  assertEquals(acknowledgementTarget(undefined, "s1", effect(2)), undefined);
  assertEquals(acknowledgementTarget(shown, "s1", undefined), undefined);
  assertEquals(acknowledgementTarget(shown, "s1", effect(3)), undefined);
  assertEquals(acknowledgementTarget(shown, "s1", effect(2, "terminal/create")), undefined);
  assertEquals(acknowledgementTarget(shown, "s2", effect(2)), undefined);
});

test("kill switch actions follow the block, the confirmed stop and the logout", () => {
  assertEquals(controlActions(control()), { clear: false, block: true, unblock: false, logout: false, stopUnits: false });
  assertEquals(controlActions(control({ state: "verification_required" })).clear, true);
  const stopping = control({ state: "blocked", fences: [{ machine_id: "ovh", action: "stop", state: "pending" }] });
  assertEquals(controlActions(stopping), { clear: false, block: false, unblock: true, logout: false, stopUnits: true });
  const stopped = control({
    state: "blocked", stop_confirmed: true, fences: [{ machine_id: "ovh", action: "stop", state: "confirmed" }],
  });
  assertEquals(controlActions(stopped), { clear: false, block: false, unblock: true, logout: true, stopUnits: false });
  const signingOut = { ...stopped, logout: { operation_id: "op", revision: 3, requested_at_ms: 1, state: "pending",
    targets: [{ machine_id: "ovh", state: "pending" }] } };
  assertEquals(controlActions(signingOut).logout, false);
  assertEquals(logoutStatus(signingOut.logout), "Signing out · waiting for ovh");
  assertEquals(logoutStatus({ ...signingOut.logout, state: "removing" }), "Removing the sign-in from ovh");
  assertEquals(logoutStatus({ ...signingOut.logout, state: "signed_out" }), "Signed out · history kept");
  // A logout of an earlier block does not hide the action of this one.
  assertEquals(controlActions({ ...signingOut, revision: 5 }).logout, true);
  assertEquals(controlRequest("logout", stopped), { action: "logout", confirm: true });
  assertEquals(controlRequest("unblock", stopped), { action: "unblock", expected_revision: 3 });
  assertEquals(controlRequest("stop_units", stopped), { action: "stop_units" });
});

test("the read model is validated before the card trusts it", () => {
  assert(validAccountControls({ loaded: true, accounts: [control()] }));
  assert(!validAccountControls({ loaded: true, accounts: [{ ...control(), fences: [{}] }] }));
  assert(!validAccountControls({ accounts: [] }));
  // A Controller before Revision 6 still reports `in_use_by`; it is ignored.
  assert(validAccountControls({ loaded: true, accounts: [{ ...control(), in_use_by: 7 }] }));
});

test("the new-session picker offers only admitted, signed-in, ok accounts and never a default", () => {
  const data = {
    registry: { accounts: [
      { id: ACCOUNT, provider_id: "antigravity", label: "Work", enabled: true },
      { id: OTHER, provider_id: "antigravity", label: "Home", enabled: true },
      { id: "33333333-3333-4333-8333-333333333333", provider_id: "antigravity", label: "Spare", enabled: true },
    ], defaults: {} },
    session_admission: "enabled", session_providers: ["antigravity"], named_only_providers: ["antigravity"],
    account_controls: { loaded: true, accounts: [
      control(), control({ account_id: OTHER, state: "blocked" }),
      control({ account_id: "33333333-3333-4333-8333-333333333333", admitted: false }),
    ] },
  };
  const choices = subscriptionChoices(data, "antigravity", (id) => id === ACCOUNT ? undefined : undefined);
  assertEquals(choices.map((choice) => choice.id), [ACCOUNT, OTHER, "33333333-3333-4333-8333-333333333333"]);
  assertEquals(choices.map((choice) => choice.reason), [undefined, "Blocked", "Not admitted for sessions"]);
  assert(!choices.some((choice) => choice.label.includes("Default")));
  const signedOut = subscriptionChoices(data, "antigravity", () => "Not signed in on a Machine");
  assertEquals(signedOut[0]!.reason, "Not signed in on a Machine");
  assertEquals(pickerUnavailableReason(undefined, undefined), "Account state not loaded");
  // Any number of sessions may run one account (Revision 6): a session
  // another one already runs is still choosable.
  const legacy = { ...control(), in_use_by: "s9" } as AccountControl;
  assertEquals(pickerUnavailableReason(legacy, undefined), undefined);
  // The only enabled account is preselected; several leave the choice open.
  assertEquals(soleChoosableAccount(data, "antigravity", () => undefined), ACCOUNT);
  const both = { ...data, account_controls: { ...data.account_controls, accounts: [control(), control({ account_id: OTHER })] } };
  assertEquals(soleChoosableAccount(both, "antigravity", () => undefined), "");
  assertEquals(soleChoosableAccount(data, "antigravity", () => "Not signed in on a Machine"), "");
  assertEquals(soleChoosableAccount(undefined, "antigravity", () => undefined), "");
  // Neither an empty choice nor the default account is allowed.
  assert(!subscriptionAllowed(data, "antigravity", ""));
  assert(!subscriptionAllowed(data, "antigravity", "default"));
  assert(subscriptionAllowed(data, "antigravity", ACCOUNT));
  // An unloaded controls snapshot never enables a choice.
  const unloaded = { ...data, account_controls: { ...data.account_controls, loaded: false } };
  assertEquals(subscriptionChoices(unloaded, "antigravity", () => undefined)[0]!.reason, "Account state not loaded");
  // Other Providers keep their default entry.
  const codex = { ...data, registry: { ...data.registry, accounts: [] } };
  assertEquals(subscriptionChoices(codex, "codex", () => undefined).map((choice) => choice.id), ["default"]);
});

test("a parked session says why: uncertain effect or account state, never another session", () => {
  const effect = { session_id: "s1", method: "fs/write_text_file", sequence: 2 };
  const uncertain = sessionParkedReason(control({ uncertain_effects: [effect] }), "s1", undefined);
  assertEquals(uncertain?.uncertain, effect);
  assertStringIncludes(uncertain!.text, "fs/write_text_file");
  // A known method names what it was and how to check it.
  const stop = sessionParkedReason(control({ uncertain_effects: [{ ...effect, method: "process/terminate" }] }), "s1", undefined);
  assertStringIncludes(stop!.text, "a command's stop");
  assertStringIncludes(stop!.text, "still running");
  assertStringIncludes(sessionParkedReason(control({ uncertain_effects: [{ ...effect, method: "file publish" }] }), "s1", undefined)!.text, "Read the file");
  const until = Date.UTC(2026, 10, 18, 15, 0);
  assertStringIncludes(sessionParkedReason(control({ state: "rate_limited", until_ms: until }), "s1", "x", until - 1)!.text, "Rate limited until");
  assertEquals(sessionParkedReason(control({ admitted: false }), "s1", "x")!.text, "This account is not admitted for sessions.");
  const legacy = { ...control(), in_use_by: "s2" } as AccountControl;
  assertEquals(sessionParkedReason(legacy, "s1", undefined), undefined);
  assertEquals(sessionParkedReason(legacy, "s1", "x")?.text, "x");
  assertEquals(sessionParkedReason(control(), "s1", "Waiting for resources: account controls are loading")?.text,
    "account controls are loading");
});

test("a wait that ends by itself is no problem of the account; a hold stays one", () => {
  const until = Date.UTC(2026, 10, 18, 15, 0);
  const limited = control({ state: "rate_limited", until_ms: until });
  const parked = (item: AccountControl, kind?: "start_turn" | "transient" | "stopped") =>
    sessionParkedReason(item, "s1", "x", until - 1, undefined, kind)?.text;
  assertEquals(parked(control(), "start_turn"), undefined);
  assertEquals(parked(control(), "transient"), undefined);
  assertEquals(parked(control(), "stopped"), undefined);
  // The server gives turns only to an open account: an older snapshot of its
  // hold must not warn again.
  assertEquals(parked(control({ state: "verification_required" }), "start_turn"), undefined);
  // Beside a passing wait the account's own problem is still shown.
  assertStringIncludes(parked(limited, "transient")!, "Rate limited until");
  assertStringIncludes(parked(control({ state: "suspended" }), "transient")!, "Suspended");
  assertEquals(parked(control({ admitted: false }), "transient"), "This account is not admitted for sessions.");
  const effect = { session_id: "s1", method: "fs/write_text_file", sequence: 2 };
  const uncertain = control({ uncertain_effects: [effect] });
  assertEquals(sessionParkedReason(uncertain, "s1", "x", until, undefined, "start_turn")?.uncertain, effect);
  // Every hold reaches the web without a kind and warns as before.
  assertEquals(parked(control()), "x");
  assertStringIncludes(parked(limited)!, "Rate limited until");
});

test("a rate limit of one quota group leaves the other group's sessions and new sessions free", () => {
  assertEquals(quotaGroup("gemini-4-neon"), "gemini");
  assertEquals(quotaGroup("claude-opus-5-5"), "claude_gpt");
  assertEquals(quotaGroup("gpt-oss-120b"), "claude_gpt");
  assertEquals(quotaGroup(undefined), undefined);
  assertEquals(quotaGroup("gemini-4-argon"), undefined);
  assertEquals(rateLimitScope("rate_limited:claude_gpt"), "claude_gpt");
  assertEquals(rateLimitScope("rate_limited"), undefined);
  const until = Date.UTC(2026, 10, 24, 6, 31);
  const claude = control({ state: "rate_limited", reason: "rate_limited:claude_gpt", until_ms: until });
  const badge = accountStateBadge(claude, "signed_in", until - 1000);
  assertStringIncludes(badge.label, "Claude/GPT rate limited until");
  assertEquals(badge.detail, "Claude and GPT models of this account · Gemini models still run");
  assertEquals(quotaGroup("gemini-pro-orchestrator-neon"), undefined);
  assertEquals(accountStateBadge(control({ state: "rate_limited", reason: "rate_limited", until_ms: until }), undefined, until - 1).detail,
    "All models of this account");
  // A Gemini session is not parked by it; a Claude or unknown-model session is.
  assertEquals(sessionParkedReason(claude, "s1", "x", until - 1, "gemini-4-neon")?.text, "x");
  assertEquals(sessionParkedReason(claude, "s1", undefined, until - 1, "gemini-4-neon"), undefined);
  assertStringIncludes(sessionParkedReason(claude, "s1", "x", until - 1, "claude-sonnet-5-5")!.text, "Claude/GPT rate limited until");
  assertStringIncludes(sessionParkedReason(claude, "s1", "x", until - 1)!.text, "Claude/GPT rate limited until");
  // An ended limit leaves the queue's own wait visible.
  assertEquals(sessionParkedReason(claude, "s1", "Machine capacity", until + 1, "gemini-4-neon")?.text, "Machine capacity");
  // A new session may still choose the account; an account-wide limit refuses it.
  assertEquals(pickerUnavailableReason(claude, undefined, until - 1), undefined);
  assertStringIncludes(pickerUnavailableReason(control({ state: "rate_limited", reason: "rate_limited", until_ms: until }), undefined, until - 1)!, "Rate limited until");
});

test("known quota holds explain each group's own wait instead of the widened limit", () => {
  const soon = Date.UTC(2026, 11, 24, 6, 31);
  const late = soon + 3 * 3_600_000;
  const now = soon - 1000;
  const widened = { state: "rate_limited", reason: "rate_limited", until_ms: late };
  const both = control({ ...widened, quota_holds: { groups: { gemini: soon, claude_gpt: late }, account_wide_until_ms: null } });
  const badge = accountStateBadge(both, "signed_in", now);
  assertEquals(badge.label, `Gemini rate limited until ${controlTime(soon)} · Claude/GPT rate limited until ${controlTime(late)}`);
  assertEquals(badge.detail, "Each model group resumes at its own time");
  assertEquals(sessionParkedReason(both, "s1", "x", now, "gemini-4-neon")?.text, `Gemini rate limited until ${controlTime(soon)}`);
  // An unknown model waits for the last hold.
  assertEquals(sessionParkedReason(both, "s1", "x", now)?.text, `Claude/GPT rate limited until ${controlTime(late)}`);
  assertStringIncludes(pickerUnavailableReason(both, undefined, now)!, "Gemini rate limited until");
  // Gemini's hold ended while the widened limit runs on.
  assertEquals(sessionParkedReason(both, "s1", undefined, soon, "gemini-4-neon"), undefined);
  assertEquals(accountStateBadge(both, "signed_in", soon).detail, "Claude and GPT models of this account · Gemini models still run");
  assertEquals(pickerUnavailableReason(both, undefined, soon), undefined);
  // A hold may outlast the limit; the owner can still clear it.
  const outlasting = control({ quota_holds: { groups: { gemini: late } } });
  assertStringIncludes(sessionParkedReason(outlasting, "s1", undefined, now, "gemini-4-neon")!.text, "Gemini rate limited until");
  assertEquals(controlActions(outlasting, now).clear, true);
  assertEquals(controlActions(outlasting, late).clear, false);
  const wide = control({ ...widened, quota_holds: { groups: { gemini: late }, account_wide_until_ms: soon } });
  assertEquals(accountStateBadge(wide, "signed_in", now).detail, "All models of this account");
  assertStringIncludes(pickerUnavailableReason(wide, undefined, now)!, "Rate limited until");
  // Another state, or unknown holds, leave the account's own state in charge.
  assertEquals(accountStateBadge(control({ state: "blocked", quota_holds: both.quota_holds }), undefined, now).label, "Blocked");
  assertStringIncludes(sessionParkedReason(control({ ...widened, quota_holds: null }), "s1", "x", now, "gemini-4-neon")!.text, "Rate limited until");
});

test("acknowledging posts exactly the current sequence; a refusal is explained", async () => {
  const original = globalThis.fetch;
  const requests: { url: string; body: unknown }[] = [];
  let status = 200;
  let code = "";
  globalThis.fetch = (async (url: string, init?: RequestInit) => {
    requests.push({ url, body: JSON.parse(String(init?.body)) });
    return new Response(JSON.stringify(status === 200 ? { status: "committed" } : { error: { code } }), { status });
  }) as typeof fetch;
  try {
    await acknowledgeUncertainEffect("s1", 2);
    assertEquals(requests.at(-1), { url: "/api/sessions/s1/uncertain-effect/acknowledge", body: { sequence: 2 } });
    status = 409; code = "uncertain_effect_changed";
    let message = "";
    try { await acknowledgeUncertainEffect("s1", 2); } catch (cause) { message = (cause as Error).message; }
    assertStringIncludes(message, "Another uncertain effect arrived");
    code = "account_stop_unconfirmed";
    try { await postAccountControl(ACCOUNT, "logout", control({ state: "blocked" })); } catch (cause) { message = (cause as Error).message; }
    assertEquals(requests.at(-1), { url: `/api/provider-accounts/${ACCOUNT}/controls`, body: { action: "logout", confirm: true } });
    assertStringIncludes(message, "confirmed stopped");
  } finally { globalThis.fetch = original; }
});

test("the account card shows its notice, usage and the kill switch", () => {
  const markup = render(createElement(AccountControlsPanel, {
    control: control({
      state: "blocked", stop_confirmed: true, reason: "owner_block",
      fences: [{ machine_id: "ovh", action: "stop", state: "confirmed" }],
    }),
    observation: {}, disabled: false, onChange: () => undefined,
  }));
  for (const text of [
    "Blocked", "Blocked by the owner", "Usage · Not available",
    "Use of a personal Google account in Matrix is not supported by Google", "Admitted",
    "Unblock", "Sign out…",
  ]) assertStringIncludes(markup, text);
  assert(!markup.includes("Block…") && !markup.includes("Force release") && !markup.includes("In use by"));
  const ok = render(createElement(AccountControlsPanel, {
    control: control({ admitted: false }), observation: { reason: "native_login_required" }, disabled: false, onChange: () => undefined,
  }));
  for (const text of ["Not signed in", "Not admitted", "Block…"]) assertStringIncludes(ok, text);
  assert(!ok.includes("Sign out…") && !ok.includes("In use by") && !ok.includes("Unblock"));
  const ack = render(createElement(UncertainEffectAcknowledge, {
    session: "s1", effect: { session_id: "s1", method: "fs/write_text_file", sequence: 2 }, onDone: () => undefined,
  }));
  assertStringIncludes(ack, "Acknowledge…");
});

test("a named-only account's sign-in is independent of usage collection", () => {
  const observed = (fields: Record<string, unknown>) => [{ account_id: ACCOUNT, provider_id: "antigravity", ...fields }];
  assertEquals(signInObservation({ reason: "account_usage_unsupported", signed_in: true }), "signed_in");
  assertEquals(namedOnlyLoginReason(observed({ reason: "account_usage_unsupported", signed_in: true }), "antigravity", ACCOUNT), undefined);
  assertEquals(namedOnlyLoginReason(observed({ reason: "account_usage_unsupported" }), "antigravity", ACCOUNT), "Sign-in not confirmed");
  assertEquals(namedOnlyLoginReason([], "antigravity", ACCOUNT), "Sign-in not confirmed");
  assertEquals(namedOnlyLoginReason(observed({ reason: "native_login_required" }), "antigravity", ACCOUNT), "Not signed in on a Machine");
});

test("the account card shows the plan the Provider reported, and nothing it cannot read", () => {
  const starter = { id: "free-tier", name: "Antigravity Starter Quota", observed_at_ms: 1 };
  assertEquals(accountPlanLabel(control({ plan: starter })), "Antigravity Starter Quota");
  assertEquals(accountPlanLabel(control()), undefined);
  assertEquals(accountPlanLabel(control({ plan: null })), undefined);
  for (const plan of [
    { id: "Free Tier", name: "Starter" }, { id: "free-tier", name: "" }, { id: "free-tier", name: " Starter" },
    { id: "free-tier", name: "Starter\nUltra" }, { id: "free-tier", name: "Pro\u202eartlU" },
    { id: "free-tier", name: "P".repeat(81) }, { id: 7, name: "Starter" },
    { id: "free-tier", name: "Pro\u061c" }, { id: "free-tier", name: "Pro\u00ad" },
    { id: "free-tier", name: "Pro\ue000" }, { id: "free-tier", name: "Pro\u{10ffff}" },
    { id: "free-tier", name: "Pro\t" }, { id: "free-tier", name: "\u2028Pro" },
    { id: "free-tier", name: "Pro\u3000" }, { id: "free-tier", name: "\u{1F680}".repeat(81) },
  ]) assertEquals(accountPlanLabel(control({ plan: plan as never })), undefined, JSON.stringify(plan));
  // The bound counts code points, like the proxy and the Controller.
  const wide = "\u{1F680}".repeat(80);
  assertEquals(accountPlanLabel(control({ plan: { id: "wide", name: wide } })), wide);
  // A bad plan never invalidates the account's controls.
  assert(validAccountControls({ loaded: true, accounts: [control({ plan: "Ultra" as never })] }));
  const markup = render(createElement(AccountControlsPanel, {
    control: control({ plan: starter }), observation: { available: true }, disabled: false, onChange: () => undefined,
  }));
  for (const text of ["Plan · Antigravity Starter Quota", "data-account-plan=\"free-tier\"", "Usage · Not available"]) {
    assertStringIncludes(markup, text);
  }
  assert(!markup.includes("href"));
  assert(!render(createElement(AccountControlsPanel, {
    control: control(), observation: { available: true }, disabled: false, onChange: () => undefined,
  })).includes("Plan ·"));
});

test("a changed session plan for the account changes its refresh key", () => {
  const reading = (id: string, name: string) => ({ raw: { _meta: { cowboy: { account_plan: { id, name } } } } });
  const sessions = [
    { provider_account_id: ACCOUNT, usage: reading("free-tier", "Starter") },
    { provider_account_id: ACCOUNT, usage: reading("free-tier", "Starter") },
    { provider_account_id: "other", usage: reading("ultra", "Ultra") },
    { provider_account_id: ACCOUNT, usage: { raw: null } },
    { provider_account_id: ACCOUNT },
  ];
  const key = sessionPlanKey(sessions, ACCOUNT);
  assertEquals(sessionPlanKey([], ACCOUNT), "");
  // Another account's plan, or a repeated one, changes nothing.
  assertEquals(sessionPlanKey([...sessions, { provider_account_id: "other", usage: reading("pro", "Pro") }], ACCOUNT), key);
  assertEquals(sessionPlanKey([...sessions].reverse(), ACCOUNT), key);
  assert(sessionPlanKey([...sessions, { provider_account_id: ACCOUNT, usage: reading("g1-pro-tier", "Pro") }], ACCOUNT) !== key);
  assert(sessionPlanKey([{ provider_account_id: ACCOUNT, usage: reading("free-tier", "Starter 2") }], ACCOUNT) !== key);
});

test("a named-only Provider never offers a Service account card or sign-in", () => {
  const entries = [{ provider_id: "antigravity" }, { provider_id: "codex" }, { provider_id: "claude-code" }];
  assertEquals(withoutNamedOnly(entries, ["antigravity"]).map((entry) => entry.provider_id), ["codex", "claude-code"]);
  // Before the snapshot loads, or from a Controller that predates the field.
  assertEquals(withoutNamedOnly(entries, undefined).length, 3);
  assertEquals(withoutNamedOnly(entries, [""]).length, 3);
});

test("the account card summarises the collected quota or says why there is none", () => {
  const limit = (name: string, used: number, window?: number) => ({
    limitName: name, primary: { usedPercent: used, ...(window ? { windowDurationMins: window } : {}) },
  });
  const usage = {
    provider: "antigravity", status: "available", source: "Antigravity", observed_at_ms: 1,
    rate_limits: { rateLimitsByLimitId: { "0000-gemini-pro": limit("Gemini Pro", 20, 300), "0100-gemini-flash": limit("Gemini Flash", 0) } },
  };
  assertEquals(accountUsageSummary({ usage }), "Usage · Gemini Pro · 5h 80% left · Gemini Flash 100% left");
  assertEquals(accountUsageSummary({ usage: null, refreshing: true }), "Usage · Refreshing…");
  assertEquals(accountUsageSummary({ message: "Sign in on a Machine to query this account's usage." }),
    "Usage · Sign in on a Machine to query this account's usage.");
  assertEquals(accountUsageSummary(undefined), "Usage · Not available");
  const markup = render(createElement(AccountControlsPanel, {
    control: control(), observation: { available: true, signed_in: true, usage }, disabled: false, onChange: () => undefined,
  }));
  assertStringIncludes(markup, "Gemini Flash 100% left");
});

test("one sign-in for every Machine signs out without a block and names who did not confirm", () => {
  const shared = control({ provider_id: "codex", requires_admission: false, supports_logout: true, shared_sign_in: true });
  assertEquals(controlActions(shared).logout, true);
  assertEquals(controlActions({ ...shared, supports_logout: false }).logout, false);
  assertEquals(controlActions({ ...shared, shared_sign_in: false }).logout, false);
  const panel = (value: AccountControl) => render(createElement(AccountControlsPanel, {
    control: value, observation: {}, disabled: false, onChange: () => undefined,
  }));
  const html = panel({ ...shared, supports_logout: false, logout: { operation_id: "op", revision: 0, requested_at_ms: 0, state: "pending",
    targets: [{ machine_id: "falcon", state: "pending" }] } });
  assertStringIncludes(html, "Signing out · waiting for falcon");
  assertStringIncludes(panel(shared), "Sign out…");
});

test("Phase 3B: named Claude account controls omit Antigravity notice, admission switch, and persistent-home logout", () => {
  const claude = control({
    provider_id: "claude-code",
    admitted: true,
    requires_admission: false,
    supports_logout: false,
    state: "ok",
  });
  assert(validAccountControls({ loaded: true, accounts: [claude] }));
  assertEquals(controlActions(claude), { clear: false, block: true, unblock: false, logout: false, stopUnits: false });
  const okMarkup = render(createElement(AccountControlsPanel, {
    control: claude, observation: undefined, disabled: false, onChange: () => undefined,
  }));
  assertStringIncludes(okMarkup, "Block…");
  assert(!okMarkup.includes("personal Google account"));
  assert(!okMarkup.includes("Admitted"));
  assert(!okMarkup.includes("Usage ·"));

  const blockedClaude = control({
    provider_id: "claude-code",
    admitted: true,
    requires_admission: false,
    supports_logout: false,
    state: "blocked",
    stop_confirmed: true,
    reason: "owner_block",
  });
  assertEquals(controlActions(blockedClaude), { clear: false, block: false, unblock: true, logout: false, stopUnits: false });
  const blockedMarkup = render(createElement(AccountControlsPanel, {
    control: blockedClaude, observation: undefined, disabled: false, onChange: () => undefined,
  }));
  assertStringIncludes(blockedMarkup, "Blocked");
  assertStringIncludes(blockedMarkup, "Unblock");
  assert(!blockedMarkup.includes("Sign out…"));
  assert(!blockedMarkup.includes("personal Google account"));
});

test("orchestratorPresetAccepted and anyOrchestratorPresetAccepted fail closed unless account grant matches generation", () => {
  const granted = control({ orchestrator_accepted_generations: ["0.2.61@sha256:abcd"] });
  const ungranted = control({ account_id: OTHER, orchestrator_accepted_generations: [] });
  const data = {
    named_only_providers: ["antigravity"],
    account_controls: { loaded: true, accounts: [granted, ungranted] },
  };
  assertEquals(validAccountControls(data.account_controls), true);
  assertEquals(isOrchestratorModel("gemini-pro-orchestrator-neon"), true);
  assertEquals(isOrchestratorModel("gemini-4-neon"), false);
  assertEquals(orchestratorPresetAccepted(data, ACCOUNT, "0.2.61", "sha256:abcd"), true);
  assertEquals(orchestratorPresetAccepted(data, ACCOUNT, "0.2.61", "sha256:other"), false);
  assertEquals(orchestratorPresetAccepted(data, OTHER, "0.2.61", "sha256:abcd"), false);
  assertEquals(
    orchestratorPresetAccepted(
      { ...data, account_controls: { ...data.account_controls, loaded: false } },
      ACCOUNT,
      "0.2.61",
      "sha256:abcd",
    ),
    false,
  );
  assertEquals(anyOrchestratorPresetAccepted(data, "0.2.61", "sha256:abcd"), true);
  assertEquals(anyOrchestratorPresetAccepted(data, "0.2.62", "sha256:abcd"), false);
  assertEquals(
    anyOrchestratorPresetAccepted(
      { named_only_providers: ["antigravity"], account_controls: { loaded: true, accounts: [control({ admitted: false, orchestrator_accepted_generations: ["0.2.61@sha256:abcd"] })] } },
      "0.2.61",
      "sha256:abcd",
    ),
    false,
  );
});

test("a pending account has neither Clear state nor Block and a clearable hold has only Clear", () => {
  for (const clear of [false, true]) {
    const result = controlActions(control({ state: "needs_attention", actions: { clear, block: false, pending: !clear } }));
    assertEquals(result.clear, clear);
    assertEquals(result.block, false);
  }
});
