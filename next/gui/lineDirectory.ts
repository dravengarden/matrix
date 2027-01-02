import { isTruthy, nonEmpty } from "./truth.ts";
import { forgetTail } from "./tail.ts";
import { watchMissingWorker } from "./missingWorker.ts";
import { paidReturn, PaidReturns, decide } from "./paid.ts";
import { fileLink } from "./fileLinks.ts";
import { accountOf, machineName } from "./names.ts";
import { queuedEnd } from "./actions.ts";
import { type Placed } from "./called.ts";
import type { Drawn } from "./providerMarks.ts";
import { record } from "../crates/service/contract.generated.ts";
import { homes, inventory, places, type Told } from "./placements.ts";
import { editFields, QueueLeases } from "./queueLease.ts";
import { inOrder } from "./queue.ts";
import { gone, keepFor, purge, waits } from "./trash.ts";
import type { T_Draft, T_GoneItem, T_RecordPage, T_PageCursor, T_Summary } from "../crates/service/contract.generated.ts";
import { listPage, newSession, Service, type Answer, type Call } from "./service.ts";
import { type Json } from "./wire.ts";

import { type Send, NO_DRAFTS, older, type Growing, queued, kept, row, DraftRevisionChanged, AT_ONCE } from "./lineShared.ts";
import {previews} from "./lineShared.ts";
import { LineState, sidebarFacts } from "./lineState.ts";
import { Watches, type Family } from "./watches.ts";

