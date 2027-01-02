import { isNotice } from "./notices.ts";
import { UploadProgress } from "./uploadProgress.ts";
import { isTruthy } from "./truth.ts";
import { NEVER_READ, pressed, pressedAt } from "./pressed.ts";
import { submitKey } from "./reviewSubmit.ts";
import { startGap } from "./reload.ts";
import { array, record } from "../crates/service/contract.generated.ts";
import { pageEdit } from "./pageQueue.ts";
import { editQueue } from "./queue.ts";
import { prepare, PromptProblem } from "./uploads.ts";
import { gone } from "./trash.ts";
import type { Copied } from "./fork.ts";
import { sideDraft } from "./promote.ts";
import type { T_Draft, T_Response } from "../crates/service/contract.generated.ts";
import { acknowledged, newSession, TRASHED } from "./service.ts";
import { type Json } from "./wire.ts";

import { REMOVED, WRONG_TARGET, promptMatches, type DraftSave, BUSY } from "./lineShared.ts";
import { Controls } from "./lineControls.ts";
export { Pages,questionKey } from "./lineShared.ts";

export class Matrix extends Controls {

  /** The GUI repeats this from its outbox. The operation then stores nothing new. */
  protected async saveDraft(session: string, message: Json): Promise<void> {
    const known = this.known(session);
    const id = message["type"] === "edit_draft" ? message["id"] : undefined;
    const save: DraftSave = { source: known.drafts.items.find((d) => d.id === id) };
    if (typeof id === "string") known.saving.set(id, save);
    try {
      await this.serial(session, () => this.#storeDraft(session, message, save));
    } finally {
      if (typeof id === "string" && known.saving.get(id) === save) known.saving.delete(id);
    }
  }
  async #storeDraft(session: string, message: Json, save: DraftSave): Promise<void> {
    const operation = message["cmid"];
    if (typeof operation !== "string") return this.error(session, "Missing message ID.");
    const reject = (reason: string): void =>
      this.send?.({
        type: "command_result",
        session_id: session,
        cmid: operation,
        outcome: "rejected",
        message: reason,
      });
    const editing = message["type"] === "edit_draft";
    const source = save.source;
    // The original editor replaces all attachments with its visible blocks.
    if (source != null && this.known(session).drafts.incomplete.has(source.id))
      return reject("Attachment unavailable. Reopen the session before editing. The draft was not changed.");
    if (editing && (source == null || !array(message["content"])))
      return reject("Check the draft and its attachments before editing.");
    const text = message["text"];
    const stored = await this.#putDraft(session, operation, text, message["content"] ?? [], source);
    if (stored === "unclear")
      return this.error(session, "Draft not confirmed yet. The text stays on this device.");
    if (stored !== "stored") {
      reject(stored.reason);
      // The held-delivery panel doesn't show the row's refusal. Repeat it
      // in the session on each explicit save, including a recovery copy.
      if (stored.reason !== TRASHED && array(message["content"]) &&
          message["content"].some(part => record(part) && part["type"] !== "text"))
        this.error(session, stored.reason);
      return;
    }
    const patch = await this.queue(await this.history(session), [operation]);
    if (source != null) {
      const current = this.known(session).drafts.items.find((d) => d.id === source.id);
      if (current != null && current.revision === source.revision + 1 && current.text === text)
        save.savedRevision = current.revision;
    }
    this.send?.(patch);
  }
  async #putDraft(
    session: string, operation: string, text: unknown, content: unknown, source?: T_Draft,
  ): Promise<"stored" | "unclear" | { readonly reason: string }> {
    const parts = await prepare(content, text).catch(() => undefined);
    if (parts === undefined) {
      if (typeof text !== "string") return { reason: "Missing draft text. The draft was not saved." };
      if (new TextEncoder().encode(text).length > 262144)
        return { reason: "Draft text exceeds 256 KiB. Shorten it before saving." };
      return { reason: "Could not read the draft attachments. Check the files before saving." };
    }
    if (parts.length > 0 && !this.actions.uploads)
      return { reason: "Attachment uploads are off. The draft and files stay on this device. Retry when uploads are available." };
    for (const part of parts) {
      let status: number | undefined;
      if (!(await this.service.upload(session, part, code => { status = code; }))) {
        const why = status === 403 ? "Attachment upload denied." :
          status === 413 ? "Attachment too large." :
          status === 429 ? "Too many uploads. Try again later." :
          status === undefined ? "Attachment upload not confirmed." : "Attachment upload refused (HTTP " + status + ").";
        return { reason: this.#lies(session) ?? why + " Check Drafts before trying again." };
      }
    }
    const answer = await this.service.command({
      tag: "save_draft",
      ...(source != null ? { draft: { id: source.id, revision: source.revision } } : {}),
      operation,
      session,
      text,
      ...(parts.length > 0 ? { content: parts.map((p) => p.part) } : {}),
    });
    if (answer.tag === "signed_out") return { reason: "Sign in again. The draft was not saved." };
    if (answer.tag === "refused") {
      // The page itself shows the reason only in the list of drafts.
      if (answer.reason === TRASHED)
        this.error(session, "This session is in Trash. Restore it to continue. The text stays on this device.");
      return { reason: answer.reason.replace(/^not accepted: /, "") };
    }
    return acknowledged(answer, "stored", session, operation)
      ? "stored"
      : "unclear";
  }
  // A new draft with its own operation does not depend on the history
  // read that may still be blocking publication of this fork.
  /** A copy of the session with its side questions as one draft. Nothing is sent. */
  async promote(source: string, body: unknown): Promise<Copied & { readonly draft?: string }> {
    const draft = sideDraft(body);
    if ("reason" in draft) return { state: "refused", reason: draft.reason };
    const operation = "btw-" + crypto.randomUUID();
    const activity = this.actions.row(source)?.activity;
    const busy = activity === "busy" || activity === "stopping";
    const copied = await this.fork(source, { operation, ...(busy ? { latest_completed: true } : {}) });
    if (copied.state !== "done") return copied;
    // One session takes an operation once, and the copy has used this one.
    const id = "draft-" + operation;
    if (!(await this.keepReview(copied.session, id, draft.text)))
      return { state: "unclear", reason: `Fork ${copied.session} created but the draft could not be saved` };
    return { state: "done", session: copied.session, draft: id };
  }
  async keepReview(session: string, operation: string, text: string): Promise<boolean> {
    if (!this.actions.drafts || !newSession(session)) return false;
    if (await this.#putDraft(session, operation, text, []) !== "stored") return false;
    void this.changed(session).catch(() => undefined);
    return true;
  }
  /** Saves a text of an earlier release as a draft. True only once it is stored. */
  async keepText(session: string, operation: string, text: string, content: unknown): Promise<boolean> {
    if (!this.actions.drafts || !newSession(session)) return false;
    const stored = await this.serial(session, () => this.#putDraft(session, operation, text, content));
    if (stored !== "stored") return false;
    await this.changed(session).catch(() => undefined);
    return true;
  }
  // The original page activates in display order. Keep the revision and
  // hold at the press, never pick up a later addition or a recovery row.
  protected async activateAll(session: string): Promise<void> {
    const known = this.known(session);
    const { drafts, hold } = known;
    const generation = this.generation;
    const ledger = this.here();
    const press = pressed(this.presses?.press(session));
    if (!this.actions.drafts || drafts.items.length === 0) return;
    for (const source of drafts.items) {
      if (source.id.startsWith("recovery-")) continue;
      if (generation !== this.generation || ledger !== this.here()) return;
      const row = this.actions.row(session);
      if (row == null || isTruthy(row.holds?.length) || known.hold !== hold || known.saving.has(source.id) ||
          drafts.incomplete.has(source.id) || this.canSubmit?.(session) === false) {
        this.error(session, "Check the draft and its attachments before sending.");
        break;
      }
      const result = await editQueue(this.service, session, known.record, {
        kind: "send_draft", draft: {id:source.id, revision:source.revision}, text:source.text,
      }, drafts.items, "c-" + crypto.randomUUID(), undefined, press);
      if (result.state !== "done") {
        this.error(session, result.reason ?? "Queue change unconfirmed. Check before acting again.");
        break;
      }
    }
    if (generation === this.generation) await this.changed(session);
  }
  protected async pageQueue(session: string, message: Json): Promise<void> {
    if (message["type"] === "set_queue_editing") {
      const leases = this.leases;
      if (leases == null) return;
      return this.serial(session, async () => {
        if (leases !== this.leases) return;
        await leases.set(session, message);
        this.send?.(await this.queue(await this.history(session), []));
      });
    }
    const cmid = message["cmid"];
    const reject = (reason: string): void => {
      if (typeof cmid === "string")
        this.send?.({ type: "command_result", session_id: session, cmid, outcome: "rejected", message: reason });
      else this.error(session, reason);
    };
    const oneShot = message["type"] === "clear_queue" || message["type"] === "reorder_queue" ||
      message["type"] === "queued_to_draft";
    if (!oneShot && (typeof cmid !== "string" || cmid === "")) return reject("Missing operation ID.");
    const operation = typeof cmid === "string" ? cmid : "c-" + crypto.randomUUID();
    const key = "matrix.queue." + JSON.stringify([session, operation]);
    const storage = this.receipts ?? (typeof window === "undefined" ? undefined : window.localStorage);
    const known = this.known(session);
    const { record, drafts: shown } = known;
    // Skill expansion sends edit and activate back to back. Only the exact
    // revision saved by that edit may replace the one the person saw.
    const id = message["id"];
    const save = message["type"] === "activate_draft" && typeof id === "string" ? known.saving.get(id) : undefined;
    await this.serial(session, async () => {
      const drafts = save != null ? known.drafts : shown;
      const posted = this.posted.has(key) || storage?.getItem(key) === "1";
      // Loading a retained prompt into the composer sends a copy. The
      // page then tries to retire the source as if it were a saved draft.
      // Only retire that rowless cleanup. Never settle a posted operation.
      if (!posted && message["type"] === "remove_draft" && typeof id === "string" &&
          !drafts.items.some(d => d.id === id) &&
          (record?.items.some(item => item.prompt === id && !isNotice(item) && item.moved !== true &&
            item.state.tag === "kept" && REMOVED.includes(item.state.reason))) === true) {
        this.send?.({ type: "command_result", session_id: session, cmid, outcome: "stale",
          message: "The original is a retained queue message. There is no saved draft to remove." });
        return;
      }
      if (!posted && save != null && (save.savedRevision === undefined ||
          !drafts.items.some((d) => d.id === id && d.revision === save.savedRevision)))
        return reject("Draft save not confirmed or draft changed. Check the draft before sending.");
      if (!posted && isTruthy(this.actions.row(session)?.holds?.length) &&
          (message["type"] === "activate_draft" || message["type"] === "request_send_queued"))
        return reject("Account on hold. Check the account before retrying.");
      const from = pressedAt(message["press"]);
      if (!posted && message["type"] === "activate_draft" && (from != null && from !== "") && isTruthy(this.here()) && from !== this.here())
        return reject(`${from === NEVER_READ ? "" : "The service was restored. "}Check the draft before sending.`);
      const edit = posted ? { kind: "check" as const, operation } :
        await pageEdit(message, record, drafts.items, this.actions);
      if ((edit?.kind === "send_draft" || edit?.kind === "send_now") && this.canSubmit?.(session) === false)
        return reject(WRONG_TARGET);
      if (edit == null) return reject("This change is unavailable. Check the current queue and attachments.");
      let result = await editQueue(this.service, session, record, edit, drafts.items, operation, () => {
        if (typeof cmid === "string") {
          storage?.setItem(key, "1");
          this.posted.add(key);
        }
      }, pressed(message["press"]));
      if (edit.kind === "replace" && result.state === "unclear") {
        // A matching row alone could be another device's edit. Ask only
        // for this operation's receipt, never repeat the replacement.
        result = await editQueue(this.service, session, record, { kind: "check", operation });
      }
      // The original page recovers an edit of a departed row as a draft.
      // Never infer this from a missing row, a lost answer or another refusal.
      if (result.dispatched && this.actions.drafts) {
        this.send?.({ type: "command_result", session_id: session, cmid, outcome: "stale",
          message: result.reason });
      } else if (result.state === "refused") reject(result.reason ?? "Queue change refused.");
      if (result.state === "unclear") this.error(session, "Queue change unconfirmed. Check before acting again.");
      if (message["type"] === "edit_queued" && result.state === "done") {
        this.known(session).savedEdits.add(operation);
        const history = await this.history(session).catch(() => this.history(session));
        this.send?.(await this.queue(history, []));
        return;
      }
      const confirmed = result.state === "done" && typeof cmid === "string" ? [cmid] : [];
      this.send?.(await this.queue(await this.history(session), confirmed));
    });
  }
  protected async timeDraft(session: string, message: Json): Promise<void> {
    const item = this.known(session).drafts.items.find((d) => d.id === message["id"]);
    const cancel = message["type"] === "unschedule_draft";
    if ((cancel || message["id"] !== undefined) && item === undefined)
      return this.error(session, "Check the draft before changing its schedule.");
    const operation = message["cmid"] ?? (isTruthy(item) ? "c-" + crypto.randomUUID() : undefined);
    if (typeof operation !== "string") return this.error(session, "Missing draft operation.");
    const text = message["text"];
    const parts = cancel ? [] : await prepare(message["content"] ?? [], text);
    for (const part of parts)
      if (!(await this.service.upload(session, part))) return this.error(session, this.#lies(session) ?? "Upload unconfirmed.");
    const answer = await this.service.timeDraft({
      operation,
      session,
      ...(item != null ? { draft: { id: item.id, revision: item.revision } } : {}),
      ...(cancel ? {} : {
        text,
        ...(parts.length > 0 ? { content: parts.map((p) => p.part) } : {}),
        schedule: { fire_at_ms: message["fire_at_ms"], delivery: message["delivery"] ?? "back" },
      }),
    });
    if (answer.tag === "refused") {
      if (item == null) this.send?.({ type: "command_result", session_id: session, cmid: operation,
        outcome: "rejected", message: answer.reason });
      return this.error(session, answer.reason);
    }
    if (answer.tag !== "ok") return this.error(session, "Schedule unconfirmed. Check the draft.");
    await this.serial(session, async () => {
      this.send?.(await this.queue(await this.history(session), [operation]));
    });
  }
  // The page replays a durable outbox in a burst. Keep prompt order separate
  // from the snapshot cursor: confirmation itself needs that cursor, and a
  // busy writer must not delay Stop or a different session.
  protected async enqueue(session: string, message: Json, confirmedReview?: () => void): Promise<void> {
    const operation = message["cmid"];
    if (typeof operation !== "string") return this.error(session, "Missing message ID.");
    const batch = this.submissions.get(session) ?? {tail: Promise.resolve(true), operations: new Set<string>()};
    if (batch.operations.has(operation)) return;
    batch.operations.add(operation);
    this.submissions.set(session, batch);
    // Let the original page keep its sending state while the shared outbox
    // is busy. Use the last snapshot, never acknowledge on a timer.
    const prior = this.known(session).record;
    if (prior != null && batch.operations.size === 1)
      void this.serial(session, async () => {
        if (batch.operations.size > 0) this.send?.(await this.queue(this.known(session).record ?? prior, []));
      }).catch(() => undefined);
    const generation = this.generation;
    const current = () => generation === this.generation;
    const reject = (reason: string): void => {
      if (!current()) return;
      this.send?.({
        type: "command_result", session_id: session, cmid: operation,
        outcome: "rejected", message: reason,
      });
    };
    const previous = batch.tail;
    const next = previous.then(ready => {
      if (!current()) return;
      return this.#submit(session, message, operation, reject, current, ready, confirmedReview);
    });
    // A receipt for a later prompt cannot clear an earlier gap. Only writes
    // wait for acceptance. A slow or failed history refresh never blocks them.
    const tail = next.then(refresh => refresh != null ? previous : false, () => false);
    batch.tail = tail;
    try {
      const refresh = await next;
      batch.operations.delete(operation);
      if (current() && refresh != null) await refresh();
    } finally {
      if (batch.tail === tail && this.submissions.get(session) === batch)
        this.submissions.delete(session);
    }
  }
  uploadProgress(session: string, operation: string): UploadProgress["files"] | undefined {
    return this.uploads.get(submitKey(session, operation))?.files;
  }
  protected uploadChanged(): void {
    if (typeof window !== "undefined") window.dispatchEvent(new Event("matrix-upload-progress"));
  }
  /** Whether the service has every one of them. Two are on their way at once,
   *  so that the next need not wait for the receipt of the one before. */
  async #uploaded(session: string, operation: string, parts: Awaited<ReturnType<typeof prepare>>): Promise<boolean> {
    if (parts.length === 0) return true;
    const key = submitKey(session, operation);
    const progress = new UploadProgress(parts, () => this.uploadChanged());
    this.uploads.set(key, progress);
    this.uploadChanged();
    const under = new Map<string, Promise<boolean>>();
    let next = 0;
    const lane = async (): Promise<void> => {
      while (!progress.closed) {
        const index = next++;
        const part = parts[index];
        if (part === undefined) return;
        const { digest } = part.part;
        // The same file twice is one row of the service.
        await under.get(digest);
        if (progress.closed) return;
        const answer = progress.transfer(this.service, session, part, index);
        under.set(digest, answer);
        if (!(await answer)) progress.close();
      }
    };
    try {
      await Promise.all([lane(), lane()]);
      return !progress.closed;
    } finally {
      progress.close();
      if (this.uploads.get(key) === progress) {
        this.uploads.delete(key);
        this.uploadChanged();
      }
    }
  }
  async #submit(
    session: string, message: Json, operation: string,
    refuse: (reason: string) => void, current: () => boolean, ready: boolean, confirmedReview?: () => void,
  ): Promise<(() => Promise<void>) | void> {
    const content = message["content"];
    const front = message["front"] === true;
    const wrap = message["wrap_up"] === true ? message["wrap_up_target"] : undefined;
    // The GUI can replay its outbox even after a page restart. Mark before
    // calling fetch. On a cut, look up that operation before any decision.
    const key = submitKey(session, operation);
    const storage =
      this.receipts ?? (typeof window === "undefined" ? undefined : window.localStorage);
    // Earlier pages used either value for a possibly posted operation.
    const sent = (): boolean => this.posted.has(key) || ["1","2"].includes(storage?.getItem(key) ?? "");
    const reject = (reason: string): void => {
      const text = message["text"];
      if (!current() || this.recover == null || confirmedReview != null || sent() || typeof text !== "string") return refuse(reason);
      const detail = reason + " Text: " + new TextEncoder().encode(text).length + " bytes.";
      refuse(detail);
      this.recover?.(session, operation, detail, () => current() && !sent());
    };
    if (message["force"] === true || (message["wrap_up"] === true && (!front || !isTruthy(wrap))))
      return reject("Only submission for the next turn is supported.");
    // A rejection parks the row in Drafts on reload. A posted operation
    // needs its own lookup even when an earlier receipt is missing.
    const original = storage?.getItem(key);
    // The conversation the person wrote to. A restore can put another one in
    // its place under the same ID, so only its own ledger takes the text by
    // itself. Without one a person decides.
    const from = original === "1" || original === "2" ? undefined : pressedAt(message["press"], original);
    if (from !== undefined && from !== this.here() && (from !== NEVER_READ || isTruthy(this.here()))) {
      if (!isTruthy(this.here())) return this.error(session,"Check the connection before sending.");
      if (this.keepPrevious != null) {
        storage?.setItem(key, "waiting:" + from);
        await this.keepPrevious(from,{tag:"prompt",session,operation,text:message["text"],
          ...(front?{front}:{}),...(isTruthy(wrap)?{wrap}:{}),...pressed(message["press"])},content??[]);
        return async()=>undefined;
      }
      return this.error(session,"The service was restored. Check first.");
    }
    const posted = sent();
    if (!ready && !posted)
      return reject("Waiting for an earlier message. Check it first, then retry in order.");
    const selection = posted ? undefined : this.waitForSelection?.(session, operation);
    if (selection != null) {
      await selection;
      if (!current()) return;
    }
    if (!sent() && this.canSubmit?.(session, operation) === false)
      return reject(WRONG_TARGET);
    // The original page can fall back to an ordinary prompt before even
    // posting a Steer, e.g. when the desktop rechecks a changed target.
    if (!sent() && (this.steerOnly?.(session, operation, message["text"])) === true) {
      const reason = "Not delivered to the selected turn. Choose Next turn to queue this message.";
      reject(reason);
      return this.error(session, reason);
    }
    if (!sent() && isTruthy(this.actions.row(session)?.holds?.length))
      return reject("Account on hold. Check the account before retrying.");
    if (!sent() && front && !this.actions.sendFirst)
      return reject("Sending first is unavailable. Nothing sent.");
    // Mark an attachment synchronously, before hashing yields to another
    // outbox replay. A replay missing any block must not post just the text.
    const pending = (): string | undefined =>
      storage?.getItem(key) === "" || storage?.getItem(key)?.startsWith("waiting:") === true ? undefined : (storage?.getItem(key) ?? this.pending.get(key));
    const markPending = (mark: string): void => {
      storage?.setItem(key, mark);
      this.pending.set(key, mark);
    };
    const hasParts = array(content) && content.length > 0;
    if (
      !sent() &&
      !this.actions.uploads &&
      (hasParts ||
        (typeof message["text"] === "string" &&
          new TextEncoder().encode(message["text"]).length > 8192))
    )
      return reject("Attachments and long prompts are unavailable. Nothing sent.");
    if (!sent() && pending() === undefined && hasParts) markPending("upload");
    if (!sent() && pending() !== undefined && !hasParts)
      return reject("Missing attachments. Nothing sent.");
    let problem = "Invalid attachment. Check the file type and contents.";
    const parts = await prepare(content ?? [], message["text"]).catch((error: unknown) => {
      if (error instanceof PromptProblem) problem = error.message;
      return undefined;
    });
    if (!current()) return;
    if (parts === undefined && sent())
      return this.error(session, "Delivery unconfirmed. Check the conversation first.");
    if (parts === undefined || (!sent() && parts.length > 0 && !this.actions.uploads))
      return reject((parts != null ? "Attachments are unavailable." : problem) + " Nothing sent.");
    const refs = parts.map((p) => p.part);
    if (!sent()) {
      const previous = pending();
      const mark = JSON.stringify(refs);
      if (
        previous !== undefined &&
        (refs.length === 0 || (previous.startsWith("[") && previous !== mark))
      )
        return reject("Attachments changed. Nothing sent.");
      if (parts.length > 0) markPending(mark);
      if (!(await this.#uploaded(session, operation, parts)) && !sent())
        return reject(this.#lies(session) ??
          "Attachment upload not confirmed. Nothing sent. Keep the attachments and try again.",
        );
    }
    // A live list can release this outbox while WebKit is replacing the page.
    // Leave an unposted operation in the durable outbox for the next document.
    // If navigation is cancelled, recheck ownership before its first POST.
    const leaving = this.navigation?.();
    if (leaving != null && !sent()) await leaving;
    if (!current()) return;
    const already = posted || sent();
    // The conversation may have changed while preparing attachments.
    if (!already && this.canSubmit?.(session, operation) === false) return reject(WRONG_TARGET);
    // What the service never accepted may be sent under the same ID, by a person.
    const release = (): void => {
      const awaiting = this.known(session).awaiting;
      if (awaiting.get(operation) === "") awaiting.delete(operation);
      this.posted.delete(key);
      if (refs.length > 0) return markPending(JSON.stringify(refs));
      if (storage?.removeItem !== undefined) storage.removeItem(key);
      else storage?.setItem(key, "");
    };
    const markPosted = (): void => {
      const mark = confirmedReview == null && this.ledger?.();
      storage?.setItem(key, isTruthy(mark) ? "waiting:" + mark : "1");
      this.posted.add(key);
      this.pending.delete(key);
      // The watch can beat the receipt. Never restart an evidence timer
      // when the receipt eventually arrives.
      this.known(session).awaiting.set(operation, "");
    };
    if (!already) markPosted();
    return this.#postPrompt({operation,session,message,front,wrap,refs,already,release,current,sent,refuse,markPosted,reject,confirmedReview,key});
  }
  async #postPrompt({operation,session,message,front,wrap,refs,already,release,current,sent,refuse,markPosted,reject,confirmedReview,key}:{
    operation:string;session:string;message:Json;front:boolean;wrap:unknown;refs:readonly unknown[];
    already:boolean;release:()=>void;current:()=>boolean;sent:()=>boolean;refuse:(reason:string)=>void;
    markPosted:()=>void;reject:(reason:string)=>void;confirmedReview:(()=>void)|undefined;key:string;
  }):Promise<(() => Promise<void>) | void> {
    const prompt = {
      tag: "prompt",
      operation,
      session,
      text: message["text"],
      ...(refs.length > 0 ? { content: refs } : {}),
      ...(front ? { front } : {}),
      ...(isTruthy(wrap) ? { wrap } : {}),
      ...pressed(message["press"]),
    };
    const request = already ? { tag: "lookup", operation, session } : prompt;
    let answer = await this.service.command(request);
    // The service stored nothing and names the way: the same operation again.
    // A worker that just started reports for a moment.
    for (let i = 0; !isTruthy(this.ledger?.()) && current() && !already && answer.tag === "refused" && answer.reason === BUSY && i < 10; i++) {
      // A reload in this pause owns a definitely unposted operation.
      // Never clear a newer tab's marker when the old timer wakes.
      release();
      await new Promise((resolve) => setTimeout(resolve, this.busyMs));
      if (!current() || sent()) return;
      if (this.canSubmit?.(session, operation) === false) return refuse(WRONG_TARGET);
      markPosted();
      answer = await this.service.command(request);
    }
    if (!already && answer.tag === "signed_out") {
      release();
      return refuse("Sign in again. Your prompt was not sent.");
    }
    if (!already && answer.tag === "refused") {
      release();
      if (answer.takenBack || answer.reason.endsWith("Machine or worker unavailable. Paid prompt not sent. Send when ready.")) reject(answer.reason);
      else refuse(answer.reason);
      // A closed request leaves no delivery gap for the next prompt.
      if (isTruthy(this.ledger?.())) return async () => undefined;
      return;
    }
    if (!current()) return;
    const response = answer.tag === "ok" ? answer.response : undefined;
    const matches = (receipt: T_Response | undefined): boolean =>
      promptMatches(receipt, session, operation, message["text"], refs);
    const confirmPrompt = () => this.confirmPrompt(session, operation);
    const confirmed = already ? matches(response) : acknowledged(answer, "accepted", session, operation);
    if (!confirmed) {
      // Unmarked legacy entries carry no restore proof. Inspect only.
      if (answer.tag === "refused" && answer.reason === "operation closed")
        return refuse("Taken back. It can never run.");
      if (confirmedReview != null || this.settling.has(key)) return;
      this.error(session, "Delivery unconfirmed. Check the conversation first.");
      this.settling.add(key);
      void this.#lookupPrompt(session, operation, matches).then(outcome => {
        if (current() && outcome === "confirmed") return confirmPrompt();
        return;
      }).catch(() => undefined).finally(() => this.settling.delete(key));
      return;
    }
    confirmedReview?.();
    if (already || confirmedReview != null) return confirmPrompt;
    return async () => {
      await confirmPrompt();
      await this.#startWith(session);
    };
  }
  /** A message only joins the queue of a session whose start failed. The
   *  person who sends one wants it to run, so it starts the session as Reload
   *  does. Nothing of that queue was ever sent. */
  async #startWith(session: string): Promise<void> {
    const row = this.actions.row(session);
    if (row === undefined || !this.reloadEnabled || row.paused === true || startGap(row) !== "failed") return;
    const result = await this.manage(session, { kind: "resume" });
    if (result.state !== "done") this.error(session, result.reason ?? "The session did not start. Reload it.");
  }
  async submitReview(message: Json): Promise<boolean> {
    const session = message["session_id"];
    if (typeof session !== "string" || !newSession(session)) return false;
    let confirmed = false;
    await this.enqueue(session, message, () => { confirmed = true; })
      .catch(() => this.error(session, "Check the fork for the result."));
    return confirmed;
  }
  async deletedFork(session: string): Promise<boolean> {
    if (this.deleted.has(session)) return true;
    // Absence from a list or a failed read is not evidence of deletion.
    return this.deletes && (await gone(this.service, [session])).some(row => row.session === session);
  }
  reviewOutcome(
    session: string, operation: string,
  ): Promise<"confirmed" | "never" | "unknown" | "deleted"> {
    // A queued question can be edited. Its identity remains the original
    // prompt operation in the same fork, even when the visible text changes.
    return this.#lookupPrompt(session, operation, receipt =>
      receipt.tag === "lookup_result" && receipt.operation === operation &&
      receipt.record.summary.session === session &&
      receipt.record.items.some(item => item.prompt === operation), true);
  }
  async #lookupPrompt(
    session: string, operation: string, matches: (response: T_Response) => boolean, review = false,
  ): Promise<"confirmed" | "never" | "unknown" | "deleted"> {
    const generation = this.generation;
    do {
      await new Promise(resolve => setTimeout(resolve,this.settleMs));
      if (generation !== this.generation) return "unknown";
      const answer = await this.service.command({ tag: "lookup", operation, session });
      if (generation !== this.generation) return "unknown";
      if (answer.tag === "ok" && matches(answer.response)) return "confirmed";
      // A fork can disappear while this watch stays open.
      if (review && answer.tag !== "ok" && await this.deletedFork(session)) return "deleted";
      if (generation !== this.generation) return "unknown";
      if (answer.tag === "refused" && answer.reason === "operation closed") return "never";
    } while (review);
    return "unknown";
  }
  protected async act(session: string, request: Json): Promise<void> {
    const answer = await this.service.command(request);
    if (answer.tag === "refused") return this.error(session, answer.reason);
    if (!acknowledged(answer, "accepted", session, request["operation"]))
      return this.error(session, "Unconfirmed. Check the conversation first.");
    // The stream brings the state after it, and only such a one counts.
    const order = answer.tag === "ok" ? answer.order : undefined;
    if (order !== undefined && (await this.brought(session, ({ summary }) => (summary.order ?? 0) > order)) != null) return;
    await this.changed(session);
  }
  #lies(session: string): string | undefined {
    return this.actions.row(session)?.trashed_ms === undefined ? undefined : TRASHED;
  }
  protected error(session: string, message: string): void {
    this.send?.({ type: "error", session_id: session, message });
  }
}
