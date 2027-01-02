import { isTruthy } from "./truth.ts";
import { forgetTail } from "./tail.ts";
import { UiLogs } from "./uiLogs.ts";
import { OpenFirst } from "./openFirst.ts";
import { keepApproval, offerApproval } from "./approvalRecovery.ts";
import {guardPending} from "../install/prompt-guard.ts";
import { submitKey, ReviewSubmit } from "./reviewSubmit.ts";
import { BrowserJournal, Delivery, ledger, type Decision, type SlowMessage } from "./dispatch.ts";
import { type Drawn } from "./providerMarks.ts";
import { guardSheetOpening, phoneEdit, phonePin } from "../install/phone-guard.ts";
import { watchMute } from "./sessionMute.ts";
import { linkTarget, transcriptLink } from "./fileLinks.ts";
import { ReviewState } from "./reviewState.ts";
import { ExtensionManagement } from "./extensionManagement.ts";
import { CheckoutReport } from "./checkouts.ts";
import { Timings } from "./timings.ts";
import { TrashClock } from "./trashClock.ts";
import { Library } from "./library.ts";
import { SessionTools } from "./sessionTools.ts";
import { foregroundRead } from "./occupancy.ts";
import { accountActionForPerson, settings } from "./settings.ts";
import { reviews } from "./reviews.ts";
import { array, record } from "../crates/service/contract.generated.ts";
import { away } from "./both.ts";
import { readIdentity, sameOwner } from "./startPage.ts";
import { access, Saved, type Access } from "./shelf.ts";
import { findInConversation } from "../install/find-guard.ts";
import { Matrix } from "./line.ts";
import { Attachments } from "./uploads.ts";
import { newSession, Service, type Listings } from "./service.ts";
import type { Json } from "./wire.ts";
import { accountProvider } from "./placements.ts";
import { readOffers, unlessEnded } from "./offers.ts";
import { loadLists } from "./listCopies.ts";
import { me } from "./address.ts";
import { Subscription } from "./push.ts";
import { watchSessionMenus } from "../install/session-menu-guard.ts";
import { screen } from "../install/prompt-guard.ts";
import { openingSession, PromptTarget } from "./promptTarget.ts";
import { Presses, withoutHolds } from "./pressed.ts";
import { dropCopies, dropScreen, endCopies, PageLedger, startAgain } from "./pageLedger.ts";
import { Waiting } from "./waiting.ts";
import { EarlierText } from "./earlierText.ts";
import { NO_REMOVAL } from "./accountRights.ts";
import { LATER, heldAction, folderTrashConfirmation, removesAccount } from "./held.ts";
import type { Edit, Edited } from "./queue.ts";
import { type Change, type Changed } from "./manage.ts";
import { signedTransport } from "./proof.ts";
import { browsersOffered, browserStream } from "./machineBrowser.ts";
import { deviceDataset, keepStorage, localTransport, openMain, validDataset } from "./off.ts";
import { movedAccounts } from "../install/claude-guard.ts";
import type { PageContext } from "./pageContext.ts";
import { Line } from "./pageSocket.ts";
import { PageRoutes } from "./pageRoutes.ts";
import { seeing } from "./seen.ts";
const extensionManager = new ExtensionManagement();
let allBrowsers = false;
// Installed before the GUI bundle. Keep the original signed line and request
// bytes for the old service. The second login never authorizes that line.

const migrating = document.currentScript?.dataset["old"] !== "off";
const main = document.currentScript?.dataset["main"];
const integrity = document.currentScript?.dataset["integrity"];
let descriptor: Json | undefined;
const told = (code: string, level: string): void => timings.fault(code, level);
let uiLogs = new UiLogs(told);
if (!migrating) localTransport();
else signedTransport(() => principal() !== undefined && saved().read("old") !== undefined);
const timings = new Timings(seeing(globalThis.fetch.bind(globalThis)),
  /adapter-([0-9a-f]{12})/.exec(document.currentScript?.getAttribute?.("src") ?? "")?.[1] ?? "");
