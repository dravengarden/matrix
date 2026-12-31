import { addPrompt, openWaiting, stopKey } from "./waitingStore.ts";
export { openWaiting } from "./waitingStore.ts";
import { NEVER_READ, type Press } from "./pressed.ts";
import { type Hold, type Observed, follows, receipt, validMark } from "./holds.ts";
// A record is the request itself, never instructions to construct another.
// Only the authenticated service supplies the ledger mark. No credentials,
// one-use values, login replies or caller-supplied URLs go into the journal.
import { decodeCloseResult, decodeRequest, decodeResponse, record, Refusal } from "../crates/service/contract.generated.ts";
import { prepare, put } from "./uploads.ts";
import { transferMs } from "./link.ts";
import { submitKey } from "./reviewSubmit.ts";
import { Resends, mayRepeat, type Providers } from "./resend.ts";
import type { Call } from "./service.ts";

const commands = "/v1/commands";
const header = "matrix-ledger";
const numbered = new Set([
  "/v1/activity/stop", "/v1/calls/stop", "/v1/calls/dismiss", "/v1/drafts/time", "/v1/drafts/move",
  "/v1/reviews", "/v1/handoff",
]);
const routes = new Set([
  "/v1/drafts/order", "/v1/drafts/library/mutations", "/v1/folders", "/v1/pins", "/v1/queue/lease",
  "/v1/settings/agents", "/v1/settings/skills", "/v1/settings/layout",
]);
const allowed = new Set(["content-type", "matrix-session", "matrix-reads", "x-matrix-account", "x-matrix-provider-digest"]);
type Data = string | Uint8Array<ArrayBuffer>;
type Write = { path: string; method: string; headers: [string,string][]; body: Data };
export interface Entry extends Write {
  providers?: Providers;
  observedHold?:string;
  waitingContent?: unknown;
  fromRestore?: boolean;
  check?: string;
  busy?: number;
  refusal?: { status: number; text: string };
  id: string; lane: string; mark: string; owner: string;
}
export interface Journal {
  hold(key:string, value?:Hold): Hold|undefined;
  update(entry: Entry, accepted?: boolean): Promise<void>;
  takeBack(row: Entry): Promise<boolean>;
  rekey(head: Entry): Promise<void>;
  add(entry: Entry): Promise<void>;
  first(lane: string): Promise<Entry | undefined>;
  remove(id: string): Promise<void>;
  pending(owner: string): Promise<Entry[]>;
}

function message(body: Data) {
  const q: unknown = typeof body === "string" ? JSON.parse(body) : {};
  return record(q) ? q : {};
}
function command(path: string) {
  return path === commands || /^\/accounts\/[\w-]+\/v1\/commands$/u.test(path);
}
function scope(row:Entry) {
  return JSON.stringify(["queue",row.owner,row.mark,message(row.body)["session"]]);
}
function holding(row:Entry) {
  if (row.check || !command(row.path)) return false;
  const q=message(row.body);
  return (q["tag"]==="pause" && q["paused"]===true) || (q["tag"]==="stop" && !q["turn_only"]);
}
function releasing(row:Entry) {
  if (row.check || !command(row.path)) return;
  const q=message(row.body), mark=q["pause_mark"];
  if (validMark(mark) && (q["tag"]==="resume" || (q["tag"]==="pause" && q["paused"]===false))) return mark;
  return;
}
/** Its author pressed these holds first. They settle before the text. */
function afterOwn(row:Entry) {
  const q=message(row.body), own=q["own_holds"];
  return !row.check && command(row.path) && q["tag"]==="prompt" && Array.isArray(own) && own.length>0;
}
function bind(row:Entry,hold:Hold) {
  const q={...message(row.body)};
  if (hold.stop) { q["tag"]="resume"; delete q["paused"]; }
  row.body=JSON.stringify({...q,pause_mark:hold.mark});
}
function group({ path, method, body, headers }: Write, legacy=false): string | undefined {
  const q = message(body);
  const tag = q["tag"];
  const session = typeof q["session"] === "string" ? q["session"] : path;
  if (method === "PUT" && /^\/v1\/uploads\/[a-f0-9]{64}$/u.test(path))
    // Two files of a message are on their way at once, the same file only once.
    return legacy ? new Headers(headers).get("matrix-session") ?? path
      : "upload:" + (new Headers(headers).get("matrix-session") ?? "") + path;
  if (method !== "POST" && method !== "PUT") return;
  if (command(path)) {
    if (tag === "close") return "close:" + session;
    const req = decodeRequest(q);
    if (req instanceof Refusal || !("operation" in req) || tag === "lookup") return;
    // Pause must be able to overtake an unanswered Resume,
    // including one owned by another tab in this browser's journal.
    if (req.tag === "pause" && req.paused && (!legacy || req.pause_mark)) return "pause:" + session;
    if (!legacy && tag === "hibernate") return "provider:" + session;
    return tag === "stop" ? "stop:" + session : session;
  }
  if (/^\/v1\/account(?:\/[\w-]+)?$/u.test(path))
    return tag === "begin_login" || tag === "cancel_login" ? path : undefined;
  if (path === "/v1/delivery-policy" && q["policy"]) return legacy ? session : "policy:" + session;
  if (path === "/v1/trash" && (tag === "erase" || tag === "keep_for")) return path;
  if (path === "/v1/push" && tag === "choose") return path;
  if (routes.has(path)) return session;
  if (!numbered.has(path) || typeof q["operation"] !== "string" || (path === "/v1/handoff" && q["action"] !== "send")) return;
  return path.endsWith("/stop") ? "stop:" + session : session;
}

