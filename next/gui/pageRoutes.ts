import { translationRequest } from "./translation.ts";
import { isTruthy } from "./truth.ts";
import { more } from "./more.ts";
import { artifactPath, widgetPath, widgetRequest } from "./widgets.ts";
import { showLoginSteps } from "../install/login-guard.ts";
import { catalog, hosts } from "./providerMarks.ts";
import { labelled } from "./names.ts";
import { pageRequest } from "./pages.ts";
import { projectChecks } from "./checks.ts";
import { automationRequest } from "./automations.ts";
import { operationalRead } from "./operations.ts";
import { located } from "./maintenance.ts";
import { sessionDraftRequest } from "./library.ts";
import { dismissPath, dismissCalls, visibleCalls } from "./callVisibility.ts";
import { stopCall, stopPath } from "./callStop.ts";
import { childPath } from "./children.ts";
import { documents, documentRequest } from "./documents.ts";
import { skillRequest } from "./skills.ts";
import { agentRequest } from "./agentCatalog.ts";
import { resources } from "./resources.ts";
import { dashboard, dashboardPath } from "./dashboard.ts";
import { initialInventory, sessionLogin } from "./sessionLogin.ts";
import { handoff } from "./handoff.ts";
import { linksOffered, linked } from "./linked.ts";
import { tasks, taskMethod } from "./tasks.ts";
import { record } from "../crates/service/contract.generated.ts";
import { away } from "./both.ts";
import { Creation, destination, refuse } from "./create.ts";
import { noneYet } from "./none.ts";
import { callRead } from "./called.ts";
import { checkoutRead } from "./checkout.ts";
import { inspect } from "./paths.ts";
import { Saved } from "./shelf.ts";
import type { Json } from "./wire.ts";
import { agents, duplicateOptions, options, placement, supported } from "./placements.ts";
import { logout, status } from "./address.ts";
import { presence } from "./push.ts";
import { creationOpen, creationTitle } from "../install/session-menu-guard.ts";
import { conversationPaint } from "../install/prompt-guard.ts";
import { LATER } from "./held.ts";
import { accountRights, agentUse, markInitiated, rightsPath, withAgentUse } from "./accountRights.ts";
import { browserRequest, withBrowsers } from "./machineBrowser.ts";
import { cachePath, sessionCache } from "./cacheRenewal.ts";
import { keyEntry } from "./keyEntry.ts";
import type { PageContext } from "./pageContext.ts";

export class PageRoutes {
  readonly app:PageContext;
  constructor(app:PageContext){this.app=app;}
  async waitForList(signal: AbortSignal, conversation = false): Promise<void> {
    const readyLine = () => conversation ? this.app.active?.reading() : this.app.active?.connected();
    if (!signal.aborted && readyLine() == null)
      await new Promise<void>((resolve) => {
        const idle = new AbortController();
        const end = AbortSignal.any([signal, idle.signal]);
        const started = Date.now();
        const check = () => {
          const left = Math.max(started, this.app.listProgress) + this.app.ANSWER_MS - Date.now();
          if (left > 0) wait = setTimeout(check, left);
          else idle.abort();
        };
        let wait = setTimeout(check, this.app.ANSWER_MS);
        end.addEventListener("abort", () => { clearTimeout(wait); resolve(); }, { once: true });
        // A superseded line can finish its list while its replacement is opening.
        const ready = (): void => {
          if (readyLine() == null) return;
          idle.abort();
          globalThis.removeEventListener(this.app.CONNECTED, ready);
          resolve();
        };
        globalThis.addEventListener(this.app.CONNECTED, ready, { signal: end });
        if (conversation) globalThis.addEventListener(this.app.READABLE, ready, { signal: end });
      });
  }
  async readChoice(signal: AbortSignal): Promise<boolean> {
    const read = new AbortController();
    const go = (): void => read.abort();
    this.app.choiceReads.add(go);
    await this.waitForList(AbortSignal.any([signal, read.signal])).finally(() => this.app.choiceReads.delete(go));
    // The line has just read them.
    if (Date.now() < this.app.chosenAt + this.app.KEPT_MS) return true;
    const reply = await this.app.call("/v1/projects", { signal: AbortSignal.timeout(this.app.ANSWER_MS) });
    if (!reply.ok) return false;
    this.app.offerRead(await reply.json());
    this.app.active?.connected()?.offer(this.app.choice);
    return true;
  }
  /** The questions of the present creation form, answered from the service. */
  async form(req: Request, path: string): Promise<Response | undefined> {
    switch (req.method + " " + path) {
      case "POST /api/cards/query": {
        const asked: unknown = await req.json();
        if (this.app.choice === undefined) await this.readChoice(req.signal).catch(() => false);
        return resources(asked, this.app.choice, this.app.call, req.signal).catch(() => this.app.no("Resource unavailable."));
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
        const read = await this.readChoice(req.signal).catch(() => false);
        const list = read
          ? markInitiated(agents(this.app.choice), await agentUse(this.app.choice, this.app.call)) : [];
        return list.length === 0
          ? this.app.no("No account of this service takes new sessions now.")
          : Response.json({ agents: labelled(this.app.choice, list) });
      }
      case "GET /api/agents/options":
        return Response.json(options(this.app.choice, this.app.active?.connected()?.told() ?? []));
      case "POST /api/trash/purge-plan": {
        const matrix = this.app.active?.connected();
        return matrix === undefined ? this.app.no(away("new")) : matrix.purge(this.app.trashClock.original(await req.json()));
      }
      case "GET /api/preferences/trash":
        return this.app.active?.connected()?.trashWaits(this.app.descriptor?.["dataset_id"]);
      case "PUT /api/preferences": {
        const wish: unknown = await req.clone().json();
        return record(wish) && wish["scope"] === "trash"
          ? this.app.active?.connected()?.trashKeepFor(wish, this.app.descriptor?.["dataset_id"])
          : undefined;
      }
      case "POST /api/agents/placement":
        return Response.json(placement(this.app.choice, await req.text()));
      default:
        return undefined;
    }
  }

