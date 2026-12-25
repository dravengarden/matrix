import { apiFetch, apiFetchJson } from "../api/httpClient";
/** Typed client for the Controller's Machine browser routes under
 * `/api/provider-accounts/{account}/browser*`, the shapes they answer with and
 * the people-facing text for refusal codes and lifecycle reasons. Codes stay in
 * the API for agents and diagnostics; unknown future codes fall back to a
 * neutral text. See docs/machine-browser.md, "Controller routes and authority"
 * and "Implementation notes". */

export const BROWSER_STATES = [
  "hibernated",
  "starting",
  "detached",
  "attached",
  "stopping",
] as const;
export type BrowserState = (typeof BROWSER_STATES)[number];
/** Chromium's device scale factor, fixed for the life of an incarnation. */
export type BrowserScale = 1 | 2;

export interface BrowserInstance {
  account_id: string;
  instance_id: string;
  incarnation: number;
}

/** The exact browser the owner is shown: one account may have browsers on
 * several Machines, and every instance-scoped request and the viewer name
 * the Machine and instance (incarnation included) taken from the displayed
 * state, never "whatever runs now". */
export interface BrowserTarget {
  machine_id: string;
  instance: BrowserInstance;
}

/** One Machine observation (`machine_browser::StateEvent`). */
export interface BrowserStateEvent {
  request_id?: string;
  instance: BrowserInstance;
  state: BrowserState;
  reason?: string;
  geometry?: { width: number; height: number };
  scale?: number;
  deadline_ms?: number;
  attachment_id?: string;
  snapshot_generation?: number;
  snapshot_at_ms?: number;
  profile_revision?: number;
  unsaved_state_lost?: boolean;
  observed_at_ms: number;
}

export interface BrowserPlacement {
  account_id: string;
  machine_id: string;
  instance_id: string;
  profile_revision: number;
  last_open_ms: number;
}

/** `GET .../browser`: the latest observation, the durable placements and the
 * admission refusal (`machine_browser_not_enabled`, `browser_not_enabled`,
 * `account_unavailable`), or null when the owner may operate the browser. */
export interface BrowserRead {
  machine_id: string | null;
  state: BrowserStateEvent | null;
  placements: BrowserPlacement[];
  restricted_placements?: string[];
  pinned?: boolean;
  pinned_machine?: string | null;
  guarded_machines?: string[];
  admission: string | null;
  /** The account has no placement and no native credentials anywhere
   * (never signed in): its first open names a Machine the owner chose. */
  choose_machine?: boolean;
  /** Connected Machines that can run a browser now, the choices offered. */
  capable_machines?: { machine_id: string }[];
  /** The browser identity the card uses now (`own`, or a share at a
   * membership revision); a reset names the one observed. */
  browser_identity?: string;
  /** The shared profile the card uses, with every member it serves. */
  share?: BrowserReadShare | null;
  /** Whether this Controller accepts `expected_browser` on `/browser/navigate`
   * and enforces it under the share fence. */
  navigate_identity_fenced?: boolean;
}

export interface BrowserReadShare {
  share_id: string;
  label: string;
  revision: number;
  members: { family: string; account_id: string }[];
}

function validReadShare(value: unknown): value is BrowserReadShare {
  return (
    record(value) &&
    text(value.share_id) &&
    typeof value.label === "string" &&
    typeof value.revision === "number" &&
    Array.isArray(value.members) &&
    value.members.every(
      (member) => record(member) && text(member.family) && text(member.account_id),
    )
  );
}

/** Every lifecycle route answers with the Machine's observation. */
export interface BrowserResult {
  machine_id: string;
  state: BrowserStateEvent;
  /** The browser identity the command acted on (newer Services). */
  browser_identity?: string;
}

export interface BrowserViewport {
  width: number;
  height: number;
  scale: BrowserScale;
}

/** Wire bounds from `components/wire/src/machine_protocol/machine_browser.rs`. */
export const VIEWPORT_LIMITS = { minWidth: 320, minHeight: 480, maxDimension: 4096 } as const;

const ID = /^[A-Za-z0-9_-]{1,128}$/;