export function ledger(reply: Response): string | undefined {
  const mark = reply.headers.get(header);
  return mark && /^[a-f0-9]{24}$/u.test(mark) ? mark : undefined;
}

export const restored = "The service was restored. Check first.";
const problem = (rule: string) => Response.json({tag:"error",field:"operation",rule,value:""}, {status:409});
const later = (reply: Response) => [401,408,425,429].includes(reply.status) || reply.status >= 500;
const sleep = (ms: number): Promise<void> => new Promise<void>(resolve => {
  const finish = () => { clearTimeout(timer); globalThis.removeEventListener?.("online",finish); resolve(); };
  const timer = setTimeout(finish, ms);
  globalThis.addEventListener?.("online",finish);
});

async function send(call: Call, row: Entry, journal: Journal, older: () => boolean, closing = false): Promise<Response | undefined> {
  const { path, body, method } = row;
  const headers = new Headers(row.headers);
  headers.set(header, row.mark);
  const q = message(body);
  // Nobody could compare what this Resume may release.
  if (older() && releasing(row)) return problem("not accepted: Check the queue and press again.");
  // A service before the marks closes no number.
  if (!closing && !older() && command(path) && (q["tag"] === "replace" || q["tag"] === "withdraw")) {
    // Editing an accepted queue entry is its own numbered change. Fence
    // the original first, even if its first copy is still on the wire.
    const prior = await send(call,{...row,body:JSON.stringify({tag:"close",session:q["session"],operation:q["prompt"]})},journal,older);
    if (!prior?.ok) return prior;
    if ((await prior.json()).tag !== "accepted") return problem("not accepted: Taken back. It can never run.");
  }
  const response = await call(closing ? commands : path, {
    method, headers, signal: AbortSignal.timeout(typeof body === "string" ? 15000 : transferMs(body.byteLength)),
    body: closing ? JSON.stringify({ tag:"close", session:q["session"], operation:q["operation"] }) : body,
  });
  const from = ledger(response) ?? (older() ? row.mark : undefined);
  if (later(response) || !from) return;
  if (from !== row.mark) return problem(restored);
  // Consume the body before retiring the number. A cut after HTTP headers
  // is just as inconclusive as a connection failure.
  const text = await response.clone().text();
  if (!response.ok) {
    const error: unknown = await response.clone().json().catch(() => undefined);
    const rule = record(error) ? error["rule"] : text;
    if (typeof rule === "string" && ["review required","still in progress","closure unknown, check the operation"].includes(rule)) return;
    if (rule === "not accepted: session busy, retry with the same operation ID" && (row.busy ?? 0) < (releasing(row) ? 10 : 2)) {
      row.busy = (row.busy ?? 0) + 1;
      await journal.update(row);
      return;
    }
  }
  if (!closing && !command(path)) {
    if (response.status === 409 && numbered.has(path))
      return refuse(call,row,journal,older,response.status,text);
    return response;
  }
  const raw: unknown = JSON.parse(text);
  const close = closing || q["tag"] === "close";
  const result = close ? decodeCloseResult(raw) : decodeResponse(raw);
  if (result instanceof Refusal) return;
  if (response.ok) {
    if ((result.tag === "accepted" || result.tag === (close ? "closed" : "stored")) &&
        "operation" in result && result.operation === q["operation"] && result.session === q["session"]) return response;
    return;
  }
  if (result.tag !== "error") return;
  if (close || result.rule === "operation conflict" || result.rule === "operation closed") return response;
  return refuse(call,row,journal,older,response.status,text);
}