export abstract class Directory extends LineState {
  protected abstract resumeChanges(): void;
  protected abstract settle(session: string, first?:number): void;
  protected abstract missing(growing: Growing): boolean;
  protected abstract expect(growing: Growing, first?:boolean): void;
  protected abstract cut(owed?:boolean): void;
  protected abstract grow(session: string, selected?:boolean): void;
  abstract refresh(signal: AbortSignal, listed?: () => void): Promise<void>;
  protected abstract models(rows: readonly T_Summary[]): void;
  protected abstract uploadChanged(): void;
  protected abstract error(session: string, message: string): void;
  /** The row of a list, or what is known of a later time. */
  protected newest(row: T_Summary): T_Summary {
    const known = this.known(row.session);
    if (known.shown != null && older(row, known.shown)) return known.shown;
    return known.shown = row;
  }
  // Missing rows cause the GUI to prune drafts. Publish only a complete listing.
  protected async listing(preview?: (rows:readonly T_Summary[]) => void): Promise<T_Summary[]> {
    const rows = new Map<string, T_Summary>();
    // The pages mostly begin where they began before. Asked for together they
    // take one wait. The cursors that come back still decide what counts.
    const guessed = this.listPages.read();
    const asked = new Map<number, Promise<Answer>>();
    const ask = (position: number): Promise<Answer> => {
      const known = asked.get(position);
      if (known !== undefined) return known;
      const answer = this.service.command(listPage(position));
      asked.set(position, answer);
      return answer;
    };
    const begins: number[] = [];
    let position = 0;
    for (;;) {
      begins.push(position);
      const current = ask(position);
      const at = position;
      for (const next of guessed.filter((n) => n > at).slice(0, AT_ONCE - 1)) void ask(next).catch(error => globalThis.reportError(error));
      const result = await current;
      if (result.tag !== "ok" || result.response.tag !== "listing")
        throw new Error("Session list unavailable.");
      for (const row of result.response.sessions) {
        if (!newSession(row.session) || rows.has(row.session))
          throw new Error("Invalid session list.");
        rows.set(row.session, row);
      }
      const next = result.response.next;
      if (position === 0 && next != null && result.response.sessions.length <= 12) preview?.(result.response.sessions);
      if (next === undefined) {
        if (JSON.stringify(begins.slice(1)) !== JSON.stringify(guessed)) this.listPages.write(begins.slice(1));
        return [...rows.values()];
      }
      if (next.position <= position) throw new Error("Invalid list cursor.");
      position = next.position;
    }
  }
  /** Asks for the list and the folders before the line that needs them is up. */
  early(call: Call, before?: Service): void {
    this.prefetched = true;
    if (before != null) this.service.adopt(before);
    for (const position of [0, ...this.listPages.read()].slice(0, AT_ONCE))
      this.service.earlyList(position, call);
    this.service.earlyFolders(call);
  }
  earlyFolders(): void {
    this.service.earlyFolders();
  }
  /** The same for the conversation the page is about to open. */
  earlyConversation(session: string, call?: Call, cancel?: AbortSignal): void {
    if (this.hidden || this.deleted.has(session) || !newSession(session)) return;
    this.service.earlyConversation(session, cancel == null && this.service.adaptive ? this.service.tail(session) : undefined, call, cancel);
  }
  protected async drafts({ session, drafts: changes }: T_Summary, opening = false): Promise<readonly Json[]> {
    const known = this.known(session);
    if (changes === undefined) known.drafts = NO_DRAFTS;
    else if (changes !== known.drafts.changes || (opening && known.drafts.incomplete.size > 0)) {
      const items: T_Draft[] = [];
      let after: T_PageCursor | undefined;
      do {
        const answer = await this.service.command({
          tag: "drafts",
          ...(this.actions.draftOrder ? { expected: changes } : {}),
          session,
          ...(after === undefined ? {} : { after }),
        });
        if (this.actions.draftOrder && answer.tag === "refused")
          throw new DraftRevisionChanged("Drafts changed while reading the queue.");
        if (
          answer.tag !== "ok" ||
          answer.response.tag !== "drafts" ||
          answer.response.session !== session
        )
          throw new Error("Drafts are unavailable.");
        items.push(...answer.response.items);
        const next = answer.response.next;
        if (next !== undefined && next.position <= (after?.position ?? 0))
          throw new Error("Invalid drafts cursor.");
        after = next;
      } while (after !== undefined);
      const incomplete = new Set<string>();
      const rows = await Promise.all(
        items.map(async ({ id, revision, text, content, schedule }) => {
          const preview = await previews(this.service, session, content);
          if (preview.unavailable) incomplete.add(id);
          return {
            ...(schedule === undefined ? {} : { schedule }),
            id,
            cmid: id,
            // Only the person saves one. The page offers Wrap up for no other.
            origin: { kind: "owner" },
            revision,
            text,
            content: preview.content,
          };
        }),
      );
      known.drafts = { changes, items, rows, incomplete };
    }
    return known.drafts.rows;
  }
  watchPaid(current: () => string | undefined, notice: (text: string) => void): void {
    this.stopMissing?.();
    this.stopMissing = watchMissingWorker(this.service, current, s => this.actions.row(s), s => this.changed(s), notice);
    this.paid = new PaidReturns(current, async (session, item, send, valid) => {
      try {
        const result = await decide(this.service, session, item, send, valid);
        if (current() === session) notice(result);
        await this.changed(session);
      } catch { if (current() === session) notice("Check the conversation and Drafts before continuing."); }
    });
  }
  protected async queue(record: T_RecordPage, confirmed: readonly string[], opening = false, cancel?: AbortSignal): Promise<Json> {
    // A steer can reserve or return the draft between the two reads.
    // Refresh both once without dropping the receipt line or replaying a write.
    let drafts: readonly Json[];
    try {
      drafts = await this.drafts(record.summary, opening);
    } catch (error) {
      if (!(error instanceof DraftRevisionChanged)) throw error;
      record = await this.history(record.summary.session);
      drafts = await this.drafts(record.summary, opening);
    }
    this.paid?.update(record.summary.session, record.items.filter(paidReturn));
    const { savedEdits: saved, refusedSteers } = this.known(record.summary.session);
    // Recovery IDs preserve the original operation. Service evidence takes
    // precedence over local refusals and works after reload on any device.
    const steers = drafts.some(d => String(d["id"]).startsWith("recovery-"))
      ? new Map(record.items.flatMap(item => item.steers ?? []).map(s => [String(s.operation), s])) : undefined;
    const explained = drafts.map(draft => {
      const id = draft["id"];
      if (typeof id !== "string" || !id.startsWith("recovery-")) return draft;
      const operation = id.slice("recovery-".length);
      const steer = steers?.get(operation);
      const refused = steer != null ? steer.state === "not_delivered" && steer.text === draft["text"] : refusedSteers.has(operation);
      return refused ? { ...draft, refusedSteer: operation } : draft;
    });
    this.version += 1;
    const patch = {
      type: "sync_patch",
      state: `queue:${record.summary.session}`,
      version: this.version,
      value: {
        ...(isTruthy(this.submissions.get(record.summary.session)?.operations.size) ? {saving:true} : {}),
        ...(this.leases != null ? editFields(record.queue?.editing) : {}),
        queue: await Promise.all(
          inOrder(record.items.filter(queued), record).map((item) => row(item, this.service, record.summary.session, this.titles.get(item.origin?.child ?? ""))),
        ),
        drafts: [
          ...(await Promise.all(record.items.filter(kept).map((item) => row(item, this.service, record.summary.session, this.titles.get(item.origin?.child ?? ""))))),
          ...explained,
        ],
      },
      confirmed: saved.size > 0 ? [...confirmed, ...saved] : confirmed,
    };
    // Drain only after all reads succeeded. A lease update may be the first
    // complete snapshot after a saved edit lost its history response.
    // A switched-away bootstrap never reaches the page.
    cancel?.throwIfAborted();
    saved.clear();
    return patch;
  }
  protected contexts(rows: readonly T_Summary[], send?: Send): void {
    if (send !== undefined) for (const message of this.callAsks.news(rows)) send(message);
    const value = Object.fromEntries(rows.flatMap(row => isTruthy(row.handoff_version) ? [[`session_context:${row.session}`, row.handoff_version]] : []));
    if (Object.keys(value).length > 0) send?.({type:"sync_patch",state:"preferences",version:++this.version,value,confirmed:[],resync:true});
  }
  /** `shelf` are the sessions this device knew before. */
  async connect(send: Send, offers?: unknown, shelf: readonly string[] = [], preview?: Send, watched?: Promise<void>): Promise<void> {
    this.opening = undefined;
    const generation = ++this.generation;
    this.closed = false;
    // Only upserts until the entire directory is known. A partial sessions
    // message would retire local drafts belonging to later pages.
    let first: readonly T_Summary[] | undefined;
    let ready = false;
    const show = () => {
      if (preview == null || !ready || generation !== this.generation || first == null) return;
      for (const row of first) {
        if (this.deleted.has(row.session)) continue;
        preview({type:"session_updated", session:this.meta(row)});
        // The row names its model from these.
        if ("options" in row) preview({type:"config_options", session_id:row.session, options:this.actions.shown(row.session,row.options)});
      }
    };
    // A conversation needs the verified identity and offers. Only the list
    // has to start after the watch so no intervening change is missed.
    const list = () => this.listing(rows => { first = rows; show(); });
    this.greeted = watched == null;
    const listing = watched != null ? watched.then(() => {
      if (generation === this.generation) this.greeted = true;
      return list();
    }) : list();
    listing.catch(() => undefined);
    const offered = await offers;
    if (generation !== this.generation) return;
    this.service.configure(offered);
    this.leases?.close();
    this.leases = record(offered) && offered["queue_lease"] === true ? new QueueLeases(this.service) : undefined;
    this.steerSource = record(offered) && offered["steer_source"] === true;
    this.locations.clear();
    this.service.questions.reset(record(offered) && offered["side_questions"] === true, (id) => this.isCodex(id));
    this.actions.reset(offered);
    this.list.reset(offered);
    this.observeChildren = record(offered) && offered["worker_subagents"] === true;
    this.branches = record(offered) && offered["conversation_branches"] === true;
    this.reloadEnabled = typeof offered === "object" && offered !== null && "session_reload" in offered && offered.session_reload === true;
    this.updates=typeof offered === "object" && offered !== null && "session_provider_update" in offered && offered.session_provider_update===true;
    this.automatic=this.updates && record(offered) && offered["automatic_updates"]===true;
    this.choice = offered;
    this.places = places(offered);
    this.homes = homes(offered);
    this.deletes = record(offered) && (offered["delete_permanently"] === true || offered["empty_trash"] === true);
    this.trash.deletes = this.deletes;
    this.trash.empty = record(offered) && offered["empty_trash"] === true;
    this.library = record(offered) && offered["draft_library"] === true;
    ready = true;
    this.readable?.();
    show();
    const [listed, arranged] = await Promise.all([listing, this.folders.open(offered)]);
    if (generation !== this.generation) return;
    const lost = await this.lost(shelf, listed);
    if (generation !== this.generation) return;
    const rows = listed.filter(row => !this.deleted.has(row.session)).map(row => this.newest(row));
    // First, so that the list does not count them as a failed read.
    for (const { session } of lost) send({ type: "session_removed", session_id: session });
    this.titles.clear();
    for (const row of rows) this.titles.set(row.session,row.title);
    this.trash.learn(rows);
    this.callAsks.reset();
    const bySession = new Map(rows.map(row => [row.session, row]));
    send({ type: "sessions", sessions: rows.map((row) => this.meta(row, bySession)) });
    this.contexts(rows, send);
    send({ type: "sync_patch", state: "title", version: 1, value: {}, confirmed: [], resync: true });
    for (const patch of arranged) send(patch);
    for (const row of rows) this.seedReview(row, send);
    this.#checkOpening(rows);
    this.send = send;
    for (const known of this.sessions.values()) known.told = undefined;
    this.models(rows);
    this.activity.clear();
    this.machineRows = undefined;
    this.offer(offered);
    send({ type: "bootstrap_complete" });
    // An answer from before the watch may miss a change that no notice names.
    this.behind = this.prefetched && !this.service.covered.all([0, ...this.listPages.read()], record(offered) && offered["folders"] === true);
    this.prefetched = false;
    // What the line before this one could not read. The page mostly asks for
    // the conversation anew by itself, which brings the same.
    const here = new Set<string>(rows.map((row) => row.session));
    for (const [session, known] of this.sessions) {
      if (!here.has(session)) known.paid = known.owed;
      else if (!this.behind && this.openedSessions.has(session) && (known.shown?.last ?? 0) > known.position) known.owed++;
      this.settle(session, 1500);
    }
  }
  #checkOpening(rows: readonly T_Summary[]): void {
    // If the directory already saw a newer position, start its tail
    // beside history as usual, without waiting for the second check.
    const opening = this.opening;
    if (opening != null && !rows.some(row => row.session === opening.session && row.last === opening.page.last))
      this.opening = undefined;
  }
  /** Only a deletion that the service confirms takes a session away. */
  protected async lost(before: readonly string[], rows: readonly T_Summary[]): Promise<T_GoneItem[]> {
    if (!this.deletes) return [];
    const present = new Set<string>(rows.map((row) => row.session));
    const missing = before.filter((id) => !present.has(id) && newSession(id));
    const found = await gone(this.service, missing);
    for (const item of found) this.deleted.set(item.session, item);
    return found;
  }
  protected removed(items: readonly T_GoneItem[]): void {
    if (items.length > 0) this.refreshMachines?.();
    for (const item of items) {
      this.titles.delete(item.session);
      this.activity.delete(item.session);
      clearTimeout(this.taskTimers.get(item.session));
      this.taskTimers.delete(item.session);
      this.#workerless.delete(item.session);
      this.deleted.set(item.session, item);
      this.actions.forget(item.session);
      this.trash.forget(item.session);
      forgetTail(item.session);
      this.sessions.delete(item.session);
      if (this.back?.session === item.session) this.back = undefined;
      this.deferredSessions.delete(item.session);
      if (this.growing?.session === item.session) this.cut(false);
      this.openedSessions.delete(item.session);
      this.send?.({ type: "session_removed", session_id: item.session });
    }
  }
  purge(body: unknown): Promise<Response> {
    if (!this.deletes)
      return Promise.resolve(
        Response.json({ error: "Deleting permanently is not available here. Nothing was deleted." }, { status: 409 }),
      );
    return purge(this.service, body, {
      library: this.library,
      view: this.trash,
      title: (session) => nonEmpty(this.actions.row(session)?.title) ?? session,
      removed: (items) => this.removed(items),
      refreshFolders: (plan) => { this.folders.erased(plan); return this.folders.read(); },
      again: (sessions) => {
        for (const session of sessions) void this.changed(session).catch(() => undefined);
      },
    });
  }
  trashWaits(dataset: unknown): Promise<Response | undefined> {
    if (!this.deletes) return Promise.resolve(undefined);
    return waits(this.service, dataset);
  }
  trashKeepFor(body: Json, dataset: unknown): Promise<Response | undefined> {
    if (!this.deletes) return Promise.resolve(undefined);
    return keepFor(this.service, body, dataset);
  }
  /** The Machines and projects a new session can have, whenever they are read. */
  offer(offers: unknown): void {
    this.machineOffer = record(offers) && offers["settings_machines"] === true ? offers : undefined;
    this.choice = offers;
    this.places = places(offers);
    this.homes = homes(offers);
    this.revision += 1;
    // Project and extension reads carry no capacity. Only a new Machine
    // snapshot, a withdrawn offer or a new connection replaces this one.
    if (!record(offers) || offers["settings_machines"] !== true) this.machineRows = undefined;
    else if ("machine_rows" in offers) this.machineRows = offers["machine_rows"];
    const current = record(offers) ? { ...offers, machine_rows: this.machineRows } : offers;
    this.send?.(inventory(current, this.revision));
  }
  capacity(rows: unknown): void {
    if (this.machineOffer == null || JSON.stringify(this.machineRows) === JSON.stringify(rows)) return;
    this.machineRows = rows;
    this.send?.(inventory({ ...this.machineOffer, machine_rows: rows }, ++this.revision));
  }
  followFile(session: string, href: string): boolean {
    const row = this.actions.row(session);
    const link = fileLink(session, row?.folder ?? "", href, row?.worktree);
    if (!isTruthy(link)) return false;
    if (row?.tree !== true) this.error(session, "Files are unavailable for this session.");
    else if (link === "outside") this.error(session, "This file is not in the checkout of this session.");
    else {
      const patch = this.review.reveal(session,link.path,link.line);
      if (patch != null) this.send?.(patch);
    }
    return true;
  }
  reviewOffer(session: string, name: string): boolean {
    const row = this.actions.row(session);
    if (row?.repository !== true) return false;
    if (name === "selection") return this.actions.selection.has(this.places.get(row.project ?? "") ?? "") &&
      row.provider === "codex" && isTruthy(row.worktree) && this.actions.explain;
    return (name === "worktrees" && isTruthy(row.worktree)) ||
      (name === "pulls" && row.pulls === true && row.extensions === true) ||
      (name === "explain" && this.actions.explain);
  }
  sessionProvider(session: string): string | undefined {
    return this.actions.row(session)?.provider;
  }
  isCodex(session: string): boolean {
    return this.sessionProvider(session) === "codex";
  }
  activityRead(session: string, call: Call): Call {
    const attempt = this.actions.row(session)?.worker?.attempt_id;
    const generation = this.generation;
    return async (path, init) => {
      if (path !== "/v1/activity") return call(path, init);
      if ((attempt == null || attempt === "") || generation !== this.generation ||
          this.actions.row(session)?.worker?.attempt_id !== attempt) return new Response(null, { status: 409 });
      const prior = this.activity.get(session);
      const poll = prior?.attempt === attempt ? prior : { attempt, delay: 0, until: 0, pending: false };
      if (poll.pending || poll.until > performance.now()) return new Response(null, { status: 409 });
      this.activity.set(session, poll);
      poll.pending = true;
      let response: Response | undefined;
      try {
        response = await call(path, init);
        return response;
      } finally {
        poll.pending = false;
        if (response?.status === 403) poll.until = Infinity;
        else if (response != null && response.status < 500 && response.status !== 429) poll.until = poll.delay = 0;
        else if (init.signal?.aborted !== true) {
          poll.delay = Math.min(60000, nonEmpty(poll.delay * 2) ?? 4000);
          poll.until = performance.now() + poll.delay;
        }
      }
    };
  }
  hasWorker(session: string): boolean {
    return this.#live(this.actions.row(session));
  }
  #live(row: T_Summary | undefined): boolean {
    const poll = row === undefined ? undefined : this.activity.get(row.session);
    return row?.project !== undefined && row.start.tag === "ready" &&
      (row.worker?.state === "available" || (row.worker?.state === "ending" && queuedEnd(row))) &&
      !(poll?.attempt === row.worker.attempt_id && poll.until === Infinity);
  }
  reviewSessions(): readonly T_Summary[] {
    return this.actions.rows;
  }
  readonly watches: Watches = new Watches();
  summary(session: unknown): T_Summary | undefined {
    return typeof session === "string" ? this.actions.row(session) : undefined;
  }
  /** What the sessions of this list are to each other. */
  family(): Family {
    return {
      rows: this.actions.rows,
      choice: this.choice,
      title: (row) => this.titles.get(row.session) ?? row.title,
      detached: (session) => this.folders.detached(session),
      together: (child, root) => this.folders.together(child, root),
      managed: (row) => "execution_binding" in sidebarFacts(row, row.parent === undefined ? undefined : this.actions.row(row.parent)),
      options: (row) => this.actions.shown(row.session, row.options),
    };
  }
  /** The Machine of its project, or of its account when it has none. */
  #machine({ project, login_scope, fork_account }: T_Summary): string | undefined {
    return this.places.get(project ?? "") ?? this.homes.get(login_scope ?? fork_account ?? "");
  }
  protected placed(summary: T_Summary): Placed {
    const id = this.#machine(summary);
    const account = summary.login_scope;
    return {
      id,
      name: id === undefined ? undefined : machineName(this.choice, id),
      account: account === undefined ? undefined : accountOf(this.choice, account),
      waits: summary.start.tag === "waiting" || summary.start.tag === "held" ? this.waitText(summary.start.reason) : undefined,
    };
  }
  providers(): Drawn[] {
    return this.actions.rows.map(({ provider, update }) =>
      this.updates && update != null
        ? { provider, version: update.current, digest: update.source }
        : { provider },
    );
  }
  told(): Told[] {
    return this.actions.told();
  }
  // One invalidation per read. Only a mounted task reader requests another list.
  // Without a worker there is none to read: the next worker asks for it.
  expireTasks(session: string): void {
    if (this.hasWorker(session)) return this.#expireTasks(session);
    clearTimeout(this.taskTimers.get(session));
    this.taskTimers.delete(session);
    this.#workerless.add(session);
  }
  readonly #workerless = new Set<string>();
  protected wakeTasks(row: T_Summary, replaced: boolean): void {
    if (!replaced && !(this.#workerless.has(row.session) && this.#live(row))) return;
    this.#workerless.delete(row.session);
    this.#expireTasks(row.session);
  }
  #expireTasks(session: string): void {
    clearTimeout(this.taskTimers.get(session));
    this.taskTimers.delete(session);
    const poll = this.activity.get(session);
    const until = poll != null && poll.attempt === this.actions.row(session)?.worker?.attempt_id ? poll.until : 0;
    if (until === Infinity) return;
    // Repeated reads from other panels must not postpone a scheduled retry.
    const wait = until > 0 && poll?.pending !== true ? Math.max(1, Math.ceil(until - performance.now())) : 4000;
    this.taskTimers.set(session, setTimeout(() => {
      this.taskTimers.delete(session);
      this.send?.({ type: "session_tasks_updated", session_id: session,
        controller_boot_epoch: "refresh", controller_watermark_seq: ++this.version });
    }, wait));
  }
  close(): void {
    this.closed = true;
    this.cut();
    this.opening = undefined;
    this.service.forget();
    this.leases?.close();
    this.leases = undefined;
    this.service.questions.reset(false);
    this.actions.close();
    for (const timer of this.taskTimers.values()) clearTimeout(timer);
    this.taskTimers.clear();
    this.activity.clear();
    this.refreshMachines = undefined;
    this.submissions.clear();
    if (this.uploads.size > 0) {
      for (const upload of this.uploads.values()) upload.close();
      this.uploads.clear();
      this.uploadChanged();
    }
    for (const known of this.sessions.values()) {
      known.awaiting.clear();
      known.unseen.clear();
    }
    this.generation++;
    this.send = undefined;
  }
  get ageMs(): number { return this.service.ageMs; }
  async *watch(signal: AbortSignal): AsyncGenerator<string | null,void> {
    let initial = true;
    for await (const notice of this.service.watch(signal)) {
      if (signal.aborted) return;
      if (initial && notice !== null && notice !== "beat") throw new Error("Missing watch greeting.");
      yield notice === "beat" && initial ? null : notice;
      initial = false;
    }
  }
  /** What a notice of the watch asks for: one session, or the list. */
  async follow(notice: string | null, signal: AbortSignal): Promise<void> {
    if (notice === null) await this.refresh(signal);
    else if (newSession(notice)) {
      // The page sounds a permission only while hidden. Keep each opened
      // conversation on its ordinary ordered stream (or notice fallback).
      if (this.hidden && this.growing?.session !== notice &&
          !this.openedSessions.has(notice)) {
        this.deferredSessions.add(notice);
        return;
      }
      const growing = this.growing;
      // What the stream brings needs no question, as long as it does.
      if (growing?.session === notice) {
        if (this.missing(growing) && growing.timer === undefined) this.expect(growing);
        return;
      }
      this.known(notice).owed++;
      try {
        await this.changed(notice);
      } catch (error) {
        // The line begins anew after this. If not, the debt is still paid.
        this.settle(notice, this.pauseMs);
        throw error;
      }
      this.grow(notice);
    }
  }
  visible(show: boolean): void {
    if (this.hidden === !show || this.closed) return;
    this.hidden = !show;
    if (show) this.resumeChanges();
  }
}