  // The old service invalidates layout readers on a confirmed write. Keep
  // the notice data-free: each tab reads its own current layout.
  layoutChanged(revision: unknown, scope: unknown = "about"): void {
    if (this.app.state === "ready" && this.app.descriptor != null && Date.now() < this.app.expires &&
        typeof revision === "number" && Number.isSafeInteger(revision) && revision > 0)
      globalThis.dispatchEvent(new CustomEvent("cowboy:preferences-changed", { detail: { [scope === "context_rollover" ? scope : "about"]: revision } }));
  }

  async confirmLayout(owner: Json, response: Response): Promise<void> {
    const body: unknown = await response.clone().json();
    if (owner !== this.app.descriptor || !record(body) || !record(body["preferences"])) return;
    const saved = body["preferences"];
    const scope = saved["scope"];
    if (scope !== "about" && scope !== "context_rollover") return;
    this.layoutChanged(saved["revision"], scope);
    this.app.layouts?.postMessage({dataset: owner["dataset_id"], revision: saved["revision"], scope});
  }

  /** The answers of this page alone. */
  async local(req: Request, path: string): Promise<Response | undefined> {
    if (path === "/api/auth/status") {
      // The socket and the page share a single decision, including the fallback GET.
      if (this.app.state !== "ready" || Date.now() >= this.app.expires) await (this.app.opening ??= this.app.open());
      return this.app.state === "away" ? this.app.no(away("new")) : Response.json(status(this.app.person()));
    }
    await this.app.opening;
    if (path === "/api/auth/logout" && req.method === "POST") {
      const result = await logout(this.app.network, req, this.app.allBrowsers, this.app.notices, this.app.waiting, this.app.signedOut, () => this.app.state === "signed-out");
      if (result.ok) await this.app.storedBeforeReload();
      return result;
    }
    if (this.app.state !== "ready" || this.app.descriptor === undefined || Date.now() >= this.app.expires)
      return this.app.state === "away" ? this.app.no(away("new")) : this.app.no("Sign in to open sessions.", 401);
    const image = artifactPath.exec(path);
    if (image != null && req.method === "GET") return this.app.call("/v1/images/" + image[1], { signal: req.signal });
    const interaction = widgetRequest(req, path, this.app.call);
    if (interaction != null) return interaction;
    if (path === "/api/plugins" && req.method === "GET" && this.app.choice === undefined)
      await this.readChoice(req.signal).catch(() => false);
    if (record(this.app.choice) && this.app.choice["settings_extension_management"] === true) {
      const reply = await this.app.extensionManager.answer(req, this.app.call, extensionMachines => this.app.active?.connected()?.offer({ ...(record(this.app.choice) ? this.app.choice : {}), extensionMachines }), catalog(this.app.choice, this.app.active?.connected()?.providers()), hosts(this.app.choice, this.app.active?.connected()?.providers())).catch(() => this.app.no("Extension status unavailable."));
      if (reply !== undefined) return reply;
    }
    if (req.method === "GET")
      switch (path) {
        case "/api/pinned-docs":
          if (this.app.choice === undefined) await this.readChoice(req.signal).catch(() => false);
          return record(this.app.choice) && this.app.choice["documents"] === true ? documents(this.app.call, req, this.app.active?.connected()?.replies) : Response.json({docs:[]});
        case "/api/auth/me":
          return Response.json(this.app.person());
        case this.app.dataset:
          return Response.json(this.app.descriptor);
        case "/api/plugins":
          return Response.json({
            providers: catalog(this.app.choice, this.app.drawn()),
            authentications: [],
            authentication_executors: [],
            platform: { hosts: hosts(this.app.choice, this.app.drawn()) },
          });
      }
    if (dashboardPath(path)) {
      const principal = this.app.descriptor;
      if (this.app.choice === undefined) await this.readChoice(req.signal).catch(() => false);
      if (this.app.descriptor !== principal || this.app.state !== "ready" || Date.now() >= this.app.expires) return this.app.no(away("new"));
      if (path === "/api/provider-accounts" && req.method === "GET" && !this.app.migrating) {
        const owner = this.app.descriptor;
        const initial = initialInventory(this.app.choice, owner);
        if (initial != null) {
          // Ask the existing inventory reader for its normal full read.
          // Its invalidation joins an in-flight load and runs once afterwards.
          queueMicrotask(() => {
            if (this.app.state === "ready" && this.app.descriptor === owner && Date.now() < this.app.expires)
              globalThis.dispatchEvent(new CustomEvent("cowboy:preferences-changed", {
                detail: { provider_accounts: 1 },
              }));
          });
          return withBrowsers(this.app.choice, await withAgentUse(this.app.choice, initial, principal ?? {}, this.app.call), this.app.call);
        }
      }
      const response = await dashboard(req, path, this.app.choice, this.app.descriptor, this.app.call).catch(() => this.app.no("Account status unavailable."));
      if (path === "/api/preferences" && req.method === "PUT" && response?.ok === true)
        void this.confirmLayout(principal, response).catch(() => {});
      if (response != null)
        return path === "/api/provider-accounts" && req.method === "GET"
          ? withAgentUse(this.app.choice, response, principal ?? {}, this.app.call)
            .then(reply => withBrowsers(this.app.choice, reply, this.app.call)).catch(() => this.app.no("Account status unavailable.")) : response;
    }
    if (rightsPath(path) && this.app.descriptor != null) {
      if (this.app.choice === undefined) await this.readChoice(req.signal).catch(() => false);
      const right = await accountRights({ req, path, raw: this.app.choice, dataset: this.app.descriptor,
        call: this.app.call, tell: text => this.app.active?.tell(text) });
      if (right !== undefined) return right;
    }
    if (path === "/api/automations" || path.startsWith("/api/automations/") || path === "/api/cards/query") {
      if (this.app.choice === undefined) await this.readChoice(req.signal).catch(() => false);
      const translated = await automationRequest(req.clone(), path, this.app.choice, this.app.call);
      if (translated != null) return translated;
    }
    const reader = this.app.descriptor;
    const diagnosticsCall = path.startsWith("/api/observability/") ? this.app.call : this.app.network;
    const report = await operationalRead(req, diagnosticsCall,
      () => this.app.active?.connected() === undefined ? undefined : located(this.app.call, this.app.choice), this.app.choice, this.app.uiLogs)
      .catch(() => this.app.no("Settings could not be read."));
    if (report !== undefined) {
      if (reader !== this.app.descriptor || this.app.state !== "ready" || Date.now() >= this.app.expires) return this.app.no(away("new"));
      return report;
    }
    if (path === "/api/drafts" || path.startsWith("/api/drafts/")) {
      if (this.app.choice === undefined) await this.readChoice(req.signal);
      if (!this.app.timingTrash()) return this.app.library.request(req, this.app.choice);
      if (path === "/api/drafts/purge" && req.method === "POST") {
        return this.app.library.request(await this.app.trashClock.purgeRequest(req), this.app.choice);
      }
      const reply = await this.app.library.request(req, this.app.choice);
      if (!reply.ok || (path !== "/api/drafts" && path !== "/api/drafts/mutations")) return reply;
      const data: unknown = await reply.clone().json().catch(() => undefined);
      if (!record(data)) return reply;
      const entries = data["entries"];
      return Response.json(Array.isArray(entries)
        ? { ...data, entries: entries.map(row => this.app.trashClock.display(row)) }
        : this.app.trashClock.display(data), {status:reply.status});
    }
    if (path === "/api/browsers" || path === "/api/browser-index" ||
        path.startsWith("/api/provider-accounts") || path.startsWith("/api/providers/")) {
      if (this.app.choice === undefined) await this.readChoice(req.signal).catch(() => false);
      const browser = isTruthy(this.app.descriptor) ? await browserRequest(req, path, this.app.choice, this.app.descriptor, this.app.call) : undefined;
      if (browser != null) return browser;
      const key = isTruthy(this.app.descriptor) ? await keyEntry(req, this.app.choice, this.app.call) : undefined;
      if (key != null) return key;
      const login = await sessionLogin(req,this.app.choice,this.app.descriptor,this.app.call,sessionStorage,showLoginSteps);
      if (login != null) return path === "/api/provider-accounts" ? withBrowsers(this.app.choice, login, this.app.call) : login;
    }
    // A document can open before the first list.
    if (path.startsWith("/api/doc-translation/") && this.app.choice === undefined)
      await this.readChoice(req.signal).catch(() => false);
    const translation = await translationRequest(req, path, this.app.choice, this.app.call, this.app.descriptor);
    if (translation !== undefined) return translation;
    const skill = await skillRequest(req, path, this.app.choice, this.app.call);
    if (skill != null) return skill;
    const before = this.app.choice;
    const answer = await agentRequest(req, path, before, this.app.call, (next) => {
      if (this.app.choice === before && this.app.state === "ready") this.app.offerRead(next);
    });
    if (answer != null) return answer;
    return this.form(req, path);
  }