async function refuse(call: Call, row: Entry, journal: Journal, older: () => boolean, status: number, text: string) {
  row.refusal = {status,text};
  await journal.update(row);
  return settleRefusal(call,row,journal,older);
}

async function settleRefusal(call: Call, row: Entry, journal: Journal, older: () => boolean): Promise<Response | undefined> {
  const refused = row.refusal;
  if (!refused) return send(call,row,journal,older);
  // This service cannot fence a number. Its refusal stands as it did before
  // the fences. What a person took back is never sent and stays visible.
  if (older())
    return refused.text === cancel ? undefined : new Response(refused.text,
      {status:refused.status,headers:{"content-type":"application/json",[header]:row.mark}});
  // A delayed first copy can beat a refusal. Finish closing even across
  // reload. Only an accepted close permits replay for the typed receipt.
  const fence = await send(call,row,journal,older,true);
  if (!fence) return;
  if (!fence.ok) {
    const error = await fence.clone().json();
    if (error.rule === "not accepted: person required")
      return problem("Session deleted or unavailable. Check earlier delivery before sending again.");
    return fence;
  }
  if ((await fence.json()).tag === "closed") {
    const result = new Response(refused.text,{status:refused.status,headers:{"content-type":"application/json",[header]:row.mark}});
    // send checked the ledger, session and operation on the close receipt.
    // Only this response can return text. A refusal string alone cannot.
    const q = message(row.body);
    if (q["tag"] === "prompt" && refused.text === cancel)
      closedPrompts.set(result, {session:q["session"], operation:q["operation"]});
    return result;
  }
  delete row.refusal;
  await journal.update(row, true);
  return;
}

export interface Decision {
  id: string; session: string; operation: string; text: string; files: number;
  reason?: string;
  /** Written to another ledger, not only to one that nobody noted. */
  restored: boolean;
  decide(send: boolean): Promise<void>;
}

export interface SlowMessage {
  session: string;
  operation: string;
  text: string;
  files: number;
  reason: string;
  stopping: boolean;
  stop(): Promise<void>;
}

const takenBack = "not accepted: Taken back. It can never run.";
const cancel = JSON.stringify({tag:"error",field:"operation",rule:takenBack,value:""});
// A busy reply in flight cannot undo a concurrent Take back. Only a
// confirmed acceptance can reopen retries on this operation for its receipt.
export function journalUpdate(live: Entry, row: Entry, accepted: boolean): Entry {
  return !accepted && live.lane === row.lane && live.refusal?.text === cancel ? live : row;
}
// Match the message the button was shown for, even when another tab has
// replaced its lock. Never transfer the press to a successor or a new ledger.
export function takeBackHead(live: Entry, shown: Entry): Entry | undefined {
  if (live.check || live.owner !== shown.owner || live.mark !== shown.mark ||
      live.lane !== shown.lane || live.path !== shown.path || !command(live.path)) return;
  const a = message(live.body), b = message(shown.body);
  if (a["tag"] !== "prompt" || b["tag"] !== "prompt" || a["session"] !== b["session"] ||
      typeof a["operation"] !== "string" || a["operation"] !== b["operation"]) return;
  return {...live, refusal:{status:409,text:cancel}};
}

const closedPrompts = new WeakMap<Response, {session:unknown; operation:unknown}>();
export function confirmedTakeBack(response: Response, session: string, operation: string): boolean {
  const proof = closedPrompts.get(response);
  return proof?.session === session && proof.operation === operation;
}

function delayReason(response: Response): string {
  if (response.status === 507) return "Storage is full. Sending will continue when there is room.";
  if (response.status >= 500) return `The service has not confirmed delivery (HTTP ${response.status}).`;
  if (!ledger(response)) return `The reply could not be verified (HTTP ${response.status}).`;
  return "The service has not confirmed delivery.";
}

export class Delivery {
  /** The service is from before the marks: it names no ledger, closes no
   *  number, and still runs each number only once. */
  older = false;
  onSlow?: (id:string, message?:SlowMessage) => void;
  onRestore?: () => void;
  onDecision?: (decision?: Decision) => void;
  /** What the person knows of a session at this moment. */
  press?: (session: string) => Press | undefined;

