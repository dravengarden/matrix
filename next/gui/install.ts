import { forgetTail } from "./tail.ts";
import { artifactPath, widgetPath, widgetRequest } from "./widgets.ts";
import { UiLogs } from "./uiLogs.ts";
import { OpenFirst } from "./openFirst.ts";
import { keepApproval, offerApproval } from "./approvalRecovery.ts";
import {guardPending} from "../install/prompt-guard.ts";
import {submitKey} from "./reviewSubmit.ts";
import { BrowserJournal, Delivery, ledger, type Decision, type SlowMessage } from "./dispatch.ts";
import { showLoginSteps } from "../install/login-guard.ts";
import { catalog, type Drawn, hosts } from "./providerMarks.ts";
import { labelled } from "./names.ts";
import { guardSheetOpening, phoneEdit, phonePin } from "../install/phone-guard.ts";
import { showMute, watchMute } from "./sessionMute.ts";
import { pageRequest } from "./pages.ts";
import { linkTarget, transcriptLink } from "./fileLinks.ts";
import { ReviewState } from "./reviewState.ts";
import { projectChecks } from "./checks.ts";
import { ExtensionManagement } from "./extensionManagement.ts";
const extensionManager = new ExtensionManagement();
import { automationRequest } from "./automations.ts";
import { operationalRead } from "./operations.ts";
import { located } from "./maintenance.ts";
let allBrowsers = false;
import { CheckoutReport } from "./checkouts.ts";
import { Timings } from "./timings.ts";
import { TrashClock } from "./trashClock.ts";
import { Library, sessionDraftRequest } from "./library.ts";
import { dismissPath, dismissCalls, visibleCalls } from "./callVisibility.ts";
import { stopCall, stopPath } from "./callStop.ts";
import { childPath } from "./children.ts";
import { documents, documentRequest } from "./documents.ts";
import { SessionTools } from "./sessionTools.ts";
import { Reader } from "./blocks.ts";
import { skillRequest } from "./skills.ts";
import { agentRequest } from "./agentCatalog.ts";
import { resources } from "./resources.ts";
import { followMachines, foregroundRead } from "./occupancy.ts";
import { dashboard, dashboardPath, snapshot } from "./dashboard.ts";
import { accountActionForPerson, settings, settingsOffers } from "./settings.ts";
import { initialInventory, sessionLogin } from "./sessionLogin.ts";
import { handoff } from "./handoff.ts";
import { linksOffered, linked } from "./linked.ts";
import { tasks, taskMethod } from "./tasks.ts";
import { reviews } from "./reviews.ts";
// Installed before the GUI bundle. Keep the original signed line and request
// bytes for the old service. The second login never authorizes that line.
import { array, record } from "../crates/service/contract.generated.ts";
import { away, Both, route, type Side, sides } from "./both.ts";
import { Creation, destination, refuse } from "./create.ts";
import { noneYet } from "./none.ts";
import { callRead } from "./called.ts";
import { checkoutRead } from "./checkout.ts";
import { inspect } from "./paths.ts";
import { readIdentity, sameOwner } from "./startPage.ts";
import { access, Saved, type Access } from "./shelf.ts";
import { findInConversation } from "../install/find-guard.ts";
import { Following } from "./following.ts";
import { Matrix, Pages } from "./line.ts";
import { Attachments } from "./uploads.ts";
import { newSession, Service, type Listings } from "./service.ts";
import type { Json } from "./wire.ts";

import { agents, duplicateOptions, accountProvider, options, placement, supported } from "./placements.ts";
import { logout, me, status } from "./address.ts";
import { Subscription, presence } from "./push.ts";
import { creationOpen, creationTitle, watchSessionMenus } from "../install/session-menu-guard.ts";
import { conversationPaint, screen } from "../install/prompt-guard.ts";
import { openingSession, PromptTarget } from "./promptTarget.ts";
import { Presses, withoutHolds } from "./pressed.ts";
import { untilOffered } from "./offers.ts";
import { dropCopies, dropScreen, PageLedger } from "./pageLedger.ts";
import { Waiting } from "./waiting.ts";
import { ReviewSubmit } from "./reviewSubmit.ts";
import { EarlierText } from "./earlierText.ts";
import { LATER, heldAction, folderTrashConfirmation } from "./held.ts";
import type { Edit, Edited } from "./queue.ts";
import { offered, type Change, type Changed } from "./manage.ts";
import { signedTransport } from "./proof.ts";
import { browserRequest, browsersOffered, browserStream, withBrowsers } from "./machineBrowser.ts";
import { deviceDataset, deviceRows, localTransport, openMain, validDataset } from "./off.ts";
const migrating = document.currentScript?.dataset["old"] !== "off";
const main = document.currentScript?.dataset["main"];
const integrity = document.currentScript?.dataset["integrity"];
let descriptor: Json | undefined;
let uiLogs = new UiLogs();
if (!migrating) localTransport();
else signedTransport(() => principal() !== undefined && saved().read("old") !== undefined);
import { movedAccounts } from "../install/claude-guard.ts";
const timings = new Timings(globalThis.fetch.bind(globalThis),
  /adapter-([0-9a-f]{12})/.exec(document.currentScript?.getAttribute?.("src") ?? "")?.[1] ?? "");
const network: typeof timings.fetch = migrating ? globalThis.fetch.bind(globalThis) : async (input, init) => {
  const reply = await timings.fetch(input, init);
  if (!active && watchFirst && (reply.ok || reply.status === 304) &&
      new URL(input instanceof Request ? input.url : input, location.href).origin === location.origin)
    globalThis.dispatchEvent(new Event("matrix:server-reached"));
  return reply;
};
const Native = globalThis.WebSocket;
/** The conversation of the address. The page takes it out before its line starts. */
const asked = !migrating && main && globalThis.location ? openingSession(new URL(location.href)) :
  globalThis.location?.search ? new URLSearchParams(location.search).get("session") ?? undefined : undefined;

// Plain text, like the refusals of the old server. The page shows it as it is.
const no = (error: string, status = 503): Response => new Response(error, { status });
let active: Line | undefined;
if (!migrating) watchMute((id, muted) => {
  const line = active;
  const matrix = line?.connected();
  if (!matrix || !record(choice) || choice["mute"] !== true) return;
  if (!matrix.reviewSessions().some(row => row.session === id)) return;
  void matrix.manage(id, { kind: "mute", muted }).then(result => {
    if (line === active && result.state !== "done") line?.tell(result.reason ?? LATER);
  }).catch(() => line?.tell("Mute unconfirmed. Check the session."));
});
const notices = new Subscription(call);
let recover: Matrix["recover"];
if (!migrating) Object.assign(globalThis, {
  matrixPromptRecovery(connect: (read: typeof screen) => Matrix["recover"]) {
    recover = connect(screen);
    Reflect.deleteProperty(globalThis, "matrixPromptRecovery");
  },
});
// A pending database write owns the only complete copy of a new file.
// Wait for the press and its editor clear as well as the draft writes.
async function storedBeforeReload(): Promise<void> {
  for (;;) {
    const ask: unknown = Reflect.get(globalThis, "matrixStored");
    if (typeof ask !== "function" || ask() === true) return;
    await new Promise(resolve => setTimeout(resolve, 50));
  }
}

async function anew(): Promise<void> {
  keepApproval(identity);
  active?.expired();
  await storedBeforeReload();
  presses.forget();
  dropScreen();
  location.reload();
}
// Keep the same directory order for every cursor of this page. The focus
// is only a sorting hint. All rows pass the usual authorization checks.
const firstSession = (() => {
  try { return asked ?? localStorage.getItem("matrix:active-session") ?? localStorage.getItem("cowboy:active-session") ?? undefined; }
  catch { return asked; }
})();
let listings: Listings = new Map();
let listProgress = 0;
const page: PageLedger = new PageLedger(saved, () => void anew());
/** Every answer passes here before anything of it is taken over. */
function same(reply: Response): void {
  const mark = migrating ? undefined : ledger(reply);
  if (mark && !page.learn(mark)) throw new Error("The service was restored.");
}
// The page asks at each press and stores the answer with the text.
const presses = new Presses();
if (!migrating && main !== undefined)
  Object.assign(globalThis, {
    matrixOfflineStop: async (session: string, operation: string, mark: string) => {
      if (!identity || !newSession(session) || state === "signed-out" || page.left ||
          mark !== page.mark || !mark || outgoing?.older) throw Error("Check sign-in and ledger");
      await new BrowserJournal().withdraw(identity,mark,session,operation);
    },
    matrixPress: (session: string) => {
      if (!newSession(session)) return;
      return { ...presses.press(session), ...(page.mark ? { ledger: page.mark } : {}) };
    },
    // Called once a row stands in the state of the page.
    matrixShown: (session: string, hold: unknown) => presses.see(session, hold),
    // The copies the page keeps by itself.
    matrixLedger: page,
    matrixCanSeek: (session: string) => active?.reading()?.canSeek(session) === true,
  });
const targetScreen = migrating || main === undefined ? undefined : new PromptTarget(() => descriptor?.["dataset_id"], () => outgoing?.mark);
if (targetScreen) targetScreen.kept = () => {
  // Before the live list arrives the cached owner can write to local storage.
  if (state === "signed-out" || (!returning && state !== "away" && navigator.onLine)) return;
  try {
    if (principal() === undefined) return;
    const rows = page.shelf.read("new") ?? [];
    const names: unknown = JSON.parse(identity ?? "null");
    const dataset = array(names) ? names[1] : undefined;
    return typeof dataset === "string" ? { dataset, rows } : undefined;
  } catch {
    return undefined;
  }
};
const waiting = new Waiting();
const reviewSubmit = new ReviewSubmit({
  identity: () => identity,
  connected: () => active?.connected(),
  tell: message => active?.tell(message),
});
const earlier = new EarlierText({
  keep: ({ session, text, content }, operation) =>
    active?.connected()?.keepText(session, operation, text, content),
  tell: (message) => active?.tell(message),
});
const library = new Library(call);
let docReader = new Reader();
const checkoutReport = new CheckoutReport(call);
Object.assign(globalThis, { matrixCheckoutReport: checkoutReport });
const trashClock = new TrashClock();
const timingTrash = () => !migrating && record(choice) &&
  (choice["delete_permanently"] === true || choice["empty_trash"] === true);
