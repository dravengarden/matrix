import { apiFetchJson, apiFetchStatus } from "./api/httpClient";
import { productSessionSignal } from "./productSessionEnd";
import type { ResourceWaitKind } from "./resourceWait";
import { type ProviderUsage, usageLimits } from "./usageLimits";

/** Account controls of named-only Providers (Antigravity):
 * `accounts.list().account_controls` (docs/antigravity-real-accounts-design.md,
 * "Account controls", "Kill switch and logout", "UX"). Pure presentation and
 * the two owner writes; the Controller enforces every rule again. */
export type AccountControlState =
  | "ok" | "verification_required" | "location_unsupported" | "rate_limited"
  | "suspended" | "blocked" | "unknown_refusal" | "needs_attention";

export interface AccountControlFence { machine_id: string; action: string; state: string; detail?: string | null }
export interface UncertainEffect { session_id: string; method: string; sequence: number }
export interface AccountLogoutTarget {
  machine_id: string; state: string;
  credential_cleared?: boolean | null; history_retained?: boolean | null; detail?: string | null;
}
/** The plan the Provider last reported during one of the account's sessions
 * (informational; Matrix never queries the vendor for it). */
export interface AccountPlan { id: string; name: string; observed_at_ms?: number }
export interface AccountLogout {
  operation_id: string; revision: number; requested_at_ms: number;
  state: "pending" | "signed_out" | "partially_signed_out" | "failed" | "unconfirmed" | "cancelled" | "not_signed_in" | string;
  targets: AccountLogoutTarget[];
}
export interface AccountControl {
  account_id: string;
  provider_id: string;
  admitted: boolean;
  requires_admission?: boolean;
  supports_logout?: boolean;
  actions?: { clear: boolean; block: boolean; pending: boolean };
  /** One sign-in for every Machine, held by Matrix: signing out needs no block. */
  shared_sign_in?: boolean;
  state: AccountControlState | string;
  reason?: string | null;
  until_ms?: number | null;
  /** The quota groups that wait now, each until its own end. Null or absent:
   * the account-wide `state`, `reason` and `until_ms` decide. */
  quota_holds?: QuotaHolds | null;
  revision: number;
  fences: AccountControlFence[];
  stop_confirmed: boolean;
  uncertain_effects: UncertainEffect[];
  logout?: AccountLogout | null;
  plan?: AccountPlan | null;
  orchestrator_accepted_generations?: string[];
}
export interface QuotaHolds { groups: Record<string, number>; account_wide_until_ms?: number | null }
export interface AccountControls { loaded: boolean; accounts: AccountControl[] }

type Record_ = Record<string, unknown>;
function record(value: unknown): value is Record_ {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}
function text(value: unknown): value is string { return typeof value === "string" && value.length > 0; }
function optional(value: unknown, check: (value: unknown) => boolean): boolean {
  return value === undefined || value === null || check(value);
}
const number = (value: unknown) => typeof value === "number" && Number.isFinite(value);

function validControl(value: unknown): value is AccountControl {
  return record(value) && text(value.account_id) && text(value.provider_id) && typeof value.admitted === "boolean" &&
    optional(value.requires_admission, (v) => typeof v === "boolean") &&
    optional(value.supports_logout, (v) => typeof v === "boolean") &&
    (value.actions === undefined || (record(value.actions) && typeof value.actions.clear === "boolean" &&
      typeof value.actions.block === "boolean" && typeof value.actions.pending === "boolean")) &&
    optional(value.shared_sign_in, (v) => typeof v === "boolean") &&
    text(value.state) && optional(value.reason, (reason) => typeof reason === "string") &&
    optional(value.quota_holds, (holds) => record(holds) && record(holds.groups) && Object.values(holds.groups).every(number) &&
      optional(holds.account_wide_until_ms, number)) &&
    optional(value.until_ms, number) && number(value.revision) && typeof value.stop_confirmed === "boolean" &&
    Array.isArray(value.fences) && value.fences.every((fence) => record(fence) && text(fence.machine_id) && text(fence.action) && text(fence.state)) &&
    Array.isArray(value.uncertain_effects) && value.uncertain_effects.every((effect) =>
      record(effect) && text(effect.session_id) && text(effect.method) && number(effect.sequence)) &&
    optional(value.logout, (logout) => record(logout) && text(logout.operation_id) && text(logout.state) &&
      Array.isArray(logout.targets) && logout.targets.every((target) => record(target) && text(target.machine_id) && text(target.state))) &&
    optional(value.orchestrator_accepted_generations, (list) => Array.isArray(list) && list.every((item) => typeof item === "string"));
}