  // A navigation may have stopped the old page between saving the
  // composer row and committing its request to the delivery journal.
  async keepPrevious(mark: string, prompt: Record<string,unknown>, content: unknown): Promise<void> {
    const {session,operation,text}=prompt;
    if (typeof session!=="string" || typeof operation!=="string" ||
      !/^[a-f0-9]{24}$/u.test(mark) || mark===this.mark) return;
    const {owner}=this;
    const uploads=await prepare(content,text);
    const body=JSON.stringify({...prompt,...(uploads.length?{content:uploads.map(u=>u.part)}:{})});
    if (decodeRequest(JSON.parse(body)) instanceof Refusal) throw new Error("Invalid waiting message");
    const key=submitKey(session,operation);
    await this.#lock.request(key,async()=>{
      if (!this.#active() || localStorage.getItem(key)!=="waiting:"+mark) return;
      const exists=(await this.#journal.pending(owner)).some(r=>command(r.path) &&
        message(r.body)["session"]===session && message(r.body)["operation"]===operation);
      if (!exists) await this.#journal.add({owner,mark,id:crypto.randomUUID(),lane:JSON.stringify([owner,mark,session]),
        path:commands,method:"POST",body,waitingContent:content,headers:[["content-type","application/json"]]});
    });
    await this.showPrevious();
  }

  async showPrevious(): Promise<void> {
    const rows = await this.#journal.pending(this.owner);
    if (!this.#active() || this.#changed) return;
    for (const row of rows) {
      if (row.mark === this.mark && !row.check) continue;
      const {session,operation,tag,text,content} = message(row.body);
      if (!command(row.path) || tag !== "prompt" || typeof session !== "string" ||
        typeof operation !== "string" || typeof text !== "string") continue;
      this.onDecision?.({
        id:row.id,session,operation,text,files:Array.isArray(content)?content.length:0,
        ...(row.check ? {reason:row.check}:{}),
        restored: row.mark !== this.mark && row.mark !== NEVER_READ,
        decide: send => this.#decide(row,send),
      });
      return;
    }
    this.onDecision?.();
  }

  async #decide(old: Entry, send: boolean): Promise<void> {
    // Another tab may have already acted on this exact copy. Replace the
    // journal row in place under its existing lock before releasing a POST.
    const lane = await this.#lock.request(old.id,async()=>{
      const row = (await this.#journal.pending(this.owner)).find(r=>r.id===old.id);
      if (!this.#active() || this.#changed) throw new Error("Check sign-in first.");
      if (!row || row.mark !== old.mark || row.body !== old.body) return;
      if (!send) {
        await this.#journal.remove(old.id);
        this.#tell("Discarded the waiting copy on this device.");
        return;
      }
      const q = message(row.body);
      const files=row.waitingContent===undefined ? [] : await prepare(row.waitingContent,q["text"]);
      if (row.waitingContent!==undefined && JSON.stringify(files.map(file=>file.part))!==JSON.stringify(q["content"]??[]))
        throw new Error("Attachments changed");
      for (const file of files) {
        if (!await put((p,i)=>this.call(p,i),file,String(q["session"])))
          throw new Error("Attachment not confirmed");
      }
      if (!this.#active() || this.#changed) throw new Error("Check sign-in first.");
      const lane = JSON.stringify([this.owner,this.mark,q["session"]]);
      // A new press. What its author knew before belongs to the other service.
      const { held: _held, pause_mark: _mark, own_holds: _own, ...text } = q;
      const body = JSON.stringify({...text,...this.press?.(String(q["session"])),operation:"p-"+crypto.randomUUID()});
      const {id,owner,method,path,headers}=row;
      await this.#journal.update({id,owner,method,path,headers,mark:this.mark,body,lane,fromRestore:true});
      return lane;
    });
    if (lane) void this.#recover(lane).catch(()=>this.#tell("Check device storage. Sending is waiting."));
    await this.showPrevious();
  }

  readonly #journal: Journal;
  readonly #call: Call;
  readonly #active: () => boolean;
  #sending = 0;
  #changed = false;
  readonly resends: Resends = new Resends();
  #previous?: Promise<Set<unknown>>;
  readonly #tell: (text: string) => void;
  readonly #lock: LockManager;
  readonly #wait: typeof sleep;
  readonly #noticeMs: number;
  readonly #lockMs: number;
  readonly owner: string;
  readonly mark: string;

  constructor(owner: string, mark: string, journal: Journal, call: Call, active: () => boolean,
    tell: (text: string) => void, lock: LockManager = navigator.locks, wait: typeof sleep = sleep, noticeMs = 10_000, lockMs = 30_000) {
    this.#noticeMs = noticeMs;
    this.#lockMs = lockMs;
    this.owner = owner; this.mark = mark;
    this.#journal = journal; this.#call = call; this.#active = active;
    this.#tell = tell; this.#lock = lock; this.#wait = wait;
  }

  async close(session: string, operation: string): Promise<boolean> {
    const reply = await this.call(commands,{method:"POST",headers:{"content-type":"application/json"},
      body:JSON.stringify({ tag:"close", session, operation })});
    const receipt = decodeCloseResult(await reply.json());
    if (!reply.ok || receipt instanceof Refusal || receipt.tag === "error") {
      this.#tell("Could not take this back. Check the session for earlier delivery.");
      return false;
    }
    const closed = receipt.tag === "closed";
    this.#tell(closed ? "Taken back. It can never run." : "It was already accepted.");
    return closed;
  }

  async call(path: string, init: RequestInit): Promise<Response> {
    const { method, body } = init;
    if (!method || !(typeof body === "string" || (body instanceof Uint8Array && body.buffer instanceof ArrayBuffer)))
      return this.#call(path,init);
    const write: Write = {path, method, body: typeof body === "string" ? body : new Uint8Array(body),
      headers: [...new Headers(init.headers)].filter(([key]) => allowed.has(key))};
    const groupId = group(write);
    const q = message(write.body);
    if (!groupId && !(command(path) && q["tag"] === "lookup")) {
      const reply=await this.#call(path,init);
      if (path==="/v1/handoff" && ledger(reply)===this.mark)
        await this.resends.observe(q,reply).catch(()=>undefined);
      return reply;
    }
    if (this.#changed || (q["operation"] && (await this.#previous)?.has(q["operation"]))) return problem(restored);
    if (this.older && command(path) && q["tag"] === "close") return problem("not accepted: unavailable in this service");
    if (!groupId) {
      // A reload can ask for a receipt before the old tab or our recovery
      // loop finishes the POST. Never turn that gap into a fresh operation.
      while (!this.#changed && this.#active()) {
        const pending = (await this.#journal.pending(this.owner)).find(row => command(row.path) &&
          message(row.body)["session"] === q["session"] && message(row.body)["operation"] === q["operation"]);
        if (!pending) break;
        if (pending.check || pending.mark !== this.mark) return problem(restored);
        await this.#recover(pending.lane);
        await this.#wait(250);
      }
      if (!this.#active() || this.#changed) return new Response(null,{status:503});
      const headers = new Headers(init.headers);
      headers.set(header,this.mark);
      return this.#call(path,{...init,headers,signal:AbortSignal.timeout(15000)});
    }
    const { owner, mark } = this;
    const lane = JSON.stringify([owner,mark,groupId]);
    const row:Entry = {...write, id:crypto.randomUUID(), lane, owner, mark};
    if (command(path) || path==="/v1/handoff" || path==="/v1/reviews")
      row.providers=this.resends.capture(path,q,new Headers(write.headers));
    const seen=(init as Observed).observedHold;
    if (validMark(seen)) row.observedHold=seen;
    return this.#track(row.id, this.#lock.request(row.id, async () => {
      const release = releasing(row);
      if (release || holding(row)) {
        // Serialize only journal edits with hold retirement. Never hold this
        // lock over a network call or retry delay.
        const key=scope(row);
        await this.#lock.request(key,async()=>{
          const last=this.#journal.hold(key);
          if (release && last && follows(last,release)) bind(row,last);
          await this.#journal.add(row);
        });
      } else await this.#journal.add(row);
      await this.#recover(lane, row.id);
      return this.#run(row,true);
    }));
  }

  async resume(): Promise<void> {
    const reading = this.#journal.pending(this.owner);
    this.#previous = reading.then(rows => new Set(rows.filter(row => row.mark !== this.mark)
      .map(row => message(row.body)["operation"])));
    if ((await this.#previous).size) this.#tell(restored);
    if (this.onDecision) await this.showPrevious();
    const pending = await reading;
    for (const lane of new Set(pending.filter(row => row.mark === this.mark && !row.check).map(row => row.lane)))
      void this.#recover(lane).catch(() => this.#tell("Check device storage. Sending is waiting."));
  }

  // Reconnects and receipt lookups share this page's sender, including
  // while it waits for another tab. They must never time out our own lock.
  readonly #local = new Map<string, Promise<unknown>>();
  async #track<T>(id: string, work: Promise<T>): Promise<T> {
    this.#local.set(id,work);
    try { return await work; }
    finally { this.#local.delete(id); }
  }

  // A suspended browser can keep its Web Lock even when its timers stop.
  // Only ordinary prompts can be taken over. Change the local lock key in
  // place, retaining the operation, ledger, queue position and any Take back.
  async #promptLock(head: Entry, run: () => Promise<void>): Promise<void> {
    if (!command(head.path) || message(head.body)["tag"] !== "prompt")
      return this.#lock.request(head.id, run);
    const local = this.#local.get(head.id);
    if (local) { await local; return; }
    return this.#track(head.id,this.#acquire(head,run));
  }

  async #acquire(head: Entry, run: () => Promise<void>): Promise<void> {
    const signal = AbortSignal.timeout(this.#lockMs);
    let acquired = false;
    try {
      await this.#lock.request(head.id, {signal}, async () => {
        acquired = true;
        await run();
      });
    } catch (error) {
      if (acquired || !signal.aborted) throw error;
      if (!this.#changed && this.#active()) await this.#journal.rekey(head);
    }
  }

  // Wait only for predecessors. If their tab goes away, this one owns
  // the Web Lock next and checks the committed head before sending.
  async #recover(lane: string, until?: string): Promise<void> {
    while (!this.#changed && this.#active()) {
      const first = await this.#journal.first(lane);
      if (!first || first.id === until) return;
      await this.#promptLock(first, async () => {
        // Another tab can persist Take back without changing the entry ID.
        const head = await this.#journal.first(lane);
        if (head?.id !== first.id) return;
        const answer = await this.#run(head);
        if (!answer.ok && answer.status!==503 && !this.#changed && this.#active() &&
            (await answer.json().catch(() => undefined))?.rule !== takenBack)
          this.#tell("Check the session. A waiting change was refused.");
      });
    }
  }

  async #before(row: Entry): Promise<Entry> {
    // The previous tab may have closed. Take over only earlier holds,
    // never any row added after this Resume, even after a reload.
    while (this.#active() && !this.#changed) {
      const rows=await this.#journal.pending(this.owner);
      const at=rows.findIndex(r=>r.id===row.id);
      const current=rows[at];
      if (!current) throw Error("Missing change");
      const prior=rows.slice(0,at).find(r=>holding(r) && scope(r)===scope(row));
      if (!prior) return current;
      const earlier=rows.find(r=>r.lane===prior.lane)!;
      await this.#promptLock(earlier,async()=>{
        const head=await this.#journal.first(prior.lane);
        if (head?.id===earlier.id) await this.#run(head);
      });
    }
    return row;
  }

  async #held(row:Entry,mark:Hold["mark"]):Promise<void> {
    const key=scope(row);
    await this.#lock.request(key,async()=>{
      const rows=await this.#journal.pending(this.owner);
      const at=rows.findIndex(r=>r.id===row.id);
      if (at<0) return;
      const last=receipt(mark,row.observedHold,message(row.body)["tag"]==="stop",this.#journal.hold(key));
      // These entries cannot have been sent yet. Persist the exact body
      // before retiring their predecessor, so a cut cannot rebind a retry.
      for (const later of rows.slice(at+1)) {
        if (!releasing(later) || scope(later)!==key) continue;
        bind(later,last);
        await this.#journal.update(later);
      }
      this.#journal.hold(key,last);
      await this.#journal.remove(row.id);
    });
  }

  async #run(row: Entry, pressed=false): Promise<Response> {
    const {tag,session,operation,text,content}=message(row.body);
    if (!command(row.path) || tag!=="prompt" || typeof session!=="string" ||
        typeof operation!=="string" || typeof text!=="string") {
      let told=false;
      return this.#repeat(row,async(path,init)=>{
        const reply=await this.#call(path,init);
        if (reply.status===507 && !told) { told=true; this.#tell(delayReason(reply)); }
        return reply;
      },pressed);
    }
    let visible=false, finished=false;
    let reason="Waiting for a reply from the service.";

    let stopping=row.refusal?.text===cancel;
    const show=()=>{
      if (finished || this.#changed || !this.#active()) return;
      visible=true;
      this.onSlow?.(row.id,{session,operation,text,files:Array.isArray(content)?content.length:0,
        reason,stopping:stopping || !!row.refusal,stop});
    };
    const stop=async()=>{
      if (finished || this.#changed || !this.#active() || row.refusal) return;
      if (this.older) {
        this.#tell("This service cannot take a message back. Sending continues.");
        return;
      }
      // From here on, even after reload, finish close before deciding
      // whether this message was taken back or had already been accepted.
      if (!await this.#journal.takeBack(row).catch(() => false)) {
        this.#tell("Could not save Take back. Check the conversation before sending again.");
        return;
      }
      stopping=true;
      row.refusal={status:409,text:cancel};
      show();
    };
    const timer=setTimeout(show,stopping?0:this.#noticeMs);
    const update=(why:string)=>{
      if (reason===why) return;
      reason=why;
      if (visible) show();
    };
    try {
      const result=await this.#repeat(row,async(path,init)=>{
        if (!stopping && row.refusal?.text === cancel) {
          stopping=true;
          show();
        }
        try {
          const reply=await this.#call(path,init);
          update(delayReason(reply));
          return reply;
        } catch(error) {
          update("The connection was interrupted.");
          throw error;
        }
      });
      if (stopping && this.#active() && !this.#changed) {
        if (result.ok) this.#tell("It was already accepted.");
        else if (result.status===409 && (await result.clone().json().catch(()=>undefined))?.rule===takenBack)
          this.#tell("Taken back. It can never run.");
        else this.#tell("Could not confirm Take back. Check the conversation before sending again.");
      }
      return result;
    } finally {
      finished=true;
      clearTimeout(timer);
      if (visible) this.onSlow?.(row.id);
    }
  }

  async #repeat(row:Entry, call:Call, pressed=false):Promise<Response> {
    if (releasing(row) || afterOwn(row)) row=await this.#before(row);
    const q = message(row.body), tag=q["tag"];
    // Only this lock owner can spend the press. Recovery has no press,
    // including when another tab died before it got the first answer.
    const repeat = command(row.path) || row.path==="/v1/handoff" || row.path==="/v1/reviews"
      ? mayRepeat(row.path,q,row.providers ?? this.resends.capture(row.path,q,new Headers(row.headers))) : true;
    const unconfirmed = async () => {
      if (!this.#active() || this.#changed) return new Response(null,{status:503});
      this.#tell("Action not confirmed. Check the session before pressing again.");
      await this.#journal.remove(row.id);
      return new Response(null,{status:503});
    };
    if (!repeat && !pressed) return unconfirmed();
    const limit = tag === "stop" || tag === "pause" || tag === "close" || row.path.endsWith("/stop") ? 4 : 3;
    for (let delay = 125; !this.#changed && this.#active(); delay = Math.min(delay * 2, 5000)) {
      if (tag === "prompt") {
        const head = await this.#journal.first(row.lane);
        if (head?.id !== row.id || this.#changed || !this.#active()) return new Response(null,{status:503});
        if (head.refusal) row.refusal = head.refusal;
      }
      let result: Response | undefined;
      const busy=row.busy;
      if (this.#sending < limit) {
        this.#sending++;
        try { result = await settleRefusal(call,row,this.#journal,()=>this.older); } catch { /* Lost answer. */ }
        finally { this.#sending--; }
        if (!repeat && !result) return unconfirmed();
      }
      if (result) {
        if (result.status === 409 && (await result.clone().json().catch(() => undefined))?.rule === restored) {
          this.#changed = true;
          this.#tell(restored);
          this.onRestore?.();
        } else if (row.fromRestore && !result.ok) {
          row.check = "Could not confirm the new send. Check this session first.";
          row.lane = JSON.stringify([this.owner,this.mark,"check:"+row.id]);
          await this.#journal.update(row);
          await this.showPrevious();
        } else {
          const mark=result.headers.get("matrix-pause-mark");
          if (result.ok && holding(row) && validMark(mark)) await this.#held(row,mark);
          else await this.#journal.remove(row.id);
        }
        if (result.status === 409 && (await result.clone().json().catch(() => undefined))?.rule?.startsWith("Session deleted"))
          this.#tell("Session deleted or unavailable. Check earlier delivery before sending again.");
        return result;
      }
      if (this.#active()) await this.#wait(row.busy !== busy && releasing(row) ? 300 : delay);
    }
    return new Response(null,{status:503});
  }
}

export class BrowserJournal implements Journal {
  hold(key:string,value?:Hold):Hold|undefined {
    try {
      if (value) localStorage.setItem(key,JSON.stringify(value));
      const last=JSON.parse(localStorage.getItem(key) ?? "null");
      if (validMark(last?.mark) && Array.isArray(last.prior) && last.prior.every(validMark) && typeof last.stop==="boolean") return last;
    } catch { /* A stale tab will receive a refusal. */ }
    return;
  }
  async #use<T>(fn: (s: IDBObjectStore) => IDBRequest<T>): Promise<T> {
    // WebKit can leave an open without an answer until the next one.
    const db = await openWaiting().catch(() => openWaiting());
    try {
      return await new Promise<T>((resolve,reject) => {
        const tx = db.transaction("waiting","readwrite",{durability:"strict"});
        const request = fn(tx.objectStore("waiting"));
        tx.oncomplete = () => resolve(request.result);
        tx.onabort = () => reject(tx.error);
      });
    } finally { db.close(); }
  }
  // The original page can commit an offline prompt before Delivery sees
  // it. Serialize the press with add, with no copy of the prompt or new send.
  async withdraw(owner: string, mark: string, session: string, operation: string): Promise<void> {
    const lane = JSON.stringify([owner,mark,session]);
    await this.#use(s => {
      const scan = s.index("lane").openCursor(lane);
      let found = false;
      scan.onsuccess = () => {
        const cursor = scan.result;
        if (!cursor) {
          if (!found) s.put(true,stopKey(owner,mark,session,operation));
          return;
        }
        const row: unknown = cursor.value;
        if (valid(row) && command(row.path)) {
          const q = message(row.body);
          if (q["tag"] === "prompt" && q["operation"] === operation) {
            cursor.update({...row,refusal:{status:409,text:cancel}});
            found = true;
          }
        }
        cursor.continue();
      };
      return scan;
    });
  }
  async add(row: Entry): Promise<void> {
    await this.#use(s => {
      const count = s.index("owner").count();
      count.onsuccess = () => {
        if (count.result >= (["stop","close"].includes(String(message(row.body)["tag"])) ? 512 : 508)) s.transaction.abort();
        else {
          const q = message(row.body);
          if (!command(row.path) || q["tag"] !== "prompt") return void s.add(row);
          const key = stopKey(row.owner,row.mark,q["session"],q["operation"]);
          addPrompt(s,key,row,cancel);
        }
      };
      return count;
    });
    // The composer can recover a navigation before this commit. Once
    // committed, this journal alone owns repeats of the exact request.
    const q = message(row.body);
    if (command(row.path) && q["tag"] === "prompt" && typeof q["session"] === "string" && typeof q["operation"] === "string") {
      const key = submitKey(q["session"], q["operation"]);
      if (localStorage.getItem(key) === "waiting:" + row.mark) localStorage.setItem(key,"1");
    }
  }
  async #edit(index: "lane" | "id", key: string, change: (live: Entry) => Entry | undefined): Promise<boolean> {
    let changed = false;
    await this.#use(s => {
      const entry = s.index(index).openCursor(key);
      entry.onsuccess = () => {
        const cursor = entry.result;
        const live: unknown = cursor?.value;
        if (!cursor || !valid(live)) return;
        const next = change(live);
        if (next) {
          cursor.update(next);
          changed = true;
        }
      };
      return entry;
    });
    return changed;
  }
  async rekey(head: Entry): Promise<void> {
    await this.#edit("lane",head.lane,live =>
      live.id === head.id && live.mark === head.mark && live.owner === head.owner &&
      live.body === head.body && !live.check ? {...live,id:crypto.randomUUID()} : undefined);
  }
  takeBack(row: Entry): Promise<boolean> {
    return this.#edit("lane",row.lane,live => takeBackHead(live,row));
  }
  async update(row: Entry, accepted = false): Promise<void> {
    await this.#edit("id",row.id,live => journalUpdate(live,row,accepted));
  }
  async remove(id: string): Promise<void> {
    await this.#use(s => {
      const key = s.index("id").getKey(id);
      key.onsuccess = () => { if (key.result !== undefined) s.delete(key.result); };
      return key;
    });
  }
  async pending(owner: string): Promise<Entry[]> {
    const rows: unknown[] = await this.#use(s => s.index("owner").getAll(owner));
    return rows.filter(valid);
  }
  async first(lane: string): Promise<Entry | undefined> {
    const row: unknown = await this.#use(s => s.index("lane").get(lane));
    if (row === undefined || valid(row)) return row;
    throw new Error("Unreadable waiting change");
  }
}

function valid(value: unknown): value is Entry {
  if (!record(value)) return false;
  const {id,lane,owner,mark,path,method,headers,body} = value;
  if (typeof id !== "string" || typeof owner !== "string" || typeof mark !== "string" ||
    !/^[a-f0-9]{24}$/u.test(mark) || typeof path !== "string" || typeof method !== "string" ||
    !(typeof body === "string" || (body instanceof Uint8Array && body.buffer instanceof ArrayBuffer)) ||
    !Array.isArray(headers) || !headers.every(h=>Array.isArray(h) && h.length===2 &&
      typeof h[0]==="string" && allowed.has(h[0]) && typeof h[1]==="string")) return false;
  const write = {path,method,headers,body:typeof body==="string"?body:new Uint8Array(body)};
  const name = group(write);
  if (value["check"]) return value["fromRestore"] === true && typeof value["check"] === "string" &&
    lane === JSON.stringify([owner,mark,"check:"+id]);
  return !!name && (lane === JSON.stringify([owner,mark,name]) ||
    lane === JSON.stringify([owner,mark,group(write,true)]) ||
    // Written by an earlier page, which sent one file after the other.
    (method === "PUT" && lane === JSON.stringify([owner,mark,"upload:"+String(group(write,true))])));
}