Object.assign(globalThis, {
  // The page then keeps every function in its place and holds what is missing.
  matrixOnlyNew: !migrating,
  matrixReviewOffer: (session: string, name: string) => active?.connected()?.reviewOffer(session, name) === true,
  matrixExtensions: (session: string) => active?.connected()?.checkout.extensions(session) === true,
  matrixRepository: (session: string) => active?.connected()?.checkout.repository(session) === true,
  matrixSettings: settings,
  matrixTimings: timings.monitor,
  matrixAccountAction: (account: unknown, action: unknown) => accountActionForPerson(account, action, call),
  matrixQueue: async (session: string, edit: Edit): Promise<Edited> =>
    (await active?.connected()?.edit(session, edit)) ?? { state: "refused", reason: away("new") },
  matrixManage: async (session: string, wish: Change): Promise<Changed> =>
    (await active?.connected()?.manage(session, wish)) ?? { state: "refused", reason: away("new") },
  matrixSteer: async (session: string, prompt: string, text: string, operation: string) => {
    const matrix = active?.connected();
    return matrix === undefined
      ? { state: "not_delivered", reason: away("new") }
      : matrix.steer(session, prompt, text, operation);
  },
});
/** A closed line carries no notice. Then the page shows the same words itself. */
function say(message: string): void {
  if (active?.readyState === Native.OPEN) return active.tell(message);
  globalThis.dispatchEvent(new CustomEvent("matrix-notice", { detail: message }));
}
function activate(line: Line): void {
  active = line;
  targetScreen?.reset();
}
let state: Access | undefined;
let expires = 0;
let timer: ReturnType<typeof setTimeout> | undefined;
/** When the service last confirmed this sign-in for a line that is not open yet. */
let confirmed = 0;

/** The GUI's own note of who was signed in, and until when. */
const IDENTITY = "cowboy:auth-status-cache";
let uploads = new Attachments();
let signOutGeneration = 0;
function signedOut(): void {
  movedAccounts(undefined, call);
  targetScreen?.reset(true);
  earlier.signedOut();
  presses.forget();
  clearTimeout(timer);
  expires = 0;
  descriptor = undefined;
  uiLogs = new UiLogs();
  sessionTools = new SessionTools();
  publish("signed-out");
}
/** Invalidate outstanding reads before another tab or a late reply can
 * reopen this screen. A successful explicit logout reloads in the page. */
function forgetPage(): void {
  forgetTail();
  signOutGeneration++;
  priority.cancel();
  // Asked for by the page that ends here.
  providers = undefined;
  listings = new Map();
  prepared = undefined;
  preparedProjects = undefined;
  clearTimeout(timer);
  localStorage.removeItem(IDENTITY);
  localStorage.removeItem("cowboy:boot-snapshot");
  if (returning || started) {
    targetScreen?.reset(true);
    globalThis.dispatchEvent(new Event("matrix-device-closed"));
    keepApproval(identity);
    if (descriptor || !started) void storedBeforeReload().then(() => location.reload());
  }
  returning = false;
}

function publish(next: Access, finishReply = false): void {
  if (next === "signed-out") {
    docReader = new Reader();
    trashClock.clear();
    timings.clear();
    if (!migrating) forgetPage();
  }
  if (next === state) return;
  state = next;
  Object.assign(globalThis, { matrixNewAccess: state });
  globalThis.dispatchEvent(new CustomEvent("matrix-new-access", { detail: { state } }));
  // Update the page with the confirmed service deadline.
  if (!migrating && next !== "away" && descriptor !== undefined)
    globalThis.dispatchEvent(new CustomEvent("cowboy:product-auth-session", { detail: person() }));
  if (next === "signed-out") {
    uploads.close();
    uploads = new Attachments();
    offerRead(undefined);
    outgoing = undefined;
    present();
    showSlow();
    reviewState = new ReviewState();
    extensionManager.clear();
    confirmed = 0;
  }
  if (next !== "ready") {
    const line = active;
    // Block new work immediately. Let the command handler deliver its
    // definitive refusal before closing the socket it arrived on.
    if (finishReply) setTimeout(() => line?.expired(), 0);
    else line?.expired();
  }
}
/** Whoever this page was opened for. A person who signed out is nobody. */
function person(): Json | undefined {
  if (descriptor === undefined) return undefined;
  if (!migrating && state === "signed-out") return undefined;
  const ended = state === "signed-out" || Date.now() >= expires;
  return me(descriptor["user_id"], ended ? Math.min(expires, Date.now()) : expires, ended);
}

// The cached name opens device storage only. It never advances the service
// deadline or authorizes a network request.
function tailScope(): string | undefined {
  try {
    const user = principal();
    return !migrating && user && !page.left ? JSON.stringify([user, page.mark]) : undefined;
  } catch { return undefined; }
}
function principal(): string | undefined {
  const raw: unknown = JSON.parse(localStorage.getItem(IDENTITY) ?? "null");
  if (!record(raw) || !record(raw["me"])) return undefined;
  const until = raw["expiresAt"];
  const user = raw["me"]["user_id"];
  if (!migrating && raw["me"]["session_reauth_kind"] != null) return;
  return (returning || until === null || (typeof until === "number" && until > Date.now())) &&
    typeof user === "string"
    ? user
    : undefined;
}
const dataset = "/api/sync/dataset";
const cached = (path: string, user: string) => "matrix.boot." + JSON.stringify([user, path]);
const boot = new Set([dataset, "/api/plugins", "/api/auth/me"]);
let identity: string | undefined;
function bind(raw: unknown): void {
  if (!record(raw) || typeof raw["user_id"] !== "string" || typeof raw["dataset_id"] !== "string")
    return;
  identity = JSON.stringify([raw["user_id"], raw["dataset_id"]]);
  if (!migrating) page.open(identity);
}
function saved(): Saved {
  if (identity === undefined) {
    const user = principal();
    if (user !== undefined) {
      const key = cached(dataset, user);
      // A previously used GUI can open its database without another dataset GET.
      for (const source of ["matrix:sync-dataset:" + user, "cowboy:sync-dataset:" + user, key]) {
        const text = localStorage.getItem(source);
        if (text === null) continue;
        const row: unknown = JSON.parse(text);
        if (!validDataset(row, user)) break;
        bind(row);
        try {
          if (source !== key) localStorage.setItem(key, text);
        } catch {
          /* The GUI's existing record is still readable at quota. */
        }
        break;
      }
    }
  }
  if (identity === undefined) throw new Error("Waiting for the session dataset.");
  return new Saved(localStorage, identity);
}

/** What a new session can be made of, as last read. The page's own list of
 *  projects follows every reading. */
let choice: unknown;
let chosenAt = 0;
/** Who waits for it. The line reads it before the long list of sessions. */
const choiceReads = new Set<() => void>();
function offerRead(list: unknown): void {
  movedAccounts(list, call);
  choice = list;
  if (list !== undefined) for (const go of choiceReads) go();
  checkoutReport.enable(timingTrash());
  chosenAt = list === undefined ? 0 : Date.now();
}
/** The sessions the page draws. Before the first list these are the saved ones,
 *  and the page reads the catalog again as soon as it is connected. */
function drawn(): Drawn[] {
  return active?.connected()?.providers() ?? (page.shelf.read("new") ?? []).flatMap(row =>
    typeof row["provider"] === "string" ? [{ provider: row["provider"] }] : []);
}
const priority = new OpenFirst();
if (!migrating) Object.assign(globalThis, {
  matrixUploadProgress: (session: string, operation: string) => active?.reading()?.uploadProgress(session, operation),
  matrixWeakLine: () => active?.reading()?.weak === true,
});
const READABLE = "matrix-readable";
async function waitForList(signal: AbortSignal, conversation = false): Promise<void> {
  const readyLine = () => conversation ? active?.reading() : active?.connected();
  if (!signal.aborted && !readyLine())
    await new Promise<void>((resolve) => {
      const idle = new AbortController();
      const end = AbortSignal.any([signal, idle.signal]);
      const started = Date.now();
      const check = () => {
        const left = Math.max(started, listProgress) + ANSWER_MS - Date.now();
        if (left > 0) wait = setTimeout(check, left);
        else idle.abort();
      };
      let wait = setTimeout(check, ANSWER_MS);
      end.addEventListener("abort", () => { clearTimeout(wait); resolve(); }, { once: true });
      // A superseded line can finish its list while its replacement is opening.
      const ready = (): void => {
        if (!readyLine()) return;
        idle.abort();
        globalThis.removeEventListener(CONNECTED, ready);
        resolve();
      };
      globalThis.addEventListener(CONNECTED, ready, { signal: end });
      if (conversation) globalThis.addEventListener(READABLE, ready, { signal: end });
    });
}
async function readChoice(signal: AbortSignal): Promise<boolean> {
  const read = new AbortController();
  const go = (): void => read.abort();
  choiceReads.add(go);
  await waitForList(AbortSignal.any([signal, read.signal])).finally(() => choiceReads.delete(go));
  // The line has just read them.
  if (Date.now() < chosenAt + KEPT_MS) return true;
  const reply = await call("/v1/projects", { signal: AbortSignal.timeout(ANSWER_MS) });
  if (!reply.ok) return false;
  offerRead(await reply.json());
  active?.connected()?.offer(choice);
  return true;
}
/** The questions of the present creation form, answered from the service. */
async function form(req: Request, path: string): Promise<Response | undefined> {
  switch (req.method + " " + path) {
    case "POST /api/cards/query": {
      const asked: unknown = await req.json();
      if (choice === undefined) await readChoice(req.signal).catch(() => false);
      return resources(asked, choice, call, req.signal).catch(() => no("Resource unavailable."));
    }
    case "GET /api/admission/profiles":
      return Response.json({ profiles: [] });
    case "GET /api/project-policies":
      return Response.json({
        schema: 1,
        revision: "service",
        default_runtime_machine_id: null,
        machines: {},
      });
    case "GET /api/agents": {
      const read = await readChoice(req.signal).catch(() => false);
      const list = read ? agents(choice) : [];
      return list.length === 0
        ? no("No account of this service takes new sessions now.")
        : Response.json({ agents: labelled(choice, list) });
    }
    case "GET /api/agents/options":
      return Response.json(options(choice, active?.connected()?.told() ?? []));
    case "POST /api/trash/purge-plan": {
      const matrix = active?.connected();
      return matrix === undefined ? no(away("new")) : matrix.purge(trashClock.original(await req.json()));
    }
    case "GET /api/preferences/trash":
      return active?.connected()?.trashWaits(descriptor?.["dataset_id"]);
    case "PUT /api/preferences": {
      const wish: unknown = await req.clone().json();
      return record(wish) && wish["scope"] === "trash"
        ? active?.connected()?.trashKeepFor(wish, descriptor?.["dataset_id"])
        : undefined;
    }
    case "POST /api/agents/placement":
      return Response.json(placement(choice, await req.text()));
    default:
      return undefined;
  }
}

// The old service invalidates layout readers on a confirmed write. Keep
// the notice data-free: each tab reads its own current layout.
function layoutChanged(revision: unknown): void {
  if (state === "ready" && descriptor && Date.now() < expires &&
      typeof revision === "number" && Number.isSafeInteger(revision) && revision > 0)
    globalThis.dispatchEvent(new CustomEvent("cowboy:preferences-changed", { detail: { about: revision } }));
}