function record(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}
function text(value: unknown): value is string {
  return typeof value === "string" && value.length > 0;
}
function id(value: unknown): value is string {
  return typeof value === "string" && ID.test(value);
}
function integer(value: unknown): value is number {
  return typeof value === "number" && Number.isSafeInteger(value);
}
function count(value: unknown): value is number {
  return integer(value) && value >= 0;
}
function optional<T>(
  value: unknown,
  valid: (value: unknown) => value is T,
): value is T | undefined {
  return value === undefined || valid(value);
}

/** Whether an observation names a running or retained instance. The
 * Machine answers a query for a stopped browser and every reset with
 * `instance_id: ""` and `incarnation: 0` (`hibernated`), and a query while an
 * unconfirmed unit of unknown owner exists or its inventory is pending the
 * same way as `stopping` (reason `busy`); neither carries an instance to
 * command. */
export function namesInstance(state: BrowserStateEvent): boolean {
  return state.instance.instance_id !== "";
}

function validInstance(instance: Record<string, unknown>, state: unknown): boolean {
  // A standalone browser (chg-9c8gx3) names its instance by `browser_id`;
  // the viewer stack treats either as the opaque subject id it is shown.
  if (instance.account_id === undefined && id(instance.browser_id)) {
    instance.account_id = instance.browser_id;
    delete instance.browser_id;
  }
  if (!id(instance.account_id) || !count(instance.incarnation)) return false;
  if (instance.instance_id === "") {
    return (state === "hibernated" || state === "stopping") && instance.incarnation === 0;
  }
  return id(instance.instance_id);
}

export function validBrowserState(value: unknown): value is BrowserStateEvent {
  if (!record(value) || !record(value.instance)) return false;
  const { instance, geometry } = value;
  return (
    validInstance(instance, value.state) &&
    typeof value.state === "string" &&
    (BROWSER_STATES as readonly string[]).includes(value.state) &&
    optional(value.request_id, text) &&
    optional(value.reason, text) &&
    (geometry === undefined ||
      (record(geometry) && count(geometry.width) && count(geometry.height))) &&
    optional(value.scale, count) &&
    optional(value.deadline_ms, integer) &&
    optional(value.attachment_id, text) &&
    optional(value.snapshot_generation, count) &&
    optional(value.snapshot_at_ms, integer) &&
    optional(value.profile_revision, count) &&
    (value.unsaved_state_lost === undefined || typeof value.unsaved_state_lost === "boolean") &&
    integer(value.observed_at_ms)
  );
}

function validPlacement(value: unknown): value is BrowserPlacement {
  return (
    record(value) &&
    id(value.account_id) &&
    text(value.machine_id) &&
    id(value.instance_id) &&
    count(value.profile_revision) &&
    integer(value.last_open_ms)
  );
}

export function validBrowserRead(value: unknown): value is BrowserRead {
  return (
    record(value) &&
    (value.machine_id === null || text(value.machine_id)) &&
    (value.state === null || validBrowserState(value.state)) &&
    (value.admission === null || text(value.admission)) &&
    Array.isArray(value.placements) &&
    value.placements.every(validPlacement) &&
    (value.restricted_placements === undefined ||
      (Array.isArray(value.restricted_placements) && value.restricted_placements.every(text))) &&
    (value.pinned === undefined || typeof value.pinned === "boolean") &&
    (value.pinned_machine == null || text(value.pinned_machine)) &&
    (value.guarded_machines === undefined ||
      (Array.isArray(value.guarded_machines) && value.guarded_machines.every(text))) &&
    (value.choose_machine === undefined || typeof value.choose_machine === "boolean") &&
    (value.capable_machines === undefined ||
      (Array.isArray(value.capable_machines) &&
        value.capable_machines.every((machine) => record(machine) && text(machine.machine_id)))) &&
    (value.browser_identity === undefined || text(value.browser_identity)) &&
    (value.share === undefined || value.share === null || validReadShare(value.share)) &&
    (value.navigate_identity_fenced === undefined ||
      typeof value.navigate_identity_fenced === "boolean")
  );
}

export function validBrowserResult(value: unknown): value is BrowserResult {
  return record(value) && text(value.machine_id) && validBrowserState(value.state);
}