  async old(req: Request): Promise<Response> {
    const path = new URL(req.url).pathname;
    if (!this.app.migrating)
      return (await this.local(req, path)) ?? this.app.no("Only the copy on this device is available.", 410);
    const keep = req.method === "GET" && this.app.boot.has(path);
    const response = await this.app.network(req).catch(() => undefined);
    if (req.signal.aborted) req.signal.throwIfAborted();
    if (response !== undefined && response.status < 500) {
      if (path === "/api/auth/logout" || response.status === 401) this.app.identity = undefined;
      if (keep && response.ok) {
        try {
          const raw: unknown = await response.clone().json();
          if (path === this.app.dataset) this.app.bind(raw);
          const who = raw;
          const user =
            record(who) && typeof who["user_id"] === "string" ? who["user_id"] : this.app.principal();
          if (user !== undefined) localStorage.setItem(this.app.cached(path, user), JSON.stringify(raw));
        } catch {
          /* An uncached boot still has the server's answer. */
        }
      }
      return response;
    }
    if (keep) {
      const user = this.app.principal();
      if (user !== undefined) {
        const text = localStorage.getItem(this.app.cached(path, user));
        if (text !== null)
          return new Response(text, { headers: { "content-type": "application/json" } });
      }
    }
    return response ?? this.app.no(away("old"));
  }

