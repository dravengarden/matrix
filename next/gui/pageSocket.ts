import { showMute } from "./sessionMute.ts";
import { followMachines } from "./occupancy.ts";
import { snapshot } from "./dashboard.ts";
import { settingsOffers } from "./settings.ts";
import { record } from "../crates/service/contract.generated.ts";
import { Both, route, type Side, sides } from "./both.ts";
import { Following } from "./following.ts";
import { Matrix, Pages } from "./line.ts";
import { Service } from "./service.ts";
import type { Json } from "./wire.ts";
import { screen } from "../install/prompt-guard.ts";
import { untilOffered } from "./offers.ts";
import { offered } from "./manage.ts";
import { deviceRows } from "./off.ts";
import { saveLists } from "./listCopies.ts";
import type { PageContext } from "./pageContext.ts";
/** The ends of a line on which an answer was missing, not refused or cut. */
const SILENT = new Set(["no_answer", "slept", "silent_return", "silent", "probe_failed"]);

export class Line extends EventTarget {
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
  readonly #app:PageContext;
  readonly #both:Both;
  readonly #matrix:Matrix;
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
    try { this.#app.same(reply); } catch (error) { this.#finish(1012, false, "restored"); throw error; }
  }
  #readable = false;
  /** The sign-in this line waits for. */
  #signed: Promise<boolean> = Promise.resolve(false);
  reading(): Matrix | undefined {
    return this.#readable && !this.#end.signal.aborted && this.#app.state === "ready" &&
      Date.now() < this.#app.expires && !this.#app.page.left ? this.#matrix : undefined;
  }
  connected(): Matrix | undefined {
    return this.#both.up.has("new") && this.#app.state === "ready" && !this.#app.page.left ? this.#matrix : undefined;
  }
  expired(): void {
    if (this.#both.up.has("new")) this.#finish(1012, false, "signed_out");
  }
  #old: WebSocket | undefined;

  constructor(app:PageContext,url: string, protocols: readonly string[]) {
    super();
    this.#app=app;
    this.#both = new Both(this.#app.migrating ? this.#app.saved() : this.#app.page.shelf, (message) => this.#emit(message));
    this.#matrix = new Matrix(
      new Service(async (path, init) => {
        // The watch of a page that is away starts beside the sign-in. Nothing
        // of it is used before that answer, see below.
        const ahead = path === "/v1/watch" && !this.#app.migrating && this.#app.state === "away";
        const reply = await (ahead ? this.#app.network(path, init) : this.#app.call(path, init));
        if (ahead && !await this.#signed) throw new Error("Not signed in.");
        this.#same(reply);
        if (reply.ok) this.#answered();
        return reply;
      }, this.#app.uploads, (reply) => this.#same(reply), this.#app.listings, this.#app.firstSession, this.#app.migrating ? undefined : this.#app.priority, this.#app.tailScope),
      undefined, undefined, undefined, this.#app.reviewState, undefined, this.#app.presses,
    );

    this.#app.activate(this);
    if (!this.#app.migrating) {
      this.#matrix.readable = () => {
        this.#readable = true;
        globalThis.dispatchEvent(new Event(this.#app.READABLE));
      };
      this.#matrix.navigation = () => this.#app.leaving;
      this.#matrix.progress = () => {
        if (this.#app.active === this && !this.#end.signal.aborted) this.#app.listProgress = Date.now();
        this.#heard = Date.now();
        this.#answered();
      };
      this.#app.timings.lineOpens();
      const visibility = () => {
        this.#matrix.visible(!document.hidden);
        if (document.hidden) this.#keepLists();
      };
      visibility();
      document.addEventListener("visibilitychange", visibility, {signal:this.#end.signal});
    }
    const screenTarget=this.#app.targetScreen;
    if (screenTarget != null) {
      this.#matrix.watchPaid(() => this.#app.active === this && this.connected() != null ? screen() : undefined, text => this.tell(text));
      this.#matrix.recover = (...args) => this.#app.recover?.(...args);
      this.#matrix.keepPrevious = async (mark,prompt,content) => {
        if (this.#app.active === this) await this.#app.outgoing?.keepPrevious(mark,prompt,content);
      };
      this.#matrix.ledger = () => this.#app.outgoing?.mark;
      this.#matrix.origin = () => this.#app.page.mark;
      this.#matrix.waitForSelection = (id, op) => screenTarget.waitForSelection(id, op);
      this.#matrix.steerOnly = (id, op, text) => screenTarget.steerOnly(id, op, text);
      this.#matrix.canSubmit = (id, op) => this.#app.active === this && screenTarget.permits(id, op);
    }
    this.url = url;
    this.protocol = protocols[0] ?? "";
    if (this.#app.migrating && !protocols.includes("cowboy-device.offline")) this.#oldSide(protocols);
    else if (this.#app.migrating) this.#lost("old");

    this.#newSide().catch(() => this.#lost("new"));
    this.#wait(this.#app.watchFirst);
    if (this.#app.migrating) return;
    // The GUI drops a line that is quiet for 8 seconds. It counts as connected,
    // and sends, after the live list alone.
    this.#alive = setInterval(() => this.#emit({ type: "ping" }), 3000);
  }

  // A side that stays silent must not keep the other one from working.
  #wait(retrying = false): void {
    // Bound a silent retry, including an identity read before the watch.
    // Widen the allowance on repeated timeouts. Once data arrives, keep
    // the full per-answer allowance for slow lists and conversations.
    const limit = retrying ? Math.min(this.#app.ANSWER_MS, 2500 * 2 ** this.#app.silentAttempts)
      : this.#begun - this.#app.cameBack < this.#app.BACK_MS ? this.#app.BACK_MS : this.#app.ANSWER_MS;
    clearTimeout(this.#limit);
    this.#limit = setTimeout(
      () => {
        if (this.readyState === Line.CLOSED || this.#both.open) return;
        if (retrying) this.#app.silentAttempts++;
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
    if (since !== undefined && this.#app.cameBack - since > 2000) return this.#finish(1006, false, "slept");
    if (this.#app.migrating) return;
    if (!this.#both.open) {
      // A younger attempt may be cut just as well. It gets one short wait from
      // the return on, not the wide one that the silence before has earned.
      this.#app.silentAttempts = 0;
      if (this.#app.watchFirst && this.#both.up.size === 0) this.#wait(true);
      return;
    }
    const heard = this.#heard;
    clearTimeout(this.#silence);
    this.#silence = setTimeout(() => {
      if (this.#heard === heard && this.#following.since === undefined) this.#finish(1006, false, "silent_return");
    }, Math.max(this.#app.WAKE_MS, heard + this.#app.BEAT_MS - Date.now()));
  }

  // Without an old side the limit is one per answer: a slow line gets through
  // step by step.
  #answered(): void {
    if (!this.#app.migrating && this.readyState !== Line.CLOSED && !this.#both.open) this.#wait();
  }

  /** For the next start of the page. */
  #keepLists(): void {
    if (this.connected() != null) saveLists(this.#app.saved, this.#app.listings);
  }

  #connected(): void {
    clearInterval(this.#alive);
    if (!this.#both.up.has("new")) return;
    this.#app.watchFirst = false;
    this.#app.silent = false;
    this.#app.silentAttempts = 0;
    this.#app.confirmed = 0;
    if (!this.#app.migrating) this.#app.timings.lineOpened();
    globalThis.dispatchEvent(new Event(this.#app.CONNECTED));
    // An open form then reads its choices anew.
    globalThis.dispatchEvent(new Event("cowboy:agents-updated"));
    if (this.#app.migrating) return;
    this.#app.notices.renew().catch(() => undefined);
    // Not while the page draws the list for the first time.
    setTimeout(() => this.#keepLists(), 2000);
  }

  /** Only a fresh service answer proves a phone's line after sleep.
   * The list and folders yield to the conversation, which may need more
   * than the page's eight seconds. Never put them on the probe's path. */
  #probe(message: Json): void {
    if (this.#app.migrating || !this.#both.up.has("new")) return this.#emit(message);
    if (Date.now() > this.#heard + this.#app.QUIET_MS) return this.#finish(1012, false, "silent");
    const signal = this.#end.signal;
    void this.#app.check(signal).then(ok => {
      if (signal.aborted || this.#app.active !== this) return;
      if (!ok || this.connected() == null) return this.#finish(1012, false, "probe_failed");
      // This proof belongs only to the open line, never its replacement.
      this.#app.confirmed = 0;
      this.#emit(message);
      // As before, simultaneous returns may share a pending refresh.
      return this.#matrix.refresh(signal, () => {});
    }).catch(() => this.#finish(1012, false, "probe_failed"));
  }

  #emit(message: Json): void {
    if (message["type"] === "event") this.#app.timings.moves("stream");
    if (this.#app.timingTrash()) message = this.#app.trashClock.patch(message);
    if (this.readyState === Line.CONNECTING) {
      this.readyState = Line.OPEN;
      this.onopen?.(new Event("open"));
    }
    if (!this.#app.migrating && this.#both.up.has("new")) this.#app.waiting.take(message);
    if (!this.#app.migrating && this.#both.up.has("new") && record(this.#app.choice) && this.#app.choice["mute"] === true) showMute(message);
    if (!this.#app.migrating && this.#app.active === this) this.#app.earlier.take(message);
    if (this.#app.active === this && this.#app.targetScreen != null) message = this.#app.targetScreen.receive(message);
    if (this.readyState !== Line.OPEN) return;
    this.onmessage?.(new MessageEvent("message", { data: JSON.stringify(message) }));
    if (this.#app.migrating || message["type"] !== "session_updated" || !record(message["session"])) return;
    const row = this.#matrix.summary(message["session"]["id"]);
    for (const session of row === undefined ? [] : this.#matrix.watches.changed(row))
      this.onmessage?.(new MessageEvent("message", { data: JSON.stringify({ type: "peer_watches_updated", session_id: session }) }));
  }

  // A change of either side opens the GUI's line anew. Its own recovery then reads
  // everything again and repeats unconfirmed texts under their first IDs.
  #lost(side: Side): void {
    if (this.readyState === Line.CLOSED) return;
    if (this.#both.up.has(side)) return this.#finish(1012, false);
    // No trustworthy old baseline yet. The first partial list would
    // delete the existing GUI's local drafts before we can cache them.
    if (side === "old" && this.#app.saved().read("old") === undefined) return this.#finish(1012, false);
    if (this.#lostSides.has(side)) return;
    this.#lostSides.add(side);
    if (side === "old") this.#old?.close();
    else if (this.#app.state !== "signed-out") {
      this.#app.publish("away");
      // The GUI's own waits then lead to the next attempt.
      if (!this.#app.migrating && !this.#both.settled("old")) return this.#finish(1006, false);
    }
    this.#both.missing(side);
    if (this.#both.open && this.#both.up.size === 0) return this.#finish(1006, false);
    if (side === "new" || this.#app.migrating) this.#await(side).catch(() => this.#finish(1012, false));
  }

  async #await(side: Side): Promise<void> {
    while (!this.#end.signal.aborted) {
      await new Promise((resolve) => setTimeout(resolve, 5000));
      if (this.#end.signal.aborted) return;
      const signal = AbortSignal.any([this.#end.signal, AbortSignal.timeout(4000)]);
      const ok =
        side === "new"
          ? await this.#app.check(signal).catch(() => false)
          : await this.#app.network("/api/auth/status", { cache: "no-store", signal }).then(
              (r) => r.ok,
              () => false,
            );
      if (ok) return this.#finish(1012, false);
    }
  }

  #oldSide(protocols: readonly string[]): void {
    const socket = new this.#app.Native(this.url, [...protocols]);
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
      if (!this.#app.migrating && this.#app.identity !== undefined) this.#remember();
      // The service checks the sign-in of each of these. Nobody takes an
      // answer before the page has confirmed it as well.
      const ask = (): void => {
        this.#matrix.early(this.#app.network, this.#app.prepared);
        this.#app.prepared = undefined;
      };
      // A line that fell silent can leave dead connections behind, and WebKit
      // gives them to parallel reads. One answer proves the new line first.
      // A line that was refused or cut leaves none: then all start at once.
      const silent = !this.#app.migrating && this.#app.silent;
      const first = silent && this.#app.state === "ready" && Date.now() < this.#app.expires
        ? await watch.next() : undefined;
      if (first?.done === true || this.#end.signal.aborted) return this.#lost("new");
      if (first != null) this.#answered();
      // Normally both checks run in parallel. In either order the list
      // and the outbox still wait for both answers.
      const kept = !this.#app.migrating && Date.now() < Math.min(this.#app.expires, this.#app.confirmed + this.#app.KEPT_MS);
      if (kept) this.#app.publish("ready");
      const open = !this.#app.migrating && this.#app.state === "ready" && Date.now() < this.#app.expires;
      // The page has asked already when it opens from the copy on this device.
      const early = this.#app.opening?.then(() => this.#app.state === "ready");
      const signed = kept ? Promise.resolve(true) : (early ?? this.#app.check(this.#end.signal));
      this.#signed = signed;
      // The first line of a page leaves the way to the conversation it opens with.
      // Copies of the list mostly get the short answer that they still hold.
      const asks = !this.#app.migrating && (this.#app.watchFirst || this.#app.prepared !== undefined || this.#app.firstSession == null || this.#app.firstSession === "" || this.#app.listings.size > 0);
      const together = open || (!this.#app.migrating && !silent && this.#app.state === "away");
      if (!together) {
        if (asks && !silent) ask();
        if (!(await signed)) return this.#lost("new");
      }
      // The watch goes first: what is read behind its greeting misses nothing.
      const greeting = first ?? watch.next();
      if (asks && (together || silent)) ask();
      this.#matrix.loginOwner = () => this.#app.descriptor?.["user_id"];
      const offers = this.#offers(signed)
        .catch(() => undefined)
        .then((list) => {
          if (this.#end.signal.aborted) return list;
          const told = offered(list, !this.#app.migrating);
          this.#app.infoOffered = told["info"] === true;
          this.#app.allBrowsers = !this.#app.migrating && settingsOffers(list)["settings_sign_out_all"] === true;
          this.#app.clearOffered = told["call_clear"] === true;
          Object.assign(globalThis, { matrixOffers: { ...told, ...settingsOffers(list) } });
          this.#app.offerRead(list);
          if (!this.#app.migrating && record(list)) this.#app.timings.offer(list["timings"] === true, list["timings_more"] === true);
          return list;
        });
      const watched = Promise.resolve(greeting).then(result => {
        if (result.done === true || this.#end.signal.aborted) throw new Error("watch");
      });
      watched.catch(() => undefined);
      if (!await signed || this.#end.signal.aborted || this.#app.state !== "ready") return this.#lost("new");
      if (this.#app.migrating) await watched;
      else {
        this.#answered();
        this.#remember();
        this.#both.deviceOnly(deviceRows(this.#app.saved().read("old") ?? []));
      }
      if (!this.#app.migrating && record(this.#app.choice) && this.#app.choice["folders"] === true) this.#matrix.earlyFolders();
      await this.#matrix.connect(
        (message) => {
          // While the old server exists, titles, order, folders and Machines come from there.
          const shared =
            message["type"] === "machines" ||
            (message["type"] === "sync_patch" && !/^(queue|mobile-review):/.test(String(message["state"])));
          if (!this.#end.signal.aborted && !(this.#app.migrating && shared))
            this.#both.receive("new", message);
        },
        offers.finally(() => this.#answered()),
        ((this.#app.migrating ? this.#app.saved() : this.#app.page.shelf).read("new") ?? []).map((row) => String(row["id"])),
        this.#app.migrating ? undefined : message => {
          if (!this.#end.signal.aborted && this.#app.state === "ready" && !this.#app.page.left && !document.hidden) this.#emit(message);
        },
        this.#app.migrating ? undefined : watched,
      );
      this.#matrix.broken = () => this.#lost("new");
      this.#matrix.looking = screen;
      this.#matrix.grows = !this.#app.migrating && record(this.#app.choice) && this.#app.choice["transcript_follow"] === true;
      this.#connected();
      if (this.#app.targetScreen != null && this.#app.active === this) this.#app.reviewSubmit.recover();
      if (!this.#app.migrating) {
        this.#matrix.refreshMachines = followMachines(this.#end.signal,
          () => this.#app.state === "ready" && record(this.#app.choice) && this.#app.choice["settings_machines"] === true,
          signal => snapshot("machines", this.#app.call, signal),
          rows => this.#matrix.capacity(rows));
      }
      const draftsChanged = () => this.#app.library.announce((message) => this.#both.receive("new", message), this.#end.signal).catch(() => undefined);
      if (!this.#app.migrating) void draftsChanged().catch(error => globalThis.reportError(error));
      this.#heard = Date.now();
      if (this.#matrix.behind) this.#following.take("");
      for await (const session of watch) {
        this.#heard = Date.now();
        if (session === null || session === "beat") this.#both.receive("new", { type: "ping", ...(this.#matrix.ageMs > 0 ? { age_ms: this.#matrix.ageMs } : {}) });
        if (session === "library") {
          if (!this.#app.migrating) void draftsChanged().catch(error => globalThis.reportError(error));
        } else if (session !== "beat") this.#following.take(session ?? "");
      }
    } catch {
      // The missing side retains its shelf until the next complete connection.
    }
    this.#lost("new");
  }

  /** While the old server exists, it carries the page without these. */
  async #offers(signed: Promise<boolean>): Promise<unknown> {
    if (this.#app.migrating) {
      const reply = await this.#app.projects(AbortSignal.any([this.#end.signal, AbortSignal.timeout(2500)]));
      return reply.ok ? await reply.json() : undefined;
    }
    const good = await untilOffered(this.#app.projects, {
      end: this.#end.signal,
      limit: this.#app.ANSWER_MS,
      began: (limit) => {
        this.#patience = limit > this.#app.ANSWER_MS ? limit : 0;
        if (Boolean(this.#patience) === true) this.#answered();
      },
      progress: () => this.#matrix.progress?.(),
      ends: (reply) => {
        if (reply.status === 401) this.#app.publish("signed-out");
        return reply.status === 401;
      },
    });
    this.#patience = 0;
    // They may come before the sign-in is confirmed and are used only behind it.
    // Here alone: a line that is up has its sender, or it ends.
    if (!await signed || good == null || this.#end.signal.aborted) return;
    if (this.#app.state !== "ready") { this.#lost("new"); return; }
    this.#same(good.reply);
    this.#app.enableDelivery(good.reply, good.list);
    return good.list;
  }

  /** Where the pages of the list began is kept on the device, like the list. */
  #remember(): void {
    const store = this.#app.saved();
    this.#matrix.listPages = new Pages({
      load: () => store.load("recent-list-pages"),
      save: (text) => store.save("recent-list-pages", text),
    });
  }
  /** Reads the conversation the page asked for while the line still opens. */
  prepare(session: string, cancel: AbortSignal): void {
    if (this.reading() == null && !this.#app.silent) this.#matrix.earlyConversation(session, this.#app.network, cancel);
  }

  /** `why` is one of a few fixed words, for the timings. */
  #finish(code: number, wasClean: boolean, why = "lost"): void {
    if (this.readyState === Line.CLOSED) return;
    if (!this.#app.migrating && this.#app.active === this) this.#app.timings.lineCloses(why, Date.now() - this.#begun);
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
    if (this.#app.active === this) {
      if (!this.#app.migrating && !wasClean) {
        this.#app.watchFirst = true;
        this.#app.silent = SILENT.has(why);
      }
      this.#app.active = undefined;
      this.#app.targetScreen?.reset();
      clearTimeout(this.#app.timer);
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
    if (!this.#app.migrating && message["type"] === "open_session" && typeof message["session_id"] === "string") {
      this.selected = message["session_id"];
      this.#app.priority.select(this.selected);
      this.#matrix.select(this.selected);
    }
    if (message["type"] === "connection_probe") return this.#probe(message);
    // The page holds settings, folders and the like; the refusal is the last guard.
    if (!this.#app.migrating && message["type"] === "auth_activity") return;
    const target = route(message, this.#both.up, !this.#app.migrating);
    const screenTarget=this.#app.targetScreen;
    const review = screenTarget?.bindReview(message);
    if (screenTarget != null && (review != null)) {
      void this.#app.reviewSubmit.take(message, async () => {
        if (review === "submit" && target.tag === "to" && target.side === "new" &&
            this.#app.active === this && this.connected() != null) return this.#matrix.submitReview(message);
        return false;
      }).finally(() => screenTarget.finishReview(String(message["cmid"]))).catch(error => globalThis.reportError(error));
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
