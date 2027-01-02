import { isNotice } from "./notices.ts";
import type { UploadProgress } from "./uploadProgress.ts";
import { validMark } from "./holds.ts";
import { isTruthy, nonEmpty } from "./truth.ts";
import { waitStep } from "./waitStep.ts";
import { PaidReturns } from "./paid.ts";
import { Presses } from "./pressed.ts";
import { ReplyRanges } from "./documents.ts";
import { ReviewState } from "./reviewState.ts";
import { accountOf, machineName } from "./names.ts";
import { updateMeta } from "./providerUpdate.ts";
import { deliveryAttempt, keptStop, launchAction, startGap, startGapText } from "./reload.ts";
import { Actions, queuedEnd, status } from "./actions.ts";
import { type Placed } from "./called.ts";
import { Checkout } from "./checkout.ts";
import { Commands } from "./commands.ts";
import { LATER } from "./held.ts";
import { QueueLeases } from "./queueLease.ts";
import { queueOffer } from "./queue.ts";
import { Folders } from "./folders.ts";
import { SessionList } from "./sessionList.ts";
import { type Changed } from "./manage.ts";
import { TrashView } from "./trash.ts";
import type { T_Entry, T_GoneItem, T_RecordPage, T_Summary } from "../crates/service/contract.generated.ts";
import { CallChildren, newSession, Service, type Found } from "./service.ts";
import { type Json, type Page, Projection } from "./wire.ts";

import { type Send, NO_DRAFTS, type Known, older, type Growing, queued, unclear, NETWORK_WAIT, waitingReason, type Receipts, Pages } from "./lineShared.ts";

// Managed calls are reached through the parent. Never hide a row whose
// parent has no Calls entry, or which requires a direct person action.
/** A session which an automation began. */
function automationMeta(summary: T_Summary, title: string): Json {
  if (summary.automation === undefined) return {};
  const outcome = summary.approvals + summary.questions > 0 ? "needs_approval"
    : summary.automation_state === "completed" ? "resolved"
    : summary.automation_state === "unknown" ? "escalated"
    : summary.automation_state === "running" || summary.automation_state === "starting" ? "running" : "failed";
  return {
    title: summary.automation + " · " + title,
    trigger: { kind: "automation", source: summary.automation, correlation_key: summary.session, outcome },
  };
}
export function sidebarFacts(summary: T_Summary, parent: T_Summary | undefined): Json {
  const call = summary.call;
  const managed = call !== undefined && parent?.calls === true && parent.session !== summary.session &&
    parent.trashed_ms === undefined && summary.trashed_ms === undefined && summary.queued === 0 &&
    summary.approvals + summary.questions === 0 && call.state !== "needs_person" &&
    call.state !== "unclear" && call.notice !== "dropped" && summary.issue === undefined;

  return {
    ...(managed ? { execution_binding: {
      schema: 1, phase: "managed_child", parent_session_id: parent.session,
      cwd: summary.worktree ?? summary.project ?? "",
    } } : {}),
    ...(isTruthy(summary.background) ? { background_tasks: summary.background } : {}),
    ...(isTruthy(summary.passive) ? { passive_background_tasks: summary.passive } : {}),
    ...(summary.broken === "failed_start" ? { startup_failed: true } : {}),
    ...(summary.updating === undefined ? {} : { provider_update: {
      from: summary.updating.source, to: summary.updating.target,
      automatic: summary.updating.automatic, started_at_ms: summary.updating.since,
    } }),
    ...(summary.watching === undefined ? {} : {
      awaiting: {
        delegations: summary.watching.count,
        oldest_started_at_ms: summary.watching.oldest,
        inputs: summary.watching.inputs ?? 0,
        needs_owner: (summary.watching.inputs ?? 0) > 0,
      },
    }),
  };
}