  async stopChecking(session: string, signal: AbortSignal): Promise<boolean> {
    if (signal.aborted || this.app.state !== "ready") return false;
    if (globalThis.matrixAsk == null) {
      this.app.active?.tell("Creation is unconfirmed. Check Sessions. Nothing was sent again.");
      return false;
    }
    const yes = await globalThis.matrixAsk({
      title: "Stop checking this creation?",
      text: `Creation of ${session} is unconfirmed. It may still appear in Sessions. Stop checking to start another one without sending again.`,
      confirm: "Stop checking", cancel: "Keep checking", signal,
    });
    return yes && !signal.aborted && this.app.state === "ready";
  }

  // The page remembers an open creation for its tab only. This device keeps it
  // until the result is known, so a closed page cannot forget it.
  readonly OPEN = "pending-create";
  forTab(): string { return "matrix.pending-create." + (this.principalOf(this.app.descriptor) ?? "local"); }
  principalOf(row: Json | undefined): string | undefined {
    const user = row?.["user_id"];
    return typeof user === "string" ? user : undefined;
  }
  recallCreation(): void {
    const operation = this.app.saved().load(this.OPEN) ?? "";
    if (operation !== "" && sessionStorage.getItem(this.forTab()) === null)
      sessionStorage.setItem(this.forTab(), operation);
  }

  /** An open creation of a closed or reloaded page, or one whose check ran out,
   *  is settled here without a press. Every round has its own short read, so a
   *  check that a person starts never waits for this one. */
  settling = "";
  async settleCreation(): Promise<void> {
    const operation = this.app.saved().load(this.OPEN) ?? "";
    if (this.app.migrating || operation === "" || this.settling === operation) return;
    this.settling = operation;
    const end = Date.now() + 600_000;
    for (let ms = 1000; this.settling === operation && Date.now() < end; ms = Math.min(ms * 2, 15_000)) {
      await new Promise((resolve) => { setTimeout(resolve, ms); });
      if ((this.app.saved().load(this.OPEN) ?? "") !== operation) break;
      if (this.app.state !== "ready" || this.app.active?.connected() === undefined) continue;
      const headers = { "idempotency-key": operation, "matrix-receipt-only": "1", "matrix-creation-receipt": "1" };
      const reply = await this.create(new Request(new URL("/api/sessions", location.href), { method: "POST", headers, body: "" }), undefined, true)
        .catch(() => undefined);
      if (reply?.ok !== true) continue;
      // An open form keeps the operation. Its button may still say "Check
      // creation", and without the operation it would make another session.
      if (sessionStorage.getItem(this.forTab()) === operation && !creationOpen())
        sessionStorage.removeItem(this.forTab());
      break;
    }
    if (this.settling === operation) this.settling = "";
  }
  readonly LOCK_MS = 75_000;

  async create(req: Request, text?: string, once = false): Promise<Response> {
    const scope = this.app.saved();
    const operation = req.headers.get("idempotency-key") ?? "";
    const open = scope.load(this.OPEN) ?? "";
    const submit = !req.headers.has("matrix-receipt-only");
    // A form already open in a second tab may predate recallCreation().
    if (!this.app.migrating && submit && open !== "" && open !== operation)
      return refuse("Another creation is unconfirmed. Reload to check it before starting another.");
    const fresh = submit && open === "";
    if (!this.app.migrating && operation !== "" && fresh) {
      try {
        scope.save(this.OPEN, operation);
      } catch {
        return refuse("Cannot save the operation. Nothing was sent.");
      }
    }
    const reply = await this.write(req, scope, fresh, text, once);
    if (
      !this.app.migrating &&
      (reply.ok || reply.headers.has("matrix-creation-final")) &&
      scope.load(this.OPEN) === operation
    )
      scope.save(this.OPEN, "");
    else if (!once && !reply.ok && scope.load(this.OPEN) === operation) void this.settleCreation().catch(error => globalThis.reportError(error));
    return reply;
  }

  async write(req: Request, scope: Saved, fresh: boolean, text?: string, once = false): Promise<Response> {
    // Only the submitting tab's operation owns the title. A receipt read
    // must never take text from another form.
    const operation = req.headers.get("idempotency-key");
    const title = !req.headers.has("matrix-receipt-only") && !this.app.migrating && this.app.main !== undefined && operation !== null &&
      req.headers.has("matrix-creation-receipt") && sessionStorage.getItem(this.forTab()) === operation
      ? creationTitle() : undefined;
    const writer = new Creation({
      ...(this.app.outgoing != null ? {ledger:this.app.outgoing.mark} : {}),
      ...(title !== undefined ? { title } : {}),
      read: (k) => scope.load(k),
      write: (k, v) => {
        scope.save(k, v);
      },
      old: this.old.bind(this),
      alone: !this.app.migrating,
      once,
      stopChecking: this.stopChecking.bind(this),
      unfiled: () => {
        this.app.active?.tell("The session was created, but its folder is not confirmed. Look at the list.");
      },
      side: this.app.migrating ? destination : (p) => (supported(p) ? "new" : "old"),
      // Use the connected form's choices. The service checks account,
      // project and agent revision again at acceptance.
      projects: title !== undefined && this.app.state === "ready" && Date.now() < this.app.expires &&
        this.app.active?.connected() !== undefined ? this.app.choice : undefined,
      call: this.app.call,
    });
    if (typeof navigator === "undefined" || !("locks" in navigator))
      return refuse("Cannot safely save the creation. Open in a secure browser.");
    // The form owns a fresh UUID per sheet. Use that UUID as the
    // session key too, so even simultaneous submissions name one session.
    // Do not wait for a lock callback which navigation can cancel.
    if (fresh && title !== undefined && (operation != null && operation !== "") && /^[0-9a-f]{8}-(?:[0-9a-f]{4}-){3}[0-9a-f]{12}$/.test(operation))
      return writer.handle(req, text);
    // Another tab may be frozen while it holds the lock.
    const signal = AbortSignal.any([req.signal, AbortSignal.timeout(this.LOCK_MS)]);
    return navigator.locks.request("matrix.create." + String(operation), { signal }, () => writer.handle(req));
  }

