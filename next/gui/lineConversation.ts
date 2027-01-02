import { isTruthy } from "./truth.ts";
import type { Hits } from "../install/find-guard.ts";
import { questionPages, type PageRequest } from "./pages.ts";
import { branches } from "./branches.ts";
import { answerCalls } from "./called.ts";
import { explain } from "./explain.ts";
import { record } from "../crates/service/contract.generated.ts";
import { fork, lineage, type Copied } from "./fork.ts";
import { agentId } from "./placements.ts";
import { details } from "./manage.ts";
import type { T_RecordPage, T_Summary } from "../crates/service/contract.generated.ts";
import { type Found } from "./service.ts";
import { type Json, type Page } from "./wire.ts";

import { type Known, older, updateOf, queued, kept, ECHO_MS } from "./lineShared.ts";
import { Following } from "./lineFollowing.ts";

export abstract class Conversation extends Following {

  /** The details the page shows beside the row of a session. */
  async info(session: string): Promise<Json | undefined> {
    const [place, history] = await Promise.all([
      details(this.service, session),
      this.history(session),
    ]);
    if (place?.session !== session) return undefined;
    const { source, directory, machine, account } = place;
    // The original info sheet merges the live row over the HTTP response.
    // Keep its workspace fields in the same projection on both transports.
    this.locations.set(session, {
      ...(machine === undefined ? {} : { machine_id: machine }),
      ...(source === undefined ? {} : { workspace_source_path: source }),
      ...(directory === undefined ? {} : { cwd: directory }),
    });
    const meta = this.meta(history.summary);
    this.send?.({ type: "session_updated", session: this.read(history) });
    return {
      ...meta,
      agent_id: agentId(history.summary.provider, account),
      ...(history.summary.agent != null ? {agent_id:history.summary.agent.id,agent_revision:history.summary.agent.revision}:{}),
      event_count: history.summary.last,
      queue_count: history.items.filter(queued).length,
      drafts_count: history.items.filter(kept).length + (await this.drafts(history.summary)).length,
      next_info: {
        account,
        ...(machine === undefined ? {} : { machine_id: machine }),
        ...(source === undefined ? {} : { workspace_source_path: source }),
        cwd: directory ?? (source === undefined ? "Not recorded" : "Not prepared yet"),
      },
    };
  }
  /** A copy of one session, with its row as far as it can be read already. */
  async fork(source: string, body: unknown, linked = false): Promise<Copied & { readonly row?: Json }> {
    const copied = !linked && this.actions.explain && record(body) && body["latest_completed"] === true
      ? await explain(this.service, source, body)
      : await fork(this.service, source, body, linked, this.actions.row(source)?.agent,
          this.choice, this.actions.row(source)?.project);
    if (copied.state !== "done") return copied;
    const history = await this.history(copied.session).catch(() => undefined);
    return history === undefined ? copied : { ...copied, row: this.meta(history.summary) };
  }
  async lineage(session: string): Promise<Json> {
    return { session_id: session, hops: await this.#hops(session), branches: this.branches ? branches(this.actions.rows, session) : [] };
  }
  async #hops(session: string): Promise<Json[]> {
    for (;;) {
      const hops = lineage(
        (id) => this.actions.row(id),
        session,
        (id) => this.deleted.get(id),
      );
      const last = hops.at(-1)?.["session_id"];
      if (
        typeof last !== "string" ||
        this.actions.row(last) !== undefined ||
        this.deleted.has(last) ||
        (await this.lost([last], [])).length === 0
      )
        return hops;
    }
  }
  /** A page of the conversation before this session began, or undefined if it is not its own. */
  async inherited(session: string, hop: string, before: number): Promise<Json | undefined> {
    const edge = (await this.#hops(session)).find((it) => it["session_id"] === hop);
    const end = edge?.["before_seq"];
    if (typeof end !== "number") return undefined;
    return {
      ...(await this.older(hop, Math.min(before, end))),
      session_id: hop,
      edge_version: 1,
      is_sealed: true,
    };
  }
  /** One search at a time. While it runs only the newest text is kept. */
  async files(session: string, query: string): Promise<Found> {
    if (!this.actions.files(session)) return { files: [] };
    const wanted = {};
    this.wanted = wanted;
    await this.searching;
    if (this.wanted !== wanted) return { files: [] };
    const found = this.service.files(session, query);
    this.searching = found;
    return found;
  }
  calls(asked: { readonly session: string; readonly call?: string }): Promise<Response> {
    return answerCalls(asked, this.actions.rows, (child) =>
      this.serial(child, () => this.history(child, true)), this.service, (row) => this.placed(row),
    );
  }
  async pages(request: PageRequest, signal: AbortSignal): Promise<Json | undefined> {
    const { session, source } = request;
    if (this.actions.row(session) == null) return;
    const edge = lineage((id) => this.actions.row(id), session).find(
      (hop) => hop["session_id"] === source && hop["history_state"] === "live",
    );
    const end = edge?.["before_seq"];
    if (source !== session && typeof end !== "number") return;
    return questionPages(request, typeof end === "number" ? end : undefined,
      (before) => this.#projected(source, before), signal);
  }
  older(session: string, before: number, cancel?: AbortSignal): Promise<Json> {
    const known = this.known(session);
    const answer = this.#olderOnce(session, before, cancel).then((page) =>
      // Asked for, or even kept here, before the conversation was cleared.
      before <= known.cleared ? { events: [], next_before_seq: null, reached_start: true } : page);
    const goal = this.goal;
    if (goal?.session === session)
      answer.then((page) => {
        const from = page["next_before_seq"];
        if (typeof from !== "number" || from <= goal.position) goal.reached();
      }, () => { if (--goal.tries === 0) goal.failed(); });
    return answer;
  }
  search(session: string, text: string, before: number | undefined, signal: AbortSignal): Promise<Hits> {
    return this.service.search(session, text, before, signal);
  }
  /** Ends once an answer has the message in it. */
  async reach(session: string, position: number, signal: AbortSignal): Promise<void> {
    signal.throwIfAborted();
    const { promise, resolve, reject } = Promise.withResolvers<void>();
    const ended = () => reject(new Error("Not wanted any more."));
    const goal = this.goal = { session, position, signal, tries: 3, reached: resolve,
      failed: () => reject(new Error("The older messages were not read.")) };
    signal.addEventListener("abort", ended, { once: true });
    try {
      await promise;
    } finally {
      signal.removeEventListener("abort", ended);
      if (this.goal === goal) this.goal = undefined;
    }
  }
  /** Many pages at a time, in one answer without a gap. */
  async #backTo(session: string, before: number, position: number, signal: AbortSignal): Promise<Json> {
    const parts: Json[][] = [];
    let from = before;
    let reached = false;
    for (let size = 0; from > position && !reached && !signal.aborted && size < 64 * 1024 * 1024; ) {
      this.ahead(session, from, Math.min(9, Math.ceil((from - position) / 128)));
      const page = await this.#projected(session, from);
      parts.unshift(page.rows);
      ({ from, reached } = page);
      size += page.size;
    }
    return { events: parts.flat(), next_before_seq: reached ? null : from, reached_start: reached };
  }
  #olderOnce(session: string, before: number, cancel?: AbortSignal): Promise<Json> {
    if (this.back?.session === session && this.back.before === before) return this.back.answer;
    const goal = this.goal?.session === session && this.goal.position < before ? this.goal : undefined;
    const answer = goal != null ? this.#backTo(session, before, goal.position, goal.signal) : this.#older(session, before, cancel);
    this.back = { session, before, answer };
    answer.catch(() => {
      if (this.back?.answer === answer) this.back = undefined;
    });
    return answer;
  }
  /** Whoever scrolls back mostly goes on: each answer in a row holds twice as
   *  much as the one before, and its pages are asked for together. Each ends
   *  where the frames of the next one begin, so all are known at once. */
  async #older(session: string, before: number, cancel?: AbortSignal): Promise<Json> {
    const last = this.backwards;
    const goesOn = last?.session === session && last.before === before;
    const count = goesOn && !this.service.adaptive ? Math.min(last.pages * 2, 8) : 1;
    const start = performance.now();
    this.ahead(session, before, count + 1, cancel);
    const events: Json[] = [];
    let from = before;
    let size = 0;
    for (let n = 0; ; ) {
      const page = await this.#projected(session, from, cancel);
      events.unshift(...page.rows);
      from = page.from;
      size += page.size;
      if (page.reached) return { events, next_before_seq: null, reached_start: true };
      // Bound batching even when the page allows more time on a weak line.
      if (++n >= count || size > 4 * 1024 * 1024 || performance.now() - start > 2500) break;
    }
    this.backwards = { session, before: from, pages: count };
    this.ahead(session, from, Math.min(count * 2, 8), cancel);
    return { events, next_before_seq: from, reached_start: false };
  }
  // Only automatic lookups have a budget. A press or scroll can always continue.
  canSeek(session: string): boolean {
    const left = this.sessions.get(session)?.searchBudget;
    return isTruthy(left) && left.pages > 0 && left.bytes > 0 && this.looking() === session;
  }
  protected charge(session: string, pages: readonly Page[]): void {
    const left = this.sessions.get(session)?.searchBudget;
    if (left == null) return;
    left.pages -= pages.length;
    for (const page of pages) for (const event of page.events) left.bytes -= event.frame.length;
  }
  async #projected(session: string, before?: number, cancel?: AbortSignal) {
    const { pages, from, reached, projection } = await this.window(session, before, false, cancel);
    this.charge(session, pages);
    await this.noticeHistory(session, pages);
    const reviewer = this.known(session).record?.summary.review_model;
    return {
      rows: pages.flatMap((page) =>
        page.events.flatMap((event) => {
          const result = this.shown(session, event);
          return result.tag === "envelope" && projection.keep(result.envelope, result.notice)
            ? [projection.questions.project(result.envelope, event, undefined, reviewer)]
            : [];
        }),
      ),
      from, reached,
      size: pages.reduce((sum, page) => sum + page.events.reduce((n, event) => n + event.frame.length, 0), 0),
    };
  }
  protected take(session: string, page: Page, live: boolean): Json[] {
    if (live && this.deleted.has(session)) return [];
    const known = this.known(session);
    const events: Json[] = [];
    for (const event of page.events) {
      const result = this.shown(session, event);
      switch (result.tag) {
        case "envelope":
          // A fresh conversation has not measured anything yet.
          if (updateOf(result.envelope) === "context_rolled_over") known.context = {};
          if (updateOf(result.envelope) === "context_cleared") {
            known.context = {};
            known.cleared = Math.max(known.cleared, event.position);
          }
          // A report since the compaction began is about the shorter context.
          if (updateOf(result.envelope) === "compaction_update") {
            const update = result.envelope.kind === "update" ? result.envelope.update : {};
            if (update["status"] === "in_progress") known.reported = false;
            else if (update["status"] === "completed" && !known.reported)
              known.context = { ...known.context, compacted: Date.now() };
          }
          if (!known.projection.keep(result.envelope, result.notice)) break;
          const envelope = known.projection.questions.project(result.envelope, event, undefined, known.record?.summary.review_model);
          if (envelope.cmid !== undefined) this.#echoed(known, envelope.cmid);
          if (live) this.send?.({ type: "event", envelope });
          else events.push(envelope);
          break;
        case "options":
          known.options = result.options;
          if (live) this.#tell(session);
          break;
        case "context":
          known.reported = true;
          known.context = {
            usage: {
              used: result.used,
              size: result.size,
              raw: result.raw,
              observed_at_ms: result.at,
            },
          };
          break;
        case "error":
          if (live) this.error(session, result.message);
          break;
        case "nothing":
          break;
      }
      known.position = Math.max(known.position, event.position);
    }
    return events;
  }
  #echoed(known: Known, prompt: string): void {
    known.echoed.add(prompt);
    for (const oldest of known.echoed) {
      if (known.echoed.size <= 64) break;
      known.echoed.delete(oldest);
    }
    // The next queue message of this session carries it.
    if (known.unseen.delete(prompt)) known.savedEdits.add(prompt);
  }
  // The page drops its own copy of a text once the queue confirms it, and keeps
  // a text that leaves the queue until the conversation shows it. A prompt that
  // an idle worker takes at once is in neither place for some seconds. Confirm
  // it with the conversation, at the latest when the page would give up too.
  protected async confirmPrompt(session: string, operation: string): Promise<void> {
    const generation = this.generation;
    const streamed = await this.streamed(session, operation);
    if (generation !== this.generation) return;
    const tell = (late: boolean) => this.serial(session, async () => {
      const history = late || streamed === undefined ? await this.#catchUp(session, generation)
        : this.known(session).record ?? await this.#catchUp(session, generation);
      if (history === undefined) return;
      const known = this.known(session);
      const item = history.items.find((row) => row.prompt === operation);
      const between = !late && this.openedSessions.has(session) && item !== undefined &&
        !queued(item) && !kept(item) && !known.echoed.has(operation);
      if (between) {
        known.unseen.add(operation);
        setTimeout(() => {
          if (generation === this.generation && known.unseen.delete(operation))
            tell(true).catch(() => undefined);
        }, ECHO_MS);
      }
      this.send?.(await this.queue(history, between ? [] : [operation]));
    });
    await tell(false);
  }
  protected lastMessage(session: string): unknown {
    const known = this.known(session);
    const options = this.actions.shown(session, known.options);
    known.told = JSON.stringify(options);
    return options;
  }
  #tell(session: string): void {
    const before = this.known(session).told;
    const options = this.lastMessage(session);
    if (options !== undefined && this.known(session).told !== before)
      this.send?.({ type: "config_options", session_id: session, options });
  }
  /** A row names its model from these, also when nobody opens the session. */
  protected models(rows: readonly T_Summary[]): void {
    for (const row of rows) {
      if (!("options" in row)) continue;
      const known = this.known(row.session);
      if (row.last < known.position) continue;
      known.options = row.options;
      this.#tell(row.session);
    }
  }
  /** The new frames of an open conversation and the state of its messages, asked
   *  for together. A change after either answer has a notice of its own. */
  async #catchUp(session: string, generation: number): Promise<T_RecordPage | undefined> {
    this.service.fresh(session);
    // Start the event read first. A permission request can be acted on
    // without waiting for the queue or side-question status.
    const asked = Promise.resolve().then(() => this.history(session, false, true));
    asked.catch(() => undefined);
    if (this.openedSessions.has(session)) {
      const known = this.known(session);
      let until: number | undefined;
      // After a cut much can be new. How much is known, so it comes at once.
      const missed = (last: number, from: number) => {
        for (let after = from, n = 0; after < last && n < 6; after += 128, n++)
          this.service.early("/v1/transcript", { session, limit: 128, after })?.catch(() => undefined);
      };
      const told = this.actions.row(session)?.last ?? 0;
      if (told > known.position + 128) missed(told, known.position);
      for (;;) {
        if (until !== undefined && until > known.position + 128) missed(until, known.position);
        const page = await this.service.transcript(session, { after: known.position });
        if (this.generation !== generation) return undefined;
        await this.noticeHistory(session, [page], asked);
        if (this.generation !== generation) return undefined;
        until ??= page.last;
        this.take(session, page, true);
        if (known.position >= until) break;
        if (page.events.length === 0) throw new Error("Transcript moved backwards.");
      }
      this.probeSide(session);
    }
    const history = await asked;
    return this.generation === generation ? history : undefined;
  }
  async changed(session: string): Promise<void> {
    try {
      await this.#changed(session);
    } catch (error) {
      const lost = await this.lost([session], []);
      if (lost.length === 0) throw error;
      this.removed(lost);
    }
  }
  async #changed(session: string): Promise<void> {
    const generation = this.generation;
    return this.serial(session, async () => {
      const known = this.known(session);
      const debt = known.owed;
      const history = await this.#catchUp(session, generation);
      if (history === undefined) return;
      await this.tellChange(session, history);
      known.paid = Math.max(known.paid, debt);
    });
  }
  protected async tellChange(session: string, history: T_RecordPage): Promise<void> {
    const known = this.known(session);
    while (older(history.summary, known.shown)) {
      if (this.deleted.has(session)) return;
      history = await this.history(session, false, true);
    }
    if (this.deleted.has(session)) return;
    const summary = history.summary;
    const row = this.read(history);
    // A hold on a disconnected device may arrive even after a successful
    // Resume. Explain the changed queue when the service reports it.
    if (known.resumed != null && history.pause_mark !== known.resumed.mark && (summary.paused === true || this.stopHold(session))) {
      if (known.resumed.hold===known.hold)
        this.error(session,"The queue was paused again after Resume. Check the queue before pressing Resume.");
      delete known.resumed;
    }
    if ("options" in summary && summary.last >= known.position) known.options = summary.options;
    this.#tell(session);
    this.send?.({ type: "session_updated", session: row });
    for (const other of this.trash.stale()) {
      const found = this.actions.row(other);
      if (found !== undefined) this.send?.({ type: "session_updated", session: this.meta(found) });
    }
    this.contexts([summary], this.send);
    const queue = await this.queue(history, []);
    if (this.deleted.has(session)) return;
    this.send?.(queue);
    if (this.openedSessions.has(session)) {
      for (const message of this.memoryNotice(known, summary)) this.send?.(message);
      for (const message of this.draftNotice(known)) this.send?.(message);
    }
  }
}