let layouts: BroadcastChannel | undefined;
async function confirmLayout(owner: Json, response: Response): Promise<void> {
  const body: unknown = await response.clone().json();
  if (owner !== descriptor || !record(body) || !record(body["preferences"])) return;
  const saved = body["preferences"];
  if (saved["scope"] !== "about") return;
  layoutChanged(saved["revision"]);
  layouts?.postMessage({dataset: owner["dataset_id"], revision: saved["revision"]});
}

/** The answers of this page alone. */
async function local(req: Request, path: string): Promise<Response | undefined> {
  if (path === "/api/auth/status") {
    // The socket and the page share a single decision, including the fallback GET.
    if (state !== "ready" || Date.now() >= expires) await (opening ??= open());
    return state === "away" ? no(away("new")) : Response.json(status(person()));
  }
  await opening;
  if (path === "/api/auth/logout" && req.method === "POST") {
    const result = await logout(network, req, allBrowsers, notices, waiting, signedOut, () => state === "signed-out");
    if (result.ok) await storedBeforeReload();
    return result;
  }
  if (state !== "ready" || descriptor === undefined || Date.now() >= expires)
    return state === "away" ? no(away("new")) : no("Sign in to open sessions.", 401);
  const image = artifactPath.exec(path);
  if (image && req.method === "GET") return call("/v1/images/" + image[1], { signal: req.signal });
  const interaction = widgetRequest(req, path, call);
  if (interaction) return interaction;
  if (path === "/api/plugins" && req.method === "GET" && choice === undefined)
    await readChoice(req.signal).catch(() => false);
  if (record(choice) && choice["settings_extension_management"] === true) {
    const reply = await extensionManager.answer(req, call, extensionMachines => active?.connected()?.offer({ ...(record(choice) ? choice : {}), extensionMachines }), catalog(choice, active?.connected()?.providers()), hosts(choice, active?.connected()?.providers())).catch(() => no("Extension status unavailable."));
    if (reply !== undefined) return reply;
  }
  if (req.method === "GET")
    switch (path) {
      case "/api/pinned-docs":
        if (choice === undefined) await readChoice(req.signal).catch(() => false);
        return record(choice) && choice["documents"] === true ? documents(call, req, active?.connected()?.replies) : Response.json({docs:[]});
      case "/api/auth/me":
        return Response.json(person());
      case dataset:
        return Response.json(descriptor);
      case "/api/plugins":
        return Response.json({
          providers: catalog(choice, drawn()),
          authentications: [],
          authentication_executors: [],
          platform: { hosts: hosts(choice, drawn()) },
        });
    }
  if (dashboardPath(path)) {
    const principal = descriptor;
    if (choice === undefined) await readChoice(req.signal).catch(() => false);
    if (descriptor !== principal || state !== "ready" || Date.now() >= expires) return no(away("new"));
    if (path === "/api/provider-accounts" && req.method === "GET" && !migrating) {
      const owner = descriptor;
      const initial = initialInventory(choice, owner);
      if (initial) {
        // Ask the existing inventory reader for its normal full read.
        // Its invalidation joins an in-flight load and runs once afterwards.
        queueMicrotask(() => {
          if (state === "ready" && descriptor === owner && Date.now() < expires)
            globalThis.dispatchEvent(new CustomEvent("cowboy:preferences-changed", {
              detail: { provider_accounts: 1 },
            }));
        });
        return withBrowsers(choice, initial, call);
      }
    }
    const response = await dashboard(req, path, choice, descriptor, call).catch(() => no("Account status unavailable."));
    if (path === "/api/preferences" && req.method === "PUT" && response?.ok)
      void confirmLayout(principal, response).catch(() => {});
    if (response)
      return path === "/api/provider-accounts" && req.method === "GET"
        ? withBrowsers(choice, response, call).catch(() => no("Account status unavailable.")) : response;
  }
  if (path === "/api/automations" || path.startsWith("/api/automations/") || path === "/api/cards/query") {
    if (choice === undefined) await readChoice(req.signal).catch(() => false);
    const translated = await automationRequest(req.clone(), path, choice, call);
    if (translated) return translated;
  }
  const reader = descriptor;
  const diagnosticsCall = path.startsWith("/api/observability/") ? call : network;
  const report = await operationalRead(req, diagnosticsCall,
    () => active?.connected() === undefined ? undefined : located(call, choice), choice, uiLogs)
    .catch(() => no("Settings could not be read."));
  if (report !== undefined) {
    if (reader !== descriptor || state !== "ready" || Date.now() >= expires) return no(away("new"));
    return report;
  }
  if (path === "/api/drafts" || path.startsWith("/api/drafts/")) {
    if (choice === undefined) await readChoice(req.signal);
    if (!timingTrash()) return library.request(req, choice);
    if (path === "/api/drafts/purge" && req.method === "POST") {
      return library.request(await trashClock.purgeRequest(req), choice);
    }
    const reply = await library.request(req, choice);
    if (!reply.ok || (path !== "/api/drafts" && path !== "/api/drafts/mutations")) return reply;
    const data: unknown = await reply.clone().json().catch(() => undefined);
    if (!record(data)) return reply;
    const entries = data["entries"];
    return Response.json(Array.isArray(entries)
      ? { ...data, entries: entries.map(row => trashClock.display(row)) }
      : trashClock.display(data), {status:reply.status});
  }
  if (path.startsWith("/api/provider-accounts") || path.startsWith("/api/providers/")) {
    if (choice === undefined) await readChoice(req.signal).catch(() => false);
    const browser = descriptor && await browserRequest(req, path, choice, descriptor, call);
    if (browser) return browser;
    const login = await sessionLogin(req,choice,descriptor,call,sessionStorage,showLoginSteps);
    if (login) return path === "/api/provider-accounts" ? withBrowsers(choice, login, call) : login;
  }
  const translation = await docReader.request(req, path, () => choice, readChoice, call, descriptor);
  if (translation !== undefined) return translation;
  const skill = await skillRequest(req, path, choice, call);
  if (skill) return skill;
  const before = choice;
  const answer = await agentRequest(req, path, before, call, (next) => {
    if (choice === before && state === "ready") offerRead(next);
  });
  if (answer) return answer;
  return form(req, path);
}

async function old(req: Request): Promise<Response> {
  const path = new URL(req.url).pathname;
  if (!migrating)
    return (await local(req, path)) ?? no("Only the copy on this device is available.", 410);
  const keep = req.method === "GET" && boot.has(path);
  const response = await network(req).catch(() => undefined);
  if (req.signal.aborted) req.signal.throwIfAborted();
  if (response !== undefined && response.status < 500) {
    if (path === "/api/auth/logout" || response.status === 401) identity = undefined;
    if (keep && response.ok) {
      try {
        const raw: unknown = await response.clone().json();
        if (path === dataset) bind(raw);
        const who = raw;
        const user =
          record(who) && typeof who["user_id"] === "string" ? who["user_id"] : principal();
        if (user !== undefined) localStorage.setItem(cached(path, user), JSON.stringify(raw));
      } catch {
        /* An uncached boot still has the server's answer. */
      }
    }
    return response;
  }
  if (keep) {
    const user = principal();
    if (user !== undefined) {
      const text = localStorage.getItem(cached(path, user));
      if (text !== null)
        return new Response(text, { headers: { "content-type": "application/json" } });
    }
  }
  return response ?? no(away("old"));
}

async function check(signal: AbortSignal): Promise<boolean> {
  const generation = signOutGeneration;
  const raw = await readIdentity(network, signal, !migrating && !started);
  if (generation !== signOutGeneration || (signal.aborted && raw !== null)) return false;
  if (!migrating && descriptor === undefined) {
    if (!record(raw) || typeof raw["person"] !== "string" || raw["person"] === "") {
      // A quick sign-in can navigate away before the page registers
      // its worker. Give the return trip the same retrying asset loader.
      if (raw === null && main && navigator.serviceWorker && !navigator.serviceWorker.controller)
        void navigator.serviceWorker.register("/sw.js").catch(() => undefined);
      publish(raw === null ? "signed-out" : "away");
      return false;
    }
    if (!sameOwner(localStorage, raw["person"]) || Number(raw["expires_ms"]) <= Date.now()) {
      publish("signed-out");
      return false;
    }
    const dataset = await deviceDataset(localStorage, raw["person"]);
    if (generation !== signOutGeneration) return false;
    if (returning && identity !== JSON.stringify([dataset["user_id"], dataset["dataset_id"]])) {
      publish("signed-out");
      return false;
    }
    await library.bind(raw["person"], dataset["dataset_id"]);
    if (signal.aborted || generation !== signOutGeneration) return false;
    descriptor = dataset;
    bind(descriptor);
  }
  const bound = !migrating && record(raw) ? saved().load("person") : null;
  if (bound !== null && record(raw) && bound !== raw["person"]) {
    publish("signed-out");
    return false;
  }
  const next = access(saved(), raw, Date.now());
  clearTimeout(timer);
  if (next === "ready" && record(raw) && typeof raw["expires_ms"] === "number") {
    expires = raw["expires_ms"];
    const expire = (): void => {
      const left = expires - Date.now();
      if (left <= 0) publish("signed-out");
      else timer = setTimeout(expire, Math.min(2147483647, left));
    };
    timer = setTimeout(expire, Math.min(2147483647, expires - Date.now()));
  }
  publish(next);
  confirmed = next === "ready" ? Date.now() : 0;
  if (!migrating && next === "ready" && !started) {
    if (identity) offerApproval(identity);
    recallCreation();
    started = true;
    void settleCreation();
  }
  return next === "ready";
}

let outgoing: Delivery | undefined;
const delayed = new Map<string, SlowMessage>();
function showSlow(id?: string, item?: SlowMessage): void {
  if (id === undefined) delayed.clear();
  else if (item) delayed.set(id,item);
  else delayed.delete(id);
  Object.assign(globalThis,{matrixSlowMessages:[...delayed.values()]});
  globalThis.dispatchEvent(new Event("matrix-waiting-decision"));
}
function present(decision?: Decision): void {
  Object.assign(globalThis,{matrixWaitingDecision:decision});
  globalThis.dispatchEvent(new Event("matrix-waiting-decision"));
}
if (targetScreen) guardPending((session,id) => {
  if (!localStorage.getItem(submitKey(session,id))) return;
  if (outgoing) return outgoing.close(session,id);
  active?.tell("Check this message when connected before taking it back.");
  return Promise.resolve(false);
});
/** Whether the service takes what a person knew of the holds with a text. */
let holdsTaken = true;
/** A good list without a mark comes from a service before the marks, after a
 *  way back. The texts under the last mark still belong to it. */