/** The account's reported plan as card text, or nothing when the Controller
 * reported none or a value this client cannot show safely. A bad plan never
 * invalidates the account's controls. */
export function accountPlanLabel(control: Pick<AccountControl, "plan">): string | undefined {
  const plan: unknown = control.plan;
  if (!record(plan) || !text(plan.id) || !/^[a-z0-9][a-z0-9_-]{0,63}$/.test(plan.id) || !text(plan.name)) return undefined;
  const name = plan.name;
  if (name.trim() !== name || [...name].length > 80 || /[\p{C}\p{Zl}\p{Zp}]/u.test(name)) return undefined;
  return name;
}

/** The plans the account's sessions currently report in their usage
 * readings, as one comparable key. A change means the Controller's account
 * plan may have changed, so the account controls are worth reloading. */
export function sessionPlanKey(
  sessions: readonly { provider_account_id?: string; usage?: { raw: Record<string, unknown> | null } }[],
  account: string,
): string {
  const plans = new Set<string>();
  for (const session of sessions) {
    if (session.provider_account_id !== account) continue;
    const meta = session.usage?.raw?._meta;
    const plan = record(meta) && record(meta.cowboy) ? meta.cowboy.account_plan : undefined;
    if (record(plan)) plans.add(JSON.stringify([plan.id, plan.name]));
  }
  return [...plans].sort().join("\n");
}

export function validAccountControls(value: unknown): value is AccountControls {
  return record(value) && typeof value.loaded === "boolean" && Array.isArray(value.accounts) && value.accounts.every(validControl);
}

/** The snapshot fields this module reads. */
export interface ControlledAccounts {
  named_only_providers?: string[];
  account_controls?: AccountControls;
}

/** A Provider whose sessions need a named account (no default account). */
export function namedOnlyProvider(data: ControlledAccounts | undefined, provider: string): boolean {
  return data?.named_only_providers?.includes(provider) === true;
}

/** `entries` without named-only Providers: those have no default (Service)
 * account, so no Service card, sign-in or usage may represent them. */
export function withoutNamedOnly<T extends { provider_id: string }>(entries: readonly T[], namedOnly: readonly string[] | undefined): T[] {
  return entries.filter((entry) => !namedOnly?.includes(entry.provider_id));
}

export function accountControl(data: ControlledAccounts | undefined, account: string | undefined | null): AccountControl | undefined {
  return account ? data?.account_controls?.accounts.find((control) => control.account_id === account) : undefined;
}

/** The control a choice may rely on: none until the Controller's controls
 * snapshot is loaded, so the picker never enables an account from a
 * partial or failed load. */
export function loadedAccountControl(data: ControlledAccounts | undefined, account: string | undefined | null): AccountControl | undefined {
  return data?.account_controls?.loaded === true ? accountControl(data, account) : undefined;
}

/** Whether `model` names an Antigravity Orchestrator model (`gemini-pro-orchestrator*`). */
export function isOrchestratorModel(model: string | undefined | null): boolean {
  return typeof model === "string" && model.trim().toLowerCase().includes("orchestrator");
}

function generationGrantKey(version: string | undefined, digest: string | undefined | null): string | undefined {
  return version ? `${version}@${digest ?? ""}` : undefined;
}

