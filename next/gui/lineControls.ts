import { isNotice } from "./notices.ts";
import { isTruthy } from "./truth.ts";
import { mayRepeat } from "./resend.ts";
import { follows } from "./holds.ts";
import { ANSWER_LIMIT } from "./questions.ts";
import { updateProvider } from "./providerUpdate.ts";
import { delivery } from "./delivery.ts";
import { deliveryAttempt, endDelivery, gone, keptStop, launchAction, recoverLaunch, reload } from "./reload.ts";
import { queuedEnd, type Outcome } from "./actions.ts";
import { configRevert } from "./configRevert.ts";
import { array, decodeDeliveryTarget, record, Refusal, type T_Entry } from "../crates/service/contract.generated.ts";
import { LATER } from "./held.ts";
import { pageEdit, queueFrame, sameParts } from "./pageQueue.ts";
import { editQueue, type Edit, type Edited } from "./queue.ts";
import { arranges } from "./folders.ts";
import { listMessage } from "./sessionList.ts";
import { change, type Change, type Changed } from "./manage.ts";
import { acknowledged, newSession, TRASHED } from "./service.ts";
import { type Json } from "./wire.ts";

import { WRONG_TARGET, type Known, waitingApproval, questionKey, BUSY, chosen, active, kept } from "./lineShared.ts";
import { Conversation } from "./lineConversation.ts";

