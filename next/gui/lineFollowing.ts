import { isNotice } from "./notices.ts";
import { isTruthy } from "./truth.ts";
import { completionUpdate } from "./commands.ts";
import { record } from "../crates/service/contract.generated.ts";
import type { T_Entry, T_Followed, T_RecordPage, T_Summary } from "../crates/service/contract.generated.ts";
import { type Json, type Envelope, type Frame, type Page, Projection, shown, edgeKey, priorEdges } from "./wire.ts";

import { type Known, older, unnumbered, type Growing, waitingApproval, questionKey, updateOf, plainTail } from "./lineShared.ts";
import { Directory } from "./lineDirectory.ts";

export abstract class Following extends Directory {
  protected abstract charge(session: string, pages: readonly Page[]): void;
  protected abstract take(session: string, page: Page, live: boolean): Json[];
  protected abstract lastMessage(session: string): unknown;
  protected abstract tellChange(session: string, history: T_RecordPage): Promise<void>;
  protected resumeChanges(): void {
    for (const id of this.deferredSessions) {
      if (this.closed || this.hidden || this.resuming >= 4) return;
      this.deferredSessions.delete(id);
      if (this.deleted.has(id)) continue;
      this.resuming++;
      this.known(id).owed++;
      void this.changed(id).then(
        () => this.grow(id),
        () => this.settle(id, this.pauseMs),
      ).finally(() => {
        this.resuming--;
        this.resumeChanges();
      });
    }
  }
  /** Reads until nothing is owed. A notice comes once, so what it is about must
   *  not depend on the luck of one answer. */
  protected settle(session: string, first = 0): void {
    const known = this.known(session);
    if (known.settling || known.paid >= known.owed) return;
    known.settling = true;
    void (async () => {
      for (let tries = 0, pause = first; ; pause = Math.min(8000, this.pauseMs * 2 ** tries++)) {
        if (pause > 0) await new Promise((resolve) => setTimeout(resolve, pause));
        if (this.closed || this.sessions.get(session) !== known || known.paid >= known.owed) return;
        await this.changed(session).catch(() => { if (tries === 4) this.broken?.(); });
        if (known.paid >= known.owed) return this.grow(session);
      }
    })().finally(() => {
      known.settling = false;
      // Something new may be owed since the last look.
      if (!this.closed && this.sessions.get(session) === known) this.settle(session);
    }).catch(error => globalThis.reportError(error));
  }
  /** Whether a notice is about something the stream has not brought yet. */
  protected missing(growing: Growing): boolean {
    return growing.covered <= (this.service.noticed.get(growing.session) ?? Infinity);
  }
  /** Gives the stream some time for its next bytes. */
  protected expect(growing: Growing, first = false): void {
    growing.waitingForFirst = first;
    clearTimeout(growing.timer);
    growing.timer = setTimeout(() => {
      if (this.growing !== growing) return;
      this.grewUntil = performance.now() + 6 * this.restMs;
      this.cut();
    }, first && this.service.adaptive ? 15000 : this.quietMs);
  }
  /** Ends the stream. What a notice still waits for is read instead. */
  protected cut(owed:boolean = this.growing?.timer !== undefined): void {
    const growing = this.growing;
    if (growing === undefined) return;
    this.growing = undefined;
    growing.end.abort();
    clearTimeout(growing.timer);
    if (!owed) return;
    this.known(growing.session).owed++;
    this.settle(growing.session);
  }
  select(session: string): void {
    if (this.opening?.session !== session) this.opening = undefined;
    if (this.growing != null && this.growing.session !== session) this.cut();
    // A cached selection may never bootstrap again. open_session names
    // the new reader before the DOM used by looking() has caught up.
    this.grow(session, true);
  }
  /** One conversation at a time comes as a stream, the one that is seen. A
   *  stream that ended by itself is not opened again at once. */
  protected grow(session: string, selected = false): void {
    if (this.closed || !this.grows || !this.openedSessions.has(session) || this.growing?.session === session ||
        (!selected && this.looking() !== session) || performance.now() < this.grewUntil) return;
    this.cut();
    const end = new AbortController();
    const mine: Growing = { session, end, covered: 0 };
    this.growing = mine;
    const generation = this.generation;
    const here = () => this.growing === mine && generation === this.generation;
    const known = this.known(session);
    const finished = known.finished;
    const version = isTruthy(known.record) ? this.service.versions.get(known.record) : undefined;
    if ((version != null && version !== "") && known.record != null) mine.record = known.record;
    void (async () => {
      const heard = () => { if (mine.timer !== undefined && here()) this.expect(mine, mine.waitingForFirst); };
      for await (const line of this.service.follow(session, known.position, finished?.after.position, end.signal, heard, version))
        await this.serial(session, async () => {
          if (here()) await this.#grown(mine, line, finished?.items ?? []);
        });
    })().catch(() => undefined).then(() => {
      if (!here()) return;
      this.grewUntil = performance.now() + this.restMs;
      // A notice may have been left to the stream, or be on its way.
      this.cut(true);
    }).catch(error => globalThis.reportError(error));
  }
  async #grown(mine: Growing, line: T_Followed, before: readonly T_Entry[]): Promise<void> {
    const { session } = mine;
    const known = this.known(session);
    const events = line.page.events.filter((event) => event.position > known.position);
    if (events.length > 0 && events[0]?.position !== known.position + 1) throw new Error("Frames are missing.");
    let history: T_RecordPage | undefined;
    if (line.record?.next === undefined && line.record !== undefined) {
      const record = { ...line.record, items: [...before, ...line.record.items] };
      history = this.recorded(session, record);
      mine.record = record;
    } else if (line.record !== undefined || (line.order !== undefined && known.record !== mine.record))
      // Too long for a line. Or nothing is new for the stream, and the page
      // shows a state from elsewhere, which may be over by now.
      history = mine.record = await this.history(session, false, true);
    const page = { ...line.page, events };
    await this.noticeHistory(session, [page]);
    if (this.deleted.has(session)) return;
    if (events.length > 0) this.take(session, page, true);
    if (known.record != null) {
      const { summary } = known.record;
      const last = summary.last < line.page.last ? line.page.last : summary.last;
      // Without a record in the line this state is still the one of now.
      const same = known.record === mine.record;
      const order = same && line.order !== undefined && line.order > (summary.order ?? 0) ? line.order : summary.order;
      if (last !== summary.last || order !== summary.order) {
        known.record = { ...known.record, summary: { ...summary, last, ...(order === undefined ? {} : { order }) } };
        if (same) mine.record = known.record;
        if (history !== undefined) history = known.record;
      }
    }
    if (history !== undefined) await this.tellChange(session, history);
    if (line.order !== undefined) {
      mine.covered = line.order;
      if (this.growing === mine && ((mine.waitingForFirst === true && !this.service.noticed.has(session)) || !this.missing(mine))) {
        clearTimeout(mine.timer);
        delete mine.timer;
      }
    }
    this.#arrived(session);
  }
  #arrived(session: string): void {
    this.sight.get(session)?.();
  }
  /** The state that has this message, if the stream has brought it or is about
   *  to: the service sends it when it takes the message. */
  protected streamed(session: string, operation: string): Promise<T_RecordPage | undefined> {
    return this.brought(session, (record) => record.items.some((item) => item.prompt === operation));
  }
  protected async brought(session: string, wanted: (record: T_RecordPage) => boolean): Promise<T_RecordPage | undefined> {
    const has = () => {
      const record = this.growing?.session === session ? this.known(session).record : undefined;
      return record !== undefined && wanted(record) ? record : undefined;
    };
    if (this.growing?.session !== session || has() != null) return has();
    await new Promise<void>((resolve) => {
      const done = () => {
        clearTimeout(timer);
        this.sight.delete(session);
        resolve();
      };
      const timer = setTimeout(done, 400);
      this.sight.set(session, () => { if (has() != null) done(); });
    });
    return has();
  }
  /** Whether a person looks at this session, so that it is read first. */
  opened(session: string): boolean {
    return this.openedSessions.has(session);
  }
  /** The list of now, and what is new in the conversations that are open.
   *  `listed` runs once the page has the list. The conversations can take
   *  much longer, and whether the service answers is known without them. */
  async refresh(signal: AbortSignal, listed?: () => void): Promise<void> {
    // A probe can share a refresh. A notice can name a change made after
    // the request left, so it needs a check after the one in progress.
    while (this.refreshing != null) {
      await this.refreshing;
      if (signal.aborted) return;
      if (listed != null) return listed();
    }
    this.refreshing = this.#refresh(signal, listed);
    try {
      await this.refreshing;
    } finally {
      this.refreshing = undefined;
    }
  }
  async #refresh(signal: AbortSignal, listed?: () => void): Promise<void> {
    // Each cursor sees a different instant. Only rows known at the start
    // can be proved missing by this walk. A notice may overtake any part,
    // including the lookup for confirmed deletions.
    const before = new Map(this.actions.rows.map(row => [row.session, row]));
    const [listing] = await Promise.all([this.listing(), this.folders.read()]);
    if (signal.aborted) return;
    const lost = await this.lost([...before.keys()], listing);
    if (signal.aborted) return;
    this.removed(lost);
    // An open conversation can advance while the deletion lookup waits.
    const current = new Map(listing.map(row => [row.session, row]));
    for (const row of this.actions.rows) {
      if (before.get(row.session) !== row && !older(row, current.get(row.session)))
        current.set(row.session, row);
    }
    const rows = [...current.values()].filter(row => !this.deleted.has(row.session)).map(row => this.newest(row));
    this.titles.clear();
    for (const row of rows) this.titles.set(row.session,row.title);
    this.trash.learn(rows);
    this.send?.({ type: "sessions", sessions: rows.map(row => {
      // List omits Steer and Wrap up. Keep the open turn's binding until changed()
      // reads its history below. The service still checks the exact worker and turn.
      const { steer, wrap } = (this.openedSessions.has(row.session) && row.activity === "busy"
        ? this.sessions.get(row.session)?.record?.summary : undefined) ?? {};
      // List tells the worker only of a session that a person can start again,
      // and of one that sleeps. For another one the last detail read stays
      // valid, but an ended worker behind new work is gone.
      const prior = this.actions.row(row.session);
      const woke = prior?.worker?.state === "ended" && (row.last !== prior.last || row.activity === "busy");
      const worker = row.worker ?? (row.again === undefined && !woke ? prior?.worker : undefined);
      return this.meta({ ...row, ...(worker != null ? { worker } : {}), ...(steer != null && row.steer == null ? { steer } : {}),
        ...(wrap != null && row.wrap == null ? { wrap } : {}) });
    }) });
    this.models(rows);
    this.contexts(rows, this.send);
    listed?.();
    for (const row of rows) {
      if (signal.aborted) return;
      if (!this.openedSessions.has(row.session)) continue;
      if (this.hidden && this.growing?.session !== row.session && this.looking() !== row.session) {
        this.deferredSessions.add(row.session);
        continue;
      }
      const known = this.known(row.session);
      // A listing omits detail fields. A live follower already has these
      // and owns catch-up. Keep a deadline when its cursor falls behind.
      if (this.growing?.session === row.session) {
        if (row.last > known.position && this.growing.timer == null) this.expect(this.growing);
        continue;
      }
      if (
        row.last > known.position ||
        unnumbered(row) !== unnumbered(known.record?.summary)
      ) {
        known.owed++;
        await this.changed(row.session);
      }
    }
  }
  async #prior(session: string, from: number, missing: Set<string>, cancel?: AbortSignal) {
    const projection = new Projection();
    // Walking backwards, keep only the newest activity per child until
    // we find the matching request on the other side of the page edge.
    const snapshots = new Map<string, ReadonlySet<string>>();
    let previous: Page | undefined;
    let before = from;
    // The start of a long turn can be far back: each step looks further ahead.
    for (let count = 1; missing.size !== 0; count = Math.min(count * 2, 4)) {
      this.ahead(session, before, count, cancel);
      const page = await this.service.transcript(session, { before }, cancel);
      previous ??= page;
      for (const frame of page.events.toReversed()) {
        const result = shown(session, frame);
        if (result.tag !== "envelope") continue;
        const key = edgeKey(result.envelope);
        if (key !== undefined && missing.delete(key)) {
          projection.keep(result.envelope, result.notice);
          projection.questions.project(result.envelope, frame, snapshots);
        } else if (result.envelope.kind === "update" && missing.size > Number(missing.has("phase"))) {
          projection.questions.project(result.envelope, frame, snapshots);
        }
      }
      before = page.events[0]?.position ?? page.first;
      if (before <= page.first) break;
    }
    return { projection, previous };
  }
  // The reader sizes its controls before trimming long histories. Reuse
  // complete text turns from the boundary read, with no extra request.
  // Stop at any clear, permission, tool or other stateful frame.
  #textTail(session: string, previous: Page): Page | undefined {
    let start = previous.events.length;
    for (let i = start - 1; i >= 0; --i) {
      const frame = previous.events[i];
      if (frame == null) break;
      const result = shown(session, frame);
      if (result.tag !== "envelope" || result.notice !== undefined) break;
      const row = result.envelope;
      if (row.kind === "turn_end") start = i + 1;
      else if (row.kind !== "lifecycle" && updateOf(row) !== "user_message_chunk" &&
        updateOf(row) !== "agent_message_chunk") break;
    }
    if (start === previous.events.length) return;
    return { ...previous, events: previous.events.slice(start) };
  }
  // One cursor hint, never a speculative request. The first read stays
  // small for permission delivery. Once we know the reply consists of
  // tiny text deltas, amortize the round trip on continued scrollback.
  #smallText: { session: string; before: number; limit: number } | undefined;

  // A metadata-only page must not make earlier rows unreachable.
  protected async window(session: string, before?: number, bootstrap = false, cancel?: AbortSignal, cached = false, admitted?: Page): Promise<{pages:Page[];from:Page["first"];reached:boolean;projection:Projection}> {
    const pages: Page[] = [];
    const opening = before === undefined;
    let prefix: Envelope | undefined;
    let budget = 4 * 1024 * 1024;
    for (;;) {
      // A running reply can fill the line with hundreds of KB before a
      // permission question gets a turn. Use two chunks for a new opening.
      // Keep overlap for a saved conversation, but spend half the phone
      // budget on a running answer. Idle openings still negotiate screen160.
      const row = this.known(session).shown;
      const sizeFirst = bootstrap && this.service.adaptive && !this.service.expects(session);
      const busy = row?.activity === "busy" && (row.approvals === 0 || Number.isNaN(row.approvals)) && (row.questions === 0 || Number.isNaN(row.questions));
      const continued = this.#smallText;
      const range = before !== undefined && continued?.session === session && continued.before === before
        ? { before, limit: continued.limit }
        : before !== undefined ? { before }
        : sizeFirst && cached ? { limit: busy ? 16 : 32 }
        : sizeFirst && busy ? { limit: 2 } : {};
      const read = admitted ?? await this.service.transcript(session, range, cancel);
      admitted = undefined;
      // Nothing before a clear is shown again, here as on a page that saw it happen.
      const cleared = read.events.findLastIndex((event) => {
        const result = shown(session, event);
        return result.tag === "envelope" && updateOf(result.envelope) === "context_cleared";
      });
      const page = cleared < 0 ? read : { ...read, events: read.events.slice(cleared) };
      pages.unshift(page);
      const from = page.events[0]?.position ?? page.first;
      const reached = cleared >= 0 || from <= page.first;
      const rows = page.events.flatMap((event) => {
        const result = this.shown(session, event);
        return result.tag === "envelope" ? [result.envelope] : [];
      });
      if (reached) return { pages, from, reached, projection: new Projection() };
      if (this.service.adaptive && rows.length >= 16 &&
          page.events.every(event => event.frame.length <= 512) &&
          rows.every(row => row.kind === "turn_end" || updateOf(row) === "agent_message_chunk" ||
            updateOf(row) === "user_message_chunk")) {
        const long = rows.length >= 64 && rows.every(row => updateOf(row) === "agent_message_chunk");
        this.#smallText = { session, before: from, limit: this.service.weak && !long ? 64 : 128 };
      }
      // A tail can start in the middle of the reply. Its first fragment
      // may already fill the phone, so viewport paging cannot be relied on
      // to fetch the rest. Walk back only across that reply, within budget.
      if (opening && !this.service.adaptive && rows.length > 0 && pages.length < 8) {
        budget -= page.events.reduce((n, event) => n + event.frame.length, 0);
        const head = rows[0];
        if (head?.kind === "update" && updateOf(head) === "agent_message_chunk" && budget > 0) {
          const id = head.update["messageId"];
          if (prefix == null || (prefix.kind === "update" && prefix.update["messageId"] === id &&
            rows.every((row) => row.kind === "update" && updateOf(row) === "agent_message_chunk" &&
              row.update["messageId"] === id))) {
            prefix = head;
            before = from;
            this.ahead(session, before, Math.min(2 ** (pages.length - 1), 4, 8 - pages.length), cancel);
            continue;
          }
        }
      }
      if (rows.length > 0) {
        const missing = priorEdges(rows);
        const phaseOnly = missing.size === 1 && missing.has("phase");
        const { projection, previous } = await this.#prior(session, from, missing, cancel);
        if (bootstrap && phaseOnly && before === undefined && page.events.length === 128 && previous != null) {
          const tail = this.#textTail(session, previous);
          const first = tail?.events[0];
          if (tail != null && first != null && tail.events.length + rows.length > 200)
            return { pages: [tail, ...pages], from: first.position, reached, projection: new Projection() };
        }
        const check = projection.copy();
        if (rows.some((row) => check.keep(row))) return { pages, from, reached, projection };
      }
      before = from;
    }
  }
  // Only a service receipt establishes origin. A prefix is a hint that
  // history may have advanced while the transcript request was in flight.
  protected async noticeHistory(session: string, pages: readonly Page[], asked?: Promise<unknown>): Promise<void> {
    // Nothing but the transcript is left of it.
    if (this.deleted.has(session)) return;
    const known = this.known(session);
    const missing = (): boolean =>
      pages.some((page) =>
        page.events.some(
          (e) =>
            (e.prompt?.startsWith("notice:") === true || e.prompt?.startsWith("agent-") === true) &&
            !known.added.has(e.prompt) &&
            known.record?.items.some((item) => item.prompt === e.prompt) !== true,
        ),
      );
    if (!missing()) return;
    await asked;
    if (missing()) await this.history(session);
  }
  protected shown(session: string, event: Frame): import("./wire.ts").Shown {
    const entry =
      event.prompt === undefined
        ? undefined
        : this.sessions.get(session)?.notices.get(event.prompt);
    const result = shown(
      session,
      event,
      entry === undefined || !isNotice(entry)
        ? undefined
        : { entry, title: this.titles.get(entry.origin?.child ?? "") },
      entry?.from_session !== undefined ||
        (event.prompt !== undefined && this.sessions.get(session)?.added.has(event.prompt) === true),
    );
    if (result.tag === "envelope" && result.envelope.kind === "update" &&
        result.envelope.update["sessionUpdate"] === "available_commands_update") {
      const position = this.known(session).record?.summary.commands;
      // Live frames arrive before changed() refreshes the summary. An older
      // advertised position (including zero) still permits the newer report.
      const update = completionUpdate(result.envelope.update, position !== undefined && event.position >= position);
      return { ...result, envelope: { ...result.envelope, update } };
    }
    if (result.tag === "envelope") this.replies.observe(result.envelope);
    if (result.tag === "envelope" && result.envelope.kind === "update" &&
        result.envelope.update["sessionUpdate"] === "cowboy_subagent") {
      const raw: unknown = JSON.parse(event.frame);
      const frame = record(raw) ? raw["frame"] : undefined;
      if (record(frame) && typeof frame["worker_epoch"] === "string" && typeof frame["runtime_seq"] === "number")
        this.children.remember(session, result.envelope.update, {
          worker: frame["worker_epoch"], sequence: frame["runtime_seq"], position: event.position,
        });
    }
    return result;
  }
  protected probeSide(session: string): void {
    void this.service.questions.probe(session, () => {
      const summary = this.sessions.get(session)?.record?.summary;
      if (summary != null) this.send?.({ type: "session_updated", session: this.meta(summary) });
    }).catch(error => globalThis.reportError(error));
  }
  // Use the page's general notice. A resource wait would incorrectly mark
  // the session as blocked, and a turn error would sound a failure alert.
  protected memoryNotice(known: Known, summary: T_Summary): Json[] {
    if ((summary.memory_notice == null || summary.memory_notice === "")) {
      delete known.memoryNotice;
      return [];
    }
    if (known.memoryNotice === summary.memory_notice) return [];
    known.memoryNotice = summary.memory_notice;
    return [{ type: "error", message: summary.memory_notice }];
  }
  protected draftNotice(known: Known): Json[] {
    const missed = known.drafts.items.filter(item => item.missed_in_trash === true);
    const ids = JSON.stringify(missed.map(item => item.id).sort());
    if (known.missedDrafts === ids) return [];
    known.missedDrafts = ids;
    if (missed.length === 0) return [];
    return [{ type: "error", message: missed.length === 1
      ? "Scheduled draft not sent. Its time passed in Trash. Check Drafts."
      : "Scheduled drafts not sent. Their times passed in Trash. Check Drafts." }];
  }
  async bootstrap(session: string, signal?: AbortSignal, cancel?: AbortSignal, cached = false): Promise<Json | undefined> {
    if (this.deleted.has(session)) return;
    const generation = this.generation;
    const start = performance.now();
    let expired = false;
    const ended = () => { expired = performance.now() - start >= 29_000; };
    signal?.addEventListener("abort", ended, { once: true });
    const early = this.service.expects(session) || !this.greeted;
    return this.serial(session, async () => {
      cancel?.throwIfAborted();
      const debt = this.known(session).owed;
      const opening = this.send != null && cached && this.opening?.session === session ? this.opening.page : undefined;
      if (this.send != null) this.opening = undefined;
      const asked = this.history(session, false, isTruthy(opening), cancel);
      asked.catch(() => undefined);
      if (!this.service.adaptive) this.#earlier(session, cancel);
      // Recheck authorization and position. A new frame, including a
      // clear, needs the ordinary window even if the page had a copy.
      const admitted = opening != null && (await asked).summary.last === opening.last &&
        this.known(session).position === opening.last ? opening : undefined;
      let { pages, reached, projection } = await this.window(session, undefined, true, cancel, cached, admitted);

      const history = await asked;
      // The pending decision may predate the first short read. Match by
      // request, not by the presence of an unrelated permission card.
      const pending = new Set<string>(history.items.flatMap(item => waitingApproval(item)?.request ?? []));
      let inspect = pages;
      while (pending.size > 0 && !reached) {
        for (const part of inspect) for (const event of part.events) {
          const entry = shown(session,event);
          if (entry.tag === "envelope" && entry.envelope.kind === "permission_request")
            pending.delete(await questionKey(entry.envelope.request_id) ?? "");
        }
        const before = inspect[0]?.events[0]?.position;
        if (pending.size === 0 || !isTruthy(before)) break;
        const olderWindow = await this.window(session, before, false, cancel);
        inspect = olderWindow.pages;
        reached = olderWindow.reached;
        projection = olderWindow.projection;
        pages = [...inspect, ...pages];
      }
      await this.noticeHistory(session, pages);
      cancel?.throwIfAborted();
      if (this.deleted.has(session) || generation !== this.generation) return;
      this.known(session).projection = projection;
      this.known(session).searchBudget = { pages: 8, bytes: 4 * 1024 * 1024 };
      this.charge(session, pages);
      const events = pages.flatMap((page) => this.take(session, page, false));
      this.openedSessions.add(session);
      this.probeSide(session);
      const known = this.known(session);
      if ("options" in history.summary && history.summary.last >= known.position)
        known.options = history.summary.options;
      const options = this.lastMessage(session);
      const queue = await this.queue(history, [], true, cancel);
      if (this.deleted.has(session) || generation !== this.generation) return;
      // The list can have shown more while the texts were read.
      const late = older(history.summary, known.shown);
      const row = this.read(history);
      const result = {
        // The window can omit children. Ask for any still active in the
        // browser cache and leave stream reconciliation to the live line.
        ...(this.observeChildren ? {
          subagent_state: {
            session_id: session, epoch: history.summary.worker?.attempt_id ?? session,
            incarnation: null, complete: false, watermark_seq: 0, items: [],
          },
        } : {}),
        messages: [
          { type: "snapshot", session_id: session, events, reached_start: reached },
          ...(options === undefined
            ? []
            : [{ type: "config_options", session_id: session, options }]),
          queue,
          { type: "session_updated", session: row },
          ...this.memoryNotice(known, history.summary),
          ...this.draftNotice(known),
        ],
      };
      // The original page discards the HTTP result after 30 s. Deliver
      // the completed read over its live line before any later changes.
      if (expired && this.service.adaptive && generation === this.generation) {
        for (const message of result.messages) this.send?.(message);
      }
      const tail = pages[0];
      if (this.send == null && cached && this.service.adaptive && signal?.aborted !== true && cancel?.aborted !== true &&
          pages.length === 1 && tail != null && tail.events.length <= 32 && plainTail(session, tail)) {
        this.opening = { session, page: tail };
      }
      queueMicrotask(() => this.grow(session));
      // What was asked for before the watch may miss a change nobody names.
      if ((early || late) && this.grows && this.looking() === session) {
        // The first follow line rechecks the record and sends every frame
        // since the snapshot, even if the watch missed the change.
        this.grow(session);
        if (this.growing?.session === session) {
          this.expect(this.growing, true);
          known.paid = Math.max(known.paid, debt);
        } else known.owed++;
      } else if (early || late) known.owed++;
      else known.paid = Math.max(known.paid, debt);
      if (this.hidden && this.looking() !== session) this.deferredSessions.add(session);
      // connect pays this debt after the watch and list arrive. Paying
      // earlier could consume a change with no live recipient.
      if (this.send != null) queueMicrotask(() => this.settle(session));
      return result;
    }).finally(() => signal?.removeEventListener("abort", ended));
  }
  /** A long turn needs the frames before the newest ones as well. The list says
   *  where these end, so both are asked for at once. A wrong guess is unused. */
  #earlier(session: string, cancel?: AbortSignal): void {
    const last = this.actions.row(session)?.last ?? 0;
    this.ahead(session, last - this.service.tail(session) + 1, 1, cancel);
  }
  /** Older frames never change, and a page holds 128 of them unless they are
   *  large. A guess that does not fit is unused. */
  protected ahead(session: string, before: number, count: number, cancel?: AbortSignal): void {
    if (this.service.adaptive) return;
    for (let i = 0; i < count && before - i * 128 > 1; i++)
      this.service.early("/v1/transcript", { session, limit: 128, before: before - i * 128 }, false, undefined, cancel, "ahead")?.catch(() => undefined);
  }
}