/** Whether `account` holds an explicit Orchestrator grant for `(version, digest)`.
 * Fails closed whenever account controls are unloaded, missing, or ungranted. */
export function orchestratorPresetAccepted(
  data: ControlledAccounts | undefined,
  account: string | undefined | null,
  version: string | undefined,
  digest: string | undefined | null,
): boolean {
  const key = generationGrantKey(version, digest);
  if (!key) return false;
  return loadedAccountControl(data, account)?.orchestrator_accepted_generations?.includes(key) === true;
}

/** Whether any admitted Antigravity account holds an Orchestrator grant for
 * `(version, digest)`, used by subscription-less directory default pickers. */
export function anyOrchestratorPresetAccepted(
  data: ControlledAccounts | undefined,
  version: string | undefined,
  digest: string | undefined | null,
): boolean {
  const key = generationGrantKey(version, digest);
  if (!key || data?.account_controls?.loaded !== true) return false;
  return data.account_controls.accounts.some(
    (control) =>
      control.provider_id === "antigravity" &&
      control.admitted &&
      control.orchestrator_accepted_generations?.includes(key) === true,
  );
}

/** `Nov 18, 14:05` in the viewer's locale. */
export function controlTime(ms: number): string {
  return new Date(ms).toLocaleString(undefined, { month: "short", day: "numeric", hour: "2-digit", minute: "2-digit" });
}

const STATE_LABELS: Record<string, string> = {
  verification_required: "Verification required",
  location_unsupported: "Location unsupported",
  rate_limited: "Rate limited",
  suspended: "Suspended",
  blocked: "Blocked",
  unknown_refusal: "Unknown refusal",
  needs_attention: "Needs attention",
};

const RATE_LIMIT_SCOPE_PREFIX = "rate_limited:";
const QUOTA_GROUP_LABELS: Record<string, string> = { gemini: "Gemini", claude_gpt: "Claude/GPT" };

/** The quota group a model draws on (`account_controls::quota_group`):
 * Antigravity meters Gemini and third-party (Claude, GPT) models separately. */
export function quotaGroup(model: string | undefined): string | undefined {
  const value = model?.trim().toLowerCase() ?? "";
  // Argon draws on a separate quota that no group tracks.
  if (value.includes("argon") || value.includes("orchestrator")) return undefined;
  if (value.startsWith("gemini")) return "gemini";
  if (value.startsWith("claude") || value.startsWith("gpt")) return "claude_gpt";
  return undefined;
}

/** The quota group a rate limit's reason holds for; undefined account-wide. */
export function rateLimitScope(reason: string | null | undefined): string | undefined {
  return reason?.startsWith(RATE_LIMIT_SCOPE_PREFIX) ? reason.slice(RATE_LIMIT_SCOPE_PREFIX.length) || undefined : undefined;
}

/** The account seen through each of its running quota holds, as the scoped
 * rate limit that hold is; undefined when the account-wide limit decides. An
 * account-wide hold comes first, then the group that waits longest. */
function heldLimits(control: AccountControl, now: number): AccountControl[] | undefined {
  const holds = control.quota_holds;
  if (!holds || (control.state !== "ok" && control.state !== "rate_limited")) return undefined;
  const limit = (reason: string, until: number): AccountControl => ({
    ...control, quota_holds: null, state: "rate_limited", reason, until_ms: until,
  });
  const wide = holds.account_wide_until_ms ?? 0;
  if (wide > now) return [limit("rate_limited", wide)];
  return Object.entries(holds.groups).filter(([, until]) => until > now).sort((a, b) => b[1] - a[1])
    .map(([group, until]) => limit(`${RATE_LIMIT_SCOPE_PREFIX}${group}`, until));
}

/** The limit a session of `model` waits for: with known holds the one of its
 * own group (an unknown model waits for all), otherwise the account's state. */