/** A fixed remote screen mode. The remote is never resized to the device:
 * like a hardware display it runs one of a few ordinary modes at scale 1, and
 * the viewer scales and letterboxes it into whatever frame it has (the neko
 * model; docs/machine-browser.md, "Viewer (core web)"). */
export interface ScreenMode {
  width: number;
  height: number;
}

/** Pointer screens, smallest first: the largest that fits the frame at
 * DPR 1 is used, never less than the first. */
export const DESKTOP_MODES: readonly ScreenMode[] = [
  { width: 1280, height: 800 },
  { width: 1440, height: 900 },
  { width: 1920, height: 1080 },
];
/** Touch devices held upright: a 9:16 HD portrait screen. Narrower than the
 * common 768 px tablet breakpoint, so sites lay out for a phone, and close
 * to a phone frame's aspect, so little of the frame is letterbox. */
export const PORTRAIT_MODE: ScreenMode = { width: 720, height: 1280 };
/** Touch devices on their side: 16:9 HD. */
export const LANDSCAPE_MODE: ScreenMode = { width: 1280, height: 720 };

/** How the viewer's device is used now; see `inputProfile.ts`. */
export interface ScreenClass {
  /** Touch input (neko's media-query rule) rather than a mouse. */
  touch: boolean;
  /** The device is held upright (screen orientation, not the frame, so the
   * soft keyboard never flips it). */
  portrait: boolean;
}

function screenMode(cssWidth: number, cssHeight: number, screen: ScreenClass): ScreenMode {
  if (screen.touch) return screen.portrait ? PORTRAIT_MODE : LANDSCAPE_MODE;
  const width = Number.isFinite(cssWidth) ? cssWidth : 0;
  const height = Number.isFinite(cssHeight) ? cssHeight : 0;
  let chosen = DESKTOP_MODES[0] as ScreenMode;
  for (const mode of DESKTOP_MODES) {
    if (mode.width <= width && mode.height <= height) chosen = mode;
  }
  return chosen;
}

/** Every new incarnation runs at an ordinary desktop DPR. */
export const PREFERRED_SCALE: BrowserScale = 1;

/** The framebuffer to request for a frame of `cssWidth` x `cssHeight` CSS
 * pixels: a fixed mode for the device class and orientation, always at
 * scale 1, held within the wire bounds. */
export function browserViewport(
  cssWidth: number,
  cssHeight: number,
  screen: ScreenClass,
): BrowserViewport {
  const mode = screenMode(cssWidth, cssHeight, screen);
  const bound = (value: number, min: number): number =>
    Math.min(VIEWPORT_LIMITS.maxDimension, Math.max(min, value));
  return {
    width: bound(mode.width, VIEWPORT_LIMITS.minWidth),
    height: bound(mode.height, VIEWPORT_LIMITS.minHeight),
    scale: PREFERRED_SCALE,
  };
}

/** Whether two requested framebuffers differ (a mode change to send). */
export function viewportChanged(
  previous: { width: number; height: number },
  next: { width: number; height: number },
): boolean {
  return previous.width !== next.width || previous.height !== next.height;
}

function accountPath(account: string): string {
  return `/api/provider-accounts/${encodeURIComponent(account)}`;
}

/** Where a browser's routes live: an account's (`/api/provider-accounts/{id}/browser`)
 * or a standalone browser's (`/api/browsers/{id}`). The viewer stack only
 * needs the stream path; everything else is the owning surface's API. */
export interface BrowserEndpoint {
  readonly streamPath: string;
}

export function accountBrowserEndpoint(account: string): BrowserEndpoint {
  return { streamPath: `${accountPath(account)}/browser/stream` };
}

export function standaloneBrowserEndpoint(browserId: string): BrowserEndpoint {
  return { streamPath: `/api/browsers/${encodeURIComponent(browserId)}/stream` };
}

/** The viewer WebSocket for exactly `target`; the Controller refuses it
 * (`browser_instance_changed`) once that Machine runs another instance or
 * incarnation. The device proof must sign this exact URL. */