const network: typeof timings.fetch = migrating ? globalThis.fetch.bind(globalThis) : async (input, init) => {
  const reply = await timings.fetch(input, init);
  if (active == null && watchFirst && (reply.ok || reply.status === 304) &&
      new URL(input instanceof Request ? input.url : input, location.href).origin === location.origin)
    globalThis.dispatchEvent(new Event("matrix:server-reached"));
  return reply;
};
const Native = globalThis.WebSocket;
/** The conversation of the address. The page takes it out before its line starts. */
const asked = !migrating && (main != null && main !== "") && isTruthy(globalThis.location) ? openingSession(new URL(location.href)) :
  globalThis.location?.search !== "" ? new URLSearchParams(location.search).get("session") ?? undefined : undefined;
// Plain text, like the refusals of the old server. The page shows it as it is.
const no = (error: string, status = 503): Response => new Response(error, { status });
let active: Line | undefined;
if (!migrating) watchMute((id, muted) => {
  const line = active;
  const matrix = line?.connected();
  if (matrix == null || !record(choice) || choice["mute"] !== true) return;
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
    if (typeof ask !== "function" || Reflect.apply(ask, undefined, []) === true) return;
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
const page: PageLedger = new PageLedger(saved, () => void (startAgain() && anew().catch(error => globalThis.reportError(error))));
/** Every answer passes here before anything of it is taken over. */
function same(reply: Response): void {
  const mark = migrating ? undefined : ledger(reply);
  if ((mark != null && mark !== "") && !page.learn(mark)) throw new Error("The service was restored.");
}
// The page asks at each press and stores the answer with the text.
const presses = new Presses();
if (!migrating && main !== undefined)
  Object.assign(globalThis, {
    matrixOfflineStop: async (session: string, operation: string, mark: string) => {
      if ((identity == null || identity === "") || !newSession(session) || state === "signed-out" || page.left ||
          mark !== page.mark || mark === "" || outgoing?.older === true) throw Error("Check sign-in and ledger");
      await new BrowserJournal().withdraw(identity,mark,session,operation);
    },
    matrixPress: (session: string) => {
      if (!newSession(session)) return;
      return { ...presses.press(session), ...((page.mark != null && page.mark !== "") ? { ledger: page.mark } : {}) };
    },
    // Called once a row stands in the state of the page.
    matrixShown: (session: string, hold: unknown) => presses.see(session, hold),
    // The copies the page keeps by itself.
    matrixLedger: page,
    matrixCanSeek: (session: string) => active?.reading()?.canSeek(session) === true,
  });
const targetScreen = migrating || main === undefined ? undefined : new PromptTarget(() => descriptor?.["dataset_id"], () => outgoing?.mark);
if (targetScreen != null) targetScreen.kept = () => {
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
/** A closed line carries no notice. */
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
  uiLogs = new UiLogs(told);
  sessionTools = new SessionTools();
  publish("signed-out");
}
/** Invalidate outstanding reads before another tab or a late reply can
 * reopen this screen. A successful explicit logout reloads in the page. */
function forgetPage(instead?: string): void {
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
  endCopies(instead);
  if (returning || started) {
    targetScreen?.reset(true);
    globalThis.dispatchEvent(new Event("matrix-device-closed"));
    keepApproval(identity);
    if (descriptor != null || !started) void storedBeforeReload().then(() => location.reload()).catch(error => globalThis.reportError(error));
  }
  returning = false;
}

function publish(next: Access, finishReply = false, instead?: string): void {
  if (next === "signed-out") {
    trashClock.clear();
    timings.clear();
    if (!migrating) forgetPage(instead);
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
    reviewState = new ReviewState(localStorage);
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
    return !migrating && (user != null && user !== "") && !page.left ? JSON.stringify([user, page.mark]) : undefined;
  } catch { return; }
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

/** What a new session can be made of, as last read. The page's projects follow it. */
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
  matrixStanding: (session: string) => active?.reading()?.standing(session),
});
const READABLE = "matrix-readable";
let layouts: BroadcastChannel | undefined;
async function check(signal: AbortSignal): Promise<boolean> {
  const generation = signOutGeneration;
  const raw = await readIdentity(network, signal, !migrating && !started);
  if (generation !== signOutGeneration || (signal.aborted && raw !== null)) return false;
  if (!migrating && descriptor === undefined) {
    if (!record(raw) || typeof raw["person"] !== "string" || raw["person"] === "") {
      // A quick sign-in can navigate away before the page registers
      // its worker. Give the return trip the same retrying asset loader.
      if (raw === null && (main != null && main !== "") && isTruthy(navigator.serviceWorker) && navigator.serviceWorker.controller == null)
        void navigator.serviceWorker.register("/sw.js").catch(() => undefined);
      publish(raw === null ? "signed-out" : "away");
      return false;
    }
    if (!sameOwner(localStorage, raw["person"]) || Number(raw["expires_ms"]) <= Date.now()) {
      publish("signed-out", false, raw["person"]);
      return false;
    }
    const dataset = await deviceDataset(localStorage, raw["person"]);
    if (generation !== signOutGeneration) return false;
    if (returning && identity !== JSON.stringify([dataset["user_id"], dataset["dataset_id"]])) {
      publish("signed-out", false, raw["person"]);
      return false;
    }
    await library.bind(raw["person"], dataset["dataset_id"]);
    if (signal.aborted || generation !== signOutGeneration) return false;
    descriptor = dataset;
    bind(descriptor);
  }
  const bound = !migrating && record(raw) ? saved().load("person") : null;
  if (bound !== null && record(raw) && bound !== raw["person"]) {
    publish("signed-out", false, String(raw["person"]));
    return false;
  }
  const next = access(saved(), raw, Date.now());
  clearTimeout(timer);
  if (next === "ready" && record(raw) && typeof raw["expires_ms"] === "number") {
    expires = raw["expires_ms"];
    const expire = (): void => {
      const left = expires - Date.now();
      if (left <= 0) publish(migrating ? "signed-out" : "away"); // Only the service ends it, and then the copies go.
      else timer = setTimeout(expire, Math.min(2147483647, left));
    };
    timer = setTimeout(expire, Math.min(2147483647, expires - Date.now()));
  }
  publish(next);
  confirmed = next === "ready" ? Date.now() : 0;
  if (!migrating && next === "ready" && !started) {
    if ((identity != null && identity !== "")) offerApproval(identity);
    routes.recallCreation();
    started = true;
    keepStorage();
    void routes.settleCreation().catch(error => globalThis.reportError(error));
  }
  return next === "ready";
}

let outgoing: Delivery | undefined;
const delayed = new Map<string, SlowMessage>();
function showSlow(id?: string, item?: SlowMessage): void {
  if (id === undefined) delayed.clear();
  else if (item != null) delayed.set(id,item);
  else delayed.delete(id);
  Object.assign(globalThis,{matrixSlowMessages:[...delayed.values()]});
  globalThis.dispatchEvent(new Event("matrix-waiting-decision"));
}
function present(decision?: Decision): void {
  Object.assign(globalThis,{matrixWaitingDecision:decision});
  globalThis.dispatchEvent(new Event("matrix-waiting-decision"));
}
if (targetScreen != null) guardPending((session,id) => {
  if (!isTruthy(localStorage.getItem(submitKey(session,id)))) return;
  if (outgoing != null) return outgoing.close(session,id);
  active?.tell("Check this message when connected before taking it back.");
  return Promise.resolve(false);
});
/** Whether the service takes what a person knew of the holds with a text. */
let holdsTaken = true;
/** A good list without a mark comes from a service before the marks, after a
 *  way back. The texts under the last mark still belong to it. */
function enableDelivery(reply: Response, list?: unknown): void {
  if (migrating || !reply.ok || (identity == null || identity === "")) return;
  const named = ledger(reply);
  if (list !== undefined) holdsTaken = record(list) && list["prompt_holds"] === true;
  const mark = named ?? (list === undefined ? undefined : page.mark);
  if ((mark == null || mark === "") || !isTruthy(navigator.locks) || !page.learn(mark)) return;
  if (outgoing == null || outgoing.owner !== identity || outgoing.mark !== mark) {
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
        if (outgoing === sender && state === "ready" && ledger(fresh) !== mark) enableDelivery(fresh);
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
  if (isTruthy(wait)) {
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
    const reply = await checked(path, { ...init, signal: init.signal != null ? AbortSignal.any([signal, init.signal]) : signal });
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
  // Its own small read, beside the large one and not behind it.
  const clocks = timingTrash() && (path === "/v1/folders" || path === "/v1/drafts/library") ? trashClock.beside(call) : undefined;
  const reply = await (outgoing != null ? outgoing.call(path, init) : direct(path, init));
  same(reply);
  if (reply.ok && path === "/v1/trash" && init.method === "POST") checkoutReport.refresh();
  if (reply.ok && clocks !== undefined) await clocks((await reply.clone().text()).includes('"trashed_'));
  return reply;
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
const app:PageContext={
  extensionManager, migrating, main, network, asked, no, notices, storedBeforeReload,
  firstSession, page, targetScreen, waiting, library, trashClock, timingTrash, signedOut, person,
  principal, dataset, cached, boot, bind, saved, choiceReads, offerRead, drawn, priority,
  READABLE, call, folderTrashEnabled, open, timings, Native, same, presses, reviewSubmit, earlier,
  activate, publish, tailScope, check, enableDelivery,
  get allBrowsers(){return allBrowsers;}, set allBrowsers(value){allBrowsers=value;},
  get descriptor(){return descriptor;},
  get uiLogs(){return uiLogs;},
  get active(){return active;}, set active(value){active=value;},
  get listProgress(){return listProgress;}, set listProgress(value){listProgress=value;},
  get state(){return state;},
  get expires(){return expires;},
  get signOutGeneration(){return signOutGeneration;},
  get identity(){return identity;}, set identity(value){identity=value;},
  get choice(){return choice;},
  get chosenAt(){return chosenAt;},
  get layouts(){return layouts;},
  get outgoing(){return outgoing;},
  get leaving(){return leaving;},
  get sessionTools(){return sessionTools;},
  get infoOffered(){return infoOffered;}, set infoOffered(value){infoOffered=value;},
  get clearOffered(){return clearOffered;}, set clearOffered(value){clearOffered=value;},
  get CONNECTED(){return CONNECTED;},
  get ANSWER_MS(){return ANSWER_MS;},
  get KEPT_MS(){return KEPT_MS;},
  get returning(){return returning;},
  get opening(){return opening;}, set opening(value){opening=value;},
  get recover(){return recover;},
  get listings(){return listings;},
  get timer(){return timer;},
  get confirmed(){return confirmed;}, set confirmed(value){confirmed=value;},
  get uploads(){return uploads;},
  get BACK_MS(){return BACK_MS;},
  get cameBack(){return cameBack;},
  get watchFirst(){return watchFirst;}, set watchFirst(value){watchFirst=value;},
  get silent(){return silent;}, set silent(value){silent=value;},
  get silentAttempts(){return silentAttempts;}, set silentAttempts(value){silentAttempts=value;},
  get QUIET_MS(){return QUIET_MS;},
  get BEAT_MS(){return BEAT_MS;},
  get WAKE_MS(){return WAKE_MS;},
  get reviewState(){return reviewState;},
  get prepared(){return prepared;}, set prepared(value){prepared=value;},
  get projects(){return projects;},
};
const routes=new PageRoutes(app);
Object.assign(globalThis, { fetch: routes.intercepted.bind(routes) });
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
// The last line broke. The next one has the short limit of a retry.
let watchFirst = false;
/** It broke because an answer did not come. WebKit can then still give dead
 *  connections to parallel GETs: one answer proves the line before those. */
let silent = false;
let silentAttempts = 0;
/** A sign-in confirmed for the page or for a failed attempt counts this long. */
const KEPT_MS = 30_000;
/** The service says something every ten seconds. */
const QUIET_MS = 25_000;
/** One of them, and the answers that are read for it. */
const BEAT_MS = 15_000;
/** What waited for the page while it slept arrives within this time. */
const WAKE_MS = 3000;

let reviewState = new ReviewState(localStorage);

Object.assign(globalThis, {
  WebSocket: new Proxy(Native, {
    construct(target, [url, protocols]: [string, string[] | string | undefined]): object {
      const address = new URL(url, location.href);
      if (
        address.pathname === "/ws" &&
        address.host === location.host &&
        address.protocol.replace(/^ws/, "http") === location.protocol
      )
        return new Line(app,url, typeof protocols === "string" ? [protocols] : (protocols ?? []));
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
  return before === undefined ? readOffers(network, saved, init) : unlessEnded(before, signal).catch(() => readOffers(network, saved, init));
};
function prepare(): void {
  preparedProjects = projects(AbortSignal.timeout(4 * ANSWER_MS)); // The line that takes it ends it sooner when it is silent.
  preparedProjects.catch(() => undefined);
  loadLists(saved, listings);
  // With copies here the conversation shows before any answer. 128 frames, as the line asks for.
  if (firstSession != null && firstSession !== "" && returning) return;
  prepared = new Service(network, undefined, undefined, listings, firstSession, priority, tailScope);
  if (firstSession != null && newSession(firstSession)) prepared.earlyConversation(firstSession, 128);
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
        returning = isTruthy(owner) && sameOwner(localStorage, owner);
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
      if (!returning && descriptor == null) return;
      if (event.newValue !== null && principal() === (descriptor?.["user_id"] ?? cachedUser)) return;
      publish("signed-out");
    });
    try {
      layouts = new BroadcastChannel("matrix-layout");
      layouts.onmessage = ({data}: MessageEvent<unknown>) => {
        if (record(data) && descriptor != null && data["dataset"] === descriptor["dataset_id"])
          routes.layoutChanged(data["revision"], data["scope"]);
      };
    } catch { /* A browser without channels still refreshes the editing tab. */ }
    timings.appOpens();
    if (returning) publish("away");
    // The original module registers the worker and immediately checks for
    // changes. A controlled navigation already has an installed worker.
    const workers = navigator.serviceWorker;
    if (workers?.controller != null && (firstSession != null && firstSession !== "")) {
      const register = workers.register.bind(workers);
      workers.register = async (url, options) => {
        if (url === "/sw.js") await routes.afterOpening();
        return register(url, options);
      };
    }
    opening = open();
    if (!ended) prepare();
    targetScreen?.start(() => say("Check the open conversation. Nothing was sent."));
    // Before the page reads them.
    earlier.start();
    const enabled = (key: string) => state === "ready" && isTruthy(active?.connected()) && record(choice) && choice[key] === true;
    guardSheetOpening();
    phoneEdit(() => enabled("queue_control"));
    findInConversation(() => record(choice) && choice["transcript_search"] === true ? active?.connected() : undefined);
    if (!ended) phonePin(() => enabled("message_pins"));
    // Copies from before a restore go before the page can read them.
    const drop = dropCopies();
    const run = () => openMain(main, integrity);
    if (drop != null) void Promise.race([drop, new Promise(resolve => setTimeout(resolve, 5000))]).catch(() => undefined).then(run).catch(error => globalThis.reportError(error));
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
      const removal = removesAccount(path);
      if (!removal && !heldAction(path, browsersOffered(choice)) && (folderTrashEnabled() || !folderTrashConfirmation(path))) return;
      event.preventDefault();
      event.stopImmediatePropagation();
      active?.tell(removal ? NO_REMOVAL : LATER);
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