function applicableLimit(control: AccountControl, model: string | undefined, now: number): AccountControl | undefined {
  const held = heldLimits(control, now);
  if (!held) return control.state === "ok" || rateLimitNotApplicable(control, model, now) ? undefined : control;
  const group = quotaGroup(model);
  return held.find((limit) => {
    const scope = rateLimitScope(limit.reason);
    return scope === undefined || group === undefined || scope === group;
  });
}

/** Whether the account's rate limit is no reason for a session of `model`
 * to wait: it ended (the queue's own wait then says why it waits), or it
 * holds for another quota group (the Controller's dispatch gate decides the
 * same). */
function rateLimitNotApplicable(control: AccountControl, model: string | undefined, now: number): boolean {
  if (control.state !== "rate_limited") return false;
  const running = control.until_ms === null || control.until_ms === undefined || control.until_ms > now;
  if (!running) return true;
  const scope = rateLimitScope(control.reason);
  const group = quotaGroup(model);
  return scope !== undefined && group !== undefined && group !== scope;
}

/** The owner-facing text of a control reason code. */
export function controlReasonText(reason: string | null | undefined): string | undefined {
  if (!reason) return undefined;
  if (reason === "rate_limited") return "All models of this account";
  const scope = rateLimitScope(reason);
  if (scope === "gemini") return "Gemini models of this account · Claude and GPT models still run";
  if (scope === "claude_gpt") return "Claude and GPT models of this account · Gemini models still run";
  if (scope) return `${scope.replaceAll("_", " ")} models only`;
  if (reason.startsWith("policy_violation:")) return `A built-in tool ran (${reason.slice("policy_violation:".length)})`;
  if (reason.startsWith("login_rejected:")) return "Claude rejected this sign-in · Sign in again to resume";
  const known: Record<string, string> = {
    unknown_login_rejected: "Claude rejected this sign-in · Sign in again, then clear this hold",
    signed_in_again: "Resumed after a new sign-in",
    account_on_hold: "Anthropic put this account on hold",
    restored_from_backup: "Matrix was restored from a backup · Check this account, then clear this hold",
    owner_block: "Blocked by the owner",
    owner_unblock: "Unblocked by the owner",
    owner_clear: "Cleared by the owner",
    owner_send_after_rate_limit: "Resumed by an owner send",
    rate_limit_ended: "Resumed after the rate limit ended",
    unknown_refusal: "A turn ended without a classified backend outcome",
  };
  return known[reason] ?? reason.replaceAll("_", " ");
}

export type BadgeTone = "success" | "warning" | "error" | "default";
export interface StateBadge { label: string; tone: BadgeTone; detail?: string | undefined }

/** The card's state badge. `signIn` is the account's sign-in observation:
 * `signed_in`, `not_signed_in`, `pending` or unknown (undefined). Only an
 * affirmative observation shows "Signed in"; unknown or loading is neutral. */
export function accountStateBadge(control: AccountControl, signIn: "signed_in" | "not_signed_in" | "pending" | undefined, now = Date.now()): StateBadge {
  const held = heldLimits(control, now);
  const [longest, ...others] = held ?? [];
  if (longest && others.length > 0) {
    const label = [longest, ...others].reverse().map((limit) => accountStateBadge(limit, signIn, now).label).join(" · ");
    return { label, tone: "warning", detail: "Each model group resumes at its own time" };
  }
  if (longest) return accountStateBadge(longest, signIn, now);
  const detail = controlReasonText(control.reason);
  if (control.state === "ok") {
    if (signIn === "signed_in") return { label: "Signed in", tone: "success" };
    if (signIn === "not_signed_in") return { label: "Not signed in", tone: "warning" };
    if (signIn === "pending") return { label: "Sign-in not finished", tone: "warning" };
    return { label: "Sign-in unknown", tone: "default" };
  }
  if (control.state === "rate_limited") {
    // Known holds that all ended outrank a later end of the limit.
    const until = held ? undefined : control.until_ms ?? undefined;
    const scope = rateLimitScope(control.reason);
    const subject = scope ? `${QUOTA_GROUP_LABELS[scope] ?? scope} rate limited` : "Rate limited";
    return until !== undefined && until > now
      ? { label: `${subject} until ${controlTime(until)}`, tone: "warning", detail }
      : { label: "Rate limit ended · resumes with the next prompt", tone: "warning", detail };
  }
  const label = STATE_LABELS[control.state] ?? "Unknown refusal";
  const tone: BadgeTone = control.state === "blocked" || control.state === "suspended" ? "error" : "warning";
  return { label, tone, detail };
}