export abstract class LineState {
  protected abstract placed(summary: T_Summary): Placed;
  abstract expireTasks(session: string): void;
  abstract files(session: string, query: string): Promise<Found>;
  abstract changed(session: string): Promise<void>;
  protected readonly receipts: Receipts | undefined;
  protected readonly service: Service;
  get weak(): boolean { return this.service.weak; }
  get children(): Service["children"] { return this.service.children; }
  protected searching: Promise<Found> | undefined;
  protected wanted: object | undefined;
  protected readonly actions: Actions;
  protected branches = false;
  protected observeChildren = false;
  readonly checkout: Checkout;
  readonly replies: ReplyRanges = new ReplyRanges();
  protected readonly folders: Folders;
  protected reloadEnabled = false;
  protected updates=false;
  protected automatic=false;
  readonly #commands: Commands;
  protected readonly sessions: Map<string, Known> = new Map<string, Known>();
  protected readonly callChildren: CallChildren = new CallChildren();
  protected readonly openedSessions: Set<string> = new Set<string>();
  // The reader may finish before the directory admits this same connection.
  // Keep at most its first small page for the one ensuing bootstrap.
  protected opening: { session: string; page: Page } | undefined;
  protected deletes = false;
  protected library = false;
  protected readonly trash: TrashView;
  protected readonly deleted: Map<string, T_GoneItem> = new Map<string, T_GoneItem>();
  protected readonly pending: Map<string, string> = new Map<string, string>();
  protected leases: QueueLeases | undefined;
  protected steerSource = false;
  protected readonly submissions: Map<string, {
    tail: Promise<boolean>;
    operations: Set<string>;
  }> = new Map<string, {
    tail: Promise<boolean>;
    operations: Set<string>;
  }>();
  protected readonly posted: Set<string> = new Set<string>();
  protected readonly settling: Set<string> = new Set<string>();
  // Joined sessions keep tabs on the page. Seed the old capability flag
  // once, never replay an empty workspace on reconnect or refresh.
  protected readonly reviewReady: Set<string> = new Set<string>();
  protected seedReview(row: T_Summary, send: Send): void {
    if (this.reviewReady.has(row.session)) return;
    this.reviewReady.add(row.session);
    send(this.review.seed(row.session, isTruthy(row.tree) && row.changes !== true));
  }
  protected readonly list: SessionList = new SessionList();
  protected generation = 0;
  protected revision = 0;
  protected choice: unknown;
  protected machineRows: unknown;
  protected machineOffer: Json | undefined;
  refreshMachines: (() => void) | undefined;
  protected readonly titles: Map<string,string> = new Map<string,string>();
  protected readonly locations: Map<string, Json> = new Map<string, Json>();
  protected places: ReadonlyMap<string, string> = new Map();
  protected homes: ReadonlyMap<string, string> = new Map();
  protected version:number = Date.now();
  protected send: Send | undefined;
  readonly settleMs: number;
  readonly sendingMs: number;
  readonly busyMs: number;
  readonly review: ReviewState;
  protected readonly presses: Presses | undefined;
  constructor(
    service: Service,
    receipts?: Receipts,
    settleMs = 1000,
    busyMs = 300,
    review: ReviewState = new ReviewState(),
    sendingMs = 10_000,
    presses?: Presses,
  ) {
    this.presses = presses;
    if (presses != null) service.onHold = (session, operation) => presses.hold(session, operation);
    this.settleMs = settleMs;
    // A lookup tick is not a deadline for worker evidence.
    this.sendingMs = sendingMs;
    this.busyMs = busyMs;
    this.review = review;
    this.receipts = receipts;
    this.trash = new TrashView(
      () => this.receipts ?? (typeof window === "undefined" ? undefined : window.localStorage),
    );
    this.service = service;
    // The watch can be waiting behind this session's serial read. Real
    // incoming bytes also prove liveness, without another network request.
    let heard = performance.now();
    service.progress = () => {
      this.progress?.();
      if (performance.now() - heard < 5000) return;
      heard = performance.now();
      this.send?.({ type: "ping" });
    };
    this.actions = new Actions(service);
    this.checkout = new Checkout(
      service,
      (session) => this.actions.checkout(session),
      (session, query) => this.files(session, query),
    );
    this.folders = new Folders(service, (message) => this.send?.(message));
    this.trash.folders = () => {
      const shelf = this.folders.trashSnapshot();
      // A deleted session leaves its folder with no news of the folder itself.
      return isTruthy(shelf) ? { ...shelf, places: shelf.places.filter((p) => !this.deleted.has(p.session)) } : undefined;
    };
    this.#commands = new Commands(service, (session) => {
      const summary = this.sessions.get(session)?.record?.summary;
      if (summary !== undefined)
        this.send?.({ type: "session_updated", session: this.meta(summary) });
    });
  }
  protected known(session: string): Known {
    const found = this.sessions.get(session);
    if (found !== undefined) return found;
    const fresh: Known = {
      position: 0,
      projection: new Projection(),
      pending: Promise.resolve(),
      control: Promise.resolve(),
      hold: 0,
      savedEdits: new Set(),
      refusedSteers: new Set(),
      notices: new Map(),
      added: new Set(),
      record: undefined,
      owed: 0,
      paid: 0,
      settling: false,
      cleared: 0,
      awaiting: new Map(),
      echoed: new Set(),
      unseen: new Set(),
      drafts: NO_DRAFTS,
      saving: new Map(),
      context: {},
      reported: false,
      options: undefined,
      told: undefined,
    };
    this.sessions.set(session, fresh);
    return fresh;
  }
  // Snapshot, live tail and command confirmations share one cursor per session.
  protected serial<T>(session: string, run: () => Promise<T>): Promise<T> {
    if (!newSession(session)) throw new Error("Invalid new session.");
    const known = this.known(session);
    const result = known.pending.then(run);
    known.pending = result.then(
      () => {},
      () => {},
    );
    return result;
  }
  // A completed socket write is recorded as unknown pending the worker
  // report. Give only a dispatch we actually saw a bounded sending label.
  // Never change the record, the queue, or what an operator can retry.
  #observeDispatch(known: Known, page: T_RecordPage): void {
    const { session } = page.summary;
    const previous = new Set(known.record?.items.filter(item =>
      queued(item) || item.state.tag === "sending").map(item => item.prompt));
    for (const { prompt, state } of page.items) {
      if (state.tag !== "unknown" || state.link !== "/sessions/" + session) {
        known.awaiting.delete(prompt);
        continue;
      }
      if (known.awaiting.get(prompt) === state.attempt_id) continue;
      if (!previous.has(prompt) && known.awaiting.get(prompt) !== "") {
        known.awaiting.delete(prompt);
        continue;
      }
      known.awaiting.set(prompt, state.attempt_id);
      const generation = this.generation;
      setTimeout(() => {
        if (known.awaiting.get(prompt) !== state.attempt_id) return;
        known.awaiting.delete(prompt);
        if (generation === this.generation && this.sessions.get(session) === known && known.record != null)
          this.send?.({ type: "session_updated", session: this.meta(this.actions.row(session) ?? known.record.summary) });
      }, this.sendingMs);
    }
  }
  /** The step, and for a place also who has it. */
  #step(summary: T_Summary, reasons: Set<string>): string | undefined {
    const step = waitStep(summary, reasons);
    return summary.start.tag === "waiting" && step === "Waiting for a free session slot"
      ? step + this.waitText(summary.start.reason).replace(/^Waiting for a free start place/, "") : step;
  }
  protected waitText(reason: string): string {
    const prefix = "Waiting for a free start place. Occupied by ";
    if (!reason.startsWith(prefix)) return reason;
    return prefix + reason.slice(prefix.length).split(", ").map(id => nonEmpty(this.titles.get(id)) ?? id).join(", ");
  }
  /** The messages of a session and what became of them. The answers stay out
   *  unless `replies` asks: the conversation has them. A delivered message never
   *  changes again, so a page of these is read once. */
  protected async history(session: string, replies = false, fresh = false, cancel?: AbortSignal): Promise<T_RecordPage> {
    for (;;) {
      const known = this.known(session);
      const floor = Math.max(known.shown?.order ?? 0, known.record?.summary.order ?? 0);
      const read = await this.#messages(session, replies, fresh, cancel);
      const order = read.summary.order ?? Infinity;
      // Asked for after all that is known here, and still older: the service
      // counts anew, and what was known does not compare with it.
      if (fresh && order < floor) {
        delete known.shown;
        known.record = undefined;
      }
      if (replies) return older(read.summary, known.record?.summary) ? read : this.recorded(session, read);
      const newest = this.recorded(session, read);
      if (!older(newest.summary, known.shown)) return newest;
      // The list has shown a newer state meanwhile.
      fresh = true;
    }
  }
  async #messages(session: string, replies: boolean, fresh: boolean, cancel?: AbortSignal): Promise<T_RecordPage> {
    const before = replies ? undefined : this.known(session).finished;
    let after = before?.after;
    const items: T_Entry[] = [...before?.items ?? []];
    let finished = true;
    let order: T_Summary["order"];
    for (;;) {
      const answer = await this.service.command({
        tag: "history",
        session,
        ...(after === undefined ? {} : { after }),
      }, undefined, !replies, fresh, cancel);
      if (
        answer.tag !== "ok" ||
        answer.response.tag !== "record" ||
        answer.response.summary.session !== session
      )
        throw new Error("Session history is unavailable.");
      const page = answer.response;
      if (after == null && page.next == null) return page;
      items.push(...page.items);
      // The whole is only as new as its oldest page.
      const { order: at } = page.summary;
      order = at === undefined || order === undefined || at < order ? at : order;
      if (page.next === undefined)
        return { ...page, items, summary: order === undefined ? page.summary : { ...page.summary, order } };
      if (page.next.position <= (after?.position ?? 0)) throw new Error("Invalid history cursor.");
      after = page.next;
      finished &&= page.items.every((item) => item.state.tag === "delivered");
      if (finished && !replies) this.known(session).finished = { after, items: [...items] };
    }
  }
  /** The newest record of all. Answers overtake each other on a slow line. */
  protected recorded(session: string, complete: T_RecordPage): T_RecordPage {
    const known = this.known(session);
    if (known.record != null && older(complete.summary, known.record.summary)) return known.record;
    this.#observeDispatch(known, complete);
    known.record = complete;
    for (const steer of complete.items.flatMap((item) => item.steers ?? []))
      if (steer.from_session !== undefined) known.added.add(steer.operation);
    for (const item of complete.items)
      if (isNotice(item) || item.from_session !== undefined) known.notices.set(item.prompt, item);
    return complete;
  }
  // Older Stop commands held the queue independently of Pause drain.
  // Opening a session must never release that hold.
  protected stopHold(session: string): boolean {
    const record = this.sessions.get(session)?.record;
    return this.actions.queueControl && record?.summary.activity === "idle" &&
      Boolean(record.stopped_queue?.prompts.length);
  }
  loginOwner: () => unknown = () => undefined;
  /** The ledger of the page. An answer of another one never gets here. */
  origin?: () => string | undefined;
  protected here(): string | undefined { return (this.origin ?? this.ledger)?.(); }
  /** A row read together with the holds. The page says when it shows them. */
  protected read(history: T_RecordPage): Json {
    const known = this.known(history.summary.session);
    if (known.shown != null && older(history.summary, known.shown)) return this.meta(known.shown);
    known.shown = history.summary;
    return { ...this.meta(history.summary), ...((history.pause_mark != null && history.pause_mark !== "") ? { matrix_hold: history.pause_mark } : {}) };
  }
  /** What a read found is not yet what the person sees. */
  protected seen(session: string, record: T_RecordPage): T_RecordPage {
    if (this.presses == null || (record.pause_mark == null || record.pause_mark === "")) return record;
    const { pause_mark: _hidden, ...shown } = record;
    const seen = this.presses.seen(session);
    return validMark(seen) ? { ...shown, pause_mark: seen } : shown;
  }
  /** Resume lets go of what the person sees. If the page has shown no hold of
   *  this session yet, it shows the present state first and nothing is sent. */
  protected async unseen(session: string, record: T_RecordPage): Promise<Changed | undefined> {
    if ((record.pause_mark == null || record.pause_mark === "") || this.presses == null || isTruthy(this.presses.seen(session))) return;
    await this.changed(session).catch(() => undefined);
    if (!isTruthy(this.presses.seen(session))) return { state: "refused", reason: LATER };
    return { state: "refused", reason: "This is the present state of the session. Check it, then press Resume again." };
  }
  #callAndSteer(summary:T_Summary,call:T_Summary["call"],title:string,needsPerson:boolean,reasons:Set<string>):string|undefined {
    let named:string|undefined;
    if (call !== undefined) {
      named = title + ((call.preset != null && call.preset !== "") ? " · " + call.preset : "");
      if (needsPerson)
        reasons.add(
          call.state === "unclear"
            ? "Call outcome unclear. A person must look."
            : "Call needs a person.",
        );
      if ((call.notice === "owed" || call.notice === "queued") && (call.notice_reason != null && call.notice_reason !== ""))
        reasons.add("Call notice pending. " + call.notice_reason);
      if (call.notice === "dropped") reasons.add("Call notice was not sent.");
    }
    for (const item of this.sessions.get(summary.session)?.record?.items ?? [])
      for (const steer of item.steers ?? []) {
        if (steer.state === "taken") continue;
        if (steer.state === "waiting" || steer.state === "sending") {
          reasons.add("Wait for this Steer to finish before steering again.");
          continue;
        }
        reasons.add(
          "Steer · " +
            (steer.state === "unclear" ? "unknown" : steer.state.replaceAll("_", " ")) +
            (steer.reason !== undefined ? " · " + steer.reason : "") +
            " · " +
            steer.text,
        );
      }
    return named;
  }
  #rowPlace(summary: T_Summary) {
    const { id, name } = this.placed(summary);
    const route = summary.split_place;
    const machine = id ?? route?.runtime;
    const label = route !== undefined && route.runtime === machine && route.files !== machine
      ? machineName(this.choice, route.runtime) + " → " + machineName(this.choice, route.files)
      : name;
    return { id: machine, name: label };
  }
  /** One sentence. The same fact has other words in the issue, the start and each prompt. */
  #startGap(summary: T_Summary, reasons: Set<string>): "failed" | "checking" | undefined {
    const gap = this.reloadEnabled ? startGap(summary) : undefined;
    if (gap !== undefined) {
      reasons.clear();
      reasons.add(startGapText(summary, gap));
    } else if (summary.start.tag === "refused" && launchAction(summary) === "End") {
      // The worker came after that.
      reasons.delete(summary.start.reason);
    }
    return gap;
  }
  #recovery(summary: T_Summary, floor: string | undefined, reasons: Set<string>, reload: boolean): void {
    const stop = keptStop(summary);
    if (stop !== undefined) {
      reasons.delete(floor ?? "");
      reasons.add(stop);
    }
    // The bar of the conversation says what happened and what to do. A wait
    // beside it would take the first message out of the queue, where Send now is.
    if (summary.cut !== undefined && summary.again !== "going") {
      reasons.delete("stopped, waiting for a person to resume");
      if (summary.issue != null && /^The agent crashed(\. Send a message| and the queued messages wait)/.test(summary.issue.reason))
        reasons.delete(summary.issue.reason);
    }
    if (isTruthy(summary.holds?.length) || summary.again === "held")
      reasons.add("Account on hold. Check the account before retrying.");
    // The page adds what to do.
    else if (reload && summary.cut === undefined) reasons.add("The agent stopped");
  }
  protected meta(summary: T_Summary, listing?: ReadonlyMap<string, T_Summary>): Json {
    const prior = this.actions.row(summary.session)?.worker;
    if (prior?.state !== summary.worker?.state || prior?.attempt_id !== summary.worker?.attempt_id) {
      this.refreshMachines?.();
      if (prior?.attempt_id !== summary.worker?.attempt_id && this.activity.delete(summary.session)) {
        if (this.send != null) this.expireTasks(summary.session);
      }
    }
    if (this.send != null) this.seedReview(summary, this.send);
    this.titles.set(summary.session, summary.title);
    const { approvals, questions, context, start } = summary;
    const read = this.sessions.get(summary.session)?.context;
    const usage = read?.usage ?? context;
    const commands = this.#commands.show(summary, this.openedSessions.has(summary.session));
    const call = this.callChildren.observe(summary) ? summary.call : undefined;
    // A worker which has ended rests like one of the old page. Only a message
    // which waits for it, or a dead worker which still holds its place, asks
    // for a person.
    const rests =
      summary.again === "offered" &&
      !isTruthy(summary.holds?.length) &&
      (summary.worker === undefined || summary.worker.state === "ended");
    const reload =
      summary.again === "offered" && !isTruthy(summary.holds?.length) && (!rests || summary.queued > 0);
    const needsPerson = call?.state === "unclear" || call?.state === "needs_person";
    const { id: machine, name: label } = this.#rowPlace(summary);
    const title: string = summary.title.length > 0 ? summary.title : summary.session;
    const known = this.sessions.get(summary.session);
    // An ordinary choice between turns needs no action until a prompt
    // actually waits for it. Keep missing modes and overdue changes visible.
    const confirming = summary.issue?.input_id === "options" &&
      summary.issue.state === "waiting" &&
      summary.issue.reason === "Waiting for the worker to confirm model and effort before the next prompt.";
    const sending = (item: T_Entry) => item.state.tag === "unknown" &&
      known?.awaiting.get(item.prompt) === item.state.attempt_id &&
      (summary.issue == null || confirming) && !isTruthy(summary.holds?.length) && summary.start.tag === "ready" &&
      (summary.worker?.reason == null || summary.worker?.reason === "") && (summary.again == null);
    const reasons = new Set(
      known?.record?.items.flatMap(item => sending(item) ? [] : waitingReason(item)),
    );
    const named=this.#callAndSteer(summary,call,title,needsPerson,reasons);
    // As in the old page, only a prompt waits for the Machine. No notice follows
    // when it has proved its network, so an idle session would keep the text.
    const floor = summary.issue?.input_id === "floor" ? summary.issue.reason : undefined;
    if (summary.issue !== undefined && ((!confirming && floor === undefined) || summary.queued > 0)) {
      const last = this.sessions
        .get(summary.session)
        ?.record?.items.findLast((item) => !queued(item));
      // A choice cannot reach the worker behind a prompt of which nobody knows the end.
      reasons.add(
        summary.issue.input_id === "options" && last !== undefined && unclear(last) && !sending(last)
          ? "The last prompt has an unknown outcome. End and resume the session to go on."
          : summary.issue.reason,
      );
    }
    this.#recovery(summary, floor, reasons, reload);
    const recovery = this.reloadEnabled && launchAction(summary);
    if (recovery === "新建工作目录" || recovery === "重试准备") {
      if (summary.issue != null) reasons.delete(summary.issue.reason);
      reasons.add(recovery === "新建工作目录" ? "无法确认原工作目录是否完整。点“重新加载”可保留原目录并新建工作目录。" :
        summary.issue?.reason.startsWith("The worktree existed already") === true ? "请先在机器上移走并保留原工作目录，再点“重新加载”重试。 " + (summary.issue.reason.split("issue ID. ")[1] ?? "") :
        "工作目录准备失败。点“重新加载”可重试。 " + (summary.issue?.reason.split("issue ID. ")[1] ?? ""));
    } else if (isTruthy(recovery)) reasons.add("Choose Reload to review " + recovery + ".");
    // A start under way is progress. The page says so itself, beside a spinner.
    else if (start.tag !== "ready" && start.tag !== "starting") reasons.add(start.reason ?? "Start unconfirmed.");
    if (summary.worker?.reason !== undefined) reasons.add(summary.worker.reason);
    const gap = this.#startGap(summary, reasons);
    // Only alone is it no warning about the account.
    const network = NETWORK_WAIT.get(floor ?? "");
    const waits = network !== undefined && reasons.delete(floor ?? "");
    const transient = waits && reasons.size === 0;
    if (waits) reasons.add(network);
    const step = this.#step(summary, reasons);
    return {
      ...this.actions.show(summary),
      ...this.service.questions.metadata(summary.session),
      ...(this.folders.detached(summary.session) ? { sidebar_detached: true } : {}),
      ...queueOffer(this.sessions.get(summary.session)?.record),
      ...commands,
      ...this.actions.conversation(summary, commands["next_commands"]),
      id: summary.session,
      ...(isTruthy(this.here()) ? { matrix_ledger: this.here() } : {}),
      provider: summary.provider,
      ...updateMeta(this.updates ? summary.update : undefined,this.automatic && summary.automatic?.enabled===true),
      ...(summary.login_scope === undefined ? {} : {
        provider_account_id: "bound-" + accountOf(this.choice, summary.login_scope), owner_user_id: this.loginOwner(),
      }),
      machine_id: machine ?? "local",
      ...(machine === undefined || label === machine ? {} : { machine_name: label }),
      cwd: summary.worktree ?? summary.project ?? "",
      workspace_name: summary.project ?? summary.provider,
      ...(summary.project === undefined ? {} : { workspace_id: summary.project }),
      ...this.locations.get(summary.session),
      title,
      next_reviewer: summary.review_model ?? known?.record?.summary.review_model,
      ...(call === undefined
        ? summary.call === undefined && summary.parent !== undefined && summary.parent !== summary.session
          ? { parent_session_id: summary.parent, parent_relation: "delegation",
              ...(summary.task === undefined ? {} : { delegation_task_id: summary.task }) }
          : {}
        : {
            parent_session_id: summary.parent,
            parent_relation: "spawned",
            next_title: named,
          }),
      created_at_ms: summary.created_ms,
      ...(summary.muted === true ? { next_muted: true } : {}),
      ...(summary.paused === true || this.stopHold(summary.session) ? { paused: true } : {}),
      ...this.trash.show(summary, title),
      status: rests && summary.cut === undefined && summary.updating === undefined && summary.broken === undefined ? "exited" : status(summary),
      origin: "web",
      ...sidebarFacts(summary, summary.parent === undefined ? undefined :
        listing === undefined ? this.actions.row(summary.parent) : listing.get(summary.parent)),
      ...automationMeta(summary, title),
      ...(needsPerson
        ? { attention: { approvals, questions, other: 1 } }
        : approvals + questions === 0
          ? {}
          : { attention: { approvals, questions } }),
      ...(summary.cut !== undefined && reasons.size === 0 ? {} : queuedEnd(summary) || summary.issue?.input_id?.startsWith("worker:check:") === true ? { next_delivery_check: true }
        : (reload || gap !== undefined || isTruthy(recovery) || isTruthy(deliveryAttempt(summary))) && !isTruthy(summary.holds?.length) ? { resource_wait_action: "reload" } : {}),
      ...(gap !== undefined ? { next_start: gap } : (step != null && step !== "") ? { next_wait_step: step } : {}),
      ...(transient || ((step != null && step !== "") && reasons.size > 0) ? { resource_wait_kind: "transient" } : {}),
      ...(reasons.size === 0 ? {} : { resource_wait: [...new Set([...reasons].map(reason => this.waitText(reason)))].join(isTruthy(deliveryAttempt(summary)) ? " · " : "\n") }),
      ...(usage === undefined
        ? {}
        : {
            context_used: context?.used ?? usage["used"],
            context_size: context?.size ?? usage["size"],
          }),
      ...(usage === undefined || (context?.observed_at_ms === undefined && read?.usage === undefined && read?.compacted === undefined)
        ? {}
        : {
            usage: {
              raw: null,
              observed_at_ms: 0,
              ...usage,
              ...(read?.compacted === undefined ? {} : { compacted_at_ms: read.compacted }),
            },
          }),
    };
  }
  /** Where the pages of the list began last time. */
  listPages: Pages = new Pages();
  protected prefetched = false;
  paid?: PaidReturns;
  stopMissing?: () => void;
  readable?: () => void;
  /** Whether the list has to be read once more behind a line that is up. */
  behind = false;
  // The activity reader resolves a Machine through service_projects. An
  // available worker alone cannot establish that binding or ownership.
  protected readonly activity: Map<string, { attempt: string; delay: number; until: number; pending: boolean }> = new Map<string, { attempt: string; delay: number; until: number; pending: boolean }>();
  protected readonly taskTimers: Map<string, ReturnType<typeof setTimeout>> = new Map<string, ReturnType<typeof setTimeout>>();
  progress?: () => void;
  protected closed = false;
  protected hidden = false;
  protected readonly deferredSessions: Set<string> = new Set<string>();
  // Bound the return burst even across repeated hide/show transitions.
  protected resuming = 0;
  /** The first of the growing pauses after a failed read, how long a stream may
   *  be silent after a notice, and how long none is opened after its end. */
  pauseMs = 500;
  quietMs = 4000;
  restMs = 5000;
  /** Called when reads fail again and again: the line may be a bad one. */
  broken: (() => void) | undefined;
  /** The conversation a person looks at, and whether the service sends it. */
  looking: () => string | undefined = () => undefined;
  grows = false;
  protected growing: Growing | undefined;
  protected grewUntil = 0;
  /** Who waits for the stream to bring a state. */
  protected readonly sight: Map<string, () => void> = new Map<string, () => void>();
  protected refreshing: Promise<void> | undefined;
  /** The answer of the last question for older frames. A page that gave up
   *  waiting asks the same again and finds it. */
  protected back: { readonly session: string; readonly before: number; readonly answer: Promise<Json> } | undefined;
  protected backwards: { session: string; before: number; pages: number } | undefined;
  /** The message a person wants to go to. Only the page knows where its part
   *  of the conversation begins: it may have kept more than this line has seen.
   *  Its next question for older messages is answered as far back as this one. */
  protected goal: { readonly session: string; readonly position: number; readonly signal: AbortSignal;
    tries: number; readonly reached: () => void; readonly failed: () => void } | undefined;
  ledger?: () => string | undefined;
  keepPrevious?: (mark:string,prompt:Record<string,unknown>,content:unknown)=>Promise<void>;
  waitForSelection?: (session: string, operation: string) => Promise<void> | undefined;
  recover?: (session: string, operation: string, reason: string, valid: () => boolean) => void;
  navigation?: () => Promise<void> | undefined;
  steerOnly?: (session: string, operation: string, text: unknown) => boolean;
  canSubmit?: (session: string, operation?: string) => boolean;
  // Page-local only. A receipt confirms one attachment, never the prompt.
  protected readonly uploads: Map<string, UploadProgress> = new Map();
}