export abstract class Controls extends Conversation {
  protected abstract saveDraft(session: string, message: Json): Promise<void>;
  protected abstract activateAll(session: string): Promise<void>;
  protected abstract pageQueue(session: string, message: Json): Promise<void>;
  protected abstract timeDraft(session: string, message: Json): Promise<void>;
  protected abstract enqueue(session: string, message: Json, confirmedReview?: () => void): Promise<void>;
  protected abstract act(session: string, request: Json): Promise<void>;
  async receive(message: Json): Promise<void> {
    const session = message["session_id"];
    if (message["type"] === "connection_probe") {
      this.send?.(message);
      return;
    }
    const ids = message["folder_ids"];
    if ((message["type"] === "trash_items" || message["type"] === "restore_items") &&
        array(ids) && ids.length === 1 && typeof ids[0] === "string" &&
        array(message["session_ids"]) && message["session_ids"].length === 0) {
      const result = await this.folders.trash(ids[0], message["type"] === "restore_items");
      if (!result.ok) this.send?.({ type: "error", message: await result.text() });
      await this.refresh(new AbortController().signal);
      return;
    }
    if (listMessage(message))
      return this.list.receive(message, (id) => this.actions.row(id) !== undefined,
        (id, wish, operation) => this.manage(id, wish, operation), (m) => this.send?.(m));
    const state = message["state"];
    if (message["type"] === "sync" && typeof state === "string" && state.startsWith("mobile-review:")) {
      if (!this.reviewReady.has(state.slice(14))) return;
      const patch = this.review.apply(message);
      if (patch != null) this.send?.(patch);
      return;
    }
    if (arranges(message)) return this.folders.receive(message);
    if (typeof session !== "string" || !newSession(session)) return;
    try {
      await this.#receive(session, message);
    } catch {
      this.error(session, "Unconfirmed. Check the conversation first.");
    }
  }
  async #receive(session: string, message: Json): Promise<void> {
    if (queueFrame(message["type"])) return this.pageQueue(session, message);
    switch (message["type"]) {
      case "btw_cancel":
        return this.service.questions.cancel(session, message);
      case "btw_discard":
        return this.service.questions.discard(session, message["conversation_id"]);
      case "btw_ask":
        return this.service.questions.ask(session, message, (event) => this.send?.(event));
      case "cancel_subagent":
        return this.children.stop(session, message["subagent_session_id"]);
      case "submit":
        return this.enqueue(session, message);
      case "schedule_draft":
      case "unschedule_draft":
        if (!this.actions.scheduleDraft) return this.error(session, LATER);
        return this.timeDraft(session, message);
      case "reorder_drafts": {
        if (!this.actions.draftOrder) return this.error(session, LATER);
        const { drafts, record } = this.known(session);
        const { changes: expected, items } = drafts;
        const order = message["order"];
        // Kept prompts are projected above drafts and have no editable draft row.
        const fixed = record?.items.filter(kept).map(item => item.prompt) ?? [];
        const ids = new Set<string>(items.map(item => item.id));
        const valid = array(order) && order.length === fixed.length + items.length &&
          fixed.every((id, i) => order[i] === id) && items.length > 1 &&
          order.slice(fixed.length).every(id => typeof id === "string" && ids.delete(id));
        return this.serial(session, async () => {
          const result = valid
            ? await this.service.reorderDrafts({session, expected, order: order.slice(fixed.length)})
            : "changed";
          const patch = await this.queue(await this.history(session), []);
          const saved = this.known(session).drafts.items;
          if (result === "changed" && !(valid && saved.length === items.length &&
              saved.every((d,i) => order[fixed.length+i] === d.id)))
            this.error(session, "Check the current draft order. Nothing was changed.");
          if (result === "trashed") this.error(session, TRASHED);
          if (result === "unknown") this.error(session, "Draft order unconfirmed. Check the list before moving again.");
          this.send?.(patch);
        });
      }
      case "activate_all_drafts":
        return this.activateAll(session);
      case "move_draft": {
        const to = message["to_session"];
        if (!this.actions.moveDraft || typeof to !== "string" || !newSession(to))
          return this.error(session, LATER);
        const item = this.known(session).drafts.items.find((d) => d.id === message["id"]);
        if (item == null) return this.error(session, "Check the original draft before moving it.");
        const draft = { id: item.id, revision: item.revision };
        const moved = await this.service.moveDraft({
          session, to_session: to, draft, operation: "c-" + crypto.randomUUID(),
        }).catch(() => false);
        await Promise.all([this.changed(session), this.changed(to)]);
        if (moved === "trashed") this.error(session, "One of these sessions is in Trash. Restore it to move the draft.");
        else if (!moved) this.error(session, "Move unconfirmed. Check both sessions’ drafts.");
        return;
      }
      case "edit_draft":
      case "add_draft":
        // The page keeps a text of unknown delivery with its reason. It is no draft.
        if (this.actions.drafts && message["kept_reason"] === undefined)
          return this.saveDraft(session, message);
        return this.error(session, LATER);
      default: return this.#handleControl(session,message);
    }
  }
  async #handleControl(session:string,message:Json):Promise<void> {
    switch(message["type"]) {
      case "set_config_option": {
        const reason = await this.actions.set(session, message);
        if (reason !== undefined) this.error(session, reason);
        return;
      }
      case "permission": {
        const key = await questionKey(message["request_id"]);
        const named = (items: readonly T_Entry[] | undefined) =>
          items?.filter((entry) => waitingApproval(entry)?.request === key);
        let matches = named(this.known(session).record?.items);
        // A child is answered from its parent before anybody opened it.
        if (matches?.length !== 1)
          matches = named((await this.history(session).catch(() => undefined))?.items);
        const item = matches?.length === 1 ? matches[0] : undefined;
        const question = item === undefined ? undefined : waitingApproval(item);
        // The ID alone can name a later question of a new worker. The place
        // of the one on the screen goes with the answer.
        const seq = message["seq"];
        const position = typeof seq === "number" && Number.isSafeInteger(seq) && seq > 0 ? seq : undefined;
        if (this.actions.answerPosition && position === undefined)
          return this.error(session, "Read this question again before you answer it. Nothing was sent.");
        const choice =
          question === undefined ? undefined : chosen(question.options, message["option_id"]);
        if (question === undefined || choice === undefined)
          return this.error(session, "No single open question matches this choice.");
        if (choice.answer !== undefined && Array.from(choice.answer).length > ANSWER_LIMIT)
          return this.error(session, "This answer is too long. Nothing was sent.");
        await this.act(session, {
          tag: "approve",
          operation: `c-${crypto.randomUUID()}`,
          session,
          epoch: question.epoch,
          sequence: question.sequence,
          request: question.request,
          ...choice,
          ...(this.actions.answerPosition && position !== undefined ? { position } : {}),
        });
        return;
      }
      // Like the old socket, ResumeTurn is inert. Only explicit Resume
      // (set_paused) can lift a hold. CancelSubmitted never stops a turn.
      case "resume_turn":
        return;
      case "cancel_submitted": {
        const cmid = message["cmid"];
        if (typeof cmid !== "string" || cmid === "") return;
        const history = this.known(session).record ?? await this.history(session);
        if (history.items.some((item) => item.prompt === cmid && isNotice(item))) return;
        const edit = await pageEdit({ type: "remove_queued", id: cmid }, history, [], this.actions);
        if (edit?.kind !== "withdraw") return;
        const result = await editQueue(this.service, session, history, edit);
        if (result.state === "unclear") this.error(session, "Queue change unconfirmed. Check before acting again.");
        await this.changed(session);
        return;
      }
      case "cancel": {
        this.known(session).hold++;
        // An older page may still show an idle snapshot. Keep an explicit
        // running target pinned, even if the worker has since moved on.
        const cached = this.known(session).record;
        const record = cached?.items.some(active) === true
          ? cached
          : await this.history(session).catch(() => undefined);
        if (record === undefined)
          return this.error(session, "Could not read the session. Nothing was stopped.");
        const running = record.items.filter(active);
        const item = running.length === 1 ? running[0] : undefined;
        if (item === undefined) return this.error(session, "Nothing is running.");
        await this.act(session, {
          tag: "stop",
          turn_only: true,
          operation: `c-${crypto.randomUUID()}`,
          session,
          prompt: item.prompt,
        });
        const kept = keptStop(this.actions.row(session));
        if (kept !== undefined) this.error(session, kept);
        return;
      }
      case "set_paused": {
        const paused = message["paused"];
        if (!this.actions.queueControl || typeof paused !== "boolean")
          return this.error(session, "Queue control is unavailable.");
        const { reason } = await this.edit(session, { kind: "pause", paused });
        if (reason !== undefined) this.error(session, reason);
        return;
      }
      case "reset_session": {
        const { reason } = await this.manage(session, { kind: "clear_conversation" });
        if (reason !== undefined) this.error(session, reason.replace(/^not accepted: /, ""));
        return;
      }
      case "open_session":
        return;
      default:
        // Never silent: what the service cannot do yet is said, not swallowed.
        return this.error(session, LATER);
    }
  }
  async steer(session: string, prompt: string, text: string, operation: string): Promise<Outcome> {
    try {
      return await this.actions.steer(
        session,
        prompt,
        text,
        operation,
        this.receipts ?? window.localStorage,
        this.canSubmit,
      );
    } catch {
      return { state: "unclear", reason: "Could not confirm Steer. Keep the text." };
    }
  }
  /** An undelivered prompt of the history, shown among the drafts but not saved as one. */
  undelivered(session: string, id: string): boolean {
    const { drafts, record } = this.known(session);
    return !drafts.items.some(d => d.id === id) && record?.items.some(item => item.prompt === id && kept(item)) === true;
  }
  /** Reads the queue again whatever the answer was: it shows what is true. */
  // Undo can arrive after a reload, before this session has been opened.
  async undoCopy(session: string, id: string, body: unknown): Promise<Response> {
    const kept = () => Response.json({ error: "This draft was edited, scheduled, sent or removed; it has been kept" }, {status:409});
    if (!newSession(session) || !this.actions.drafts || !record(body) || !array(body["content"])) return kept();
    const known = this.known(session);
    if (!known.drafts.items.some(d => d.id === id))
      await this.drafts((await this.history(session)).summary);
    const draft = known.drafts.items.find(d => d.id === id);
    if (draft == null || draft.schedule != null || draft.text !== body["text"] || !(await sameParts(body, draft.content))) return kept();
    const result = await this.edit(session, {kind:"drop_draft", draft:{id:draft.id, revision:draft.revision}});
    if (result.state === "unclear") return new Response(result.reason, {status:503});
    return result.state === "done" ? new Response(null, {status:204}) : kept();
  }
  async edit(session: string, edit: Edit): Promise<Edited> {
    if (!newSession(session)) return { state: "refused", reason: "Not a new session." };
    const known = this.known(session);
    if (edit.kind === "pause") {
      if (!edit.paused) return this.#resumeQueue(session);
      known.hold++;
    }
    if ((edit.kind === "send_draft" || edit.kind === "send_now") && this.canSubmit?.(session) === false)
      return { state: "refused", reason: WRONG_TARGET };
    const before = known.record?.pause_mark;
    const run = () => editQueue(this.service, session, isTruthy(known.record) ? this.seen(session, known.record) : undefined, edit, known.drafts.items);
    const result = await (edit.kind === "pause" && (known.record?.pause_mark == null || known.record?.pause_mark === "") ? this.#control(known, run) : run());
    // "Send & pause" waits ten seconds for this mark, then keeps the text.
    // The answer proves the pause at that time. A slow read of the session
    // must not cost the text, but a read which already came knows better.
    const row = this.actions.row(session);
    if (edit.kind === "pause" && edit.paused && result.state === "done" && row != null && (before != null && before !== "") && known.record?.pause_mark === before)
      this.send?.({ type: "session_updated", session: this.meta({ ...row, paused: true }) });
    await this.changed(session).catch(() => undefined);
    return result;
  }
  /** Reads the session again whatever the answer was: it shows what is true. */
  async delivery(session: string, path: string, operation: string | undefined, req: Request): Promise<Response> {
    const known = this.known(session);
    // A watch update can still be reading the transcript. The first history
    // page already knows the exact target. Never retarget a captured choice,
    // publish a stale reply over a newer row, or touch the queue cursor here.
    const shown = this.actions.row(session);
    if (path === "delivery-options" && shown?.activity === "busy" &&
        (shown.provider === "codex" || shown.provider === "antigravity") &&
        shown.steer?.target == null && this.openedSessions.has(session) &&
        !isTruthy(shown.holds?.length) && shown.issue == null && !req.signal.aborted) {
      const generation = this.generation;
      const answer = await this.service.command({tag:"history",session}).catch(() => undefined);
      const latest = answer?.tag === "ok" && answer.response.tag === "record" ? answer.response.summary : undefined;
      const live = latest?.steer?.target ?? latest?.wrap;
      if (latest?.session === session && latest.activity === "busy" && live != null &&
          latest.provider === shown.provider && !isTruthy(latest.holds?.length) && latest.issue == null && latest.last >= shown.last &&
          (shown.wrap == null || (shown.wrap.worker_epoch === live.worker_epoch && shown.wrap.turn_id === live.turn_id)) &&
          !req.signal.aborted && generation === this.generation && this.actions.row(session) === shown)
        this.send?.({type:"session_updated",session:this.meta({...shown,...(latest.steer == null ? {} : {steer:latest.steer}),...(latest.wrap == null ? {} : {wrap:latest.wrap})})});
    }
    return delivery(this.service, this.actions.row(session), path, operation, req, this.posted, this.receipts,
      this.steerSource ? { history: known.record, drafts: known.drafts.items } : undefined,
      known.record?.queue?.editing, this.actions.deliveryPolicy, this.canSubmit, known.refusedSteers, this.actions.wrapWaiting);
  }
  /** A queued text goes first, and the agent is asked to come to an end for it. */
  async wrapUp(session: string, prompt: string, asked: unknown): Promise<Response> {
    const refuse = (reason: string, status = 409) => new Response(reason, { status });
    const wrap = record(asked) ? decodeDeliveryTarget(asked["target"]) : undefined;
    if (!this.actions.wrapWaiting || !record(asked) || wrap === undefined || wrap instanceof Refusal) return refuse(LATER);
    const history = this.known(session).record ?? await this.history(session);
    const { queue, items } = history;
    if (queue?.prompts.some(id => id === prompt) !== true) return refuse("queued message no longer exists", 404);
    if (items.some(item => item.prompt === prompt && (item.origin !== undefined || item.from_session !== undefined)))
      return refuse("Only your own messages can request wrap-up");
    const { editing } = queue;
    if (editing != null && (editing.id !== prompt || editing.token !== asked["editing_token"]))
      return refuse("Finish editing queued message first");
    const result = await this.edit(session, { kind: "send_now", prompt, wrap });
    if (result.state !== "done") return refuse(result.reason ?? LATER, result.state === "refused" ? 409 : 503);
    // The service asks only while this text is first and that turn runs.
    const after = this.known(session).record;
    const now = after?.summary.wrap;
    const hinted = after?.queue?.prompts[0] === prompt && now?.worker_epoch === wrap.worker_epoch && now.turn_id === wrap.turn_id;
    return Response.json({ status: "queued", delivery: "wrap_up", hinted }, { status: 202 });
  }
  revert(session: string, method: string): Promise<Response> {
    return configRevert(this.actions, session, method);
  }
  async reload(session: string, method: string, confirm: boolean, req?:Request): Promise<Response> {
    const row = this.actions.row(session);
    if (row == null) return new Response(LATER, { status: 409 });
    if (method === "POST" && row.issue != null && (queuedEnd(row) || row.issue.input_id.startsWith("worker:check:")) && (req == null || (new URL(req.url).search) === ""))
      return new Response(row.issue.reason, { status: 409 });
    // A returned worker can already be marked busy. The old page
    // confirms an active Reload then, but no turn may be stopped here.
    const returned = launchAction(row) === "End again";
    if (method === "POST" && this.reloadEnabled && gone(row) &&
        (req == null || ["", "?confirm_active_turn=true"].includes(new URL(req.url).search)))
      return this.#reloadGone(session, confirm);
    if (method === "POST" && ((!confirm && (req == null || (new URL(req.url).search) === "")) ||
        (returned && confirm && (req == null || new URL(req.url).search === "?confirm_active_turn=true")))) {
      if (returned && !this.reloadEnabled) return new Response(LATER, { status: 409 });
      const resume = async () => {
        const result = await this.manage(session, { kind: "resume" });
        return result.state === "done" ? new Response(null, { status: 202 })
          : new Response(result.reason, { status: result.state === "refused" ? 409 : 503 });
      };
      if (this.reloadEnabled && isTruthy(launchAction(row))) {
        const answer = await recoverLaunch(this.service, row, () => this.history(session),
          resume, req?.signal ?? new AbortController().signal)
          .catch(() => new Response("Cannot confirm worker state.", { status: 503 }));
        await this.changed(session).catch(() => undefined);
        return answer;
      }
      if (row.again === "going" && row.issue !== undefined) return new Response(row.issue.reason, { status: 409 });
      if (row.trashed_ms !== undefined || isTruthy(row.holds?.length) || row.again === "held" ||
          row.again === "going" || row.start.tag === "unknown")
        return new Response("Check the session and account before retrying.", { status: 409 });
      const attempt = deliveryAttempt(row);
      if ((attempt != null && attempt !== "")) {
        const answer = await endDelivery(this.service, session, attempt, () => this.history(session))
          .catch(() => new Response("Cannot confirm worker state.", { status: 503 }));
        // End may still be queued behind background work. Show the service's
        // current reason even if the change notification was lost.
        if (answer.ok) await this.changed(session).catch(() => undefined);
        return answer;
      }
      if (row.issue?.input_id?.startsWith("worker:missing:") === true || row.worker?.state === "ending" ||
          row.worker?.state === "unknown")
        return new Response(row.issue?.reason ?? "Worker exit is unconfirmed. Check the conversation.", { status: 409 });
      if (row.start.tag === "refused" || row.again === "offered") {
        return resume();
      }
    }
    if (!this.reloadEnabled) return new Response(LATER, { status: 409 });
    const plan=this.updates ? this.actions.row(session)?.update : undefined;
    const policy=this.automatic ? this.actions.row(session)?.automatic : undefined;
    const automatic_updates=policy?.enabled;
    if(req != null && (method==="PUT" || new URL(req.url).searchParams.has("upgrade_provider"))) {
      const answer=await updateProvider(this.service,session,req,plan,policy);
      if(answer.ok) await this.changed(session).catch(()=>undefined);
      return answer;
    }
    if (method==="GET" && plan != null) return Response.json({automatic_updates,current_version:plan.current,upgrade_available:true,target_version:plan.version,target_digest:plan.target});
    if (method === "GET") return Response.json({ automatic_updates, current_version: "", upgrade_available: false });
    const running = this.known(session).record?.items.filter(active);
    const prompt = running?.length === 1 ? running[0]?.prompt : undefined;
    const run = () => reload(this.service, session, confirm, prompt, () => this.history(session),
      isTruthy(known.record) ? this.seen(session, known.record).pause_mark : undefined);
    const known = this.known(session);
    if (confirm) known.hold++;
    return (confirm && (known.record?.pause_mark == null || known.record?.pause_mark === "") ? this.#control(known, run) : run())
      .catch(() => new Response("Cannot confirm reload.", { status: 503 }));
  }
  /** Its turn cannot be stopped any more. Stop is kept in case the worker
   *  still reports. Both wishes are stored, so nothing here waits for it. */
  async #reloadGone(session: string, confirm: boolean): Promise<Response> {
    const running = (await this.history(session)).items.filter(active);
    const prompt = running.length === 1 ? running[0]?.prompt : undefined;
    if (prompt !== undefined) {
      if (!confirm) return new Response("session has an active turn; confirm reload to stop it before retrying", { status: 409 });
      const operation = "c-" + crypto.randomUUID();
      const stopped = await this.service.command({ tag: "stop", turn_only: true, session, operation, prompt });
      if (!acknowledged(stopped, "accepted", session, operation))
        return new Response("Stop was not confirmed. Check the conversation before reloading.", { status: 409 });
    }
    const result = await this.manage(session, { kind: "resume" });
    return result.state === "done" ? new Response(null, { status: 202 })
      : new Response(result.reason, { status: result.state === "refused" ? 409 : 503 });
  }
  async folderOnly(id: string, undo: boolean, receipt?: string): Promise<Response> {
    return this.folders.trash(id, undo, true, receipt, this.loginOwner());
  }
  async detach(session: string, body: unknown): Promise<Response> {
    const response = await this.folders.detach(session, body);
    if (response.ok) await this.changed(session).catch(() => undefined);
    return response;
  }
  // On an older service order holds after a Resume on the wire. Never hold this
  // place during the retry delay or the read that decides whether to retry.
  #control<T>(known: Known, run: () => Promise<T>): Promise<T> {
    const result = known.control.then(run);
    known.control = result.then(() => {}, () => {});
    return result;
  }
  // A final worker report may still be ahead of Resume. Only a definite
  // pre-admission refusal permits another attempt, under the original ID.
  async #resumeQueue(session: string): Promise<Changed> {
    const generation = this.generation;
    const known = this.known(session);
    const hold = known.hold;
    const superseded = () => generation !== this.generation || hold !== known.hold;
    // The list can show a hold before history identifies which command releases it.
    const found = known.record ?? await this.history(session).catch(() => undefined);
    if (found == null || generation !== this.generation) return { state: "refused", reason: LATER };
    const first = await this.unseen(session, found);
    if (first != null) return first;
    const original = this.seen(session, found);
    const local = !isTruthy(this.ledger?.()) && (original.pause_mark != null && original.pause_mark !== "") ? await this.service.held(session) : undefined;
    const own = (original.pause_mark != null && original.pause_mark !== "") && follows(local,original.pause_mark) ? local : undefined;
    const stopped = this.stopHold(session) || isTruthy(own?.stop);
    const mark = own?.mark ?? original.pause_mark;
    const operation = "c-" + crypto.randomUUID();
    const resume = async () => {
      const run = async (): Promise<Changed> => {
        if (superseded()) return { state: "refused" };
        return stopped
          ? change(this.service, session, { kind: "resume", ...((mark != null && mark !== "") ? {pause_mark: mark} : {}) }, operation)
          : editQueue(this.service, session, own != null ? {...original,pause_mark:own.mark} : original, { kind: "pause", paused: false }, known.drafts.items, operation);
      };
      const result = await ((mark != null && mark !== "") ? run() : this.#control(known, run));
      if (!superseded() && result.state==="done" && (mark != null && mark !== "")) known.resumed={mark, hold};
      if (!superseded()) await this.changed(session).catch(() => undefined);
      return result;
    };
    let result = await resume();
    const repeat = mayRepeat("/v1/commands", {tag:"resume"}, {source:original.summary.provider});
    for (let i = 0; repeat && !isTruthy(this.ledger?.()) && i < 10 && result.state === "refused" && result.reason === BUSY; i++) {
      if (superseded()) break;
      await new Promise(resolve => setTimeout(resolve, this.busyMs));
      if (superseded()) break;
      const current = await this.history(session).catch(() => undefined);
      if (current != null && !superseded() && current.pause_mark !== mark) {
        await this.changed(session).catch(() => undefined);
        return {state:"refused", reason:"The queue was paused again. Check the queue before pressing Resume."};
      }
      if (current == null || superseded() || this.stopHold(session) !== stopped ||
          current.summary.paused !== original.summary.paused ||
          (!stopped && (original.summary.paused !== true || current.summary.paused !== true ||
            JSON.stringify(current.queue?.prompts) !== JSON.stringify(original.queue?.prompts))) ||
          current.summary.last !== original.summary.last ||
          current.summary.worker?.attempt_id !== original.summary.worker?.attempt_id ||
          JSON.stringify(current.stopped_queue) !== JSON.stringify(original.stopped_queue)) break;
      result = await resume();
    }
    if (result.reason !== BUSY) return result;
    return superseded() ? { state: "refused" } : { state: "refused", reason: "The session is busy. Press Resume again." };
  }
  async manage(session: string, wish: Change, operation?: string): Promise<Changed> {
    if (!newSession(session)) return { state: "refused", reason: "Not a new session." };
    let move = wish.kind === "restore" ? this.trash.restores(session) : wish;
    if (typeof move === "string") return { state: "refused", reason: move };
    const known = wish.kind === "trash" ? this.trash.before(session) : undefined;
    if (move.kind === "resume") {
      const found = this.known(session).record ?? await this.history(session).catch(() => undefined);
      if (found == null) return {state:"refused", reason:LATER};
      const first = await this.unseen(session, found);
      if (first != null) return first;
      const page = this.seen(session, found);
      if ((page.pause_mark != null && page.pause_mark !== "")) {
        const local = isTruthy(this.ledger?.()) ? undefined : await this.service.held(session);
        move = { ...move, pause_mark: local != null && follows(local,page.pause_mark) ? local.mark : page.pause_mark };
      }
    }
    // The page's list shows at once what its own person takes back.
    const back = (wanted: boolean) => typeof window === "undefined" ||
      window.dispatchEvent(new CustomEvent("matrix-session-return", { detail: { id: session, wanted } }));
    if (wish.kind === "restore" || wish.kind === "trash") back(wish.kind === "restore");
    const { trashed, ...result } = await change(this.service, session, move, operation);
    if (wish.kind === "restore" && result.state === "refused") back(false);
    if (known != null && result.state === "done") this.trash.moved(session, trashed, known);
    if (wish.kind === "restore" && result.state === "done") await this.folders.read().catch(() => undefined);
    await this.changed(session).catch(() => undefined);
    return result;
  }
}