export interface ControlActions {
  clear: boolean; block: boolean; unblock: boolean; logout: boolean; stopUnits: boolean;
}

/** Whether this controlled account requires Service admission (`admit`/`unadmit`). */
export function controlRequiresAdmission(control: Pick<AccountControl, "requires_admission">): boolean {
  return control.requires_admission ?? true;
}

/** Whether this controlled account supports history-preserving kill-switch logout. */
export function controlSupportsLogout(control: Pick<AccountControl, "requires_admission" | "supports_logout">): boolean {
  return control.supports_logout ?? controlRequiresAdmission(control);
}

/** Which owner actions the card offers now (the Controller rechecks each). */
export function controlActions(control: AccountControl, now = Date.now()): ControlActions {
  const blocked = control.state === "blocked";
  const logout = control.logout;
  const loggedOutThisBlock = logout !== undefined && logout !== null && logout.revision === control.revision &&
    ["pending", "signed_out", "not_signed_in"].includes(logout.state);
  return {
    clear: control.actions?.clear ?? ((control.state !== "ok" && !blocked) || (heldLimits(control, now)?.length ?? 0) > 0),
    block: !blocked && (control.actions?.block ?? true),
    unblock: blocked,
    logout: controlSupportsLogout(control) &&
      (control.shared_sign_in === true || (blocked && control.stop_confirmed && !loggedOutThisBlock)),
    stopUnits: control.fences.some((fence) => fence.state !== "confirmed"),
  };
}

/** The owner-facing line of the kill switch's logout. */
export function logoutStatus(logout: AccountLogout | null | undefined): string | undefined {
  if (!logout) return undefined;
  const offline = logout.targets.filter((target) => target.state === "pending").map((target) => target.machine_id);
  switch (logout.state) {
    case "pending": return `Signing out · waiting for ${offline.join(", ") || "the Machine"}`;
    case "removing": return `Removing the sign-in from ${offline.join(", ") || "a Machine"}`;
    case "signed_out": return "Signed out · history kept";
    case "partially_signed_out": return "Signed out on some Machines · history kept";
    case "not_signed_in": return "Nothing to sign out: no Machine was signed in";
    case "failed": return "Sign-out failed on a Machine";
    case "unconfirmed": return "Sign-out outcome is unknown on a Machine";
    case "cancelled": return "Sign-out cancelled: the account was unblocked first";
    default: return `Sign-out ${logout.state.replaceAll("_", " ")}`;
  }
}

/** Why a new session cannot use this named-only account, if it cannot:
 * only admitted, signed-in, `ok` accounts are choosable. Any number of
 * sessions may run one account concurrently. */
export function pickerUnavailableReason(control: AccountControl | undefined, loginReason: string | undefined, now = Date.now()): string | undefined {
  if (!control) return "Account state not loaded";
  if (!control.admitted) return "Not admitted for sessions";
  const held = heldLimits(control, now);
  if (held) {
    // The account stays usable while one of its quota groups runs.
    const usable = !held.some((limit) => rateLimitScope(limit.reason) === undefined) && held.length < Object.keys(QUOTA_GROUP_LABELS).length;
    const badge = accountStateBadge(control, undefined, now);
    return usable ? loginReason : [badge.label, badge.detail].filter(Boolean).join(" · ");
  }
  // A rate limit of one quota group leaves the account usable for the other.
  if (control.state === "rate_limited" && rateLimitScope(control.reason) !== undefined) return loginReason;
  if (control.state !== "ok") {
    const badge = accountStateBadge(control, undefined, now);
    return badge.detail && control.state !== "blocked" ? `${badge.label} · ${badge.detail}` : badge.label;
  }
  return loginReason;
}