function enableDelivery(reply: Response, list?: unknown): void {
  if (migrating || !reply.ok || !identity || state !== "ready") return;
  const named = ledger(reply);
  if (list !== undefined) holdsTaken = record(list) && list["prompt_holds"] === true;
  const mark = named ?? (list === undefined ? undefined : page.mark);
  if (!mark || !navigator.locks || !page.learn(mark)) return;
  if (!outgoing || outgoing.owner !== identity || outgoing.mark !== mark) {
    present();
    showSlow();
    const sender: Delivery = new Delivery(identity,mark,new BrowserJournal(), direct,
      () => outgoing === sender && state === "ready" && identity === sender.owner,
      text => active?.tell(text));
    sender.resends.session = id => active?.connected()?.sessionProvider(id);
    sender.resends.account = scope => accountProvider(choice, scope);
    sender.onSlow = (id,item) => { if (outgoing===sender) showSlow(id,item); };
    sender.press = session => presses.press(session);
    sender.onDecision = decision => { if (outgoing === sender) present(decision); };
    sender.onRestore = () => {
      void direct("/v1/projects",{cache:"no-store",signal:AbortSignal.timeout(15000)}).then(fresh=>{
        if (outgoing === sender && ledger(fresh) !== mark) enableDelivery(fresh);
      }).catch(()=>active?.tell("Reconnect to check messages from before the restore."));
    };
    outgoing = sender;
  }
  outgoing.older = named === undefined;
  void outgoing.resume().catch(() => active?.tell("Check device storage. Sending is waiting."));
}
async function direct(path: string, init: RequestInit): Promise<Response> {
  const body = holdsTaken || path !== "/v1/commands" ? init.body : withoutHolds(init.body);
  const reply = await network(path, {
    ...init, ...(typeof body === "string" ? { body } : {}), cache: "no-store", redirect: "error",
  });
  if (reply.status === 401) publish("signed-out", true);
  return reply;
}

let providers: Promise<Response> | undefined;
async function call(path: string, init: RequestInit): Promise<Response> {
  const wait = !migrating && foregroundRead(path, init);
  if (wait) {
    const generation = signOutGeneration;
    const asked = performance.now();
    await wait;
    init = Object.assign({ ...init }, { waited: performance.now() - asked });
    if (generation !== signOutGeneration || page.left) throw new Error("Sign in again.");
  }
  // Only idempotent background queries can be stopped and tried again.
  const auxiliary = path === "/v1/pins/list" || ((init.method ?? "GET") === "GET" &&
    /^\/v1\/(settings\/|drafts\/library|folders|pins)/.test(path));
  if (migrating || !auxiliary) return checked(path, init);
  const generation = signOutGeneration;
  const read = () => priority.background(async signal => {
    if (generation !== signOutGeneration || page.left) throw new Error("Sign in again.");
    const reply = await checked(path, { ...init, signal: init.signal ? AbortSignal.any([signal, init.signal]) : signal });
    // Keep responsibility for the transfer until its body is in. A switch
    // after the headers must not leave the settings reader with half a reply.
    await reply.clone().arrayBuffer();
    if (generation !== signOutGeneration || page.left) throw new Error("Sign in again.");
    return reply;
  });
  if (path !== "/v1/settings/providers") return read();
  // The account menu and usage strip open together. Never retain a result
  // after either the read or the signed-in session ends.
  const owner = identity;
  const reading: Promise<Response> = providers ??= read().finally(() => {
    if (providers === reading) providers = undefined;
  });
  const reply = await reading;
  if (identity !== owner || state !== "ready" || page.left) throw new Error("Sign in again.");
  return reply.clone();
}

async function checked(path: string, init: RequestInit): Promise<Response> {
  if (path === "/api/agents") return migrating ? network(path, init) : no(LATER);
  if (path === "/v1/projects" && !(await check(init.signal ?? AbortSignal.timeout(4000))))
    return no("Sign in to the new Matrix.", 401);
  if (
    (path === "/v1/projects" || path.startsWith("/accounts/")) &&
    active?.connected() === undefined
  )
    return no(away("new"));
  if (state !== "ready" || Date.now() >= expires)
    return no("New service unavailable.", state === "away" ? 503 : 401);
  const reply = await (outgoing ? outgoing.call(path, init) : direct(path, init));
  same(reply);
  if (reply.ok && path === "/v1/trash" && init.method === "POST") checkoutReport.refresh();
  if (reply.ok && timingTrash() && (path === "/v1/folders" || path === "/v1/drafts/library") &&
      (await reply.clone().text()).includes('"trashed_')) await trashClock.read(call);
  return reply;
}

async function stopChecking(session: string, signal: AbortSignal): Promise<boolean> {
  if (signal.aborted || state !== "ready") return false;
  if (!globalThis.matrixAsk) {
    active?.tell("Creation is unconfirmed. Check Sessions. Nothing was sent again.");
    return false;
  }
  const yes = await globalThis.matrixAsk({
    title: "Stop checking this creation?",
    text: `Creation of ${session} is unconfirmed. It may still appear in Sessions. Stop checking to start another one without sending again.`,
    confirm: "Stop checking", cancel: "Keep checking", signal,
  });
  return yes && !signal.aborted && state === "ready";
}

// The page remembers an open creation for its tab only. This device keeps it
// until the result is known, so a closed page cannot forget it.
const OPEN = "pending-create";
const forTab = (): string => "matrix.pending-create." + (principalOf(descriptor) ?? "local");
function principalOf(row: Json | undefined): string | undefined {
  const user = row?.["user_id"];
  return typeof user === "string" ? user : undefined;
}
function recallCreation(): void {
  const operation = saved().load(OPEN) ?? "";
  if (operation !== "" && sessionStorage.getItem(forTab()) === null)
    sessionStorage.setItem(forTab(), operation);
}

/** An open creation of a closed or reloaded page, or one whose check ran out,
 *  is settled here without a press. Every round has its own short read, so a
 *  check that a person starts never waits for this one. */
let settling = "";
async function settleCreation(): Promise<void> {
  const operation = saved().load(OPEN) ?? "";
  if (migrating || operation === "" || settling === operation) return;
  settling = operation;
  const end = Date.now() + 600_000;
  for (let ms = 1000; settling === operation && Date.now() < end; ms = Math.min(ms * 2, 15_000)) {
    await new Promise((resolve) => { setTimeout(resolve, ms); });
    if ((saved().load(OPEN) ?? "") !== operation) break;
    if (state !== "ready" || active?.connected() === undefined) continue;
    const headers = { "idempotency-key": operation, "matrix-receipt-only": "1", "matrix-creation-receipt": "1" };
    const reply = await create(new Request(new URL("/api/sessions", location.href), { method: "POST", headers, body: "" }), undefined, true)
      .catch(() => undefined);
    if (!reply?.ok) continue;
    // An open form keeps the operation. Its button may still say "Check
    // creation", and without the operation it would make another session.
    if (sessionStorage.getItem(forTab()) === operation && !creationOpen())
      sessionStorage.removeItem(forTab());
    break;
  }
  if (settling === operation) settling = "";
}
const LOCK_MS = 75_000;

async function create(req: Request, text?: string, once = false): Promise<Response> {
  const scope = saved();
  const operation = req.headers.get("idempotency-key") ?? "";
  const open = scope.load(OPEN) ?? "";
  const submit = !req.headers.has("matrix-receipt-only");
  // A form already open in a second tab may predate recallCreation().
  if (!migrating && submit && open && open !== operation)
    return refuse("Another creation is unconfirmed. Reload to check it before starting another.");
  const fresh = submit && open === "";
  if (!migrating && operation !== "" && fresh) {
    try {
      scope.save(OPEN, operation);
    } catch {
      return refuse("Cannot save the operation. Nothing was sent.");
    }
  }
  const reply = await write(req, scope, fresh, text, once);
  if (
    !migrating &&
    (reply.ok || reply.headers.has("matrix-creation-final")) &&
    scope.load(OPEN) === operation
  )
    scope.save(OPEN, "");
  else if (!once && !reply.ok && scope.load(OPEN) === operation) void settleCreation();
  return reply;
}

async function write(req: Request, scope: Saved, fresh: boolean, text?: string, once = false): Promise<Response> {
  // Only the submitting tab's operation owns the title. A receipt read
  // must never take text from another form.
  const operation = req.headers.get("idempotency-key");
  const title = !req.headers.has("matrix-receipt-only") && !migrating && main !== undefined && operation !== null &&
    req.headers.has("matrix-creation-receipt") && sessionStorage.getItem(forTab()) === operation
    ? creationTitle() : undefined;
  const writer = new Creation({
    ...(outgoing ? {ledger:outgoing.mark} : {}),
    ...(title !== undefined ? { title } : {}),
    read: (k) => scope.load(k),
    write: (k, v) => {
      scope.save(k, v);
    },
    old,
    alone: !migrating,
    once,
    stopChecking,
    unfiled: () => {
      active?.tell("The session was created, but its folder is not confirmed. Look at the list.");
    },
    side: migrating ? destination : (p) => (supported(p) ? "new" : "old"),
    // Use the connected form's choices. The service checks account,
    // project and agent revision again at acceptance.
    projects: title !== undefined && state === "ready" && Date.now() < expires &&
      active?.connected() !== undefined ? choice : undefined,
    call,
  });
  if (typeof navigator === "undefined" || !("locks" in navigator))
    return refuse("Cannot safely save the creation. Open in a secure browser.");
  // The form owns a fresh UUID per sheet. Use that UUID as the
  // session key too, so even simultaneous submissions name one session.
  // Do not wait for a lock callback which navigation can cancel.
  if (fresh && title !== undefined && operation && /^[0-9a-f]{8}-(?:[0-9a-f]{4}-){3}[0-9a-f]{12}$/.test(operation))
    return writer.handle(req, text);
  // Another tab may be frozen while it holds the lock.
  const signal = AbortSignal.any([req.signal, AbortSignal.timeout(LOCK_MS)]);
  return navigator.locks.request("matrix.create." + String(operation), { signal }, () => writer.handle(req));
}

const folderTrashEnabled = () => !migrating && record(choice) && choice["folder_trash"] === true &&
  choice["folders"] === true && choice["trash"] === true;

// WebKit cancels the watch between beforeunload and pagehide. The page
// responds to that disconnect by checking for a new bundle. Let navigation
// finish first. If the user cancels it, the same request can still proceed.
let leaving: Promise<void> | undefined;
globalThis.addEventListener("beforeunload", () => {
  leaving ??= new Promise<void>((resolve) => {
    setTimeout(() => {
      leaving = undefined;
      resolve();
    }, 1000);
  });
});
let sessionTools = new SessionTools();
async function afterOpening(): Promise<void> {
  if (firstSession && !active?.connected()) await waitForList(AbortSignal.timeout(ANSWER_MS));
  await priority.idle();
}