export function browserStreamUrl(
  /** An account id (its account browser) or any browser's endpoint. */
  endpoint: string | BrowserEndpoint,
  target: BrowserTarget,
  viewport: BrowserViewport,
  takeover: boolean,
  origin: { protocol: string; host: string } = globalThis.location,
): string {
  const params = new URLSearchParams({
    machine_id: target.machine_id,
    instance_id: target.instance.instance_id,
    incarnation: String(target.instance.incarnation),
    width: String(viewport.width),
    height: String(viewport.height),
    scale: String(viewport.scale),
  });
  if (takeover) params.set("takeover", "true");
  const protocol = origin.protocol === "https:" ? "wss:" : "ws:";
  const { streamPath } = typeof endpoint === "string" ? accountBrowserEndpoint(endpoint) : endpoint;
  return `${protocol}//${origin.host}${streamPath}?${params.toString()}`;
}

export class MachineBrowserError extends Error {
  readonly code: string;
  readonly status: number;
  constructor(code: string, status: number) {
    super(browserErrorText(code));
    this.name = "MachineBrowserError";
    this.code = code;
    this.status = status;
  }
}

export type BrowserFetch = (input: string, init: RequestInit) => Promise<Response>;

export interface MachineBrowserApi {
  /** `machine` keeps the read on the Machine the panel shows while that
   * Machine still holds the account's browser. */
  read(account: string, signal: AbortSignal, machine?: string): Promise<BrowserRead>;
  /** `machine` opens only on that Machine (a restart reopens where it
   * stopped); the Controller refuses rather than choose another one. */
  open(
    account: string,
    dataset: string,
    viewport: BrowserViewport,
    signal: AbortSignal,
    machine?: string,
    /** Open only while the card uses this browser identity (a restart's
     * reopen); the Service refuses another with `browser_identity_changed`. */
    expectedBrowser?: string,
  ): Promise<BrowserResult>;
  /** Navigate exactly `target` to an owner-supplied `https` URL. With
   * `attachmentId`, the Machine navigates only while that attachment is the
   * instance's current one (never a replacement viewer's page). With
   * `expectedBrowser`, the Service also checks the card's browser identity
   * under the share fence before dispatch (`browser_identity_changed`). */
  navigate(
    account: string,
    dataset: string,
    target: BrowserTarget,
    url: string,
    signal: AbortSignal,
    attachmentId?: string,
    expectedBrowser?: string,
  ): Promise<BrowserResult>;
  hibernate(
    account: string,
    dataset: string,
    target: BrowserTarget,
    signal: AbortSignal,
  ): Promise<BrowserResult>;
  snapshot(
    account: string,
    dataset: string,
    target: BrowserTarget,
    signal: AbortSignal,
  ): Promise<BrowserResult>;
  /** Profile revisions are per Machine: the revision is checked only on
   * `machine`, the Machine whose profile the panel shows. */
  reset(
    account: string,
    dataset: string,
    machine: string,
    expectedProfileRevision: number,
    signal: AbortSignal,
    /** The browser identity the reset was confirmed for (`browser_identity`). */
    expectedBrowser?: string,
    retirePlacement?: boolean,
  ): Promise<BrowserResult>;
}

/** Only the wire fields: `InstanceRef` rejects unknown keys. */
function targetBody(target: BrowserTarget): { machine_id: string; instance: BrowserInstance } {
  const { instance } = target;
  return {
    machine_id: target.machine_id,
    instance: {
      account_id: instance.account_id,
      instance_id: instance.instance_id,
      incarnation: instance.incarnation,
    },
  };
}