export interface ParkedReason {
  text: string;
  /** An uncertain target effect needs the owner's acknowledgement. */
  uncertain?: UncertainEffect | undefined;
}

const WAIT_PREFIX = "Waiting for resources: ";

/** What an uncertain effect's method was and how the owner checks it
 * (docs/uncertain-effect-recovery.md, L4). The method is shown as reported. */
export function uncertainEffectGuidance(method: string): { what: string; check: string } {
  switch (method) {
    case "process/terminate": return { what: "a command's stop", check: "Check whether the command is still running before continuing." };
    case "process/read": return { what: "a command's output", check: "Check the command's result (the files it writes, or run it again if it is read-only)." };
    case "process/start": return { what: "a command's start", check: "Check whether the command ran or still runs before starting it again." };
    case "file publish":
    case "fs/writeFile": return { what: "a file write", check: "Read the file to see whether the change applied." };
    case "fs/remove":
    case "fs/copy":
    case "fs/createDirectory": return { what: "a file system change", check: "Check the path to see whether the change applied." };
    case "tools/call": return { what: "a tool call", check: "Check what the tool was asked to change." };
    default: return { what: `a ${method} request`, check: "Check the target in the workspace." };
  }
}

/** Why a session of a governed account cannot send now. `wait` is the
 * session's server-reported resource wait (the parked queue's reason). A wait
 * the server says ends by itself is none of the account's business: the
 * session itself shows it (`resourceWait.ts`). */
export function sessionParkedReason(
  control: AccountControl | undefined, session: string, wait: string | undefined, now = Date.now(), model?: string,
  kind?: ResourceWaitKind,
): ParkedReason | undefined {
  const uncertain = control?.uncertain_effects.find((effect) => effect.session_id === session);
  if (uncertain) {
    const { what, check } = uncertainEffectGuidance(uncertain.method);
    return { text: `The outcome of ${what} (${uncertain.method}) is unknown. ${check} Then acknowledge it to resume.`, uncertain };
  }
  // The server gives turns only to an open account; this snapshot may be older.
  if (wait && kind === "start_turn") return undefined;
  if (control && !control.admitted) return { text: "This account is not admitted for sessions." };
  const limit = control && applicableLimit(control, model, now);
  if (limit) {
    const badge = accountStateBadge(limit, undefined, now);
    // The detail says the other group still runs: not while it is held too.
    const detail = (heldLimits(control, now)?.length ?? 0) > 1 ? undefined : badge.detail;
    return { text: detail ? `${badge.label} · ${detail}` : badge.label };
  }
  if (wait && !kind) return { text: wait.startsWith(WAIT_PREFIX) ? wait.slice(WAIT_PREFIX.length) : wait };
  return undefined;
}

/** The text of a refused control action. */
export function controlErrorText(code: string | undefined): string {
  switch (code) {
    case "confirmation_required": return "Confirm the action first.";
    case "account_not_blocked": return "Block the account first.";
    case "account_stop_unconfirmed": return "Wait until every unit of the account is confirmed stopped.";
    case "account_blocked_use_unblock": return "Use Unblock for a blocked account.";
    case "expected_revision_required":
    case "revision_conflict": return "The account changed. Review its refreshed state and try again.";
    case "permission_denied": return "Only the Service owner can change admission.";
    case "no_uncertain_effect": return "Nothing is waiting for acknowledgement.";
    case "uncertain_effect_changed": return "Another uncertain effect arrived. Review it before acknowledging.";
    case "no_unconfirmed_fences": return "No unconfirmed stop fences to retry. Use Block to stop active units.";
    case "action_unsupported": return "This control action is not supported for this provider.";
    case "account_blocked": return "This account is blocked by its owner.";
    case "outcome_unknown": return "The outcome is not confirmed. Check the account before retrying.";
    default: return "This action is unavailable. Check the account’s current status.";
  }
}