  async afterOpening(): Promise<void> {
    if ((this.app.firstSession != null && this.app.firstSession !== "") && this.app.active?.connected() == null) await this.waitForList(AbortSignal.timeout(this.app.ANSWER_MS));
    await this.app.priority.idle();
  }

  private openConversation = "";
  conversation(session: string, req: Request): Promise<Response> {
    const generation = this.app.signOutGeneration;
    const read = async (cancel: AbortSignal) => {
      // A restored selection already paints from this device. Defer its
      // revalidation until sign-in so it never competes with an actual tap.
      if ((this.app.asked != null && this.app.asked !== "") || session !== this.app.firstSession || !this.app.returning) this.app.active?.prepare(session, cancel);
      await this.waitForList(AbortSignal.any([req.signal, cancel]), true);
      const reader = this.app.active?.reading();
      if (reader == null || cancel.aborted || req.signal.aborted || generation !== this.app.signOutGeneration)
        return this.app.no(away("new"));
      const since = Number(new URL(req.url).searchParams.get("since_seq"));
      const cached = since > 0 || this.app.page.hasTail?.(session) === true;
      const body = await reader.bootstrap(session, req.signal, cancel, cached);
      if (cancel.aborted || generation !== this.app.signOutGeneration || reader !== this.app.active?.reading())
        return this.app.no(away("new"));
      return body === undefined ? this.app.no("Conversation unavailable.", 404) : Response.json(body);
    };
    // Once live, open_session distinguishes the selected conversation from
    // background hydrations issued by the same page for other tabs.
    const selected = this.app.active?.selected;
    if ((selected != null && selected !== "") && selected !== session && this.app.active?.connected() != null)
      return this.app.priority.background(signal => read(AbortSignal.any([signal, req.signal]))).catch(() => this.app.no(away("new")));
    const notify = (busy: boolean) => {
      // The page reads what this conversation does not need after it (web/later.ts).
      Object.assign(globalThis, { matrixOpening: busy });
      try { navigator.serviceWorker?.controller?.postMessage({ type: "matrix.opening", busy }); }
      catch { /* A worker changing hands cannot block the conversation. */ }
    };
    // The page reads the open conversation again from time to time. Nobody waits
    // for that, and it cuts no file that is on its way.
    if (session !== this.openConversation) notify(true);
    // The page needs the answer to render. Release background reads only
    // after it has had a chance to paint, never hold the answer itself.
    const answer = Promise.withResolvers<Response>();
    void this.app.priority.open(session, async signal => {
      const response = await read(signal);
      answer.resolve(response);
      if (response.ok) {
        this.openConversation = session;
        await conversationPaint(session, signal);
      }
    }).catch(() => answer.resolve(this.app.no(away("new")))).finally(() => {
      if (!this.app.priority.busy) notify(false);
    });
    return answer.promise;
  }

  /** What this device holds of it. On a new device nothing is stored yet, and the
   *  document that has just come from the service is not read a second time. */
  async heldPage(): Promise<Response | undefined> {
    const order = (name: string): number => Number(/^(?:matrix-v|cowboy-v)(\d+)-shell$/.exec(name)?.[1] ?? 0);
    try {
      // What the page or its worker has read last (off-worker.js).
      const seen = await caches.match("/matrix-seen", { cacheName: "matrix-seen" });
      if (seen != null) return seen;
      const names = (await caches.keys()).filter((name) => order(name) > 0).sort((a, b) => order(b) - order(a));
      for (const name of names) {
        const page = await caches.match("/", { cacheName: name });
        if (page != null) return page;
      }
    } catch {
      // The page is asked for as a whole.
    }
    return undefined;
  }