export function createMachineBrowserApi(
  fetchImpl: BrowserFetch = (input, init) => apiFetch(input, init),
): MachineBrowserApi {
  async function call<T>(
    path: string,
    init: RequestInit,
    signal: AbortSignal,
    valid: (value: unknown) => value is T,
  ): Promise<T> {
    const response = await fetchImpl(path, { ...init, cache: "no-store", signal });
    let body: unknown = null;
    try {
      body = await apiFetchJson(response);
    } catch {
      body = null;
    }
    if (!response.ok) {
      const code =
        record(body) && record(body.error) && text(body.error.code)
          ? body.error.code
          : `http_${response.status}`;
      throw new MachineBrowserError(code, response.status);
    }
    if (!valid(body)) throw new MachineBrowserError("invalid_response", response.status);
    return body;
  }
  const post = (
    path: string,
    body: Record<string, unknown>,
    signal: AbortSignal,
  ): Promise<BrowserResult> =>
    call(
      path,
      {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify(body),
      },
      signal,
      validBrowserResult,
    );
  return {
    read: (account, signal, machine) =>
      call(
        `${accountPath(account)}/browser${
          machine ? `?${new URLSearchParams({ machine_id: machine }).toString()}` : ""
        }`,
        { method: "GET" },
        signal,
        validBrowserRead,
      ),
    open: (account, dataset, viewport, signal, machine, expectedBrowser) =>
      post(
        `${accountPath(account)}/browser/open`,
        {
          dataset,
          ...viewport,
          ...(machine ? { machine_id: machine } : {}),
          ...(expectedBrowser === undefined ? {} : { expected_browser: expectedBrowser }),
        },
        signal,
      ),
    navigate: (account, dataset, target, url, signal, attachmentId, expectedBrowser) =>
      post(
        `${accountPath(account)}/browser/navigate`,
        {
          dataset,
          ...targetBody(target),
          url,
          ...(attachmentId === undefined ? {} : { attachment_id: attachmentId }),
          ...(expectedBrowser === undefined ? {} : { expected_browser: expectedBrowser }),
        },
        signal,
      ),
    hibernate: (account, dataset, target, signal) =>
      post(`${accountPath(account)}/browser/hibernate`, { dataset, ...targetBody(target) }, signal),
    snapshot: (account, dataset, target, signal) =>
      post(`${accountPath(account)}/browser/snapshot`, { dataset, ...targetBody(target) }, signal),
    reset: (
      account,
      dataset,
      machine,
      expectedProfileRevision,
      signal,
      expectedBrowser,
      retirePlacement,
    ) =>
      post(
        `${accountPath(account)}/browser/reset`,
        {
          dataset,
          machine_id: machine,
          expected_profile_revision: expectedProfileRevision,
          ...(retirePlacement ? { retire_placement: true } : {}),
          ...(expectedBrowser === undefined ? {} : { expected_browser: expectedBrowser }),
        },
        signal,
      ),
  };
}

export const machineBrowserApi: MachineBrowserApi = createMachineBrowserApi();

const ERROR_TEXT: Record<string, string> = {
  browser_retirement_pending: "This profile cannot reopen while its retirement is pending.",
  browser_machine_restricted: "This browser can run only on a Machine pinned for its Provider.",
  browser_destination_guard_unavailable: "This Machine cannot enforce the required browser policy.",
  machine_browser_not_enabled: "Machine browsers are not enabled on this Matrix Service.",
  browser_not_enabled: "The browser is not enabled for this account.",
  account_unavailable: "This account is unavailable.",
  browser_key_required:
    "Open the browser from its account card; the shared default identity has none.",
  machine_unavailable: "No connected Machine can run this account’s browser right now.",
  browser_host_requirements:
    "The Machine holding this account does not meet the browser host requirements.",
  browser_not_running: "The browser is not running. Open it first.",
  browser_not_placed:
    "This account's browser lives on the Machine that holds its sign-in, not on this one.",
  browser_attached: "Another viewer is attached to this browser.",
  browser_instance_changed:
    "The browser on this Machine changed since it was shown. Check its current state and retry.",
  browser_attach_refused: "The Machine refused the attachment. Check the browser state and retry.",
  browser_attach_failed: "The Machine did not answer the attachment request.",
  browser_open_failed: "The browser could not be opened on the Machine.",
  browser_machine_unavailable:
    "The browser’s Machine is not connected or cannot run browsers right now; it was not opened elsewhere.",
  browser_restart_unconfirmed:
    "The browser did not confirm that it stopped, so it was not reopened. Check its state and retry.",
  browser_command_failed: "The Machine did not confirm the command.",
  dataset_changed: "Your Matrix account data changed. Reload before continuing.",
  invalid_viewport: "This screen size is outside the supported range.",
  invalid_argument: "The Service did not accept the request.",
  unavailable: "The Service is temporarily unavailable.",
  resize_failed: "The Machine did not apply the new screen size.",
  account_revoking: "This account is being revoked; its browser profile is deleted with it.",
  browser_share_changed:
    "This card's shared browser changed (it left the group or the group was deleted). Reopen it from the card.",
  browser_share_family_conflict:
    "This shared browser would hold two accounts of one kind, so it was not opened.",
  browser_share_family_unknown:
    "A member of this shared browser has no known account family, so it was not opened.",
  browser_member_required: "Open a shared browser from one of its cards.",
  browser_share_family_bound:
    "Another account of this kind used this group's browser profile. Reset the group's profile (or delete and recreate the group) before adding this one.",
  browser_share_family_drift:
    "An account of this group changed its kind since it used the profile. Reset the group's profile, or delete the group, before using it.",
  browser_share_machine_unsupported:
    "This group's browser lives (or would start) on a Machine that cannot host one of its accounts. An account that signs in only over IPv4 (such as Antigravity) needs a Machine that enforces IPv4-only browsers, and an account that signs in only on its own Machine needs its Provider installed and allowed there. Keep this account's own browser, or use a group whose browser is on a Machine that meets these.",
  browser_share_machine_unknown:
    "Matrix could not confirm right now whether this group's browser Machine can host it (the Machine may be offline). Nothing changed; try again shortly.",
  browser_share_reset_pending:
    "A reset of this group's browser profile has not finished yet. Membership changes wait until it does; try again shortly.",
  browser_identity_changed:
    "This card's browser changed (it joined or left a shared group) since you confirmed. Check it and retry.",
  browser_navigation_pending:
    "A browser navigation on this profile has not finished yet. Membership changes wait until it settles; try again shortly.",
  browser_navigate_identity_unsupported:
    "Update the Matrix Controller before opening account-bound links in this browser.",
  invalid_response: "The Service answered in an unexpected shape.",
};