let openConversation = "";
function conversation(session: string, req: Request): Promise<Response> {
  const generation = signOutGeneration;
  const read = async (cancel: AbortSignal) => {
    // A restored selection already paints from this device. Defer its
    // revalidation until sign-in so it never competes with an actual tap.
    if (asked || session !== firstSession || !returning) active?.prepare(session, cancel);
    await waitForList(AbortSignal.any([req.signal, cancel]), true);
    const reader = active?.reading();
    if (!reader || cancel.aborted || req.signal.aborted || generation !== signOutGeneration)
      return no(away("new"));
    const since = Number(new URL(req.url).searchParams.get("since_seq"));
    const cached = since > 0 || page.hasTail?.(session) === true;
    const body = await reader.bootstrap(session, req.signal, cancel, cached);
    if (cancel.aborted || generation !== signOutGeneration || reader !== active?.reading())
      return no(away("new"));
    return body === undefined ? no("Conversation unavailable.", 404) : Response.json(body);
  };
  // Once live, open_session distinguishes the selected conversation from
  // background hydrations issued by the same page for other tabs.
  const selected = active?.selected;
  if (selected && selected !== session && active?.connected())
    return priority.background(signal => read(AbortSignal.any([signal, req.signal]))).catch(() => no(away("new")));
  const notify = (busy: boolean) => {
    // The page reads what this conversation does not need after it (web/later.ts).
    (globalThis as { matrixOpening?: boolean }).matrixOpening = busy;
    try { navigator.serviceWorker?.controller?.postMessage({ type: "matrix.opening", busy }); }
    catch { /* A worker changing hands cannot block the conversation. */ }
  };
  // The page reads the open conversation again from time to time. Nobody waits
  // for that, and it cuts no file that is on its way.
  if (session !== openConversation) notify(true);
  // The page needs the answer to render. Release background reads only
  // after it has had a chance to paint, never hold the answer itself.
  const answer = Promise.withResolvers<Response>();
  void priority.open(session, async signal => {
    const response = await read(signal);
    answer.resolve(response);
    if (response.ok) {
      openConversation = session;
      await conversationPaint(session, signal);
    }
  }).catch(() => answer.resolve(no(away("new")))).finally(() => {
    if (!priority.busy) notify(false);
  });
  return answer.promise;
}

/** What this device holds of it. On a new device nothing is stored yet, and the
 *  document that has just come from the service is not read a second time. */
async function heldPage(): Promise<Response | undefined> {
  const order = (name: string): number => Number(/^(?:matrix-v|cowboy-v)(\d+)-shell$/.exec(name)?.[1] ?? 0);
  try {
    // What the page or its worker has read last (off-worker.js).
    const seen = await caches.match("/matrix-seen", { cacheName: "matrix-seen" });
    if (seen) return seen;
    const names = (await caches.keys()).filter((name) => order(name) > 0).sort((a, b) => order(b) - order(a));
    for (const name of names) {
      const page = await caches.match("/", { cacheName: name });
      if (page) return page;
    }
  } catch {
    // The page is asked for as a whole.
  }
  return undefined;
}

async function intercepted(input: RequestInfo | URL, init?: RequestInit): Promise<Response> {
  const url = new URL(input instanceof Request ? input.url : input, location.href);
  if (!migrating && url.origin === location.origin && (url.pathname === "/sw.js" ||
      url.pathname === "/version" || url.searchParams.has("cowboy-bundle-probe"))) {
    await afterOpening();
  }
  if (url.origin === location.origin && url.pathname === "/" && url.searchParams.has("cowboy-bundle-probe")) {
    if (leaving) await leaving;
    // A timestamp would discard the static shell's validator on each check.
    if (!migrating && !(input instanceof Request) && (init?.method ?? "GET") === "GET")
      return priority.background(async signal => {
        const cached = await heldPage();
        if (!cached && main && performance.now() < 120_000)
          return new Response(`<script type="module" src="${main}"></script>`, { headers: { "content-type": "text/html" } });
        const tag = cached?.headers.get("etag");
        const headers = new Headers(init?.headers);
        if (tag) headers.set("If-None-Match", tag);
        const reply = await network("/", { ...init, headers, cache: "no-cache",
          signal: init?.signal ? AbortSignal.any([signal, init.signal]) : signal });
        if (cached && tag && reply.status === 304) return cached;
        if (reply.ok) {
          const copy = reply.clone();
          await globalThis.caches?.open("matrix-seen").then((cache) => cache.put("/matrix-seen", copy)).catch(() => undefined);
        }
        return reply;
      });
  }
  // Only its version is read. Asked with what is held, that is a few bytes.
  if (!migrating && url.origin === location.origin && url.pathname === "/sw.js" && init?.cache === "no-store")
    return network(input, { ...init, cache: "no-cache" });
  if (url.origin !== location.origin || !url.pathname.startsWith("/api/"))
    return network(input, init);
  const req = new Request(input instanceof Request ? input : url, init);
  if (!migrating && !url.search && (widgetPath.test(url.pathname) || artifactPath.test(url.pathname))) return old(req);
  // Run addresses contain a new session ID. Only this local handler may
  // consume them, and only in the shell with no legacy server.
  if (!migrating && !url.search && /^\/api\/automations\/[\w-]+\/runs\/n-[\w-]+(?:\/(?:seen|continue))?$/.test(url.pathname))
    return old(req);
  // The spool may contain a session reference in a discarded field. Only
  // the signed-in, content-free projection may cross this boundary.
  if (!migrating && !url.search && url.pathname === "/api/telemetry/ui-logs" && req.method === "POST") {
    const signed = descriptor;
    if (state !== "ready" || !signed || Date.now() >= expires || choice === undefined)
      return new Response(null, { status: 503 });
    if (!record(choice) || choice["settings_observability"] !== true)
      return new Response(null, { status: 404 });
    const save: typeof call = async (target, init) => {
      if (descriptor !== signed || req.signal.aborted) return new Response(null, {status: 403});
      return call(target, { ...init, keepalive: req.keepalive });
    };
    return uiLogs.submit(req, signed["user_id"], signed["dataset_id"],
      choice["ui_history"] === true ? save : undefined);
  }
  if (!migrating && !url.search && url.pathname === "/api/web-push/subscription") {
    if (state !== "ready" || Date.now() >= expires) return no("Sign in first.", 401);
    const answer = await notices.existing(req);
    if (!answer.ok) active?.tell("Notification change unconfirmed. Check this browser’s settings.");
    return answer;
  }
  if (!migrating && !url.search && url.pathname === "/api/notifications/presence" &&
      (req.method === "PUT" || req.method === "DELETE")) {
    // Never waits for the browser to list its notices.
    if (state !== "ready" || Date.now() >= expires) return no("Sign in first.", 401);
    waiting.show().catch(() => undefined);
    if (record(choice) && choice["notification_presence"] === true) return presence(call, req);
    return new Response(null, { status: 204 });
  }
  // The legacy archive and its Undo belong to the same signed-in dataset.
  const draftMove = migrating ? undefined : sessionDraftRequest(url, req.method);
  if (draftMove) {
    const matrix = active?.connected();
    if (!matrix) return no(away("new"));
    // "Trash all" stops at the first refusal. This row stays, the drafts after it move.
    if (draftMove.session && matrix.undelivered(draftMove.session, draftMove.id)) {
      active?.tell("An undelivered message is part of the conversation and stays here.");
      return Response.json({ archived: false, removed: false });
    }
    return library.request(req, choice, session => {
      if (matrix === active?.connected()) void matrix.changed(session).catch(() => undefined);
    });
  }
  const folderOnly = /^\/api\/folders\/([A-Za-z0-9_.:-]+)\/(undo-)?trash-only$/.exec(url.pathname);
  if (!migrating && folderOnly && !url.search && req.method === "POST") {
    if (state !== "ready" || Date.now() >= expires) return no("Sign in first.", 401);
    const matrix = active?.connected();
    if (!matrix || !folderTrashEnabled() || !descriptor ||
        req.headers.get("x-cowboy-dataset") !== descriptor["dataset_id"]) return no(LATER, 409);
    const undo = !!folderOnly[2];
    const body: unknown = undo ? await req.json().catch(() => undefined) : undefined;
    const receipt = record(body) && typeof body["receipt_id"] === "string" ? body["receipt_id"] : undefined;
    return matrix.folderOnly(folderOnly[1] ?? "", undo, receipt);
  }
  // Read the form's original JSON string for both routing and submission.
  // A stream read can be cancelled by the navigation immediately after Start.
  const formText = !migrating && url.pathname === "/api/sessions" && req.method === "POST" &&
    typeof init?.body === "string" && !(input instanceof Request) ? init.body : undefined;
  // A saved document tab can open before the first offer list. Wait only
  // for reads, never retain a pin or delete request across a reconnect.
  if (!migrating && req.method === "GET" && choice === undefined &&
      /^\/api\/(?:pinned-docs\/n-pin-[a-z0-9]+|sessions\/n-[\w.:-]+\/pinned-docs)$/.test(url.pathname)) {
    const generation = signOutGeneration;
    await waitForList(req.signal);
    if (req.signal.aborted || generation !== signOutGeneration) return no(away("new"));
  }
  const document = await docReader.document(choice, documentRequest(req,call,choice,active?.connected()?.replies));
  if (document !== undefined) return document;
  // A file name in a text to translate can look like a session of ours.
  if (!migrating && url.pathname.startsWith("/api/doc-translation/documents")) return old(req);
  const allowLinks = !migrating && linksOffered(choice);
  if (!migrating && !url.search && ["GET", "PUT"].includes(req.method) &&
      /^\/api\/sessions\/n-[A-Za-z0-9_.:-]+\/tools$/.test(url.pathname)) {
    // A restored session can open its settings before the first list.
    // Only reads wait for the offer. Never hold or replay a policy edit.
    if (req.method === "GET") await waitForList(req.signal);
    if (!req.signal.aborted && record(choice) && choice["session_tools"] === true)
      return sessionTools.answer(req, url.pathname.split("/")[3] ?? "", call);
  }
  if (allowLinks && record(choice) && choice["session_replace"] === true && !url.search) {
    const match = /^\/api\/sessions\/(n-[A-Za-z0-9_.:-]+)\/(context|context\/send|continue-here)$/.exec(url.pathname);
    if (match) return handoff(call, match[1] ?? "",match[2] ?? "",req,choice);
  }
  if (allowLinks && req.method === "GET" && /^\/api\/sessions\/n-[A-Za-z0-9_.:-]+\/context$/.test(url.pathname) && !url.search)
    return linked(call, url.pathname.split("/")[3] ?? "", req.signal);
  switch (await inspect(formText === undefined ? req.clone() : req, allowLinks, formText)) {
    case "old":
      return old(req);
    case "refused":
      return (
        noneYet(req.method, url.pathname) ?? no("This action is unavailable for new sessions.", 409)
      );
    case "create":
      return create(req, formText).catch(() => no("Cannot confirm creation."));
    case "new": {
      const path = decodeURIComponent(url.pathname);
      // Before the first list, the signed-in HTTP route enforces the offer
      // and owner itself. A known disabled offer still blocks the request here.
      if (stopPath(path)) {
        if (choice !== undefined && (!record(choice) || choice["call_stop"] !== true))
          return no("Call stop unavailable", 409);
        return stopCall(call, path, req.signal);
      }
      const called = callRead(path);
      // A cached selection can ask for its snapshot before the first live list,
      // and for what stands above it. A refusal there offers a needless retry.
      const bootstrap = /^\/api\/sessions\/n-[\w.:-]+\/bootstrap$/.test(path);
      const older = /^\/api\/history\/n-[\w.:-]+$/.test(path);
      if (req.method === "GET" && (bootstrap || older || called || taskMethod(path) || path.split("/")[4] === "lineage" || pageRequest(path, url.searchParams))) {
        const generation = signOutGeneration;
        if (bootstrap && !migrating) return conversation(path.split("/")[3] ?? "", req);
        await waitForList(req.signal);
        if (req.signal.aborted || generation !== signOutGeneration) return no(away("new"));
      }
      if (migrating && url.pathname.startsWith("/api/trash/"))
        return no("This action is unavailable for new sessions.", 409);
      const matrix = active?.connected();
      if (matrix === undefined) return no(away("new"));
      if (taskMethod(decodeURIComponent(url.pathname))) {
        if (!record(choice) || choice["activity"] !== true) return no("Activity unavailable", 409);
        const session = decodeURIComponent(url.pathname).split("/")[3] ?? "";
        const reader = req.method === "GET" ? matrix.activityRead(session, call) : call;
        const report = await tasks(req, reader, matrix.children, (id) => matrix.hasWorker(id));
        if (req.method === "GET" && !req.signal.aborted && active?.connected() === matrix)
          matrix.expireTasks(session);
        return report;
      }
      if (childPath(decodeURIComponent(url.pathname))) return matrix.children.read(req);
      const read = checkoutRead(decodeURIComponent(url.pathname));
      if (read?.what === "checks") {
        if (choice === undefined) await readChoice(req.signal);
        return projectChecks(req, read.session, choice, call);
      }
      if (read !== undefined) {
        return docReader.document(choice, matrix.checkout.answer({ ...read, query: url.searchParams, signal: req.signal }), read.session);
      }
      if (dismissPath(path)) return clearOffered ? dismissCalls(call, req) : no("Call dismissal unavailable", 409);
      if (called !== undefined && clearOffered)
        return visibleCalls(call, called.session, await matrix.calls(called), req.signal);
      if (called !== undefined) return matrix.calls(called);
      const parts = decodeURIComponent(url.pathname).split("/");
      const session = parts[3] ?? "";
      if (parts[2] === "sessions" && parts[4] === "files")
        return Response.json(await matrix.files(session, url.searchParams.get("q") ?? ""));
      if (parts[2] === "trash") return matrix.purge(trashClock.original(await req.json()));
      if (parts[4] === "draft-copies")
        return matrix.undoCopy(session, parts[5] ?? "", await req.json());
      if (parts[4] === "hibernate") {
        if (!record(choice) || choice["hibernate"] !== true) return no(LATER, 409);
        const result = await matrix.manage(session, { kind: "hibernate" });
        return result.state === "done"
          ? new Response(null, { status: 204 })
          : no(result.reason ?? LATER, result.state === "refused" ? 409 : 503);
      }
      if (parts[4] === "sidebar-detach")
        return matrix.detach(session, await req.json().catch(() => undefined));
      if (parts[4] === "reload")
        return matrix.reload(session, req.method, url.searchParams.has("confirm_active_turn"),req);
      if (parts[4] === "prompt" && req.method === "POST") targetScreen?.postedSteer(session);
      if (parts[4] === "delivery-policy" || parts[4] === "delivery-options" || parts[4] === "delivery" || parts[4] === "prompt")
        return matrix.delivery(session, parts[4], parts[5], req);
      if (parts[4] === "duplicate" && parts[5] === "options") {
        const source = matrix.reviewSessions().find(row => row.session === session);
        const options = source && duplicateOptions(choice, await req.json().catch(() => undefined), source);
        return options ? Response.json(options) : no("Check the target agent and project.", 409);
      }
      if (parts[4] === "fork" || parts[4] === "duplicate") {
        if (!record(choice) || choice["fork"] !== true) return no(LATER, 409);
        const body: unknown = await req.json().catch(() => undefined);
        if (choice["fork_target"] !== true && (parts[4] === "duplicate" ||
            (record(body) && [body["config"], body["overrides"]].some(v => record(v) && Object.keys(v).length > 0))))
          return no(LATER, 409);
        const owner = identity;
        const copied = await matrix.fork(session, body, parts[4] === "duplicate");
        if (copied.state === "done" && record(body) && body["latest_completed"] === true &&
            owner === identity && !req.signal.aborted)
          targetScreen?.expectReview(session, copied.session, active?.connected() === matrix);
        return copied.state === "done"
          ? Response.json({ session_id: copied.session, session: copied.row ?? null })
          : no(copied.reason, copied.state === "refused" ? 409 : 503);
      }
      try {
        const page = pageRequest(parts.join("/"), url.searchParams);
        if (page) {
          if (!record(choice) || choice["conversation_pages"] !== true) return no("Pages unavailable", 409);
          const answer = await matrix.pages(page, req.signal);
          return answer ? Response.json(answer) : no("Question unavailable", 404);
        }
        const body =
          parts[4] === "lineage"
            ? parts[5] === undefined
              ? await matrix.lineage(session)
              : await matrix.inherited(session, parts[5], Number(url.searchParams.get("before_seq")))
            : parts[4] === "info"
            ? infoOffered ? await matrix.info(session) : undefined
            : parts[2] === "history"
            ? await matrix.older(session, Number(url.searchParams.get("before_seq")))
            : await matrix.bootstrap(session, req.signal);
        return body === undefined ? no("Conversation unavailable.", 404) : Response.json(body);
      } catch {
        return no(away("new"));
      }
    }
  }
}
Object.assign(globalThis, { fetch: intercepted });
Object.assign(globalThis, { matrixReviews: reviews(call, () => active?.connected()?.reviewSessions() ?? []) });