export type ControlAction = "admit" | "unadmit" | "clear" | "block" | "unblock" | "stop_units" | "logout";

/** The request body of one control action. */
export function controlRequest(action: ControlAction, control: AccountControl): { action: ControlAction; expected_revision?: number; confirm?: boolean } {
  if (action === "clear" || action === "unblock") return { action, expected_revision: control.revision };
  if (action === "block" || action === "logout") return { action, confirm: true };
  return { action };
}

async function post(path: string, body: unknown): Promise<void> {
  const response = await apiFetchStatus(path, {
    method: "POST", headers: { "Content-Type": "application/json" }, signal: productSessionSignal(), body: JSON.stringify(body),
  });
  if (response.ok) return;
  const value = await apiFetchJson(response).catch(() => null) as { error?: { code?: string } } | null;
  throw new Error(controlErrorText(value?.error?.code));
}

export function postAccountControl(account: string, action: ControlAction, control: AccountControl): Promise<void> {
  return post(`/api/provider-accounts/${encodeURIComponent(account)}/controls`, controlRequest(action, control));
}

export function acknowledgeUncertainEffect(session: string, sequence: number): Promise<void> {
  return post(`/api/sessions/${encodeURIComponent(session)}/uncertain-effect/acknowledge`, { sequence });
}

/** The sign-in state of an account from its cached usage observation
 * (`/api/provider-accounts/usage`), never a Provider request. */
export function signInObservation(observation: { reason?: string | undefined; available?: boolean | undefined; signed_in?: boolean | undefined } | undefined): "signed_in" | "not_signed_in" | "pending" | undefined {
  if (!observation) return undefined;
  // The server's verified native login, reported also when the Provider has
  // no usage collector (Antigravity): sign-in is independent of quota.
  if (observation.signed_in === true) return "signed_in";
  if (observation.reason === "native_login_required" || observation.reason === "native_login_outdated") return "not_signed_in";
  if (observation.reason === "native_login_pending") return "pending";
  // Only the server's resolved native login is evidence of a sign-in; any
  // other refusal (disabled, unavailable, an unknown code) proves nothing.
  return observation.available === true ? "signed_in" : undefined;
}

/** One line of the account's quota for its controls card: each quota row's
 * remaining share, or why there is none. The full bars and reset times live
 * on the account's usage card. */
export function accountUsageSummary(observation: {
  usage?: ProviderUsage | null | undefined; message?: string | undefined; refreshing?: boolean | undefined;
} | undefined): string {
  const limits = usageLimits(observation?.usage ?? undefined);
  if (limits.length > 0) {
    return `Usage · ${limits.map((limit) => `${limit.label.replace(/ · Usage limit$/, "")} ${String(limit.remaining)}% left`).join(" · ")}`;
  }
  if (observation?.refreshing) return "Usage · Refreshing…";
  return `Usage · ${observation?.message ?? "Not available"}`;
}

/** The uncertain effect an acknowledgement sheet was opened for. */
export interface AcknowledgementTarget { session: string; method: string; sequence: number }

/** What the open sheet may acknowledge: exactly the effect the owner was
 * shown when it opened, and only while it is still the session's current
 * effect. `undefined` once the session or the effect changed. */
export function acknowledgementTarget(
  captured: AcknowledgementTarget | undefined, session: string, current: UncertainEffect | undefined,
): AcknowledgementTarget | undefined {
  if (!captured || !current) return undefined;
  return captured.session === session && captured.method === current.method && captured.sequence === current.sequence
    ? captured : undefined;
}