/** Text for an admission or refusal code; HTTP-only failures name the status. */
export function browserErrorText(code: string | null | undefined): string {
  if (code && ERROR_TEXT[code]) return ERROR_TEXT[code];
  const http = code === undefined || code === null ? null : /^http_(\d{3})$/.exec(code);
  if (http) return `The Service answered with HTTP ${http[1]}.`;
  return "The browser request did not succeed.";
}

const REASON_TEXT: Record<string, string> = {
  not_available: "Browsers are not available on this Machine.",
  host_requirements: "This Machine does not meet the browser host requirements.",
  sandbox_unavailable: "The browser sandbox is unavailable on this Machine.",
  confinement_unverified:
    "The remote Machine could not verify browser authorization or isolation. Ask the operator to check the browser policy on the Controller and Machine.",
  listener_detected: "The browser opened a network listener and was stopped.",
  storage_exceeded: "The browser profile exceeded its storage budget.",
  profile_newer_than_runtime:
    "The saved profile was written by a newer browser. Reset the profile to continue.",
  superseded: "A newer instance replaced this one.",
  // Retired sign-in reasons an older Machine may still report.
  login_ended: "An older Machine stopped this browser with its sign-in.",
  login_mismatch: "An older Machine refused this browser for a sign-in.",
  deadline: "The browser reached its maximum running time.",
  grace: "Nobody was attached, so the browser was hibernated.",
  reclaim: "The Machine needed this browser’s resources for other work and hibernated it.",
  revoked: "The account was revoked.",
  disabled: "The browser was disabled for this account.",
  owner_request: "Hibernated on request.",
  capacity:
    "Every browser slot on this Machine is in use. Close a browser that is open there, or retry in a moment.",
  memory:
    "The Machine has no memory headroom for a browser right now. It frees up as other work on that Machine finishes; retry in a moment.",
  busy: "Another browser operation for this account is still in progress.",
  failed: "The browser process failed.",
};

/** Text for a lifecycle reason; absent reasons give nothing to show. */
export function browserReasonText(reason: string | null | undefined): string | undefined {
  if (!reason) return undefined;
  return REASON_TEXT[reason] ?? "The Machine reported a reason this Matrix does not know yet.";
}

const STATE_LABEL: Record<BrowserState, string> = {
  hibernated: "Hibernated",
  starting: "Starting",
  detached: "Running, not attached",
  attached: "Attached",
  stopping: "Stopping",
};

export function browserStateLabel(state: BrowserState | null | undefined): string {
  return state ? STATE_LABEL[state] : "Never opened";
}