/** The page asks for the details of its session by itself. An older service is not asked. */
let infoOffered = false;
let clearOffered = false;
/** Sent on the page's global scope whenever the live line is complete. */
const CONNECTED = "matrix-connected";
/** How long the service may take for one answer while a line is opened. The
 *  joined page has two sides to wait for and keeps its one short limit. */
const ANSWER_MS = migrating ? 4000 : 15_000;
/** The same right after the page comes back: what a phone cut hangs, it is not slow. */
const BACK_MS = 6000;
let cameBack = 0;
// After a connection breaks, WebKit can still reuse dead connections for
// parallel GETs. Let a new watch prove the line before starting those reads.
let watchFirst = false;
let silentAttempts = 0;
/** A sign-in confirmed for the page or for a failed attempt counts this long. */
const KEPT_MS = 30_000;
/** The service says something every ten seconds. */
const QUIET_MS = 25_000;
/** One of them, and the answers that are read for it. */
const BEAT_MS = 15_000;
/** What waited for the page while it slept arrives within this time. */
const WAKE_MS = 3000;

let reviewState = new ReviewState();
class Line extends EventTarget {
  static readonly CONNECTING = 0;
  static readonly OPEN = 1;
  static readonly CLOSING = 2;
  static readonly CLOSED = 3;
  readonly url: string;
  readonly protocol: string;
  readyState = 0;
  onopen: ((event: Event) => void) | null = null;
  onmessage: ((event: MessageEvent<string>) => void) | null = null;
  onclose: ((event: CloseEvent) => void) | null = null;
  onerror: ((event: Event) => void) | null = null;
  readonly #end = new AbortController();
  readonly #begun = Date.now();
  readonly #following = new Following(
    (notice) => this.#matrix.follow(notice === "" ? null : notice, this.#end.signal),
    () => this.#lost("new"),
    (notice) => this.#matrix.opened(notice),
  );
  readonly #both = new Both(migrating ? saved() : page.shelf, (message) => this.#emit(message));
  readonly #matrix = new Matrix(
    new Service(async (path, init) => {
      const reply = await call(path, init);
      this.#same(reply);
      if (reply.ok) this.#answered();
      return reply;
    }, uploads, (reply) => this.#same(reply), listings, firstSession, migrating ? undefined : priority, tailScope),
    undefined, undefined, undefined, reviewState, undefined, presses,
  );
  #limit: ReturnType<typeof setTimeout> | undefined;
  /** The last sign of life of the watch. */
  #heard = Date.now();
  #silence: ReturnType<typeof setTimeout> | undefined;
  /** What the offers still need, when that is more than the usual limit. */
  #patience = 0;
  readonly #alive: ReturnType<typeof setInterval> | undefined;
  readonly #lostSides = new Set<Side>();
  /** What a line hands to the page comes from the ledger of the page. */
  #same(reply: Response): void {
    try { same(reply); } catch (error) { this.#finish(1012, false, "restored"); throw error; }
  }
  #readable = false;
  reading(): Matrix | undefined {
    return this.#readable && !this.#end.signal.aborted && state === "ready" &&
      Date.now() < expires && !page.left ? this.#matrix : undefined;
  }
  connected(): Matrix | undefined {
    return this.#both.up.has("new") && state === "ready" && !page.left ? this.#matrix : undefined;
  }
  expired(): void {
    if (this.#both.up.has("new")) this.#finish(1012, false, "signed_out");
  }
  #old: WebSocket | undefined;

  constructor(url: string, protocols: readonly string[]) {
    super();
    activate(this);
    if (!migrating) {
      this.#matrix.readable = () => {
        this.#readable = true;
        globalThis.dispatchEvent(new Event(READABLE));
      };
      this.#matrix.navigation = () => leaving;
      this.#matrix.progress = () => {
        if (active === this && !this.#end.signal.aborted) listProgress = Date.now();
        this.#heard = Date.now();
        this.#answered();
      };
      timings.lineOpens();
      const visibility = () => this.#matrix.visible(!document.hidden);
      visibility();
      document.addEventListener("visibilitychange", visibility, {signal:this.#end.signal});
    }
    if (targetScreen) {
      this.#matrix.watchPaid(() => active === this && this.connected() ? screen() : undefined, text => this.tell(text));
      this.#matrix.recover = (...args) => recover?.(...args);
      this.#matrix.keepPrevious = async (mark,prompt,content) => {
        if (active === this) await outgoing?.keepPrevious(mark,prompt,content);
      };
      this.#matrix.ledger = () => outgoing?.mark;
      this.#matrix.origin = () => page.mark;
      this.#matrix.waitForSelection = (id, op) => targetScreen.waitForSelection(id, op);
      this.#matrix.steerOnly = (id, op, text) => targetScreen.steerOnly(id, op, text);
      this.#matrix.canSubmit = (id, op) => active === this && targetScreen.permits(id, op);
    }
    this.url = url;
    this.protocol = protocols[0] ?? "";
    if (migrating && !protocols.includes("cowboy-device.offline")) this.#oldSide(protocols);
    else if (migrating) this.#lost("old");

    this.#newSide().catch(() => this.#lost("new"));
    this.#wait(watchFirst);
    if (migrating) return;
    // The GUI drops a line that is quiet for 8 seconds. It counts as connected,
    // and sends, after the live list alone.
    this.#alive = setInterval(() => this.#emit({ type: "ping" }), 3000);
  }

  // A side that stays silent must not keep the other one from working.
  #wait(retrying = false): void {
    // Bound a silent retry, including an identity read before the watch.
    // Widen the allowance on repeated timeouts. Once data arrives, keep
    // the full per-answer allowance for slow lists and conversations.
    const limit = retrying ? Math.min(ANSWER_MS, 2500 * 2 ** silentAttempts)
      : this.#begun - cameBack < BACK_MS ? BACK_MS : ANSWER_MS;
    clearTimeout(this.#limit);
    this.#limit = setTimeout(
      () => {
        if (this.readyState === Line.CLOSED || this.#both.open) return;
        if (retrying) silentAttempts++;
        if (this.#both.up.size === 0) return this.#finish(1006, false, "no_answer");
        for (const side of sides) if (!this.#both.up.has(side)) this.#lost(side);
      },
      Math.max(this.#patience, limit),
    );
  }

  /** An attempt from before the return waits for an answer the phone has cut.
   *  Its end lets the GUI open the next one at once. A line that is up is asked
   *  by the GUI's own probe, unless it waits for such an answer itself. That
   *  probe does not use the stream, which can be cut without a word: it has to
   *  say something in time. */
  returned(): void {
    const since = this.#both.open ? this.#following.since : this.#begun;
    if (since !== undefined && cameBack - since > 2000) return this.#finish(1006, false, "slept");
    if (migrating || !this.#both.open) return;
    const heard = this.#heard;
    clearTimeout(this.#silence);
    this.#silence = setTimeout(() => {
      if (this.#heard === heard && this.#following.since === undefined) this.#finish(1006, false, "silent_return");
    }, Math.max(WAKE_MS, heard + BEAT_MS - Date.now()));
  }

  // Without an old side the limit is one per answer: a slow line gets through
  // step by step.
  #answered(): void {
    if (!migrating && this.readyState !== Line.CLOSED && !this.#both.open) this.#wait();
  }

  #connected(): void {
    clearInterval(this.#alive);
    if (!this.#both.up.has("new")) return;
    watchFirst = false;
    silentAttempts = 0;
    confirmed = 0;
    if (!migrating) timings.lineOpened();
    globalThis.dispatchEvent(new Event(CONNECTED));
    // An open form then reads its choices anew.
    globalThis.dispatchEvent(new Event("cowboy:agents-updated"));
    if (!migrating) notices.renew().catch(() => undefined);
  }

  /** Only a fresh service answer proves a phone's line after sleep.
   * The list and folders yield to the conversation, which may need more
   * than the page's eight seconds. Never put them on the probe's path. */
  #probe(message: Json): void {
    if (migrating || !this.#both.up.has("new")) return this.#emit(message);
    if (Date.now() > this.#heard + QUIET_MS) return this.#finish(1012, false, "silent");
    const signal = this.#end.signal;
    void check(signal).then(ok => {
      if (signal.aborted || active !== this) return;
      if (!ok || !this.connected()) return this.#finish(1012, false, "probe_failed");
      // This proof belongs only to the open line, never its replacement.
      confirmed = 0;
      this.#emit(message);
      // As before, simultaneous returns may share a pending refresh.
      return this.#matrix.refresh(signal, () => {});
    }).catch(() => this.#finish(1012, false, "probe_failed"));
  }

  #emit(message: Json): void {
    if (timingTrash()) message = trashClock.patch(message);
    if (this.readyState === Line.CONNECTING) {
      this.readyState = Line.OPEN;
      this.onopen?.(new Event("open"));
    }
    if (!migrating && this.#both.up.has("new")) waiting.take(message);
    if (!migrating && this.#both.up.has("new") && record(choice) && choice["mute"] === true) showMute(message);
    if (!migrating && active === this) earlier.take(message);
    if (active === this && targetScreen) message = targetScreen.receive(message);
    if (this.readyState === Line.OPEN)
      this.onmessage?.(new MessageEvent("message", { data: JSON.stringify(message) }));
  }

  // A change of either side opens the GUI's line anew. Its own recovery then reads
  // everything again and repeats unconfirmed texts under their first IDs.
  #lost(side: Side): void {
    if (this.readyState === Line.CLOSED) return;
    if (this.#both.up.has(side)) return this.#finish(1012, false);
    // No trustworthy old baseline yet. The first partial list would
    // delete the existing GUI's local drafts before we can cache them.
    if (side === "old" && saved().read("old") === undefined) return this.#finish(1012, false);
    if (this.#lostSides.has(side)) return;
    this.#lostSides.add(side);
    if (side === "old") this.#old?.close();
    else if (state !== "signed-out") {
      publish("away");
      // The GUI's own waits then lead to the next attempt.
      if (!migrating && !this.#both.settled("old")) return this.#finish(1006, false);
    }
    this.#both.missing(side);
    if (this.#both.open && this.#both.up.size === 0) return this.#finish(1006, false);
    if (side === "new" || migrating) this.#await(side).catch(() => this.#finish(1012, false));
  }

  async #await(side: Side): Promise<void> {
    while (!this.#end.signal.aborted) {
      await new Promise((resolve) => setTimeout(resolve, 5000));
      if (this.#end.signal.aborted) return;
      const signal = AbortSignal.any([this.#end.signal, AbortSignal.timeout(4000)]);
      const ok =
        side === "new"
          ? await check(signal).catch(() => false)
          : await network("/api/auth/status", { cache: "no-store", signal }).then(
              (r) => r.ok,
              () => false,
            );
      if (ok) return this.#finish(1012, false);
    }
  }

  #oldSide(protocols: readonly string[]): void {
    const socket = new Native(this.url, [...protocols]);
    this.#old = socket;
    socket.onmessage = (event: MessageEvent<unknown>): void => {
      if (this.#end.signal.aborted) return;
      const message: unknown = typeof event.data === "string" ? JSON.parse(event.data) : undefined;
      if (record(message)) this.#both.receive("old", message);
    };
    socket.onclose = (): void => this.#lost("old");
  }

  async #newSide(): Promise<void> {
    try {
      const watch = this.#matrix.watch(this.#end.signal);
      if (!migrating) {
        if (identity !== undefined) this.#remember();
        // The service checks the sign-in of each of these. Nobody takes an
        // answer before the page has confirmed it as well. A line that broke
        // is proved first, see above.
        if (!watchFirst && !firstSession) {
          this.#matrix.early(network, prepared);
          prepared = undefined;
        }
      }
      const first = watchFirst && state === "ready" && Date.now() < expires
        ? await watch.next() : undefined;
      if (first?.done || this.#end.signal.aborted) return this.#lost("new");
      if (first) {
        this.#answered();
        if (!firstSession) this.#matrix.early(network);
      }
      // Normally both checks run in parallel. In either order the list
      // and the outbox still wait for both answers.
      const kept = !migrating && Date.now() < Math.min(expires, confirmed + KEPT_MS);
      if (kept) publish("ready");
      const open = !migrating && state === "ready" && Date.now() < expires;
      // The page has asked already when it opens from the copy on this device.
      const early = opening?.then(() => state === "ready");
      const signed = kept ? Promise.resolve(true) : (early ?? check(this.#end.signal));
      if (!open && !(await signed)) return this.#lost("new");
      this.#matrix.loginOwner = () => descriptor?.["user_id"];
      const offers = this.#offers()
        .catch(() => undefined)
        .then((list) => {
          if (this.#end.signal.aborted) return list;
          const told = offered(list, !migrating);
          infoOffered = told["info"] === true;
          allBrowsers = !migrating && settingsOffers(list)["settings_sign_out_all"] === true;
          clearOffered = told["call_clear"] === true;
          Object.assign(globalThis, { matrixOffers: { ...told, ...settingsOffers(list) } });
          offerRead(list);
          if (!migrating && record(list)) timings.offer(list["timings"] === true);
          return list;
        });
      const watched = Promise.resolve(first ?? watch.next()).then(result => {
        if (result.done || this.#end.signal.aborted) throw new Error("watch");
      });
      watched.catch(() => undefined);
      if (!await signed || this.#end.signal.aborted || state !== "ready") return this.#lost("new");
      if (migrating) await watched;
      else {
        this.#answered();
        this.#remember();
        this.#both.deviceOnly(deviceRows(saved().read("old") ?? []));
      }
      if (!migrating && record(choice) && choice["folders"] === true) this.#matrix.earlyFolders();
      await this.#matrix.connect(
        (message) => {
          // While the old server exists, titles, order, folders and Machines come from there.
          const shared =
            message["type"] === "machines" ||
            (message["type"] === "sync_patch" && !/^(queue|mobile-review):/.test(String(message["state"])));
          if (!this.#end.signal.aborted && !(migrating && shared))
            this.#both.receive("new", message);
        },
        offers.finally(() => this.#answered()),
        ((migrating ? saved() : page.shelf).read("new") ?? []).map((row) => String(row["id"])),
        migrating ? undefined : message => {
          if (!this.#end.signal.aborted && state === "ready" && !page.left && !document.hidden) this.#emit(message);
        },
        migrating ? undefined : watched,
      );
      this.#matrix.broken = () => this.#lost("new");
      this.#matrix.looking = screen;
      this.#matrix.grows = !migrating && record(choice) && choice["transcript_follow"] === true;
      this.#connected();
      if (targetScreen && active === this) reviewSubmit.recover();
      if (!migrating) {
        this.#matrix.refreshMachines = followMachines(this.#end.signal,
          () => state === "ready" && record(choice) && choice["settings_machines"] === true,
          signal => snapshot("machines", call, signal),
          rows => this.#matrix.capacity(rows));
      }
      const draftsChanged = () => library.announce((message) => this.#both.receive("new", message), this.#end.signal).catch(() => undefined);
      if (!migrating) void draftsChanged();
      this.#heard = Date.now();
      if (this.#matrix.behind) this.#following.take("");
      for await (const session of watch) {
        this.#heard = Date.now();
        if (session === null || session === "beat") this.#both.receive("new", { type: "ping" });
        if (session === "library") {
          if (!migrating) void draftsChanged();
        } else if (session !== "beat") this.#following.take(session ?? "");
      }
    } catch {
      // The missing side retains its shelf until the next complete connection.
    }
    this.#lost("new");
  }

  /** While the old server exists, it carries the page without these. */
  async #offers(): Promise<unknown> {
    if (migrating) {
      const reply = await projects(AbortSignal.any([this.#end.signal, AbortSignal.timeout(2500)]));
      return reply.ok ? await reply.json() : undefined;
    }
    const good = await untilOffered(projects, {
      end: this.#end.signal,
      limit: ANSWER_MS,
      began: (limit) => {
        this.#patience = limit > ANSWER_MS ? limit : 0;
        if (this.#patience) this.#answered();
      },
      ends: (reply) => {
        if (reply.status === 401) publish("signed-out");
        else this.#same(reply);
        return reply.status === 401;
      },
    });
    this.#patience = 0;
    if (!good || this.#end.signal.aborted) return;
    enableDelivery(good.reply, good.list);
    return good.list;
  }

  /** Where the pages of the list began is kept on the device, like the list. */
  #remember(): void {
    const store = saved();
    this.#matrix.listPages = new Pages({
      load: () => store.load("recent-list-pages"),
      save: (text) => store.save("recent-list-pages", text),
    });
  }
  /** Reads the conversation the page asked for while the line still opens. */
  prepare(session: string, cancel: AbortSignal): void {
    if (!this.reading() && !watchFirst) this.#matrix.earlyConversation(session, network, cancel);
  }

  /** `why` is one of a few fixed words, for the timings. */
  #finish(code: number, wasClean: boolean, why = "lost"): void {
    if (this.readyState === Line.CLOSED) return;
    if (!migrating && active === this) timings.lineCloses(why, Date.now() - this.#begun);
    // Resolve any open side panel as unconfirmed while the page still
    // accepts its matched event. A new connection must not resend it.
    this.#matrix.paid?.close();
    this.#matrix.stopMissing?.();
    this.#matrix.close();
    this.#following.end();
    this.readyState = Line.CLOSED;
    clearTimeout(this.#limit);
    clearTimeout(this.#silence);
    clearInterval(this.#alive);
    if (active === this) {
      if (!migrating && !wasClean) watchFirst = true;
      active = undefined;
      targetScreen?.reset();
      clearTimeout(timer);
    }
    this.#end.abort();
    this.#old?.close();
    this.onclose?.(new CloseEvent("close", { code, wasClean }));
  }

  selected: string | undefined;
  send(raw: string): void {
    if (this.readyState !== Line.OPEN) return;
    const message: unknown = JSON.parse(raw);
    if (!record(message)) return;
    if (!migrating && message["type"] === "open_session" && typeof message["session_id"] === "string") {
      this.selected = message["session_id"];
      priority.select(this.selected);
      this.#matrix.select(this.selected);
    }
    if (message["type"] === "connection_probe") return this.#probe(message);
    // The page holds settings, folders and the like; the refusal is the last guard.
    if (!migrating && message["type"] === "auth_activity") return;
    const target = route(message, this.#both.up, !migrating);
    const review = targetScreen?.bindReview(message);
    if (targetScreen && review) {
      void reviewSubmit.take(message, async () => {
        if (review === "submit" && target.tag === "to" && target.side === "new" &&
            active === this && this.connected()) return this.#matrix.submitReview(message);
        return false;
      }).finally(() => targetScreen.finishReview(String(message["cmid"])));
      return;
    }
    if (target.tag === "refused")
      return this.#emit({
        type: "error",
        ...(target.session === undefined ? {} : { session_id: target.session }),
        message: target.reason,
      });
    if (target.side === "new") this.#matrix.receive(message).catch(() => this.#lost("new"));
    else this.#old?.send(raw);
  }

  tell(message: string): void {
    this.#emit({ type: "error", message });
  }

  close(): void {
    this.#finish(1000, true, "page_closed");
  }
}

Object.assign(globalThis, {
  WebSocket: new Proxy(Native, {
    construct(target, [url, protocols]: [string, string[] | string | undefined]): object {
      const address = new URL(url, location.href);
      if (
        address.pathname === "/ws" &&
        address.host === location.host &&
        address.protocol.replace(/^ws/, "http") === location.protocol
      )
        return new Line(url, typeof protocols === "string" ? [protocols] : (protocols ?? []));
      if (!migrating) {
        const picture = address.host === location.host ? browserStream(address, choice) : undefined;
        if (picture === undefined || state !== "ready") throw new Error("This connection is unavailable.");
        return new target(picture, protocols);
      }
      return new target(url, protocols);
    },
  }),
});

// In the old-off shell this classic script owns loading the unchanged module.
// A device copy grants no network access. Only check() can publish ready.
let returning = false;
let started = false;
/** What the first line will ask for anyway, asked while the code of the page is
 *  on its way. The service checks the sign-in of each of these, and the line
 *  takes no answer before the page knows the person. */
let prepared: Service | undefined;
let preparedProjects: Promise<Response> | undefined;
const projects = (signal: AbortSignal): Promise<Response> => {
  const init: RequestInit = { cache: "no-store", redirect: "error", signal };
  const before = preparedProjects;
  preparedProjects = undefined;
  return before?.catch(() => network("/v1/projects", init)) ?? network("/v1/projects", init);
};
function prepare(): void {
  preparedProjects = projects(AbortSignal.timeout(ANSWER_MS));
  preparedProjects.catch(() => undefined);
  if (firstSession) return;
  prepared = new Service(network, undefined, undefined, listings, firstSession, priority, tailScope);
  prepared.earlyList(0);
  prepared.earlyFolders();
}
let opening: Promise<void> | undefined;
async function open(): Promise<void> {
  try {
    if (!await check(AbortSignal.timeout(ANSWER_MS)) && state === undefined) publish("away");
  } catch {
    publish("away");
  } finally {
    opening = undefined;
  }
}
if (!migrating) {
  const start = (): void => {
    // As in the old page, a stale identity can name a local replica. Require
    // the binding written on a successful login, never infer it from a list.
    const ended = new URLSearchParams(location.search).has("sign-in");
    try {
      returning = !ended && localStorage.getItem(IDENTITY) !== null;
      if (returning) {
        const owner = saved().load("person");
        returning = !!owner && sameOwner(localStorage, owner);
      }
    } catch { returning = false; }
    if (!returning) {
      identity = undefined;
      localStorage.removeItem(IDENTITY);
    }
    const cachedUser = returning ? principal() : undefined;
    globalThis.addEventListener("storage", event => {
      if (!(event instanceof StorageEvent)) return;
      if (event.storageArea !== localStorage || (event.key !== IDENTITY && event.key !== null)) return;
      if (!returning && !descriptor) return;
      if (event.newValue !== null && principal() === (descriptor?.["user_id"] ?? cachedUser)) return;
      publish("signed-out");
    });
    try {
      layouts = new BroadcastChannel("matrix-layout");
      layouts.onmessage = ({data}: MessageEvent<unknown>) => {
        if (record(data) && descriptor && data["dataset"] === descriptor["dataset_id"])
          layoutChanged(data["revision"]);
      };
    } catch { /* A browser without channels still refreshes the editing tab. */ }
    timings.appOpens();
    if (returning) publish("away");
    // The original module registers the worker and immediately checks for
    // changes. A controlled navigation already has an installed worker.
    const workers = navigator.serviceWorker;
    if (workers?.controller && firstSession) {
      const register = workers.register.bind(workers);
      workers.register = async (url, options) => {
        if (url === "/sw.js") await afterOpening();
        return register(url, options);
      };
    }
    opening = open();
    if (!ended) prepare();
    targetScreen?.start(() => say("Check the open conversation. Nothing was sent."));
    // Before the page reads them.
    earlier.start();
    const enabled = (key: string) => state === "ready" && !!active?.connected() && record(choice) && choice[key] === true;
    guardSheetOpening();
    phoneEdit(() => enabled("queue_control"));
    findInConversation(() => record(choice) && choice["transcript_search"] === true ? active?.connected() : undefined);
    if (!ended) phonePin(() => enabled("message_pins"));
    // Copies from before a restore go before the page can read them.
    const drop = dropCopies();
    const run = () => openMain(main, integrity);
    if (drop) void Promise.race([drop, new Promise(resolve => setTimeout(resolve, 5000))]).catch(() => undefined).then(run);
    else run();
    watchSessionMenus(() => record(choice) ? choice : undefined, LATER);
    // A sign-out reloads the page before a slow browser has dropped its address.
    notices.finishLeaving().catch(() => undefined);
    // After the GUI's own handlers, which allow the next attempt to start at once.
    const back = (): void => {
      if (document.visibilityState === "hidden") return;
      cameBack = Date.now();
      page.check();
      setTimeout(() => active?.returned(), 0);
    };
    globalThis.addEventListener("keydown", event => {
      if (!(event instanceof KeyboardEvent) || !(event.metaKey || event.ctrlKey) ||
          (event.key !== "Enter" && event.code !== "Enter" && event.code !== "NumpadEnter") ||
          folderTrashEnabled() || !folderTrashConfirmation(event.composedPath(), true)) return;
      event.preventDefault();
      event.stopImmediatePropagation();
      active?.tell(LATER);
    }, true);
    document.addEventListener("click", event => {
      const path = event.composedPath();
      if (!heldAction(path, browsersOffered(choice)) && (folderTrashEnabled() || !folderTrashConfirmation(path))) return;
      event.preventDefault();
      event.stopImmediatePropagation();
      active?.tell(LATER);
    }, true);
    for (const press of ["click", "auxclick"] as const)
      document.addEventListener(press, event => transcriptLink(event,
        (session,href) => active?.connected()?.followFile(session,href) ?? false,
        notice => active?.tell(notice)), true);
    for (const look of ["pointerover", "focusin"]) document.addEventListener(look, linkTarget, { passive: true });
    globalThis.addEventListener("online", back);
    globalThis.addEventListener("storage", () => page.check());
    // The first pageshow can arrive seconds after the cached app starts.
    // Only a return from the back/forward cache is a wake-up.
    globalThis.addEventListener("pageshow", event => { if (event instanceof PageTransitionEvent && event.persisted) back(); });
    document.addEventListener("visibilitychange", () => {
      back();
      if (active?.connected() !== undefined) waiting.show().catch(() => undefined);
    });
  };
  if (document.readyState === "loading")
    document.addEventListener("DOMContentLoaded", start, { once: true });
  else start();
}