  async intercepted(input: RequestInfo | URL, init?: RequestInit): Promise<Response> {
    const url = new URL(input instanceof Request ? input.url : input, location.href);
    if (!this.app.migrating && url.origin === location.origin && (url.pathname === "/sw.js" ||
        url.pathname === "/version" || url.searchParams.has("cowboy-bundle-probe"))) {
      await this.afterOpening();
    }
    if (url.origin === location.origin && url.pathname === "/" && url.searchParams.has("cowboy-bundle-probe")) {
      if (this.app.leaving != null) await this.app.leaving;
      // A timestamp would discard the static shell's validator on each check.
      if (!this.app.migrating && !(input instanceof Request) && (init?.method ?? "GET") === "GET")
        return this.app.priority.background(async signal => {
          const cached = await this.heldPage();
          if (cached == null && (this.app.main != null && this.app.main !== "") && performance.now() < 120_000)
            return new Response(`<script type="module" src="${this.app.main}"></script>`, { headers: { "content-type": "text/html" } });
          const tag = cached?.headers.get("etag");
          const headers = new Headers(init?.headers);
          if ((tag != null && tag !== "")) headers.set("If-None-Match", tag);
          const reply = await this.app.network("/", { ...init, headers, cache: "no-cache",
            signal: init?.signal != null ? AbortSignal.any([signal, init.signal]) : signal });
          if (cached != null && (tag != null && tag !== "") && reply.status === 304) return cached;
          if (reply.ok) {
            const copy = reply.clone();
            await globalThis.caches?.open("matrix-seen").then((cache) => cache.put("/matrix-seen", copy)).catch(() => undefined);
          }
          return reply;
        });
    }
    // Only its version is read. Asked with what is held, that is a few bytes.
    if (!this.app.migrating && url.origin === location.origin && url.pathname === "/sw.js" && init?.cache === "no-store")
      return this.app.network(input, { ...init, cache: "no-cache" });
    if (url.origin !== location.origin || !url.pathname.startsWith("/api/"))
      return this.app.network(input, init);
    const req = new Request(input instanceof Request ? input : url, init);
    if (!this.app.migrating && url.search === "" && (widgetPath.test(url.pathname) || artifactPath.test(url.pathname))) return this.old(req);
    // Run addresses contain a new session ID. Only this local handler may
    // consume them, and only in the shell with no legacy server.
    if (!this.app.migrating && url.search === "" && /^\/api\/automations\/[\w-]+\/runs\/n-[\w-]+(?:\/(?:seen|continue))?$/.test(url.pathname))
      return this.old(req);
    // The spool may contain a session reference in a discarded field. Only
    // the signed-in, content-free projection may cross this boundary.
    if (!this.app.migrating && url.search === "" && url.pathname === "/api/telemetry/ui-logs" && req.method === "POST") {
      const signed = this.app.descriptor;
      if (this.app.state !== "ready" || signed == null || Date.now() >= this.app.expires || this.app.choice === undefined)
        return new Response(null, { status: 503 });
      if (!record(this.app.choice) || this.app.choice["settings_observability"] !== true)
        return new Response(null, { status: 404 });
      const save: typeof this.app.call = async (target, init) => {
        if (this.app.descriptor !== signed || req.signal.aborted) return new Response(null, {status: 403});
        return this.app.call(target, { ...init, keepalive: req.keepalive });
      };
      return this.app.uiLogs.submit(req, signed["user_id"], signed["dataset_id"],
        this.app.choice["ui_history"] === true ? save : undefined);
    }
    if (!this.app.migrating && url.search === "" && url.pathname === "/api/web-push/subscription") {
      if (this.app.state !== "ready" || Date.now() >= this.app.expires) return this.app.no("Sign in first.", 401);
      const answer = await this.app.notices.existing(req);
      if (!answer.ok) this.app.active?.tell("Notification change unconfirmed. Check this browser’s settings.");
      return answer;
    }
    if (!this.app.migrating && url.search === "" && url.pathname === "/api/notifications/presence" &&
        (req.method === "PUT" || req.method === "DELETE")) {
      // Never waits for the browser to list its notices.
      if (this.app.state !== "ready" || Date.now() >= this.app.expires) return this.app.no("Sign in first.", 401);
      this.app.waiting.show().catch(() => undefined);
      if (record(this.app.choice) && this.app.choice["notification_presence"] === true) return presence(this.app.call, req);
      return new Response(null, { status: 204 });
    }
    // The legacy archive and its Undo belong to the same signed-in dataset.
    const draftMove = this.app.migrating ? undefined : sessionDraftRequest(url, req.method);
    if (draftMove != null) {
      const matrix = this.app.active?.connected();
      if (matrix == null) return this.app.no(away("new"));
      // "Trash all" stops at the first refusal. This row stays, the drafts after it move.
      if ((draftMove.session != null && draftMove.session !== "") && matrix.undelivered(draftMove.session, draftMove.id)) {
        this.app.active?.tell("An undelivered message is part of the conversation and stays here.");
        return Response.json({ archived: false, removed: false });
      }
      return this.app.library.request(req, this.app.choice, session => {
        if (matrix === this.app.active?.connected()) void matrix.changed(session).catch(() => undefined);
      });
    }
    const folderOnly = /^\/api\/folders\/([A-Za-z0-9_.:-]+)\/(undo-)?trash-only$/.exec(url.pathname);
    if (!this.app.migrating && folderOnly != null && url.search === "" && req.method === "POST") {
      if (this.app.state !== "ready" || Date.now() >= this.app.expires) return this.app.no("Sign in first.", 401);
      const matrix = this.app.active?.connected();
      if (matrix == null || !this.app.folderTrashEnabled() || this.app.descriptor == null ||
          req.headers.get("x-cowboy-dataset") !== this.app.descriptor["dataset_id"]) return this.app.no(LATER, 409);
      const undo = isTruthy(folderOnly[2]);
      const body: unknown = undo ? await req.json().catch(() => undefined) : undefined;
      const receipt = record(body) && typeof body["receipt_id"] === "string" ? body["receipt_id"] : undefined;
      return matrix.folderOnly(folderOnly[1] ?? "", undo, receipt);
    }
    // Read the form's original JSON string for both routing and submission.
    // A stream read can be cancelled by the navigation immediately after Start.
    const formText = !this.app.migrating && url.pathname === "/api/sessions" && req.method === "POST" &&
      typeof init?.body === "string" && !(input instanceof Request) ? init.body : undefined;
    // A saved document tab can open before the first offer list. Wait only
    // for reads, never retain a pin or delete request across a reconnect.
    if (!this.app.migrating && req.method === "GET" && this.app.choice === undefined &&
        /^\/api\/(?:pinned-docs\/n-pin-[a-z0-9]+|sessions\/n-[\w.:-]+\/pinned-docs)$/.test(url.pathname)) {
      const generation = this.app.signOutGeneration;
      await this.waitForList(req.signal);
      if (req.signal.aborted || generation !== this.app.signOutGeneration) return this.app.no(away("new"));
    }
    const document = await documentRequest(req,this.app.call,this.app.choice,this.app.active?.connected()?.replies);
    if (document !== undefined) return document;
    // A file name in a text to translate can look like a session of ours.
    if (!this.app.migrating && url.pathname.startsWith("/api/doc-translation/documents")) return this.old(req);
    const allowLinks = !this.app.migrating && linksOffered(this.app.choice);
    if (!this.app.migrating && url.search === "" && ["GET", "PUT"].includes(req.method) &&
        /^\/api\/sessions\/n-[A-Za-z0-9_.:-]+\/tools$/.test(url.pathname)) {
      // A restored session can open its settings before the first list.
      // Only reads wait for the offer. Never hold or replay a policy edit.
      if (req.method === "GET") await this.waitForList(req.signal);
      if (!req.signal.aborted && record(this.app.choice) && this.app.choice["session_tools"] === true)
        return this.app.sessionTools.answer(req, url.pathname.split("/")[3] ?? "", this.app.call);
    }
    const cache = this.app.migrating ? null : cachePath.exec(url.pathname);
    if (cache != null) {
      // As above, a switch is never held or sent again over a reconnect.
      // The list of offers can be late. Only one that says no is believed.
      if (req.method === "GET") await this.waitForList(req.signal);
      if (record(this.app.choice) && this.app.choice["cache_renewal"] !== true) return this.app.no("Cache view unavailable", 409);
      return sessionCache(req, cache[1] ?? "", cache[2] ?? "", this.app.call).catch(() => this.app.no("Cache view unavailable", 503));
    }
    if (allowLinks && record(this.app.choice) && this.app.choice["session_replace"] === true && url.search === "") {
      const match = /^\/api\/sessions\/(n-[A-Za-z0-9_.:-]+)\/(context|context\/send|continue-here)$/.exec(url.pathname);
      if (match != null) return handoff(this.app.call, match[1] ?? "",match[2] ?? "",req,this.app.choice);
    }
    if (allowLinks && req.method === "GET" && /^\/api\/sessions\/n-[A-Za-z0-9_.:-]+\/context$/.test(url.pathname) && url.search === "")
      return linked(this.app.call, url.pathname.split("/")[3] ?? "", req.signal);
    const own = more({ req, url, app: this.app, ready: () => this.waitForList(req.signal) });
    if (own !== undefined) return own;
    return this.sessionRoute(req,url,allowLinks,formText);
  }

  async sessionRoute(req:Request,url:URL,allowLinks:boolean,formText:string|undefined):Promise<Response>{
    switch (await inspect(formText === undefined ? req.clone() : req, allowLinks, formText)) {
      case "old":
        return this.old(req);
      case "refused":
        return (
          noneYet(req.method, url.pathname) ?? this.app.no("This action is unavailable for new sessions.", 409)
        );
      case "create":
        return this.create(req, formText).catch(() => this.app.no("Cannot confirm creation."));
      case "new": {
        const path = decodeURIComponent(url.pathname);
        // Before the first list, the signed-in HTTP route enforces the offer
        // and owner itself. A known disabled offer still blocks the request here.
        if (stopPath(path)) {
          if (this.app.choice !== undefined && (!record(this.app.choice) || this.app.choice["call_stop"] !== true))
            return this.app.no("Call stop unavailable", 409);
          return stopCall(this.app.call, path, req.signal);
        }
        const called = callRead(path);
        // A cached selection can ask for its snapshot before the first live list,
        // and for what stands above it. A refusal there offers a needless retry.
        const bootstrap = /^\/api\/sessions\/n-[\w.:-]+\/bootstrap$/.test(path);
        const older = /^\/api\/history\/n-[\w.:-]+$/.test(path);
        if (req.method === "GET" && (bootstrap || older || called != null || isTruthy(taskMethod(path)) || path.split("/")[4] === "lineage" || (pageRequest(path, url.searchParams)) != null)) {
          const generation = this.app.signOutGeneration;
          if (bootstrap && !this.app.migrating) return this.conversation(path.split("/")[3] ?? "", req);
          await this.waitForList(req.signal);
          if (req.signal.aborted || generation !== this.app.signOutGeneration) return this.app.no(away("new"));
        }
        if (this.app.migrating && url.pathname.startsWith("/api/trash/"))
          return this.app.no("This action is unavailable for new sessions.", 409);
        const matrix = this.app.active?.connected();
        if (matrix === undefined) return this.app.no(away("new"));
        if (isTruthy(taskMethod(decodeURIComponent(url.pathname)))) {
          if (!record(this.app.choice) || this.app.choice["activity"] !== true) return this.app.no("Activity unavailable", 409);
          const session = decodeURIComponent(url.pathname).split("/")[3] ?? "";
          const reader = req.method === "GET" ? matrix.activityRead(session, this.app.call) : this.app.call;
          const report = await tasks(req, reader, matrix.children, (id) => matrix.hasWorker(id));
          if (req.method === "GET" && !req.signal.aborted && this.app.active?.connected() === matrix)
            matrix.expireTasks(session);
          return report;
        }
        if (isTruthy(childPath(decodeURIComponent(url.pathname)))) return matrix.children.read(req);
        const read = checkoutRead(decodeURIComponent(url.pathname));
        if (read?.what === "checks") {
          if (this.app.choice === undefined) await this.readChoice(req.signal);
          return projectChecks(req, read.session, this.app.choice, this.app.call);
        }
        if (read !== undefined) {
          return matrix.checkout.answer({ ...read, query: url.searchParams, signal: req.signal });
        }
        if (dismissPath(path)) return this.app.clearOffered ? dismissCalls(this.app.call, req) : this.app.no("Call dismissal unavailable", 409);
        if (called !== undefined && this.app.clearOffered)
          return visibleCalls(this.app.call, called.session, await matrix.calls(called), req.signal);
        if (called !== undefined) return matrix.calls(called);
        const parts = decodeURIComponent(url.pathname).split("/");
        const session = parts[3] ?? "";
        if (parts[2] === "sessions" && parts[4] === "files")
          return Response.json(await matrix.files(session, url.searchParams.get("q") ?? ""));
        if (parts[2] === "trash") return matrix.purge(this.app.trashClock.original(await req.json()));
        if (parts[4] === "draft-copies")
          return matrix.undoCopy(session, parts[5] ?? "", await req.json());
        if (parts[4] === "hibernate") {
          if (!record(this.app.choice) || this.app.choice["hibernate"] !== true) return this.app.no(LATER, 409);
          const result = await matrix.manage(session, { kind: "hibernate" });
          return result.state === "done"
            ? new Response(null, { status: 204 })
            : this.app.no(result.reason ?? LATER, result.state === "refused" ? 409 : 503);
        }
        if (parts[4] === "sidebar-detach")
          return matrix.detach(session, await req.json().catch(() => undefined));
        if (parts[4] === "reload")
          return matrix.reload(session, req.method, url.searchParams.has("confirm_active_turn"),req);
        if (parts[4] === "prompt" && req.method === "POST") this.app.targetScreen?.postedSteer(session);
        if (parts[4] === "delivery-policy" || parts[4] === "delivery-options" || parts[4] === "delivery" || parts[4] === "prompt")
          return matrix.delivery(session, parts[4], parts[5], req);
        if (parts[4] === "config-revert") return matrix.revert(session, req.method);
        if (parts[4] === "queue" && parts[6] === "wrap-up")
          return matrix.wrapUp(session, parts[5] ?? "", await req.json().catch(() => undefined));
        if (parts[4] === "duplicate" && parts[5] === "options") {
          const source = matrix.reviewSessions().find(row => row.session === session);
          const options = isTruthy(source) ? duplicateOptions(this.app.choice, await req.json().catch(() => undefined), source) : undefined;
          return options != null ? Response.json(options) : this.app.no("Check the target agent and project.", 409);
        }
        if (parts[4] === "btw") {
          if (!record(this.app.choice) || this.app.choice["fork"] !== true) return this.app.no(LATER, 409);
          const made = await matrix.promote(session, await req.json().catch(() => undefined));
          return made.state === "done" ? Response.json({ session_id: made.session, draft_id: made.draft }, { status: 201 })
            : this.app.no(made.reason, made.state === "refused" ? 409 : 503);
        }
        if (parts[4] === "fork" || parts[4] === "duplicate") {
          if (!record(this.app.choice) || this.app.choice["fork"] !== true) return this.app.no(LATER, 409);
          const body: unknown = await req.json().catch(() => undefined);
          if (this.app.choice["fork_target"] !== true && (parts[4] === "duplicate" ||
              (record(body) && [body["config"], body["overrides"]].some(v => record(v) && Object.keys(v).length > 0))))
            return this.app.no(LATER, 409);
          const owner = this.app.identity;
          const copied = await matrix.fork(session, body, parts[4] === "duplicate");
          if (copied.state === "done" && record(body) && body["latest_completed"] === true &&
              owner === this.app.identity && !req.signal.aborted)
            this.app.targetScreen?.expectReview(session, copied.session, this.app.active?.connected() === matrix);
          return copied.state === "done"
            ? Response.json({ session_id: copied.session, session: copied.row ?? null })
            : this.app.no(copied.reason, copied.state === "refused" ? 409 : 503);
        }
        try {
          const page = pageRequest(parts.join("/"), url.searchParams);
          if (page != null) {
            if (!record(this.app.choice) || this.app.choice["conversation_pages"] !== true) return this.app.no("Pages unavailable", 409);
            const answer = await matrix.pages(page, req.signal);
            return answer != null ? Response.json(answer) : this.app.no("Question unavailable", 404);
          }
          const body =
            parts[4] === "lineage"
              ? parts[5] === undefined
                ? await matrix.lineage(session)
                : await matrix.inherited(session, parts[5], Number(url.searchParams.get("before_seq")))
              : parts[4] === "info"
              ? this.app.infoOffered ? await matrix.info(session) : undefined
              : parts[2] === "history"
              ? await matrix.older(session, Number(url.searchParams.get("before_seq")), req.signal)
              : await matrix.bootstrap(session, req.signal);
          return body === undefined ? this.app.no("Conversation unavailable.", 404) : Response.json(body);
        } catch {
          return this.app.no(away("new"));
        }
      }
    }
  }
}
