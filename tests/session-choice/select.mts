// Which conversation is open and which one a prompt reaches. The page is the
// assembled old-off build, the service is a small stand-in with a list that can
// be held back. Only commands that arrive at the stand-in count as sent.
import { runInNewContext } from "node:vm";
import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { createHash, X509Certificate } from "node:crypto";
import { mkdtemp, readdir, readFile, rm } from "node:fs/promises";
import { createSecureServer } from "node:http2";
import type { ServerResponse } from "node:http";
import { tmpdir } from "node:os";
import { extname, join, normalize } from "node:path";
import { text as readText } from "node:stream/consumers";
import { brotliDecompressSync, gzipSync } from "node:zlib";
import { chromium, webkit, type BrowserContext, type Locator, type Page, type Request as Asked } from "playwright";
import { answerAll, asking, freeText, Questions, readWhole, starts } from "./answers.mts";
import { gaps, gap as deliveryGap, pending as pendingPrompts } from "./gap.mts";
import { CLOCK, every, follow, pause, serving, time, workerClock, withProgram } from "./clock.mts";
import { Arrangement } from "./folders.mts";
import { lastParagraph, longText, Translator } from "./translator.mts";

type Json = Readonly<Record<string, unknown>>;
const record = (value: unknown): value is Json =>
  typeof value === "object" && value !== null && !Array.isArray(value);
interface Prompt {
  readonly operation: string;
  readonly text: string;
}
const newest = process.env["PAGE"] ?? "";
assert(newest !== "", "PAGE is the assembled page directory");
/** An earlier assembled page. The cases with an update need it. */
let before = process.env["PAGE_BEFORE"];
const transition = process.env["BUNDLE_TRANSITION"];
/** The page checks its files (next/install/bundle). */
const bundle = process.env["BUNDLE_TEST"] === "1";
const scenarios = ["unlisted", "stored", "damaged"];
let fault = "";
let dist = newest;
const results = process.env["RESULTS"];
const rounds = Number(process.env["ROUNDS"] ?? "2");

const sessions = new Map<string, Prompt[]>();
/** What an agent said, one message each, beside the prompts. */
const replies = new Map<string, readonly string[]>();
let asks = new Questions();
let commands: Json[] = [];
const checks: Json[] = [];
let requests: string[] = [];
const shellBytes: number[] = [];
let held = 0;
// Release the list only after the attempted press, even on a slow browser.
let createArrival: PromiseWithResolvers<void> | undefined;
let createAnswer: PromiseWithResolvers<void> | undefined;
let uploadRefusal: PromiseWithResolvers<void> | undefined;
let unpinned = false;
let addOnConnect = false;
let busyTail: "saved" | "question" | undefined;
let extended = false;
let awayEnd = 0;
let tailGate: PromiseWithResolvers<void> | undefined;
let listGate: PromiseWithResolvers<void> | undefined;
let projectsGate: PromiseWithResolvers<void> | undefined;
/** The edge alone answers for the list of offers. It counts from one. */
let projectsBad = 0;
/** How long the next answer of the service takes, like on a slow mobile line. */
let slow: (() => number) | undefined;
/** What this service offers. An older one offers nothing of it. */
let offers = new Set<string>();
const hiddenForm = JSON.parse(await readFile(new URL("../../next/gui/fixture/forms.json", import.meta.url), "utf8"))[0].request;
const lostAttempt = "a".repeat(64);
const queuedReason="End is queued. Your background work is still running. Let it finish or stop it yourself. If the worker stays stuck, ask the operator to check it. Do not resend the prompt.";
let recovering: "lost" | "ended" | undefined;
let installedExtension = false;
/** What the person answered to the extension that an agent asks for. */
let installAnswers: Json[] = [];
const installAsked = (): boolean => offers.has("installAsk") && !(installAnswers.length > 1);
/** Fields of a still newer service, which this page does not know. */
const later = (): Json => (offers.has("later") ? { later: { tag: "new" } } : {});
const modes = [
  { value: "read-only", name: "Read-only" },
  { value: "workspace-write", name: "Workspace access" },
  { value: "agent", name: "Auto review" },
  { value: "agent-full-access", name: "Full access", default: true },
];
/** Offers for every session alike which the page reads by the same name. */
const wide = ["info", "drafts", "hibernate", "mute", "folders", "fork", "undo", "delete_permanently", "empty_trash"];
const area = ["activity", "side_questions", "conversation_pages", "conversation_branches", "message_document", "work_tabs", "documents"];
/** Each copy, where it comes from and the first position it does not have. */
const copies = new Map<string, { readonly session: string; readonly before: number }>();
/** The answer to the next fork is lost after it was stored. */
let loseFork = false;
const forkReceipts = new Map<string, string>();
let arranged = new Arrangement();
/** Every change of it that was asked for, also a repeated one. */
let arranges = 0;
const chosenModes = new Map<string, string>();
/** Sessions whose program runs on another Machine than their files. */
const distant = new Set<string>();
const titles = new Map<string, string>();
const trashed = new Map<string, number>();
/** Texts kept with a session for every device. */
/** Which move to the Trash it was. No number comes twice. */
const moves = new Map<string, number>();
// A parent relation alone never places a session in another move's confirmation.
const trashRoots = new Map<number, number>();
/** How often something in it was written since. */
const contents = new Map<string, number>();
const move = (id: string, at = time()): number => {
  moveCount += 1;
  moves.set(id, moveCount);
  trashed.set(id, at);
  return moveCount;
};
let moveCount = 0;
/** Plans that ended, by their operation. */
const plans = new Map<string, Json>();
/** Deleted for good, and the sessions that something keeps in Trash. */
const erased = new Set<string>();
const kept = new Map<string, string>();
let retention = { revision: 0, days: 30 };
/** The answer to the next deletion is lost after it was done. */
let loseErase = false;
const asleep = new Set<string>();
const muted = new Set<string>();
/** Drafts by session. A repeated operation stores nothing new. */
const drafted = new Map<string, Map<string, string>>();
const draftTexts = (id: string): string[] => [...(drafted.get(id)?.values() ?? [])];
let pushChoices: Json = {};
let sideRequest: Json | undefined;
/** Whether a conversation with an expired cache starts afresh, here and for all. */
let renews: { revision: number; values: Json; choice: boolean | null } = { revision: 0, values: {}, choice: null };
const renewalValues = { enabled: true, min_context_tokens: 80000, idle_minutes: { antigravity: 60, codex: 240 } };
const cacheView = (session: string, provider: string): Json => {
  const usual = provider === "antigravity" ? 60 : 240;
  const enabled = renews.choice ?? renews.values["enabled"] === true;
  const idle = 5 * 3_600_000;
  const turn = { turn_end_seq: 1, occurred_at_ms: time() - idle, model: null, stop_reason: "end_turn", prompt_origin: "human", idle_gap_ms: null,
    new_worker: false, renewed: false, compacted: false, usage_observed: true, inclusive_input_tokens: 90000, cached_read_tokens: 81000, cache_write_tokens: null,
    uncached_input_tokens: 9000, other_uncached_input_tokens: null, output_tokens: 10, reasoning_tokens: null, cached_input_share: 0.9 };
  const totals = { total_turns: 1, eligible_turns: 1, observed_usage_turns: 1, observed_cache_turns: 1, observed_cache_write_turns: 0, renewed_turns: 0, compacted_turns: 0,
    inclusive_input_tokens: 90000, output_tokens: 10, reasoning_tokens: null, observed_cache_input_tokens: 90000, cached_read_tokens: 81000, uncached_input_tokens: 9000,
    cache_write_tokens: null, other_uncached_input_tokens: null, cached_input_share: 0.9, uncached_input_share: 0.1 };
  const policy = { enabled, idle_minutes: usual, min_context_tokens: 80000, session_override: renews.choice };
  const coverage = { accounting_source: "worker", granularity: "turn", backfill_complete: true, oldest_fact_ms: turn.occurred_at_ms, newest_fact_ms: turn.occurred_at_ms, usage_coverage_ratio: 1, cache_coverage_ratio: 1 };
  return {
    metrics: { session_id: session, provider, provider_account_id: "fixture", totals, by_model: [], recent_turns: [turn], coverage,
      capabilities: { telemetry_level: "turn", observed_cache_read: true, observed_cache_write: false, supports_idle_rollover: true, policy_restricted: false, supports_gateway_keepalive: false, keepalive_capability_status: "unsupported", rollover_restriction: null },
      strategy: { effective_mode: enabled ? "rollover" : "off", rollover: { ...policy, availability: "available", supported: true, policy_restricted: false, inherited: renews.choice === null, recommended_idle_minutes: usual, due: enabled, restriction: null },
        gateway_keepalive: { supported: false, enabled: false, handoff_supported: false } },
      idle_ms: idle, model_idle_ms: idle, context_used: 90000, context_stale: false, active_turn: false, pending_work: false, dormant: true, cache_impact_policy: { preserving_options: [], breaking_options: [] } },
    renewal: { policy, context_used: 90000, context_stale: false, idle_ms: idle, due: enabled, dormant: true, pending_work: false, keepalive_handoff_supported: false, recommended_idle_minutes: usual,
      policy_restricted: false, restriction: null, cold_resume_estimate: { likely_cold: true, threshold_minutes: usual, context_tokens: 90000, context_stale: false }, renewal_blocked_by: enabled ? null : "disabled" },
  };
};
let pushRefuses = false;
/** The session with a running turn, which only a stop ends. */
let running: string | undefined;
/** The service takes prompts and answers none of them. */
let lost = false;
let forkCut: "before" | "after" | "unknown" | undefined;
let commandFailure: "before" | "after" | "refused" | undefined;
/** The session whose worker did not start, and what is known about it. */
let failedStart: { readonly id: string; readonly start: Json } | undefined;
/** Sends that the service holds back until a person presses Retry. */
const unsent = new Map<string, string>();
/** What still holds the moved account. Empty when the list has no such account. */
const moved = new Set<string>();
/** Sessions whose worker has named its commands. */
const named = new Set<string>();
/** Sessions that are calls of the first one, and how each stands. */
const called = new Map<string, string>();
/** A call carries the service's own number where a transcript names it. */
const callNumber = (id: string): string => "c-" + (offers.has("callRows") && id === "n-open" ? (offers.has("callRounds") ? "e6" : "d5").repeat(32) : id);
const firstRound = "c-" + "d5".repeat(32);
/** What a session records while it starts a call and reads it too early. */
function startedCall(): Json[] {
  const answer = (value: unknown): Json => ({ result: { content: [{ type: "text", text: JSON.stringify(value) }], structuredContent: null, _meta: null }, error: null });
  const call = firstRound;
  const tool = (id: string, name: string, args: Json): Json => ({ sessionUpdate: "tool_call", toolCallId: id, title: "mcp.matrix." + name,
    kind: "execute", status: "in_progress", rawInput: { server: "matrix", tool: name, arguments: args } });
  return [
    tool("start", "matrix_execute", { action: "review.start", operation: "op-review", arguments: { focus: "Check" } }),
    ...(offers.has("callAnchor") ? [{ sessionUpdate: "cowboy_call_anchor", callId: call, requestId: call,
      origin: { kind: "mcp", action: "review.start", operation: "op-review" } }] : []),
    { sessionUpdate: "tool_call_update", toolCallId: "start", status: "completed", rawOutput: answer({ state: "ok", value: { call_id: call, state: "running" } }) },
    tool("read", "matrix_read", { code: `return await matrix.calls.result("${call}", {chars: 12000});` }),
    { sessionUpdate: "tool_call_update", toolCallId: "read", status: "failed",
      rawOutput: answer({ state: "error", error: { code: "not_ready", message: "the call is still running or queued" } }) },
    ...(offers.has("callRounds") ? [
      tool("again", "matrix_execute", { action: "calls.continue", operation: "op-again", arguments: { call, text: "Once more" } }),
      ...(offers.has("callAnchor") ? [{ sessionUpdate: "cowboy_call_anchor", callId: callNumber("n-open"), requestId: callNumber("n-open"),
        origin: { kind: "mcp", action: "calls.continue", operation: "op-again" } }] : []),
      { sessionUpdate: "tool_call_update", toolCallId: "again", status: "completed", rawOutput: answer({ state: "ok", value: { call_id: callNumber("n-open"), state: "running" } }) },
    ] : []),
  ];
}
/** Every file search, and what the Machine does with it. */
let searches: Json[] = [];
/** Every look at a checkout: [address, path]. */
let looks: (readonly [string, string])[] = [];
let machine: "here" | "away" | "silent" = "here";
/** The file that the agent of n-second asked last to show. */
let agentShows: Json | undefined;
const pixel = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg==";
const checkout: Readonly<Record<string, Json>> = {
  "README.md": { text: "# Read this\n\nSee [the code](src/main.rs).\n\n<script>document.title='ran'</script>\n" },
  "page.html": { text: "<script>document.title='ran'</script>plain markup\n" },
  "dot.png": { text: pixel, media: "image/png" },
  "src/main.rs": { text: "fn main() {}\n".repeat(60) },
};
const pages = new Set<ServerResponse>();
/** The person's sign-in, and what the fake issuer does with the next one. */
let signedIn = true;
/** Packed bytes per second for the files of the page, as over a mobile line. */
let rate: number | undefined;
/** The slow line of the update cases, and how long an answer takes there. */
const RATE = Number(process.env["RATE"] ?? "35000");
const LATENCY = Number(process.env["LATENCY"] ?? "300");
/** Every such block of a slow line is lost once and comes 400 ms later. */
const LOSS = Number(process.env["LOSS"] ?? "0");
let blocks = 0;
let latency: number | undefined;
/** Compressed bytes and answers per file on the slow line. */
const lineBytes = new Map<string, [number, number]>();
let free = 0;
/** The connection is cut when the page asks for one of these files. */
let cutAt: { readonly file: RegExp; times: number; readonly after: number; readonly returned?: Promise<void> } | undefined;
/** These files get no answer, or an error, for a number of times. Later: one
 *  answer that no browser keeps comes first. */
let gap: { readonly file: RegExp; times: number; readonly how: "silent" | "refused" | "later" } | undefined;
let unreachable = false;
/** The line is cut, and what is asked over it never gets an answer. */
let hanging: boolean | "all but the sign-in" = false;
/** The next prompt is cut on its way and never reaches the service. */
let dropped = false;
const cuts: Json[] = [];
let beats: (() => void) | undefined;
/** As the service does on every open watch. */
function beat(ms: number): void {
  beats = every(ms, () => {
    for (const watcher of pages) watcher.write(JSON.stringify(later()) + "\n");
  });
}
let issuer: "approve" | "cancel" = "approve";
/** Changes of this device's push address. */
let devices: Json[] = [];
let at = time() - 60_000;
const history = (id: string): string => "History of " + id + (process.env["CHINESE"] || offers.has("chinese") ? " 先读中文内容，再看**重点**。" : "");

function contextDisplay() {
  const digest = "sha256:" + "1".repeat(64);
  return {
    version:"1.0.0", publisher:"fixture", package_digest:digest, contract_fingerprint:digest, sdk_version:"3.11.0", schema:2,
    display:{name:"Codex",vendor:"Fixture",summary:"Fixture worker",accent:"#445566",secondary_accent:"#667788",logo_asset:"logo",icon_asset:"icon"},
    assets:["logo","icon","loading"].map(role=>({role,id:role,media_type:"image/svg+xml",digest,accessible_label:role,
      content:{kind:"vector_path",view_box:"0 0 1 1",path:"M0 0"}})),
    compatibility:{min_controller_contract:2,max_controller_contract:2,min_machine_contract:4,max_machine_contract:4,
      ui_component_fingerprint:digest,auth_contract_fingerprint:digest},
  };
}
let reviewerRead = false;
function summary(id: string): Json {
  const prompts = sessions.get(id) ?? [];
  return {
    session: id,
    ...(reviewerRead && (offers.has("reviews") || id === asking) ? {review_model:id===asking?"luna-6-low":"astra-6-3-medium"} : {}),
    ...(offers.has("fork") ? { fork_account: "fixture" } : {}),
    ...(offers.has("automatic_updates") ? {automatic:{enabled:false,revision:0}} : {}),
    ...(offers.has("session_provider_update") ? { update:{current:"1.0.0",version:"2.0.0",source:"old",target:"new",epoch:1,scheduled:false} } : {}),
    ...(offers.has("quota") ? { login_scope:"fixture", context:{used:29621,size:258400,observed_at_ms:at} } : {}),
    ...(offers.has("session_login") ? { login_scope:"fixture" } : {}),
    title: titles.get(id) ?? "Title " + id,
    ...(distant.has(id) ? { split_place: { runtime: "far", files: "fixture" } } : {}),
    provider: distant.has(id) ? "antigravity" : unsent.has(id) ? "claude-code" : offers.has("google") ? "antigravity" : offers.has("pi") ? "matrix-pi-openai" : offers.has("apiKey") ? "matrix-pi-deepseek" : gapProvider(),
    ...(offers.has("unplaced") ? {} : { project: "demo" }),
    created_ms: at + (offers.has("replaced:" + id) ? 1000 : 0) + [...sessions.keys()].indexOf(id),
    changed_ms: at + 5000,
    ...(id !== "n-second" ? {} : offers.has("missingFixture") ? {
      issue: { input_id: "worker:missing:confirm:end:n-second:3", state: "held", reason: "Exit unconfirmed" },
    } : offers.has("workerCheck") ? {
      issue:{input_id:"worker:check:"+lostAttempt,state:"held",reason:"Prompt delivery unknown. Check for an open question."},
      worker:{state:"available",attempt_id:lostAttempt},
    } : recovering === "lost" ? {
      issue: { input_id: "worker:delivery:" + lostAttempt, state: "held", reason: "Prompt delivery unknown. Use Reload to end this worker." },
      worker: { state: "available", attempt_id: lostAttempt },
    } : recovering === "ended" && offers.has("queuedEnd") ? {
      issue:{input_id:"end:n-second:8",state:"held",reason:queuedReason},
    } : recovering === "ended" ? { again: "offered", worker: {state:"ended",attempt_id:lostAttempt} } : {}),
    ...(offers.has("confirmModel") ? { issue:{input_id:"options",state:"waiting",reason:"Waiting for the worker to confirm model and effort before the next prompt."} } : {}),
    ...(offers.has("observe") ? { issue: { input_id: "input", state: "held", reason: "private" } } : {}),
    last: id === failedStart?.id || copies.has(id) || offers.has("emptied:" + id) ? 3 * prompts.length : 1 + (offers.has("presented") && id === presentation.session ? 1 : 0) + (offers.has("addresses") ? 6 : 0) + (offers.has("links") ? 1 : 0) + (offers.has("callRows") && id === "n-first" ? startedCall().length : 0) + (offers.has("fork") ? 8 : 0) + (named.has(id) ? 1 : 0) + 3 * prompts.length + (replies.get(id)?.length ?? 0),
    ...(copies.has(id) ? { forked: copies.get(id) } : {}),
    ...(offers.has("drafts") || drafted.has(id) ? { drafts: draftTexts(id).length } : {}),
    ...(offers.has("files") ? { files: true } : {}),
    ...(offers.has("tree") ? { tree: true } : {}),
    ...(id === "n-second" && agentShows !== undefined ? { shown: agentShows } : {}),
    ...(offers.has("pulls") ? { pulls: true, extensions: true } : {}),
    ...(offers.has("repository") ? { repository: true, worktree: "/trees/" + id } : {}),
    ...(offers.has("changes") ? { changes: true } : {}),
    ...(offers.has("calls") ? { calls: true } : {}),
    ...(offers.has("inspectorResult") && id === "n-done" ? {parent:"n-first",call:{
      id:"c-n-done",purpose:"review",state:"finished",notice:"none",
      selection:{task:"desktop-review-fixture",captured:{path:"src/main.rs",blob:"a".repeat(40),base:"b".repeat(40),commit:"c".repeat(40)}}
    }} : called.has(id) ? { parent: "n-first", call: { id: callNumber(id), ...(reviewerRead && id === "n-done" ? {purpose:"review",preset:"astra-6-3-low"} : {purpose:"task"}), state: called.get(id), notice: "none", ...(called.get(id) === "failed" ? { error: "launch_timeout" } : {}) } } : {}),
    ...(offers.has("commands") ? { commands: named.has(id) ? 2 : 0 } : {}),
    activity: id==="n-second" && recovering==="ended" && offers.has("queuedEnd") ? "stopping" : id === running ? "busy" : offers.has("preparing") ? "starting" : "idle",
    ...(trashed.has(id) ? { trashed_ms: trashed.get(id), trash_version: moves.get(id), trash_content: 1 + (contents.get(id) ?? 0) } : {}),
    ...(trashed.has(id) ? { trash_root: trashRoots.get(moves.get(id) ?? -1) } : {}),
    ...(trashed.has(id) && offers.has("empty_trash") ? { trash_waited_ms: time() - (trashed.get(id) ?? 0) } : {}),
    ...(kept.get(id)?.includes("review") ? { trash_kept: true, trash_kept_reason: kept.get(id) } : {}),
    ...(id === "n-second" && installAsked() ? { installs: 1 } : {}),
    ...(offers.has("hiddenForm") && id === "n-second" ? { last: 2, approvals: 1 } : { approvals: 0 }),
    questions: 0,
    ...((id === "n-second" && offers.has("manualPause")) || offers.has("paused:" + id) ? { paused: true } : {}),
    queued: (id === running && offers.has("pending")) || (id === "n-second" && offers.has("manualPause")) ? 1 : 0,
    start: id === failedStart?.id ? failedStart.start : { tag: "ready" },
    ...(asleep.has(id) ? { worker: { attempt_id: "a", state: "ended" } } :
      offers.has("activity") ? { worker: { attempt_id: offers.has("queuedEnd") ? lostAttempt : "w", state: offers.has("queuedEnd") && recovering==="ended" ? "ending" : "available" } } : {}),
    ...(muted.has(id) ? { muted: true } : {}),
    ...(unsent.has(id)
      ? { issue: { input_id: "unsent:" + (unsent.get(id) ?? ""), state: "held", reason: "Not sent. Press Retry to send it once." } }
      : {}),
    options: [{ id: "mode", name: "Mode", type: "select", currentValue: "agent-full-access", options: modes }],
    ...(offers.has("mode") ? { mode: chosenModes.get(id) ?? "agent-full-access" } : {}),
    ...(id === asking ? { last: transcript(id)["last"], ...asks.counts } : {}),
    ...(offers.has("steer") && id === running ? { steer: { prompt: "p-running", ...later() } } : {}),
    ...(offers.has("liveTurn") && id === running ? {
      steer: { prompt: "p-running", target: { worker_epoch: "w", turn_id: titles.has(id) ? "second" : "first" } },
    } : {}),
    ...later(),
    ...(busyTail && id === "n-second" ? {
      last: extended ? (awayEnd || 27) : 22, approvals: extended && busyTail === "question" ? 1 : 0,
    } : {}),
  };
}
const presentation = {
  id:"n-pin-example",session:"n-second",first:2,last:2,created:1,title:"Workspace plan",digest:"a".repeat(64),
  presentation:{path:"notes/plan.md",agent_title:true,feedback:true,revision:"Snapshot",summary:"Please review"},
};
let snapshotText = "# Reading plan\n\nFirst paragraph";
function transcript(id: string, after = 0, limit = 128, before = Infinity): Json {
  const events: Json[] = [];
  function put(event: unknown, prompt?: string): void {
    const position = events.length + 1;
    const frame = {
      type: "worker_event",
      session_id: id,
      worker_epoch: "w",
      runtime_seq: position,
      event,
    };
    events.push({
      position,
      frame: JSON.stringify({ type: "runtime", frame }),
      ...(prompt === undefined ? {} : { prompt }),
    });
  }
  const say = (sessionUpdate: string, text: string): Json => ({
    event: "update",
    update: { sessionUpdate, content: { type: "text", text } },
  });
  if (id === failedStart?.id) return { events, first: 0, last: 0 };
  if (busyTail && id === "n-second") {
    put(say("agent_message_chunk", history(id)));
    while (events.length < (extended ? (awayEnd || 27) : 22)) {
      const n = events.length + 1;
      if (n === 24 && busyTail === "question") {
        put({ event: "permission_request", request_id: "review", tool_call: { toolCallId: "t1", title: "cargo test", kind: "execute" },
          options: [{ optionId: "allow", name: "Allow once", kind: "allow_once" }, { optionId: "deny", name: "Reject", kind: "reject_once" }] });
      } else put(say("agent_message_chunk", `\n\nCHUNK${n}. ` + "visible ".repeat(awayEnd ? 60 : n > 22 ? 500 : 4)));
    }
    const end = Math.min(events.length, before - 1);
    return { events: after ? events.slice(after, after + limit) : events.slice(Math.max(0, end - limit), end),
      first: 1, last: events.length };
  }
  if (!copies.has(id) && !offers.has("emptied:" + id)) put(say("agent_message_chunk", offers.has("replaced:" + id) ? "Another history" : history(id)));
  if (offers.has("cache") && id === "n-second") {
    put({ event: "update", update: { sessionUpdate: "context_rolled_over", at, idleMs: 5 * 3_600_000, contextUsed: 90000 } });
    put(say("agent_message_chunk", "After the rest"));
  }
  if (offers.has("hiddenForm") && id === "n-second") put(hiddenForm);
  if (!copies.has(id) && !offers.has("emptied:" + id) && offers.has("presented") && id === presentation.session) {
    put({event:"presentation"});
    events[events.length-1]={...events.at(-1),card:presentation};
  }
  for (const turn of offers.has("fork") && !copies.has(id) ? ["1", "2"] : []) {
    put({ event: "turn_started", turn_id: turn, command_id: turn });
    put(say("user_message_chunk", "Question " + turn), turn);
    const content = { type: "text", text: `Answer ${turn} of ${id}` };
    put({ event: "update", update: { sessionUpdate: "agent_message_chunk", messageId: "m-" + turn, content } });
    put({ event: "turn_ended", turn_id: turn, stop_reason: "end_turn" });
  }
  if (named.has(id))
    put({
      event: "update",
      update: {
        sessionUpdate: "available_commands_update",
        availableCommands: [...(offers.has("quota") ? ["compact"] : []), "logout", "status", "$mine"].map((name) => ({ name, description: "About " + name })),
      },
    });
  if (offers.has("links"))
    put(say("agent_message_chunk", `\n\nSee [the code](/srv/trees/${id}/src/main.rs:12), [the guide](README.md) and [the host](/etc/hosts).`));
  if (offers.has("addresses")) {
    put(say("agent_message_chunk", "\n\n" + [
      "Plain https://docs.example.invalid/" + "long-part/".repeat(24) + "end?with=" + "value".repeat(20),
      "Named [the manual](https://docs.example.invalid/manual)",
      "Masked [https://bank.example.invalid](https://other.example.invalid/take)",
      "Script [run this](javascript:document.title='ran')",
      "Editor [open in editor](vscode://file/etc/hosts)",
      "Data [a page](data:text/html,hello)",
      "Section [below](#details)",
      "Clone git@code.example.invalid:team/tool.git",
      "Mail someone@example.invalid",
      "File [the code](src/main.rs:12)",
    ].join("\n\n") + "\n"));
    put({ event: "turn_started", turn_id: "tool", command_id: "tool" });
    put(say("user_message_chunk", "Look at https://docs.example.invalid/" + "long-part/".repeat(12)), "tool");
    const command = { command: "curl https://docs.example.invalid/" + "long-part/".repeat(12), cwd: "/work" };
    const call = { toolCallId: "address-tool", title: command.command, kind: "execute", rawInput: command };
    put({ event: "update", update: { sessionUpdate: "tool_call", status: "pending", ...call } });
    put({ event: "update", update: { sessionUpdate: "tool_call_update", toolCallId: "address-tool", status: "completed",
      rawOutput: { formatted_output: "See https://docs.example.invalid/" + "long-part/".repeat(12) + "\n/work/src/main.rs:12:3 error\n", exit_code: 0 } } });
    put({ event: "turn_ended", turn_id: "tool", stop_reason: "end_turn" });
  }
  if (offers.has("callRows") && id === "n-first")
    for (const update of startedCall()) put({ event: "update", update });
  if (id === asking) asks.play(put);
  for (const { operation, text } of sessions.get(id) ?? []) {
    put({ event: "turn_started", turn_id: operation, command_id: operation });
    put(say("user_message_chunk", text), operation);
    if (offers.has("answered")) put(say("agent_message_chunk", "Answer to " + text));
    put({ event: "turn_ended", turn_id: operation, stop_reason: "end_turn",
      ...(offers.has("pi") ? { usage: { input_tokens: 12, output_tokens: 2, total_tokens: 14, cached_input_tokens: 0, cache_write_tokens: 0, reasoning_tokens: 0 } } : {}),
    });
  }
  for (const [n, text] of (replies.get(id) ?? []).entries())
    put({ event: "update", update: { sessionUpdate: "agent_message_chunk", messageId: `said-${String(n)}`, content: { type: "text", text } } });
  const end = Math.min(events.length, before - 1);
  return {
    events: after > 0 ? events.slice(after, Math.min(after + limit, end)) : events.slice(Math.max(0, end - limit), end),
    first: Math.min(1, events.length),
    last: events.length,
  };
}
function page(id: string): Json {
  const items: Json[] = (sessions.get(id) ?? []).map(({ operation, text }) => ({
    prompt: operation,
    text,
    state: id === failedStart?.id ? { tag: "kept", reason: "Machine full" } : { tag: "ended", reason: "done" },
  }));
  if (id === "n-second" && offers.has("paidFixture"))
    items.push({ prompt: "p-paid", text: "Keep this paid text", state: { tag: "kept", reason: "Paid prompt not sent." } });
  if (id==="n-second" && recovering==="lost" && offers.has("lostRow")) {
    items.push({prompt:"lost",text:"lose me",state:{tag:"unknown",attempt_id:lostAttempt,link:"offline"}});
    items.push({prompt:"later",text:"third",state:{tag:"waiting",reason:{tag:"queued"}}});
    return {tag:"record",summary:{...summary(id),queued:1},items,queue:{prompts:["later"]}};
  }
  if (offers.has("returnedSteers") && id==="n-first")
    items.push({prompt:"p",text:"start",state:{tag:"ended",reason:"done"},steers:[
      {operation:"no",text:"First",state:"not_delivered"},
      {operation:"maybe",text:"Second",state:"unclear"},
    ]});
  if (offers.has("withdrawnFixture")) {
    items.push({ prompt:"gone", moved:false, text:"Removed", state:{tag:"kept",reason:"Removed from the queue by a person."} });
    items.push({ prompt:"saved", text:"Recoverable", state:{tag:"kept",reason:"Machine full"} });
  }
  if (called.has(id)) items.push({ prompt: "p-" + id, text: "Look", state: { tag: "delivered", reply: "Reply of " + id } });
  if (id === asking) return { tag: "record", summary: summary(id), items: [asks.item()], queue: { prompts: [] } };
  if (offers.has("duringDispatch") && id === "n-first") {
    items.push({prompt:"q-one", text:"Queued original", state:{tag:"unknown", attempt_id:"attempt", link:"/sessions/" + id}});
    items.push({prompt:"q-two", text:"Waiting next", state:{tag:"waiting", reason:{tag:"queued"}}});
    return { tag:"record", summary:{...summary(id),queued:1}, items, queue:{prompts:["q-two"]} };
  }
  if (id === running)
    items.push({ prompt: "p-running", text: "Work", state: { tag: "running" },
      ...(offers.has("steeringNow") ? {steers: [
        {operation:"apple",state:"taken",text:"old hint"},
        {operation:"banana",state:"sending",text:"current hint"},
      ]} : {}),
    });
  if ((id === running && offers.has("pending")) || (id === "n-second" && offers.has("manualPause"))) {
    items.push({ prompt: "q-one", text: "Queued original", state: { tag: "waiting", reason: { tag: "queued" } } });
    const mark = offers.has("newPause") ? "b" : "a";
    return { tag: "record", summary: summary(id), items, queue: { prompts: ["q-one"] },
      ...(offers.has("pauseMark") ? {pause_mark: mark.repeat(64)} : {}) };
  }
  for (const { operation, text } of keptBack.get(id) ?? [])
    items.push({ prompt: operation, text, state: { tag: "waiting", reason: { tag: "unavailable", reason: "the queue is paused" } } });
  const waits = keptBack.get(id)?.map(row => row.operation) ?? [];
  return { tag: "record", summary: { ...summary(id), queued: waits.length }, items, queue: { prompts: waits },
    ...(offers.has("holdMarks") ? { pause_mark: (offers.has("laterStop") ? "b" : "a").repeat(64) } : {}) };
}
/** The translator behind the service: it answers, or fails in one way. */
let translator: "works" | "cut" | "budget" | "refused" | "away" | "busy" | "silent" = "works";
const translated: string[] = [];
/** The real companion, in the case that has it. */
let companion: Translator | undefined;
const documentId = "00112233445566778899aabbccddeeff";
/** The answer of the service, with one unit for each paragraph. */
function translation(path: string, body: string, reply: ServerResponse, stopped: () => boolean): void {
  translated.push(`${String(path.split("/")[4] ?? "open")}/${String(path.split("/")[5] ?? "")}`);
  const failure = { refused: 409, away: 503, busy: 429 }[translator as "away"];
  if (translator === "silent") return;
  if (failure !== undefined) return void reply.writeHead(failure).end();
  const events = path.endsWith("/events");
  if (path !== "/v1/translation/documents" && !events) return void reply.writeHead(204).end();
  const degraded = translator === "budget" ? "budget" : null;
  if (!events) {
    const asked: unknown = JSON.parse(body);
    assert(record(asked));
    const source = String(asked["source"]);
    if (offers.has("presented")) {
      assert.equal(asked["library"],"doc:"+presentation.id);
      assert.equal(source,snapshotText);
    }
    const units = [...source.matchAll(/^(?:#+ )?([^#\s<].*)$/gm)].map((found, index) => {
      const from = found.index + found[0].length - String(found[1]).length;
      return { index, kind: from > found.index ? "heading" : "prose", from, to: found.index + found[0].length, linePrefix: "", key: "k" + String(index) };
    });
    return void reply.writeHead(200, { "content-type": "application/json" }).end(JSON.stringify({ id: documentId, units, states: [], degraded }));
  }
  reply.writeHead(200, { "content-type": "text/event-stream" });
  const say = (name: string, data: Json): unknown => reply.write(`event: ${name}\ndata: ${JSON.stringify(data)}\n\n`);
  say("ready", { revision: 1, degraded });
  if (translator === "budget") return;
  if (translator === "cut" && !stopped()) return void pause(100).then(() => reply.end()); // The service ends it, whatever broke behind it.
  for (const index of [0, 1])
    say("unit", { type: "unit", revision: 2 + index, unit: { index, generation: 0, status: "verified", translation: "译文" + String(index) } });
}

/** What waits behind a Pause or Stop, with the service's rule for it. */
const keptBack = new Map<string, { operation: string; text: string }[]>();
/** The answer to a stored Pause waits for this. */
let pauseAnswer: ReturnType<typeof Promise.withResolvers<void>> | undefined;
/** Every history read after a pause waits for this. */
let pauseRead: Promise<void> | undefined;
let forkList: ReturnType<typeof Promise.withResolvers<void>> | undefined;
const forkRead = new Set<string>();
async function command(asked: Json): Promise<readonly [number, Json]> {
  const id = String(asked["session"]);
  const operation = String(asked["operation"]);
  if (asked["tag"] === "list") {
    // Read before the wait: a held answer is also an old one.
    const rows = [...sessions.keys()].map(id => {
      const row = summary(id);
      // Activity and occupancy must also work with the service's compact list.
      if (!offers.has("retryTasks") && !offers.has("changing")) return row;
      const { worker: _worker, ...compact } = row;
      return compact;
    });
    await Promise.all([listGate?.promise, pause(held)]);
    return [200, { tag: "listing", sessions: rows }];
  }
  if (asked["tag"] === "create") {
    // The same number is the same session, whatever happened to it since.
    if (sessions.has(id)) return [200, { tag: "accepted", session: id, operation }];
    sessions.set(id, []);
    if (typeof asked["title"] === "string") titles.set(id, asked["title"]);
    await createAnswer?.promise;
    if (typeof asked["mode"] === "string") chosenModes.set(id, asked["mode"]);
    if (asked["provider"] === "antigravity" && offers.has("head")) distant.add(id);
  }
  if (asked["tag"] === "fork") {
    if (!copies.has(id)) {
      const source = String(asked["source"]);
      forkReceipts.set(id, operation);
      copies.set(id, { session: source, before: asked["message"] === "m-1" ? 6 : 10 });
      titles.set(id, `Title ${source} (fork)`);
      sessions.set(id, []);
    }
    for (const watcher of pages) watcher.write(JSON.stringify({ session: id }) + "\n");
    const lose = loseFork;
    loseFork = false;
    return lose ? [502, {}] : [200, { tag: "accepted", session: id, operation }];
  }
  const prompts = sessions.get(id);
  if (prompts === undefined)
    return [422, { tag: "error", field: "session", rule: "expected an existing session", value: id }];
  const changed = (): void => {
    for (const watcher of pages) watcher.write(JSON.stringify({ session: id }) + "\n");
  };
  if (trashed.has(id) && ["prompt", "save_draft"].includes(String(asked["tag"])))
    return [422, { tag: "error", field: "operation", rule: "not accepted: this session is in Trash, restore it first", value: "" }];
  if (id === "n-second" && offers.has("paidFixture") && operation.startsWith("paid-")) {
    if (asked["tag"] === "lookup")
      return [422, { tag: "error", field: "operation", rule: "never accepted", value: "" }];
    if (asked["tag"] === "prompt" || asked["tag"] === "save_draft") offers.delete("paidFixture");
  }
  switch (asked["tag"]) {
    case "end_anyway":
      if (id !== "n-second" || !offers.delete("missingFixture"))
        return [409, { tag: "error", field: "session", rule: "not missing", value: "" }];
      changed();
      return [200, { tag: "accepted", session: id, operation }];
    case "approve":
      if (!asks.approve(asked))
        return [409, { tag: "error", field: "request", rule: "not accepted: no open question", value: "" }];
      changed();
      return [200, { tag: "accepted", session: id, operation }];
    case "stop":
      asks.stop();
      running = undefined;
      changed();
      return [200, { tag: "accepted", session: id, operation }];
    case "end_worker":
      assert.equal(id, "n-second");
      assert.equal(recovering, "lost");
      assert.equal(asked["attempt_id"], lostAttempt);
      recovering = "ended";
      changed();
      return [200, { tag: "accepted", session: id, operation }];
    case "pause":
      if (offers.has("slowPause")) {
        await pause(1500);
        offers.add("paused:" + id);
        if (pauseAnswer) {
          await pauseAnswer.promise;
          return [200, { tag: "stored", session: id, operation }];
        }
        pauseRead = pause(12_000);
        changed();
        return [200, { tag: "stored", session: id, operation }];
      }
      assert.equal(id, "n-second");
      if (offers.has("laterStop")) return [200, { tag: "stored", session: id, operation }];
      if (offers.has("priorPause")) {
        if (asked["paused"]) offers.add("newPause");
        else offers.delete("manualPause");
        changed();
        return [200,{tag:"stored",session:id,operation}];
      }
      assert.equal(asked["paused"], false);
      assert(offers.has("manualPause"));
      if (offers.has("pauseMark") && !offers.has("newPause")) {
        offers.add("newPause");
        return [409, {tag:"error", field:"operation", value:"",
          rule:"not accepted: The queue was paused again. Check the queue before pressing Resume."}];
      }
      if (commands.filter(c => c["tag"] === "pause").length === 1)
        return [409, { tag: "error", field: "session", value: id,
          rule: "not accepted: session busy, retry with the same operation ID" }];
      offers.delete("manualPause");
      changed();
      return [200, { tag: "stored", session: id, operation }];
    case "resume":
      if (recovering === "ended" && id === "n-second") {
        recovering = undefined;
        changed();
        return [200, { tag: "accepted", session: id, operation }];
      }
      if (failedStart?.start["tag"] !== "refused")
        return [409, { tag: "error", field: "operation", rule: "not accepted: session is not stopped", value: "" }];
      failedStart = undefined;
      changed();
      return [200, { tag: "accepted", session: id, operation }];
    case "set_option":
      chosenModes.set(id, String(asked["value"]));
      changed();
      return [200, { tag: "stored", session: id, operation }];
    case "info":
      if (offers.has("infoGone")) return [404, { tag: "error", field: "session", rule: "not found", value: "" }];
      return [200, { tag: "info", session: id, account: "fixture", machine: "fixture", source: "/src/demo", directory: "/tree/" + id }];
    case "mute":
      if (asked["muted"] === true) muted.add(id);
      else muted.delete(id);
      changed();
      return [200, { tag: "stored", session: id, operation }];
    case "hibernate":
      if (record(asked["automatic"])) return [200,{tag:"stored",session:id,operation}];
      asleep.add(id);
      changed();
      return [200, { tag: "stored", session: id, operation }];
    case "rename":
      titles.set(id, String(asked["title"]));
      changed();
      return [200, { tag: "stored", session: id, operation }];
    case "trash":
      if (id === running)
        return [409, { tag: "error", field: "operation", rule: "not accepted: a turn is running, stop it first", value: "" }];
      move(id);
      changed();
      return [200, { tag: "stored", session: id, operation, trash_version: moves.get(id) }];
    case "restore":
      if (trashed.has(id) && asked["version"] !== moves.get(id))
        return [409, { tag: "error", field: "operation", rule: "not accepted: it was moved to Trash again since then, restore it from there", value: "" }];
      trashed.delete(id);
      changed();
      return [200, { tag: "stored", session: id, operation }];
    case "restore_shown":
      trashed.delete(id);
      changed();
      return [200, { tag: "stored", session: id, operation }];
    case "save_draft": {
      const rows = drafted.get(id) ?? new Map<string, string>();
      const key = operation.startsWith("recovery-") ? "d-recovered" : operation;
      if (!rows.has(key)) drafted.set(id, rows.set(key, String(asked["text"])));
      changed();
      return [200, { tag: "stored", session: id, operation }];
    }
    case "drafts":
      return [200, { tag: "drafts", session: id, items: [...(drafted.get(id) ?? [])].map(([id, text]) => ({ id, revision: 1, text })) }];
    case "reevaluate":
      if (asked["input_id"] !== "unsent:" + (unsent.get(id) ?? "")) return [409, { tag: "error", field: "input_id", rule: "not accepted: no longer held", value: "" }];
      unsent.delete(id);
      changed();
      return [200, { tag: "accepted", session: id, operation }];
    case "steer":
      if (offers.has("slowSteer")) await pause(3800);
      return [409,{ tag:"error",field:"target",rule:"not accepted: turn ended",value:"" }];
    case "history":
      await pauseRead;
      if (forkList && copies.has(id)) {
        if (forkRead.has(id)) await forkList.promise;
        forkRead.add(id);
      }
      return [200, page(id)];
    case "create":
      // The service publishes the committed session to the watch, as for a fork.
      changed();
      return [200, { tag: "accepted", session: id, operation }];
    case "prompt":
      // The delivery service replays the receipt for an identical number.
      // Keep all raw POSTs in commands so the gap test can check every copy.
      if (prompts.some(p => p.operation === operation))
        return [200, { tag: "accepted", session: id, operation }];
      if (asked["draft"] !== undefined) {
        const mark = asked["draft"];
        const rows = drafted.get(id);
        if (!record(mark) || !rows?.has("d-recovered") || mark["id"] !== "d-recovered" ||
          mark["revision"] !== 1 || asked["text"] !== rows.get("d-recovered"))
          return [409, { tag: "error", field: "draft", rule: "draft changed", value: "" }];
        rows.delete("d-recovered");
      }
      if (asked["held"] === true && !offers.has("paused:" + id))
        return [409, { tag: "error", field: "operation", value: "",
          rule: "not accepted: The queue was resumed. Nothing was sent. Check the queue before sending." }];
      if (offers.has("laterStop") && asked["pause_mark"] !== undefined && asked["pause_mark"] !== "b".repeat(64)) {
        offers.add("paused:" + id);
        keptBack.set(id, [...(keptBack.get(id) ?? []), { operation, text: String(asked["text"]) }]);
        changed();
        return [200, { tag: "accepted", session: id, operation }];
      }
      prompts.push({ operation, text: String(asked["text"]) });
      changed();
      if (lost) {
        while (lost) await pause(50);
        return [502, {}];
      }
      return [200, { tag: "accepted", session: id, operation }];
    default:
      if (forkReceipts.get(id) !== operation && operation.startsWith("c-") && !prompts.some((row) => row.operation === operation))
        return [422, { tag: "error", field: "operation", rule: "never accepted", value: "" }];
      return [200, { tag: "lookup_result", operation, record: page(id) }];
  }
}
const types: Readonly<Record<string, string>> = {
  ".woff": "font/woff",
  ".woff2": "font/woff2",
  ".ttf": "font/ttf",
  ".html": "text/html",
  ".js": "text/javascript",
  ".css": "text/css",
  ".json": "application/json",
  ".svg": "image/svg+xml",
  ".wasm": "application/wasm",
};
/** What the fake provider does with the one open sign-in. Synthetic values. */
const signIn = { provider: "codex", id: "", state: "", code: "", until: 0, slow: 0, polls: 0, verdict: "" };
const signInAddress = "https://accounts.google.com/o/oauth2/v2/auth?" + new URLSearchParams({
  client_id: "000000000000-example.apps.example.invalid", redirect_uri: "https://example.invalid/oauth-callback",
  response_type: "code", access_type: "offline", prompt: "consent", code_challenge_method: "S256",
  code_challenge: "SyntheticChallenge".repeat(3), state: "SyntheticState".repeat(12),
  scope: ["one", "two", "three", "four", "five"].map((name) => `https://scope.example.invalid/auth/${name}`).join(" "),
}).toString();
const deviceAddress = "https://auth.openai.com/codex/device";
let layoutRevision = 0;
let layoutValues: Json = {};
let libraryText = "Notes for later";
let libraryRevision = 1;
/** Drafts by ID, in place of the only one, for the cases of the Trash. */
const notes = new Map<string, { revision: number; parent: string | null }>();
const purged: Json[] = [];
/** The time by which the service knows this draft in Trash. */
const noteTime = (id: unknown): number | undefined =>
  arranged.folders.find((f) => f.id === notes.get(String(id))?.parent)?.trashed_ms;

const activityTimes: number[] = [];
/** A restore gives the service another one. */
let ledgerMark = "a".repeat(24);
async function serve(path: string, body: string, reply: ServerResponse): Promise<void> {
  if (["slowReceipt", "claudeJournal", "holdMarks"].some((name) => offers.has(name)) && !offers.has("noHolds") && /^(?:\/accounts\/[^/]+)?\/v1\//.test(path) && ledgerMark) reply.setHeader("matrix-ledger",ledgerMark);
  if (offers.has("priorPause") && path.startsWith("/v1/")) reply.setHeader("matrix-ledger","c".repeat(24));
  const json = (value: unknown, status = 200): void => {
    const body = record(value) && status === 200 ? { ...value, ...later() } : value;
    reply.writeHead(status, { "content-type": "application/json" }).end(JSON.stringify(body));
  };
  if (unreachable) return void reply.destroy();
  if (hanging !== false && path.startsWith("/v1/") && !(path === "/v1/me" && hanging !== true)) return;
  requests.push(path);
  if (path === "/v1/delivery-policy" && offers.has("lostPolicy")) return json({}, 503);
  if (path.startsWith("/v1/")) await pause(slow?.() ?? 0);
  if (path === "/auth/sign-in") {
    // The issuer has its own address, like the real one.
    reply.writeHead(303, { location: `https://127.0.0.1:${String(port())}/issuer` }).end();
    return;
  }
  if (path === "/issuer") {
    const back = `https://localhost:${String(port())}/auth/callback`;
    reply.writeHead(200, { "content-type": "text/html" }).end(`<a href="${back}">Continue</a>`);
    return;
  }
  if (path === "/auth/callback") {
    signedIn = issuer === "approve";
    // The words of `next/crates/signin/src/oidc.rs`.
    if (signedIn) reply.writeHead(303, { location: "/" }).end();
    else
      reply
        .writeHead(401, { "content-type": "text/html" })
        .end('<meta http-equiv=refresh content="0;url=/?sign-in=cancelled">');
    return;
  }
  if (path === "/auth/sign-out-all" && offers.has("endAll")) {
    signedIn = false;
    reply.writeHead(204).end();
    return;
  }
  if (path === "/auth/sign-out") {
    signedIn = false;
    reply.writeHead(204).end();
    return;
  }
  if (path.startsWith("/v1/") && !signedIn) return json({}, 401);
  if (path === "/v1/me" && offers.has("stallIdentity")) return;
  if (path === "/v1/me" && offers.delete("stallFirst")) return;
  if (path === "/v1/me" && offers.has("stallNext"))
    await until("release identity", () => !offers.has("stallNext"), 12000);
  if (path === "/v1/me") return json({ person: offers.has("otherIdentity") ? "second" : "fixture", expires_ms: time() + 3_600_000 });
  if (offers.has("installAsk") && path === "/v1/extension-requests") {
    const digest = "sha256:" + "1".repeat(64);
    if (reply.req.method === "GET") return json({ cards: installAsked() ? [{
      session: "n-second", operation: "ask-1", binding: "sha256:" + "2".repeat(64), machine: "fixture", title: "Second",
      reason: "I need it to read the open tickets of this project.", source: "url", address: "https://example.com/tickets.json",
      fetched: "https://xn--gthub-n2e.com/tickets.json", replaces: "0.9.0", replaces_publisher: "fixture",
      kind: "workspace_extension", plugin: "tickets", version: "1.0.0", publisher: "somebody", key: "SHA256:" + "k".repeat(43),
      known: false, digest, sessions: 0, asked_ms: time() - 1000, until_ms: time() + 3_600_000,
    }] : [] });
    installAnswers.push(JSON.parse(body));
    // The first press comes with an old sign-in.
    if (installAnswers.length === 1) return json({ reason: "Sign in again to install." }, 428);
    reply.writeHead(204).end();
    return;
  }
  if (offers.has("manageExtensions") && path.startsWith("/v1/extension-management")) {
    const digest = "sha256:" + "1".repeat(64);
    const identity = { plugin_id: "tools", plugin_kind: "workspace_extension", plugin_version: "1.0.0" };
    if (path === "/v1/extension-management") return json({
      plugins: [{ ...identity, artifact_digest: digest, package_digest: digest, publisher: "fixture", release_state: "ready",
        supported_platforms: [{os:"linux",architecture:"x86_64"}], compatibility_requirements: {
          plugin_sdk_version: "1.9.0", manifest_schema: 1, package_schema: 1, release_schema: 3, plugin_kind: identity.plugin_kind, payload_schema: 1,
        } }],
      machines: { fixture: { platform: "linux", architecture: "x86_64", targets: {tools:installedExtension ? "active" : "vacant"},
        plugins: installedExtension ? [{ ...identity, generation_digest: digest, contract_fingerprint: digest, state: "active",
          active_session_leases: 0, replica_state: "absent", materialization_state: "current" }] : [],
        plugin_contracts: {
          plugin_sdk_version: "1.9.0",
          ...Object.fromEntries(["manifest","package","release","agent_provider","authentication_provider","code_intelligence","host_bundle","host"].flatMap(key=>[
            ["min_"+key+"_schema",1],["max_"+key+"_schema",key==="release"?3:1],
          ])),
        },
      } },
    });
    if (path.endsWith("/history")) return json({}, 503);
    const asked = JSON.parse(body);
    assert.equal(asked.target, installedExtension ? "active" : "vacant");
    if (path.endsWith("/uninstall-plan")) return json({plan_id:"one",machine_id:"fixture",plugin_id:"tools",affected_sessions:[]});
    if (path.endsWith("/install") && offers.delete("staleSignIn")) return json({}, 428);
    if (path.endsWith("/install")) {
      assert.equal(asked.install.version, "1.0.0");
      assert.equal(asked.install.digest, digest);
      assert.match(asked.install.operation_id, /^installation-/);
      installedExtension = true;
    } else {
      assert.equal(path,"/v1/extension-management/fixture/tools/uninstall");
      assert.deepEqual(asked.removal,{plan_id:"one",confirm_active_sessions:false});
      installedExtension = false;
    }
    reply.writeHead(204).end();
    return;
  }
  if (offers.has("experiments") && path === "/v1/settings/experiments") return json({ enabled: false, total: 0 });
  if (offers.has("evaluate") && path === "/v1/settings/evals") return json({ about: "1.0" });
  if (offers.has("observe") && path === "/v1/settings/observability") return json({ about: "1.0" });
  if (offers.has("maintain") && path === "/v1/settings/maintenance") {
    return json({ machines: [{ machine: "fixture", connected: true, since_ms: 1, maximum: 4, used: 1 }] });
  }
  if (offers.has("fleet") && path === "/v1/settings/upgrades") {
    return json({ about: "3.2.1 " + "a".repeat(64), machines: [
      { machine: "fixture", connected: true, since_ms: 1, version: "2.1", generation: "worker-report", maximum: 4, used: 1 },
    ] });
  }
  if (path === "/v1/drafts/library/session/change") {
    const asked: unknown = JSON.parse(body);
    assert(record(asked) && asked["action"] === "trash");
    const [id, row] = [String(asked["session"]), String(asked["id"])];
    // Like the service, which has no draft of this name.
    if (!drafted.get(id)?.delete(row)) return json({ error: "This draft was edited, attached, or rescheduled elsewhere; refresh and try again" }, 409);
    for (const watcher of pages) watcher.write(JSON.stringify({ session: id }) + "\n");
    return json({ archived: true, removed: true, draft: { id: "sd-" + row, title: asked["title"], revision: 1, trashed_at_ms: at } });
  }
  if (offers.has("draft_library") && path.startsWith("/v1/drafts/library")) {
    if (path.endsWith("/mutations")) {
      const mutation: unknown = JSON.parse(body);
      assert(record(mutation) && mutation["document_id"] === "memo" && mutation["expected_revision"] === libraryRevision);
      const edit = mutation["change"];
      assert(record(edit) && edit["type"] === "write" && typeof edit["body"] === "string");
      libraryText = edit["body"];
      libraryRevision++;
    }
    if (path.endsWith("/purge")) {
      const asked: unknown = JSON.parse(body);
      assert(record(asked) && Array.isArray(asked["targets"]));
      purged.push(asked);
      const targets = asked["targets"].filter(record);
      if (targets.some((it) => it["expected_revision"] !== notes.get(String(it["id"]))?.revision || it["expected_trashed_at_ms"] !== noteTime(it["id"])))
        return json({ error: "Draft changed since Trash was opened" }, 409);
      for (const it of targets) notes.delete(String(it["id"]));
      return json({ entries: targets.map((it) => ({ id: it["id"], revision: Number(it["expected_revision"]) + 1, purged: true })) });
    }
    if (notes.size > 0 || purged.length > 0) {
      const entries = [...notes].map(([id, { revision, parent }]) => ({ id, title: "Note " + id, kind: "document", parent_id: parent, revision,
        body_revision: revision, metadata_revision: 1, updated_at_ms: at, deleted: false }));
      if (path.endsWith("/library")) return json({ entries, purged: [] });
      const one = entries.find((it) => path.endsWith("/" + it.id));
      return one ? json({ ...one, body: "Text", attachments: [] }) : json({}, 404);
    }
    const metadata = { id: "memo", title: "Trip", kind: "document", parent_id: null, revision: libraryRevision,
      body_revision: libraryRevision, metadata_revision: 1, updated_at_ms: at, deleted: false };
    if (path.endsWith("/library")) return json({ entries: [metadata], purged: [] });
    if (path.endsWith("/memo") || path.endsWith("/mutations"))
      return json({ ...metadata, body: libraryText, attachments: [] });
    return json({}, 404);
  }
  if (offers.has("cache") && path === "/v1/settings/cache") {
    if (reply.req.method === "PUT") {
      const edit = JSON.parse(body);
      assert.equal(edit.expected_revision, renews.revision);
      renews = { ...renews, revision: renews.revision + 1, values: { ...renews.values, ...edit.changes } };
    }
    return json({ preferences: { scope: "context_rollover", revision: renews.revision, values: renews.values },
      providers: [["codex", "Codex", 240], ["antigravity", "Antigravity", 60]].map(([id, name, usual]) =>
        ({ id, name, builtin_idle_minutes: usual, recommended_idle_minutes: usual, policy_restricted: false, restriction: null, keepalive_independent: false })) });
  }
  if (offers.has("cache") && (path === "/v1/cache" || path === "/v1/cache/choice")) {
    const asked = JSON.parse(body);
    if (path === "/v1/cache/choice") renews = { ...renews, choice: asked.enabled };
    const view = cacheView(asked.session, offers.has("google") ? "antigravity" : gapProvider());
    return json(path === "/v1/cache" ? view : view["renewal"]);
  }
  if (offers.has("settings") && path.startsWith("/v1/settings/")) {
    if (offers.has("layout") && path === "/v1/settings/layout") {
      if (reply.req.method === "PUT") {
        const edit = JSON.parse(body);
        assert.equal(edit.expected_revision, layoutRevision);
        layoutRevision++;
        Object.assign(layoutValues, edit.changes);
      }
      return json({preferences:{scope:"about",revision:layoutRevision,values:layoutValues}});
    }
    if(path.endsWith("/security")) return json({ sessions: [{ current: true, expires_ms: at + 300000 }] });
    if(path.endsWith("/metrics")) return json({ sessions_live:1,sessions_deleted:2,events_rows:20,daemon_rss_bytes:300,db_bytes:1024 });
    const machine = "fixture", label = "fixture";
    if (offers.has("quota") && path === "/v1/settings/usage/fixture") {
      reply.writeHead(204).end();
      return;
    }
    const quota = offers.has("quota") ? {read_ms:at,short:{used:20,reset:Math.floor(at/1000)+3600},
      week:{used:requests.includes("/v1/settings/usage/fixture") ? 11 : 10,reset:Math.floor(at/1000)+86400}} : undefined;
    const totals = { turns: 2, measured: 2, hits_known: 2, input: 200, output: 40, covered_input: 200, cached: 50 };
    const observed = { at, today: totals, day: totals, week: totals, month: totals };
    const changing = offers.has("changing");
    if (path.endsWith("/machines") && offers.has("occupancyOutage")) {
      offers.add("occupancyFailed");
      return json({}, 503);
    }
    const since_ms = reply.req.headers["matrix-coverage"] === "since" ? at - 120000 : undefined;
    const settings: Json = {
      providers: [{ label, provider: "codex", primary: true, signed_in: true, generation: 1, holds: offers.has("admitted") ? [] : ["Usage limit"], pending: false, can_login: false, can_logout: false, uncertain: false }],
      machines: [{ machine, connected: true, since_ms: at, version: "1.2.3", maximum: changing ? 5 : 4, used: changing ? 3 - asleep.size : 1 }],
      capacity: [{ machine, label, maximum: 4, holders: ["n-first"] }],
      usage: [{ label, observed, quota, since_ms, ...(offers.has("layout") ? {refresh:{last_ms:at,next_ms:at+300000,busy:false}} : {}), turn: { read_ms: at, total: 125, input: 105, output: 20 } }, { label: "second", turn: { read_ms: at, total: 91, context_size: 500 } }],
      about: "4.5.6",
    };
    const name = path.slice("/v1/settings/".length);
    return json({ [name]: settings[name] });
  }
  if (offers.has("picker") && path === "/v1/settings/machines")
    return json({machines:["fixture","remote","east-browser-01","other"].map(machine=>({machine,connected:!(machine==="fixture" && (offers.has("primaryOffline") || offers.has("fallback"))),since_ms:at,used:0}))});
  if (offers.has("picker") && path === "/v1/settings/providers") {
    const row = {provider:signIn.provider,primary:true,...(offers.has("google")?{}:{sign_out:{}}),signed_in:true,generation:1,holds:[],pending:false,can_login:true,can_logout:false,uncertain:false};
    return json({providers:[{...row,label:"fixture"},...(reply.req.headers["x-matrix-login-places"]==="1" && offers.has("multi") ? [{...row,label:"second"}]:[])]});
  }
  if (offers.has("session_login") && path === "/v1/settings/providers")
    return json({providers:[{label:"fixture",provider:signIn.provider,primary:true,...(offers.has("sharedCodex") ? {sign_out:{}} : {}),signed_in:signIn.state==="completed",generation:signIn.state==="completed"?1:0,holds:[],pending:signIn.state==="sent",can_login:true,can_logout:false,uncertain:false}]});
  if (offers.has("apiKey") && path === "/v1/settings/providers") {
    const saved = signIn.state === "completed";
    return json({providers:[{label:"fixture",provider:signIn.provider,primary:true,signed_in:saved,generation:saved ? 1 : 0,holds:[],pending:false,can_login:true,can_logout:false,uncertain:false}]});
  }
  if (offers.has("apiKey") && path === "/v1/account/fixture") {
    const cmd: unknown = JSON.parse(body);
    assert(record(cmd));
    assert.equal(reply.req.headers["x-matrix-account"], "fixture");
    commands.push(cmd);
    if (cmd["tag"] === "begin_login") Object.assign(signIn, { id: String(cmd["operation"]), state: "sent", code: "" });
    if (cmd["tag"] === "cancel_login") signIn.state = "cancelled";
    if (cmd["tag"] === "begin_login" && offers.has("slowKey")) await pause(3000);
    if (cmd["tag"] === "submit_login_code") {
      Object.assign(signIn, { code: String(cmd["code"]), state: signIn.verdict });
      // The key arrived, its answer does not.
      if (offers.has("lostKey")) return void reply.destroy();
    }
    const open = signIn.state === "sent" && !signIn.code;
    return json({owner:"new",login_confirmed:false,brake_unseen:false,holds:[],
      ...(signIn.id ? { login:{request_id:signIn.id,state:signIn.state,generation:1,expires_at_ms:open ? time() + 600_000 : 0,
        ...(open ? { input_required:true,verification_url:"https://platform.deepseek.com/api_keys" } : {})} } : {})});
  }
  if (path === "/v1/machine-browser/bound-fixture" && offers.has("sidebarBrowser"))
    return json({machine_id:null,state:null,placements:[],admission:null,choose_machine:false,capable_machines:[{machine_id:"fixture"}],pinned:false,pinned_machine:null,guarded_machines:["fixture"],share:null,browser_identity:"own",restricted_placements:[],navigate_identity_fenced:true});
  if (path === "/v1/machine-browser/bound-fixture/open" && offers.has("sidebarBrowser"))
    return json({error:{code:"browser_machine_unavailable"}},409);
  if (path === "/v1/machine-browser/bound-fixture" && offers.has("loginBrowser"))
    return json({ machine_id:null, state:null, admission:null, placements:[], capable_machines:[{machine_id:"fixture"}] });
  if (offers.has("session_login") && (path === "/v1/account/fixture" || (offers.has("multi") && path === "/v1/account/second"))) {
    if(offers.has("multi") && (signIn.id || path === "/v1/account/second")) {
      reply.setHeader("x-matrix-login-machine","remote");
      if(signIn.state==="completed") reply.setHeader("x-matrix-login-confirmed","fixture,remote");
    }
    const cmd:unknown = JSON.parse(body);
    assert(record(cmd));
    commands.push(cmd);
    if (cmd["tag"] === "begin_login")
      Object.assign(signIn, { id: String(cmd["operation"]), state: "sent", code: "", until: time() + 600_000, polls: 0 });
    if (cmd["tag"] === "cancel_login") signIn.state = "cancelled";
    if (cmd["tag"] === "submit_login_code") signIn.code = String(cmd["code"]);
    await pause(signIn.slow);
    if (cmd["tag"] === "login_status" && signIn.verdict && signIn.code && signIn.state === "sent" && ++signIn.polls > 2) signIn.state = signIn.verdict;
    const google = signIn.provider === "antigravity";
    const open = signIn.state === "sent" && !signIn.code && time() < signIn.until;
    return json({owner:"new",login_confirmed:false,brake_unseen:false,holds:[],
      ...(signIn.id ? { login:{request_id:signIn.id,state:signIn.state,generation:1,expires_at_ms:open ? signIn.until : 0,
        ...(open ? { input_required:google,verification_url:google ? signInAddress : deviceAddress,...(google ? {} : {user_code:"TEST-ONLY"}) } : { detail:"Login unconfirmed" })} } : {})});
  }
  if (offers.has("session_tools") && path === "/v1/session-tools") {
    const cmd:unknown=JSON.parse(body); assert(record(cmd));
    if(record(cmd["change"])) {
      commands.push(cmd);
      if (offers.delete("staleTools")) return json({},428);
      return json({...cmd["change"],revision:1});
    }
    return json({session:cmd["session"],provider:"codex",base:0,revision:0});
  }
  if (path === "/v1/linked") return json({ sources: [], claimed: false });
  if (offers.has("message_pins") && path.startsWith("/v1/pins/")) {
    if (path === "/v1/pins/unpin") unpinned = true;
    if (path === "/v1/pins/repin") unpinned = false;
    if (offers.has("presented")) {
      const asked:unknown=JSON.parse(body); assert(record(asked));
      if (path==="/v1/pins/list") return json({docs:asked["session"]===presentation.session?[presentation]:[]});
      if (path==="/v1/pins/read" && asked["id"]===presentation.id) return json({doc:presentation,text:snapshotText});
      return json({},409);
    }
    const doc = { ...(unpinned ? {unpinned:true}:{}), id: "n-pin-example", session: "n-first", first: 1, last: 1, created: 1, title: "Cold document", digest: "a".repeat(64) };
    if (path === "/v1/pins/list") return json({ docs: [doc] });
    if (["/v1/pins/read","/v1/pins/unpin","/v1/pins/repin"].includes(path)) return json({ doc, text: "Pinned evidence" });
  }
  if (offers.has("retryTasks") && path === "/v1/activity" && activityTimes.length < 3) {
    activityTimes.push(time());
    if (activityTimes.length < 3) return json({}, 503);
  }
  if (offers.has("queuedEnd") && path === "/v1/activity/stop")
    return json({},202);
  if (offers.has("activity") && path === "/v1/activity")
    return json({
      worker: "w", position: 2, truncated: false,
      rows: [{ kind: "terminal", title: "Worker build", status: "running",
        slot: 0, changed: at, position: 2, fresh: true, stop: offers.has("retryTasks") || offers.has("queuedEnd") }],
    });
  if (path === "/v1/projects") await projectsGate?.promise;
  if (path === "/v1/projects" && projectsBad > 0) {
    projectsBad++;
    return void reply.writeHead(projectsBad % 2 ? 502 : 503, { "content-type": "text/html" }).end("<html>starting</html>");
  }
  if (path === "/v1/projects")
    return json({
      accounts: [
        {
          machine: "fixture",
          provider: offers.has("google") ? "antigravity" : offers.has("apiKey") ? "matrix-pi-deepseek" : gapProvider(),
          scope: "fixture",
          ...(offers.has("apiKey") ? { ready: signIn.state === "completed" } : {}),
          ...(offers.has("session_login") ? { version:"1",digest:"release" } : {}),
          ...(offers.has("loginBrowser") || offers.has("sharedCodex") || offers.has("picker") ? { machine_browser:true } : {}),
          ...(offers.has("mode") ? { access_modes: modes } : {}),
          ...later(),
        },
        // Its program runs beside no project. Its files are on the other Machine.
        ...(offers.has("head") ? [{machine:"far",provider:"antigravity",scope:"distant",hands:["fixture"]}] : []),
        ...(offers.has("picker") ? [{machine:"remote",provider:signIn.provider,account:"fixture",scope:"second",version:"1",digest:"release"}] : []),
        ...(moved.size > 0 || unsent.size > 0 ? [{ machine: "fixture", provider: "claude-code", scope: "moved" }] : []),
      ],
      ...(offers.has("session_tools") ? {session_tiers:offers.has("session_tiers"),session_memory:offers.has("session_memory"),session_tools:true,settings_agents:true,agent_catalog:{enabled:true,open:2,policies:[{provider:"codex",revision:0,memory_tools:offers.has("session_memory"),
        ...(offers.has("inheritedTools") ? {settings:{enabled:true,targets:["codex","antigravity"],preferred:"auto",concurrent:1,per_turn:4,codex_preset:"astra-6-3-medium"}} : {})},...(offers.has("geminiTarget")?[{provider:"antigravity",revision:0}]:[])]}} : {}),
      ...(offers.has("session_reload") ? { session_reload: true } : {}),
      ...(offers.has("automatic_updates") ? {automatic_updates:true,session_reload:true,session_provider_update:true} : {}),
      ...(offers.has("session_provider_update") ? {session_reload:true,session_provider_update:true} : {}),
      ...(offers.has("session_login") ? { session_login:true } : {}),
      ...(offers.has("picker") ? { settings_providers:true,settings_machines:true } : {}),
      ...(offers.has("apiKey") ? { settings_providers:true,settings_login:true } : {}),
      ...(offers.has("sharedCodex") ? { settings_providers:true } : {}),
      ...(offers.has("create_context") ? { create_context:true } : {}),
      ...(offers.has("cache") ? { cache_renewal:true } : {}),
      projects: [{ machine: "fixture", name: "demo" }],
      ...(offers.has("head") ? { display_names: { machines: { fixture: "hawk", far: "ovh-us" } } } : {}),
      ...(offers.has("namedMachine") ? { display_names: { machines: { fixture: "Studio" } } } : {}),
      ...(offers.has("noHolds") ? {} : { prompt_holds: true }),
      ...(offers.has("translation") ? { settings_translation: true } : {}),
      ...(offers.has("manageExtensions") ? { settings_extension_management: true } : {}),
      ...(offers.has("experiments") ? { settings_experiments: true } : {}),
      ...(offers.has("evaluate") ? { settings_evals: true } : {}),
      ...(offers.has("observe") ? { settings_observability: true } : {}),
      ...(offers.has("maintain") ? { settings_maintenance: true } : {}),
      ...(offers.has("fleet") ? { settings_upgrades: true } : {}),
      ...(offers.has("endAll") ? { settings_sign_out_all: true } : {}),
      ...(offers.has("checks") ? { project_checks: true } : {}),
      ...(offers.has("draft_library") ? { draft_library: true } : {}),
      ...(offers.has("activity") ? { activity: true } : {}),
      ...(offers.has("message_pins") ? { message_pins: true } : {}),
      ...(offers.has("pending") || offers.has("slowPause") ? { queue_control: true } : {}),
      ...(offers.has("lostPolicy") ? { delivery_policy: true } : {}),
      ...(offers.has("liveTurn") ? { send_first: true } : {}),
      ...(busyTail ? { link_v2: { min: 0, max: 2, weak_ms: 250, fast_ms: 80, weak_bps: 150000, fast_bps: 1000000,
        weak: { frames: 32, timeout_ms: 30000 }, ordinary: { frames: 64, timeout_ms: 20000 }, fast: { frames: 128, timeout_ms: 15000 } } } : {}),
      ...Object.fromEntries(area.filter(key => offers.has(key)).map(key => [key, true])),
      ...(offers.has("automations") ? { settings_automations:true } : {}),
      ...(offers.has("reviews") ? { reviews:true,review_explain:true,selection_review:["fixture"] } : {}),
      ...(offers.has("layout") ? { settings_layout:true } : {}),
      ...(offers.has("quota") ? { settings_quota:true, context_display:contextDisplay(), compact:true, slash_commands:true } : {}),
      ...(offers.has("settings") ? { settings_security:true, settings_usage: true, settings_machines: true, settings_providers: true, settings_capacity: true, settings_about: true } : {}),
      ...Object.fromEntries(wide.filter((name) => offers.has(name)).map((name) => [name, true])),
      ...(offers.has("rename") ? { rename: true } : {}),
      ...(offers.has("trash") ? { trash: true } : {}),
      ...(offers.has("folder_trash") ? { folder_trash: true } : {}),
      ...(offers.has("options") ? { session_options: true } : {}),
      ...(offers.has("uploads") ? { uploads: true } : {}),
      ...(offers.has("drafts") ? { drafts: true } : {}),
    });
  if (path.startsWith("/v1/uploads/") && offers.has("uploads")) {
    if (offers.has("stallAttachment")) {
      if (body === "slow text" && requests.filter(r => r === path).length === 1)
        await uploadRefusal?.promise;
      return json({ digest: path.split("/").at(-1), bytes: Buffer.byteLength(body), media: "text/plain" });
    }
    assert.equal(body, "sample text");
    if (offers.has("failUpload")) {
      await (uploadRefusal ? uploadRefusal.promise : pause(1600));
      reply.writeHead(413).end();
      return;
    }
    return json({ digest: path.split("/").at(-1), bytes: Buffer.byteLength(body), media: "text/plain" });
  }
  if (path === "/v1/watch") {
    // The last change before the subscription has no notice of its own.
    if (addOnConnect) {
      sessions.set("n-arrived", []);
      addOnConnect = false;
    }
    reply.writeHead(200, { "content-type": "application/x-ndjson" }).write(JSON.stringify(later()) + "\n");
    pages.add(reply);
    reply.on("close", () => pages.delete(reply));
    return;
  }
  const asked: unknown = body === "" ? {} : JSON.parse(body);
  assert(record(asked));
  if (offers.has("side_questions") && path === "/v1/side/read") {
    if (!asked["operation"]) return json({ state: "ready", worker: "live" });
    assert.equal(asked["operation"], sideRequest?.["operation"]);
    return json({ state: "answered", operation: asked["operation"], question: sideRequest?.["question"], answer: "Side response" });
  }
  if (offers.has("side_questions") && path === "/v1/side") {
    sideRequest = asked;
    return json({}, 503);
  }
  if (path === "/v1/push") {
    if (body === "") return json({ public_key: pushKey });
    if (asked["tag"] !== "chosen" && asked["tag"] !== "choose") {
      devices.push(asked);
      return json({ tag: "stored", operation: asked["operation"] });
    }
    if (!offers.has("choices")) return json({}, 404);
    if (asked["tag"] === "chosen") return json({ tag: "chosen", choices: pushChoices });
    if (pushRefuses) return json({}, 409);
    assert(record(asked["choices"]));
    pushChoices = asked["choices"];
    return json({ tag: "stored", operation: asked["operation"] });
  }
  if (offers.has("automations") && path === "/v1/automations") {
    const action = asked["action"];
    if (action !== "list") assert.equal(asked["id"],"morning");
    const plan = {title:"Morning", account:"fixture", project:"demo", machine:"fixture", text:"Morning report", every_ms:3600000, window_ms:0};
    if (action === "stage") assert.deepEqual(asked["plan"], plan);
    if (action === "challenge" && offers.delete("expiredReview")) return json({}, 428);
    if (action === "approve") {
      assert.equal(asked["token"], "proof");
      commands.push(asked);
    }
    return json({rows:[{id:"morning",title:"Morning",state:"pending",revision:1}],fresh:true,
      plan, digest:"a".repeat(64), ...(action === "challenge" ? {token:"proof"} : {}),
      runs:[{session:"n-second",revision:2,title:"Morning",created:1,state:"completed",position:1,
        ...(asked["action"]==="seen"?{seen:2}:{})}]});
  }
  if (offers.has("callRounds") && path === "/v1/reviews/read") {
    assert.equal(asked["session"], "n-first");
    if (record(asked["result"])) return json({ text: "Answer of the first round", state: "finished" });
    return json({ calls: [callNumber("n-open"), firstRound].map((call) => ({ call, child: "n-open", purpose: "review",
      state: call === firstRound ? "finished" : called.get("n-open"), approval_waiting: false })) });
  }
  if (offers.has("inspectorResult") && path === "/v1/reviews/read")
    return json({text:"I read the file.\n"+JSON.stringify({review_complete:true,verdict:"approve",summary:"No issues",findings:[]}),state:"finished"});
  if (offers.has("reviews") && path === "/v1/repository/explain") {
    assert(sessions.has(String(asked["session"])));
    return json({message:"m-2"});
  }
  if (path === "/v1/account/moved") {
    commands.push(asked);
    if (asked["tag"] === "release") moved.delete(String(asked["reason"]));
    const holds = [...moved].map((reason, n) => ({ id: String(n + 1), reason, releasable: true }));
    return json({ owner: "new", login_confirmed: true, brake_unseen: false, holds });
  }
  // After the list snapshot, before the first record or transcript read.
  if (busyTail && running === "n-second" && asked["session"] === running &&
      (path === "/v1/transcript" || asked["tag"] === "history")) {
    extended = true;
    if (path === "/v1/transcript") await tailGate?.promise;
  }
  if (path === "/v1/transcript") {
    const answer = transcript(String(asked["session"]), Number(asked["after"] ?? 0), Number(asked["limit"] ?? 128), Number(asked["before"] ?? Infinity));
    if (awayEnd && busyTail === "saved" && asked["session"] === "n-second")
      await pause(1000 + Buffer.byteLength(JSON.stringify(answer)) / 35);
    return json(answer);
  }
  if (path === "/v1/trash") {
    commands.push(asked);
    if (createArrival && asked["tag"] === "create") await createArrival.promise;
    if (createArrival && asked["tag"] === "lookup" && !sessions.has(String(asked["session"])))
      return json({tag:"error",field:"operation",rule:"never accepted",value:""},409);
    if (!offers.has("delete_permanently") && !offers.has("empty_trash")) return json({}, 404);
    const gone: string[] = [];
    const stays: Json[] = [];
    if (asked["tag"] === "keep_for") {
      if (asked["revision"] !== retention.revision) return json({ reason: "changed on another device" }, 409);
      retention = { revision: retention.revision + 1, days: Number(asked["days"]) };
    }
    const { tag, operation } = asked;
    if (tag === "gone")
      for (const id of Array.isArray(asked["sessions"]) ? asked["sessions"] : []) if (erased.has(String(id))) gone.push(String(id));
    let done: boolean | undefined;
    if (tag === "erased") done = plans.has(String(operation));
    if (tag === "erase") {
      assert(!plans.has(String(operation)), "a plan is sent once");
      const items = Array.isArray(asked["sessions"]) ? asked["sessions"].filter(record) : [];
      for (const item of items) {
        const id = String(item["session"]);
        assert.equal(item["version"], moves.get(id), "the move that the page showed");
        assert.equal(item["content"], 1 + (contents.get(id) ?? 0), "the content that the page showed");
        const reason = kept.get(id);
        if (reason !== undefined) stays.push({ session: id, reason });
      }
      done = stays.length === 0;
      const papers = Array.isArray(asked["drafts"]) ? asked["drafts"].filter(record) : [];
      for (const it of papers)
        assert.deepEqual(it, { id: it["id"], revision: notes.get(String(it["id"]))?.revision, trashed_ms: noteTime(it["id"]) });
      if (done) {
        for (const it of papers) notes.delete(String(it["id"]));
        const tree = asked["folders"];
        if (tree !== undefined) {
          assert(record(tree) && Array.isArray(tree["items"]));
          assert.equal(tree["revision"], arranged.revision);
          for (const target of tree["items"]) {
            assert(record(target));
            const f = arranged.folders.find((it) => it.id === target["id"]);
            assert(f && f.trashed_ms !== undefined && f.trash_batch !== undefined);
            assert.deepEqual(target, { id: f.id, batch: f.trash_batch, trashed_ms: f.trashed_ms });
            arranged.folders = arranged.folders.filter((it) => it !== f);
          }
          arranged.revision++;
        }
        plans.set(String(operation), { sessions: items.map((item) => item["session"]) });
        for (const item of items) {
          const id = String(item["session"]);
          erased.add(id);
          arranged.places.delete(id);
          sessions.delete(id);
          trashed.delete(id);
          for (const watcher of pages) watcher.write(JSON.stringify({ session: id }) + "\n");
        }
      }
      if (loseErase) {
        loseErase = false;
        reply.destroy();
        return;
      }
    }
    const plan = plans.get(String(operation))?.["sessions"];
    if (done === true && Array.isArray(plan)) gone.push(...plan.map(String));
    return json({
      ...(done === undefined ? {} : { done }),
      gone: gone.map((session) => ({ session, archived: false })),
      kept: stays,
      ...(offers.has("empty_trash") ? { retention } : {}),
    });
  }
  if (path === "/v1/folders") {
    if (body === "") return json(arranged.read());
    const { operation, change } = asked;
    assert(record(change));
    arranges++;
    if (arranged.refuse) {
      arranged.refuse = false;
      return json({ reason: "this folder no longer exists" }, 409);
    }
    if (change["tag"] === "folder_trash" || change["tag"] === "folder_restore") {
      assert(offers.has("folder_trash"));
      assert.equal(change["revision"], arranged.revision);
      for (const [session, folder] of arranged.places) if (folder === change["id"]) {
        if (change["tag"] === "folder_trash" && change["only"] === true) arranged.places.set(session, undefined);
        else if (change["tag"] === "folder_trash") trashed.set(session, time());
        else trashed.delete(session);
      }
    }
    const next = arranged.change(operation, change);
    if (arranged.lose) {
      arranged.lose = false;
      reply.destroy();
      return;
    }
    // The other pages read again, as after a change of a session.
    for (const watcher of pages) watcher.write(JSON.stringify(later()) + "\n");
    return json(next);
  }
  if (path === "/v1/files") {
    searches.push(asked);
    if (machine === "away") return json({ reason: "The Machine is away" }, 503);
    if (machine === "silent") await pause(4000);
    return machine === "silent"
      ? json({ reason: "The Machine did not answer" }, 504)
      : json({ files: ["src/main.rs", "README.md"] });
  }
  if (offers.has("pulls") && path === "/v1/extensions") {
    return json({type:"inventory",extensions:[{
      identity:{pluginId:"fixture",pluginVersion:"1",generationDigest:"sha256:"+"a".repeat(64)},
      label:"Fixture",description:"demo",available:true,
      views:[{id:"pulls",label:"Pulls",review:"pull_request",discovery:true,filters:[{label:"Open",value:"open"}]}],
    }],remotes:[{name:"origin",host:"code.invalid",owner:"example",repository:"demo"}]});
  }
  if (offers.has("pulls") && path === "/v1/pulls") {
    const pull = {number:"7",title:"Sample pull",url:"https://code.invalid/example/demo/pull/7",state:"open"};
    if (asked["discovery"]) return json({type:"pulls",account:"fixture",total:1,incomplete:false,nextPage:null,
      items:[{...pull,repository:"example/demo",author:"Fixture",draft:false,updatedAt:"2026-01-01T00:00:00Z",
        headBranch:"review-branch",headRepository:"example/demo",baseBranch:"main"}]});
    assert(asked["review"]);
    return json({type:"review",review:{...pull,repositoryId:"42",head:"a".repeat(40),base:"b".repeat(40),
      revision:"c".repeat(64),totalFiles:1,files:[{path:"review.ts",oldPath:null,status:"modified",
        additions:1,deletions:1,patch:"@@ -1 +1 @@\n-old\n+updated",limited:false}],nextPage:null,limited:false}});
  }
  if (path.startsWith("/v1/checks/") && offers.has("checks")) {
    if (body !== "") {
      assert.deepEqual(Object.keys(asked).sort(), ["check", "epoch", "operation"]);
      assert.equal(asked["check"], "lint");
      assert.equal(asked["epoch"], "test");
      checks.push(asked);
      return json({ status: "accepted", run: { runId: asked["operation"] } });
    }
    return json({
      apiVersion: 1, epoch: "test", allowed: true, runnable: true,
      declared: [{ id: "lint", format: "lines", timeoutSeconds: 10 }],
      runs: checks.map((q) => ({
        runId: q["operation"], check: "lint", state: "passed", startedAtMs: time(),
        finishedAtMs: time(), exitCode: 0, diagnostics: [], outputTruncated: false, truncated: false,
      })),
    });
  }
  if (path.startsWith("/v1/repository/")) {
    const oid = "a".repeat(40);
    if (offers.has("inspectorResult") && path.endsWith("/file-blob")) {
      assert.equal(asked["path"], "src/main.rs");
      return json({path:"src/main.rs",oid});
    }
    const entry = { oid, parents: [], author: "A", date: "2025-01-01T00:00:00Z" };
    if (path.endsWith("/log")) return json({
      worktrees: [{path:"/trees/" + String(asked["session"]),head:oid,branch:"review-branch"}], commits: [{ ...entry, subject: "Initial sample" }], truncated: false, head: oid, branch: "main",
    });
    assert.equal(asked["oid"], oid);
    if (path.endsWith("/commit")) return json({
      ...entry, email: "", message: "Initial sample", files: [{ path: "history.txt", status: "added" }], truncated: false,
    });
    assert.equal(asked["path"], "history.txt");
    return json({ mark: oid, text: "--- /dev/null\n+++ b/history.txt\n@@ -0,0 +1 @@\n+earlier sample\n", limited: false });
  }
  if (path === "/v1/changes" || path === "/v1/diff") {
    looks.push([path, asked["base"] === true ? "base" : "head"]);
    if (machine === "away") return json({ reason: "The Machine is away" }, 503);
    const text = "diff --git a/src/main.rs b/src/main.rs\nindex 1111111..2222222 100644\n--- a/src/main.rs\n+++ b/src/main.rs\n@@ -1,2 +1,2 @@ fn main()\n fn main() {\n-    let answer = 41;\n+    let answer = 42;\n";
    if (path === "/v1/diff") return json({ text, limited: false, mark: "m-1" });
    const entries = [
      { path: "fresh.txt", status: "untracked", mark: "m-2" },
      { path: "src/main.rs", status: "modified", added: 1, removed: 1, mark: "m-1" },
    ];
    return json({ entries, truncated: false, hidden: 1, base: true, revision: "v-1" });
  }
  if (offers.has("translation") && path === "/v1/settings/translation")
    return json({ dataset: "a".repeat(64), revision: 1, values: { enabled: true, default_mode: "en" }, destination: companion?.destination ?? "provider.invalid" });
  if (companion !== undefined && path.startsWith("/v1/translation/"))
    return companion.answer(String(reply.req.method), String(reply.req.url), body, reply);
  if (offers.has("translation") && path.startsWith("/v1/translation/documents"))
    return translation(path, body, reply, () => translated.filter((one) => one.endsWith("/events")).length > 1);
  if (path === "/v1/tree" || path === "/v1/file") {
    const name = String(asked["path"]);
    looks.push([path, name]);
    if (machine === "away") return json({ reason: "The Machine is away" }, 503);
    if (path === "/v1/file") {
      const file = checkout[name];
      return file === undefined
        ? json({ reason: "This file is not available" }, 404)
        : json({ ...file, size: String(file["text"]).length, revision: "a-1" });
    }
    const entries = name === "src"
      ? [{ name: "main.rs", directory: false }]
      : [{ name: "src", directory: true }, ...["LICENSE", "README.md", "dot.png", "page.html"].map((entry) => ({ name: entry, directory: false }))];
    return json({ entries, truncated: false });
  }
  if (path.endsWith("/v1/commands")) {
    if (offers.has("cutRetry") && asked["tag"] === "reevaluate") {
      cuts.push(asked);
      return void reply.destroy();
    }
    if (dropped && asked["tag"] === "prompt") {
      cuts.push(asked);
      return void reply.destroy();
    }
    commands.push(asked);
    if (offers.has("delayedAcceptance") && asked["tag"] === "prompt") await pause(500);
    // The release before these fields and before the closed numbers.
    if (offers.has("noHolds") && (asked["tag"] === "close" || ["held", "pause_mark", "own_holds"].some((name) => name in asked)))
      return void reply.writeHead(422, { "content-type": "text/plain" }).end("unknown field");
    if (offers.has("stallForTakeover") && asked["tag"]==="prompt") {
      // Release the in-flight requests too when the line returns. Leaving
      // them open can queue the close behind them in mobile WebKit.
      while (!reply.destroyed && offers.has("stallForTakeover")) await pause(50);
      if (!reply.destroyed) json({},503);
      return;
    }
    if (offers.has("spaceShort") && asked["tag"]==="prompt")
      return json({error:"not accepted: storage is almost full"},507);
    if (offers.has("closeOffline") && asked["tag"]==="close") return json({},503);
    if (offers.has("twoTabs") && asked["tag"]==="lookup" && !offers.has("closeOffline"))
      return json({tag:"error",field:"operation",rule:"operation closed",value:""},409);
    if ((offers.has("slowReceipt") || offers.has("holdMarks")) && asked["tag"]==="close") {
      if (offers.has("holdMarks")) offers.add("closed:" + String(asked["operation"]));
      return json({tag:"closed",session:asked["session"],operation:asked["operation"]});
    }
    if (asked["tag"]==="lookup" && offers.has("closed:" + String(asked["operation"])))
      return json({tag:"error",field:"operation",rule:"operation closed",value:""},409);
    if (offers.has("priorPause") && asked["tag"] === "pause" && asked["paused"])
      reply.setHeader("matrix-pause-mark","b".repeat(64));
    if (createArrival && asked["tag"] === "create") await createArrival.promise;
    if (createArrival && asked["tag"] === "lookup" && !sessions.has(String(asked["session"])))
      return json({tag:"error",field:"operation",rule:"never accepted",value:""},409);
    if (forkCut && asked["tag"] === "prompt") {
      if (forkCut === "after") await command(asked);
      if (forkCut === "unknown") return json({tag:"error",field:"operation",
        rule:"outcome unknown, look up the same operation ID before acting",value:""},500);
      await away(1000);
      return;
    }
    if (forkCut && forkCut !== "after" && asked["tag"] === "lookup")
      return json({tag:"error",field:"operation",rule:"never accepted",value:""},422);
    if (asked["tag"] === "prompt" && offers.delete("cutPrompt")) {
      unreachable = true;
      for (const line of lines) line.destroy();
      return void reply.destroy();
    }
    if (commandFailure !== undefined && asked["tag"] === "prompt") {
      if (commandFailure === "refused")
        return json({tag:"error",field:"operation",rule:"not accepted: previous input still pending, command not sent",value:""},409);
      if (commandFailure === "after") await command(asked);
      return json({tag:"error",field:"operation",rule:"outcome unknown, look up the same operation ID before acting",value:""},500);
    }
    if (commandFailure === "before" && asked["tag"] === "lookup")
      return json({tag:"error",field:"operation",rule:"never accepted",value:""},409);
    reviewerRead = String(reply.req.headers["matrix-reads"]).includes("review_model");
    const [status, answer] = await command(asked);
    // The live line can tell of a move before its own answer is here.
    if (offers.has("lateTrash") && asked["tag"] === "trash") await pause(1500);
    return json(answer, status);
  }
  const file = path === "/" ? "/index.html" : normalize(path);
  if (bundle && file === "/assets/unlisted-12345678.js")
    return void reply.writeHead(200, { "content-type": "text/javascript" }).end("globalThis.unlisted = true;");
  let bytes = await readFile(join(dist, file)).catch(() => undefined);
  if (bytes !== undefined && file === "/sw.js") bytes = Buffer.concat([Buffer.from(workerClock), bytes]);
  // The service knows no such address. Before it kept earlier parts it said 401 for them.
  if (bytes === undefined) return json({}, dist !== newest && file.startsWith("/assets/") ? 401 : 404);
  if (offers.has("shellValidator") && !file.startsWith("/assets/")) {
    const tag = '"' + createHash("sha256").update(bytes).digest("hex") + '"';
    reply.setHeader("etag", tag);
    const held = reply.req.headers["if-none-match"] === tag;
    if (file === "/index.html") shellBytes.push(held ? 0 : bytes.length);
    if (held) return void reply.writeHead(304).end();
  }
  if (gap !== undefined && gap.times > 0 && gap.file.test(path)) {
    gap.times--;
    if (gap.how === "later") {
      gap = { ...gap, how: "silent" };
      return void reply.writeHead(200, { "content-type": types[extname(file)], "cache-control": "no-store" }).end(bytes);
    }
    if (gap.how === "refused") reply.writeHead(503).end();
    return;
  }
  if (cutsAssetRequest(path)) return;
  if (transition === "offline" && file === "/sw.js" && dist === before) {
    // WebKit has no stop-worker protocol. Recreate the bundle closure from
    // the installed worker source, losing exactly its volatile bindings.
    const init = bytes.toString().match(/^self\.matrixBundle = verifiedBundle\(.*$/m)?.[0];
    assert(init);
    return void reply.writeHead(200, { "content-type": "text/javascript" }).end(bytes.toString() +
      `\nself.addEventListener("message", e => {
        if (e.data === "reset-installed-bundle") { ${init} e.ports[0].postMessage(true); }
      });`);
  }
  if (bundle && file === "/sw.js" && dist === newest) reply.setHeader("Content-Security-Policy", "connect-src 'self'");
  if (fault === "damaged" && file.endsWith(".ttf") && !(reply.req.url ?? "").includes("?from=service"))
    return void reply.writeHead(200, { "content-type": "font/ttf" }).end("globalThis.corrupt = true;");
  if (rate !== undefined) return thin(file, bytes, reply);
  reply
    .writeHead(200, {
      "content-type": types[extname(file)] ?? "application/octet-stream",
      "cache-control": keep(file),
      ...(extname(file) === ".html" && dist === newest
        ? { "content-security-policy": policy(bytes.toString()) }
        : {}),
    })
    .end(bytes);
}

/** Cuts the line when the page asks for the chosen file. True: no answer. */
function cutsAssetRequest(path: string): boolean {
  if (cutAt === undefined || cutAt.times <= 0 || !cutAt.file.test(path)) return false;
  const cut = cutAt;
  Promise.resolve(cut.returned).then(() => pause(cut.after)).then(async () => {
    // Concurrent requests during one outage only count once.
    if (cut !== cutAt || unreachable || cut.times <= 0) return;
    cut.times--;
    await away(2500);
  }).catch(() => undefined);
  return cut.after === 0;
}

/** As the service that brings the newest page. */
const keep = (file: string): string =>
  dist === newest && file.startsWith("/assets/") ? "public, max-age=31536000, immutable" : "no-cache";
/** What the service sends: a file as the release packed it, else gzip. */
async function wire(file: string, bytes: Buffer, reply: ServerResponse): Promise<[Buffer, string]> {
  if (file.startsWith("/assets/") && /\bbr\b/.test(String(reply.req.headers["accept-encoding"])))
    for (const root of new Set([dist, newest])) {
      const packed = await readFile(join(root, "packed", `${file.slice(8)}.br`)).catch(() => undefined);
      // A case can hand out other bytes than the release holds.
      if (packed && brotliDecompressSync(packed).equals(bytes)) return [packed, "br"];
    }
  return [gzipSync(bytes), "gzip"];
}
/** One line for all files at once, 200 ms long. */
async function thin(file: string, bytes: Buffer, reply: ServerResponse): Promise<void> {
  // The HTTP/2 compatibility response has no destroyed flag. A cut
  // must release the line for the next connection, including during RTT.
  let closed = false;
  reply.once("close", () => { closed = true; });
  await pause(latency ?? (bundle ? 300 : 200));
  if (closed || reply.destroyed) return;
  const [packed, coding] = await wire(file, bytes, reply);
  lineBytes.set(file, [lineBytes.get(file)?.[0] ?? 0, (lineBytes.get(file)?.[1] ?? 0) + 1]);
  reply.writeHead(200, {
    "content-type": types[extname(file)] ?? "application/octet-stream",
    "content-encoding": coding,
    "cache-control": keep(file),
    ...(extname(file) === ".html" && dist === newest ? { "content-security-policy": policy(bytes.toString()) } : {}),
  });
  for (let at = 0; at < packed.length && !closed && !reply.destroyed; at += 4096) {
    const part = packed.subarray(at, at + 4096);
    // The files share one connection, so all of them wait.
    const lost = LOSS > 0 && ++blocks % LOSS === 0 ? 400 : 0;
    free = Math.max(free, time()) + lost + (part.length / (rate ?? Infinity)) * 1000;
    await pause(Math.max(1, free - time()));
    if (closed || reply.destroyed) break;
    reply.write(part);
    const sent = lineBytes.get(file);
    if (sent) sent[0] += part.length;
  }
  if (!closed && !reply.destroyed) reply.end();
}
/** Every connection is cut, and new ones fail for a while. */
async function away(ms: number): Promise<void> {
  unreachable = true;
  for (const line of lines) line.destroy();
  await pause(ms);
  unreachable = false;
}

/** The session settings of the present GUI: its sheet or its workbench. */
async function settings(page: Page, phone: boolean): Promise<void> {
  await page
    .getByRole("button", { name: phone ? /^options/ : "Open session run configuration" })
    .click();
  await page.getByRole("dialog").first().waitFor();
}

async function beginSignIn(page: Page, phone: boolean): Promise<void> {
  await settings(page, phone);
  const button = (name: RegExp) => page.getByRole("button", { name }).filter({ visible: true }).last();
  await button(/^Manage account sign-ins$/).click();
  await button(/^Sign in…$/).click();
  if (offers.has("sharedCodex")) await page.getByText("Runs on fixture").or(page.getByText(/在 fixture/)).first().waitFor();
  else {
    await page.getByRole("combobox", { name: "Machine" }).click();
    await page.getByRole("option", { name: "fixture" }).click();
  }
  await button(/^(Start sign-in|开始登录)$/).click();
  await page.locator("[data-subscription-authorization]").waitFor();
  await pause(300);
}
/** What this device's clipboard does with the next copy. */
const clipboard = (page: Page, how: "works" | "refused" | "missing" | "old"): Promise<void> =>
  page.evaluate((how) => {
    const box = globalThis as unknown as { copied?: string };
    delete box.copied;
    Object.defineProperty(navigator, "clipboard", { configurable: true, value: how === "missing" || how === "old" ? undefined : {
      writeText: (text: string) => {
        if (how === "refused") return Promise.reject(new DOMException("refused", "NotAllowedError"));
        box.copied = text;
        return Promise.resolve();
      },
    } });
    if (how === "old") Reflect.deleteProperty(document, "execCommand");
    else Object.defineProperty(document, "execCommand", { configurable: true, value: () => false });
  }, how);
const copied = (page: Page): Promise<unknown> => page.evaluate(() => Reflect.get(globalThis, "copied"));
const tapping = (_page: Page, phone: boolean, button: Locator): Promise<void> => phone ? button.tap() : button.click();
const fits = (area: Locator): Promise<boolean> => area.evaluate((el) => {
  const box = el.getBoundingClientRect();
  return el.scrollWidth <= el.clientWidth + 1 && box.left >= 0 && box.right <= innerWidth;
});
/** Neither storage, history, caches nor the address bar has the secret. */
async function unkept(page: Page, secret: string): Promise<void> {
  const found = await page.evaluate(async (secret) => {
    const kept: string[] = [];
    const look = (where: string, value: unknown): void => {
      if ((JSON.stringify(value) ?? "").includes(secret)) kept.push(where);
    };
    look("local", { ...localStorage });
    look("session", { ...sessionStorage });
    look("history", globalThis.history.state);
    look("address", decodeURIComponent(location.href));
    look("cookie", document.cookie);
    for (const name of await caches.keys())
      for (const asked of await (await caches.open(name)).keys()) look("cache", asked.url);
    for (const { name } of await indexedDB.databases()) {
      const db = await new Promise<IDBDatabase>((ok, no) => {
        const open = indexedDB.open(name ?? "");
        open.onsuccess = () => ok(open.result);
        open.onerror = () => no(new Error("open"));
      });
      for (const store of db.objectStoreNames)
        look("database", await new Promise((ok, no) => {
          const all = db.transaction(store).objectStore(store).getAll();
          all.onsuccess = () => ok(all.result);
          all.onerror = () => no(new Error("read"));
        }));
      db.close();
    }
    return kept;
  }, secret);
  assert.deepEqual(found, []);
}
/** Light and dark, only when a directory for them is named. */
async function pictures(page: Page, phone: boolean, name: string): Promise<void> {
  const to = process.env["PICTURES"];
  if (to === undefined) return;
  const engine = page.context().browser()?.browserType().name() ?? (await page.evaluate(() => "chrome" in globalThis) ? "chromium" : "webkit");
  for (const colorScheme of ["light", "dark"] as const) {
    await page.emulateMedia({ colorScheme });
    await pause(400);
    await page.screenshot({ path: join(to, `${name}-${engine}-${phone ? "phone" : "desktop"}-${colorScheme}.png`) });
  }
  await page.emulateMedia({ colorScheme: null });
}

const editorOf = (page: Page, phone: boolean) =>
  page
    .locator(
      phone
        ? "textarea[data-mobile-native-textarea]"
        : "[data-desktop-region='prompt.composer'] [contenteditable=true]",
    )
    .first();
const read = (page: Page, phone: boolean) =>
  editorOf(page, phone).evaluate((el) =>
    el instanceof HTMLTextAreaElement ? el.value : el.textContent,
  );
async function type(page: Page, phone: boolean, text: string): Promise<void> {
  await editorOf(page, phone).click();
  // A new conversation opens ready for typing, where this key is a letter.
  if (!phone) await page.keyboard.press("Escape");
  if (!phone) await page.keyboard.press("i");
  await page.keyboard.insertText(text);
}
/** Require a real click on both the control and the desktop command. */
async function send(page: Page, phone: boolean, timeout: number): Promise<void> {
  const button = page.getByRole("button", { name: phone ? /^send$/i : /Choose delivery mode/ }).first();
  await button.click({ timeout });
  if (!phone) await page.locator("[role=menuitem][data-delivery-command=next]").click({ timeout });
}

/** Negative cases deliberately press an unavailable Send. Only a verified
 * disabled control may time out. Menu errors still fail the case. */
async function attemptUnavailableSend(page: Page, phone: boolean, timeout: number) {
  const control = sendControl(page, phone);
  if (!await control.isDisabled()) return send(page, phone, timeout);
  try {
    await control.click({ timeout });
  } catch (error) {
    if (!(error instanceof Error && error.name === "TimeoutError" && await control.isDisabled())) throw error;
    console.log("Send blocked by disabled control", error.message.split("\n")[0]);
    return;
  }
  if (!phone) await page.locator("[role=menuitem][data-delivery-command=next]").click({ timeout });
}
/** The button of the form, with its keys on a desktop. */
const START = /^Start/;
const prompts = (): Json[] => commands.filter((row) => row["tag"] === "prompt");
async function until(what: string, check: () => boolean | Promise<boolean>, within = slow === undefined ? 15_000 : 45_000): Promise<void> {
  const end = time() + within;
  while (!(await check())) {
    if (time() > end) throw new Error("timeout: " + what);
    await pause(50);
  }
}

const pushKey = Buffer.concat([Buffer.from([4]), Buffer.alloc(64)]).toString("base64url");
const port = (): number => {
  const bound = server.address();
  assert(record(bound));
  return Number(bound["port"]);
};
/** The policy of `next/crates/service-core/src/host/page.rs`. */
function policy(html: string): string {
  const inline = html.replaceAll(/<!--.*?-->/gs, "").matchAll(/<script(?![^>]*\ssrc=)[^>]*>(.*?)<\/script/gs);
  const hashes = [...inline].map(
    ([, text]) => `'sha256-${createHash("sha256").update(text ?? "").digest("base64")}'`,
  );
  return (
    `default-src 'self'; script-src 'self' 'wasm-unsafe-eval' ${hashes.join(" ")}; ` +
    "style-src 'self' 'unsafe-inline'; img-src 'self' data: blob:; font-src 'self' data:; " +
    "media-src 'self' data: blob:; connect-src 'self' ipc: http://ipc.localhost; " +
    "worker-src 'self' blob:; object-src 'none'; base-uri 'none'; form-action 'self'; frame-ancestors 'none'"
  );
}
/** What a phone does when a person comes back to the app. */
/** The list has the session, also behind a closed drawer. An open one keeps its
 *  rows: a session created elsewhere is shown after it was closed. */
const listed = (page: Page, id: string, timeout = 30_000): Promise<void> =>
  page.getByText(`Title ${id}`).first().waitFor({ state: "attached", timeout });
/** False where the browser has no such process below this one. */
async function endNetworkProcess(): Promise<boolean> {
  const about = (pid: string, file: string): Promise<string> => readFile(`/proc/${pid}/${file}`, "utf8").catch(() => "");
  const pids = (await readdir("/proc")).filter((name) => /^\d+$/.test(name));
  const parents = new Map(await Promise.all(pids.map(async (pid) =>
    [pid, /^PPid:\s*(\d+)/m.exec(await about(pid, "status"))?.[1] ?? "0"] as const)));
  let ended = false;
  for (const pid of pids) {
    let up: string | undefined = pid;
    while (up !== undefined && up !== String(process.pid)) up = parents.get(up);
    if (up === undefined || !/NetworkProcess/.test(await about(pid, "cmdline"))) continue;
    process.kill(Number(pid), "SIGKILL");
    ended = true;
  }
  return ended;
}
const comesBack = (page: Page): Promise<boolean> =>
  page.evaluate(() => document.dispatchEvent(new Event("visibilitychange")));

// The original page opens an explicit session from the URL. These cases
// start on its rendered transcript, independent of offline cache timing.
async function readPresented(context:BrowserContext,url:string,phone:boolean,bilingual:boolean) {
  translator="works";
  translated.length=0;
  const page=await openWorkSession(context,url,["message_pins","translation"]);
  const card=page.locator('[data-pinned-doc-card="n-pin-example"]').filter({visible:true}).first();
  await until("watching the session",async()=>pages.size>0);
  assert.equal(await card.count(),0);
  offers.add("presented");
  for(const watcher of pages) watcher.write(JSON.stringify({session:presentation.session})+"\n");
  await card.getByText("Workspace plan",{exact:true}).waitFor({timeout:6000});
  await page.reload();
  await card.getByText("notes/plan.md",{exact:true}).waitFor({timeout:6000});
  assert.equal(translated.length,0);
  await card.getByText(bilingual?"Bilingual":"Open Review",{exact:true}).click({timeout:5000});
  const reader=phone?page.locator('[data-mobile-pinned-doc="n-pin-example"]'):page.locator("body");
  const visible=(text:string)=>reader.getByText(text,{exact:true}).filter({visible:true}).first();
  await visible("First paragraph").waitFor({timeout:8000});
  if(bilingual){
    await visible("译文0").waitFor({timeout:8000});
    await visible("译文1").waitFor({timeout:8000});
    assert(await visible("First paragraph").isVisible());
    assert(translated.includes("open/"));
  } else {
    await pause(500);
    assert.deepEqual(translated,[]);
  }
  await shot(page,bilingual?"presented-bilingual":"presented-english",phone);
}

/** The renewal settings that hold for all sessions. */
async function renewalPanel(page: Page, phone: boolean) {
  if (phone) {
    await page.getByRole("button", { name: "Open sessions", exact: true }).first().tap();
    await page.getByRole("button", { name: "Settings", exact: true }).last().click();
    await page.locator("[data-mobile-settings-route=agent]").click();
  } else {
    await page.locator("[data-desktop-global-action=settings]").click();
    await page.locator('[data-settings-section="4"]').click();
    await page.getByText("Agent tools and context rollover", { exact: true }).click();
  }
  const panel = page.locator("[data-context-rollover-preferences]").filter({ visible: true }).first();
  const toggle = panel.locator('input[type="checkbox"]').first();
  await toggle.or(panel.getByText(/Could not load prompt-cache/)).first().waitFor({ state: "attached" });
  assert(!/Could not load prompt-cache/.test(await panel.innerText()));
  return { panel, toggle };
}

async function cacheCase(context: BrowserContext, url: string, phone: boolean, provider: string): Promise<void> {
  const page = await openWorkSession(context, url, ["settings", "session_tools", "cache", ...(provider === "antigravity" ? ["google"] : [])]);
  const mark = page.getByText(/Fresh context/).filter({ visible: true }).first();
  await mark.waitFor();
  if (!phone) {
    const cue = page.locator("[data-composer-action=cache-glance]").filter({ visible: true }).first();
    await cue.waitFor();
    assert.equal(await cue.getAttribute("data-cache-glance-status"), "Cold");
    await cue.click();
  } else await settings(page, true);
  const own = page.getByText("Fresh context after cache expiry", { exact: true }).first().locator("..").locator("input");
  await own.waitFor({ state: "attached" });
  await until("renews", () => own.isChecked());
  await page.getByText(/your next message starts a fresh context/).first().waitFor({ state: "attached" });
  if (results) await page.screenshot({ path: join(results, `cache-${provider}-${phone ? "phone" : "desktop"}.png`) });
  await own.click();
  await until("switched off", () => renews.choice === false);
  await page.getByText(/your next message will re-send the full context uncached/).first().waitFor({ state: "attached" });
  const inherit = page.getByRole("button", { name: "Use default" }).first();
  await inherit.click();
  await until("follows the settings", () => renews.choice === null);
  await until("on again", () => own.isChecked());
  await page.goto("about:blank");
  await page.goto(url + "?session=n-second");
  await page.getByText(history("n-second")).filter({ visible: true }).first().waitFor();
  const { toggle } = await renewalPanel(page, phone);
  assert.equal(await toggle.isChecked(), true);
  await toggle.click();
  await until("off for all", () => renews.values["enabled"] === false);
  await until("shown as off", async () => !await toggle.isChecked());
  assert.deepEqual(prompts(), []);
}

async function openWorkSession(context: BrowserContext, url: string, offered: readonly string[]): Promise<Page> {
  start(offered);
  const page = context.pages()[0] ?? await context.newPage();
  await page.goto(url + "?session=n-second");
  await page.getByText(history("n-second")).filter({ visible: true }).first().waitFor();
  return page;
}

async function selection(context: BrowserContext, url: string, phone: boolean, deletion = false, marks = false) {
  const page = await openWorkSession(context, url, ["reviews", "repository", "tree", "changes", "fork", "drafts",
    ...(marks ? ["holdMarks"] : []), ...(deletion ? ["trash", "delete_permanently"] : [])]);
  const button = (name: string | RegExp) => page.getByRole("button", { name }).filter({ visible: true }).first();
  await button(phone ? "Open code" : /^New work tab/).click();
  if (phone) await button("Git changes").click();
  else {
    await page.locator("[role=option],[role^=menuitem]").filter({ hasText: "Code", visible:true }).first().click();
    await button("Show the Navigator").click();
  }
  await page.getByText("main.rs").filter({visible:true}).first().click();
  await page.getByText("let answer = 42;").filter({visible:true}).first().waitFor();
  if (phone) await page.locator(".cm-lineNumbers .cm-gutterElement").filter({visible:true}).last().click();
  return page;
}

async function reviewPost(context: BrowserContext, url: string, phone: boolean,
  cut: NonNullable<typeof forkCut>, reload: boolean, changed?: "edited" | "deleted") {
  const page = await selection(context, url, phone, changed === "deleted", !changed);
  forkCut = cut;
  // Keep the replacement watch healthy between the copies, as for ordinary
  // Send. Only the POST connection is cut.
  beat(8000);
  try {
    await page.locator(phone ? "[data-review-ask-review]" : "[data-review-delegate]").filter({visible:true}).first().click();
    await until("fork question posted", () => prompts().length > 0);
    const question = prompts()[0];
    assert(question);
    const id = String(question["session"]);
    assert(copies.has(id));
    const checks = () => commands.filter(q => q["tag"] === "lookup" && q["operation"] === question["operation"]);
    const kept = () => page.evaluate(text => Object.keys(localStorage).some(key =>
      key.startsWith("matrix.fork-question.") && JSON.parse(localStorage.getItem(key) ?? "null")?.text === text
    ), question["text"]);
    if (changed === "deleted") {
      sessions.delete(id);
      erased.add(id);
    } else if (changed === "edited") {
      sessions.set(id, [{ operation: String(question["operation"]), text: "edited after acceptance" }]);
    }
    await until("line back", () => !unreachable);
    if (reload) await page.reload();
    if (changed) {
      await pause(1200);
      await until("retired fork question", async () => !await kept(), 25000);
      if (changed === "edited") assert(checks().length > 0);
      else assert(commands.some(q => q["tag"] === "gone" && Array.isArray(q["sessions"]) && q["sessions"].includes(id)));
      assert.equal(prompts().length, 1);
      assert(!commands.some(q => q["tag"] === "save_draft"));
      return;
    }
    const texts = (rows: readonly Json[]) => rows.map(q => [q["session"], q["operation"], q["text"]]);
    const one = [[id, question["operation"], question["text"]]];
    if (cut === "after") {
      // Stored already. Until a receipt says so the question is kept.
      assert(await kept() || prompts().length + checks().length > 1, "the POST mark is not a receipt");
    } else {
      // No answer proves anything. The same number goes again, and the
      // question stays, also over a replaced watch.
      await until("a second copy", () => prompts().length > 1, 30000);
      if (cut === "unknown") for (const watcher of pages) watcher.end();
      const copies = prompts().length;
      await until("copies go on", () => prompts().length > copies + 1, 30000);
      assert.equal(await kept(), true);
      assert.deepEqual(sessions.get(id), []);
    }
    forkCut = undefined;
    await until("question resolved", async () => !await kept(), 30000);
    await pause(1500);
    assert.deepEqual(sessions.get(id), [{ operation: question["operation"], text: question["text"] }]);
    assert(checks().every(q => q["session"] === id));
    for (const copy of texts(prompts())) assert.deepEqual([copy], one);
    assert.deepEqual(draftTexts(id), []);
    assert(!commands.some(q => q["tag"] === "save_draft"));
  } finally {
    forkCut = undefined;
  }
}

async function reviewWait(context: BrowserContext, url: string, phone: boolean,
  fault: "late" | "switch" | "reload" | "cut" | "twice" | "timeout" | "after" | "refused") {
  const page = await selection(context, url, phone);
  const explain = fault === "cut" || fault === "switch";
  // On the desktop a second press takes up the review of the first.
  const control = page.locator(explain ? "[data-review-explain]" :
    phone ? "[data-review-ask-review]" : "[data-review-delegate]").filter({visible:true}).first();
  const count = fault === "twice" && phone ? 2 : 1;
  // Let the fork receipt through, then hold its publication to the list.
  const watches = [...pages];
  pages.clear();
  forkRead.clear();
  forkList = Promise.withResolvers<void>();
  const release = () => {
    forkList?.resolve();
    forkList = undefined;
    for (const watcher of watches) if (!watcher.destroyed) {
      pages.add(watcher);
      for (const session of copies.keys()) watcher.write(JSON.stringify({session}) + "\n");
    }
  };
  try {
    await page.evaluate(() => {
      const picks: string[] = [];
      Reflect.set(window, "reviewPicks", picks);
      window.addEventListener("cowboy:pick-session", e => picks.push((e as CustomEvent).detail.id));
    });
    if (fault === "twice") await control.evaluate(el => { (el as HTMLElement).click(); (el as HTMLElement).click(); });
    else await control.click();
    await until("submit before pick", async () => {
      const picks = await page.evaluate(() => Reflect.get(window, "reviewPicks") as string[]);
      return copies.size === count && [...copies.keys()].every(id => picks.includes(id));
    });
    if (fault === "switch") {
      await page.evaluate(() =>
        window.dispatchEvent(new CustomEvent("cowboy:pick-session", { detail: { id: "n-third" } })));
      await destination(page, phone, "n-third");
    }
    await pause(fault === "late" ? 2600 : 250);
    assert.equal(prompts().length, 0, "before publication");
    const draft = fault === "reload" || fault === "cut" || fault === "timeout" || fault === "refused";
    if (fault === "after" || fault === "refused") commandFailure = fault;
    if (fault === "reload") await page.reload({waitUntil:"commit"});
    if (fault === "cut") await away(1000);
    if (fault !== "timeout") release();
    if (draft) {
      await page.getByText(/saved to .*drafts/i).filter({visible:true}).first().waitFor({timeout:20000});
      release();
    }
    await until("every fork accounted for", () =>
      [...copies.keys()].every(id => draft ? draftTexts(id).length : sessions.get(id)?.length), 12000);
    if (fault === "after") {
      await page.reload();
      await page.getByText(/Forked from/).filter({visible:true}).first().waitFor();
    }
    await pause(600);
    assert.equal(prompts().length, draft && fault !== "refused" ? 0 : count);
    if (fault === "refused") {
      const rejected = prompts()[0];
      assert(rejected);
      assert.deepEqual(draftTexts(String(rejected["session"])), [rejected["text"]]);
    }
    for (const id of copies.keys()) {
      const rows = sessions.get(id) ?? [];
      const saved = draftTexts(id);
      assert.deepEqual([rows.length, saved.length], draft ? [0,1] : [1,0]);
      const text = saved[0] ?? rows[0]?.text ?? "";
      assert.match(text, explain ? /Explain this code/ : /review\.start/);
      assert.match(text, /src\/main\.rs/);
    }
    assert.deepEqual(draftTexts("n-second"), []);
  } finally {
    if (forkList) release();
  }
}

async function askAboutSelection(context: BrowserContext, url: string, phone: boolean, review: boolean) {
  const page = await selection(context, url, phone);
  if (review) await page.getByText("astra-6-3-medium",{exact:true}).filter({visible:true}).first().waitFor({timeout:3000});
  await page.locator(!review ? "[data-review-explain]" : phone ? "[data-review-ask-review]" : "[data-review-delegate]").filter({visible:true}).first().click();
  await until("review prompt", () => prompts().length > 0);
  assert.equal(copies.size,1);
  assert.equal(prompts().length,1);
  const prompt = prompts()[0];
  assert(prompt && copies.has(String(prompt["session"])));
  assert.match(String(prompt["text"]), review ? /review\.start/ : /Do not change any files/);
  assert.match(String(prompt["text"]), /src\/main\.rs/);
  assert.equal(commands.filter(c => c["tag"] === "fork")[0]?.["message"],"m-2");
}

async function commandOutcome(
  context: BrowserContext, url: string, phone: boolean, fault: NonNullable<typeof commandFailure>,
): Promise<void> {
  const page = await opened(context, url, phone, fault === "before" ? ["holdMarks"] : []);
  await page.goto(url + "?session=n-second");
  const seen = (text:string) => page.getByText(text).filter({visible:true}).first();
  await seen(history("n-second")).waitFor();
  commandFailure = fault;
  beat(8000);
  commands = [];
  const text = "command " + fault;
  await type(page, phone, text);
  await send(page, phone, 5000);
  if (fault === "before") {
    // The service cannot say what became of it. The page keeps the text in
    // sight and repeats it under its one number until there is an answer.
    for (const end = time() + 12_000; time() < end; await pause(500))
      if (prompts().length > 0) assert(await seen(text).isVisible(), "gone");
    await page.getByRole("button", {name:"Check message",exact:true}).filter({visible:true}).first().waitFor();
    if (results) await page.screenshot({path: join(results, fault + (phone ? "-phone" : "-desktop") + ".png")});
    assert.deepEqual(sessions.get("n-second"), []);
    assert(prompts().length > 2, "it repeats");
    commandFailure = undefined;
    await until("stored", () => sessions.get("n-second")?.length === 1);
    await page.reload();
    await seen(text).waitFor();
    await pause(6000);
    assert.deepEqual(sessions.get("n-second"), [{ operation: prompts()[0]?.["operation"], text }]);
    assert.equal(new Set(prompts().map(row => row["operation"])).size, 1, "one number");
    assert(!commands.some(row => row["tag"] === "save_draft"));
    return;
  }
  if (fault === "refused") await seen("command not sent").waitFor();
  else {
    await seen("Delivery unconfirmed").waitFor();
    await until("receipt", () => commands.some(c => c["tag"] === "lookup"));
  }
  await seen(text).waitFor();
  const writes = prompts();
  assert.equal(writes.length,1);
  const reads = commands.filter(c => c["tag"] === "lookup");
  assert.equal(reads.length, fault === "refused" ? 0 : 1);
  for (const r of reads) assert.equal(r["operation"],writes[0]?.["operation"]);
  assert.equal(sessions.get("n-second")?.length,fault === "after" ? 1 : 0);
  if (results) await page.screenshot({path: join(results, fault + (phone ? "-phone" : "-desktop") + ".png")});
}

/** The phone names the button after the queue and can ask how to deliver. */
async function sendNext(page: Page, phone: boolean): Promise<void> {
  if (!phone) return send(page, phone, 5000);
  await page.getByRole("button", { name: /^(send|choose delivery|enqueue message)$/i }).first().click();
  await pause(900);
  const next = page.locator("[data-delivery-command=next]").filter({ visible: true }).first();
  if (await next.isVisible()) await next.click();
}
/** The editor and a saved draft can both show the text before Send commits.
 *  Read the session outbox in a separate transaction, before going online. */
async function waitForPendingPrompt(page: Page, session: string, text: string): Promise<void> {
  type Mutation = { name: string; args: { row?: { text: string }; press?: { ledger: string } } };
  const hex = createHash("sha256").update("matrix.gui.off:fixture").digest("hex");
  const key = `cowboy:dataset:dataset-${hex}:session:${session}:queue`;
  await page.waitForFunction(({ key, text, mark }) => new Promise<boolean>((resolve, reject) => {
    const open = indexedDB.open("shared-utils-sync");
    open.onerror = () => reject(open.error);
    open.onsuccess = () => {
      const db = open.result;
      const tx = db.transaction("clients");
      const read = tx.objectStore("clients").get(key);
      db.close();
      tx.onabort = () => reject(tx.error);
      tx.oncomplete = () => {
        const snapshot: { pending: Mutation[] } | undefined = read.result;
        resolve(snapshot?.pending.some(item => item.name === "submitPrompt" &&
          item.args.row?.text === text && item.args.press?.ledger === mark) ?? false);
      };
    };
  }), { key, text, mark: ledgerMark }, { timeout: 5000, polling: 100 });
}

/** After a restore no text leaves by itself. The person sends one of them. */
async function decided(page: Page, phone: boolean, id: string, texts: readonly string[], title = "The service was restored"): Promise<void> {
  const open = (): Promise<string | undefined> => page.evaluate(() => {
    const item: unknown = Reflect.get(globalThis, "matrixWaitingDecision");
    return item === undefined ? undefined : (item as { text: string }).text;
    // The page starts anew in between.
  }).catch(() => undefined);
  const left = new Set(texts);
  let sent: string | undefined;
  while (left.size > 0) {
    await until("a decision", async () => { const text = await open(); return text !== undefined && left.has(text); }, 45_000);
    await pause(1500);
    assert.deepEqual(prompts().map(row => row["text"]), sent === undefined ? [] : [sent]);
    const text = await open();
    assert(text !== undefined && left.delete(text), text);
    const sheet = page.getByRole("dialog").filter({ hasText: title });
    // Not "Connection restored", which the desktop says at the same time.
    assert.equal(await page.getByText(/service was restored|before (?:a|the) restore/).filter({ visible: true }).count() > 0, title.includes("restored"));
    await sheet.getByText(text, { exact: true }).waitFor();
    // The last one was written after the page was opened again.
    const again = text === texts.at(-1);
    if (again) sent = text;
    await sheet.getByRole("button", { name: again ? "Send again as new" : "Discard" }).click();
    if (again) await until("sent", () => prompts().length === 1);
  }
  await pause(3000);
  assert.equal(await open(), undefined);
  assert.deepEqual(prompts().map(row => [row["session"], row["text"]]), [[id, sent]]);
  // The page shows the restored conversation now. The next text needs nobody.
  if (offers.has("emptied:" + id) || offers.has("replaced:" + id)) assert.equal(await page.getByText(history(id)).count(), 0);
  await type(page, phone, "after the restore");
  await sendNext(page, phone);
  await until("sent", () => prompts().length === 2);
  assert.equal(prompts()[1]?.["text"], "after the restore");
  assert.equal(await open(), undefined);
}
async function lateOffline(context: BrowserContext, url: string, phone: boolean, how: "open" | "reload" | "turn", stop = false, restored?: "same" | "other" | "empty" | "unmarked"): Promise<void> {
  const page = await opened(context, url, phone, ["holdMarks", ...(how === "turn" ? ["liveTurn"] : [])]);
  const id = "n-second";
  // A service of before named no ledger, so the copies have no mark.
  if (restored === "unmarked") {
    ledgerMark = "";
    await page.evaluate(() => { localStorage.clear(); sessionStorage.clear(); });
    await page.goto(url);
    await page.getByText(/^History of /).filter({ visible: true }).first().waitFor();
    await until("saved list", async () => await saved(page));
  }
  if (how === "turn") running = id;
  await page.goto(url + "?session=" + id);
  const visible = (text: string) => page.getByText(text).filter({ visible: true }).first();
  await visible(history(id)).waitFor();
  await until("the stored shell", () => page.evaluate(async () => (await caches.match("/")) !== undefined));
  // The Review dialog reads its accounts and confirms the sign-in. A line that
  // fails soon after that still lists the saved rows before it ends.
  await confirmed(page);
  if (how !== "reload") await until("accounts for a review", () => page.evaluate(async () => {
    const reviews: unknown = Reflect.get(globalThis, "matrixReviews");
    return Array.isArray(await (reviews as { accounts(directory: string): Promise<unknown> }).accounts("demo").catch(() => undefined));
  }));
  unreachable = true;
  for (const line of lines) line.destroy();
  await context.setOffline(true);
  await page.waitForFunction(() => !navigator.onLine);
  const texts: string[] = [];
  const write = async (text: string, key: boolean) => {
    await type(page, phone, text);
    if (key) {
      await shortcut(page, "Enter");
      await settledControl(page.locator("[role=menuitem][data-delivery-command=next]"));
      await page.keyboard.press("Enter");
    } else await sendNext(page, phone);
    await until("composer cleared", async () => !(await read(page, phone))?.includes(text), 5000);
    texts.push(text);
    // Beside a running turn the desktop counts it in its status line.
    const waiting = how === "turn" && !phone ? new RegExp(`${String(texts.length)} queued`) : text;
    await page.getByText(waiting).filter({ visible: true }).first().waitFor({ timeout: 5000 });
  };
  await pause(9000);
  await write("first late", false);
  await write("second late", !phone);
  if (how === "reload") {
    await page.reload({ waitUntil: "commit" });
    for (const text of texts) await visible(text).waitFor();
    await pause(7000);
    await write("third after reload", !phone);
  }
  assert.deepEqual(prompts(), []);
  // Meanwhile another device stops this session.
  if (stop) offers.add("laterStop");
  if (restored) ledgerMark = "b".repeat(24);
  else await page.evaluate(() => Object.assign(globalThis, { sameDocument: true }));
  if (restored === "empty") offers.add("emptied:" + id);
  if (restored === "other") {
    offers.add("replaced:" + id);
    titles.set(id, "Another conversation");
  }
  unreachable = false;
  await context.setOffline(false);
  await page.evaluate(() => globalThis.dispatchEvent(new Event("online")));
  if (restored) return decided(page, phone, id, texts, restored === "unmarked" ? "Send this message?" : undefined);
  await until("all delivered", () => prompts().length >= texts.length, 45_000);
  await pause(2000);
  assert.deepEqual(prompts().map(row => [row["session"], row["text"]]), texts.map(text => [id, text]));
  assert.equal(await page.evaluate(() => Reflect.get(globalThis, "sameDocument")), true);
  assert.equal(new Set(prompts().map(row => row["operation"])).size, texts.length);
  assert.deepEqual(new Set(prompts().map(row => row["pause_mark"])), new Set(["a".repeat(64)]));
  if (!stop) return;
  assert.deepEqual(sessions.get(id)?.map(row => row.text), []);
  assert.deepEqual(keptBack.get(id)?.map(row => row.text), texts);
  const resume = page.getByRole("button", { name: /^Resume( drain)?$/ }).filter({ visible: true }).first();
  if (!phone && !await resume.isVisible()) {
    const queue = page.getByRole("button", { name: /^Queue · automatic drain paused/ }).first();
    await queue.waitFor({ timeout: 5000 });
    if (await queue.getAttribute("aria-expanded") !== "true") await queue.click();
  }
  await resume.waitFor({ timeout: 5000 });
}

/** A row of the list, or the row below it, as the person sees it now. */
const topOf = (page: Page, id: string) => rowOf(page, id).evaluate(row => row.getBoundingClientRect().top);
async function touchRow(page: Page, id: string, type: "pointerdown" | "pointerup"): Promise<void> {
  await rowOf(page, id).evaluate((row, name) => {
    const box = row.getBoundingClientRect();
    row.dispatchEvent(new PointerEvent(name, { bubbles: true, pointerId: 7, pointerType: "touch",
      clientX: box.left + box.width / 2, clientY: box.top + box.height / 2 }));
  }, type);
}
/** A session comes back above the row which the person is about to press. */
async function returnUnder(context: BrowserContext, url: string, phone: boolean, long: boolean): Promise<void> {
  const page = await opened(context, url, phone, ["trash", "undo"]);
  if (long) {
    for (let i = 0; i < 40; i++) sessions.set("n-more-" + i, []);
    await page.reload();
    await editorOf(page, phone).waitFor();
    await page.waitForFunction(() => Reflect.get(globalThis, "matrixNewAccess") === "ready");
  }
  const menu = await rowMenu(page, phone, "n-second");
  const ids = await page.locator("[data-desktop-item]").filter({ visible: true })
    .evaluateAll(rows => rows.map(row => (row as HTMLElement).dataset["desktopItem"] ?? ""));
  const below = ids.slice(ids.indexOf("n-second") + 1).find(id => id.startsWith("n-"));
  assert(below, ids.join(" "));
  await menu.getByRole("menuitem", { name: /^Move to Trash/ }).click();
  if (!phone) await page.locator("[data-session-trash-confirm]").click();
  await rowOf(page, "n-second").waitFor({ state: "detached" });
  await until("trash", () => trashed.has("n-second"));
  const undo = await (phone ? page.locator(".MuiSnackbar-root") : page).getByRole("button", { name: /^Undo/ })
    .filter({ visible: true }).first().elementHandle({ timeout: 5000 });
  await pause(300);
  if (phone) await touchRow(page, below, "pointerdown");
  else {
    const row = rowOf(page, below);
    await until("pointer over the exposed session row", async () => {
      const point = await row.evaluate(el => {
        const box = el.getBoundingClientRect();
        // The bottom-left Undo notice can leave just the bottom
        // strip of the final row exposed until the notice expires.
        for (const dy of [0.5, 0.25, 0.75, 0.92]) {
          const x = Math.floor(box.x + box.width / 2), y = Math.floor(box.y + box.height * dy);
          if (el.contains(document.elementFromPoint(x, y))) return { x, y };
        }
        return null;
      });
      if (!point) return false;
      await page.mouse.move(point.x, point.y);
      return row.evaluate((el, { x, y }) =>
        el.matches(":hover") && el.contains(document.elementFromPoint(x, y)), point);
    }, 4000);
  }
  const before = await topOf(page, below);
  assert(undo);
  await undo.evaluate(button => {
    if (!button.isConnected) throw new Error("Undo expired before the hover precondition");
    (button as HTMLElement).click();
  });
  await until("restored", () => !trashed.has("n-second"));
  for (let i = 0; i < 20; i++) {
    const now = await topOf(page, below);
    assert(Math.abs(now - before) < 1.5, `${below} moved from ${before} to ${now}`);
    await pause(100);
  }
  const back = page.locator('[data-desktop-item="n-second"]');
  if (long) assert.equal(await back.count(), 1);
  if (phone) await touchRow(page, below, "pointerup");
  else await page.mouse.move(900, 400);
  await rowOf(page, "n-second").waitFor({ timeout: 4000 });
}

async function refusedSteer(context: BrowserContext, url: string, phone: boolean, how: "click" | "key" | "silent") {
  const silent = how === "silent";
  start(silent ? ["liveTurn", "lostPolicy"] : ["liveTurn"]);
  const id = "n-first";
  const text = "only for this turn";
  running = id;
  const page = context.pages()[0] ?? await context.newPage();
  await page.goto(url + "?session=" + id);
  await destination(page, phone, id);
  await type(page, phone, text);
  await sendControl(page, phone).click();
  const choice = page.locator('[data-delivery-picker] [data-delivery-command=steer]');
  await choice.waitFor();
  if (silent) {
    await until("failed options read", () => requests.includes("/v1/delivery-policy"));
    assert(await page.evaluate(() => navigator.onLine));
    await choice.click();
  } else {
    await page.locator('[data-delivery-picker][aria-busy=false]').waitFor();
  }
  unreachable = true;
  let notice = false;
  let beforeReload = "";
  try {
    for (const line of lines) line.destroy();
    if (!silent) {
      await context.setOffline(true);
      await pause(1200);
      if (how === "key") {
        await choice.focus();
        await choice.dispatchEvent("keydown", { key: phone ? "Enter" : "д", code: phone ? "NumpadEnter" : "KeyL", bubbles: true, cancelable: true });
      } else await choice.click();
    }
    await pause(2400);
    notice = await page.getByText(/Not delivered to the selected turn|Check the open conversation/i).first().isVisible();
    beforeReload = await read(page, phone);
    if (silent) {
      assert(await page.evaluate(() => navigator.onLine));
      await context.setOffline(true);
    }
    titles.set(id, "Second turn");
    await page.reload();
    await pause(1500);
  } finally {
    unreachable = false;
    await context.setOffline(false);
  }
  await destination(page, phone, id, "Second turn");
  await pause(2500);
  assert.deepEqual(commands.filter(q => q["tag"] === "prompt" || q["tag"] === "steer"), []);
  assert.equal(await read(page, phone), text);
  assert.equal(beforeReload, text);
  assert(notice, "missing Steer refusal");
}

/** A Create that arrives long after the page has asked for it. "alone": nobody
 *  presses "Check creation", the page finds it by itself. */
async function lateCreate(context: BrowserContext, url: string, phone: boolean, how: "reload" | "tab" | "alone", marks = false) {
  const first = await opened(context, url, phone, ["rename", ...(marks ? ["holdMarks"] : [])]);
  const form = await creation(first, phone);
  const title = "Slow creation";
  await form.getByRole("textbox", { name: "Title", exact: true }).fill(title);
  const creates = () => commands.filter(row => row["tag"] === "create");
  createArrival = Promise.withResolvers<void>();
  createAnswer = Promise.withResolvers<void>();
  try {
    await form.getByRole("button", { name: START }).click();
    if (how !== "tab") await first.reload();
    await until("in flight", () => creates().length >= 1);
    const page = how === "tab" ? await context.newPage() : first;
    if (how === "tab") await page.goto(url);
    await page.waitForFunction(() => Reflect.get(globalThis, "matrixNewAccess") === "ready");
    const drawer = async () => { if (phone) await page.getByRole("button", { name: /^Open sessions$/ }).click(); };
    const request = creates()[0];
    assert(request);
    const { session, operation } = request;
    const open = () => page.getByRole("button", { name: /new session|create/i }).first().click();
    const dialog = page.getByRole("dialog", { name: "Create" });
    if (how !== "alone") {
      await drawer();
      await open();
      await dialog.getByRole("button", { name: "Check creation" }).click();
    }
    const reads = () => commands.filter(row => row["tag"] === "lookup" && row["operation"] === operation);
    // Only the numbered Create itself may be repeated, and only for a service
    // that keeps a ledger. Without one the page reads and does nothing else.
    const asked = () => reads().length + (marks ? creates().length - 1 : 0);
    // WebKit can drop the first copy with the old page. The new page then sends
    // it, and needs fifteen seconds to take that one for lost.
    await until("asks ahead of Create", () => asked() >= 1, marks ? 40_000 : 15_000);
    await pause(10_500);
    assert(marks || asked() >= 3, "it goes on asking");
    assert(!sessions.has(String(session)));
    if (how !== "alone") assert(!(await dialog.innerText()).includes("No creation was found"), "premature final refusal");
    createArrival.resolve();
    if (marks || how === "alone") createAnswer.resolve();
    // No further press.
    if (how === "alone") {
      await until("found", () => page.evaluate(() =>
        !Object.keys(sessionStorage).some(key => key.startsWith("matrix.pending-create."))), 25_000);
      // An open drawer holds its rows still, so it is opened behind the news.
      await pause(1500);
      await drawer();
      await (phone ? page.getByText(title, { exact: true }) : rowOf(page, String(session)).getByText(title))
        .filter({ visible: true }).first().waitFor();
      await open();
      await dialog.getByRole("button", { name: START }).waitFor();
      assert.equal(await dialog.getByRole("button", { name: "Check creation" }).count(), 0);
    } else
      await dialog.getByText("Creation completed. Open " + String(session) + " in Sessions.", { exact: true }).waitFor({ timeout: 25_000 });
    assert.equal(titles.get(String(session)), title);
    assert(reads().every(row => row["session"] === session));
    await pause(3000);
    for (const row of creates()) assert.deepEqual(row, request);
    if (!marks) assert.equal(creates().length, 1);
    assert.deepEqual([...sessions.keys()].filter(id => titles.get(id) === title), [session]);
  } finally {
    createArrival.resolve();
    createArrival = undefined;
    createAnswer.resolve();
    createAnswer = undefined;
  }
}

/** A person chooses a project and an agent. Where the program runs is said. */
async function headCreate(context: BrowserContext, url: string, phone: boolean) {
  const page = await opened(context, url, phone, ["head", "rename"]);
  const form = await creation(page, phone);
  // The Machine without files is no place for a project.
  assert(!(await form.innerText()).includes("ovh-us"));
  await form.getByText("Colocated · Workspace hawk · Runtime hawk").waitFor();
  await form.getByRole("combobox", { name: "Agent" }).click();
  await page.getByRole("option", { name: /Antigravity/ }).click();
  await form.getByText("Split · Workspace hawk · Runtime ovh-us").waitFor();
  await pictures(page, phone, "head-create");
  await form.getByRole("textbox", { name: "Title", exact: true }).fill("Far program");
  await form.getByRole("button", { name: START }).click();
  const creates = () => commands.filter(row => row["tag"] === "create");
  await until("one creation", () => creates().length === 1 && sessions.has(String(creates()[0]?.["session"])));
  assert.equal(creates()[0]?.["provider"], "antigravity");
  assert.equal(creates()[0]?.["project"], "demo");
  assert(requests.includes("/accounts/distant/v1/commands"), "another account was asked");
  const id = String(creates()[0]?.["session"]);
  await destination(page, phone, id, "Far program");
  await settle(page, phone, id, "Far program");
  if (phone) await page.getByRole("button", { name: /^Open sessions$/ }).click();
  await page.getByText(/ovh-us → hawk/).filter({ visible: true }).first().waitFor();
  await pictures(page, phone, "head-session");
}

async function reloadCreate(context: BrowserContext, url: string, phone: boolean, immediate: boolean) {
  const page = await opened(context, url, phone, ["rename"]);
  const form = await creation(page, phone);
  const title = "Typed before reload";
  await form.getByRole("textbox", { name: "Title", exact: true }).fill(title);
  commands = [];
  // Keep the response from reaching the form in both timings. Neither
  // a separate rename nor an automatic resubmit can rescue the title.
  const creates = () => commands.filter(row => row["tag"] === "create");
  createAnswer = Promise.withResolvers<void>();
  try {
    await form.getByRole("button", { name: START }).click();
    if (!immediate) await until("accepted", () => creates().length === 1);
    await page.reload();
  } finally {
    createAnswer.resolve();
    createAnswer = undefined;
  }
  await until("one creation", () => creates().length === 1 && sessions.has(String(creates()[0]?.["session"])));
  const id = String(creates()[0]?.["session"]);
  assert.equal(titles.get(id), title);
  // The original page stays on the previous session if the Create
  // response never arrives. Explicitly open the saved row before typing.
  await page.waitForFunction(() => Reflect.get(globalThis, "matrixNewAccess") === "ready");
  // A row that arrives while the drawer is open waits until it is closed.
  await page.getByText(title).first().waitFor({ state: "attached" });
  if (phone) await page.getByRole("button", { name: /^Open sessions$/ }).click();
  await rowOf(page, id).filter({ hasText: title }).click();
  await destination(page, phone, id, title);
  assert.deepEqual(prompts(), []);
  await settle(page, phone, id, title);
  assert.equal(creates().length, 1);
  assert.equal(titles.get(id), title);
}

/** The answer to a fork is read only after its line has gone. "down": there is
 *  no new line yet when it is read. */
async function forkAcross(context: BrowserContext, url: string, phone: boolean, down: boolean) {
  const page = await selection(context, url, phone);
  // Hold the page's read of the successful fork answer across a line replacement.
  await page.evaluate(() => {
    const original = window.fetch;
    window.fetch = async (...args) => {
      const response = await original(...args);
      const request = args[0];
      if (response.ok && String(request instanceof Request ? request.url : request).endsWith("/fork")) {
        const text = response.text.bind(response);
        response.text = async () => {
          const answer = await text();
          await new Promise<void>(resolve => window.addEventListener("release-answer", () => resolve(), {once:true}));
          return answer;
        };
        Reflect.set(window, "forkAnswered", true);
      }
      return response;
    };
  });
  await page.locator(phone ? "[data-review-explain]" : "[data-review-delegate]").filter({visible:true}).first().click();
  await page.waitForFunction(() => "forkAnswered" in window, undefined, {timeout:6000});
  assert.equal(copies.size, 1);
  const id = String([...copies.keys()][0]);
  commands = [];
  if (down) unreachable = true;
  else await page.evaluate(() => {
    window.addEventListener("matrix-connected", () => Reflect.set(window, "reconnected", true), {once:true});
  });
  for (const watcher of pages) watcher.end();
  if (down) {
    for (const line of lines) line.destroy();
    await pause(1500);
  } else {
    await page.waitForFunction(() => Reflect.get(window, "reconnected") === true);
  }
  await page.evaluate(() => window.dispatchEvent(new Event("release-answer")));
  if (down) {
    // Without a line the question stands in the editor of the fork.
    const asked = async () => String(await originalText(page, phone).catch(() => "")).includes("src/main.rs");
    await until("question in the editor of the fork", asked, 9000);
    unreachable = false;
    await page.evaluate(() => dispatchEvent(new Event("online")));
    await until("line back", () => pages.size > 0);
    await pause(3000);
    assert(await asked());
    assert.deepEqual(prompts(), []);
    assert.deepEqual(draftTexts(id), []);
    return;
  }
  await until("question in the fork's drafts", () => draftTexts(id).length === 1, 9000);
  await page.getByText(/saved to .*drafts/i).filter({visible:true}).first().waitFor({timeout:10000});
  assert.deepEqual(prompts(), []);
  assert.deepEqual(draftTexts("n-second"), []);
  assert.equal(draftTexts(id).length, 1);
  assert.match(draftTexts(id)[0]!, phone ? /Explain this code/ : /review\.start/);
  assert.match(draftTexts(id)[0]!, /src\/main\.rs/);
}

async function originalText(page: Page, phone: boolean): Promise<string> {
  const editor = phone ? page.locator("[data-mobile-primary-composer] :is(textarea[data-mobile-native-textarea], [contenteditable=true])").filter({visible:true}).first() : editorOf(page, false);
  return editor.evaluate(el => el instanceof HTMLTextAreaElement ? el.value :
    Reflect.get(el, "cmTile").root.view.state.doc.toString());
}
async function restoreWhileOpen(page: Page): Promise<void> {
  ledgerMark="b".repeat(24);
  for (const line of lines) line.destroy();
  await page.evaluate(()=> {
    const key=Object.keys(localStorage).find(k=>k.startsWith("matrix.joined.") && k.endsWith(".ledger"));
    if (!key) throw new Error("missing ledger");
    localStorage.setItem(key,"b".repeat(24));
    dispatchEvent(new StorageEvent("storage",{key,storageArea:localStorage,newValue:"b".repeat(24)}));
  });
}
async function addFile(page: Page): Promise<void> {
  const [picker] = await Promise.all([page.waitForEvent("filechooser"),
    page.getByRole("button", {name:/attach image or file/i}).first().click()]);
  await picker.setFiles({ name:"sample.txt", mimeType:"text/plain", buffer:Buffer.from("sample text") });
  await pause(600);
}
function gapProvider(): string {
  if (offers.has("antigravity")) return "antigravity";
  if (offers.has("claude-code")) return "claude-code";
  return "codex";
}

/** A device whose saved sign-in is past its local time. */
async function rvCached(context: BrowserContext, url: string, phone: boolean): Promise<Page> {
  const page = await opened(context, url, phone, ["holdMarks"]);
  await page.goto(url + "?session=n-second");
  const tail = page.getByText(history("n-second")).filter({ visible: true }).first();
  await tail.waitFor();
  await pause(2500);
  await page.evaluate(() => {
    const key = "cowboy:auth-status-cache", cached = JSON.parse(localStorage.getItem(key) ?? "null");
    localStorage.setItem(key, JSON.stringify({ ...cached, expiresAt: Date.now() - 1 }));
  });
  commands = [];
  offers.add("stallIdentity");
  const start = time();
  page.on("console", msg => {
    if (msg.type() === "error" || msg.text().startsWith("rv ")) console.log(msg.text());
  });
  page.on("pageerror", error => console.log("rv page error", error.message));
  page.on("request", request => {
    if (new URL(request.url()).pathname === "/v1/me") console.log("rv identity", time() - start, offers.has("stallIdentity"));
  });
  await page.addInitScript(() => {
    const ms = () => Math.round(performance.now());
    document.addEventListener("DOMContentLoaded", () => console.log("rv DOMContentLoaded", ms()));
    // The page keeps breadcrumbs in memory. Observe the records without
    // changing their contents or waiting for an upload during the outage.
    const push = Array.prototype.push;
    Array.prototype.push = new Proxy(push, {
      apply(target, receiver, args) {
        const n = Reflect.apply(target, receiver, args);
        const event = args[0];
        if (typeof event?.code === "string" && /^(delivery\.(send\.|anomaly\.)|network\.load\.replica)/.test(event.code)) {
          console.log("rv signal", ms(), event.code, JSON.stringify(event.fields));
        }
        return n;
      },
    });
  });
  await page.reload({ waitUntil: "commit" });
  const committed = time();
  const painted = async () => console.log("rv cached history visible", time() - committed,
    "ms after commit", await page.evaluate(() => Math.round(performance.now())), "ms since navigation, identity held", offers.has("stallIdentity"));
  try {
    await tail.waitFor({ timeout: 4000 });
  } catch (error) {
    // Retain the original failure. Observe a late paint without releasing identity.
    console.error("rv cached history missed 4 s", time() - committed);
    await tail.waitFor({ timeout: 16000 }).then(painted, () => console.error("rv still missing after 20 s"));
    throw error;
  }
  await painted();
  return page;
}

async function paidChoice(context: BrowserContext, url: string, send: boolean) {
  const page = await openWorkSession(context, url, ["pi", "paidFixture", "drafts"]);
  const panel = page.locator('aside[role="status"]').filter({ hasText: "Keep this paid text" });
  await panel.waitFor();
  assert.match(await panel.innerText(), /Not sent/);
  await panel.getByRole("button", { name: send ? "Send again" : "Take back" }).click();
  await panel.waitFor({ state: "detached" });
  const writes = commands.filter(c => c["tag"] === "prompt" || c["tag"] === "save_draft");
  assert.deepEqual(writes.map(c => [c["tag"], c["session"], c["text"]]),
    [[send ? "prompt" : "save_draft", "n-second", "Keep this paid text"]]);
}

async function hiddenPermission(context: BrowserContext, url: string, phone: boolean, visited: boolean) {
  const page = await openWorkSession(context, url, []);
  // What is there when a conversation opens is no news. The question is, so it
  // comes after the page has read everything.
  await confirmed(page);
  await pause(1000);
  const select = async (id: string) => {
    if (phone) await page.getByRole("button", { name: /^Open sessions$/ }).first().click();
    await rowOf(page, id).click();
    await destination(page, phone, id);
  };
  if (visited) await select("n-first");
  await page.evaluate(() => {
    let count = 0;
    Object.defineProperty(navigator, "vibrate", { configurable: true, value: () => {
      Reflect.set(window, "decisionBuzz", ++count);
      return true;
    } });
    Object.defineProperty(document, "hidden", { configurable: true, value: true });
    Object.defineProperty(document, "visibilityState", { configurable: true, value: "hidden" });
    document.dispatchEvent(new Event("visibilitychange"));
  });
  offers.add("hiddenForm");
  const signal = () => {
    for (const watcher of pages) watcher.write(JSON.stringify({ session: "n-second" }) + "\n");
  };
  signal();
  await page.waitForFunction(() => Reflect.get(window, "decisionBuzz") === 1, undefined, {timeout: 6000});
  signal();
  await pause(500);
  assert.equal(await page.evaluate(() => Reflect.get(window, "decisionBuzz")), 1);
  await page.evaluate(() => {
    Reflect.deleteProperty(document, "hidden");
    Reflect.deleteProperty(document, "visibilityState");
    document.dispatchEvent(new Event("visibilitychange"));
  });
  if (visited) await select("n-second");
  await page.locator("[data-approval-session]").filter({visible:true}).first().waitFor({timeout:5000});
}

function loginChoices(google: boolean, available: boolean) {
  return async (context: BrowserContext, url: string, phone: boolean) => {
      const page = await opened(context, url, phone, ["session_login", ...(google ? ["google"] : ["sharedCodex"]), ...(available ? ["loginBrowser"] : [])]);
      await beginSignIn(page, phone);
      const panel = page.locator("[data-subscription-authorization]");
      const target = google ? signInAddress : deviceAddress;
      const open = panel.getByRole("button", {name:"Open sign-in on this device"});
      await open.waitFor({timeout:5000});
      const machine = panel.getByRole("button", {name:/Open sign-in in this account/});
      if (available) {
        await machine.waitFor({timeout:5000});
        assert.equal(await panel.locator("button").first().innerText(),await machine.innerText());
      } else {
        await panel.getByText(/Machine browser is unavailable/).waitFor({timeout:5000});
        assert.equal(await machine.count(),0);
      }
      await clipboard(page,"works");
      await tapping(page,phone,panel.getByRole("button",{name:"Copy link",exact:true}));
      await until("copied link",async()=>await copied(page)===target);
      const fake = async (r: import("playwright").Route) => r.fulfill({contentType:"text/html",body:"<p>Fake page</p>"});
      await context.route(target,fake);
      const next = context.waitForEvent("page",{timeout:6000});
      await tapping(page,phone,open);
      const popup = await next;
      await popup.waitForLoadState();
      assert.equal(popup.url(),target);
      assert(await popup.evaluate(()=>!window.opener && document.referrer===""));
      await popup.close();
      await context.unroute(target,fake);
      await unkept(page,target);
      if (available) {
        await tapping(page,phone,machine);
        await until("opened machine browser",()=>requests.some(x=>x.includes("machine-browser/bound-fixture/open")));
      }
  };
}

const cases: Readonly<
  Record<string, (context: BrowserContext, url: string, phone: boolean) => Promise<void>>
> = {
  async removedCard(context, url, phone) {
    const page = await opened(context, url, phone, ["uploads"]);
    await type(page, phone, "keep this");
    await addFile(page);
    await page.getByRole("button", { name: "remove sample.txt" }).first().click();
    await pause(250);
    await send(page, phone, 4000);
    await until("send after removing file", () => prompts().length > 0, 5000);
    assert.equal(prompts().length, 1);
    assert.equal(String(prompts()[0]?.["text"]).trim(), "keep this");
    assert.equal(prompts()[0]?.["content"], undefined);
  },
  async newerDraft(context, url, phone) {
    const page = await opened(context, url, phone, ["uploads", "failUpload"]);
    uploadRefusal = Promise.withResolvers<void>();
    await type(page, phone, "previous");
    await addFile(page);
    await send(page, phone, 4000);
    await until("clear", async () => (await originalText(page, phone)) === "");
    // Send on a phone puts the keyboard away a moment later. Keys pressed then
    // reach no editor, and the refused text rightly returns to the empty one.
    // This case is about text that is there before the refusal.
    for (let n = 0; n < 5 && (await originalText(page, phone)) === ""; n++) {
      await type(page, phone, "newer");
      await pause(300);
    }
    assert.equal(await originalText(page, phone), "newer");
    uploadRefusal.resolve();
    await page.getByText(/Attachment upload not confirmed/).first().waitFor({timeout:8000});
    await pause(600);
    assert.equal(await originalText(page, phone), "newer");
    assert.equal(prompts().length, 0);
    assert.match(await page.locator("body").innerText(), /previous/);
    assert.doesNotMatch(await page.locator("body").innerText(), /HOLD UNCONFIRMED/i);
    uploadRefusal = undefined;
  },
  async uploadProgress(context, url, phone) {
    const page = await opened(context, url, phone, ["uploads", "stallAttachment"]);
    beat(8000);
    uploadRefusal = Promise.withResolvers<void>();
    try {
      await type(page, phone, "two attachments");
      const [picker] = await Promise.all([page.waitForEvent("filechooser"),
        page.getByRole("button", {name:/attach image or file/i}).first().click()]);
      await picker.setFiles([
        { name:"sample.txt", mimeType:"text/plain", buffer:Buffer.from("sample text") },
        { name:"slow.txt", mimeType:"text/plain", buffer:Buffer.from("slow text") },
      ]);
      await page.getByRole("button", {name:"remove slow.txt"}).first().waitFor();
      await send(page, phone, 4000);
      const uploads = () => requests.filter(r => r.startsWith("/v1/uploads/"));
      await until("two transfers", () => uploads().length >= 2);
      await page.getByText(/sample.txt.*11 of 11 bytes confirmed/).first().waitFor({timeout:4000});
      await page.getByText(/slow.txt.*0 of 9 bytes confirmed/).first().waitFor();
      const retry = page.getByRole("button", { name:"Retry slow.txt", exact:true }).first();
      await retry.waitFor({ timeout:12000 });
      assert.equal(await page.getByRole("button", { name:"Retry sample.txt" }).count(), 0);
      await shot(page, "stalled-file", phone);
      assert.equal(prompts().length, 0);
      await retry.click();
      await until("one prompt", () => prompts().length === 1, 5000);
      uploadRefusal.resolve();
      await pause(500);
      assert.equal(prompts().length, 1);
      const content = prompts()[0]?.["content"];
      assert(Array.isArray(content));
      assert.deepEqual(content.map((part:Json) => part["name"]), ["sample.txt","slow.txt"]);
      const path = (s:string) => "/v1/uploads/" + createHash("sha256").update(s).digest("hex");
      assert.deepEqual(uploads().sort(), [path("sample text"),path("slow text"),path("slow text")].sort());
      assert.equal(await retry.count(), 0);
    } finally {
      uploadRefusal.resolve();
      uploadRefusal = undefined;
    }
  },
  async uploadRefusal(context, url, phone) {
    const page = await opened(context, url, phone, ["uploads", "failUpload"]);
    await type(page, phone, "keep text");
    await addFile(page);
    const before = await originalText(page, phone);
    await send(page, phone, 4000);
    await page.getByText(/Attachment upload not confirmed/).first().waitFor({timeout:8000});
    await pause(600);
    assert.equal(await originalText(page, phone), before);
    assert(await page.getByRole("button", {name:"remove sample.txt"}).first().isVisible());
    assert.doesNotMatch(await page.locator("body").innerText(), /HOLD UNCONFIRMED/i);
    assert.equal(prompts().length, 0);
    offers.delete("failUpload");
    await send(page, phone, 4000);
    await until("restored file", () => prompts().length > 0);
    assert.equal(prompts()[0]?.["text"], before.trimEnd());
    assert.match(JSON.stringify(prompts()[0]?.["content"]), /sample\.txt/);
  },
  async largeRefusal(context, url, phone) {
    const page = await opened(context, url, phone, ["uploads"]);
    const text = "x".repeat(300000);
    await type(page, phone, text);
    const key = "matrix:composer-draft:" + await open(page);
    await page.evaluate(key => {
      const remove = Storage.prototype.removeItem;
      Storage.prototype.removeItem = function (name) {
        if (this === localStorage && name === key) Reflect.set(window, "clearedOversize", true);
        remove.call(this, name);
      };
    }, key);
    await send(page, phone, 5000);
    await page.getByText(/300000 bytes/).first().waitFor({ timeout: 6500 });
    await pause(450);
    assert(!await page.evaluate(() => Reflect.get(window, "clearedOversize")), "entered local outbox before size check");
    assert.equal((await originalText(page, phone)) === text, true);
    assert.doesNotMatch(await page.locator("body").innerText(), /HOLD UNCONFIRMED/i);
    assert.equal(prompts().length, 0);
    await fresh(page, phone, "shortened");
    await send(page, phone, 4000);
    await until("edited prompt", () => prompts().length > 0);
    assert.deepEqual(prompts().map(r => r["text"]), ["shortened"]);
  },
  async sendingLabel(context, url, phone) {
    start(["pending"]);
    running = "n-first";
    const page = context.pages()[0] ?? await context.newPage();
    await page.goto(url + "?session=n-first");
    await destination(page, phone, running);
    const snapshot = () => page.evaluate(async () => {
      const { messages } = await (await fetch("/api/sessions/n-first/bootstrap")).json();
      return {
        texts: messages.find((r: Json) => r["type"] === "sync_patch").value.queue.map((r: Json) => r["text"]),
        wait: messages.find((r: Json) => r["type"] === "session_updated").session.resource_wait,
      };
    });
    assert.deepEqual((await snapshot()).texts, ["Queued original"]);
    running = undefined;
    offers.add("duringDispatch");
    const update = () => { for (const watcher of pages) watcher.write(JSON.stringify({session:"n-first"}) + "\n"); };
    update();
    await pause(1100);
    const dispatch = await snapshot();
    assert.deepEqual(dispatch.texts, ["Waiting next"]);
    assert.equal(dispatch.wait, undefined); // outgoingWait defaults to Sending…
    assert.doesNotMatch(await page.locator("body").innerText(), /Delivery unconfirmed/);
    offers.add("confirmModel");
    update();
    assert.equal((await snapshot()).wait,"Waiting for the worker to confirm model and effort before the next prompt.");
    offers.delete("duringDispatch");
    update();
    const settled = await snapshot();
    assert.deepEqual(settled.texts, []);
    assert.equal(settled.wait, undefined);
    assert.equal(prompts().length, 0);
  },
  async longAway(context, url, phone) {
    start([]);
    busyTail = "saved";
    const page = context.pages()[0] ?? await context.newPage();
    await page.goto(url + "?session=n-second");
    await page.waitForFunction(() => document.body.innerText.includes("CHUNK22"));
    await pause(2500);
    awayEnd = 22 + Number(process.env["AWAY_MESSAGES"] ?? 878);
    if (process.env["AWAY_IDLE"]) extended = true;
    else running = "n-second";
    await page.goto(url + "?session=n-first");
    await destination(page, phone, "n-first");
    if (phone) await page.getByRole("button", { name: /^Open sessions$/ }).click();
    const row = rowOf(page, "n-second");
    await row.waitFor();
    const tap = time();
    await row.click();
    const text = page.locator('[data-transcript-session="n-second"]').filter({ visible: true }).first();
    await text.waitFor();
    await until("newest text while the old history is slow", async () =>
      (await text.innerText()).includes("CHUNK" + awayEnd), 5000);
    console.log("tap to newest", awayEnd - 22, time() - tap, "ms");
    if (awayEnd - 22 <= 40) await until("one page joins the saved prefix", async () => (await text.innerText()).includes("CHUNK2."));
    const chunks = (await text.innerText()).match(/CHUNK\d+/g)?.map(x => Number(x.slice(5))) ?? [];
    assert(chunks.length);
    assert.deepEqual(chunks, Array.from({ length: chunks.length }, (_, i) => awayEnd - chunks.length + i + 1));
  },
  async farQuestion(context, url, phone) {
    start([]);
    busyTail = "question";
    awayEnd = 1200; // Even eight full 128-frame pages cannot reach question 24.
    running = "n-second";
    const page = context.pages()[0] ?? await context.newPage();
    await page.goto(url + "?session=n-first");
    await destination(page, phone, "n-first");
    if (phone) await page.getByRole("button", { name: /^Open sessions$/ }).click();
    await rowOf(page, "n-second").click();
    const text = page.locator('[data-transcript-session="n-second"]').filter({ visible: true }).first();
    await until("latest reply", async () => (await text.innerText()).includes("CHUNK1200"));
    const go = page.getByRole("button", { name: "Go to the question", exact: true }).filter({ visible: true });
    await go.waitFor({ timeout: 4000 });
    const marker = () => text.evaluate(el => {
      const nodes = document.createTreeWalker(el, NodeFilter.SHOW_TEXT);
      for (let node = nodes.nextNode(); node; node = nodes.nextNode()) {
        const offset = node.textContent?.indexOf("CHUNK1200") ?? -1;
        if (offset < 0) continue;
        const range = document.createRange();
        range.setStart(node, offset);
        range.setEnd(node, offset + 9);
        return range.getBoundingClientRect().top;
      }
      throw Error("newest text disappeared during search");
    });
    await pause(350);
    const top = await marker();
    await pause(1200);
    const end = await marker();
    assert(Math.abs(end - top) < 2, "background search moved text " + top + " to " + end);
    if (process.env["QUESTION_PICTURES"]) await page.screenshot({ path: process.env["QUESTION_PICTURES"] + (phone ? "-phone.png" : "-desktop.png") });
    await go.click({ timeout: 4000 });
    const panel = page.locator('[data-approval-session="n-second"]:not([data-approval-target="unavailable"])').filter({ visible: true }).first();
    await panel.waitFor({timeout: 15000});
    assert((await panel.innerText()).includes("cargo test"));
    assert(await panel.evaluate(el => el.getBoundingClientRect().bottom > 0 && el.getBoundingClientRect().top < innerHeight));
    assert.equal(await go.count(), 0);
  },
  async shortTail(context, url, phone) {
    start([]);
    busyTail = "question";
    running = "n-second";
    const page = context.pages()[0] ?? await context.newPage();
    await page.goto(url + "?session=n-first");
    await destination(page, phone, "n-first");
    if (phone) await page.getByRole("button", { name: /^Open sessions$/ }).click();
    await rowOf(page, "n-second").click();
    await page.waitForFunction(() => document.body.innerText.includes("CHUNK27"));
    const panel = page.locator('[data-approval-session="n-second"]:not([data-approval-target="unavailable"])').filter({ visible: true }).first();
    await panel.waitFor({timeout: 4000});
    assert(await panel.evaluate(el => {
      const r = el.getBoundingClientRect();
      return r.bottom > 0 && r.top < innerHeight;
    }), "the question needs scrolling");
  },
  async savedTail(context, url, phone) {
    start([]);
    busyTail = "saved";
    const page = context.pages()[0] ?? await context.newPage();
    await page.goto(url + "?session=n-second");
    await page.waitForFunction(() => document.body.innerText.includes("CHUNK22"));
    await pause(2500);
    tailGate = Promise.withResolvers<void>();
    running = "n-second";
    await page.goto(url + "?session=n-first");
    await destination(page, phone, "n-first");
    if (phone) await page.getByRole("button", { name: /^Open sessions$/ }).click();
    await rowOf(page, "n-second").click();
    const text = page.locator('[data-transcript-session="n-second"]').filter({ visible: true }).first();
    await text.waitFor();
    try {
      await until("the saved reply before the service answers", async () => (await text.innerText()).includes("CHUNK22"));
    } finally {
      tailGate.resolve();
      tailGate = undefined;
    }
    await until("the saved reply and new messages together", async () => {
      const chunks: string[] = (await text.innerText()).match(/CHUNK\d+/g) ?? [];
      assert(chunks.includes("CHUNK22"), "saved text disappeared");
      if (!chunks.includes("CHUNK27")) return false;
      assert.deepEqual(chunks, Array.from({length:26}, (_, i) => "CHUNK" + (i + 2)));
      return true;
    });
  },
  async stopRace(context, url, phone) {
    if (!phone) return;
    const page = context.pages()[0] ?? await context.newPage();
    for (let tap = 0; tap < 4; tap++) {
      start(["liveTurn"]);
      running = "n-first";
      await page.goto(url + "?session=n-first");
      await destination(page, phone, running);
      await pause(1500);
      await page.getByRole("button", { name: /^cancel$/i }).and(page.locator(":enabled"))
        .filter({ visible: true }).first().tap();
      const stop = page.getByRole("dialog").getByRole("button", { name: /^Stop$/i });
      await pause(700);
      assert(await stop.first().isVisible(), "opening tap dismissed the Stop sheet");
      await page.touchscreen.tap(10, 30);
      await stop.first().waitFor({ state: "hidden", timeout: 2000 });
      assert(!commands.some(row => row["tag"] === "stop"), "dismissing must not stop the turn");
    }
  },
  async finishedDialog(context, url, phone) {
    start(["liveTurn"]);
    running = "n-first";
    const page = context.pages()[0] ?? await context.newPage();
    await page.goto(url + "?session=n-first");
    await destination(page, phone, running);
    await page.getByRole("button",{name:phone ? /^cancel$/i : /^Stop current/i}).filter({visible:true}).first().click({timeout:4500});
    const title = page.getByText(/Stop (the running|current) turn\?/).first();
    await title.waitFor({timeout:3000});
    running = undefined;
    for (const watcher of pages) watcher.write(JSON.stringify({session:"n-first"}) + "\n");
    await title.waitFor({state:"hidden",timeout:5000});
    assert(!commands.some(row => row["tag"] === "stop"));
  },
  ...Object.fromEntries(gaps.map(({ name, provider, lead, away, reload }) => [
    name,
    async (context: BrowserContext, url: string, phone: boolean) => {
      let page: Page;
      await deliveryGap(context, {
        async open(provider) {
          page = await opened(context, url, phone, ["slowReceipt", "deliveryGap", provider]);
          await page.goto(url + "?session=n-second");
          await destination(page, phone, "n-second");
          await page.waitForFunction(() => Reflect.get(window, "matrixNewAccess") === "ready");
          await until("stored shell", () => page.evaluate(async () => !!await caches.match("/")));
          return page;
        },
        async type(text) {
          if (phone) {
            // The previous Send dismisses the keyboard again on the next
            // frame. Finish that pass before Playwright focuses and inserts.
            await page.evaluate(() => new Promise<void>(done => requestAnimationFrame(() => done())));
            await editorOf(page, true).fill(text);
          } else await type(page, false, text);
          await until("text in composer", async () => await read(page, phone) === text, 4000);
        },
        async send() {
          if (phone) {
            await page.getByRole("button", { name: /^(send|choose delivery|enqueue message)$/i }).first().click({ timeout: 4000 });
            const next = page.locator("[data-delivery-command=next]").filter({ visible: true }).first();
            if (await next.isVisible()) await next.click();
          } else await send(page, phone, 4000);
          await until("composer cleared", async () => !(await read(page, phone))?.includes("gap"), 4000);
        },
        watching: () => pages.size > 0,
        arrived: prompts,
        accepted: () => sessions.get("n-second")!,
        cut(value) { unreachable = value; },
      }, provider, lead, away, reload);
    },
  ])),
  async phoneQueuedEdit(context, url, phone) {
    if (!phone) return;
    start(["pending"]);
    running = "n-first";
    const page = context.pages()[0] ?? await context.newPage();
    await page.goto(url + "?session=n-first");
    await page.getByRole("button", { name: /^Expand queued messages/i }).tap();
    await page.getByRole("button", { name: "message actions", exact: true }).tap();
    await page.getByRole("menuitem", { name: "Edit", exact: true }).tap();
    const editor = page.locator("[data-mobile-pending-editor] textarea:visible").first();
    await editor.waitFor({ timeout: 3500 });
    assert.equal(await editor.inputValue(), "Queued original");
    await editor.fill("Edited once");
    assert.equal(await editor.inputValue(), "Edited once");
    assert(!commands.some((q) => q["tag"] === "prompt"));
  },
  async unchangedShell(context, url, phone) {
    const page = await opened(context, url, phone, ["shellValidator"]);
    await until("stored validator", () => page.evaluate(async () => !!(await caches.match("/"))?.headers.get("etag")));
    shellBytes.length = 0;
    assert(await page.evaluate(async () => {
      const response = await fetch("/?cowboy-bundle-probe=again", { cache: "no-store" });
      return response.ok && (await response.text()).includes("cowboy-web-build");
    }));
    assert(shellBytes.length > 0);
    const before = shellBytes.length;
    assert(await page.evaluate(async () => {
      const channel = new MessageChannel();
      const done = new Promise<boolean>(resolve => { channel.port1.onmessage = e => resolve(e.data.ok); });
      navigator.serviceWorker.controller?.postMessage({type:"matrix.refresh-shell"}, [channel.port2]);
      return done;
    }));
    assert(shellBytes.length > before);
    assert.equal(shellBytes.reduce((sum, size) => sum + size, 0), 0);
  },
  async restoredBootstrap(context,url,phone) {
    const page=await opened(context,url,phone);
    listGate=Promise.withResolvers<void>();
    try {
      await page.reload();
      await page.waitForFunction(() => Reflect.get(globalThis, "matrixNewAccess") === "ready");
      const pending=page.evaluate(async()=> (await fetch("/api/sessions/n-first/bootstrap")).status);
      assert.equal(await Promise.race([pending, pause(4000).then(() => "blocked on list")]),200);
    } finally {listGate.resolve();listGate=undefined;}
  },
  async removedDraft(context,url,phone) {
    const page=await opened(context,url,phone,["withdrawnFixture"]);
    const drafts=await page.evaluate(async()=>{
      const body=await (await fetch("/api/sessions/n-first/bootstrap")).json();
      return body.messages.find((row:Json)=>row["type"]==="sync_patch").value.drafts.map((item:Json)=>item["text"]);
    });
    assert.deepEqual(drafts,["Recoverable"]);
  },
  async restoredPin(context, url, phone) {
    const page = await opened(context, url, phone, ["message_pins"]);
    projectsGate = Promise.withResolvers<void>();
    try {
      await page.reload();
      await page.waitForFunction(() => Reflect.get(globalThis, "matrixNewAccess") === "ready");
      const pending = page.evaluate(async () => {
        const res = await fetch("/api/pinned-docs/n-pin-example");
        return [res.status, (await res.json()).text];
      });
      await pause(250);
      projectsGate.resolve();
      assert.deepEqual(await pending, [200, "Pinned evidence"]);
    } finally {
      projectsGate.resolve();
      projectsGate = undefined;
    }
    assert(!requests.includes("/v1/pins/remove"));
  },
  async repinReply(context,url,phone) {
    unpinned=false;
    const page=await opened(context,url,phone,["message_pins"]);
    const states=await page.evaluate(async()=>{
      const path="/api/pinned-docs/n-pin-example";
      const result=[];
      for (const status of ["unpinned","active"]) {
        const reply=await fetch(path,{method:"PATCH",headers:{"content-type":"application/json"},body:JSON.stringify({status})});
        result.push([reply.status,(await reply.json()).status,(await (await fetch(path)).json()).doc?.status]);
      }
      return result;
    });
    assert.deepEqual(states,[[200,"unpinned","unpinned"],[200,"active","active"]]);
    assert(!requests.includes("/v1/pins/remove"));
  },
  async phoneColdPin(context, url, phone) {
    if (!phone) return;
    start(["message_pins"]);
    const page = context.pages()[0] ?? await context.newPage();
    await page.goto(url + "#pinned-docs/n-pin-example");
    const sheet = page.locator('[data-mobile-pinned-doc="n-pin-example"]');
    await sheet.getByText("Pinned evidence", { exact: true }).first().waitFor({ timeout: 9000 });
    assert.equal(new URL(page.url()).hash, "#pinned-docs/n-pin-example");
    await page.reload();
    await sheet.getByText("Pinned evidence", { exact: true }).first().waitFor({ timeout: 9000 });
    await page.keyboard.press("Escape");
    await sheet.waitFor({ state: "detached", timeout: 3500 });
    await until("address without the document", () => new URL(page.url()).hash === "");
    assert(requests.includes("/v1/pins/read"));
    assert(!requests.includes("/v1/pins/remove"));
  },
  async legacyUndo(context, url, phone) {
    start(["trash"]);
    const page = context.pages()[0] ?? await context.newPage();
    await page.goto(url + "?session=n-first");
    await page.getByText(history("n-first")).filter({ visible: true }).first().waitFor();
    const menu = await rowMenu(page, phone, "n-second");
    await menu.getByRole("menuitem", { name: /^Move to Trash/ }).click();
    if (!phone) await page.locator("[data-session-trash-confirm]").click();
    await until("trashed", () => trashed.has("n-second"));
    await openTrash(page, phone);
    await page.getByRole("button", { name: "Trash actions", exact: true }).click();
    await page.getByRole("dialog").getByRole("button", { name: "Undo history", exact: true }).click();
    const entry = page.locator("[data-undo-entry]").filter({ hasText: "Title n-second" });
    await entry.getByRole("button", { name: "Undo", exact: true }).click();
    await until("undo", () => !trashed.has("n-second"));
    await entry.locator('[data-undo-state="used"]').waitFor();
    assert.deepEqual(commands.filter(q => q["tag"] === "restore").map(q => q["session"]), ["n-second"]);
  },
  async legacyNavigate(context, url, phone) {
    start([]);
    const page = context.pages()[0] ?? await context.newPage();
    await page.goto(url + "?session=n-first");
    await page.getByText(history("n-first")).filter({ visible: true }).first().waitFor();
    if (phone) {
      await page.getByRole("button", { name: "Open sessions", exact: true }).click();
      await page.getByText("Title n-second", { exact: true }).filter({ visible: true }).first().click();
    } else {
      await shortcut(page, "Shift+p");
      const search = page.locator('input[aria-label="Search"]:visible');
      await search.fill("Title n-second");
      await search.press("Enter");
    }
    await page.getByText(history("n-second")).filter({ visible: true }).first().waitFor();
    assert.equal(prompts().length, 0);
  },
  async legacyInfo(context, url, phone) {
    start(["info"]);
    const page = context.pages()[0] ?? await context.newPage();
    await page.goto(url + "?session=n-first");
    await page.getByText(history("n-first")).filter({ visible: true }).first().waitFor();
    if (phone) {
      const menu = await rowMenu(page, phone, "n-second");
      await menu.getByRole("menuitem", { name: /^Info/ }).click();
    } else {
      // Desktop has a details peek rather than the phone's Info menu.
      await rowOf(page, "n-second").focus();
      await page.keyboard.press("g");
      await page.keyboard.press("h");
      const peek = page.locator("[data-sidebar-peek-card]:visible");
      await peek.waitFor();
      const details = await peek.innerText();
      assert.match(details, /fixture/i);
      assert.match(details, /demo/);
      const info = await page.evaluate(async () => {
        const reply = await fetch("/api/sessions/n-second/info");
        if (!reply.ok) throw Error(String(reply.status));
        return reply.text();
      });
      for (const text of ["/tree/n-second", "/src/demo", "fixture"]) assert(info.includes(text));
      return;
    }
    for (const text of ["/tree/n-second", "/src/demo", "fixture"])
      await page.getByText(text, { exact: true }).filter({ visible: true }).first().waitFor();
  },
  async legacyFolder(context, url, phone) {
    start(["folders", "rename"]);
    const page = context.pages()[0] ?? await context.newPage();
    await page.goto(url + "?session=n-first");
    await page.getByText(history("n-first")).filter({ visible: true }).first().waitFor();
    const form = await creation(page, phone);
    await form.getByRole("tab", { name: "Folder" }).click();
    await form.getByRole("textbox", { name: "Folder name" }).fill("Work");
    arranged.lose = true;
    await form.getByRole("button", { name: /^Create folder/ }).click();
    await until("one folder", () => arranged.folders.length === 1);
    const id = arranged.folders[0]?.id;
    assert(id);
    await form.waitFor({ state: "hidden" });
    if (phone) {
      const menu = await rowMenu(page, phone, "n-second");
      await menu.getByRole("menuitem", { name: /^Move to folder/ }).click();
      await page.locator(`[data-folder-pick="${id}"]`).click();
    } else {
      await fileInFirstFolder(page);
    }
    await until("filed", () => arranged.places.get("n-second") === id);
    arranged.change("other", { tag: "rename", id, name: "Renamed folder" });
    for (const watcher of pages) watcher.write("{}\n");
    await page.getByText("Renamed folder", { exact: true }).filter({ visible: true }).first().waitFor();
    assert.equal(arranged.folders.length, 1);
    if (phone) {
      await page.getByRole("button", { name: "folder actions Renamed folder", exact: true }).click();
      await page.getByRole("menuitem", { name: "Move to Trash" }).click();
    } else {
      await page.locator("[data-desktop-folder-row]").filter({ hasText: "Renamed folder" }).first().focus();
      await page.keyboard.press("x");
    }
    const sheet = page.getByRole("dialog").filter({ has: page.locator("[data-delete-folder-item]") });
    await sheet.getByRole("button", { name: "Keep all" }).click();
    const before = arranged.seen.size;
    const primary = sheet.locator("[data-session-action-primary]");
    if (!phone) await primary.press("Control+Enter");
    await primary.click();
    await page.getByText("Not available in the new Matrix yet", { exact: false }).first().waitFor();
    assert.equal(arranged.seen.size, before);
    assert.equal(arranged.places.get("n-second"), id);
    assert.equal(arranged.folders.length, 1);
  },
  async legacyTrashFolder(context, url, phone) {
    start(["folders", "trash", "folder_trash"]);
    arranged.change("create", { tag: "create", id: "work", name: "Work" });
    arranged.change("file", { tag: "file", sessions: ["n-second"], folder: "work" });
    const page = context.pages()[0] ?? await context.newPage();
    await page.goto(url + "?session=n-first");
    await page.getByText(history("n-first")).filter({ visible: true }).first().waitFor();
    if (phone) {
      await page.getByRole("button", { name: /^Open sessions$/ }).click();
      await page.getByRole("button", { name: "folder actions Work", exact: true }).click();
      await page.getByRole("menuitem", { name: "Move to Trash" }).click();
    } else {
      await page.locator("[data-desktop-folder-row]").filter({ hasText: "Work" }).first().focus();
      await page.keyboard.press("x");
    }
    await page.locator("[data-session-action-primary]").click();
    await until("folder moved", () => trashed.has("n-second"));
    await openTrash(page, phone);
    const folder = rowOf(page, "trash:folder:work");
    await folder.click();
    await rowOf(page, "trash:session:n-second").waitFor();
    if (phone) await page.getByRole("button", { name: "Trash item actions Work", exact: true }).click();
    else {
      await folder.focus();
      await page.keyboard.press("s");
    }
    await page.getByRole("button", { name: /^Restore(?! and)/ }).click();
    await until("folder restored", () => !trashed.has("n-second"));
    assert.deepEqual([...arranged.seen.values()].map((q) => q["tag"]), ["create", "file", "folder_trash", "folder_restore"]);
    assert.equal(arranged.places.get("n-second"), "work");
  },
  async legacyFork(context, url, phone) {
    start(["fork", "info", "folders"]);
    const page = context.pages()[0] ?? await context.newPage();
    await page.goto(url + "?session=n-first");
    await page.getByText(history("n-first")).filter({ visible: true }).first().waitFor();
    const menu = await rowMenu(page, phone, "n-second");
    await menu.getByRole("menuitem", { name: /^Replace or fork/ }).click();
    await page.locator("[data-new-session-editor]").waitFor();
    loseFork = true;
    await page.getByRole("dialog").getByRole("button", { name: /^Fork( to new session)?(?! with)/ }).last().click();
    await until("fork receipt", () => commands.some(q => q["tag"] === "lookup" && copies.has(String(q["session"]))));
    await page.locator("[data-new-session-editor]").waitFor({ state: "hidden" });
    assert.equal(copies.size, 1);
    const [session] = copies.keys();
    const forks = commands.filter(q => q["tag"] === "fork");
    assert.equal(forks.length, 1);
    assert.equal(forks[0]?.["source"], "n-second");
    assert.equal(forks[0]?.["session"], session);
    assert.deepEqual(commands.filter(q => q["tag"] === "lookup" && q["session"] === session),
      [{ tag: "lookup", session, operation: forks[0]?.["operation"] }]);
    assert.equal(prompts().length, 0);
  },
  async legacyList(context, url, phone) {
    start(["info", "rename", "trash", "hibernate", "mute", "folders"]);
    const page = context.pages()[0] ?? await context.newPage();
    await page.goto(url + "?session=n-first");
    await page.getByText(history("n-first")).filter({ visible: true }).first().waitFor();
    const item = async (name: RegExp) =>
      (await rowMenu(page, phone, "n-second")).getByRole("menuitem", { name });
    await clickRename(await item(/^Rename/));
    await renamed(page, "Title n-second", "Second session");
    await (await item(/^Hibernate/)).click();
    await until("hibernate", () => asleep.has("n-second"));
    await (await item(/^Mute notifications/)).click();
    await until("mute", () => muted.has("n-second"));
    await page.reload();
    await page.getByText(history("n-first")).filter({ visible: true }).first().waitFor();
    await (await item(/^Unmute notifications/)).click();
    await until("unmute", () => !muted.has("n-second"));
    await (await item(/^Move to Trash/)).click();
    if (!phone) await page.locator("[data-session-trash-confirm]").click();
    await until("trash", () => trashed.has("n-second"));
    await openTrash(page, phone);
    await page.locator('[data-desktop-item="trash:session:n-second"]').filter({ visible: true }).click();
    await page.getByRole("button", { name: /^Restore(?! and)/ }).click();
    await until("restore", () => !trashed.has("n-second"));
    assert.deepEqual(commands.map(r => r["tag"]).filter(tag =>
      ["rename", "hibernate", "mute", "trash", "restore", "restore_shown", "prompt"].includes(String(tag))),
      ["rename", "hibernate", "mute", "mute", "trash", "restore_shown"]);
  },
  async legacyCreate(context, url, phone) {
    start(["folders"]);
    const page = context.pages()[0] ?? await context.newPage();
    await page.goto(url + "?session=n-first");
    await page.getByText(history("n-first")).filter({ visible: true }).first().waitFor();
    const form = await creation(page, phone);
    const title = await form.getByRole("textbox", { name: "Title", exact: true }).inputValue();
    assert(title.trim().length > 0);
    await form.getByRole("button", { name: START }).click();
    await until("creation", () => commands.some(q => q["tag"] === "create"));
    const creates = commands.filter(q => q["tag"] === "create");
    assert.equal(creates.length, 1);
    const id = String(creates[0]?.["session"]);
    await destination(page, phone, id, title);
    await type(page, phone, "only this session");
    await send(page, phone, 5000);
    await until("sent", () => prompts().length > 0);
    assert.deepEqual(prompts().map(q => q["session"]), [id]);
  },
  // A real page with only the service behind it. Lose the acceptance reply
  // and reopen the page. Any outbox replay must look up the same operation.
  async legacyPrompt(context, url, phone) {
    start([]);
    const page = context.pages()[0] ?? (await context.newPage());
    const id = "n-second";
    await page.goto(url + "?session=" + id);
    await page.getByText(history(id)).filter({ visible: true }).first().waitFor();
    const text = "remember this exact prompt";
    await type(page, phone, text);
    assert.equal(await read(page, phone), text);
    lost = true;
    await send(page, phone, 5000);
    await until("one prompt", () => prompts().length > 0);
    const operation = prompts()[0]?.["operation"];
    assert(typeof operation === "string" && operation.length > 0);
    lost = false;
    await page.reload();
    await page.getByText(text, { exact: true }).filter({ visible: true }).first().waitFor();
    await until("reconnected", () => commands.filter((row) => row["tag"] === "list").length >= 2);
    assert.deepEqual(prompts().map((r) => [r["session"], r["operation"], r["text"]]), [[id, operation, text]]);
  },
  async extensionManagement(context, url, phone) {
    const page = await openWorkSession(context, url, ["manageExtensions", "tree", "changes"]);
    const button = (name: string) => page.getByRole("button", { name, exact: true }).filter({ visible: true }).first();
    if (phone) {
      await button("Open code").click();
      await button("Git changes").click();
      await page.getByText("fresh.txt").filter({ visible: true }).first().waitFor();
      await button("More review actions").click();
      await button("Open extensions").click();
    } else {
      await page.getByRole("button",{name:/Open the Desktop leader/}).click();
      await page.keyboard.press("x");
    }
    await button("Manage extensions").click();
    await button("Install").click();
    await page.getByText("1.0.0 · active", {exact:true}).first().waitFor();
    await button("Uninstall").click();
    await page.getByText("Uninstall extension",{exact:true}).filter({visible:true}).first().waitFor();
    await page.locator("button.MuiButton-contained").filter({hasText:"Uninstall",visible:true}).last().click();
    await page.getByText("Extension uninstalled.",{exact:true}).first().waitFor();
    assert.equal(requests.filter(p => p.endsWith("/tools/install")).length,1);
    assert.equal(requests.filter(p => p.endsWith("/tools/uninstall")).length,1);
  },
  /** An agent asks, a person signs in again and comes back to the same question. */
  async extensionRequest(context, url, phone) {
    const page = await openWorkSession(context, url, ["installAsk"]);
    const card = () => page.locator('[data-approval-target="install:ask-1"]').filter({ visible: true }).first();
    const press = async (name: string) => {
      await card().waitFor();
      // A press that lands as the card appears does not count. Wait until the card hears one.
      await card().evaluate(el => new Promise<void>(open => {
        let heard = false;
        el.addEventListener("pointerdown", () => { heard = true; });
        const ask = (): void => {
          el.dispatchEvent(new PointerEvent("pointerdown", { bubbles: true }));
          if (heard) open();
          else requestAnimationFrame(ask);
        };
        ask();
      }));
      await card().getByRole("button", { name: new RegExp("^" + name) }).click();
    };
    await card().getByText("Install tickets 1.0.0 on ").first().waitFor();
    await card().getByText(/unknown publisher/).waitFor();
    for (const text of ["The publisher changes from fixture to somebody.", "https://xn--gthub-n2e.com/tickets.json", "sha256:" + "1".repeat(64)])
      await card().getByText(text).waitFor();
    await card().getByText("Reason given by the agent, not checked:").waitFor();
    assert.equal(await card().getByRole("button", { name: /always/i }).count(), 0);
    await pictures(page, phone, "extension-request");
    await press("Install");
    await card().getByText("Continue to Cardea", { exact: true }).click();
    await page.getByRole("link", { name: "Continue" }).click();
    await page.getByText(history("n-second")).filter({ visible: true }).first().waitFor();
    assert.equal(installAnswers.length, 1);
    await press("Install");
    await until("the second answer", () => installAnswers.length === 2);
    await card().waitFor({ state: "detached" });
    assert.deepEqual(installAnswers[0], installAnswers[1]);
    assert.deepEqual(installAnswers[1], { session: "n-second", operation: "ask-1", binding: "sha256:" + "2".repeat(64), install: true });
  },
  /** An old sign-in leads to a new one and back to the same place. Nothing is sent again. */
  async freshSignIn(context, url, phone) {
    const page = await openWorkSession(context, url, ["manageExtensions", "tree", "changes", "session_tools", "staleSignIn", "staleTools"]);
    const button = (name: string) => page.getByRole("button", { name, exact: true }).filter({ visible: true }).first();
    const again = async (shot: string) => {
      await page.getByText("Verify with Cardea", { exact: true }).filter({ visible: true }).waitFor();
      await pictures(page, phone, shot);
      await page.locator('a[href="/auth/sign-in"]').filter({ visible: true }).click();
      issuer = "approve";
      await page.getByRole("link", { name: "Continue", exact: true }).click();
      await page.getByText(history("n-second")).filter({ visible: true }).first().waitFor({ state: "attached" });
    };
    await settings(page, phone);
    const allowed = page.locator("[data-session-tools] input[aria-label='Allow agent calls']").filter({ visible: true }).first();
    await settledControl(allowed);
    await allowed.click();
    const changes = () => commands.filter((c) => record(c["change"])).length;
    await again("fresh-sign-in-tools");
    await settledControl(allowed);
    assert(await allowed.isChecked());
    assert.equal(changes(), 1);
    await allowed.click();
    await until("the change of the tools", () => changes() === 2);
    await page.goto(url + "?session=n-second");
    await page.getByText(history("n-second")).filter({ visible: true }).first().waitFor();
    if (phone) {
      await button("Open code").click();
      await button("Git changes").click();
      await page.getByText("fresh.txt").filter({ visible: true }).first().waitFor();
      await button("More review actions").click();
      await button("Open extensions").click();
    } else {
      await page.getByRole("button", { name: /Open the Desktop leader/ }).click();
      await page.keyboard.press("x");
    }
    await button("Manage extensions").click();
    const installs = () => requests.filter((p) => p.endsWith("/tools/install")).length;
    await button("Install").click();
    await again("fresh-sign-in-extension");
    await button("Install").waitFor();
    await pictures(page, phone, "fresh-sign-in-back");
    assert.equal(installs(), 1);
    await button("Install").click();
    await page.getByText("1.0.0 · active", { exact: true }).first().waitFor();
    assert.equal(installs(), 2);
  },
  async emptyExperiments(context, url, _phone) {
    const page = await openWorkSession(context, url, ["experiments"]);
    await page.evaluate(() => {
      window.dispatchEvent(new CustomEvent("cowboy:open-app-settings", { detail: { tab: "experiments" } }));
    });
    await page.locator("[data-experiments-empty]").filter({ visible: true }).first().waitFor();
    assert(requests.includes("/v1/settings/experiments"));
    for (const command of ["pause", "fence"]) {
      const [status, reason] = await page.evaluate(async action => {
        const response = await fetch("/api/experiments/absent/" + action, { method: "POST", body: "{}" });
        return [response.status, await response.text()] as const;
      }, command);
      assert.equal(status, 409);
      assert.match(reason, /no experiments/);
    }
  },
  async evaluate(context, url, phone) {
    const page = await openWorkSession(context, url, ["evaluate"]);
    if (phone) await page.evaluate(() => {
      window.dispatchEvent(new CustomEvent("cowboy:open-app-settings", { detail: { tab: "evals" } }));
    });
    else await page.evaluate(() => { location.hash = "evals"; });
    await page.getByText(/Sessions with a held/).filter({ visible: true }).first().waitFor();
    assert(requests.includes("/v1/settings/evals"));
  },
  async observeSessions(context, url, phone) {
    const page = await openWorkSession(context, url, ["observe"]);
    await page.evaluate(() => {
      window.dispatchEvent(new CustomEvent("cowboy:open-app-settings", { detail: { tab: "logs" } }));
    });
    await page.getByText(/Last session update/).filter({ visible: true }).first().waitFor();
    assert(requests.includes("/v1/settings/observability"));
    // The logs of the page are kept. Only their size, age and limits are unknown.
    await page.getByRole("tab", { name: /Storage & Health/ }).click();
    await page.getByText("Size, age and limits are not reported.").waitFor();
    assert.equal(await page.getByText("Available", { exact: true }).count(), 1);
    await pictures(page, phone, "observe-storage");
  },
  async maintain(context, url, phone) {
    const page = await openWorkSession(context, url, ["maintain"]);
    await page.evaluate(() => {
      window.dispatchEvent(new CustomEvent("cowboy:open-app-settings", { detail: { tab: "account" } }));
    });
    if (!phone) {
      await page.getByText(/^Session maintenance$/).filter({ visible: true }).first().click();
      await page.locator("[data-machine-resources=fixture]").waitFor();
      assert.equal(await page.locator("[data-session-maintenance] input:enabled").count(), 0);
    }
    assert(!requests.some(path => path.endsWith("/fixture/maintenance")));
  },
  async fleetRelease(context, url, _phone) {
    const page = await openWorkSession(context, url, ["fleet"]);
    await page.evaluate(() => {
      window.dispatchEvent(new CustomEvent("cowboy:open-app-settings", { detail: { tab: "upgrades" } }));
    });
    await page.getByText(/Controller 3.2.1/).filter({ visible: true }).first().waitFor();
    assert(requests.includes("/v1/settings/upgrades"));
    await page.getByText("worker-report", { exact: true }).first().waitFor();
  },
  async endAll(context, url, phone) {
    const page = await openWorkSession(context, url, ["endAll"]);
    await page.evaluate(() => {
      window.dispatchEvent(new CustomEvent("cowboy:open-app-settings", { detail: { tab: "account" } }));
    });
    if (!phone) await page.getByText(/^Sign out$/).filter({ visible: true }).first().click();
    await page.getByText(/^Sign out all Matrix sessions/).filter({ visible: true }).first().click();
    if (!phone) await page.getByRole("button", { name: "Sign out everywhere" }).click();
    await until("all sessions", () => requests.includes("/auth/sign-out-all"));
    await page.locator("a[href='/auth/sign-in']").filter({ visible: true }).first().waitFor();
    assert.equal(requests.filter(path => path.startsWith("/auth/sign-out")).length, 1);
  },
  async drafts(context, url, phone) {
    libraryText = "Notes for later";
    libraryRevision = 1;
    const page = await opened(context, url, phone, ["draft_library"]);
    await page.evaluate(() => { location.hash = "drafts"; });
    const editor = page.locator(phone
      ? "[data-draft-body] textarea[data-mobile-native-textarea]"
      : "[data-draft-body] .cm-content").filter({ visible: true }).first();
    const body = () => editor.evaluate((el) => el instanceof HTMLTextAreaElement ? el.value : el.textContent ?? "");
    await until("draft opened", async () => (await body()).includes("Notes for later"));
    assert.equal(new URL(page.url()).hash, "#drafts/memo");
    await editor.click();
    if (!phone) {
      await page.keyboard.press("Escape");
      await page.keyboard.press("i");
    }
    await page.keyboard.insertText("packed");
    await until("draft persisted", () => libraryText.includes("packed"));
    if (results) await page.screenshot({ path: join(results, "drafts-" + (phone ? "phone" : "desktop") + ".png") });
    await page.reload();
    await until("draft restored", async () => (await body()).includes("packed"));
    assert.deepEqual(prompts(), []);
  },
  async workArea(context, url, phone) {
    const keys = ["conversation_pages", "conversation_branches", "message_document", "work_tabs", "documents"];
    const page = await openWorkSession(context, url, [...keys, "tree", "fork"]);
    await page.waitForFunction(keys => keys.every(key => Reflect.get(globalThis, "matrixOffers")?.[key] === true), keys);
    if (phone) {
      await settings(page, true);
      await page.getByRole("button", { name: "Expand queue and view" }).click();
      const toggle = page.locator(".MuiCollapse-entered").getByText("Page view", { exact: true }).locator("../..").locator("input");
      await clickExpanded(toggle);
      assert(await toggle.isChecked());
    } else {
      await page.getByRole("button", { name: "Switch to Explore view" }).first().click();
      await page.getByRole("button", { name: "Switch to History view" }).first().click();
      await page.locator("[data-desktop-branch-switcher]").first().click();
      await page.getByLabel("Branches & lineage").first().waitFor();
      await page.keyboard.press("Escape");
      await page.getByRole("button", { name: /^New work tab/ }).first().click();
      await page.locator("[role=option],[role^=menuitem]").filter({ hasText: /^Plan/ }).first().click();
      await page.getByText("README.md", { exact: true }).filter({ visible: true }).first().waitFor();
    }
    if (results) await page.screenshot({ path: join(results, phone ? "work-phone.png" : "work-desktop.png") });
  },
  async renewal(context, url, phone) {
    start(["settings", "session_tools"]);
    const page = context.pages()[0] ?? (await context.newPage());
    await page.goto(url + "?session=n-second");
    await page.getByText(history("n-second")).filter({ visible: true }).first().waitFor();
    const { panel, toggle } = await renewalPanel(page, phone);
    assert.equal(await toggle.isChecked(), false);
    assert.equal(await toggle.isDisabled(), true);
    assert.equal(await panel.getByRole("button", { name: /reset defaults/i }).count(), 0);
    await panel.getByText("This service does not renew prompt caches.").waitFor();
    assert.equal(await toggle.isChecked(), false);
  },
  // Warm or cold, the line in the conversation, and both switches.
  async cacheCodex(context, url, phone) {
    await cacheCase(context, url, phone, "codex");
  },
  async cacheAntigravity(context, url, phone) {
    await cacheCase(context, url, phone, "antigravity");
  },
  // A service whose list names no agent settings, on a slow line.
  async cacheUnlisted(context, url, phone) {
    for (const cache of [false, true]) {
      start(["settings", ...(cache ? ["cache"] : [])]);
      slow = () => 900;
      const page = context.pages()[0] ?? (await context.newPage());
      await page.goto(url + "?session=n-second");
      await page.getByText(history("n-second")).filter({ visible: true }).first().waitFor();
      const { toggle } = await renewalPanel(page, phone);
      assert.equal(await toggle.isChecked(), cache);
      assert.equal(await toggle.isDisabled(), !cache);
      await page.goto("about:blank");
    }
    slow = undefined;
  },
  async editingRail(context, url, phone) {
    if (!phone) return;
    const page = await openWorkSession(context, url, ["answered"]);
    const row = page.locator("[data-mobile-focus-format-row]").first();
    await row.waitFor({ state: "attached" });
    assert.equal(await row.locator("button").count(), 0);
    await type(page, phone, "first edit");
    await page.evaluate(() => {
      const viewport = window.visualViewport!;
      Object.defineProperty(viewport, "height", { configurable: true, value: innerHeight - 300 });
      viewport.dispatchEvent(new Event("resize"));
    });
    await row.getByRole("button", { name: "Customize toolbar" }).waitFor();
    await row.getByRole("button", { name: "Hide keyboard" }).click();
    await page.evaluate(() => {
      const viewport = window.visualViewport!;
      Reflect.deleteProperty(viewport, "height");
      viewport.dispatchEvent(new Event("resize"));
    });
    await sendNext(page, phone);
    await page.getByText("Answer to first edit").first().waitFor();
    assert.deepEqual(prompts().map(row => row["text"]), ["first edit"]);
  },
  // Smoke test of a page release: the stored quota, one answered message, a reload.
  async accountBrowserSidebar(context, url, phone) {
    if (phone) return;
    const page = await opened(context, url, phone, ["session_login", "sharedCodex", "loginBrowser", "sidebarBrowser"]);
    const title = page.getByText("Browsers", {exact:true}).filter({visible:true}).first();
    await title.waitFor();
    const other = page.getByText(/^Other accounts/).first();
    if (!(await other.isVisible())) await title.click();
    await other.click();
    await page.locator('[data-workspace-kind="browser"]').first().click();
    const target = "/v1/machine-browser/bound-fixture";
    await until("browser open requested", () => requests.includes(target + "/open"));
    assert.match(page.url(), /#browser\/account\/[a-f0-9-]{36}$/);
    assert(requests.includes(target));
    assert.equal(requests.filter(x => x.endsWith("/browser/open") || x === target + "/open").length, 1);
  },
  async releaseSmoke(context, url, phone) {
    const page = await openWorkSession(context, url, ["settings", "quota", "commands", "answered"]);
    const quota = page.locator("[data-desktop-quota]").filter({ visible: true }).first();
    if (!phone) await until("the stored quota", async () => (await quota.innerText()).includes("90%"));
    assert(!requests.some(path => path.startsWith("/v1/settings/usage/")), "the bar asks no provider");
    await type(page, phone, "release check");
    await sendNext(page, phone);
    const answer = page.getByText("Answer to release check").filter({ visible: true });
    await answer.first().waitFor();
    await page.reload();
    await answer.first().waitFor();
    assert.equal(await answer.count(), 1);
    assert.deepEqual(prompts().map(row => row["text"]), ["release check"]);
  },
  async quotaLayout(context, url, phone) {
    const page = await openWorkSession(context, url, ["settings", "quota", "layout", "admitted"]);
    async function openUsage() {
      if (phone) {
        await page.getByRole("button", {name:"Open sessions",exact:true}).first().tap();
        await page.getByRole("button", {name:"Settings",exact:true}).last().click();
        await page.locator("[data-mobile-settings-route=usage]").click();
      } else {
        await page.locator("[data-desktop-global-action=settings]").click();
        await page.locator('[data-settings-section="7"]').click();
      }
    }
    const strip = page.locator("[data-desktop-quota]").filter({visible:true}).first();
    const other = phone ? undefined : await context.newPage();
    const second = other?.locator("[data-desktop-quota]").filter({visible:true});
    if (other && second) {
      await other.goto(page.url());
      await until("initial quota", async () => (await strip.innerText()).includes("90%") &&
        (await second.allInnerTexts()).join("").includes("90%"));
    }
    await openUsage();
    const row = page.locator('[data-status-bar-identity="bound-fixture"]');
    await row.waitFor({timeout:5000});
    await page.getByText("Next refresh in 4m", {exact:true}).first().waitFor({timeout:4000});
    await row.getByLabel(/window order: 5h then weekly/).click();
    await page.locator('[data-settings-choice][aria-label="Weekly then 5h"]').first().click({timeout:3000});
    await until("weekly first", () => layoutRevision === 1);
    const toggle = row.getByRole("checkbox");
    await row.locator("[data-switch-track]").click({timeout:4000});
    await until("hidden", () => layoutRevision === 2);
    if (second) await until("live status bars", async () =>
      !(await strip.allInnerTexts()).join("").includes("80%") &&
      !(await second.allInnerTexts()).join("").includes("80%"), 4000);
    await page.reload();
    await openUsage();
    await row.getByLabel(/window order: Weekly then 5h/).waitFor();
    assert.equal(await toggle.isChecked(), false);
    await row.locator("[data-switch-track]").click({timeout:4000});
    await until("shown", () => layoutRevision === 3);
    if (second) await until("weekly quota restored", async () =>
      (await second.allInnerTexts()).join("").includes("90%"), 4000);
    assert(!requests.some(path => path.startsWith("/v1/settings/usage/")));
  },
  async liveQuota(context, url, phone) {
    const page = await openWorkSession(context, url, ["settings", "quota", "commands"]);
    await page.locator('[title*="30K / 258K"],[aria-label*="30K / 258K"]').first().waitFor({state:"attached",timeout:5000});
    if (phone) {
      await page.getByRole("button", {name:"Open sessions",exact:true}).first().tap();
      await page.getByRole("button", {name:"Settings",exact:true}).last().click();
      await page.locator("[data-mobile-settings-route=usage]").click();
    } else {
      await page.locator("[data-desktop-global-action=settings]").click();
      await page.locator('[data-settings-section="7"]').click();
    }
    const account=page.locator('[data-usage-account="bound-fixture"]').filter({visible:true}).first();
    await account.locator('[data-usage-meter][aria-valuenow="80"]').first().waitFor();
    const toggle=account.locator("[data-settings-card-toggle]");
    if (await toggle.getAttribute("aria-expanded") !== "true") await toggle.click();
    await account.locator('[aria-label="Weekly remaining"][aria-valuenow="90"]').first().waitFor();
    await account.getByText("Counting since " + new Date(at - 120000).toISOString() + " · Today uses UTC").first().waitFor({timeout:3000});
    const reads=()=>requests.filter(p=>p.startsWith("/v1/settings/usage/"));
    assert.deepEqual(reads(),[]);
    await page.getByRole("button",{name:"Refresh usage",exact:true}).first().click();
    await account.locator('[aria-label="Weekly remaining"][aria-valuenow="89"]').first().waitFor();
    assert.deepEqual(reads(),["/v1/settings/usage/fixture"]);
  },
  async liveOccupancy(context, url, phone) {
    const page = await openWorkSession(context, url, ["settings", "changing", "activity"]);
    await until("first reading", () => requests.includes("/v1/settings/machines"));
    // A browser may also request a snapshot on becoming visible. Fail the
    // read on entry to Machines, independent of the boot request count.
    offers.add("occupancyOutage");
    if (phone) {
      await page.getByRole("button", {name:"Open sessions",exact:true}).first().tap();
      await page.getByRole("button", {name:"Settings",exact:true}).last().click();
      await page.locator("[data-mobile-settings-route=machines]").click();
    } else {
      await page.locator("[data-desktop-global-action=settings]").click();
      await page.locator('[data-settings-section="6"]').click();
    }
    await page.getByText("—/— sessions", {exact:false}).filter({visible:true}).first().waitFor({timeout:3000});
    assert(offers.has("occupancyFailed"));
    offers.delete("occupancyOutage");
    const occupancy = (used: number) => page.getByText(used + "/5 sessions").filter({visible:true}).first();
    await occupancy(1).waitFor({timeout:9000});
    const change = (session: string, running: boolean) => {
      if (running) asleep.delete(session);
      else asleep.add(session);
      for (const watcher of pages) watcher.write(JSON.stringify({session}) + "\n");
    };
    change("n-first", true);
    change("n-third", true);
    await occupancy(3).waitFor({timeout:4000});
    change("n-first", false);
    await occupancy(2).waitFor({timeout:4000});
    if (!phone) {
      // A worker outside the watched list changed while Machines was closed.
      const usage = page.locator('[data-settings-section="7"]');
      await usage.click();
      await occupancy(2).waitFor({state:"hidden"});
      asleep.add("n-third");
      await usage.press("6");
      await occupancy(1).waitFor({timeout:4000});
    }
  },
  async liveActivity(context, url, phone) {
    activityTimes.length = 0;
    const page = await opened(context, url, phone, ["calls", "activity", "retryTasks"]);
    const session = await open(page);
    // Inspect the page's own successful poll. An extra concurrent GET is
    // deliberately refused by the adapter while that poll is in flight.
    await page.evaluate(id => {
      const original = window.fetch;
      window.fetch = async (...args) => {
        const response = await original(...args);
        const input = args[0];
        const path = new URL(input instanceof Request ? input.url : String(input), location.href).pathname;
        if (response.ok && path === "/api/sessions/" + id + "/tasks") {
          Reflect.set(window, "observedTaskList", await response.clone().json());
          window.fetch = original;
        }
        return response;
      };
    }, session);
    if (phone) await page.locator("[data-mobile-session-activity]").filter({visible:true}).first().click();
    const panel = phone ? page.getByRole("dialog") : page.locator("[data-background-line]");
    await panel.getByText("Worker build").filter({visible:true}).first().waitFor({timeout:24000});
    const [a,b,c] = activityTimes;
    assert(a && b && c && b-a >= 3800 && c-b >= 7800, JSON.stringify(activityTimes));
    const tasks = await page.evaluate(() => Reflect.get(window, "observedTaskList"));
    assert.equal(tasks.session_id, session);
    assert.equal(tasks.items[0].stop_capability, "supported");
    await panel.getByText("Worker build").filter({visible:true}).first().click();
    await page.locator("[data-task-detail-stop]").filter({visible:true}).first().waitFor({timeout:5000});
    assert(!requests.includes("/v1/activity/stop"));
  },
  async livePages(context, url, phone) {
    const page = await openWorkSession(context, url, ["settings", "manageExtensions", "activity", "unplaced"]);
    await until("Machine report", () => requests.includes("/v1/settings/machines"));
    const result = await page.evaluate(async () => {
      const account = "/api/provider-accounts/bound-fixture/";
      const totals = await (await fetch(account + "identity-usage")).json();
      const cache = await (await fetch(account + "cache-metrics?window=7d")).json();
      const supply = await (await fetch("/api/supply/overview")).json();
      await fetch("/api/plugins");
      await fetch("/api/preferences/trash");
      await fetch("/api/sessions/n-second/tasks");
      return { totals, cache, supply };
    });
    assert.equal(result.totals.all.days_7.turns, 2);
    assert.equal(result.cache.totals.cached_input_share, 0.25);
    assert.equal(result.cache.coverage.backfill_complete, false);
    assert.equal(result.cache.coverage.oldest_fact_ms, at - 120000);
    assert.equal(result.supply.accounts[0].ready, false);
    assert(!requests.some(p => p === "/v1/trash" || p === "/v1/activity"));
    if (phone) {
      await page.getByRole("button", {name:"Open sessions",exact:true}).first().tap();
      await page.getByRole("button", {name:"Settings",exact:true}).last().click();
      await page.locator("[data-mobile-settings-route=machines]").click();
    } else {
      await page.locator("[data-desktop-global-action=settings]").click();
      await page.locator('[data-settings-section="6"]').click();
    }
    await page.getByText(/1\/4 sessions/).filter({visible:true}).first().waitFor();
  },
  async settings(context, url, phone) {
    start(["settings"]);
    const page = context.pages()[0] ?? (await context.newPage());
    await page.goto(url + "?session=n-second");
    await page.getByText(history("n-second")).filter({ visible: true }).first().waitFor();
    const snapshot = await page.evaluate(async () => {
      const query = async (from: string) => (await fetch("/api/cards/query", {
        method: "POST", body: JSON.stringify({ from }),
      })).json();
      return {
        accounts: await query("account"),
        machines: await query("machine"),
        usage: await (await fetch("/api/provider-accounts/usage")).json(),
        metrics: await (await fetch("/api/metrics")).json(),
        about: await (await fetch("/v1/settings/about")).json(),
      };
    });
    const account = snapshot.accounts.items[0];
    assert.equal(account.state, "On hold · Usage limit");
    assert.equal(account.facts.sessions, "n-first");
    assert.equal(account.facts.places, "1 of 4");
    assert.equal(snapshot.machines.items[0].facts.version, "1.2.3");
    assert.match(snapshot.usage.accounts[0].message, /125 tokens · 105 input/);
    assert.match(snapshot.usage.accounts[1].message, /91 of 500 context tokens/);
    assert.equal(snapshot.metrics.events_rows, 20);
    assert.equal(snapshot.about.about, "4.5.6");
    if (phone) {
      await page.getByRole("button", {name:"Open sessions",exact:true}).first().tap();
      await page.getByRole("button", {name:"Settings",exact:true}).last().click();
      await page.locator("[data-mobile-settings-route=account]").click();
    } else {
      await page.locator("[data-desktop-global-action=settings]").click();
      await page.locator('[data-settings-section="10"]').click();
      await page.getByText(/^Session capacity$/).filter({visible:true}).first().click();
    }
    await page.getByText(/^This browser · Expires/).filter({visible:true}).first().waitFor();
    await page.locator('a[href="/auth/sign-in"]').filter({visible:true}).first().waitFor();
    assert(!requests.some(path => path.startsWith("/v1/account")));
  },
  async piUsage(context, url, phone) {
    const page = await opened(context, url, phone, ["pi"]);
    commands = [];
    const prompt = "Show turn totals";
    await type(page, phone, prompt);
    await send(page, phone, 5000);
    // The legacy page receives turn usage on the transcript. Read its
    // bootstrap response for that session before and after reload.
    const reading = async () => {
      await page.locator('[data-transcript-session="n-first"]').getByText(prompt, { exact: true }).first().waitFor();
      await page.waitForFunction(() => Reflect.get(globalThis, "matrixNewAccess") === "ready");
      const turn = await page.evaluate(async () => {
        const reply = await fetch("/api/sessions/n-first/bootstrap");
        const { messages } = await reply.json();
        return messages[0].events.findLast((event: {kind: string}) => event.kind === "turn_end");
      });
      assert.deepEqual(turn?.usage, { input_tokens: 12, output_tokens: 2, total_tokens: 14,
        cached_input_tokens: 0, cache_write_tokens: 0, reasoning_tokens: 0 });
      assert.equal(turn.cost, undefined);
    };
    await until("one turn", () => prompts().length === 1);
    await reading();
    if (results) await page.screenshot({ path: join(results, phone ? "pi-phone.png" : "pi-desktop.png") });
    await page.reload();
    await reading();
    assert.deepEqual(prompts().map(q => [q["session"], q["text"]]), [["n-first", prompt]]);
  },
  // Every file is checked against the digests of the page, wherever it comes from.
  ...Object.fromEntries((bundle ? scenarios : []).map((name) => ["bundle-" + name,
    async (context: BrowserContext, url: string, phone: boolean) => {
      start([]);
      fault = name;
      const page = context.pages()[0] ?? await context.newPage();
      await page.goto(url + "?session=n-second", { waitUntil: "commit" });
      await editorOf(page, phone).waitFor({ timeout: 25_000 });
      await page.getByText(history("n-second")).first().waitFor({ timeout: 20_000 });
      assert.match(await page.locator('script[type="module"][src*="/assets/main-"]').last().getAttribute("integrity") ?? "", /^sha256-/);
      if (name === "unlisted") {
        const path = "/assets/unlisted-12345678.js";
        const refused = await page.evaluate(async (path) => {
          const script = document.createElement("script");
          script.src = path;
          const failed = new Promise<boolean>((done) => {
            script.onload = () => done(false);
            script.onerror = () => done(true);
          });
          document.head.append(script);
          return (await failed) && !("unlisted" in globalThis) && !(await caches.match(path));
        }, path);
        assert(refused && !requests.includes(path));
        return;
      }
      // A start that took long goes on without the worker, which takes the page over a little later.
      await page.waitForFunction(() => navigator.serviceWorker.controller !== null);
      // A font the start does not need. Once the copy in the store is damaged, once what
      // the place near the person hands out: then the service itself is asked.
      const lazy = await page.evaluate(async (stored) => {
        const all = await (await fetch("/bundle-hashes.json")).json() as Record<string, string>;
        const path = Object.keys(all).find((p) => p.endsWith(".ttf"));
        if (!path) throw new Error("Expected a lazy font");
        const version = document.querySelector<HTMLMetaElement>('meta[name="cowboy-web-build"]')?.content;
        const cache = await caches.open(version + "-assets");
        if (stored) await cache.put(path, new Response("bad", { headers: { "Content-Type": "font/ttf" } }));
        const bytes = await (await fetch(path)).arrayBuffer();
        const digest = await crypto.subtle.digest("SHA-256", bytes);
        return { path, valid: btoa(String.fromCharCode(...new Uint8Array(digest))) === all[path] };
      }, name === "stored");
      assert(lazy.valid && requests.includes(lazy.path));
    },
  ])),
  async workerCheck(context,url) {
    const page=await openWorkSession(context,url,["workerCheck","session_reload"]);
    const notice=page.getByText("Prompt delivery unknown. Check for an open question.",{exact:true}).filter({visible:true}).first();
    await notice.waitFor({timeout:5000});
    assert.equal(await page.getByText("Reload session runtime",{exact:true}).filter({visible:true}).count(),0);
    assert(!commands.some(q=>["end_worker","resume","prompt","hibernate"].includes(String(q["tag"]))));
  },
  async lostRow(context,url) {
    recovering="lost";
    try {
      const page=await openWorkSession(context,url,["session_reload","pending","lostRow"]);
      await page.getByText("third",{exact:true}).filter({visible:true}).first().waitFor({timeout:5000});
      await page.getByText(/Prompt delivery unknown/).filter({visible:true}).first().waitFor({timeout:5000});
      await page.getByRole("button",{name:"Reload session runtime",exact:true}).filter({visible:true}).last().click({timeout:5000});
      await page.getByRole("dialog").filter({hasText:"Reload this session?"}).last().waitFor({timeout:5000});
    } finally { recovering=undefined; }
  },
  async queuedEnd(context,url,phone) {
    recovering="lost";
    try {
      const page=await openWorkSession(context,url,["queuedEnd","session_reload","activity"]);
      await page.getByRole("button",{name:"Reload session runtime",exact:true}).filter({visible:true}).last().click({timeout:5000});
      await page.getByRole("dialog").filter({hasText:"Reload this session?"}).last()
        .getByRole("button",{name:/^Reload/}).click();
      await until("End queued",()=>recovering==="ended");
      await page.getByText(queuedReason,{exact:true}).filter({visible:true}).first().waitFor({timeout:5000});
      assert.equal(await page.getByText("Thinking…").filter({visible:true}).count(),0);
      if(phone) await page.locator("[data-mobile-session-activity]").filter({visible:true}).first().click({timeout:5000});
      const panel=phone?page.getByRole("dialog"):page.locator("[data-background-line]");
      await panel.getByText("Worker build").filter({visible:true}).first().click({timeout:8000});
      await page.locator("[data-task-detail-stop]").filter({visible:true}).first().waitFor({timeout:5000});
      await page.locator("[data-task-detail-stop]").filter({visible:true}).first().getByRole("button",{name:"Stop",exact:true})
        .or(page.locator("button[data-task-detail-stop]")).filter({visible:true}).first().click({timeout:4000});
      const confirm=page.locator("[data-subagent-stop-confirm]").filter({visible:true}).first();
      await confirm.waitFor({timeout:4000});
      assert(!requests.includes("/v1/activity/stop"));
      await confirm.click();
      await until("explicit task Stop",()=>requests.includes("/v1/activity/stop"),5000);
      assert.equal(requests.filter(p=>p==="/v1/activity/stop").length,1);
      assert.deepEqual(commands.map(c=>c["tag"]).filter(t=>["end_worker","resume","prompt","hibernate"].includes(String(t))),["end_worker"]);
    } finally {recovering=undefined;}
  },
  async delayList(context,url,phone) {
    const page=await openWorkSession(context,url,["slowReceipt","spaceShort"]);
    await type(page,phone,"waiting here");
    await send(page,phone,5000);
    const notice=page.getByText(/Storage is full/).filter({visible:true}).first();
    await notice.waitFor({timeout:15000});
    for(const id of ["n-third","n-first","n-second"]){
      if(phone) await page.getByRole("button",{name:"Open sessions",exact:true}).first().click({timeout:3000});
      const row=page.getByText("Title "+id,{exact:true}).filter({visible:true}).first();
      await row.click({timeout:3000});
      await page.getByText(history(id)).filter({visible:true}).first().waitFor({timeout:5000});
      await notice.waitFor({timeout:3000});
    }
    offers.delete("spaceShort");
    await until("message accepted",()=>sessions.get("n-second")?.length===1,8000);
  },
  async takeBackTabs(context,url,phone) {
    const a=await openWorkSession(context,url,["slowReceipt","spaceShort","closeOffline","twoTabs"]);
    await type(a,phone,"withdraw before reload");
    await send(a,phone,5000);
    const check=a.getByRole("button",{name:/^Check message$/i});
    await check.waitFor({timeout:15000});
    const b=await context.newPage();
    await b.goto(url+"?session=n-second");
    await b.getByText(history("n-second")).filter({visible:true}).first().waitFor();
    await until("another tab waiting on the entry",()=>b.evaluate(async()=>{
      const {pending,held}=await navigator.locks.query();
      return !!pending?.some(p=>held?.some(h=>h.name===p.name && h.clientId!==p.clientId));
    }),8000);
    await a.bringToFront();
    await check.click({timeout:4000});
    await a.getByRole("button",{name:/^Take back$/i}).click({timeout:4000});
    const closes=()=>commands.filter(q=>q["tag"]==="close");
    await until("offline close",()=>closes().length>0,8000);
    const count=prompts().length;
    await a.reload();
    await b.bringToFront();
    offers.delete("spaceShort");
    offers.delete("closeOffline");
    await until("takeover",()=>closes().length>1 || prompts().length>count,10000);
    assert.equal(prompts().length,count);
    assert(closes().every(c=>c["operation"]===prompts()[0]?.["operation"]));
    assert.equal(sessions.get("n-second")?.length,0);
    await b.getByText(/Taken back. It can never run/).filter({visible:true}).first().waitFor({timeout:5000});
  },
  async takeBackAfterHandoff(context,url,phone) {
    const first = await openWorkSession(context,url,["holdMarks","stallForTakeover"]);
    const head = () => first.evaluate(async () => {
      const db = await new Promise<IDBDatabase>((resolve,reject) => {
        const open = indexedDB.open("matrix-delivery");
        open.onsuccess = () => resolve(open.result);
        open.onerror = () => reject(open.error);
      });
      try {
        return await new Promise<{id:string; refusal?:unknown} | undefined>((resolve,reject) => {
          const get = db.transaction("waiting").objectStore("waiting").getAll();
          get.onsuccess = () => resolve(get.result[0]);
          get.onerror = () => reject(get.error);
        });
      } finally { db.close(); }
    });
    await type(first,phone,"withdraw after takeover");
    await send(first,phone,5000);
    const check = first.getByRole("button",{name:"Check message",exact:true});
    await check.click({timeout:15000});
    const button = first.getByRole("button",{name:"Take back",exact:true});
    await button.waitFor();
    const id = (await head())?.id;
    assert(id);
    const other = await context.newPage();
    await other.goto(url+"?session=n-second");
    await first.bringToFront();
    await until("another tab took the lock",async () => {
      const now = (await head())?.id;
      return !!now && now !== id;
    },42000);
    await button.click({timeout:3000});
    const count = prompts().length;
    await until("Take back persisted under the new lock",async () => {
      const current = await head();
      return current?.id !== id && !!current?.refusal;
    },3000);
    offers.delete("stallForTakeover");
    await other.bringToFront();
    await until("close from current sender",()=>commands.some(q=>q["tag"]==="close"),23000);
    await until("close committed",async () => !(await head()));
    assert.equal(prompts().length,count);
    assert.equal(commands.find(q=>q["tag"]==="close")?.["operation"],prompts()[0]?.["operation"]);
    assert.equal(sessions.get("n-second")?.length,0);
  },
  async offlineTakeBack(context,url,phone) {
    const page = await openWorkSession(context,url,["holdMarks","slowReceipt"]);
    // On a new phone the field follows the text. Without it there is nothing to type in.
    await editorOf(page,phone).waitFor();
    await until("the stored shell", () => page.evaluate(async () => (await caches.match("/")) !== undefined));
    await context.setOffline(true);
    for (const line of lines) line.destroy();
    await pause(1500);
    await type(page,phone,"offline withdrawal");
    await send(page,phone,5000);
    await page.getByRole("button",{name:"Check message",exact:true}).click({timeout:17000});
    const dialog = page.getByRole("dialog").filter({hasText:"offline withdrawal"});
    await dialog.getByRole("button",{name:"Take back"}).click();
    await dialog.getByText(/Taking back the message/).waitFor();
    await context.setOffline(false);
    await until("close accepted",()=>commands.some(q=>q["tag"]==="close"),20000);
    await until("editor recovered",async()=>await originalText(page,phone)==="offline withdrawal");
    assert.equal(prompts().length,0);
  },
  async slowTakeBack(context,url,phone) {
    const page=await openWorkSession(context,url,["slowReceipt","spaceShort"]);
    // Without beats the page rightly opens a new watch.
    beat(10_000);
    await page.evaluate(()=>{
      Object.defineProperty(navigator,"clipboard",{value:{writeText:async (value:string)=>{sessionStorage.setItem("copied",value);}}});
    });
    await type(page,phone,"keep this message");
    await send(page,phone,5000);
    await page.getByRole("button",{name:"Check message",exact:true}).click({timeout:15000});
    const dialog=page.getByRole("dialog").filter({hasText:"keep this message"});
    await dialog.getByRole("button",{name:"Copy text"}).click({timeout:4000});
    assert.equal(await page.evaluate(()=>sessionStorage.getItem("copied")),"keep this message");
    await dialog.getByRole("button",{name:"Take back"}).click({timeout:4000});
    await until("close",()=>commands.some(q=>q["tag"]==="close"),8000);
    await dialog.waitFor({state:"hidden",timeout:4000});
    const close=commands.find(q=>q["tag"]==="close")!;
    assert.equal(close["operation"],prompts()[0]?.["operation"]);
    assert.equal(close["session"],"n-second");
    assert.equal(sessions.get("n-second")?.length,0);
    await until("taken back into the editor",async()=>await originalText(page,phone)==="keep this message",5000);
    await pause(700);
    assert.doesNotMatch(await page.locator("body").innerText(),/HOLD UNCONFIRMED|Retry send/i);
    assert.equal(await page.locator('[data-transcript-session="n-second"]').getByText("keep this message").count(),0);
    assert.equal(sessions.get("n-second")?.length,0);
  },
  async slowReceipt(context,url,phone) {
    const page=await openWorkSession(context,url,["slowReceipt","spaceShort"]);
    await type(page,phone,"room later");
    await send(page,phone,5000);
    await until("first attempt",()=>prompts().length>0,5000);
    const start=time();
    await page.getByText(/Storage is full/).filter({visible:true}).first().waitFor({timeout:14000});
    assert(time()-start>=8000);
    await page.getByRole("button",{name:"Check message",exact:true}).click({timeout:4000});
    const dialog=page.getByRole("dialog").filter({hasText:"room later"});
    await dialog.getByRole("button",{name:"Copy text"}).waitFor({timeout:4000});
    await dialog.getByRole("button",{name:"Take back"}).waitFor({timeout:4000});
    offers.delete("spaceShort");
    await until("message accepted",()=>sessions.get("n-second")?.length===1,8000);
    await dialog.waitFor({state:"hidden",timeout:4000});
    assert(prompts().length>2);
    for (const q of prompts()) assert.deepEqual(q,prompts()[0]);
  },
  async deliveryRecovery(context, url, phone) {
    recovering = "lost";
    try {
      const page = await openWorkSession(context, url, ["session_reload"]);
      const warning = (text: string) => page.locator(`[aria-label*="${text}"],[title*="${text}"]`)
        .or(page.getByText(text)).filter({visible:true}).first();
      const click = async () => {
        if (phone) {
          await settings(page, phone);
          await page.getByRole("button", { name: "Expand session actions", exact: true }).click();
          await clickExpanded(page.locator(".MuiCollapse-entered").getByRole("button", { name: "reload session from session settings", exact: true }));
        } else {
          await page.locator("[data-dock-action=reload] button, [data-desktop-topbar-action=reload]").filter({visible:true}).first().click();
        }
        await page.getByRole("dialog").filter({hasText:"Reload this session?"}).last()
          .getByRole("button", {name:/^Reload/}).click();
      };
      await page.getByText(/Prompt delivery unknown/).filter({visible:true}).first().waitFor({timeout:5000});
      await click();
      await until("worker ended", () => recovering === "ended");
      await page.reload();
      await page.getByText(history("n-second")).filter({ visible: true }).first().waitFor();
      await page.waitForFunction(() => Reflect.get(globalThis, "matrixNewAccess") === "ready");
      await pause(1500);
      // Nothing waits, so an ended worker is a session at rest and no alarm.
      // queuedEnd covers the one with a waiting message.
      assert.equal(await warning("Reload to resume").count(), 0);
      assert.equal(await page.getByText(/Prompt delivery unknown|The agent stopped/).filter({ visible: true }).count(), 0);
      await click();
      await until("worker resumed", () => !recovering);
      assert.deepEqual(commands.map(c => c["tag"]).filter(t => ["end_worker","resume","prompt","hibernate"].includes(String(t))), ["end_worker","resume"]);
      // The phone leaves its settings open.
      if (phone) await page.reload();
      await type(page, phone, "after the reload");
      await send(page, phone, 5000);
      await until("sent", () => prompts().length > 0);
      await pause(1500);
      assert.deepEqual(prompts().map(row => [row["session"], row["text"]]), [["n-second", "after the reload"]]);
    } finally {
      recovering = undefined;
    }
  },
  async automaticUpdates(context,url,phone){
    const page=await opened(context,url,phone,["automatic_updates"]);
    if(phone){
      await settings(page,phone);
      await page.getByRole("button",{name:"Expand session actions",exact:true}).click();
      await clickExpanded(page.locator(".MuiCollapse-entered").getByRole("button", { name: "reload session from session settings", exact: true }));
    }else await page.locator("[data-dock-action=reload] button, [data-desktop-topbar-action=reload]").filter({visible:true}).first().click();
    const box=page.getByRole("checkbox",{name:/Automatically load compatible Provider updates/});
    await box.click();
    await until("auto update saved",()=>box.isChecked());
    assert.deepEqual(commands.filter(c=>record(c["automatic"])).map(c=>c["automatic"]),[{enabled:true,revision:0}]);
  },
  async sessionUpdate(context,url,phone){
    const page=await opened(context,url,phone,["session_provider_update"]);
    if(phone) await settings(page,phone);
    await page.locator(phone?"[data-provider-update-card] button":"[data-desktop-topbar-action=update], [data-dock-action=provider-update] button").filter({visible:true}).first().click();
    await page.locator("[data-provider-update-confirm]").click({trial:true});
    if (results) await page.screenshot({path:join(results,phone?"update-confirm-phone.png":"update-confirm-desktop.png")});
    await page.locator("[data-provider-update-confirm]").click();
    await until("adopt installed release",()=>commands.some(c=>record(c["update"])));
    await page.locator("[data-provider-update-confirm]").waitFor({state:"hidden"});
    assert.deepEqual(commands.filter(c=>record(c["update"])).map(c=>c["update"]),[{source:"old",target:"new",epoch:1}]);
  },
  async tierTools(context,url,phone){
    const page=await opened(context,url,phone,["session_tools","session_tiers"]);
    await settings(page,phone);
    const card=page.locator("[data-session-tools] [data-call-target=codex]").filter({visible:true}).first();
    await card.locator("button[aria-expanded]").click();
    const choice = card.locator(".MuiCollapse-entered").getByRole("radio", { name: "Astra 6.3 · Medium", exact: true });
    await clickExpanded(choice);
    await until("preset policy",()=>commands.some(c=>record(c["change"])));
    assert.deepEqual(commands.filter(c=>record(c["change"])).map(c=>record(c["change"]) ? c["change"]["rules"]:null),[{targets:["codex"],codex_preset:"astra-6-3-medium"}]);
  },
  async inheritedTools(context,url,phone){
    const page=await opened(context,url,phone,["session_tools","session_tiers","geminiTarget","inheritedTools"]);
    await settings(page,phone);
    const card=page.locator("[data-session-tools] [data-call-target=antigravity]").filter({visible:true}).first();
    await card.locator("input[aria-label^='Allow calls to']").click({timeout:6000});
    await until("target removed",()=>commands.some(c=>record(c["change"])));
    assert.deepEqual(commands.filter(c=>record(c["change"])).map(c=>record(c["change"])?c["change"]["rules"]:null),[{targets:["codex"]}]);
  },
  async heliumTools(context,url,phone){
    const page=await opened(context,url,phone,["session_tools","session_tiers","geminiTarget"]);
    await settings(page,phone);
    const card=page.locator("[data-session-tools] [data-call-target=antigravity]").filter({visible:true}).first();
    await card.locator("button[aria-expanded]").click({timeout:6000});
    // Expansion scrolls the target while the pointer is down.
    const choice = card.locator(".MuiCollapse-entered").getByRole("radio", { name: "Gemini Helium · Low", exact: true });
    await settledControl(choice);
    await choice.click({timeout:4000});
    await until("helium policy",()=>commands.some(c=>record(c["change"])));
    const writes=commands.filter(c=>record(c["change"]));
    assert.equal(writes.length,1);
    const change=writes[0]?.["change"];
    assert(record(change) && record(change["rules"]));
    assert.equal(change["rules"]["antigravity_preset"],"gemini-helium-low");
    assert.deepEqual(change["rules"]["targets"],["codex","antigravity"]);
  },
  async lunaTools(context,url,phone){
    const page=await opened(context,url,phone,["session_tools","session_tiers"]);
    await settings(page,phone);
    const card=page.locator("[data-session-tools] [data-call-target=codex]").filter({visible:true}).first();
    await card.locator("button[aria-expanded]").click();
    // On both pages the expanding card can scroll the label out from under
    // a pressed pointer. Finish revealing it before waiting for motion to end.
    const deadline = performance.now() + 4000;
    const label = card.locator(":scope > .MuiCollapse-entered")
      .getByRole("radio", { name: "Luna 6 · Low", exact: true })
      .getByText("Luna 6 · Low", { exact: true });
    await label.scrollIntoViewIfNeeded({ timeout: 4000 });
    const remaining = deadline - performance.now();
    assert(remaining > 0, "Luna preset did not settle in time");
    await clickExpanded(label, remaining);
    await until("preset policy",()=>commands.some(c=>record(c["change"])));
    assert.deepEqual(commands.filter(c=>record(c["change"])).map(c=>record(c["change"]) ? c["change"]["rules"]:null),[{targets:["codex"],codex_preset:"luna-6-low"}]);
  },
  async memoryTools(context,url,phone){
    const page=await opened(context,url,phone,["session_tools","session_memory"]);
    await settings(page,phone);
    const toggle=page.locator("[data-session-tools] input[aria-label='Memory tools']").filter({visible:true}).first();
    await settledControl(toggle);
    assert(await toggle.isChecked());
    await toggle.click();
    await until("session policy",()=>commands.some(c=>record(c["change"])));
    assert.deepEqual(commands.filter(c=>record(c["change"])).map(c=>record(c["change"]) ? c["change"]["rules"]:null),[{memory_tools:false}]);
  },
  async sessionToolsOpening(context, url, phone) {
    const page = await opened(context, url, phone, ["session_tools"]);
    projectsGate = Promise.withResolvers<void>();
    try {
      await page.reload();
      await page.waitForFunction(() => Reflect.get(globalThis, "matrixNewAccess") === "ready");
      await settings(page, phone);
      await page.locator("[data-session-tools]").first().waitFor({ state: "attached" });
    } finally {
      projectsGate.resolve();
      projectsGate = undefined;
    }
    const toggle = page.getByRole("switch", { name: "Allow agent calls", exact: true });
    await toggle.waitFor();
    assert(await toggle.isChecked());
    assert(!commands.some(c => record(c["change"])));
  },
  async sessionTools(context,url,phone){
    const page=await opened(context,url,phone,["session_tools"]);
    await settings(page,phone);
    const toggle=page.locator("[data-session-tools] input[aria-label='Allow agent calls']").filter({visible:true}).first();
    await settledControl(toggle);
    assert(await toggle.isChecked());
    await toggle.click();
    await until("session policy",()=>commands.some(c=>record(c["change"])));
    assert.deepEqual(commands.filter(c=>record(c["change"])).map(c=>record(c["change"]) ? c["change"]["rules"]:null),[{enabled:false}]);
  },
  // Synthetic addresses only: none of these pictures shows a real sign-in.
  loginChoicesGoogle: loginChoices(true, false),
  loginChoicesGoogleMachine: loginChoices(true, true),
  loginChoicesDevice: loginChoices(false, false),
  loginChoicesDeviceMachine: loginChoices(false, true),
  async signInSteps(context, url, phone) {
    const page = await opened(context, url, phone, ["session_login", "google"]);
    await beginSignIn(page, phone);
    const panel = page.locator("[data-sign-in-steps]");
    await pictures(page, phone, "google");
    await panel.waitFor();
    const dialog = page.getByRole("dialog").filter({ has: panel }).last();
    // Short, says where it leads, and the long address is not on the screen.
    await panel.getByText("Google sign-in page").waitFor();
    await panel.getByText("accounts.google.com", { exact: true }).waitFor();
    const address = page.locator("[data-subscription-authorization] > code");
    assert(!(await address.isVisible()));
    assert.equal(await panel.locator("li").count(), 3);
    await dialog.getByRole("button", {name:"Open sign-in on this device"}).waitFor();
    await dialog.getByText(/uses this device’s network/).waitFor();
    assert.equal(await dialog.locator("input[type=password]").count(), 1);
    await clipboard(page, "works");
    await tapping(page, phone, panel.getByRole("button", { name: "Copy link" }));
    await panel.getByRole("status").getByText("Address copied.").waitFor();
    assert.equal(await copied(page), signInAddress);
    await pictures(page, phone, "google-copied");
    const more = panel.getByRole("button", { name: "Show full address" });
    await tapping(page, phone, more);
    await address.waitFor();
    assert.equal(await address.textContent(), signInAddress);
    assert(await fits(address), "the address breaks inside the window");
    await pictures(page, phone, "google-full");
    await tapping(page, phone, panel.getByRole("button", { name: "Hide full address" }));
    assert(!(await address.isVisible()));
    // Refused or missing: the whole address is selected for a copy by hand.
    for (const how of ["refused", "missing"] as const) {
      await clipboard(page, how);
      await tapping(page, phone, panel.getByRole("button", { name: "Copy link" }));
      await panel.getByRole("status").getByText(/whole address is selected/).waitFor();
      assert.equal(await page.evaluate(() => getSelection()?.toString()), signInAddress);
      if (how === "refused") await pictures(page, phone, "google-refused");
    }
    await clipboard(page, "old");
    await tapping(page, phone, panel.getByRole("button", { name: "Copy link" }));
    await panel.getByRole("status").getByText("Address copied.").waitFor();
    // Paste it back: the browser itself has the whole address.
    await dialog.locator("input[type=password]").focus();
    await page.keyboard.press("ControlOrMeta+V");
    assert.equal(await dialog.locator("input[type=password]").inputValue(), signInAddress);
    // The keyboard reaches both actions.
    await panel.getByRole("button", { name: "Copy link" }).focus();
    await page.keyboard.press("Enter");
    // A poll keeps the panel and the code that is being typed.
    const code = dialog.locator("input[type=password]");
    await code.fill("synthetic-code");
    await panel.evaluate((node) => Object.assign(node, { mark: true }));
    await pause(5000);
    assert(await panel.evaluate((node) => "mark" in node && node.isConnected));
    assert.equal(await code.inputValue(), "synthetic-code");
    await unkept(page, signInAddress);
    signIn.slow = 1500;
    signIn.verdict = "completed";
    await dialog.getByRole("button", { name: "Continue", exact: true }).click();
    await page.getByText(/Submitting authorization code|Verifying sign-in/).waitFor();
    await pictures(page, phone, "google-sent");
    assert(!(await dialog.getByText("Waiting for authorization").isVisible()));
    assert.equal(await panel.count(), 0, "the address leaves with the challenge");
    assert.equal(await page.getByText(signInAddress).count(), 0);
    await page.getByText("Signed in on this Machine", { exact: true }).last().waitFor();
    await pictures(page, phone, "google-done");
    assert.equal(commands.filter((c) => c["tag"] === "submit_login_code").length, 1);
    await unkept(page, signInAddress);
  },
  /** A press on Continue while the page's own check greys it is not lost. */
  async signInSlowPress(context, url, phone) {
    const page = await opened(context, url, phone, ["session_login", "google"]);
    await beginSignIn(page, phone);
    const dialog = page.getByRole("dialog").filter({ has: page.locator("[data-subscription-authorization]") }).last();
    const go = dialog.getByRole("button", { name: "Continue", exact: true });
    await dialog.locator("input[type=password]").fill("synthetic-code");
    signIn.slow = 1500;
    signIn.verdict = "failed";
    await until("a running check", () => go.isDisabled());
    const codes = () => commands.filter((c) => c["tag"] === "submit_login_code");
    const press = async (target = go) => {
      const box = await target.boundingBox();
      assert(box);
      const [x, y] = [box.x + box.width / 2, box.y + box.height / 2];
      if (phone) await page.touchscreen.tap(x, y);
      else await page.mouse.click(x, y);
    };
    // An unknown action must leave a visible status and never replay the press.
    await go.evaluate((button) => button.setAttribute("aria-label", "Other action"));
    const other = dialog.getByRole("button", { name: "Other action" });
    await press(other);
    await dialog.getByText(/Checking sign-in… Try again/).waitFor({ timeout: 1000 });
    await until("check finished", () => other.isEnabled());
    assert.equal(codes().length, 0);
    assert.equal(await dialog.locator("input[type=password]").inputValue(), "synthetic-code");
    await other.evaluate((button) => button.removeAttribute("aria-label"));
    await until("another running check", () => go.isDisabled());
    await go.evaluate((button) => button.classList.remove("MuiButton-contained"));
    await press();
    await press();
    await dialog.getByText("Sending after the running check…").waitFor({ timeout: 1000 });
    assert.equal(await dialog.locator("input[type=password]").inputValue(), "synthetic-code");
    await pictures(page, phone, "google-press");
    await until("the code", () => codes().length > 0);
    assert.equal(codes()[0]?.["code"], "synthetic-code");
    await page.getByText(/Submitting authorization code|Verifying sign-in/).waitFor();
    await page.getByText(/This sign-in expired or disconnected. Start again/).waitFor();
    await pictures(page, phone, "google-failed");
    assert.equal(codes().length, 1);
    assert(await page.getByRole("button", { name: "Start again" }).isEnabled());
  },
  async loginPicker(context,url,phone) {
    for(const mode of ["single","primaryOffline","multi","google","zh","fallback"]) {
      const zh=mode==="zh";
      const page=await opened(context,url,phone,["session_login","picker",mode,...(zh || mode==="fallback"?["multi"]:[])]);
      await page.evaluate(chinese => {
        Object.defineProperty(navigator,"language",{ configurable:true,value:chinese?"zh-CN":"en-US" });
      },zh);
      await settings(page,phone);
      await page.getByRole("button",{name:"Manage account sign-ins",exact:true}).last().click();
      await page.getByRole("button",{name:"Sign in…",exact:true}).last().click();
      await until("Machine report",()=>requests.includes("/v1/settings/machines"));
      const dialog=page.getByRole("dialog").last();
      if(mode!=="google") {
        await dialog.getByText(zh ? /登录一次/ : "Sign in once. All your Machines use this sign-in.").waitFor({timeout:6000});
        await dialog.getByText(zh ? /尚未共享登录/ : /Shared sign-in is still missing/).waitFor();
        assert.equal(await dialog.getByText(/No further action|on this Machine/).count(),0);
      }
      if(mode==="single" || mode==="primaryOffline"){
        await dialog.getByText(mode==="single" ? "Runs on fixture" : /fixture is offline/).waitFor();
        if(mode==="single")await until("ready",()=>dialog.getByRole("button",{name:"Start sign-in"}).isEnabled());
        assert.equal(await dialog.getByRole("combobox").count(),0);
        assert.equal(await dialog.getByRole("button",{name:"Start sign-in"}).isEnabled(),mode==="single");
        await pictures(page,phone,mode);
      } else {
        const picker=dialog.getByRole("combobox",{name:mode==="google"?"Machine":zh?"用哪台 Machine 完成登录":"Run the sign-in on"});
        await picker.waitFor();
        if(mode!=="google")assert.equal(await picker.innerText(),mode==="fallback"?"remote":"fixture");
        await picker.click();
        const home=page.getByRole("option",{name:mode==="fallback"?"fixture · offline":"fixture",exact:true});
        await home.waitFor();
        if(mode==="fallback") assert(await home.isDisabled());
        await pictures(page,phone,mode+"-picker");
        assert.equal(await page.getByRole("option",{name:/browser|other/iu}).count(),0);
        const remote=page.getByRole("option",{name:"remote",exact:true});
        assert.equal(await remote.count(),mode==="google"?0:1);
        if(mode!=="google"){
          await remote.click();
          assert.equal(await picker.innerText(),"remote");
          await pictures(page,phone,mode+"-selected");
          if(mode==="multi") {
            await dialog.getByRole("button",{name:"Start sign-in"}).click();
            await dialog.getByText("TEST-ONLY").waitFor({timeout:6000});
            assert(requests.includes("/v1/account/second"));
            signIn.state="completed";
            await dialog.getByText("Confirmed by fixture, remote").waitFor({timeout:10000});
            await dialog.getByRole("button",{name:"Refresh confirmations"}).click();
            await dialog.getByText("Confirmed by fixture, remote").waitFor();
            assert.equal(commands.filter(c=>c["tag"]==="begin_login").length,1);
            await pictures(page,phone,"confirmed");
            await dialog.getByRole("button",{name:"Done",exact:true}).click();
          }
        }
      }
      if(mode!=="multi")assert.equal(signIn.id,"");
      await page.goto("about:blank");
    }
  },
  async sharedCodex(context, url, phone) {
    for (const zh of [false, true]) {
      const page = await opened(context, url, phone, ["session_login", "sharedCodex"]);
      await page.evaluate(chinese => {
        Object.defineProperty(navigator, "language", { configurable:true, value:chinese ? "zh-CN" : "en-US" });
      }, zh);
      await beginSignIn(page, phone);
      const name = zh ? "device-zh" : "device-en";
      await pictures(page, phone, name);
      const panel = page.locator("[data-subscription-authorization]");
      const link = panel.getByRole("link", {name:deviceAddress, exact:true});
      await link.waitFor({timeout:4000});
      assert.equal(await link.getAttribute("href"), deviceAddress);
      assert.equal(await link.getAttribute("target"), "_blank");
      assert.match(await link.getAttribute("rel") ?? "", /noreferrer/);
      await panel.getByText(zh ? "Machine 浏览器暂不可用。" : "The Machine browser is unavailable.").waitFor();
      await page.evaluate(() => {
        Reflect.set(globalThis, "__TAURI__", { opener: { openUrl: async (target:string) => {
          Reflect.set(globalThis, "testExternalUrl", target);
        } } });
      });
      await tapping(page, phone, link);
      assert.equal(await page.evaluate(() => Reflect.get(globalThis, "testExternalUrl")), deviceAddress);
      await page.evaluate(() => Reflect.deleteProperty(globalThis, "__TAURI__"));
      await panel.getByText(zh ? /有效期还剩/ : /Code expires in/).waitFor();
      await page.getByText(zh ? /等待 Codex 登录/ : /Waiting for Codex sign-in/).waitFor();
      await clipboard(page, "works");
      await tapping(page, phone, panel.getByRole("button", {name:zh ? "复制代码" : "Copy code"}));
      assert.equal(await copied(page), "TEST-ONLY");
      await unkept(page, "TEST-ONLY");
      signIn.state = "completed";
      await page.getByText(zh ? /Codex 登录成功/ : /Signed in to Codex/).first().waitFor({timeout:10000});
      assert.equal(await page.getByText("TEST-ONLY").count(),0);
      assert.equal(await link.count(),0);
      await pictures(page, phone, name + "-done");
      await tapping(page, phone, page.getByRole("button", {name:zh ? "完成" : "Done", exact:true}).last());
      await page.goto("about:blank");
    }
  },
  async signInDevice(context, url, phone) {
    const page = await opened(context, url, phone, ["session_login"]);
    await beginSignIn(page, phone);
    const panel = page.locator("[data-sign-in-steps]");
    await pictures(page, phone, "codex");
    await panel.waitFor();
    await panel.getByText(deviceAddress, { exact: true }).waitFor();
    assert.equal(await page.getByRole("dialog").last().locator("a[href]").count(), 0);
    await clipboard(page, "works");
    await tapping(page, phone, panel.getByRole("button", { name: "Copy link" }));
    await panel.getByRole("status").getByText("Address copied.").waitFor();
    assert.equal(await copied(page), deviceAddress);
    await tapping(page, phone, panel.getByRole("button", { name: "Copy code" }));
    await panel.getByRole("status").getByText("Code copied.").waitFor();
    assert.equal(await copied(page), "TEST-ONLY");
    await pictures(page, phone, "codex-copied");
    await clipboard(page, "refused");
    await tapping(page, phone, panel.getByRole("button", { name: "Copy link" }));
    await panel.getByRole("status").getByText(/whole address is selected/).waitFor();
    assert.equal(await page.evaluate(() => getSelection()?.toString()), deviceAddress);
    await tapping(page, phone, panel.getByRole("button", { name: "Copy code" }));
    await panel.getByRole("status").getByText(/whole code is selected/).waitFor();
    assert.equal(await page.evaluate(() => getSelection()?.toString()), "TEST-ONLY");
    await unkept(page, "TEST-ONLY");
    // Cancelling takes the address and the code away at once.
    // The page greys Cancel during its own check, so one press can miss.
    await until("cancelled", async () => {
      if (signIn.state !== "cancelled")
        await page.getByRole("button", { name: "Cancel sign-in" }).click({ timeout: 1000 }).catch(() => undefined);
      return signIn.state === "cancelled";
    });
    await panel.waitFor({ state: "detached" });
    assert.equal(await page.getByText("TEST-ONLY").count(), 0);
  },
  /** A person enters the key of an account once, and the page keeps nothing of it. */
  async apiKey(context, url, phone) {
    for (const mode of ["saved", "refused", "lost"] as const) {
      const page = await opened(context, url, phone, ["apiKey", ...(mode === "lost" ? ["lostKey"] : [])]);
      signIn.verdict = mode === "refused" ? "failed" : "completed";
      if (phone) {
        await page.getByRole("button", { name: "Open sessions", exact: true }).first().tap();
        await page.getByRole("button", { name: "Settings", exact: true }).last().click();
        await page.locator("[data-mobile-settings-route=providers]").click();
      } else {
        await page.locator("[data-desktop-global-action=settings]").click();
        await page.locator('[data-settings-section="5"]').click();
      }
      await page.getByText("No API key", { exact: true }).waitFor();
      const field = page.getByLabel("DeepSeek API key");
      if (!(await field.isVisible())) await page.getByRole("button", { name: "Manage", exact: true }).filter({ visible: true }).last().click();
      assert.equal(await field.getAttribute("type"), "password");
      await pictures(page, phone, "api-key");
      await field.fill("synthetic-key");
      await page.getByRole("button", { name: "Save key", exact: true }).click();
      if (mode === "refused") await page.getByText("The key was not saved. Try again.").waitFor();
      else {
        await page.getByText("API key saved", { exact: true }).waitFor();
        assert.equal(await page.getByText("synthetic-key").count(), 0);
      }
      await pictures(page, phone, "api-key-" + mode);
      assert.deepEqual(commands.filter((c) => c["tag"] === "submit_login_code").map((c) => c["code"]), ["synthetic-key"]);
      assert.equal(commands.filter((c) => c["tag"] === "begin_login").length, 1);
      await unkept(page, "synthetic-key");
      await page.goto("about:blank");
    }
  },
  /** A reload before the key leaves ends the entry, also where the browser cuts its requests first. */
  async keyReload(context, url, phone) {
    const page = await opened(context, url, phone, ["apiKey", "slowKey"]);
    if (phone) {
      await page.getByRole("button", { name: "Open sessions", exact: true }).first().tap();
      await page.getByRole("button", { name: "Settings", exact: true }).last().click();
      await page.locator("[data-mobile-settings-route=providers]").click();
    } else {
      await page.locator("[data-desktop-global-action=settings]").click();
      await page.locator('[data-settings-section="5"]').click();
    }
    await page.getByText("No API key", { exact: true }).waitFor();
    const field = page.getByLabel("DeepSeek API key");
    if (!(await field.isVisible())) await page.getByRole("button", { name: "Manage", exact: true }).filter({ visible: true }).last().click();
    await field.fill("synthetic-key");
    await page.getByRole("button", { name: "Save key", exact: true }).click();
    await until("the begin", () => commands.some((c) => c["tag"] === "begin_login"));
    await page.reload();
    await until("the cancel", () => commands.some((c) => c["tag"] === "cancel_login"));
    await pause(3500);
    const [begin, cancel, ...more] = commands.filter((c) => /login/.test(String(c["tag"])) && c["tag"] !== "login_status");
    assert.deepEqual([begin?.["tag"], cancel?.["tag"], more.length], ["begin_login", "cancel_login", 0]);
    assert.equal(cancel?.["request_id"], begin?.["operation"]);
    await unkept(page, "synthetic-key");
  },
  /** A session of a key provider: created once, and each prompt leaves once. */
  async keySession(context, url, phone) {
    const page = await opened(context, url, phone, ["apiKey"]);
    const offered = () => page.evaluate(async () => (await fetch("/api/agents")).status);
    assert.equal(await offered(), 503, "offered without a key");
    signIn.state = "completed";
    await page.reload();
    await until("the account with its key", async () => await offered() === 200);
    await page.waitForFunction(() => Reflect.get(globalThis, "matrixNewAccess") === "ready");
    commands = [];
    const form = await creation(page, phone);
    await pictures(page, phone, "key-create");
    await form.getByRole("button", { name: START }).click();
    await until("creation", () => commands.some((row) => row["tag"] === "create"));
    assert.deepEqual(commands.filter((row) => row["tag"] === "create").map((row) => row["provider"]), ["matrix-pi-deepseek"]);
    await page.goto(url + "?session=n-first");
    await page.getByText(history("n-first")).filter({ visible: true }).first().waitFor();
    await type(page, phone, "Question for the key");
    await send(page, phone, 5000);
    await until("prompt", () => prompts().length > 0);
    await pause(1500);
    assert.deepEqual(prompts().map((row) => [row["session"], row["text"]]), [["n-first", "Question for the key"]]);
    await pictures(page, phone, "key-session");
  },
  async sessionLogin(context, url, phone) {
    const page = await opened(context,url,phone,["session_login"]);
    await settings(page,phone);
    const button = (name: RegExp) => page.getByRole("button",{name}).filter({visible:true}).last();
    await button(/^Manage account sign-ins$/).click();
    await button(/^Sign in…$/).click();
    await page.getByRole("combobox",{name:"Machine"}).click();
    await page.getByRole("option",{name:"fixture"}).click();
    await button(/^Start sign-in$/).click();
    await page.getByText("TEST-ONLY", { exact: true }).waitFor();
    assert.equal(commands.filter(c=>c["tag"]==="begin_login").length,1);
  },
  async linkedCreate(context, url, phone) {
    const page = await opened(context, url, phone, ["create_context"]);
    const form = await creation(page, phone);
    await form.locator("[data-context-picker] button").first().click();
    await page.locator(phone ? "[data-context-choice-index]" : "[data-session-destination-session]").filter({visible:true}).first().click();
    await page.getByRole("button", { name: "Done", exact:true }).last().click();
    await form.getByRole("button", { name: START }).click();
    await until("linked creation", () => commands.some(row => row["tag"] === "create"));
    const created = commands.filter(row => row["tag"] === "create");
    assert.equal(created.length,1);
    const ids = created[0]?.["sources"];
    assert(Array.isArray(ids) && ids.length === 1 && sessions.has(ids[0]));
  },
  async createAlreadyOpen(context, url, phone) {
    const first = await opened(context, url, phone, ["rename"]);
    const form = await creation(first, phone);
    const second = await context.newPage();
    await second.goto(url);
    await second.waitForFunction(() => Reflect.get(globalThis, "matrixNewAccess") === "ready");
    const other = await creation(second, phone);
    createArrival = Promise.withResolvers<void>();
    try {
      await form.getByRole("button", { name: START }).click();
      const creates = () => commands.filter(row => row["tag"] === "create");
      await until("first on wire", () => creates().length === 1);
      await other.getByRole("button", { name: START }).click();
      await until("second submission or refusal", async () =>
        creates().length > 1 || await other.getByText(/Another creation is unconfirmed/).isVisible());
      assert.equal(creates().length, 1);
      createArrival.resolve();
      await until("created once", () => sessions.has(String(creates()[0]?.["session"])));
    } finally {
      createArrival.resolve();
      createArrival = undefined;
    }
  },
  createLateReload: (context, url, phone) => lateCreate(context, url, phone, "reload"),
  createLateTab: (context, url, phone) => lateCreate(context, url, phone, "tab"),
  createLateAlone: (context, url, phone) => lateCreate(context, url, phone, "alone"),
  createLateReloadMarked: (context, url, phone) => lateCreate(context, url, phone, "reload", true),
  createLateTabMarked: (context, url, phone) => lateCreate(context, url, phone, "tab", true),
  createLateAloneMarked: (context, url, phone) => lateCreate(context, url, phone, "alone", true),
  headCreate,
  createImmediate: (context, url, phone) => reloadCreate(context, url, phone, true),
  createReload: (context, url, phone) => reloadCreate(context, url, phone, false),
  async create(context, url, phone) {
    const page = await opened(context, url, phone);
    const form = await creation(page, phone);
    commands = [];
    const title = await form.getByRole("textbox", { name: "Title", exact: true }).inputValue();
    assert(title.trim().length > 0);
    await form.getByRole("button", { name: START }).click();
    await until("create", () => commands.some((row) => row["tag"] === "create"));
    const id = String(commands.find((row) => row["tag"] === "create")?.["session"]);
    // The page stays loaded, and the first text goes to the new conversation.
    await page.getByText(history(id)).filter({ visible: true }).first().waitFor();
    await settle(page, phone, id, title);
  },
  // Create never leaves a phone with an empty page and a keyboard: not while it
  // rises, and not after a pull that does not close it.
  async createInSight(context, url, phone) {
    if (!phone) return;
    const page = await opened(context, url, phone);
    // What an iPhone does and a headless browser does not: a plain focus on a
    // field below the screen scrolls the page by the height of the keyboard.
    await page.evaluate(() => {
      const keyboard = Math.round(innerHeight * 0.6);
      const focus = HTMLElement.prototype.focus;
      HTMLElement.prototype.focus = function (options) {
        focus.call(this, options);
        if (!this.matches("[role=dialog] input")) return;
        if (!options?.preventScroll && this.getBoundingClientRect().top >= innerHeight - keyboard)
          document.body.style.transform = `translateY(-${keyboard}px)`;
        Object.defineProperty(visualViewport, "height", { configurable: true, value: innerHeight - keyboard });
        visualViewport?.dispatchEvent(new Event("resize"));
      };
    });
    const form = await creation(page, phone);
    const title = form.getByRole("textbox", { name: "Title", exact: true });
    const inSight = (when: string) => until("Create in sight " + when, () => title.evaluate((input) => {
      const box = input.getBoundingClientRect();
      const sheet = input.closest<HTMLElement>("[role=dialog]");
      const rests = sheet?.style.transform === "none" && sheet.getBoundingClientRect().top === 0;
      return rests && box.top >= 0 && box.bottom <= (visualViewport?.height ?? 0);
    }));
    await inSight("once open");
    assert(await title.evaluate((input) => input === document.activeElement));
    const pull = async () => {
      await page.mouse.move(200, 25);
      await page.mouse.down();
      // No hand is done within one frame: the sheet follows it, past the middle.
      await until("the sheet follows", async () => {
        await page.mouse.move(200, 700);
        await page.mouse.move(200, 725);
        return form.evaluate((sheet) => sheet.getBoundingClientRect().top > innerHeight / 2);
      });
      await page.mouse.up();
    };
    await title.fill("Edited");
    await pull();
    await page.getByRole("button", { name: "Keep editing" }).click();
    await inSight("after Keep editing");
    assert.equal(await title.inputValue(), "Edited");
    commands = [];
    createArrival = Promise.withResolvers<void>();
    try {
      await form.getByRole("button", { name: START }).click();
      await until("create under way", () => commands.some((row) => row["tag"] === "create"));
      await pull();
      // The pull has carried it off the screen before it may come back.
      await until("pulled", () => form.evaluate((sheet) => sheet.getBoundingClientRect().top > innerHeight / 2));
      await inSight("while the session is being created");
    } finally {
      createArrival.resolve();
      createArrival = undefined;
    }
    await form.waitFor({ state: "hidden" });
    assert.equal(commands.filter((row) => row["tag"] === "create").length, 1);
  },
  // Opened before the live list: the choices come by themselves once connected.
  async createEarly(context, url, phone) {
    const page = await opened(context, url, phone);
    held = 4000;
    await page.reload();
    if (phone) await page.getByRole("button", { name: /^Open sessions$/ }).click();
    await page.getByRole("button", { name: /new session|create/i }).first().click();
    const form = page.getByRole("dialog", { name: "Create" });
    assert.equal(await form.getByRole("button", { name: START }).isDisabled(), true);
    commands = [];
    held = 0;
    const title = await form.getByRole("textbox", { name: "Title", exact: true }).inputValue();
    assert(title.trim().length > 0);
    await form.getByRole("button", { name: START }).click();
    await until("create", () => commands.some((row) => row["tag"] === "create"));
    const id = String(commands.find((row) => row["tag"] === "create")?.["session"]);
    await settle(page, phone, id, title);
  },
  hiddenPermission: (context, url, phone) => hiddenPermission(context, url, phone, false),
  hiddenVisited: (context, url, phone) => hiddenPermission(context, url, phone, true),
  async notificationTarget(context, url, phone) {
    const page = await opened(context, url, phone);
    const id = "n-notified";
    sessions.set(id, []);
    listGate = Promise.withResolvers<void>();
    commands = [];
    // Let the installed notification handler choose the address of an existing tab.
    let click: ((event: unknown) => void) | undefined;
    let navigation: Promise<void> | undefined;
    const client = {
      navigate: async (target: string) => {
        await page.goto(target);
        return { focus: () => page.bringToFront() };
      },
    };
    runInNewContext(await readFile(new URL("../../next/gui/push-worker.js", import.meta.url), "utf8"), {
      URL,
      self: {
        location: new URL(url),
        clients: { matchAll: () => [client] },
        addEventListener(type: string, handler: (event: unknown) => void) {
          if (type === "notificationclick") click = handler;
        },
      },
    });
    assert(click);
    click({
      notification: { data: { sessionId: id }, close() {} },
      stopImmediatePropagation() {},
      waitUntil(work: Promise<void>) { navigation = work; },
    });
    assert(navigation);
    await navigation;
    await settle(page, phone, id);
  },
  async quickTarget(context, url, phone) {
    const page = await opened(context, url, phone);
    const pick = async (id: string) => {
      if (phone) await page.getByRole("button", { name: "Open sessions", exact: true }).click();
      await rowOf(page, id).click();
    };
    const first = await open(page);
    await type(page, phone, "first draft");
    const other = first === "n-second" ? "n-first" : "n-second";
    await pick(other);
    await pick("n-third");
    await destination(page, phone, "n-third");
    assert(!(await read(page, phone))?.includes("first draft"));
    await type(page, phone, "third only");
    await said(page, phone, "third only");
    await pick(first);
    await destination(page, phone, first);
    await until("first draft", async () => await read(page, phone) === "first draft");
    assert.deepEqual(prompts().map(row => row["session"]), ["n-third"]);
  },
  async trashedTarget(context, url, phone) {
    const page = await opened(context, url, phone, ["trash"]);
    const id = await open(page);
    const draft = "written before Trash";
    await type(page, phone, draft);
    move(id);
    const update = () => {
      for (const watcher of pages) watcher.write(JSON.stringify({ session: id }) + "\n");
    };
    update();
    await page.getByText(history(id)).filter({ visible: true }).first().waitFor({ state: "hidden" });
    await page.getByText(/^History of /).filter({ visible: true }).first().waitFor();
    assert(!(await read(page, phone))?.includes(draft));
    await attemptUnavailableSend(page, phone, 400);
    assert.deepEqual(prompts(), []);
    // An open drawer keeps new arrivals out of the reader's way. Observe
    // the removal from Trash before reopening the list, as in undoStale.
    const drawer = page.getByRole("button", { name: "Open sessions", exact: true });
    if (phone) {
      await drawer.tap();
      await openTrash(page, phone);
      await rowOf(page, "trash:session:" + id).waitFor();
    }
    trashed.delete(id);
    update();
    if (phone) {
      await rowOf(page, "trash:session:" + id).waitFor({ state: "detached" });
      await page.locator('[data-mobile-drawer-close="left"]').first().press("Enter");
      await editorOf(page, phone).tap();
      await drawer.tap();
    }
    await rowOf(page, id).click();
    await destination(page, phone, id);
    await until("draft after restore", async () => await read(page, phone) === draft);
    await said(page, phone, draft);
    assert.deepEqual(prompts().map(row => row["session"]), [id]);
  },
  async startupPress(context, url, phone) {
    if (!phone) return;
    const page = await opened(context, url, phone, ["preparing"]);
    const id = await open(page);
    const text = "first message";
    await type(page, phone, text);
    await page.getByRole("button", { name: "Enqueue message" }).hover();
    await page.mouse.down();
    offers.delete("preparing");
    for (const watcher of pages) watcher.write(JSON.stringify({ session: id }) + "\n");
    await page.getByRole("button", { name: /^send$/i }).waitFor();
    await page.mouse.up();
    await page.getByText(/Check the open conversation/i).first().waitFor({ timeout: 3000 });
    assert.deepEqual(prompts(), []);
    assert.equal(await read(page, phone), text);
    await said(page, phone, text);
    assert.deepEqual(prompts().map(row => row["session"]), [id]);
  },
  forkReconnect: (context, url, phone) => forkAcross(context, url, phone, false),
  forkReconnectDown: (context, url, phone) => forkAcross(context, url, phone, true),
  async offlineForms(context, url, phone) {
    const page = await opened(context, url, phone, ["uploads"]);
    const other = await open(page);
    const id = other === "n-first" ? "n-second" : "n-first";
    await page.goto(url + "?session=" + id);
    await destination(page, phone, id);
    unreachable = true;
    for (const line of lines) line.destroy();
    await context.setOffline(true);
    await page.waitForFunction(() => !navigator.onLine);
    await pause(1200);
    const texts = ["hello ", "first line\nsecond line", "/matrix:perf check this", ""];
    for (const text of texts) {
      if (text) await type(page, phone, text);
      else {
        const [picker] = await Promise.all([page.waitForEvent("filechooser"),
          page.getByRole("button", {name:/attach image or file/i}).first().click()]);
        await picker.setFiles({name:"sample.txt",mimeType:"text/plain",buffer:Buffer.from("sample text")});
        await pause(900);
      }
      if (phone) {
        await page.getByRole("button", { name: /^(send|choose delivery|enqueue message)$/i }).first().click();
        await pause(900);
        const next = page.locator("[data-delivery-command=next]").filter({visible:true}).first();
        if (await next.isVisible()) await next.click();
      } else await send(page, phone, 5000);
      if (text) await until("composer clear", async () => !(await read(page, phone))?.includes(text.split(" ")[0]!));
      await pause(500);
    }
    if (phone) {
      await page.getByRole("button", {name:/^Open sessions$/}).click();
      await page.getByText("Title " + other, {exact:true}).filter({visible:true}).first().click();
    } else await rowOf(page, other).click();
    await page.getByText(history(other)).filter({visible:true}).first().waitFor();
    unreachable = false;
    await context.setOffline(false);
    await page.evaluate(() => window.dispatchEvent(new Event("online")));
    await until("all forms delivered", () => prompts().length >= 4);
    await pause(700);
    assert.deepEqual(prompts().map(p => p["session"]), Array(4).fill(id));
    assert.equal(new Set(prompts().map(p => p["operation"])).size, 4);
    assert.deepEqual(prompts().slice(0,2).map(p => p["text"]), ["hello",texts[1]]);
    assert.match(String(prompts()[2]?.["text"]), /^Use Matrix MCP skill "perf".*\n\ncheck this$/);
    assert.match(JSON.stringify(prompts()[3]?.["content"]), /sample\.txt/);
  },
  async interruptedSteer(context, url, phone) {
    start(["liveTurn"]);
    const id = "n-first";
    running = id;
    const page = context.pages()[0] ?? await context.newPage();
    // Hold the actual adapter socket for commands that bypass the composer.
    // The service fixture has no Provider manifest to offer Compact.
    await page.addInitScript(() => {
      let socket = window.WebSocket;
      Object.defineProperty(window, "WebSocket", {
        get: () => socket,
        set: (line: typeof WebSocket) => {
          socket = new Proxy(line, { construct(target, args) {
            const ws = Reflect.construct(target, args) as WebSocket;
            Reflect.set(window, "sessionLine", ws);
            return ws;
          } });
        },
      });
    });
    await page.goto(url + "?session=" + id);
    await destination(page, phone, id);
    await type(page, phone, "steer text");
    await sendControl(page, phone).click();
    const choice = page.locator('[data-delivery-picker][aria-busy=false] [data-delivery-command=steer]');
    await settledControl(choice);
    // The gesture reaches the destination guard, but the page stops before
    // invoking its delivery request. No POST can clear the guard.
    await choice.evaluate(item => item.addEventListener("click", event => {
      event.preventDefault();
      event.stopPropagation();
    }, {once:true}));
    await choice.click();
    await page.keyboard.press("Escape");
    running = undefined;
    for (const watcher of pages) watcher.write(JSON.stringify({session:id}) + "\n");
    await pause(800);
    assert.deepEqual(commands.filter(row => row["tag"] === "steer" || row["tag"] === "prompt"), []);
    const submit = (text: string) => page.evaluate(({session_id, text}) => {
      const socket = Reflect.get(window, "sessionLine") as WebSocket;
      socket.send(JSON.stringify({type:"submit", session_id, text,
        content:[], cmid:"c-" + crypto.randomUUID()}));
    }, {session_id:id, text});
    const actions = ["/compact", "/status",
      "The previous response was cut off by a transport error, not by me. " +
      "Pick up where it stopped: do not redo work that already completed, and " +
      "before re-running any command with side effects, check whether it already took effect."];
    for (const [index, text] of actions.entries()) {
      await submit(text);
      await until("session action after canceled Steer", () => prompts().length > index, 4500);
    }
    // A late ordinary fallback from the very same choice must still fail.
    await submit("steer text");
    await page.getByText(/Not delivered to the selected turn/i).first().waitFor({timeout:4500});
    assert.deepEqual(prompts().map(p => [p["session"],p["text"]]), actions.map(text => [id,text]));
    assert.equal(commands.filter(row => row["tag"] === "steer").length, 0);
  },
  async longCreateTitle(context, url, phone) {
    const page = await opened(context, url, phone, ["rename"]);
    const form = await creation(page, phone);
    const title = form.getByRole("textbox", { name: "Title", exact: true });
    await title.fill("x".repeat(161));
    commands = [];
    await form.getByRole("button", { name: START }).click();
    await form.getByText(/session title of at most 160/i).waitFor();
    assert.equal(await title.inputValue(), "x".repeat(161));
    assert(!commands.some(row => row["tag"] === "create"));
    await title.fill("x".repeat(160));
    await form.getByRole("button", { name: START }).click();
    await until("corrected title", () => commands.some(row => row["tag"] === "create"));
    assert.deepEqual(commands.filter(row => row["tag"] === "create").map(row => row["title"]), ["x".repeat(160)]);
  },
  offlineSteerReload: (context, url, phone) => refusedSteer(context, url, phone, "click"),
  offlineSteerKey: (context, url, phone) => refusedSteer(context, url, phone, "key"),
  silentSteer: (context, url, phone) => refusedSteer(context, url, phone, "silent"),
  async offlineSteerOpenWatch(context, url, phone) {
    start(["liveTurn"]);
    const id = "n-first";
    running = id;
    const page = context.pages()[0] ?? await context.newPage();
    await page.goto(url + "?session=" + id);
    await destination(page, phone, id);
    const text = "keep this steer";
    await type(page, phone, text);
    await sendControl(page, phone).click();
    const choice = page.locator('[data-delivery-picker][aria-busy=false] [data-delivery-command=steer]');
    await choice.waitFor();
    // The browser knows it is offline before the open watch reports a cut.
    await page.evaluate(() => Object.defineProperty(navigator, "onLine", { value: false }));
    await choice.click();
    await pause(2300);
    assert.deepEqual(commands.filter(q => q["tag"] === "prompt" || q["tag"] === "steer"), []);
    assert.equal(await read(page, phone), text);
    await page.getByText(/Not delivered to the selected turn/i).first().waitFor({ timeout: 3000 });
  },
  async newlySteerable(context, url, phone) {
    start([]);
    running = "n-first";
    const page = context.pages()[0] ?? await context.newPage();
    await page.goto(url + "?session=n-first");
    await destination(page, phone, "n-first");
    await type(page, phone, "for this turn");
    offers.add("liveTurn");
    await sendControl(page, phone).click();
    await page.locator('[data-delivery-picker][aria-busy=false] [data-delivery-command=steer]').waitFor({timeout:5000});
    assert.deepEqual(commands.filter(q => q["tag"] === "steer" || q["tag"] === "prompt"), []);
  },
  async slowSteerPress(context, url, phone) {
    start(["liveTurn","slowSteer"]);
    running="n-first";
    const page=context.pages()[0] ?? await context.newPage();
    await page.goto(url+"?session=n-first");
    await destination(page,phone,"n-first");
    await type(page,phone,"apple");
    await sendControl(page,phone).click();
    await page.locator('[data-delivery-picker][aria-busy=false] [data-delivery-command=steer]').click();
    await until("first Steer",()=>commands.some(q=>q["tag"]==="steer"));
    await pause(900);
    const notice = page.getByText(/Sending Steer. Wait for it/).filter({visible:true}).first();
    await notice.waitFor({timeout:1200});
    await fresh(page,phone,"banana");
    const box=await sendControl(page,phone).boundingBox();
    assert(box);
    if(phone) await page.touchscreen.tap(box.x+box.width/2,box.y+box.height/2);
    else await page.mouse.click(box.x+box.width/2,box.y+box.height/2);
    // Phone can already open the picker. Desktop serializes editor commits.
    await notice.or(page.locator('[data-delivery-picker] [data-delivery-command=steer]')).first().waitFor({timeout:1200});
    assert.equal(await originalText(page,phone),"banana");
    assert.deepEqual(commands.filter(q=>q["tag"]==="steer" || q["tag"]==="prompt").map(q=>q["text"]),["apple"]);
  },
  async steerWait(context, url, _phone) {
    start(["steeringNow","settings","quota","admitted"]);
    running = "n-first";
    const page = context.pages()[0] ?? await context.newPage();
    await page.goto(url + "?session=n-first");
    await page.getByText(/Waiting for the previous Steer/).filter({visible:true}).first().waitFor({timeout:10000});
    assert.doesNotMatch(await page.locator("body").innerText(), /Steer · taken/);
  },
  async holderTitle(context, url, _phone) {
    start(["settings","quota","admitted"]);
    titles.set("n-second","Build index");
    failedStart = {id:"n-first",start:{tag:"waiting",reason:"Waiting for a free start place. Occupied by n-second"}};
    const page = context.pages()[0] ?? await context.newPage();
    await page.goto(url + "?session=n-first");
    await page.getByText(/Occupied by Build index/).filter({visible:true}).first().waitFor({timeout:10000});
  },
  async returnedSteers(context, url, phone) {
    start(["drafts","returnedSteers"]);
    drafted.set("n-first",new Map([["recovery-no","First"],["recovery-maybe","Second"]]));
    const page=context.pages()[0] ?? await context.newPage();
    await page.goto(url+"?session=n-first");
    await destination(page,phone,"n-first");
    const openDrafts=page.getByRole("button",{name:phone ? /^Expand drafts/ : "Drafts · saved prompts"}).first();
    await openDrafts.click({timeout:5000});
    if (phone) {
      await page.getByText(/original Steer was not delivered/i).filter({visible:true}).first().waitFor({timeout:5000});
      assert.equal(await page.getByText(/This may already be running/i).filter({visible:true}).count(),1);
    } else {
      // The original desktop only draws badges on queued rows or held widgets.
      for (const key of ["no","maybe"])
        await page.locator('[data-desktop-item="recovery-'+key+'"]').waitFor({timeout:5000});
      assert.doesNotMatch(await page.locator("body").innerText(), /This may already be running/i);
      const drafts = await page.evaluate(async()=>{
        const {messages}=await (await fetch("/api/sessions/n-first/bootstrap")).json();
        return messages.find((m:Json)=>m["type"]==="sync_patch").value.drafts;
      });
      assert.deepEqual(drafts.map((d:Json)=>d["refusedSteer"]), ["no",undefined]);
    }
    assert.deepEqual(commands.filter(q=>q["tag"]==="prompt" || q["tag"]==="steer"),[]);
  },
  async attachmentSteer(context, url, phone) {
    start(["liveTurn", "uploads"]);
    const id = "n-first";
    running = id;
    const page = context.pages()[0] ?? await context.newPage();
    await page.goto(url + "?session=" + id);
    await destination(page, phone, id);
    await type(page, phone, "keep my attachment");
    await addFile(page);
    const before = await originalText(page, phone);
    await sendControl(page, phone).click();
    await page.locator('[data-delivery-picker][aria-busy=false] [data-delivery-command=steer]').click();
    await page.getByText(/Steer accepts text only/i).first().waitFor({timeout:5000});
    assert.equal(await originalText(page, phone), before);
    assert(await page.getByRole("button", {name:"remove sample.txt"}).first().isVisible());
    assert.deepEqual(commands.filter(q => q["tag"] === "steer" || q["tag"] === "prompt"), []);
    assert.doesNotMatch(await page.locator("body").innerText(), /already be running|HOLD UNCONFIRMED/i);
  },
  async staleSteer(context, url, phone) {
    start(["liveTurn"]);
    const id = "n-first";
    running = id;
    const page = context.pages()[0] ?? await context.newPage();
    await page.goto(url + "?session=" + id);
    await destination(page, phone, id);
    await type(page, phone, "only for\nthis turn");
    await sendControl(page, phone).click();
    const choice = page.locator('[data-delivery-picker][aria-busy=false] [data-delivery-command=steer]');
    await choice.waitFor();
    // Another turn has started since the menu captured its target.
    titles.set(id, "Second turn");
    for (const watcher of pages) watcher.write(JSON.stringify({ session: id }) + "\n");
    await destination(page, phone, id, "Second turn");
    await choice.click();
    await page.getByText(/Not delivered to the selected turn/i).first().waitFor({ timeout: 4500 });
    assert.deepEqual(commands.filter(row => row["tag"] === "steer" || row["tag"] === "prompt"), []);
  },
  async removedTarget(context, url, phone) {
    const page = await opened(context, url, phone);
    const id = await open(page);
    const text = "draft after removal";
    await type(page, phone, text);
    sessions.delete(id);
    for (const watcher of pages) watcher.write("{}\n");
    const button = sendControl(page, phone);
    await until("Send off after removal", () => button.isDisabled());
    // A finger can still press a disabled control. Do not let Playwright skip it.
    const box = await button.boundingBox();
    assert(box);
    const x = box.x + box.width / 2;
    const y = box.y + box.height / 2;
    if (phone) await page.touchscreen.tap(x, y);
    else await page.mouse.click(x, y);
    await page.getByText(/Check the open conversation/i).first().waitFor({ timeout: 3000 });
    await attemptUnavailableSend(page, phone, 500);
    await page.keyboard.press("Control+Enter");
    await pause(400);
    assert.deepEqual(prompts(), []);
    assert.equal(await read(page, phone), text);
    sessions.set(id, []);
    for (const watcher of pages) watcher.write("{}\n");
    await destination(page, phone, id);
    await until("Send after recovery", () => button.isEnabled());
    await said(page, phone, text);
    assert.equal(prompts()[0]?.["session"], id);
  },
  // The protected provider has its place in the list. Nobody can choose it
  // until the service offers it.
  async closed(context, url, phone) {
    const page = await opened(context, url, phone);
    const form = await creation(page, phone);
    const rows = await page.evaluate(async () => (await (await fetch("/api/agents")).json()).agents);
    assert.deepEqual(rows.map((row: { runtime: string }) => row.runtime), ["codex"]);
    assert.equal(await form.getByText(/claude/i).count(), 0);
    await shot(page, "closed", phone);
    commands = [];
    await form.getByRole("button", { name: START }).click();
    await until("create", () => commands.some((row) => row["tag"] === "create"));
    assert.deepEqual(commands.filter(row => row["tag"] === "create").map(row => row["provider"]), ["codex"]);
  },
  // A person reads what holds the moved account and lifts it with two presses.
  // The card offers no sign-in, and looking sends nothing but the question.
  async moved(context, url, phone) {
    const page = await opened(context, url, phone);
    commands = [];
    moved.add("account_on_hold").add("rate_limited");
    await page.reload();
    await editorOf(page, phone).waitFor();
    if (phone) await page.getByRole("button", { name: /^Open sessions$/ }).click();
    if (phone) await page.getByRole("button", { name: "Settings", exact: true }).last().click();
    else await page.locator("[data-desktop-global-action=settings]").click();
    await page.locator(phone ? "[data-mobile-settings-route=account]" : "[data-settings-section='10']").first().click();
    const card = page.locator("[data-provider-account=moved]");
    const release = card.getByRole("button", { name: "Release", exact: true });
    await release.first().waitFor();
    await whole(page, card);
    assert.equal(await card.locator("[role=alert]").count(), 2);
    assert.deepEqual(await card.getByRole("button").allTextContents(), ["Release", "Release", "Check again"]);
    assert(((await release.first().boundingBox())?.height ?? 0) >= 44, "touch target");
    const changes = () => commands.filter((row) => ["release", "begin_login", "brake_seen"].includes(String(row["tag"])));
    await release.first().click();
    await pause(500);
    assert.deepEqual(changes(), []);
    await shot(page, "moved", phone);
    await card.getByRole("button", { name: /^Release now/ }).click();
    await until("released", async () => (await card.locator("[role=alert]").count()) === 1);
    assert.deepEqual(changes(), [{ tag: "release", id: "1", reason: "account_on_hold" }]);
  },
  // A send that the service holds back leaves by one press, never by itself.
  async claudeJournal(context, url, phone) {
    const page = await opened(context, url, phone, ["claudeJournal", "cutRetry"]);
    beat(8000);
    const address = url + "?session=n-second";
    unsent.set("n-second", "first");
    commands = [];
    cuts.length = 0;
    await page.goto(address);
    const bar = page.locator("[data-service-unsent]");
    await bar.getByRole("button", { name: "Retry" }).click();
    await until("cut before Retry admission", async () => cuts.length > 0);
    // WebKit can hold the severed request until the 15 s delivery deadline.
    await bar.getByText(/Retry unconfirmed/).waitFor({timeout:20000});
    const second = await context.newPage();
    offers.delete("cutRetry");
    await Promise.all([page.reload(), second.goto(address)]);
    const other = second.locator("[data-service-unsent]");
    await Promise.all([bar.waitFor(), other.waitFor()]);
    await pause(1000);
    const retries = () => commands.filter(q=>q["tag"]==="reevaluate");
    assert.equal(cuts.length, 1);
    assert.deepEqual(retries(), []);
    await other.getByRole("button", { name: "Retry" }).click();
    await other.waitFor({state:"detached"});
    assert.equal(retries().length, 1);
    assert.equal(retries()[0]?.["input_id"], "unsent:first");
    assert.notEqual(retries()[0]?.["operation"], cuts[0]?.["operation"]);
  },
  async claudeRetry(context, url, phone) {
    const page = await opened(context, url, phone);
    unsent.set("n-second", "first");
    commands = [];
    await page.goto(url + "?session=n-second");
    const bar = page.locator("[data-service-unsent]");
    await bar.waitFor();
    await whole(page, bar);
    assert.equal(await bar.locator("span").first().textContent(), "Title n-second: Not sent. Press Retry to send it once.");
    const button = bar.getByRole("button", { name: "Retry" });
    assert(((await button.boundingBox())?.height ?? 0) >= 44, "touch target");
    await pause(1500);
    await page.reload();
    await bar.waitFor();
    const sent = () => commands.filter((row) => !["list", "history", "lookup"].includes(String(row["tag"])));
    assert.deepEqual(sent(), []);
    await shot(page, "retry", phone);
    await button.click();
    await bar.waitFor({ state: "detached" });
    await pause(1000);
    assert.deepEqual(sent().map((row) => [row["tag"], row["session"], row["input_id"]]), [["reevaluate", "n-second", "unsent:first"]]);
  },
  async link(context, url, phone) {
    const page = await opened(context, url, phone);
    const id = "n-elsewhere";
    sessions.set(id, []);
    listGate = Promise.withResolvers<void>();
    commands = [];
    // Someone types and presses Enter in the very first frame with an editor.
    await page.addInitScript((editor) => {
      const seen: (string | undefined)[] = [];
      let pressedOn: string | undefined;
      Reflect.set(globalThis, "linkSeen", () => ({ seen, pressedOn }));
      const look = (): void => {
        requestAnimationFrame(look);
        const visible = (selector: string) => [...document.querySelectorAll<HTMLElement>(selector)].find((el) => el.getClientRects().length > 0);
        const shown = visible("[data-transcript-session]")?.dataset["transcriptSession"];
        if (shown !== undefined && shown !== seen.at(-1)) seen.push(shown);
        const input = visible(editor);
        if (pressedOn !== undefined || shown === undefined || input === undefined) return;
        pressedOn = shown;
        input.focus();
        const press = (key: string, code: string, keyCode: number, ctrlKey = false) =>
          input.dispatchEvent(new KeyboardEvent("keydown", { key, code, keyCode, ctrlKey, bubbles: true, cancelable: true }));
        // The desktop editor opens for commands, where this key starts typing.
        if (input.isContentEditable) press("i", "KeyI", 73);
        document.execCommand("insertText", false, "too early");
        press("Enter", "Enter", 13);
        press("Enter", "Enter", 13, true);
        visible("button:is([aria-label='send' i],[aria-label='Choose delivery'],[aria-label='Enqueue message'])")?.click();
      };
      requestAnimationFrame(look);
    }, phone ? "textarea[data-mobile-native-textarea]" : "[data-desktop-region='prompt.composer'] [contenteditable=true]");
    await page.goto(url + "?session=" + id);
    const early = () => page.evaluate(() => Reflect.get(globalThis, "linkSeen")());
    await until("pressed early", async () => (await early()).pressedOn !== undefined);
    await until("the linked conversation", async () => (await early()).seen.at(-1) === id);
    assert(await sendControl(page, phone).isDisabled(), "Send is on before the live list");
    listGate.resolve();
    listGate = undefined;
    await destination(page, phone, id);
    await until("Send enabled", () => sendControl(page, phone).isEnabled());
    assert.deepEqual(await early(), { seen: [id], pressedOn: id });
    assert.deepEqual(prompts(), [], "sent by the early Enter");
    const kept = (await read(page, phone))?.trim();
    assert.equal(kept, "too early");
    await send(page, phone, 5000);
    await until("prompt", () => prompts().length > 0);
    assert.deepEqual(prompts().map((row) => [row["session"], String(row["text"]).trim()]), [[id, "too early"]]);
  },
  // The queue pauses, then the text follows it, also when the line then
  // takes longer to read the session than the page waits for the pause.
  async sendPause(context, url, phone) {
    pauseRead = undefined;
    const page = await opened(context, url, phone, ["liveTurn", "slowPause", "holdMarks"]);
    const id = "n-second";
    running = id;
    await page.goto(url + "?session=" + id);
    await page.getByText(history(id)).filter({ visible: true }).first().waitFor();
    commands = [];
    await type(page, phone, "hold this");
    const choice = page.locator("[data-delivery-command=pause]").filter({ visible: true }).first();
    if (phone) {
      await page.getByRole("button", { name: /^(send|choose delivery|enqueue message)$/i }).first().tap();
      await choice.waitFor();
      await pause(900);
      await choice.tap();
    } else {
      await shortcut(page, "Enter");
      await settledControl(choice);
      await choice.click();
    }
    await until("paused", () => offers.has("paused:" + id));
    await until("queued", () => prompts().length > 0, 8000);
    await until("composer cleared", async () => !(await read(page, phone))?.includes("hold this"), 5000);
    assert.deepEqual(commands.map(row => row["tag"]).filter(tag => tag === "pause" || tag === "prompt"), ["pause", "prompt"]);
    assert.equal(prompts()[0]?.["text"], "hold this");
    assert.equal(prompts()[0]?.["held"], true);
    pauseRead = undefined;
    // The next ordinary text has nothing to do with that pause.
    offers.delete("paused:" + id);
    for (const watcher of pages) watcher.write(JSON.stringify({ session: id }) + "\n");
    await pause(1500);
    await type(page, phone, "free again");
    if (phone) {
      await page.getByRole("button", { name: /^(send|choose delivery|enqueue message)$/i }).first().tap();
      await pause(900);
      const next = page.locator("[data-delivery-command=next]").filter({ visible: true }).first();
      if (await next.isVisible()) await next.tap();
    } else await send(page, phone, 5000);
    await until("ordinary text", () => prompts().length > 1, 8000);
    assert.equal(prompts()[1]?.["text"], "free again");
    assert.equal(prompts()[1]?.["held"], undefined);
    assert.equal(prompts()[1]?.["pause_mark"], "a".repeat(64));
  },
  // The line breaks with the first copy of "Send & pause". Meanwhile another
  // device resumes. The text still belongs to the pause after a reload.
  async heldReload(context, url, phone) {
    const page = await opened(context, url, phone, ["liveTurn", "slowPause", "holdMarks", "cutPrompt"]);
    const id = "n-second";
    running = id;
    await page.goto(url + "?session=" + id);
    await page.getByText(history(id)).filter({ visible: true }).first().waitFor();
    await until("the stored shell", () => page.evaluate(async () => (await caches.match("/")) !== undefined));
    commands = [];
    await type(page, phone, "only behind the pause");
    const choice = page.locator("[data-delivery-command=pause]").filter({ visible: true }).first();
    if (phone) {
      await page.getByRole("button", { name: /^(send|choose delivery|enqueue message)$/i }).first().tap();
      await choice.waitFor();
      await pause(900);
      await choice.tap();
    } else {
      await shortcut(page, "Enter");
      await settledControl(choice);
      await choice.click();
    }
    await until("cut", () => unreachable, 20_000);
    offers.delete("paused:" + id);
    pauseRead = undefined;
    unreachable = false;
    commands = [];
    await page.reload();
    await until("sent again", () => prompts().length > 0, 20_000);
    await pause(3000);
    for (const row of prompts()) assert.equal(row["held"], true);
    assert.equal(sessions.get(id)?.some(row => row.text === "only behind the pause"), false);
    // It is the person's again, to send once more, keep or discard.
    if (!phone) await page.getByRole("button", { name: /queue/i }).filter({ visible: true }).first().click();
    const back = page.getByText("only behind the pause").filter({ visible: true });
    await until("the text is back", async () => await back.count() > 0);
    assert.equal(await page.getByText("Waiting for connection").filter({ visible: true }).count(), 0);
  },
  // The Pause is stored, but its answer is slow. Another device resumes and
  // this page reads that first. The text stays here and never runs.
  async pauseOvertaken(context, url, phone) {
    const page = await opened(context, url, phone, ["liveTurn", "slowPause", "holdMarks"]);
    const id = "n-second";
    running = id;
    pauseAnswer = Promise.withResolvers<void>();
    await page.goto(url + "?session=" + id);
    await page.getByText(history(id)).filter({ visible: true }).first().waitFor();
    commands = [];
    await type(page, phone, "hold this");
    const choice = page.locator("[data-delivery-command=pause]").filter({ visible: true }).first();
    if (phone) {
      await page.getByRole("button", { name: /^(send|choose delivery|enqueue message)$/i }).first().tap();
      await choice.waitFor();
      await pause(900);
      await choice.tap();
    } else {
      await shortcut(page, "Enter");
      await settledControl(choice);
      await choice.click();
    }
    await until("paused", () => offers.has("paused:" + id));
    offers.delete("paused:" + id);
    offers.add("laterStop");
    const reads = commands.length;
    for (const watcher of pages) watcher.write(JSON.stringify({ session: id }) + "\n");
    await until("newer read", () => commands.slice(reads).some(q => q["tag"] === "history"));
    await pause(500);
    pauseAnswer.resolve();
    await pause(11_000);
    assert.equal(sessions.get(id)?.some(row => row.text === "hold this"), false);
    assert((await read(page, phone))?.includes("hold this"), "the text left the editor");
  },
  // A restored conversation asks for what stands above it at once.
  async earlierAtOnce(context, url, phone) {
    const page = await opened(context, url, phone);
    await page.goto(url + "?session=n-second");
    await page.getByText(history("n-second")).filter({ visible: true }).first().waitFor();
    listGate = Promise.withResolvers<void>();
    try {
      await page.reload();
      await editorOf(page, phone).waitFor();
      const asked = page.evaluate(async () => {
        const answer = await fetch("/api/history/n-second?before_seq=1&v=1");
        return { status: answer.status, body: answer.ok ? await answer.json() : undefined };
      });
      await pause(1500);
      listGate.resolve();
      const { status, body } = await asked;
      assert.equal(status, 200);
      assert(record(body) && body["reached_start"] === true);
      assert.equal(await page.getByText("Retry earlier messages").count(), 0);
    } finally {
      listGate.resolve();
      listGate = undefined;
    }
  },
  async priorPause(context, url, phone) {
    const page = await openWorkSession(context,url,["pending","manualPause","pauseMark","priorPause"]);
    const resume = page.getByRole("button",{name:/^Resume( drain)?$/}).filter({visible:true}).first();
    if (!phone && !await resume.isVisible()) {
      const queue=page.getByRole("button",{name:/^Queue · automatic drain paused/}).first();
      await queue.waitFor({timeout:5000});
      if (await queue.getAttribute("aria-expanded")!=="true") await queue.click();
    }
    await resume.waitFor({timeout:5000});
    // A tab closed after recording Pause but before reaching the service.
    const hex=createHash("sha256").update("matrix.gui.off:fixture").digest("hex");
    await page.evaluate(async owner=>{
      const db=await new Promise<IDBDatabase>((resolve,reject)=>{
        const open=indexedDB.open("matrix-delivery");
        open.onsuccess=()=>resolve(open.result);
        open.onerror=()=>reject(open.error);
      });
      const session="n-second",mark="c".repeat(24);
      await new Promise<void>((resolve,reject)=>{
        const tx=db.transaction("waiting","readwrite");
        tx.oncomplete=()=>resolve();
        tx.onabort=()=>reject(tx.error);
        tx.objectStore("waiting").add({id:crypto.randomUUID(),method:"POST",path:"/v1/commands",
          headers:[["content-type","application/json"],["matrix-reads","pause_mark"]],owner,mark,
          lane:JSON.stringify([owner,mark,"pause:"+session]),
          body:JSON.stringify({session,operation:"earlier",tag:"pause",paused:true})});
      });
      db.close();
    }, JSON.stringify(["local-"+hex,"dataset-"+hex]));
    await resume.click({timeout:5000});
    await resume.waitFor({state:"hidden",timeout:6000});
    const writes=commands.filter(q=>q["tag"]==="pause");
    assert.deepEqual(writes.map(q=>q["paused"]),[true,false]);
    assert.equal(writes[1]?.["pause_mark"],"b".repeat(64));
  },
  async pauseMark(context, url, phone) {
    const page = await openWorkSession(context, url, ["pending", "manualPause", "pauseMark"]);
    const resume = page.getByRole("button", {name:/^Resume( drain)?$/}).filter({visible:true}).first();
    if (!phone && !await resume.isVisible()) {
      const queue = page.getByRole("button", {name:/^Queue · automatic drain paused/}).first();
      await queue.waitFor({timeout:5000});
      if (await queue.getAttribute("aria-expanded") !== "true") await queue.click();
    }
    await resume.click({timeout:5000});
    await page.getByText(/queue was paused again/i).first().waitFor({timeout:5000});
    const attempts = () => commands.filter(q => q["tag"] === "pause");
    await until("new hold read", () => commands.slice(commands.indexOf(attempts()[0]!)+1)
      .some(q => q["tag"] === "history"), 5000);
    assert.equal(attempts().length,1);
    assert.equal(attempts()[0]?.["pause_mark"],"a".repeat(64));
    await resume.click({timeout:5000});
    await resume.waitFor({state:"hidden", timeout:5000});
    assert.equal(attempts().length,2);
    assert.equal(attempts()[1]?.["pause_mark"],"b".repeat(64));
    assert.notEqual(attempts()[0]?.["operation"],attempts()[1]?.["operation"]);
    assert(!commands.some(q => q["tag"] === "prompt"));
  },
  async manualResume(context, url, phone) {
    const page = await openWorkSession(context, url, ["pending", "manualPause"]);
    const resume = page.getByRole("button", {name:/^Resume( drain)?$/}).filter({visible:true}).first();
    if (!phone && !await resume.isVisible()) {
      const queue = page.getByRole("button", {name:/^Queue · automatic drain paused/}).first();
      await queue.waitFor({ timeout: 5000 });
      if (await queue.getAttribute("aria-expanded") !== "true") await queue.click();
    }
    await resume.click({timeout:5000});
    const attempts = () => commands.filter(q => q["tag"] === "pause");
    await until("busy Resume retried", () => attempts().length >= 2, 4500);
    await resume.waitFor({state:"hidden", timeout:5000});
    assert.equal(attempts().length, 2);
    assert.deepEqual(attempts()[0], attempts()[1]);
    assert(!commands.some(q => q["tag"] === "resume" || q["tag"] === "prompt"));
  },
  // The phone cut the stream while the app was in the background. The page still
  // calls it open, and nothing arrives on it any more.
  async resume(context, url, phone) {
    const page = await opened(context, url, phone);
    await type(page, phone, "half a thought");
    const real = await page.evaluate(() => Date.now());
    sessions.set("n-meanwhile", []);
    // The person was away for an hour.
    await page.evaluate((at) => {
      const now = Date.now.bind(Date);
      Date.now = () => now() + at;
    }, 3_000_000);
    assert((await page.evaluate(() => Date.now())) > real);
    const lists = () => commands.filter(row => row["tag"] === "list").length;
    const before = lists();
    await comesBack(page);
    await until("live list on return", () => lists() > before);
    // An open phone drawer holds new arrivals until the reader leaves.
    if (phone) await page.getByRole("button", { name: /^Open sessions$/ }).click();
    await page.getByText("Title n-meanwhile").filter({ visible: true }).first().waitFor();
    assert.equal(await read(page, phone), "half a thought");
    assert.deepEqual(prompts(), [], "sent by itself");
  },
  // Away only for a moment: the stream may live, and the list is still read.
  async glance(context, url, phone) {
    const page = await opened(context, url, phone);
    sessions.set("n-meanwhile", []);
    const watches = (): number => requests.filter((path) => path === "/v1/watch").length;
    const lists = (): number => commands.filter((row) => row["tag"] === "list").length;
    const before = watches();
    const read = lists();
    await page.evaluate(() => globalThis.dispatchEvent(new Event("online")));
    await until("the list is read", () => lists() > read);
    await listed(page, "n-meanwhile");
    if (phone) await page.getByRole("button", { name: /^Open sessions$/ }).click();
    await page.getByText("Title n-meanwhile").filter({ visible: true }).first().waitFor();
    assert.equal(watches(), before, "the living stream is kept");
  },
  // The line is cut while an answer to a prompt is on its way, and the attempts
  // of the background hang. Coming back connects at once and sends nothing twice.
  async cutline(context, url, phone) {
    const page = await opened(context, url, phone);
    await page.goto(url + "?session=n-second");
    await page.getByText(history("n-second")).filter({ visible: true }).first().waitFor();
    lost = true;
    await type(page, phone, "only once");
    await send(page, phone, 5000);
    await until("prompt", () => prompts().length === 1);
    hanging = true;
    // Whole connections: WebKit does not tell a page that one stream was reset.
    for (const line of lines) line.destroy();
    lost = false;
    await type(page, phone, "half a thought");
    // The conversation and the typed text stay, for as long as the line is away.
    const stays = async (): Promise<void> => {
      assert(await page.getByText(history("n-second")).filter({ visible: true }).first().isVisible(), "the conversation is gone");
      assert.equal(await read(page, phone), "half a thought");
      assert.equal(await page.locator("#app-splash").count(), 0, "an empty page");
    };
    for (let second = 0; second < 5; second++) {
      await pause(1000);
      await stays();
    }
    if (results !== undefined)
      await page.screenshot({ path: join(results, `cut-${phone ? "phone" : "desktop"}.png`) });
    hanging = false;
    const cut = [...lines];
    sessions.set("n-meanwhile", []);
    const asked = requests.length;
    const start = time();
    await comesBack(page);
    await until("a new line", () => pages.size > 0 && requests.slice(asked).includes("/v1/watch"));
    const took = time() - start;
    // The dead connections end now. WebKit on Linux has six for a host, and
    // otherwise keeps the next command back until one of them is free.
    for (const line of cut) line.destroy();
    await stays();
    assert(took < 4000, `connected after ${String(took)} ms`);
    await listed(page, "n-meanwhile");
    if (phone) await page.getByRole("button", { name: /^Open sessions$/ }).click();
    await page.getByText("Title n-meanwhile").filter({ visible: true }).first().waitFor();
    assert.equal(prompts().length, 1, "sent twice");
  },
  // The phone has cut the stream of the living line without a word. After a
  // return the page notices the missing beats and opens a new one.
  async deadWatch(context, url, phone) {
    const page = await opened(context, url, phone);
    await until("the watch", () => pages.size > 0);
    const dead = [...pages];
    pages.clear();
    await pause(4000);
    const asked = requests.length;
    await comesBack(page);
    await until("a new line", () => pages.size > 0 && requests.slice(asked).includes("/v1/watch"), 20_000);
    sessions.set("n-meanwhile", []);
    for (const watcher of pages) watcher.write(JSON.stringify({ session: "n-meanwhile" }) + "\n");
    await listed(page, "n-meanwhile");
    for (const reply of dead) reply.destroy();
  },
  // Started without a network, as after iOS ended the app: the conversation and
  // the typed text are there, and the line opens by itself.
  async offlineOrder(context, url, phone) {
    const page = await opened(context, url, phone);
    await page.goto(url + "?session=n-second");
    const visible = (text: string) => page.getByText(text).filter({ visible: true }).first();
    await visible(history("n-second")).waitFor();
    await until("the stored shell", () => page.evaluate(async () => (await caches.match("/")) !== undefined));
    unreachable = true;
    for (const line of lines) line.destroy();
    await context.setOffline(true);
    await page.waitForFunction(() => !navigator.onLine);
    await pause(1500);
    const messages = (id: string) => [1, 2, 3].map(i => id + " offline " + String(i));
    for (const id of ["n-second", "n-first"]) {
      if (id === "n-first") {
        if (phone) {
          await page.getByRole("button", { name: /^Open sessions$/ }).click();
          await page.getByText("Title n-first", { exact: true }).filter({ visible: true }).first().click();
        } else await rowOf(page, id).click();
      }
      await visible(history(id)).waitFor();
      const texts = messages(id);
      for (const text of texts) {
        await type(page, phone, text);
        if (phone) {
          await page.getByRole("button", { name: /^(send|choose delivery|enqueue message)$/i }).first().click();
          await pause(1100);
          const next = page.locator("[data-delivery-command=next]").filter({ visible: true }).first();
          if (await next.isVisible()) await next.click();
        } else await send(page, phone, 5000);
        await until("composer cleared", async () => !(await read(page, phone))?.includes(text));
        await visible(text).waitFor();
      }
    }
    await context.setOffline(false);
    await page.reload({ waitUntil: "commit" });
    await visible(history("n-first")).waitFor();
    await context.setOffline(true);
    commands = [];
    unreachable = false;
    await context.setOffline(false);
    await page.evaluate(() => window.dispatchEvent(new Event("online")));
    await until("both conversations drained", () => prompts().length >= 6, 90000);
    await page.reload({ waitUntil: "commit" });
    await visible(history("n-first")).waitFor();
    await pause(1200);
    for (const id of ["n-first", "n-second"])
      assert.deepEqual(prompts().filter(row => row["session"] === id).map(row => row["text"]), messages(id));
    assert.equal(prompts().length, 6);
    assert.equal(new Set(prompts().map(row => row["operation"])).size, 6);
  },
  // A session known to be gone still takes no message, and the page says so.
  async offlineRemoved(context, url, phone) {
    const page = await opened(context, url, phone);
    const id = await open(page);
    await type(page, phone, "for nobody");
    sessions.delete(id);
    for (const watcher of pages) watcher.write("{}\n");
    const button = sendControl(page, phone);
    await until("Send off after removal", () => button.isDisabled());
    unreachable = true;
    for (const line of lines) line.destroy();
    await context.setOffline(true);
    await pause(9000);
    const box = await button.boundingBox();
    assert(box);
    const [x, y] = [box.x + box.width / 2, box.y + box.height / 2];
    if (phone) await page.touchscreen.tap(x, y);
    else await page.mouse.click(x, y);
    await page.getByText("Check the open conversation. Nothing was sent.").filter({ visible: true }).first().waitFor({ timeout: 3000 });
    assert.equal(await read(page, phone), "for nobody");
    unreachable = false;
    await context.setOffline(false);
    await pause(4000);
    assert.deepEqual(prompts(), []);
  },
  // Long after the first reconnect has failed, Send still keeps what is
  // written, also in a page that was opened again without a network.
  offlineLate: (context, url, phone) => lateOffline(context, url, phone, "open"),
  offlineLateReload: (context, url, phone) => lateOffline(context, url, phone, "reload"),
  offlineLateStop: (context, url, phone) => lateOffline(context, url, phone, "open", true),
  offlineLateStopReload: (context, url, phone) => lateOffline(context, url, phone, "reload", true),
  offlineLateRestored: (context, url, phone) => lateOffline(context, url, phone, "open", false, "same"),
  offlineLateRestoredReload: (context, url, phone) => lateOffline(context, url, phone, "reload", false, "same"),
  offlineLateEmptyReload: (context, url, phone) => lateOffline(context, url, phone, "reload", false, "empty"),
  offlineLateUnmarked: (context, url, phone) => lateOffline(context, url, phone, "open", false, "unmarked"),
  // A restore while the tab stays open. Under the same ID stands a
  // conversation without a word. Until the page has started anew it still
  // shows the old one, and nothing leaves. What was half written stays.
  async emptiedOpen(context, url, phone) {
    const page = await opened(context, url, phone, ["holdMarks", "info"]);
    const id = "n-second";
    await page.goto(url + "?session=" + id);
    const old = page.getByText(history(id)).filter({ visible: true });
    await old.first().waitFor();
    await pause(3000);
    unreachable = true;
    for (const line of lines) line.destroy();
    await context.setOffline(true);
    await pause(9000);
    // The page thinks something is still being stored, which holds the start.
    await page.evaluate(() => {
      const at = Date.now();
      Date.now = () => at;
      Object.assign(globalThis, { matrixStored: () => false });
    });
    commands = [];
    ledgerMark = "b".repeat(24);
    offers.add("emptied:" + id);
    unreachable = false;
    await context.setOffline(false);
    const known = commands.length;
    await page.evaluate(() => globalThis.dispatchEvent(new Event("online")));
    await until("the new ledger", () => page.evaluate(() => (Reflect.get(globalThis, "matrixLedger") as { left: boolean }).left));
    assert.equal(known, 0);
    assert(await old.count() > 0);
    await type(page, phone, "between");
    await sendNext(page, phone);
    for (const kind of ["pause", "resume"]) assert.equal(await page.evaluate(async ([session, what]) => {
      const queue = Reflect.get(globalThis, "matrixQueue") as (id: string, edit: object) => Promise<{ state: string }>;
      return (await queue(session!, { kind: "pause", paused: what === "pause" })).state;
    }, [id, kind]), "refused");
    await type(page, phone, "half written");
    assert(await old.count() > 0);
    assert.deepEqual(commands.filter(row => ["prompt", "pause", "resume", "stop"].includes(String(row["tag"]))), []);
    await page.evaluate(() => Object.assign(globalThis, { matrixStored: () => true }));
    await page.waitForFunction(() => Reflect.get(globalThis, "matrixNewAccess") === "ready" &&
      !(Reflect.get(globalThis, "matrixLedger") as { left: boolean }).left, undefined, { timeout: 20_000 });
    await page.getByRole("dialog").filter({ hasText: "The service was restored" }).getByText("between", { exact: true }).waitFor({ timeout: 20_000 });
    assert.equal(await page.getByText(history(id)).count(), 0);
    assert.deepEqual(prompts(), []);
    await page.getByRole("dialog").getByRole("button", { name: "Discard" }).click();
    await until("the composer", async () => (await read(page, phone))?.includes("half written") === true);
    await sendNext(page, phone);
    await until("sent", () => prompts().length === 1);
    assert.equal(prompts()[0]?.["text"], "half written");
    // Nothing of the old one comes back without a network either.
    await pause(5000);
    unreachable = true;
    for (const line of lines) line.destroy();
    await context.setOffline(true);
    await page.reload({ waitUntil: "commit" });
    await page.getByText("half written").filter({ visible: true }).first().waitFor();
    assert.equal(await page.getByText(history(id)).count(), 0);
  },
  // This tab lost what it had seen. Resume first shows the present state.
  async unseenResume(context, url, phone) {
    const page = await opened(context, url, phone, ["holdMarks"]);
    const id = "n-second";
    await page.goto(url + "?session=" + id);
    await page.getByText(history(id)).filter({ visible: true }).first().waitFor();
    await page.waitForFunction(() => Reflect.get(globalThis, "matrixNewAccess") === "ready");
    await pause(1500);
    offers.add("laterStop");
    await page.evaluate(() => sessionStorage.setItem("matrix:seen-holds", "[]"));
    commands = [];
    const resume = () => page.evaluate(session =>
      (Reflect.get(globalThis, "matrixQueue") as (id: string, edit: object) => Promise<unknown>)(session, { kind: "pause", paused: false }), id);
    const releases = () => commands.filter(row => row["tag"] === "resume" || row["tag"] === "pause").map(row => row["pause_mark"]);
    assert.match(JSON.stringify(await resume()), /present state/);
    assert.deepEqual(releases(), []);
    await resume();
    assert.deepEqual(releases(), ["b".repeat(64)]);
  },
  offlineLateReplacedReload: (context, url, phone) => lateOffline(context, url, phone, "reload", false, "other"),
  // The details of a session fail after they read a Stop. The person saw
  // nothing of it, so the text carries what the page showed before. One Send
  // asks once what that was.
  async unseenStop(context, url, phone) {
    const page = await opened(context, url, phone, ["info", "holdMarks"]);
    const id = "n-second";
    await page.goto(url + "?session=" + id);
    await page.getByText(history(id)).filter({ visible: true }).first().waitFor();
    await page.waitForFunction(() => Reflect.get(globalThis, "matrixNewAccess") === "ready");
    await pause(1500);
    offers.add("laterStop");
    offers.add("infoGone");
    commands = [];
    const status = await page.evaluate(async (session) => (await fetch(`/api/sessions/${session}/info`)).status, id);
    assert(status >= 400, String(status));
    assert(commands.some(row => row["tag"] === "info"));
    await page.evaluate(() => {
      const ask = Reflect.get(globalThis, "matrixPress") as (session: string) => unknown;
      Object.assign(globalThis, { pressReads: 0, matrixPress: (session: string) => {
        Reflect.set(globalThis, "pressReads", Reflect.get(globalThis, "pressReads") + 1);
        return ask(session);
      } });
    });
    await type(page, phone, "before the stop");
    await send(page, phone, 5000);
    await until("sent", () => prompts().length === 1);
    assert.equal(prompts()[0]?.["pause_mark"], "a".repeat(64));
    assert.equal(await page.evaluate(() => Reflect.get(globalThis, "pressReads")), 1);
    // The next read shows it. A text after that knows it.
    offers.delete("infoGone");
    for (const watcher of pages) watcher.write(JSON.stringify({ session: id }) + "\n");
    await pause(2500);
    await type(page, phone, "after the stop");
    await sendNext(page, phone);
    await until("sent", () => prompts().length === 2);
    assert.equal(prompts()[1]?.["pause_mark"], "b".repeat(64));
  },
  offlineLateTurn: (context, url, phone) => lateOffline(context, url, phone, "turn"),
  async offlineRefusal(context, url, phone) {
    const page = await opened(context, url, phone);
    await page.goto(url + "?session=n-second");
    const visible = (text: string) => page.getByText(text).filter({ visible: true }).first();
    await visible(history("n-second")).waitFor();
    await until("the stored shell", () => page.evaluate(async () => (await caches.match("/")) !== undefined));
    unreachable = true;
    for (const line of lines) line.destroy();
    await context.setOffline(true);
    await page.waitForFunction(() => !navigator.onLine);
    await pause(1500);
    const texts = ["first offline", "second offline", "third offline"];
    for (const text of texts) {
      await type(page, phone, text);
      if (phone) {
        await page.getByRole("button", { name: /^(send|choose delivery|enqueue message)$/i }).first().click();
        await pause(1100);
        const next = page.locator("[data-delivery-command=next]").filter({ visible: true }).first();
        if (await next.isVisible()) await next.click();
      } else await send(page, phone, 5000);
      await until("composer cleared", async () => !(await read(page, phone))?.includes(text));
      await visible(text).waitFor();
    }
    await context.setOffline(false);
    await page.reload({ waitUntil: "commit" });
    for (const text of texts) await visible(text).waitFor();
    await context.setOffline(true);
    commands = [];
    commandFailure = "refused";
    unreachable = false;
    await context.setOffline(false);
    await visible("command not sent").waitFor({ timeout: 60000 });
    await visible("Waiting for an earlier message").waitFor();
    assert.deepEqual(prompts().map(row => row["text"]), ["first offline"]);
    commandFailure = undefined;
    await visible("command not sent").locator("..").getByRole("button", { name: /^Retry send/i }).filter({ visible: true }).first().click();
    await until("one explicit retry", () => prompts().length === 2);
    assert.deepEqual(prompts()[1], prompts()[0]);
  },
  async offline(context, url, phone) {
    const page = await opened(context, url, phone);
    running = "n-second";
    await page.goto(url + "?session=n-second");
    await page.getByText(history("n-second")).filter({ visible: true }).first().waitFor();
    await type(page, phone, "half a thought");
    await page.getByLabel("Running…").filter({ visible: true }).first().waitFor();
    await until("the row stored as running", () => storedRow(page, "n-second", "busy"));
    await until("the stored shell", () => page.evaluate(async () => (await caches.match("/")) !== undefined));
    unreachable = true;
    for (const line of lines) line.destroy();
    // WebKit can hold "load" back for an open request. The app must be there anyway.
    await page.reload({ waitUntil: "commit" });
    await page.getByText(/Can't reach Matrix|Connecting|Offline/i).filter({ visible: true }).first().waitFor();
    await page.getByText(history("n-second")).filter({ visible: true }).first().waitFor();
    assert.equal(await read(page, phone), "half a thought");
    // What ran is told as of the last contact, and its mark stands still.
    const mark = page.getByLabel("Running at the last contact").filter({ visible: true }).first();
    await mark.waitFor();
    assert.equal(await mark.evaluate((ring) => ring.getAnimations({ subtree: true }).length), 0);
    commands = [];
    unreachable = false;
    sessions.set("n-meanwhile", []);
    await page.evaluate(() => globalThis.dispatchEvent(new Event("online")));
    // WebKit can keep a cut line for a while before it opens a new one.
    await listed(page, "n-meanwhile", 60_000);
    if (phone) await page.getByRole("button", { name: /^Open sessions$/ }).click();
    await page.getByText("Title n-meanwhile").filter({ visible: true }).first().waitFor();
    assert.equal(await read(page, phone), "half a thought");
    assert.deepEqual(prompts(), [], "sent by itself");
  },
  // What was read before the newest part stays readable without a line, and a
  // conversation that changed while the app was closed is kept without being opened.
  async offlineRead(context, url, phone) {
    const page = await opened(context, url, phone);
    await until("the copy of a session nobody opened", () => stored(page, "n-third", history("n-third")));
    replies.set("n-second", Array.from({ length: 300 }, (_, n) => `Line ${String(n)}.`));
    await page.goto(url + "?session=n-second");
    await page.getByText("Line 299.").filter({ visible: true }).first().waitFor();
    await back(page, "Line 5.");
    await until("the part that was read", () => stored(page, "n-second", "Line 5."));
    await page.goto("about:blank");
    replies.set("n-third", ["Told while away"]);
    await page.goto(url + "?session=n-first");
    await until("the new part of the other session", () => stored(page, "n-third", "Told while away"));
    await page.goto("about:blank");
    unreachable = true;
    for (const line of lines) line.destroy();
    await page.goto(url + "?session=n-second", { waitUntil: "commit" });
    await page.getByText("Line 299.").filter({ visible: true }).first().waitFor();
    await back(page, "Line 5.");
    await page.goto(url + "?session=n-third", { waitUntil: "commit" });
    await page.getByText("Told while away").filter({ visible: true }).first().waitFor();
    // The line returns and breaks off three times while the rest arrives.
    replies.set("n-third", ["Told while away", ...Array.from({ length: 300 }, (_, n) => `Line ${String(n)}.`)]);
    unreachable = false;
    await page.evaluate(() => globalThis.dispatchEvent(new Event("online")));
    for (let cut = 0; cut < 3; cut++) {
      const asked = requests.length;
      await until("a request of the catch-up", () => requests.slice(asked).some((path) => path.startsWith("/v1/")), 60_000);
      for (const line of lines) line.destroy();
    }
    await page.getByText("Line 299.").filter({ visible: true }).first().waitFor({ timeout: 60_000 });
    await back(page, "Line 150.");
    const shown = (await page.getByText(/^Line \d+\.$/).allInnerTexts()).map((text) => Number(/\d+/.exec(text)?.[0])).sort((a, b) => a - b);
    assert.deepEqual(shown, shown.map((_, at) => (shown[0] ?? 0) + at), "a hole or a repeat");
  },
  // A long tail comes at once after an absence. The rows that left the screen
  // must come back while the hand keeps scrolling, without a rest.
  async scrollWithoutRest(context, url, phone) {
    const page = await opened(context, url, phone);
    replies.set("n-third", ["Told while away"]);
    await page.goto(url + "?session=n-third");
    await page.getByText("Told while away").filter({ visible: true }).first().waitFor();
    unreachable = true;
    for (const line of lines) line.destroy();
    await pause(3000);
    replies.set("n-third", ["Told while away", ...Array.from({ length: 300 }, (_, n) => `Line ${String(n)}.`)]);
    unreachable = false;
    beat(10_000);
    await page.evaluate(() => globalThis.dispatchEvent(new Event("online")));
    for (let cut = 0; cut < 3; cut++) {
      const asked = requests.length;
      await until("a request of the catch-up", () => requests.slice(asked).some((path) => path.startsWith("/v1/")), 60_000);
      for (const line of lines) line.destroy();
    }
    await page.getByText("Line 299.").filter({ visible: true }).first().waitFor({ timeout: 60_000 });
    await back(page, "Line 150.", 20_000);
  },
  // The first list of an empty device comes late. The page says so and stays:
  // what has come already would be lost with a new start.
  async firstListLate(context, url, phone) {
    start([]);
    const page = context.pages()[0] ?? await context.newPage();
    let starts = 0;
    page.on("domcontentloaded", () => starts++);
    hanging = "all but the sign-in";
    await page.goto(url, { waitUntil: "commit" });
    const visible = (text: RegExp) => page.getByText(text).filter({ visible: true }).first();
    const button = page.getByRole("button", { name: "Reload", exact: true }).filter({ visible: true });
    await visible(/The connection is slow/).waitFor({ timeout: 20_000 });
    assert.equal(await button.count(), 0);
    await visible(/Nothing more has come for 25 seconds/).waitFor({ timeout: 30_000 });
    assert(await button.count() > 0);
    hanging = false;
    slow = () => 6000;
    // It answers now, only late. The offer goes and nobody has to press.
    await visible(/^History of /).waitFor({ timeout: 60_000 });
    await editorOf(page, phone).waitFor();
    assert.equal(await button.count(), 0);
    assert.equal(starts, 1);
  },
  // Every start meets another ledger. The page follows twice and then stays.
  async startsHeld(context, url, phone) {
    const page = await opened(context, url, phone, ["holdMarks", "info"]);
    const id = "n-second";
    replies.set(id, Array.from({ length: 300 }, (_, n) => `Line ${String(n)}.`));
    beat(10_000);
    await page.goto(url + "?session=" + id);
    const newest = page.getByText("Line 299.").filter({ visible: true }).first();
    let starts = 0;
    page.on("domcontentloaded", () => starts++);
    for (const [n, mark] of ["b", "c", "d"].entries()) {
      await newest.waitFor();
      await pause(2000);
      ledgerMark = mark.repeat(24);
      for (const line of lines) line.destroy();
      if (n < 2) await until("start " + String(n + 1), () => starts === n + 1);
    }
    await page.waitForFunction(() => Reflect.get(globalThis, "matrixStartsHeld") === true);
    await pause(90_000);
    assert.equal(starts, 2);
    assert(await newest.isVisible());
    await back(page, "Line 150.", 20_000);
    if (phone) await page.getByRole("button", { name: "Reload to try again" }).click();
    ledgerMark = "e".repeat(24);
    await page.getByRole("button", { name: "Reload", exact: true }).filter({ visible: true }).first().click();
    await until("the start by hand", () => starts === 3);
    await newest.waitFor();
    assert.equal(await page.evaluate(() => Reflect.get(globalThis, "matrixStartsHeld")), undefined);
  },
  // A device without room gives up old copies. What is open and typed stays.
  async offlineFull(context, url, phone) {
    const page = await opened(context, url, phone);
    for (const id of ["n-fourth", "n-fifth", "n-sixth"]) sessions.set(id, []);
    await page.reload();
    await until("the copies", async () => (await heldTails(page)).length === 6);
    await type(page, phone, "still here");
    await page.addInitScript(() => {
      // As on a full device: nothing more is written, and deleting still works.
      IDBObjectStore.prototype.put = () => { throw new DOMException("full", "QuotaExceededError"); };
    });
    replies.set("n-first", Array.from({ length: 120 }, (_, n) => `Line ${String(n)}. ` + "long ".repeat(200)));
    await page.reload();
    await page.getByText("Line 119.").filter({ visible: true }).first().waitFor();
    await until("room", async () => (await heldTails(page)).length <= 3);
    assert.equal(await read(page, phone), "still here");
  },
  // The local 24-hour cache deadline can pass while the service sign-in
  // is still valid. The saved conversation must open before either GET wins.
  async rvReloads(context, url, phone) {
    const page = await rvCached(context, url, phone);
    await type(page, phone, "through reloads");
    try {
      await sendNext(page, phone);
      await waitForPendingPrompt(page, "n-second", "through reloads");
      await until("empty editor after pending commit", () => editorOf(page, phone).evaluate(el => {
        if (el instanceof HTMLTextAreaElement) return el.value === "";
        // CodeMirror renders its placeholder inside the contenteditable.
        const copy = el.cloneNode(true) as HTMLElement;
        copy.querySelector(".cm-placeholder")?.remove();
        return copy.textContent === "";
      }), 5000);
      console.log("rv committed before reload", await pendingPrompts(page), "editor empty");
    } catch (error) {
      console.error("rv Send failed before reload", error, {
        editor: await read(page, phone), pending: await pendingPrompts(page),
        control: await sendControl(page, phone).evaluate(el => el.outerHTML),
      });
      throw error;
    }
    await page.getByText("through reloads", { exact: true }).filter({ visible: true }).first().waitFor();
    for (const wait of [300, 3300, 1500]) {
      await page.reload({ waitUntil: "commit" });
      await page.getByText("through reloads", { exact: true }).filter({ visible: true }).first().waitFor({ timeout: 6000 });
      await pause(wait);
    }
    assert.deepEqual(prompts(), []);
    const pending = await pendingPrompts(page);
    assert.deepEqual(pending.map(row => row.text), ["through reloads"]);
    offers.add("delayedAcceptance");
    offers.delete("stallIdentity");
    await page.reload({ waitUntil: "commit" });
    // A POST alone is not a receipt. Reload after acceptance and the
    // originating queue's durable acknowledgement, even on a slow line.
    await until("acknowledged", async () => sessions.get("n-second")?.length === 1 &&
      (await pendingPrompts(page)).length === 0, 25000);
    assert.deepEqual(sessions.get("n-second"), pending);
    assert.equal(prompts().length, 1);
    await page.reload({ waitUntil: "commit" });
    await page.waitForFunction(() => Reflect.get(window, "matrixNewAccess") === "ready");
    await pause(4000);
    assert.equal(prompts().length, 1);
    assert.deepEqual(sessions.get("n-second"), pending);
  },
  async lateFrozen(context, url, phone) {
    const page = await opened(context, url, phone, ["holdMarks"]);
    const other = await context.newPage();
    await other.goto(url + "?session=n-second");
    await other.waitForFunction(() => Reflect.get(globalThis,"matrixNewAccess")==="ready");
    await other.evaluate(() => new Promise<void>(resolve => {
      void navigator.locks.request("frozen", () => new Promise<void>(() => resolve()));
    }));
    await page.bringToFront();
    const hex=createHash("sha256").update("matrix.gui.off:fixture").digest("hex");
    await page.evaluate(async owner=>{
      const db=await new Promise<IDBDatabase>((resolve,reject)=>{
        const open=indexedDB.open("matrix-delivery");
        open.onsuccess=()=>resolve(open.result);
        open.onerror=()=>reject(open.error);
      });
      const session="n-second",mark="a".repeat(24);
      await new Promise<void>((resolve,reject)=>{
        const tx=db.transaction("waiting","readwrite");
        tx.oncomplete=()=>resolve();
        tx.onabort=()=>reject(tx.error);
        tx.objectStore("waiting").add({id:"frozen",method:"POST",path:"/v1/commands",
          headers:[["content-type","application/json"]],owner,mark,
          lane:JSON.stringify([owner,mark,session]),
          body:JSON.stringify({session,operation:"earlier",tag:"prompt",text:"first"})});
      });
      db.close();
    },JSON.stringify(["local-"+hex,"dataset-"+hex]));
    commands=[];
    await page.goto(url+"?session=n-second");
    await page.getByText(history("n-second")).filter({visible:true}).first().waitFor();
    await type(page,phone,"second");
    await sendNext(page,phone);
    await until("both through the frozen lock",()=>prompts().length>=2,42000);
    await other.close();
    await pause(800);
    assert.deepEqual(prompts().map(q=>q["text"]),["first","second"]);
    assert.equal(prompts()[0]?.["operation"],"earlier");
  },
  async lateSignedOut(context, url, phone) {
    const page = await opened(context,url,phone,["holdMarks"]);
    await page.goto(url+"?session=n-second");
    await page.getByText(history("n-second")).filter({visible:true}).first().waitFor();
    await page.waitForFunction(()=>Reflect.get(globalThis,"matrixNewAccess")==="ready");
    commands=[];
    await type(page,phone,"just sent");
    let press=page.getByRole("button",{name:phone?/^send$/i:/Choose delivery mode/}).first();
    if (!phone) {
      await press.click();
      press=page.locator("[role=menuitem][data-delivery-command=next]");
      await press.waitFor();
    }
    let loads=0;
    page.on("domcontentloaded",()=>loads++);
    await press.evaluate(el=>{
      const stored=Reflect.get(globalThis,"matrixStored") as () => boolean;
      const until=performance.now()+1800;
      Object.assign(globalThis,{matrixStored:()=>stored() && performance.now()>=until});
      (el as HTMLElement).click();
      setTimeout(()=>{
        localStorage.removeItem("cowboy:auth-status-cache");
        dispatchEvent(new StorageEvent("storage",{key:"cowboy:auth-status-cache",newValue:null,storageArea:localStorage}));
      },5);
    });
    await pause(850);
    assert.equal(loads,0);
    assert.equal(await page.getByText(history("n-second")).filter({visible:true}).count(),0);
    await until("restart",()=>loads>0);
    await until("sent after identity check",()=>prompts().length>0);
    await editorOf(page,phone).waitFor();
    await pause(800);
    assert.equal(prompts().length,1);
    assert(!String(await read(page,phone)).includes("just sent"));
  },
  async lateLedgerFile(context,url,phone) {
    const page=await opened(context,url,phone,["holdMarks","uploads"]);
    await page.goto(url+"?session=n-second");
    await page.getByText(history("n-second")).filter({visible:true}).first().waitFor();
    await type(page,phone,"file draft");
    await addFile(page);
    const file=page.getByRole("button",{name:"remove sample.txt"}).first();
    await file.waitFor();
    let loads=0;
    page.on("domcontentloaded",()=>loads++);
    await page.evaluate(()=>{
      const stored=Reflect.get(globalThis,"matrixStored") as ()=>boolean;
      Object.assign(globalThis,{matrixStored:()=>stored() && Reflect.get(globalThis,"fileFinished")===true});
    });
    await restoreWhileOpen(page);
    await pause(5600);
    assert.equal(loads,0);
    await page.evaluate(()=>{Object.assign(globalThis,{fileFinished:true});});
    await until("reload after storage",()=>loads===1);
    await file.waitFor({timeout:12000});
    await until("restored file draft", async () => (await originalText(page,phone)).includes("file draft"));
    assert.deepEqual(prompts(),[]);
  },
  async recoverPaidSend(context, url) {
    await paidChoice(context, url, true);
  },
  async recoverPaidDraft(context, url) {
    await paidChoice(context, url, false);
  },
  async recoverMissing(context, url) {
    const page = await openWorkSession(context, url, ["pi", "missingFixture"]);
    const button = page.getByRole("button", { name: "End anyway", exact: true });
    page.once("dialog", dialog => void dialog.dismiss());
    await button.click();
    const ends = () => commands.filter(c => c["tag"] === "end_anyway");
    assert.equal(ends().length, 0);
    page.once("dialog", dialog => void dialog.accept());
    await button.click();
    await button.waitFor({ state: "detached" });
    assert.deepEqual(ends().map(c => [c["session"], c["end_id"]]), [["n-second", "end:n-second:3"]]);
  },
  async lateApproval(context,url,phone) {
    const page=await opened(context,url,phone,["holdMarks"]);
    asks=new Questions(phone ? freeText : starts.slice(2,3));
    sessions.set(asking,[]);
    await page.goto(url+"?session="+asking);
    if (!phone) {
      const course=page.getByRole("button",{name:/Change course/i}).first();
      await course.waitFor();
      // Let the card's initial accidental-click guard expire.
      await course.evaluate(() => new Promise<number>(resolve => requestAnimationFrame(resolve)));
      await pause(900);
      await course.click();
    }
    const editor=page.locator("[data-approval-session] textarea").filter({visible:true}).first();
    await editor.fill("a correction before the reload",{timeout:8000});
    await restoreWhileOpen(page);
    const copy=page.getByRole("textbox",{name:"Recovered approval text"});
    await copy.waitFor({timeout:12000});
    assert.equal(await copy.isEditable(), false);
    assert.equal(await copy.inputValue(),"a correction before the reload");
    assert.equal(asks.taken.length,0);
    await page.getByRole("button",{name:"Dismiss recovered text"}).click();
    await page.reload();
    await page.locator("[data-approval-session]").filter({visible:true}).first().waitFor();
    assert.equal(await copy.count(),0);
    assert.equal(asks.taken.length,0);
  },
  async rvReadyTabOut(context, url, phone) {
    // Two ready tabs. One signs out while the other has just typed.
    const page = await opened(context, url, phone, ["holdMarks", "uploads"]);
    const other = await context.newPage();
    await other.goto(url + "?session=n-second");
    await other.getByText(history("n-second")).filter({ visible: true }).first().waitFor();
    await other.waitForFunction(() => Reflect.get(globalThis, "matrixNewAccess") === "ready");
    commands = [];
    await other.bringToFront();
    await type(other, phone, "just typed");
    assert.equal(await page.evaluate(async () => (await fetch("/api/auth/logout", { method: "POST", body: "{}" })).ok), true);
    await other.locator("a[href='/auth/sign-in']").filter({ visible: true }).last().waitFor({ timeout: 15000 });
    assert.equal(await other.getByText(/History of|Title n-|just typed/).filter({ visible: true }).count(), 0);
    signedIn = true;
    await other.goto(url + "?session=n-second");
    await until("typed text", async () => /just typed/.test(String(await read(other, phone).catch(() => ""))));
    assert.deepEqual(prompts(), []);
  },
  async rvLateIdentity(context, url, phone) {
    // A second tab's sign-out normally reloads the document and hides
    // this race. Sign out here before the page navigates instead.
    const page = await opened(context, url, phone, ["holdMarks"]);
    offers.add("stallNext");
    requests = [];
    const refresh = page.evaluate(async () => {
      // Age the cached project list so that opening Create checks identity.
      const now = Date.now;
      Date.now = () => now() + 31_000;
      try {
        return (await fetch("/api/agents")).ok;
      } finally {
        Date.now = now;
      }
    });
    try {
      await until("pending identity", () => requests.includes("/v1/me"));
      assert.equal(await page.evaluate(async () =>
        (await fetch("/api/auth/logout", { method: "POST", body: "{}" })).ok), true);
      assert.equal(await page.evaluate(() => Reflect.get(globalThis, "matrixNewAccess")), "signed-out");
    } finally {
      offers.delete("stallNext");
    }
    assert.equal(await refresh, false);
    assert.equal(await page.evaluate(() => Reflect.get(globalThis, "matrixNewAccess")), "signed-out");
    assert.deepEqual(prompts(), []);
  },
  async startSlow(context, url, phone) {
    const page = await opened(context, url, phone, ["holdMarks"]);
    await page.goto(url + "?session=n-second");
    const tail = page.getByText(history("n-second")).filter({ visible: true }).first();
    await tail.waitFor();
    await type(page, phone, "write while waiting");
    await until("draft saved", () => page.evaluate(() =>
      localStorage.getItem("matrix:composer-draft:n-second")?.includes("write while waiting") === true));
    await page.addInitScript(() => {
      const key = "cowboy:auth-status-cache";
      const cached = JSON.parse(localStorage.getItem(key) ?? "null");
      if (cached) localStorage.setItem(key, JSON.stringify({ ...cached, expiresAt: Date.now() - 1 }));
    });
    commands = [];
    requests.length = 0;
    offers.add("stallFirst");
    offers.add("stallNext");
    await page.reload({ waitUntil: "commit" });
    await until("first identity read", () => requests.includes("/v1/me"));
    await tail.waitFor({ timeout: 2600 });
    assert.equal(requests.filter(path => path === "/v1/me").length, 1);
    await until("restored editor", async () => (await read(page, phone)) === "write while waiting");
    await sendNext(page, phone);
    await until("text kept", async () => !(await read(page, phone))?.includes("write while waiting"), 4000);
    await until("parallel identity read", () => requests.filter(path => path === "/v1/me").length === 2, 4300);
    assert.deepEqual(prompts(), []);
    offers.delete("stallNext");
    try {
      await until("same person and ledger", () => prompts().length === 1, 15000);
    } catch (error) {
      console.log("startup requests", requests.filter(p => p.startsWith("/v1/")),
        commands.map(row => row["tag"]), await page.locator("body").innerText());
      throw error;
    }
    await pause(800);
    assert.deepEqual(prompts().map(p => [p["session"],p["text"]]), [["n-second","write while waiting"]]);
  },
  async startDead(context, url, phone) {
    const page = await opened(context, url, phone, ["holdMarks"]);
    await page.goto(url + "?session=n-second");
    const tail = page.getByText(history("n-second")).filter({ visible: true }).first();
    await tail.waitFor();
    await until("stored shell", () => page.evaluate(async () => !!await caches.match("/")));
    // The page writes the history down a moment after it shows it.
    await until("stored history", () => stored(page, "n-second", history("n-second")));
    await page.addInitScript(() => {
      const key = "cowboy:auth-status-cache";
      const cached = JSON.parse(localStorage.getItem(key) ?? "null");
      if (cached) {
        cached.expiresAt = cached.me.primary_reauth_due_at_ms = Date.now() - 1;
        localStorage.setItem(key, JSON.stringify(cached));
      }
    });
    commands = [];
    unreachable = true;
    for (const line of lines) line.destroy();
    await page.reload({waitUntil:"commit"});
    await tail.waitFor({timeout:5000});
    const text = "offline after expiry";
    await type(page, phone, text);
    await page.evaluate(phone => {
      const selector = phone
        ? '[data-mobile-primary-composer] button:is([aria-label="send"],[aria-label="Choose delivery"],[aria-label="Enqueue message"])'
        : "[data-delivery-command=next]";
      document.addEventListener("click", event => {
        if (event.target instanceof Element && event.target.closest(selector))
          Reflect.set(window, "observedSend", true);
      }, true);
    }, phone);
    await sendNext(page, phone);
    assert.equal(await page.evaluate(() => Reflect.get(window, "observedSend")), true, "Send click missed");
    const held = page.getByText(text, {exact:true}).filter({visible:true}).first();
    await held.waitFor({timeout:5000});
    await waitForPendingPrompt(page, "n-second", text);
    await page.reload({waitUntil:"commit"});
    await held.waitFor({timeout:5000});
    await waitForPendingPrompt(page, "n-second", text);
    assert.deepEqual(prompts(), []);
    ledgerMark = "b".repeat(24);
    unreachable = false;
    await page.evaluate(() => dispatchEvent(new Event("online")));
    await page.getByRole("dialog").filter({hasText:"The service was restored"})
      .getByText("offline after expiry", {exact:true}).waitFor({timeout:18000});
    assert.deepEqual(prompts(), []);
  },
  async startOwner(context, url, phone) {
    const page = await opened(context, url, phone, ["holdMarks"]);
    await page.goto(url + "?session=n-second");
    await page.getByText(history("n-second")).first().waitFor();
    await type(page, phone, "private text");
    await until("draft saved", () => page.evaluate(() =>
      localStorage.getItem("matrix:composer-draft:n-second")?.includes("private text") === true));
    commands = [];
    offers.add("otherIdentity");
    await page.reload({ waitUntil: "commit" });
    await page.locator("a[href='/auth/sign-in']").filter({ visible: true }).last().waitFor({timeout:9000});
    assert.equal(await page.evaluate(() => localStorage.getItem("cowboy:auth-status-cache")), null);
    assert.equal(await page.getByText(/History of|private text/).filter({visible:true}).count(), 0);
    assert.deepEqual(prompts(), []);
  },
  async startDenied(context, url, phone) {
    const page = await opened(context, url, phone, ["holdMarks"]);
    await page.goto(url + "?session=n-second");
    await page.getByText(history("n-second")).first().waitFor();
    await type(page, phone, "private text");
    commands = [];
    signedIn = false;
    await page.reload({ waitUntil: "commit" });
    await page.locator("a[href='/auth/sign-in']").filter({ visible: true }).last().waitFor({timeout:8000});
    assert.equal(await page.evaluate(() => localStorage.getItem("cowboy:auth-status-cache")), null);
    assert.equal(await page.getByText(/History of|private text/).filter({visible:true}).count(), 0);
    await until("nothing of the service on the device", async () => (await heldContent(page)).length === 0);
    unreachable = true;
    for (const line of lines) line.destroy();
    await page.reload({waitUntil:"commit"});
    await page.getByText(/Can't reach Matrix/).waitFor({timeout:9000});
    assert.equal(await page.getByText(/History of|private text/).filter({visible:true}).count(), 0);
    assert.deepEqual(prompts(), []);
  },
  // Changes of the list made without a line wait through the daily sign-in.
  async signInWaiting(context, url, phone) {
    const page = await waitingChanges(context, url, phone);
    const wanted = phone ? ["file"] : ["file", "sort_rows", "sort_sessions"];
    const arrived = () => [...arranged.seen.values()].map((change) => String(change["tag"])).sort();
    const renames = () => commands.filter((row) => row["tag"] === "rename").map((row) => row["title"]);
    issuer = "approve";
    await page.locator("a[href='/auth/sign-in']").filter({ visible: true }).last().click();
    await page.getByRole("link", { name: "Continue" }).click();
    await until("the changes", () => renames().length > 0 && arrived().length >= wanted.length);
    // Until the answer is written down, a reload asks again under the same ID.
    await until("nothing that waits", async () => !(await stored(page, "service:", '"client"')));
    await page.reload();
    await editorOf(page, phone).waitFor();
    await page.waitForFunction(() => Reflect.get(globalThis, "matrixNewAccess") === "ready");
    // A later change arrives after everything that still waited.
    await clickRename((await rowMenu(page, phone, "n-second")).getByRole("menuitem", { name: /^Rename/ }));
    await renamed(page, "Away title", "Later title");
    assert.deepEqual(renames(), ["Away title", "Later title"]);
    assert.deepEqual(arrived(), wanted);
    assert.equal(arranged.places.get("n-second"), "work");
    assert.equal(arranges, wanted.length, "sent more than once");
    assert.deepEqual(prompts(), []);
  },
  // Somebody else signs in instead. Then they go nowhere, not even for the first.
  async signInWaitingOther(context, url, phone) {
    const page = await waitingChanges(context, url, phone);
    offers.add("otherIdentity");
    signedIn = true;
    await page.goto(url);
    await page.locator("a[href='/auth/sign-in']").filter({ visible: true }).last().waitFor({ timeout: 9000 });
    await until("nothing that waits", async () => !(await stored(page, "service:title", "Away title").catch(() => true))); // WebKit can refuse a read during a reload.
    offers.delete("otherIdentity");
    await page.goto(url + "?session=n-second");
    await page.getByText(history("n-second")).filter({ visible: true }).first().waitFor();
    await page.waitForFunction(() => Reflect.get(globalThis, "matrixNewAccess") === "ready");
    await clickRename((await rowMenu(page, phone, "n-second")).getByRole("menuitem", { name: /^Rename/ }));
    await renamed(page, "Title n-second", "Later title");
    assert.deepEqual(commands.filter((row) => row["tag"] === "rename").map((row) => row["title"]), ["Later title"]);
    assert.equal(arranges, 0);
  },
  async startOtherTab(context, url, phone) {
    const page = await opened(context, url, phone, ["holdMarks"]);
    const other = await context.newPage();
    await other.goto(url + "?session=n-second");
    await other.getByText(history("n-second")).first().waitFor();
    // The page writes the history down a moment after it shows it.
    await until("stored history", () => stored(other, "n-second", history("n-second")));
    commands = [];
    offers.add("stallFirst");
    offers.add("stallNext");
    await other.reload({waitUntil:"commit"});
    await other.getByText(history("n-second")).first().waitFor({timeout:4000});
    assert.equal(await page.evaluate(async () =>
      (await fetch("/api/auth/logout", {method:"POST", body:"{}"})).ok), true);
    offers.delete("stallNext");
    await other.locator("a[href='/auth/sign-in']").filter({visible:true}).last().waitFor({timeout:9000});
    assert.equal(await other.getByText(/History of/).filter({visible:true}).count(), 0);
    assert.deepEqual(prompts(), []);
  },
  // The device really knows nobody after a confirmed sign-out.
  async ended(context, url, phone) {
    const page = await opened(context, url, phone);
    await page.goto(url + "?session=n-second");
    await page.getByText(history("n-second")).filter({ visible: true }).first().waitFor();
    await until("the stored shell", () => page.evaluate(async () => (await caches.match("/")) !== undefined));
    assert.equal(await page.evaluate(async () =>
      (await fetch("/api/auth/logout", {method:"POST", body:"{}"})).ok), true);
    unreachable = true;
    for (const line of lines) line.destroy();
    await page.reload({ waitUntil: "commit" });
    await page.getByText(/Can't reach Matrix/).filter({ visible: true }).first().waitFor();
    assert.equal(await page.getByText(/^(History of|Title) /).filter({ visible: true }).count(), 0);
  },
  // The sign-in ends while a person types. It is renewed in the same window.
  async expired(context, url, phone) {
    const page = await opened(context, url, phone);
    await page.goto(url + "?session=n-second");
    await page.getByText(history("n-second")).filter({ visible: true }).first().waitFor();
    await type(page, phone, "half a thought");
    signedIn = false;
    issuer = "cancel";
    await page.evaluate(() => globalThis.dispatchEvent(new Event("online")));
    const signIn = page.locator("a[href='/auth/sign-in']").filter({ visible: true }).last();
    await signIn.click();
    await page.getByRole("link", { name: "Continue" }).click();
    await page.getByText("Sign-in was cancelled. Nothing changed.").waitFor();
    assert.equal(new URL(page.url()).search, "");
    if (results !== undefined)
      await page.screenshot({ path: join(results, `cancelled-${phone ? "phone" : "desktop"}.png`) });
    issuer = "approve";
    await signIn.click();
    await page.getByRole("link", { name: "Continue" }).click();
    await page.getByText(history("n-second")).filter({ visible: true }).first().waitFor();
    await until("text", async () => (await read(page, phone)) === "half a thought");
    assert.equal(context.pages().length, 1);
    assert.deepEqual(prompts(), []);
  },
  // A tapped notice opens the app after its sign-in ended. The sign-in returns to
  // the session of the notice, also after one that was cancelled.
  async notice(context, url, phone) {
    const page = await opened(context, url, phone);
    signedIn = false;
    issuer = "cancel";
    await page.evaluate(() => localStorage.removeItem("cowboy:auth-status-cache"));
    await page.goto(url + "?session=n-third#task=call-1");
    const signIn = page.locator("a[href='/auth/sign-in']").filter({ visible: true }).last();
    for (const answer of ["cancel", "approve"] as const) {
      issuer = answer;
      await signIn.click();
      await page.getByRole("link", { name: "Continue" }).click();
      if (answer === "cancel") await page.getByText("Sign-in was cancelled. Nothing changed.").waitFor();
    }
    await page.getByText(history("n-third")).filter({ visible: true }).first().waitFor();
    assert.deepEqual(prompts(), [], "sent by itself");
  },
  // A new installation on a thin line. The sign-in happens inside the app, and
  // the line is cut while the app loads: during its largest file, before it, and
  // before the very first files. It opens by itself and never calls that an error.
  thinPart: (...it) => install(...it, { file: /^\/assets\/app-.*js$/, times: 1, after: 2500 }),
  thinAway: (...it) => install(...it, { file: /^\/assets\/app-.*js$/, times: 3, after: 0 }),
  thinStart: (...it) => install(...it, { file: /^\/assets\/(main|adapter)-/, times: 2, after: 0 }, true),
  // The line goes for good while the app loads. The page says so and offers a
  // button, and the button opens the app once the line is back.
  async thinGone(context, url, phone) {
    start([]);
    rate = 150_000;
    const page = context.pages()[0] ?? (await context.newPage());
    await page.goto(url, { waitUntil: "commit" });
    await until("the large files", () => requests.some((path) => /^\/assets\/app-.*js$/.test(path)), 60_000);
    unreachable = true;
    for (const line of lines) line.destroy();
    const button = page.getByRole("button", { name: /^(Open again|Retry|Reload)/ }).filter({ visible: true }).first();
    await button.waitFor({ timeout: 60_000 });
    if (results !== undefined) await page.screenshot({ path: join(results, `gone-${phone ? "phone" : "desktop"}.png`) });
    assert(await button.isEnabled());
    unreachable = false;
    // A person presses again when the page offers it again.
    for (const end = time() + 120_000; !(await editorOf(page, phone).isVisible().catch(() => false)); await pause(500)) {
      assert(time() < end, "it never opened");
      if (await button.isVisible().catch(() => false)) await button.click({ timeout: 2000 }).catch(() => undefined);
    }
  },
  // The process of WebKit that carries files and messages ends, during a start
  // and later. The app opens, and still draws what a person does.
  async lostProcess(context, url, phone) {
    if (context.browser()?.browserType().name() === "chromium" || process.platform !== "linux") return;
    start([]);
    rate = 150_000;
    const page = context.pages()[0] ?? (await context.newPage());
    await page.goto(url, { waitUntil: "commit" });
    await until("the large files", () => requests.some((path) => /^\/assets\/app-.*js$/.test(path)), 60_000);
    await pause(1500);
    if (!(await endNetworkProcess())) return;
    await opens(page, phone);
    rate = undefined;
    await pause(3000);
    await endNetworkProcess();
    await type(page, phone, "still drawn");
    if (phone) await page.getByRole("button", { name: /^Open sessions$/ }).click();
    if (phone) await page.getByRole("button", { name: "Settings", exact: true }).last().click();
    if (phone) await page.locator("[data-mobile-settings-route=account]").waitFor();
    else await until("the typed text", async () => (await read(page, phone)) === "still drawn");
  },
  // Started without a network before the app was stored: the worker is there, the
  // page is not. An installed app has no other button than the one it shows.
  async bareStart(context, url, phone) {
    const page = await opened(context, url, phone);
    for (const press of [true, false]) {
      await until("the stored shell", () => page.evaluate(async () => (await caches.match("/")) !== undefined));
      await page.evaluate(async () => {
        for (const name of await caches.keys()) await (await caches.open(name)).delete("/");
      });
      unreachable = true;
      for (const line of lines) line.destroy();
      await page.reload({ waitUntil: "commit" });
      const button = page.getByRole("button", { name: "Try again" });
      await button.waitFor();
      if (results !== undefined) await page.screenshot({ path: join(results, `bare-${phone ? "phone" : "desktop"}.png`) });
      unreachable = false;
      if (press) await button.click();
      await editorOf(page, phone).waitFor();
    }
  },
  // A view that opens later asks for a file the service refuses for a while. It
  // comes by itself, without a red page and without a reload.
  async viewRefused(context, url, phone) {
    if (!phone) return;
    start([]);
    gap = { file: /\/ReviewApp-.*js$/, times: 7, how: "refused" };
    const page = context.pages()[0] ?? (await context.newPage());
    let loads = 0;
    page.on("domcontentloaded", () => loads++);
    await page.goto(url + "?session=n-second", { waitUntil: "commit" });
    const waiting = page.locator("[data-mobile-review-loading]");
    await waiting.waitFor({ state: "attached" });
    for (const end = time() + 90_000; await waiting.count() > 0; await pause(200)) {
      assert.equal(await page.getByText("Something went wrong").count(), 0, "a red page");
      assert(time() < end, "the view never came");
    }
    assert.equal(gap.times, 0, "the file was refused");
    assert.equal(await page.getByText("Something went wrong").count(), 0, "a red page");
    assert.equal(loads, 1, "no reload");
  },
  // The stylesheet of the reading font never comes. What is drawn meanwhile
  // still has its look: WebKit holds new rules back for a pending sheet.
  async textFont(context, url, _phone) {
    start([]);
    sessions.set("n-second", [spoken]);
    gap = { file: /\/wght-.*css$/, times: 1000, how: "later" };
    const page = context.pages()[0] ?? (await context.newPage());
    // The page only asks for it at its start when the font itself is stored.
    await page.addInitScript(() => {
      const match = CacheStorage.prototype.match;
      CacheStorage.prototype.match = function (request, options) {
        return /latin-wght-normal.*woff2$/.test(String(request)) ? Promise.resolve(new Response("")) : match.call(this, request, options);
      };
    });
    await page.goto(url + "?session=n-second", { waitUntil: "commit" });
    const pending = () => page.evaluate(() =>
      [...document.querySelectorAll<HTMLLinkElement>("link[rel=stylesheet][href*='/wght-']")].some((link) => link.sheet === null));
    await until("a pending stylesheet", () => pending().catch(() => false), 60_000);
    await page.evaluate(() => {
      document.head.append(Object.assign(document.createElement("style"), { textContent: ".late-rule { border-radius: 19px }" }));
      document.body.appendChild(Object.assign(document.createElement("i"), { className: "late-rule" }));
    });
    await pause(500);
    const radius = await page.evaluate(() => getComputedStyle(document.querySelector(".late-rule") ?? document.body).borderTopLeftRadius);
    assert.equal(radius, "19px");
    await readingDelay(page, 60_000);
    assert(await pending(), "the stylesheet came");
  },
  // The files that draw Markdown are late. The conversation keeps its bubbles,
  // wraps and has the reading font from its first moment, and the files are
  // asked for again without a reload.
  textLate: (...it) => reads(...it, undefined),
  textStyle: (...it) => reads(...it, { file: /MarkdownImpl-.*css$/, times: 1, how: "silent" }),
  textSilent: (...it) => reads(...it, { file: /MarkdownImpl-.*js$/, times: 1, how: "silent" }),
  textRefused: (...it) => reads(...it, { file: /\/markdown-/, times: 7, how: "refused" }),
  // The first opening after an update has the files already.
  async textUpdate(context, url, phone) {
    if (before === undefined) return;
    const page = await old(context, url, phone);
    sessions.set("n-second", [spoken]);
    rate = 100_000;
    renew();
    const build = await version();
    await until("the new page is stored", () => page.evaluate(async (build) => {
      // The worker of the release before stores it under its own name.
      for (const name of await caches.keys())
        if (name.endsWith("-shell") && (await (await (await caches.open(name)).match("/"))?.text())?.includes(build)) return true;
      return false;
    }, build).catch(() => false), 120_000);
    gap = { file: /^\/assets\//, times: 1000, how: "silent" };
    await page.goto(url + "?session=n-second", { waitUntil: "commit" });
    assert(await readingDelay(page, 20_000) < 3000, "plain text for too long");
    assert(await runs(page, newest));
  },
  // A picture of the last screen is not taken from a conversation without its look.
  async textPicture(context, url, phone) {
    // The editor of a desktop has the focus, and no picture is taken then.
    if (!phone) return;
    start([]);
    sessions.set("n-second", [spoken]);
    gap = { file: /\/(MarkdownImpl|markdown)-.*js$/, times: 1000, how: "silent" };
    const page = context.pages()[0] ?? (await context.newPage());
    const picture = () => page.evaluate(async () =>
      (await (await caches.open("cowboy-boot-snapshot-v1")).match("/__boot/snapshot.json"))?.text());
    await page.goto(url + "?session=n-second", { waitUntil: "commit" });
    await page.locator("[data-markdown-fallback]", { hasText: "Reply with" }).first().waitFor();
    await pause(9000);
    assert.doesNotMatch(String(await picture()), /data-markdown-fallback/, "a picture of plain text");
    gap = undefined;
    await until("a picture of the conversation", async () => (await picture())?.includes("Reply with one short") === true, 90_000);
    assert.doesNotMatch(String(await picture()), /data-markdown-fallback/);
  },
  // A stored app keeps its text over a new release, reloads and cuts.
  async thinUpdate(context, url, phone) {
    if (before === undefined) return;
    const page = await old(context, url, phone);
    await type(page, phone, "kept");
    await pause(700);
    rate = 150_000;
    renew();
    for (let load = 0; load < 4; load++) {
      await pause(4000);
      await away(1500);
      await page.reload({ waitUntil: "commit" });
    }
    await opens(page, phone);
    assert.equal(await read(page, phone), "kept");
    assert.deepEqual(prompts(), [], "sent by itself");
  },
  // The first load ends before the live list arrives, so the cached list never
  // learns of the session. This is the ordinary reload.
  async reload(context, url, phone) {
    const page = await opened(context, url, phone);
    const id = "n-elsewhere";
    sessions.set(id, []);
    listGate = Promise.withResolvers<void>();
    await page.goto(url + "?session=" + id);
    await editorOf(page, phone).waitFor();
    await pause(500);
    commands = [];
    await page.reload();
    await settle(page, phone, id);
  },
  // The list takes longer than the GUI allows a quiet line.
  async silent(context, url, phone) {
    const page = await opened(context, url, phone);
    const id = "n-elsewhere";
    sessions.set(id, []);
    listGate = Promise.withResolvers<void>();
    held = 9000;
    commands = [];
    await page.goto(url + "?session=" + id);
    await editorOf(page, phone).waitFor();
    await pause(7000);
    void pause(3000).then(() => {
      held = 0;
    });
    await settle(page, phone, id);
  },
  // The whole start takes longer than any single limit, and still ends connected.
  async slow(context, url, phone) {
    await line(context, url, phone, () => 1500, false);
  },
  async slower(context, url, phone) {
    await line(context, url, phone, () => 3000);
  },
  // A long round trip, and every third answer takes four seconds.
  async uneven(context, url, phone) {
    let answers = 0;
    await line(context, url, phone, () => (++answers % 3 === 0 ? 4000 : 300));
  },
  async reconnectReload(context, url, phone) {
    const page = await opened(context, url, phone);
    const id = "n-second";
    await page.goto(url + "?session=" + id);
    await destination(page, phone, id);
    unreachable = true;
    for (const line of lines) line.destroy();
    await context.setOffline(true);
    await page.waitForFunction(() => !navigator.onLine);
    await pause(1500);
    const text = "sent while reconnecting";
    await type(page, phone, text);
    await send(page, phone, 5000);
    await until("saved in outbox", async () => !(await read(page, phone))?.includes(text));
    await page.getByText(text).filter({ visible: true }).first().waitFor();
    commands = [];
    listGate = Promise.withResolvers<void>();
    unreachable = false;
    await context.setOffline(false);
    await until("reconnecting", () => commands.some(row => row["tag"] === "list"));
    // Stretch the observed beforeunload → pagehide interval. The arriving
    // list must not consume the first POST in the departing document.
    await page.evaluate(() => window.dispatchEvent(new Event("beforeunload")));
    listGate.resolve();
    listGate = undefined;
    await pause(300);
    assert.deepEqual(prompts(), [], "old page started the POST during reload");
    await page.reload();
    await destination(page, phone, id);
    await until("first delivery after reload", () => prompts().length > 0);
    await page.reload();
    await destination(page, phone, id);
    await page.getByText(text).filter({ visible: true }).first().waitFor();
    await pause(1500);
    assert.deepEqual(prompts().map(row => [row["session"], row["text"]]), [[id, text]]);
  },
  // A second tap can land between the two keyboard dismissals of the first
  // Send. Hold the next paint until the fresh tap, then run every callback.
  async typeAfterSend(context, url, phone) {
    const page = await opened(context, url, phone);
    const editor = editorOf(page, phone);
    lost = true;
    try {
      await type(page, phone, "first text");
      if (phone) await editor.evaluate(input => {
        const frame = window.requestAnimationFrame;
        input.addEventListener("blur", () => {
          const waiting: FrameRequestCallback[] = [];
          window.requestAnimationFrame = callback => waiting.push(callback);
          window.addEventListener("pointerup", () => {
            window.requestAnimationFrame = frame;
            for (const callback of waiting) frame.call(window, callback);
          }, { once: true, capture: true });
        }, { once: true });
      });
      await send(page, phone, 5000);
      await until("first prompt", () => prompts().length === 1);
      if (phone) {
        await until("keyboard dismissed", () => editor.evaluate(el => el !== document.activeElement));
        const box = await editor.boundingBox();
        assert(box);
        await page.mouse.click(box.x + box.width / 2, box.y + box.height / 2);
        await page.evaluate(() => new Promise<void>(resolve => requestAnimationFrame(() => resolve())));
        await page.keyboard.insertText("second text");
      } else await type(page, phone, "second text");
      assert.equal(await read(page, phone), "second text");
      await pause(500);
      assert.equal(await read(page, phone), "second text");
      await page.reload();
      await until("second text restored", async () => await read(page, phone) === "second text");
      assert.deepEqual(prompts().map(row => row["text"]), ["first text"]);
    } finally {
      lost = false;
    }
  },
  // The same tap before the first of the two: the field is empty already, and
  // the send still waits for its shortest time.
  async tapAfterSend(context, url, phone) {
    if (!phone) return;
    const page = await opened(context, url, phone);
    const editor = editorOf(page, phone);
    await type(page, phone, "first text");
    await editor.evaluate((input) => {
      const later = window.setTimeout;
      const waiting: { run: () => void; delay: number }[] = [];
      // A loss then names its writer.
      const wrote: string[] = [];
      Reflect.set(window, "wrote", wrote);
      for (const name of ["focusin", "focusout", "input", "pointerdown"])
        document.addEventListener(name, () => wrote.push(name + " " + (input as HTMLTextAreaElement).value), true);
      const blur = input.blur;
      input.blur = function () { wrote.push("blur by " + String(new Error().stack)); blur.call(this); };
      window.addEventListener("click", () => {
        Reflect.set(window, "setTimeout", (run: () => void, delay = 0) => { waiting.push({ run, delay }); return 0; });
      }, { once: true, capture: true });
      input.addEventListener("pointerup", () => {
        window.setTimeout = later;
        // A send lasts 90 ms at least. Its progress mark comes after 180 ms.
        for (const { run, delay } of waiting) if (delay <= 100) run(); else later(run, delay);
      }, { once: true });
    });
    await send(page, phone, 5000);
    await until("the field is empty", async () => await read(page, phone) === "");
    const box = await editor.boundingBox();
    assert(box);
    await page.mouse.click(box.x + box.width / 2, box.y + box.height / 2);
    // The end of the send needs some paints, as does a person before the first key.
    await page.evaluate(async () => {
      for (let paint = 0; paint < 30; paint++) await new Promise(requestAnimationFrame);
    });
    await page.keyboard.insertText("second text");
    assert.equal(await read(page, phone), "second text", String(await page.evaluate(() => JSON.stringify(Reflect.get(window, "wrote")))));
    assert.deepEqual(prompts().map(row => row["text"]), ["first text"]);
  },
  // A file is read while the person has gone on to another text field.
  async typeWhileFileReads(context, url, phone) {
    const page = await opened(context, url, phone);
    await page.evaluate(() => {
      const other = document.body.appendChild(document.createElement("input"));
      other.setAttribute("data-other-field", "");
      other.style.cssText = "position:fixed;top:40%;left:40%;z-index:99999";
      const read = FileReader.prototype.readAsDataURL;
      FileReader.prototype.readAsDataURL = function (file) {
        document.addEventListener("read-file", () => read.call(this, file), { once: true });
        document.body.setAttribute("data-reading", "");
      };
    });
    await page.locator("input[type=file]").first().setInputFiles({ name: "notes.bin", mimeType: "application/octet-stream", buffer: Buffer.from([1, 2, 3]) });
    await page.locator("body[data-reading]").waitFor();
    await page.locator("[data-other-field]").click();
    await page.keyboard.insertText("one ");
    await page.evaluate(() => document.dispatchEvent(new Event("read-file")));
    await page.getByText("notes.bin").filter({ visible: true }).first().waitFor();
    await page.evaluate(async () => {
      for (let paint = 0; paint < 5; paint++) await new Promise(requestAnimationFrame);
    });
    await page.keyboard.insertText("two");
    assert.equal(await page.locator("[data-other-field]").inputValue(), "one two");
  },
  earlyStay: (...it) => early(...it, "stay", false),
  earlyReload: (...it) => early(...it, "reload", false),
  earlyClose: (...it) => early(...it, "close", false),
  earlyCutStay: (...it) => early(...it, "stay", true),
  earlyCutReload: (...it) => early(...it, "reload", true),
  earlyCutClose: (...it) => early(...it, "close", true),
  commandBefore: (...args) => commandOutcome(...args, "before"),
  commandAfter: (...args) => commandOutcome(...args, "after"),
  commandRefused: (...args) => commandOutcome(...args, "refused"),
  // Without a live list the page says so and sends nothing. The text waits in
  // sight, and goes once when the service answers again.
  async unanswered(context, url, phone) {
    const page = await opened(context, url, phone, ["holdMarks"]);
    const text = "to a silent service";
    held = 60_000;
    commands = [];
    await page.goto(url + "?session=n-second");
    await type(page, phone, text);
    assert.equal(await read(page, phone), text);
    await send(page, phone, 5000);
    await until("in the outbox", async () => !(await read(page, phone))?.includes(text));
    const waits = page.getByText(text, { exact: true }).filter({ visible: true }).first();
    for (const end = time() + 25_000; time() < end; ) {
      await pause(1500);
      await page
        .getByText(/Connecting to Matrix|Reconnecting|Can't reach Matrix|Waiting for connection|Restoring (earlier|codex) conversation|Taking a while — retry/)
        .filter({ visible: true })
        .first()
        .waitFor();
      assert(await waits.isVisible(), "the waiting text is in sight");
      assert.deepEqual(prompts(), [], "sent without a live list");
    }
    assert(commands.filter(row => row["tag"] === "list").length > 1, "it asks for the list again");
    held = 0;
    await until("sent by itself", () => prompts().length > 0, 45_000);
    await waits.waitFor();
    await page.reload();
    await waits.waitFor();
    await pause(3000);
    assert.deepEqual(sessions.get("n-second"), [{ operation: prompts()[0]?.["operation"], text }]);
    assert.equal(new Set(prompts().map(row => row["operation"])).size, 1, "one number");
  },
  // A restarting service lets the edge answer for the list of offers. The line
  // is whole only with the list itself, at a load and at a reconnect.
  async offersLate(context, url, phone) {
    const page = await opened(context, url, phone, ["holdMarks", "uploads", "info"]);
    for (const [round, reload] of [true, false].entries()) {
      const text = `while it starts ${round}`;
      projectsBad = 1;
      commands = [];
      requests = [];
      if (reload) await page.goto(url + "?session=n-second");
      else for (const line of lines) line.destroy();
      await until("asked again", () => projectsBad > 2, 30_000);
      await type(page, phone, text);
      await send(page, phone, 5000);
      const waits = page.getByText(text, { exact: true }).filter({ visible: true }).first();
      await waits.waitFor();
      await pause(2000);
      assert.deepEqual(prompts(), [], "sent on half a line");
      const lined = requests.filter(path => path === "/v1/watch").length;
      projectsBad = 0;
      await until("sent by itself", () => prompts().length > 0, 30_000);
      assert.equal(requests.filter(path => path === "/v1/watch").length, lined, "the same line");
      await waits.waitFor();
      await page.waitForFunction(() => Reflect.get(globalThis, "matrixOffers")?.info === true);
      // What the list offers works at once, and a cut is repeated under its number.
      dropped = true;
      cuts.length = 0;
      await type(page, phone, `cut ${round}`);
      await addFile(page);
      await send(page, phone, 5000);
      await until("upload", () => requests.some(path => path.startsWith("/v1/uploads/")));
      await until("cut twice", () => cuts.length > 1, 30_000);
      dropped = false;
      await until("repeated", () => prompts().length > 1, 30_000);
      assert.equal(new Set([...cuts, prompts()[1]!].map(row => row["operation"])).size, 1);
      await pause(1500);
      assert.equal(prompts().length, 2);
    }
    assert.deepEqual(sessions.get("n-second")?.map(row => row["text"]).filter(text => /starts|cut/.test(String(text))).length, 4);
  },
  // An open page meets the release before the hold fields, after a way back.
  async wayBack(context, url, phone) {
    const page = await opened(context, url, phone, ["holdMarks"]);
    await page.goto(url + "?session=n-second");
    await destination(page, phone, "n-second");
    commands = [];
    cuts.length = 0;
    dropped = true;
    await type(page, phone, "before the way back");
    await send(page, phone, 5000);
    await until("on its way", () => cuts.length > 0);
    assert("pause_mark" in cuts[0]!, "this service takes the holds");
    offers.add("noHolds");
    dropped = false;
    for (const line of lines) line.destroy();
    await until("delivered", async () => (sessions.get("n-second") ?? []).length > 0, 45_000);
    await pause(1500);
    commands = [];
    await type(page, phone, "after the way back");
    await send(page, phone, 5000);
    await until("sent", () => prompts().length > 0);
    await pause(3000);
    assert.equal(prompts().length, 1, "sent once");
    assert(!("pause_mark" in prompts()[0]!) && !("own_holds" in prompts()[0]!));
    assert.deepEqual(sessions.get("n-second")?.map(row => [row["operation"], row["text"]]),
      [[cuts[0]!["operation"], "before the way back"], [prompts()[0]!["operation"], "after the way back"]]);
    // The new service again: the same page goes on with the marks.
    offers.delete("noHolds");
    for (const line of lines) line.destroy();
    await pause(3000);
    commands = [];
    await type(page, phone, "forward again");
    await send(page, phone, 5000);
    await until("sent again", () => prompts().length > 0);
    assert("pause_mark" in prompts()[0]!);
  },
  // Chosen at creation, changed for the next turn, and disabled on an older service.
  async access(context, url, phone) {
    let page = await opened(context, url, phone);
    await page.goto(url + "?session=n-second");
    await page.getByText(history("n-second")).first().waitFor();
    const createWithMode = () => page.evaluate(async () => {
      const response = await fetch("/api/sessions", { method: "POST", headers: {
        "content-type":"application/json","idempotency-key":crypto.randomUUID(),
      }, body: JSON.stringify({ provider:"codex", project:"demo", machine_id:"fixture",
        provider_account_id:"fixture", mode:"read-only" }) });
      return response.ok;
    });
    // The original Create dialog has no mode picker. Exercise its creation
    // route and then the original run configuration on the created session.
    await settings(page, phone);
    const off = await page.evaluate(async () => (await (await fetch("/api/sessions/n-second/bootstrap")).json()).messages);
    assert(off.some((m: Json) => m["type"] === "session_updated" && record(m["session"]) && !m["session"]["next_mode"]));
    assert.equal(await createWithMode(), false);
    assert(!commands.some(row => row["tag"] === "create"));
    page = await opened(context, url, phone, ["mode"]);
    const available = await page.evaluate(async () => (await (await fetch("/api/agents")).json()).agents[0].access_modes);
    assert.deepEqual(available.filter((option: Json) => option["default"]), [
      { value: "agent-full-access", name: "Full access", default: true },
    ]);
    assert(available.some((option: Json) => option["value"] === "read-only" && option["name"] === "Read-only"));
    commands = [];
    assert.equal(await createWithMode(), true);
    const create = commands.find((row) => row["tag"] === "create");
    assert.equal(create?.["mode"], "read-only");
    assert.equal(commands.filter(row => row["tag"] === "create").length, 1);
    await page.goto(url + "?session=" + String(create["session"]));
    await page.getByText(history(String(create["session"]))).filter({ visible: true }).first().waitFor();
    await settings(page, phone);
    const dialog = page.getByRole("dialog");
    const field = dialog.getByRole("combobox", { name: "Mode" });
    const current = await page.evaluate(async id => (await (await fetch("/api/sessions/" + id + "/bootstrap")).json()).messages, create["session"]);
    assert(current.some((m: Json) => m["type"] === "session_updated" && record(m["session"]) && m["session"]["next_mode_now"] === "agent-full-access"));
    if (phone) {
      assert.equal(await field.textContent(), "Read-only");
      await field.click();
      await page.getByRole("option", { name: "Auto review" }).click();
    } else {
      await dialog.locator("[data-config-option=mode]").getByText("Auto review").click();
      assert.equal(commands.filter((row) => row["tag"] === "set_option").length, 0, "staged until Apply");
      await dialog.getByRole("button", { name: /^Apply/ }).click();
      await page.getByRole("button", { name: /^Fork with changes/ }).waitFor();
      await page.getByRole("button", { name: /^Apply and rebuild/ }).click();
    }
    await until("set", () => commands.some((row) => row["tag"] === "set_option"));
    assert.deepEqual(
      commands.filter((row) => row["tag"] === "set_option").map((row) => [row["option"], row["value"]]),
      [["mode", "agent"]],
    );
    if (phone) await until("shown", async () => (await field.textContent()) === "Auto review");
    else await until("applied", async () => (await dialog.getByRole("button", { name: /^Apply/ }).count()) === 0);
  },
  async info(context, url, phone) {
    let page = await opened(context, url, phone);
    const info = () => page.evaluate(async () => {
      const r = await fetch("/api/sessions/n-second/info");
      return r.ok ? JSON.stringify(await r.json()) : null;
    });
    if (phone) await heldMenu((await rowMenu(page, phone, "n-second")).getByRole("menuitem", { name: /^Info/ }));
    assert.equal(await info(), null);
    assert(!commands.some(q => q["tag"] === "info"));
    page = await opened(context, url, phone, ["info"]);
    if (phone) {
      await (await rowMenu(page, phone, "n-second")).getByRole("menuitem", { name: /^Info/ }).click();
      for (const text of ["/tree/n-second", "/src/demo", "fixture"])
        await page.getByText(text, { exact: true }).filter({ visible: true }).first().waitFor();
    } else {
      await rowOf(page, "n-second").focus();
      await page.keyboard.press("g");
      await page.keyboard.press("h");
      const peek = page.locator("[data-sidebar-peek-card]:visible");
      await peek.waitFor();
      assert.match(await peek.innerText(), /fixture/i);
      assert.match(await peek.innerText(), /demo/);
      const data = await info();
      for (const text of ["/tree/n-second", "/src/demo", "fixture"]) assert(data?.includes(text));
    }
  },
  async hibernate(context, url, phone) {
    let page = await opened(context, url, phone);
    const item = async (id: string) =>
      (await rowMenu(page, phone, id)).getByRole("menuitem", { name: /^Hibernate/ });
    assert.equal(await (await item("n-second")).count(), 0);
    assert.equal(await page.evaluate(async () => (await fetch("/api/sessions/n-second/hibernate", { method: "POST" })).status), 409);
    assert(!commands.some(q => q["tag"] === "hibernate"));
    page = await opened(context, url, phone, ["hibernate"]);
    commands = [];
    if (phone) await (await item("n-second")).click();
    else {
      await rowMenu(page, phone, "n-second");
      await page.keyboard.press("h");
    }
    await page.getByText("Title n-second is hibernating; it resumes when you open it.").waitFor();
    assert.equal(commands.filter((one) => one["tag"] === "hibernate").length, 1);
    // A resting session has nothing to free, a working one waits for its turn.
    // The list follows by its own notice, a moment after the answer.
    const menu = page.getByRole("menu");
    await menu.waitFor({ state: "detached" });
    // A menu snapshots the row when it opens. The notice can precede
    // the worker exit, so inspect fresh menus without repeating Hibernate.
    await until("resting", async () => {
      const available = await (await item("n-second")).count();
      // A touch-opened menu need not own keyboard focus in WebKit.
      await menu.press("Escape");
      await menu.waitFor({ state: "detached" });
      return available === 0;
    });
    assert.equal(commands.filter(q => q["tag"] === "hibernate").length, 1);
    running = "n-third";
    for (const watcher of pages) watcher.write(JSON.stringify({ session: running }) + "\n");
    await rowOf(page, "n-third").locator("[data-session-activity=true]").first().waitFor();
    const busy = await item("n-third");
    await busy.waitFor();
    assert.equal(await busy.getAttribute("aria-disabled"), "true");
  },
  // It belongs to the session, so another device finds it muted as well.
  async mute(context, url, phone) {
    let page = await opened(context, url, phone);
    const item = async (name: RegExp) => (await rowMenu(page, phone, "n-second")).getByRole("menuitem", { name });
    await heldMenu(await item(/^Mute notifications/));
    assert(!commands.some(q => q["tag"] === "mute"));
    assert(!muted.has("n-second"));
    page = await opened(context, url, phone, ["mute"]);
    commands = [];
    if (phone) await (await item(/^Mute notifications/)).click();
    else {
      await rowMenu(page, phone, "n-second");
      await page.keyboard.press("n");
    }
    await until("muted", () => muted.has("n-second"));
    // A fresh device cannot use the first device's preference. Wait for
    // its live list before invoking the inverse command.
    await page.addInitScript(() => {
      localStorage.removeItem("matrix:system-notifications");
      localStorage.removeItem("cowboy:system-notifications");
    });
    await page.reload();
    await editorOf(page, phone).waitFor();
    await page.waitForFunction(() => Reflect.get(globalThis, "matrixNewAccess") === "ready" &&
      localStorage.getItem("matrix:system-notifications")?.includes('"n-second"'));
    await (await item(/^Unmute notifications/)).click();
    await until("unmuted", () => !muted.has("n-second"));
    // The reload can cut the first answer, which is then asked for again.
    const told = new Map(commands.filter((one) => one["tag"] === "mute").map((one) => [one["operation"], one["muted"]]));
    assert.deepEqual([...told.values()], [true, false]);
  },
  // Folders are made, filled and removed on one device and show on the others.
  async folders(context, url, phone) {
    const page = await opened(context, url, phone, ["folders", "trash", "folder_trash"]);
    const item = async (name: RegExp) => (await rowMenu(page, phone, "n-second")).getByRole("menuitem", { name });
    const folder = (name: string) =>
      page.locator("[data-desktop-item^='folder:']").filter({ hasText: name }).filter({ visible: true }).first();
    const drawer = async (): Promise<void> => {
      const button = page.getByRole("button", { name: /^Open sessions$/ });
      if (phone && (await button.isVisible())) await button.click();
    };
    const make = async (name: string): Promise<void> => {
      const form = await creation(page, phone);
      await form.getByRole("tab", { name: "Folder" }).click();
      await form.getByRole("textbox", { name: "Folder name" }).fill(name);
      await form.getByRole("button", { name: /^Create folder/ }).click();
      await until("folder " + name, () => arranged.folders.some((it) => it.name === name));
      await form.waitFor({ state: "hidden" });
    };
    // The answer is lost once: the page asks again and makes no second folder.
    arranged.lose = true;
    await make("Work");
    await until("quiet", () => arranged.seen.size === 1);
    const work = arranged.folders[0]?.id;
    assert.equal(arranged.folders.length, 1);
    await drawer();
    await folder("Work").waitFor();
    if (phone) {
      await (await item(/^Move to folder/)).click();
      await page.locator(`[data-folder-pick="${String(work)}"]`).click();
    } else {
      await fileInFirstFolder(page);
    }
    await until("filed", () => arranged.places.get("n-second") === work);
    await page.reload();
    await editorOf(page, phone).waitFor();
    await drawer();
    await folder("Work").waitFor();
    // Another device renames it. This page shows that without a reload.
    arranged.change("other", { tag: "rename", id: work, name: "Renamed" });
    for (const watcher of pages) watcher.write(JSON.stringify(later()) + "\n");
    await folder("Renamed").waitFor();
    const menu = async (name: string) => {
      await drawer();
      if (phone) await page.getByRole("button", { name: "folder actions " + name, exact: true }).click();
      else {
        await folder(name).focus();
        await page.keyboard.press("s");
      }
    };
    // A new session goes straight into it.
    await menu("Renamed");
    await page.getByText("New session here").click();
    const form = page.getByRole("dialog", { name: "Create" });
    await until("choices", () => form.getByRole("button", { name: START }).isEnabled());
    await form.getByText("Renamed").filter({ visible: true }).first().waitFor();
    commands = [];
    await form.getByRole("button", { name: START }).click();
    await until("filed at once", () => arranged.places.size === 2);
    const made = String(commands.find((one) => one["tag"] === "create")?.["session"]);
    assert.equal(arranged.places.get(made), work);
    await page.getByText(history(made)).filter({ visible: true }).first().waitFor();
    if (phone) await page.getByRole("button", { name: /^Open sessions$/ }).waitFor();
    // Move only the folder in one request. Refusal leaves the sheet open.
    const move = async () => {
      await drawer();
      if (phone) {
        await menu("Renamed");
        await page.getByRole("menuitem", { name: "Move to Trash" }).click();
      } else {
        await folder("Renamed").focus();
        await page.keyboard.press("x");
      }
      const sheet = page.getByRole("dialog").filter({ has: page.locator("[data-delete-folder-item]") });
      return sheet.getByRole("button", { name: /^Move folder only to Trash/ });
    };
    const confirm = await move();
    arranged.refuse = true;
    await confirm.click();
    await until("refusal", () => !arranged.refuse);
    await until("ready for explicit retry", () => confirm.isEnabled());
    assert.equal(arranged.folders[0]?.trashed_ms, undefined);
    assert.deepEqual([...arranged.places.values()], [work, work]);
    await confirm.click();
    await until("folder in Trash", () => arranged.folders[0]?.trashed_ms !== undefined);
    assert.deepEqual([...arranged.places.values()], [undefined, undefined]);
    assert.equal(trashed.size, 0);
    await drawer();
    await page.getByText("Title n-second").filter({ visible: true }).first().waitFor();
  },
  // The copy opens with the conversation of its source and runs nothing itself.
  async fork(context, url, phone) {
    let page = await opened(context, url, phone);
    const item = async () =>
      (await rowMenu(page, phone, "n-second")).getByRole("menuitem", { name: /^Replace or fork/ });
    await heldMenu(await item());
    assert(!commands.some(q => q["tag"] === "fork"));
    page = await opened(context, url, phone, ["fork", "info"]);
    if (phone) await (await item()).click();
    else {
      await rowMenu(page, phone, "n-second");
      await page.keyboard.press("f");
    }
    const editor = page.locator("[data-new-session-editor]");
    const button = (name: RegExp) => page.getByRole("dialog").getByRole("button", { name });
    await editor.waitFor();
    // The original editor has no joined controls. Even a stale client cannot
    // use this copy-only offer for a replacement or a changed configuration.
    const refused = await page.evaluate(async () => {
      const attempt = async (part: string, options: object) => (await fetch("/api/sessions/n-second/" + part, {
        method:"POST", headers:{"content-type":"application/json"},
        body: JSON.stringify({operation:crypto.randomUUID(), ...options}),
      })).ok;
      return [await attempt("continue-here", {}), await attempt("fork", {config:{model:"changed"}})];
    });
    assert.deepEqual(refused, [false, false]);
    assert(!commands.some(q => q["tag"] === "replace" || q["tag"] === "fork"));
    commands = [];
    loseFork = true;
    await button(/^Fork( to new session)?(?! with)/).last().click();
    const forks = () => commands.filter((one) => one["tag"] === "fork");
    await until("fork", () => copies.size === 1);
    const whole = [...copies.keys()][0] ?? "";
    const inherited = async (id: string, texts: readonly string[], not: readonly string[]) => {
      const lines = page.locator(`[data-inline-ancestor-transcript="${id}"]`).filter({ visible: true });
      for (const text of texts) await lines.getByText(text).first().waitFor();
      for (const text of not) assert.equal(await lines.getByText(text).count(), 0, text);
    };
    await inherited(whole, [history("n-second"), "Answer 1 of n-second", "Answer 2 of n-second"], []);
    assert.equal(forks().length, 1);
    assert.deepEqual(commands.filter(one => one["tag"] === "lookup" && one["session"] === whole),
      [{ tag: "lookup", session: whole, operation: forks()[0]?.["operation"] }]);
    assert.equal(forks()[0]?.["message"], undefined);
    assert.deepEqual(commands.filter((one) => ["prompt", "create"].includes(String(one["tag"]))), []);
    await page.reload();
    await editorOf(page, phone).waitFor();
    await inherited(whole, ["Answer 2 of n-second"], []);

    // From the first answer: at the message on a desktop, in the form on a phone.
    commands = [];
    if (phone) {
      await (await item()).click();
      await editor.locator("[data-fork-point-picker]").getByRole("combobox").click();
      await page.getByRole("option", { name: /Question 1/ }).click();
    } else {
      await rowOf(page, "n-second").click();
      const answer = page.locator("[data-message-copy-role=assistant]").filter({ hasText: "Answer 1 of n-second" }).last();
      await answer.click();
      await page.locator("[data-ui-context-dock-action=B]").filter({ visible: true }).waitFor();
      await page.keyboard.press("Shift+B");
    }
    await editor.getByText(/^Turn 2/).first().waitFor();
    await button(/^Fork( to new session)?(?! with)/).last().click();
    await until("fork of a turn", () => copies.size === 2);
    assert.equal(forks().length, 1);
    assert.equal(forks()[0]?.["message"], "m-1");
    const part = [...copies.keys()][1] ?? "";
    await inherited(part, [history("n-second"), "Answer 1 of n-second"], ["Question 2", "Answer 2 of n-second"]);
    if (!phone) {
      await page.locator(`[data-inline-agent-tab="session:${part}"][aria-selected=true]`).waitFor();
      await page.locator(`[data-cockpit-prompt-session="${part}"] [data-desktop-prompt-session="${part}"]`).first().waitFor();
    }
    await type(page, phone, "goes on");
    await send(page, phone, 5000);
    // The desktop shows a copy beside its source, so it asks which one is meant.
    if (!phone) await page.getByRole("button", { name: /^Send to Title n-second \(fork\)/ }).last().click();
    await until("prompt", () => prompts().length > 0);
    assert.deepEqual(prompts().map((one) => [one["session"], one["text"]]), [[part, "goes on"]]);
  },
  // The browser's own push service is replaced, the panel and its writes are real.
  async notices(context, url, phone) {
    const key = Buffer.from(pushKey, "base64url");
    await context.addInitScript((bytes: number[]) => {
      localStorage.setItem("matrix:system-notifications", JSON.stringify({
        schema: 2, enabled: true, categories: { input: true, completed: true, error: true },
      }));
      const it = {
        unsubscribe: async () => true,
        endpoint: "https://push.invalid/one",
        options: { applicationServerKey: new Uint8Array(bytes).buffer },
        toJSON: () => ({ endpoint: "https://push.invalid/one", keys: { auth: "a", p256dh: "b" } }),
      };
      // The simulated device already has permission for its active subscription.
      Reflect.set(globalThis, "Notification", class {
        static readonly permission = "granted";
      });
      Reflect.set(globalThis, "PushManager", class {});
      Object.defineProperty(ServiceWorkerRegistration.prototype, "pushManager", {
        get: () => ({ getSubscription: () => Promise.resolve(it) }),
      });
    }, [...key]);
    const panel = async (offered: readonly string[]): Promise<Page> => {
      const page = await opened(context, url, phone, offered);
      if (phone) await page.getByRole("button", { name: /^Open sessions$/ }).click();
      await (phone
        ? page.getByRole("button", { name: "Settings", exact: true }).last()
        : page.locator("[data-desktop-global-action=settings]")
      ).click();
      await page
        .locator(phone ? "[data-mobile-settings-route=notifications]" : "[data-settings-section='3']")
        .click();
      await page.getByRole("button", { name: "Remove browser subscription" }).waitFor();
      return page;
    };
    pushChoices = { input: true, error: true, completed: true };
    const page = await panel(["choices"]);
    const finished = page.getByRole("switch", { name: "Tasks finished" });
    assert.equal(await finished.isChecked(), true);
    await finished.click();
    await until("choice", () => pushChoices["completed"] === false);
    assert.deepEqual(pushChoices, { input: true, error: true, completed: false });
    pushRefuses = true;
    const failed = await page.evaluate(async () => (await fetch("/api/web-push/subscription", {
      method: "PUT", body: JSON.stringify({ endpoint: "https://push.invalid/one",
        preferences: { schema: 2, categories: { input: false, error: false, completed: false } } }),
    })).status);
    assert.equal(failed, 409);
    assert.equal(pushChoices["error"], true);
    const refused = await page.evaluate(async () => (await fetch("/api/web-push/subscription", {
      method: "DELETE", body: JSON.stringify({ endpoint: "https://push.invalid/another" }),
    })).status);
    assert.equal(refused, 409);
    assert(!devices.some((d) => d["tag"] === "remove"));
    await page.getByRole("button", { name: "Remove browser subscription" }).click();
    await until("removed", () => devices.some((d) => d["tag"] === "remove"));
    await page.getByRole("button", { name: "Remove browser subscription" }).waitFor({state:"detached"});
  },
  async rename(context, url, phone) {
    let page = await opened(context, url, phone);
    let menu = await rowMenu(page, phone, "n-second");
    await heldMenu(menu.getByRole("menuitem", { name: /^Rename/ }));
    assert(!commands.some(q => q["tag"] === "rename"));
    page = await opened(context, url, phone, ["rename"]);
    menu = await rowMenu(page, phone, "n-second");
    if (!phone) assert.equal(await menu.getAttribute("aria-label"), "Title n-second actions");
    commands = [];
    await clickRename(menu.getByRole("menuitem", { name: /^Rename/ }));
    await renamed(page, "Title n-second", "From the menu");
    if (phone) return;
    const row = rowOf(page, "n-second");
    await row.focus();
    await row.press("r");
    await renamed(page, "From the menu", "From a key");
    await row.click();
    await page.getByText(history("n-second")).filter({ visible: true }).first().waitFor();
    // The tab of the open session.
    await page.getByRole("tab").filter({ hasText: "From a key" }).click({ button: "right" });
    await clickRename(page.getByRole("menuitem", { name: /^Rename/ }));
    await renamed(page, "From a key", "From its tab");
  },
  // A file of the session by name. Whatever the Machine does, a prompt goes out.
  async mention(context, url, phone) {
    const page = context.pages()[0] ?? (await context.newPage());
    const id = "n-second";
    for (const enabled of [false, true]) {
      start(enabled ? ["files"] : []);
      await page.goto(url + "?session=" + id);
      await page.getByText(history(id)).filter({ visible: true }).first().waitFor();
      await fresh(page, phone, "see @ma");
      if (!enabled) {
        await pause(600);
        assert.deepEqual(searches, [], "asked an older service");
      }
    }
    await row(page, "main.rs").click();
    await said(page, phone, "see @src/main.rs");
    assert.deepEqual(searches.at(-1), { session: id, query: "ma" });
    machine = "away";
    const before = searches.length;
    await fresh(page, phone, "@away");
    await until("away search", () => searches.length > before);
    await said(page, phone, "@away");
    machine = "silent";
    const count = searches.length;
    await fresh(page, phone, "@silent");
    await until("silent search", () => searches.length > count);
    await said(page, phone, "@silent", 3000);
  },
  // A file read in two languages. Whatever the translator does, the original
  // stays, and only a quiet line says that something is missing.
  presentedEnglish: (context,url,phone) => readPresented(context,url,phone,false),
  presentedBilingual: (context,url,phone) => readPresented(context,url,phone,true),
  // A long document with the real companion, over 10 KB in a second.
  async companion(context, url, phone) {
    const usual = snapshotText;
    snapshotText = longText;
    withProgram(true);
    companion = await Translator.start();
    try {
      const { fake } = companion;
      const reader = (page: Page) => phone ? page.locator('[data-mobile-pinned-doc="n-pin-example"]') : page.locator("body");
      const shown = (page: Page, text: string) => reader(page).getByText(text).filter({ visible: true }).first();
      const open = async (): Promise<Page> => {
        start(["message_pins", "translation", "presented"]);
        // A new page each time, which has nothing but what the service stores.
        const page = await context.newPage();
        for (const old of context.pages()) if (old !== page) await old.close();
        await page.goto(url + "?session=n-second");
        if (await shown(page, "keeps").waitFor({ timeout: 4000 }).then(() => true, () => false)) return page;
        await page.locator('[data-pinned-doc-card="n-pin-example"]').filter({ visible: true }).first()
          .getByText("Bilingual", { exact: true }).click();
        return page;
      };
      companion.rate = 10_000;
      let page = await open();
      await shown(page, "Paragraph 0 keeps").waitFor();
      const begun = time();
      await shown(page, "译文：Paragraph 0 keeps").waitFor();
      console.log(`first translated block after ${String(time() - begun)} ms at 10 KB/s`);
      assert(time() - begun < 20_000);
      await shown(page, "译文：Paragraph 1 keeps").waitFor();
      // Both are there, with the same code, link and number.
      const both = reader(page).locator("code").filter({ hasText: /^code --flag-1$/ });
      await until("the checked translation", async () => await both.count() === 2);
      assert.equal(await reader(page).locator('a[href="https://docs.example.invalid/1"]').count(), 2);
      assert(await shown(page, "Paragraph 1 keeps").isVisible());
      assert.equal(await reader(page).getByText("run --this 42").filter({ visible: true }).count(), 1, "code is not translated");
      if (phone) assert(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth), "no sideways scrolling");
      await shot(page, "companion", phone);
      const asked = (): string[] => fake.asked.flatMap((one) => one.blocks);
      for (let seen = -1; seen !== asked().length; await pause(1500)) seen = asked().length;
      const first = asked();
      assert(first.length < 150, `${String(first.length)} blocks for one screen`);
      assert(!first.some((text) => text.includes(lastParagraph)));

      // What is stored comes back after a crash and costs nothing.
      await companion.kill();
      await companion.run();
      page = await open();
      await shown(page, "译文：Paragraph 1 keeps").waitFor();
      const again = asked();
      assert.equal(new Set(again).size, again.length, "no block is paid for twice");

      // The reader goes to the end, past everything between.
      companion.rate = Infinity;
      await until("the end of the document", async () => {
        await shown(page, "keeps").evaluate((node) => {
          let box = node.parentElement;
          while (box && box.scrollHeight <= box.clientHeight + 50) box = box.parentElement;
          box?.scrollTo(0, box.scrollHeight);
        });
        return shown(page, "译文：" + lastParagraph).isVisible();
      }, 30_000);
      assert(asked().length < 300, "what was passed over is not translated");

      // A key that is refused: the original stays, and nobody asks on and on.
      fake.refuse = 401;
      snapshotText = longText.replaceAll("Paragraph", "Section");
      page = await open();
      await shown(page, "Section 0 keeps").waitFor();
      const before = fake.asked.length;
      await pause(3000);
      assert(fake.asked.length <= before + 4, "the provider is left alone");
      assert(await shown(page, "Section 0 keeps").isVisible());
      // At most the last version's translation stands there, marked as that.
      assert.equal(await reader(page).getByText("译文：Section").count(), 0);
      await shown(page, "must sign in to its model provider again").waitFor();
      // Without the companion it is no different.
      await companion.kill();
      page = await open();
      await shown(page, "Section 1 keeps").waitFor();
      fake.refuse = undefined;
      await companion.run();
      await shown(page, "译文：Section 1 keeps").waitFor({ timeout: 45_000 });

      if (!phone) {
        await page.goto(url + "?session=n-second");
        await page.locator("[data-desktop-global-action=settings]").click();
        await page.locator('[data-settings-section][aria-label^="Editor"]').click();
        await page.getByText("Document translation", { exact: true }).filter({ visible: true }).first().click();
        await page.getByText(`are sent to ${companion.destination}.`).filter({ visible: true }).first().waitFor();
        const budget = await page.locator("[data-doc-translation-budget]").innerText();
        assert.match(budget, /\$0\.\d\d of \$1\.00 today · \$0\.\d\d of \$5\.00 this month · stand-in/);
        await shot(page, "companion-settings", phone);
      }
    } finally {
      snapshotText = usual;
      await companion.close();
      companion = undefined;
    }
  },
  async bilingual(context, url, phone) {
    translator = "works";
    translated.length = 0;
    if (phone) {
      // The separate presentedBilingual case also drives the phone control.
      const page = await openWorkSession(context, url, ["tree", "translation", "message_pins"]);
      const seen = await page.evaluate(async () => {
        const base = "/api/doc-translation/documents";
        const focus = { reader: "r", seq: 1, visible: [0], nearby: [] };
        const status = await (await fetch("/api/doc-translation/translator")).json();
        const opened = await fetch(base, { method: "POST", body: JSON.stringify({ library: "session:n-second", path: "n-a.md",
          lineage: "reader", revision: 1, source: "# One\n\nTwo", frontmatter: false, mode: "lazy", focus }) });
        const { id, units } = await opened.json() as { id: string; units: unknown[] };
        const stop = new AbortController();
        const stream = await fetch(`${base}/${id}/events?reader=r`, { signal: stop.signal });
        const reader = stream.body!.pipeThrough(new TextDecoderStream()).getReader();
        let text = "";
        while (!text.includes("译文1")) text += (await reader.read()).value ?? "";
        stop.abort();
        const left = await fetch(`${base}/${id}?reader=r`, { method: "DELETE" });
        return [status.connected, units.length, left.status];
      });
      assert.deepEqual(seen, [true, 2, 204]);
      await page.goto(url + "#pinned-docs/n-pin-example");
      await page.reload();
      await page.locator('[data-mobile-pinned-doc="n-pin-example"]').getByText("Pinned evidence", { exact: true }).first().waitFor();
      assert.equal(translated.filter((one) => one === "open/").length, 1, "a pinned document asks for none by itself");
      return;
    }
    const page = await openWorkSession(context, url, ["tree", "translation"]);
    const loud: string[] = [];
    // A test host without a sound device says so in WebKit.
    page.on("pageerror", (error) => { if (!String(error).includes("audio device")) loud.push(String(error)); });
    await page.getByRole("button", { name: /^New work tab/ }).filter({ visible: true }).first().click();
    await page.getByText("Artifacts", { exact: true }).filter({ visible: true }).first().click();
    await page.getByText("README.md", { exact: true }).filter({ visible: true }).last().click();
    for (const how of ["works", "cut", "budget", "refused", "away", "busy", "silent"] as const) {
      translator = how;
      // The page comes back with the same file, in English.
      if (how !== "works") await page.reload();
      translated.length = 0;
      const original = page.getByRole("heading", { name: "Read this" }).filter({ visible: true }).first();
      await original.waitFor();
      loud.length = 0; // A reload cuts what the last page still asked.
      assert.equal(translated.length, 0, "nothing is asked before a person wants it");
      await page.getByRole("group", { name: "Reading language" }).getByRole("button", { name: "English and Chinese" }).click();
      const said = { works: undefined, cut: undefined, budget: "Daily document translation token budget reached", refused: "refused this document",
        away: "is offline; reconnecting", busy: "is offline; reconnecting", silent: undefined }[how];
      if (how === "works" || how === "cut") {
        await page.getByText("译文0").filter({ visible: true }).first().waitFor();
        await page.getByText("译文1").filter({ visible: true }).first().waitFor();
      } else if (said !== undefined) await page.getByText(said).filter({ visible: true }).first().waitFor();
      else await pause(1500);
      assert(await original.isVisible(), how);
      assert(await page.getByRole("link", { name: "the code" }).filter({ visible: true }).first().isVisible(), how);
      assert.equal(await page.locator("[role=alert], [role=alertdialog], .MuiAlert-root").filter({ visible: true }).count(), 0, how);
      if (how === "refused") {
        const before = translated.length;
        await pause(1500);
        assert.equal(translated.length, before, "a refusal is not repeated");
      }
      assert(await page.getByText("LIVE", { exact: true }).filter({ visible: true }).first().isVisible(), "the session goes on");
      if (results !== undefined) await page.screenshot({ path: join(results, `bilingual-${how}.png`) });
      await page.getByRole("group", { name: "Reading language" }).getByRole("button", { name: "English", exact: true }).click();
      await page.getByText("译文0").waitFor({ state: "hidden" });
      await pause(300);
      assert.deepEqual(loud, [], how);
    }
    assert(!requests.some((path) => /torres|targum/i.test(path)));
  },
  // Files beside the conversation. Nothing in a file runs in the page.
  async checkout(context, url, phone) {
    const page = await openWorkSession(context, url, ["tree"]);
    const door = page.getByRole("button", { name: phone ? "Open code" : /^New work tab/ }).filter({ visible: true }).first();
    await door.click();
    if (phone) await page.getByRole("button",{name:"Worktree files"}).click();
    else await page.getByText("Artifacts", { exact: true }).filter({ visible: true }).first().click();
    const shown = (text: string) => page.getByText(text, { exact: false }).filter({ visible: true }).first();
    const entry = async (name: string): Promise<void> => {
      const closed = page.getByRole("button", { name: "Open file tree sidebar" });
      if (phone) await pause(500);
      if (phone && (await closed.isVisible())) await closed.click();
      await page.getByText(name, { exact: true }).filter({ visible: true }).last().click();
    };
    await entry("README.md");
    await page.getByRole("heading", { name: "Read this" }).filter({ visible: true }).first().waitFor();
    if (results !== undefined) await page.screenshot({ path: join(results, `files-${phone ? "phone" : "desktop"}.png`) });
    // On the desktop the directory opens in place, on the phone the link does.
    if (phone) await page.getByRole("link", { name: "the code" }).first().click();
    else {
      await entry("src");
      await entry("main.rs");
    }
    await shown("fn main() {}").waitFor();
    if (results !== undefined) await page.screenshot({ path: join(results, `code-${phone ? "phone" : "desktop"}.png`) });
    if (!phone) await page.getByRole("button", { name: /^Parent/ }).filter({ visible: true }).first().click();
    await entry("dot.png");
    await page.locator("img[src^='blob:'], img[src^='data:image/png']").filter({ visible: true }).first().waitFor();
    await entry("page.html");
    await shown("plain markup").waitFor();
    assert.notEqual(await page.title(), "ran");
    machine = "away";
    await entry("LICENSE");
    await shown(phone ? "Couldn’t load this file" : "The Machine is away").waitFor();
    if (phone) await page.getByRole("button", { name: "Open Agent" }).click();
    const before = prompts().length;
    await fresh(page, phone, "still here");
    await said(page, phone, "still here");
    assert.deepEqual(prompts().slice(before).map(p => p["session"]), ["n-second"]);
  },
  // A file that an agent shows opens once. One that the person closed stays
  // closed, and nobody is taken away from a sentence that is being written.
  async agentShows(context, url, phone) {
    const page = await openWorkSession(context, url, ["tree"]);
    await editorOf(page, phone).waitFor();
    await until("saved list", async () => await saved(page));
    const show = (path: string, revision: number): void => {
      agentShows = { path, revision };
      for (const watcher of pages) watcher.write(JSON.stringify(later()) + "\n");
    };
    const text = (words: string) => page.getByText(words, { exact: false }).filter({ visible: true }).first();
    const close = page.getByRole("button", { name: "Close README.md" }).filter({ visible: true });
    show("README.md", 1);
    await text("Read this").waitFor();
    await close.first().click();
    // A phone asks first.
    if (phone) await page.getByRole("button", { name: "Close tab" }).click();
    await text("Read this").waitFor({ state: "hidden" });
    await page.reload();
    await page.waitForFunction(() => Reflect.get(globalThis, "matrixNewAccess") === "ready");
    looks = [];
    if (phone) await page.getByRole("button", { name: "Open Agent" }).click();
    await type(page, phone, "half a sentence");
    show("src/main.rs", 2);
    await text("The agent wants to show src/main.rs").waitFor();
    if (results !== undefined) await page.screenshot({ path: join(results, `agent-shows-${phone ? "phone" : "desktop"}.png`) });
    assert(await editorOf(page, phone).isVisible(), "taken away while typing");
    assert(!(await text("fn main() {}").isVisible()), "opened while typing");
    assert.equal(await read(page, phone), "half a sentence");
    await page.getByRole("button", { name: "Open", exact: true }).filter({ visible: true }).first().click();
    await text("fn main() {}").waitFor();
    assert.equal(await close.count(), 0, "opened again by a reload");
    assert(!looks.some(([, path]) => path === "README.md"), "read again by a reload");
    assert.deepEqual(prompts(), []);
  },
  // Files an answer names open beside it, others are only told about.
  async links(context, url, phone) {
    let page = await openWorkSession(context, url, ["links"]);
    const link = (name: string) => page.getByRole("link", { name }).filter({ visible: true }).first();
    const shown = (text: string) => page.getByText(text).filter({ visible: true }).first();
    await link("the code").click();
    await shown("Files are unavailable for this session.").waitFor();
    assert.equal(looks.length, 0);
    page = await openWorkSession(context, url, ["links", "tree"]);
    await until("offered", async () => {
      const door = page.getByRole("button", { name: phone ? "Open code" : /^New work tab/ }).filter({ visible: true }).first();
      return (await door.getAttribute("aria-disabled")) !== "true";
    });
    await link("the host").click();
    await shown("not in the checkout of this session").waitFor();
    // The notice covers the short conversation of a phone.
    const close = page.getByRole("button", { name: /^(Close|Dismiss)/ }).filter({ visible: true }).first();
    if (phone) await close.click();
    assert(!looks.some(([path]) => path === "/v1/file"));
    await link("the code").click();
    await shown("fn main() {}").waitFor();
    if (results !== undefined) await page.screenshot({ path: join(results, `link-${phone ? "phone" : "desktop"}.png`) });
    if (phone) await page.getByRole("button", { name: "Open Agent" }).click();
    else await page.getByText("Main", { exact: true }).filter({ visible: true }).last().click();
    await link("the guide").click();
    if (phone) {
      await page.getByRole("heading", { name: "Read this" }).filter({ visible: true }).first().waitFor();
      await link("the code").click();
      await shown("fn main() {}").waitFor();
    } else {
      // Desktop opens a source editor. The phone renders Markdown.
      await page.locator(".cm-line").filter({ hasText: "# Read this", visible: true }).first().waitFor();
      assert.notEqual(await page.title(), "ran");
    }
    assert.equal(context.pages().length, 1, "no other window");
  },
  /** Every kind of address an answer can name. */
  async linkKinds(context, url, phone) {
    const page = await openWorkSession(context, url, ["addresses", "tree"]);
    const link = (name: string) => page.getByRole("link", { name, exact: true }).filter({ visible: true }).first();
    await link("the manual").waitFor();
    if (process.env["PICTURES"] !== undefined) {
      const rows = await page.locator("[data-transcript-session] a").evaluateAll((all) => all.map((a) => {
        const box = a.getBoundingClientRect();
        return [a.textContent.slice(0, 40), a.getAttribute("href")?.slice(0, 60), a.getAttribute("target"), a.getAttribute("rel"),
          a.getAttribute("title"), Math.round(box.height), box.right <= innerWidth, (a as HTMLElement).tabIndex];
      }));
      console.log(JSON.stringify(rows));
      await link("the manual").scrollIntoViewIfNeeded();
      await pictures(page, phone, "conversation");
    }
    assert(await fits(page.locator("[data-md-root]").filter({ visible: true }).first()), "a long address stays inside the page");
    // An address of a kind that is not allowed lost its target. It opens nothing.
    for (const name of ["run this", "open in editor", "a page", "below"]) {
      await tapping(page, phone, link(name));
      await pause(500);
      assert.equal(context.pages().length, 1, name + " opened another window");
      assert.notEqual(await page.title(), "ran");
    }
    await page.getByText("This link has no address that Matrix opens.").filter({ visible: true }).first().waitFor();
    await tapping(page, phone, link("git@code.example.invalid"));
    await page.getByText(/is a repository address/).filter({ visible: true }).first().waitFor();
    // A text that names another host is told first and opens on a second press.
    const masked = link("https://bank.example.invalid");
    await tapping(page, phone, masked);
    await page.getByText(/shows bank\.example\.invalid but leads to other\.example\.invalid/).filter({ visible: true }).first().waitFor();
    await pictures(page, phone, "masked");
    assert.equal(context.pages().length, 1, "opened without a word");
    assert.equal(await masked.getAttribute("title"), "https://other.example.invalid/take");
    const opening: string[] = [];
    await context.route("https://*.example.invalid/**", (route) => {
      opening.push(route.request().url());
      return route.fulfill({ body: "elsewhere" });
    });
    await tapping(page, phone, masked);
    await until("second press", () => opening.includes("https://other.example.invalid/take"));
    await page.bringToFront();
    await tapping(page, phone, link("the manual"));
    await until("ordinary link", () => opening.includes("https://docs.example.invalid/manual"));
  },
  async sideQuestion(context, url, phone) {
    const page = await opened(context, url, phone, ["side_questions"]);
    await page.getByRole("button", { name: /side question/i }).filter({ visible: true }).first().click();
    const box = page.getByRole("textbox", { name: "Side question", exact: true });
    await box.fill("Temporary query");
    await page.locator(phone ? "[role=dialog]" : "[data-btw-panel]").getByRole("button", { name: "Send", exact: true }).click();
    await page.getByText("Side response", { exact: true }).first().waitFor();
    assert.equal(requests.filter((path) => path === "/v1/side").length, 1);
    assert.equal(sideRequest?.["worker"], "live");
    assert.equal(sideRequest?.["question"], "Temporary query");
    assert.equal(prompts().length, 0);
  },
  async callsReload(context, url, phone) {
    const page = await opened(context, url, phone, ["calls", "activity"]);
    held = 2000;
    await page.reload({ waitUntil: "domcontentloaded" });
    // The adapter comes from the asset origin, after the document.
    await page.waitForFunction(() => Reflect.get(globalThis, "matrixNewAccess") !== undefined);
    const response = await page.evaluate(async () => {
      const read = await fetch("/api/sessions/n-first/calls");
      if (!read.ok) return read.status;
      const body: unknown = await read.json();
      return typeof body === "object" && body !== null && "calls" in body ? body.calls : null;
    });
    assert(!requests.includes("/v1/documents"), "unoffered document read during restore");
    assert(Array.isArray(response), String(response));
    assert.deepEqual(response.map((call: Json) => call["call_id"]).sort(), ["c-n-done", "c-n-open"]);
  },
  async combinedTasks(context, url, phone) {
    const page = await opened(context, url, phone, ["calls", "activity"]);
    if (phone) await page.locator("[data-mobile-session-activity]").filter({ visible: true }).first().click();
    if (phone) await pause(500);
    const panel = phone ? page.getByRole("dialog") : page.locator("[data-background-line]");
    for (const title of ["Worker build", "Check n-open", "Check n-done"])
      await panel.getByText(title).filter({ visible: true }).first().waitFor();
    if (results) await page.screenshot({ path: join(results, phone ? "combined-phone.png" : "combined-desktop.png") });
    const target = phone ? panel : page.locator("[data-inline-agent-tab]");
    await target.getByText("Check n-done").filter({ visible: true }).first().click();
    await page.getByText("Reply of n-done").filter({ visible: true }).first().waitFor();
  },
  async inspectorResult(context,url,phone) {
    await context.addInitScript(()=>localStorage.setItem("matrix.desktop.reviewDelegations.v1",JSON.stringify({
      "n-second":[{fork:"n-first",task:"desktop-review-fixture",kind:"review",files:[{path:"src/main.rs"}],atMs:Date.now()}]
    })));
    const page = await openWorkSession(context,url,["inspectorResult","calls","tree","changes","reviews","repository"]);
    if (!phone) {
      await page.getByRole("button",{name:/^New work tab/}).first().click();
      await page.locator("[role=option],[role^=menuitem]").filter({ hasText:"Code",visible:true }).first().click();
      if (!await page.locator("[data-review-inspector]").first().isVisible())
        await page.getByRole("button",{name:/Inspector/}).filter({visible:true}).first().click();
      await until("Inspector read",()=>requests.includes("/v1/repository/file-blob"));
      await page.locator("[data-review-ai-status]").first().waitFor({state:"hidden",timeout:3000});
      assert.doesNotMatch(await page.locator("[data-review-inspector]").first().innerText(),/ended incomplete/);
    }
    const detail = await page.evaluate(async()=> (await fetch("/api/sessions/n-first/calls/c-n-done")).json());
    assert.equal(detail.call.result.structured?.verdict,"approve");
    assert.match(detail.call.result.text,/I read the file/);
    assert.equal(detail.call.error,null);
  },
  async calls(context, url, phone) {
    let page = await opened(context, url, phone);
    const inside = (selector: string) => page.locator(selector).filter({ visible: true }).first();
    assert.equal(await page.locator("[data-inline-agent-tab],[data-background-line-chip]").count(), 0);
    page = await opened(context, url, phone, ["calls"]);
    const pick = async (name: string): Promise<void> => {
      if (phone) await page.getByRole("dialog").getByText(name).filter({ visible: true }).first().click();
      else await page.locator("[data-inline-agent-tab]").filter({ hasText: name }).click();
    };
    const shown = (text: string) => page.getByText(text).filter({ visible: true }).first();
    // The original page has no service offer controls. The adapter must
    // refuse both actions before they can reach the service.
    assert.equal(await page.evaluate(async () => (await fetch("/api/sessions/n-first/calls")).status), 200);
    const held = await page.evaluate(async () => {
      const post = async (suffix: string, body: unknown) =>
        (await fetch("/api/sessions/n-first/calls/" + suffix, {
          method: "POST", headers: { "content-type": "application/json" }, body: JSON.stringify(body),
        })).status;
      return [await post("c-n-open/cancel", {}), await post("dismiss", { call_ids: ["c-n-done"], dismissed: true })];
    });
    assert.deepEqual(held, [409, 409]);
    assert(!requests.some((path) => path === "/v1/calls/stop" || path === "/v1/calls/dismiss"));
    if (phone) await inside("[data-mobile-session-activity]").click();
    if (phone) await pause(500);
    const clear = () => page.getByRole("button", { name: /^Clear ended calls/ }).filter({ visible: true }).first();
    if (phone) await clear().waitFor();
    await pick("Check n-open");
    await shown("History of n-open").waitFor();
    await inside("[data-task-detail-stop]").waitFor();
    if (results !== undefined) await page.screenshot({ path: join(results, `call-${phone ? "phone" : "desktop"}.png`) });
    if (phone) await inside("[data-mobile-tasks-all]").click();
    if (phone) await pause(500);
    await pick("Check n-done");
    await shown("Reply of n-done").waitFor();
    await shown("astra-6-3-low").waitFor({timeout:3000});
    if (!phone) await clear().waitFor();
    assert.deepEqual(commands.filter((asked) => asked["tag"] === "stop"), []);
  },
  callRows: (c, u, p) => callRows(c, u, p, false),
  callRowsAnchor: (c, u, p) => callRows(c, u, p, true),
  // A call whose start waits for a place: nothing of it works yet.
  async callWaits(context, url, phone) {
    const page = await opened(context, url, phone, ["calls", "callAnchor"]);
    titles.set("n-second", "Build index");
    failedStart = { id: "n-open", start: { tag: "waiting", reason: "Waiting for a free start place. Occupied by n-second" } };
    offers.add("callRows");
    const tell = (): void => {
      for (const id of ["n-second", "n-open", "n-first"])
        for (const watcher of pages) watcher.write(JSON.stringify({ session: id }) + "\n");
    };
    tell();
    const row = page.locator("[data-call-row]").filter({ visible: true }).first();
    const waits = async (when: string): Promise<void> => {
      await row.getByText(/Queued since .+ Occupied by Build index/).waitFor({ timeout: 8000 });
      assert.doesNotMatch(await page.locator("body").innerText(), /\bWorking\b/, when);
    };
    await waits("live");
    await shot(page, "callWaits", phone);
    await page.reload();
    await waits("reload");
    failedStart = undefined;
    tell();
    await row.getByText(/Working/).waitFor({ timeout: 25_000 });
    // A call that never started says why.
    called.set("n-open", "failed");
    tell();
    await row.getByText(/Failed: launch timeout/).waitFor({ timeout: 25_000 });
  },
  reviewPostEdited: (c, u, p) => reviewPost(c, u, p, "after", true, "edited"),
  reviewPostDeleted: (c, u, p) => reviewPost(c, u, p, "after", true, "deleted"),
  reviewPostBefore: (c, u, p) => reviewPost(c, u, p, "before", false),
  reviewPostBeforeReload: (c, u, p) => reviewPost(c, u, p, "before", true),
  reviewPostAfter: (c, u, p) => reviewPost(c, u, p, "after", false),
  reviewPostAfterReload: (c, u, p) => reviewPost(c, u, p, "after", true),
  reviewPostUnknown: (c, u, p) => reviewPost(c, u, p, "unknown", false),
  reviewWaitLate: (context, url, phone) => reviewWait(context, url, phone, "late"),
  reviewWaitSwitch: (context, url, phone) => reviewWait(context, url, phone, "switch"),
  reviewWaitReload: (context, url, phone) => reviewWait(context, url, phone, "reload"),
  reviewWaitCut: (context, url, phone) => reviewWait(context, url, phone, "cut"),
  reviewWaitTwice: (context, url, phone) => reviewWait(context, url, phone, "twice"),
  reviewWaitAfter: (context, url, phone) => reviewWait(context, url, phone, "after"),
  reviewWaitRefused: (context, url, phone) => reviewWait(context, url, phone, "refused"),
  reviewWaitTimeout: (context, url, phone) => reviewWait(context, url, phone, "timeout"),
  async automations(context, url, phone) {
    const page = await opened(context, url, phone, ["automations"]);
    const settings = async (id:string, section:number) => {
      if (phone) {
        await page.getByRole("button",{name:"Open sessions",exact:true}).first().tap();
        await page.getByRole("button",{name:"Settings",exact:true}).last().click();
        await page.locator("[data-mobile-settings-route="+id+"]").first().click();
      } else {
        await page.locator("[data-desktop-global-action=settings]").click();
        await page.locator('[data-settings-section="'+section+'"]').click();
      }
    };
    await settings("automations",12);
    await page.getByText("Morning",{exact:true}).filter({visible:true}).first().click();
    await page.goto(url);
    await editorOf(page, phone).waitFor();
    await settings("agent",4);
    await page.getByRole("button",{name:"Edit or replace Agents"}).click();
    await page.getByText("Stage automation",{exact:true}).click();
    const form = page.locator("details").filter({hasText:"Stage automation"});
    await form.getByLabel("Automation ID or slug").fill("morning");
    await form.getByRole("combobox").click();
    await page.getByRole("option").first().click();
    await form.getByLabel("Automation folder").evaluate(el => {
      const transfer = new DataTransfer();
      transfer.items.add(new File([JSON.stringify({ schema:"cowboy.automation/v1",slug:"morning",title:"Morning",
        agent:{provider:"codex", execution_profile:"read_only_offline"},
        target:{machine:"fixture",workspace:{mode:"isolated_worktree",project:"demo"}},
        prompt:{file:"prompt"}, trigger:{kind:"interval",every:"1h"} })],"automation.jsonc"));
      transfer.items.add(new File(["Morning report"],"prompt"));
      (el as HTMLInputElement).files = transfer.files;
      el.dispatchEvent(new Event("change",{bubbles:true}));
    });
    await form.getByRole("button",{name:"Stage for approval"}).click();
    await page.getByText("Revision 1 staged for approval.").waitFor();
    await page.getByRole("link",{name:"Review staged revision"}).click();
    // The five-minute approval window can expire after the review opens.
    const approve = page.getByRole("button",{name:"Approve & Activate Revision"});
    const revision = page.getByText(/Revision 1 · Def/).first();
    await revision.waitFor();
    assert(await revision.evaluate(el => el.scrollWidth <= el.clientWidth));
    assert.doesNotMatch(await revision.innerText(), /Tree/);
    offers.add("expiredReview");
    await approve.click();
    await page.locator('a[href="/auth/sign-in"]').filter({visible:true}).first().click();
    issuer = "approve";
    await page.getByRole("link",{name:"Continue",exact:true}).click();
    await approve.waitFor();
    assert.equal(new URL(page.url()).searchParams.get("approval_intent"),"approve-1");
    const approvals = () => commands.filter(q => q["action"] === "approve").length;
    assert.equal(approvals(),0);
    await approve.click();
    await page.getByText("Confirmed: Approve & Activate Revision").waitFor();
    assert.equal(approvals(),1);
    await page.goto(url + "?automation=morning&run=n-second");
    await page.getByText("Automation Run · Morning",{exact:true}).waitFor();
    await page.getByRole("button",{name:"Mark Seen"}).click();
    await page.getByText("Run marked as seen.").waitFor();
    await page.getByRole("button",{name:"Continue in Session"}).click();
    await page.waitForURL(/session=n-second/);
    await editorOf(page,phone).waitFor();
    assert.equal(commands.filter(c=>c["tag"]==="create").length,0);
  },
  reviews: (context, url, phone) => askAboutSelection(context, url, phone, true),
  explain: (context, url, phone) => askAboutSelection(context, url, phone, false),
  async pulls(context, url, phone) {
    const page = await openWorkSession(context, url, ["tree", "changes", "repository", "pulls"]);
    const button = (name: string | RegExp) => page.getByRole("button", { name }).filter({ visible: true }).first();
    await button(phone ? "Open code" : /^New work tab/).click();
    if (phone) await button("Git changes").click();
    else {
      await page.locator("[role=option],[role^=menuitem]").filter({ hasText: "Code" }).filter({ visible: true }).first().click();
      await button("Show the Navigator").click();
    }
    const shown = (text: string) => page.getByText(text).filter({ visible: true }).first();
    await shown("fresh.txt").waitFor();
    if (phone) {
      await button("More review actions").click();
      await button("Associate remote PR").click();
    } else await page.locator('[data-review-navigator-tab="pulls"]').click();
    await shown("Sample pull").click();
    await shown("review.ts").click();
    await shown("updated").waitFor();
    if (results !== undefined) await page.screenshot({ path: join(results, `pulls-${phone ? "phone" : "desktop"}.png`) });
  },
  async checks(context, url, phone) {
    checks.length = 0;
    const page = await openWorkSession(context, url, ["tree", "changes", "checks"]);
    const button = (name: string | RegExp) => page.getByRole("button", { name }).filter({ visible: true }).first();
    await button(phone ? "Open code" : /^New work tab/).click();
    if (phone) {
      await button("Worktree files").click();
      await pause(700);
      if (await button("Open file tree sidebar").isVisible()) await button("Open file tree sidebar").click();
      await page.getByText("README.md", { exact: true }).filter({ visible: true }).last().click();
      await page.getByRole("link", { name: "the code" }).first().click();
    } else {
      await page.locator("[role=option],[role^=menuitem]").filter({ hasText: "Code" }).filter({ visible: true }).first().click();
      await button("Show the Navigator").click();
      await page.locator('[data-review-navigator-tab="files"]').filter({ visible: true }).first().click();
      for (const name of ["src", "main.rs"])
        await page.getByText(name, { exact: true }).filter({ visible: true }).first().click();
      if (!await page.locator("[data-review-inspector]").first().isVisible()) await button(/Inspector/).click();
    }
    const action = page.locator('[data-review-check-action="lint"]').filter({ visible: true }).first();
    await action.waitFor();
    assert.equal(checks.length, 0);
    await action.click();
    await until("check submitted", () => checks.length === 1);
    await page.getByText(/Checks · no findings in this file/).filter({ visible: true }).first().waitFor();
    assert.equal(checks.length, 1);
    if (results !== undefined) await page.screenshot({ path: join(results, `checks-${phone ? "phone" : "desktop"}.png`) });
  },
  async repository(context, url, phone) {
    const page = await openWorkSession(context, url, ["tree", "changes", "repository"]);
    const button = (name: string | RegExp) => page.getByRole("button", { name }).filter({ visible: true }).first();
    await button(phone ? "Open code" : /^New work tab/).click();
    if (phone) await button("Git changes").click();
    else {
      await page.locator("[role=option],[role^=menuitem]").filter({ hasText: "Code" }).filter({ visible: true }).first().click();
      await button("Show the Navigator").click();
    }
    const shown = (text: string) => page.getByText(text).filter({ visible: true }).first();
    await shown("fresh.txt").waitFor();
    await page.locator(phone ? '[data-segmented-tab="worktrees"]' : '[data-review-navigator-tab="worktrees"]').filter({ visible: true }).first().click();
    await shown("review-branch").waitFor();
    await page.locator(phone ? '[data-segmented-tab="history"]' : '[data-review-navigator-tab="history"]').filter({ visible: true }).first().click();
    await shown("Initial sample").click();
    await shown("history.txt").click();
    await shown("earlier sample").waitFor();
    if (results !== undefined) await page.screenshot({ path: join(results, `history-${phone ? "phone" : "desktop"}.png`) });
  },
  // What the session changed, against its start and its last commit.
  async changes(context, url, phone) {
    const page = await openWorkSession(context, url, ["tree", "changes"]);
    const door = () => page.getByRole("button", { name: phone ? "Open code" : /^New work tab/ }).filter({ visible: true }).first();
    const kind = (name: string | RegExp) => page.getByRole("button", { name }).filter({ visible: true }).first();
    const row = (name: string) => page.locator("[role=option],[role^=menuitem]").filter({ hasText: name }).filter({ visible: true }).first();
    if (phone) {
      await door().click();
      await kind("Git changes").click();
    }
    else {
      await door().click();
      await row("Code").click();
      await kind("Show the Navigator").click();
    }
    const shown = (text: string | RegExp) => page.getByText(text).filter({ visible: true }).first();
    await shown("fresh.txt").waitFor();
    if (results !== undefined) await page.screenshot({ path: join(results, `changes-${phone ? "phone" : "desktop"}.png`) });
    assert.equal(looks.filter(([path]) => path === "/v1/changes").at(-1)?.[1], "base");
    await shown("main.rs").click();
    await shown("let answer = 42;").waitFor();
    if (results !== undefined) await page.screenshot({ path: join(results, `diff-${phone ? "phone" : "desktop"}.png`) });
    assert(!requests.includes("/v1/repository/explain"));
    machine = "away";
    if (phone) await page.getByRole("button", { name: "Open Agent" }).click();
    const before = prompts().length;
    await fresh(page, phone, "still here");
    await said(page, phone, "still here");
    assert.deepEqual(prompts().slice(before).map(p => p["session"]), ["n-second"]);
  },
  // The commands the worker names, and why some or all of them are held.
  async slash(context, url, phone) {
    start(["commands"]);
    const page = context.pages()[0] ?? (await context.newPage());
    const id = "n-second";
    await page.goto(url + "?session=" + id);
    await page.getByText(history(id)).filter({ visible: true }).first().waitFor();
    await type(page, phone, "/");
    await pause(500);
    assert.equal(await row(page, "/status").count(), 0);
    named.add(id);
    for (const watcher of pages) watcher.write(JSON.stringify({ session: id }) + "\n");
    await until("worker commands", async () => {
      await fresh(page, phone, "/");
      await pause(500);
      return row(page, "/status").isVisible();
    });
    // The original picker cannot disable individual rows. Never offer logout.
    assert.equal(await row(page, "/logout").count(), 0);
    assert.match(String(await row(page, "/$mine").textContent()), /About \$mine/);
    await row(page, "/status").click();
    await said(page, phone, "/status");
  },
  // To Trash and back. Without its offer, deleting for good asks for nothing.
  async trash(context, url, phone) {
    let page = await opened(context, url, phone);
    const entry = (menu: Locator) => menu.getByRole("menuitem", { name: /^Move to Trash/ });
    let menu = await rowMenu(page, phone, "n-second");
    commands = [];
    await entry(menu).click();
    if (!phone) await page.locator("[data-session-trash-confirm]").click();
    await pause(500);
    assert(!commands.some((row) => row["tag"] === "trash"));
    page = await opened(context, url, phone, ["trash", "namedMachine"]);
    const sent = () => commands.map((row) => row["tag"]).filter((tag) => ["stop", "trash", "restore", "restore_shown", "erase"].includes(String(tag)));
    menu = await rowMenu(page, phone, "n-second");
    commands = [];
    await entry(menu).click();
    const confirm = page.locator("[data-session-trash-confirm]");
    if (!phone) await confirm.click();
    await until("trash", () => sent().join() === "trash");
    await rowOf(page, "n-second").waitFor({ state: "detached" });
    // A running turn: asked first, then stopped, then moved.
    running = "n-third";
    for (const watcher of pages) watcher.write(JSON.stringify({ session: "n-third" }) + "\n");
    await rowOf(page, "n-third").locator("[data-session-activity=true]").first().waitFor();
    menu = await rowMenu(page, phone, "n-third");
    commands = [];
    await entry(menu).click();
    await page.getByText(/^Stop “Title n-third” and move it to Trash\?$/).waitFor();
    assert.deepEqual(sent(), []);
    await confirm.click();
    await until("stop and trash", () => sent().join() === "stop,trash");
    await rowOf(page, "n-third").waitFor({ state: "detached" });
    // The list, and what stays disabled in it.
    await openTrash(page, phone);
    const row = page.locator('[data-desktop-item="trash:session:n-second"]').filter({ visible: true });
    await row.waitFor();
    await page.getByRole("button", { name: "Trash actions", exact: true }).filter({ visible: true }).click();
    const empty = page.getByRole("button", { name: /^Empty Trash/ });
    const remove = page.getByRole("button", { name: /^Delete permanently/ });
    const close = page.getByRole("dialog").getByRole("button", { name: /^Close(\s*Esc)?$/ }).filter({ visible: true });
    commands = [];
    await empty.click();
    await page.getByText(/^0 sessions, .* 2 kept sessions/).waitFor();
    await remove.click();
    await close.waitFor({ state: "detached" });
    await row.click();
    await page.getByText("Kept in Trash. Deleting permanently is switched off here.").waitFor();
    assert.match(await page.locator("body").innerText(), /demo · Studio\. It stays asleep/);
    assert.equal(await remove.count(), 0);
    assert.equal(await page.getByText(/^Deleted permanently|^\d+d$/).count(), 0);
    assert.deepEqual(sent(), []);
    await page.getByRole("button", { name: /^Restore(?! and)/ }).click();
    await until("restore", () => sent().join() === "restore_shown");
    await row.waitFor({ state: "detached" });
    assert.deepEqual([...trashed.keys()], ["n-third"]);
  },
  // Only from Trash, only after a second question, and what cannot go is named.
  async purge(context, url, phone) {
    const page = await opened(context, url, phone, ["trash", "delete_permanently"]);
    const other = await context.newPage();
    await other.goto(url);
    await other.getByText(/^History of /).filter({ visible: true }).first().waitFor();
    const shelf = async (at: Page) => {
      if (phone) await at.getByRole("button", { name: /^Open sessions$/ }).click();
      await openTrash(at, phone);
    };
    const sent = () => commands.filter((row) => row["tag"] === "erase").length;
    for (const id of ["n-second", "n-third"]) move(id, time() - 1000);
    for (const id of trashed.keys())
      for (const watcher of pages) watcher.write(JSON.stringify({ session: id }) + "\n");
    kept.set("n-third", "its worker is still ending, try again");
    await shelf(page);
    await shelf(other);
    const row = (at: Page, id: string) => at.locator(`[data-desktop-item="trash:session:${id}"]`).filter({ visible: true });
    const remove = page.getByRole("button", { name: /^Delete permanently/ });
    await row(other, "n-second").waitFor();
    commands = [];
    await row(page, "n-second").click();
    assert.equal(await remove.getAttribute("aria-disabled"), null);
    await remove.click();
    await page.getByText(/^Delete “?"?Title n-second”?"? permanently\?$/).waitFor();
    await page.getByText(/Backups may keep a copy for up to 30 days.*only by manually opening a backup/).waitFor({timeout:3000});
    assert.equal(sent(), 0, "a second question comes first");
    // On the desktop this key belongs to the page's own menu of keys, also here.
    if (!phone) {
      await page.evaluate(() => {
        const state = { clicks: 0 };
        Reflect.set(globalThis, "testPressed", state);
        document.addEventListener("click", () => { state.clicks++; }, { capture: true });
      });
      await remove.focus();
      await page.keyboard.press("Space");
      await pause(500);
      assert.deepEqual(await page.evaluate(() => Reflect.get(globalThis, "testPressed")), { clicks: 0 });
      await page.keyboard.press("Space");
      await page.getByText(/^Delete “?"?Title n-second”?"? permanently\?$/).waitFor();
    }
    loseErase = true;
    await remove.click();
    await row(page, "n-second").waitFor({ state: "detached" });
    // The other device hears of it, and a reload brings nothing back.
    await row(other, "n-second").waitFor({ state: "detached" });
    await until("the receipt is asked for", () => commands.some((row) => row["tag"] === "erased"));
    assert.equal(sent(), 1, "nothing is deleted twice");
    await other.close();
    await row(page, "n-third").click();
    await remove.click();
    await remove.click();
    await page.getByText('Nothing was deleted. "Title n-third": its worker is still ending, try again.').first().waitFor();
    await row(page, "n-third").waitFor();
    // What waits for a person cannot even be asked for.
    kept.set("n-third", "an outcome is unknown, review it first");
    await page.reload();
    await page.getByText(/^History of /).filter({ visible: true }).first().waitFor();
    await shelf(page);
    await row(page, "n-third").waitFor();
    assert.equal(await row(page, "n-second").count(), 0);
    await row(page, "n-third").click();
    await page.getByRole("button", { name: /^Restore/ }).filter({ visible: true }).first().waitFor();
    assert.equal(await remove.count(), 0);
    assert.equal(sent(), 2);
  },
  // What nothing holds goes, the rest is counted and stays. The time is one choice.
  async emptyFolders(context, url, phone) {
    start(["trash", "empty_trash", "delete_permanently", "folders", "folder_trash"]);
    for (const id of ["empty", "protected"]) {
      arranged.change("make-" + id, { tag: "create", id, name: id });
      arranged.change("move-" + id, { tag: "folder_trash", id });
    }
    arranged.places.set("n-third", "protected");
    for (const id of ["n-second", "n-third"]) move(id, time());
    kept.set("n-third", "review the folder first");
    const page = context.pages()[0] ?? await context.newPage();
    await page.goto(url + "?session=n-first");
    await page.getByText(history("n-first")).filter({ visible: true }).first().waitFor();
    if (phone) await page.getByRole("button", { name: /^Open sessions$/ }).click();
    await openTrash(page, phone);
    const folder = (id: string) => rowOf(page, "trash:folder:" + id);
    await folder("empty").waitFor();
    await folder("protected").waitFor();
    await page.getByRole("button", { name: "Trash actions", exact: true }).filter({ visible: true }).click();
    await page.getByRole("button", { name: /^Empty Trash/ }).click();
    await page.getByText(/^1 sessions, 0 drafts, .*1 folders .*1 kept sessions/).waitFor();
    loseErase = true;
    await page.getByRole("button", { name: /^Delete permanently/ }).click();
    await folder("empty").waitFor({ state: "detached" });
    await folder("protected").waitFor();
    assert.deepEqual(arranged.folders.map((f) => f.id), ["protected"]);
    assert.deepEqual([...erased], ["n-second"]);
    assert.equal(commands.filter((c) => c["tag"] === "erase").length, 1);
    assert.equal(commands.filter((c) => c["tag"] === "erased").length, 1);
  },
  // A folder, a draft in it and a session in it can each go alone, by what was shown.
  async oneFolder(context, url, phone) {
    start(["trash", "empty_trash", "delete_permanently", "folders", "folder_trash", "draft_library"]);
    for (const id of ["work", "other"]) arranged.change("make-" + id, { tag: "create", id, name: id });
    arranged.places.set("n-second", "work");
    arranged.places.set("n-third", "other");
    for (const [id, parent] of [["one", "work"], ["two", "work"], ["three", "other"], ["else", null]] as const)
      notes.set(id, { revision: 1, parent });
    for (const id of ["work", "other"]) arranged.change("move-" + id, { tag: "folder_trash", id });
    for (const id of ["n-second", "n-third"]) move(id, time());
    const page = context.pages()[0] ?? await context.newPage();
    await page.goto(url + "?session=n-first");
    await page.getByText(history("n-first")).filter({ visible: true }).first().waitFor();
    if (phone) await page.getByRole("button", { name: /^Open sessions$/ }).click();
    await openTrash(page, phone);
    const row = (kind: string, id: string) => rowOf(page, `trash:${kind}:${id}`);
    const button = (name: RegExp) => page.getByRole("dialog").getByRole("button", { name }).filter({ visible: true });
    const edit = async (id: string) => {
      const note = notes.get(id);
      assert(note);
      note.revision++;
      for (const watcher of pages) watcher.write(JSON.stringify({ library: true }) + "\n");
      await pause(1500);
    };
    const changed = page.getByText(/^The list changed since this question was opened\. Nothing was deleted\./);
    /** First behind a change that the question does not show, then as it is. */
    const remove = async (at: Locator, words: RegExp, id: string) => {
      await at.getByRole("button", { name: /^Trash item actions/ }).click();
      await button(/^Delete permanently…/).click();
      await page.getByRole("dialog").getByText(words).waitFor();
      const before = [notes.size, trashed.size, arranged.folders.length];
      await edit(id);
      await button(/^Delete permanently/).click();
      await changed.first().waitFor();
      assert.deepEqual([notes.size, trashed.size, arranged.folders.length], before);
      await button(/^Back/).click();
      await button(/^Close/).click();
      await at.getByRole("button", { name: /^Trash item actions/ }).click();
      await button(/^Delete permanently…/).click();
      if (phone) await button(/^Delete permanently/).click();
      else await shortcut(page, "Enter");
      await at.waitFor({ state: "detached" });
    };
    commands = [];
    await row("folder", "work").click();
    await remove(row("draft", "one"), /^The draft and its recovery history/, "one");
    assert.deepEqual(purged.map((it) => it["targets"]), [[{ id: "one", expected_revision: 2, expected_trashed_at_ms: noteTime("two") }]]);
    await row("session", "n-second").waitFor();
    // Two things are left in it.
    await remove(row("folder", "work"), /^The folder, its subfolders and the 2 items inside/, "two");
    assert.deepEqual([...notes.keys()], ["three", "else"]);
    assert.deepEqual(arranged.folders.map((f) => f.id), ["other"]);
    assert.deepEqual([...erased], ["n-second"]);
    await row("folder", "other").click();
    const member = row("session", "n-third");
    await member.getByRole("button", { name: /^Trash item actions/ }).click();
    await button(/^Delete permanently…/).click();
    await button(/^Delete permanently/).click();
    await member.waitFor({ state: "detached" });
    await row("folder", "other").waitFor();
    // Empty Trash takes the folder with the draft that is only filed in it.
    await page.getByRole("button", { name: "Trash actions", exact: true }).filter({ visible: true }).click();
    await button(/^Empty Trash/).click();
    await page.getByText(/^0 sessions, 1 drafts, .* 1 folders /).waitFor();
    await button(/^Delete permanently/).click();
    await row("folder", "other").waitFor({ state: "detached" });
    assert.deepEqual([...notes.keys()], ["else"]);
    assert.deepEqual(arranged.folders, []);
    assert.equal(commands.filter((c) => c["tag"] === "erase").length, 3);
    if (results !== undefined) await page.screenshot({ path: join(results, `oneFolder-${phone ? "phone" : "desktop"}.png`) });
  },
  async shorterTrash(context, url, phone) {
    const page = await opened(context, url, phone, ["trash", "delete_permanently", "empty_trash"]);
    const now = time();
    sessions.set("n-kept", []);
    move("n-second", now - 16 * 86_400_000);
    move("n-third", now - 10 * 86_400_000);
    move("n-kept", now - 20 * 86_400_000);
    kept.set("n-kept", "an outcome is unknown, review it first");
    for (const id of trashed.keys())
      for (const watcher of pages) watcher.write(JSON.stringify({ session: id }) + "\n");
    if (phone) await page.getByRole("button", { name: /^Open sessions$/ }).click();
    await openTrash(page, phone);
    await rowOf(page, "trash:session:n-third").waitFor();
    await page.getByRole("button", { name: "Trash actions", exact: true }).filter({ visible: true }).click();
    const choose = async () => {
      await page.getByRole("combobox", { name: "Keep deleted items for" }).click();
      await page.getByRole("option", { name: "14 days", exact: true }).click();
    };
    const writes = () => commands.filter((row) => row["tag"] === "keep_for");
    await choose();
    await page.getByText(/1 item could be deleted at the next cleanup/).waitFor({ timeout: 4000 });
    await page.getByText(/1 more item within the next 7 days/).waitFor();
    assert.equal(writes().length, 0);
    await shot(page, "shorter-trash", phone);
    await page.getByRole("button", { name: "Cancel", exact: true }).click();
    assert.equal(retention.days, 30);
    await choose();
    await page.getByRole("button", { name: "Keep for 14 days" }).click();
    await until("shorter retention", () => retention.days === 14);
    assert.equal(writes().length, 1);
    assert.equal(erased.size, 0);
  },
  async empties(context, url, phone) {
    const page = await opened(context, url, phone, ["trash", "delete_permanently", "empty_trash"]);
    const asks = (tag: string) => commands.filter((row) => row["tag"] === tag);
    const now = time();
    for (const id of ["n-second", "n-third"]) move(id, now - 86_400_000);
    kept.set("n-third", "an outcome is unknown, review it first");
    for (const id of trashed.keys())
      for (const watcher of pages) watcher.write(JSON.stringify({ session: id }) + "\n");
    if (phone) await page.getByRole("button", { name: /^Open sessions$/ }).click();
    await openTrash(page, phone);
    const row = (id: string) => page.locator(`[data-desktop-item="trash:session:${id}"]`).filter({ visible: true });
    await row("n-second").getByText(/^(29|28)d$/).waitFor();
    assert.equal(await row("n-third").getByText(/^\d+d$/).count(), 0, "a kept one has no last day");
    const actions = page.getByRole("button", { name: "Trash actions", exact: true }).filter({ visible: true });
    await actions.click();
    await page.getByRole("combobox", { name: "Keep deleted items for" }).click();
    await page.getByRole("option", { name: /^7 days/ }).click();
    await page.getByRole("button", { name: "Keep for 7 days" }).click();
    await until("waiting time", () => retention.days === 7);
    commands = [];
    const empty = page.getByRole("button", { name: /^Empty Trash/ });
    await empty.click();
    await page.getByText(/^1 sessions, 0 drafts, .*1 kept sessions/).waitFor();
    await page.getByText(/Backups may keep a copy for up to 30 days.*only by manually opening a backup/).waitFor({timeout:3000});
    assert.equal(asks("erase").length, 0, "a second question comes first");
    await page.getByRole("button", { name: /^Delete permanently/ }).click();
    await row("n-second").waitFor({ state: "detached" });
    await row("n-third").waitFor();
    assert.deepEqual(asks("erase").map((it) => it["sessions"]), [[{ session: "n-second", version: moves.get("n-second"), content: 1 }]]);
    await page.reload();
    await page.getByText(/^History of /).filter({ visible: true }).first().waitFor();
    assert.deepEqual([...erased], ["n-second"]);
    assert.equal(asks("erase").length, 1);
  },
  // A prompt that the worker never got stands before the drafts. It is no draft
  // and stays. The drafts after it go to the Trash all the same.
  async trashAllKept(context, url, phone) {
    start(["drafts", "draft_library", "withdrawnFixture"]);
    drafted.set("n-first", new Map([["one", "First words"], ["two", "Second words"]]));
    const page = context.pages()[0] ?? await context.newPage();
    await page.goto(url + "?session=n-first");
    await destination(page, phone, "n-first");
    const open = page.getByRole("button", { name: phone ? /^Expand drafts/ : "Drafts · saved prompts" }).first();
    await open.click();
    await page.getByText("Second words").filter({ visible: true }).first().waitFor();
    if (phone) {
      await page.getByRole("button", { name: "Draft actions" }).filter({ visible: true }).first().click();
      await page.getByRole("menuitem", { name: "Clear all" }).click();
    } else await page.getByRole("button", { name: /^Trash all/ }).filter({ visible: true }).first().click();
    await page.getByRole("button", { name: /^Move to Trash/ }).filter({ visible: true }).last().click();
    await until("both drafts in Trash", () => draftTexts("n-first").length === 0);
    await page.getByText("Second words").filter({ visible: true }).first().waitFor({ state: "detached" });
    await page.getByText("Recoverable").filter({ visible: true }).first().waitFor();
    await page.getByText(/undelivered message .* stays here/).filter({ visible: true }).first().waitFor();
  },
  // Another device moved the session a moment ago, and this page writes to it.
  // Nothing is added there. The text stays here, with the reason, until a restore.
  async trashWrite(context, url, phone) {
    const page = await opened(context, url, phone, ["trash", "drafts", "delete_permanently", "empty_trash"]);
    await page.goto(url + "?session=n-second");
    await page.getByText(history("n-second")).filter({ visible: true }).first().waitFor();
    const text = "words that must not get lost";
    const asks = () => commands.filter((row) => ["prompt", "save_draft"].includes(String(row["tag"])));
    await type(page, phone, text);
    await pause(500);
    move("n-second");
    commands = [];
    if (phone) await send(page, phone, 5000);
    else await page.getByRole("button", { name: /^Save to Draft/ }).filter({ visible: true }).first().click();
    await until("the refused text", () => asks().length > 0);
    assert.equal(asks()[0]?.["tag"], phone ? "prompt" : "save_draft");
    const reason = page.getByText(/This session is in Trash\. Restore it to continue\./).filter({ visible: true }).first();
    await reason.waitFor();
    if (results !== undefined) await page.screenshot({ path: join(results, `trashWrite-${phone ? "phone" : "desktop"}.png`) });
    const kept = async () => (await read(page, phone))?.includes(text) || (await page.getByText(text).filter({ visible: true }).count()) > 0;
    await until("the text on the page", kept);
    // It hears of the move and is opened again. Once restored the session still
    // has the text, and no prompt was sent by itself.
    const tell = () => {
      for (const watcher of pages) watcher.write(JSON.stringify({ session: "n-second" }) + "\n");
    };
    tell();
    await pause(1500);
    await page.reload();
    await page.getByText(/^History of /).filter({ visible: true }).first().waitFor();
    trashed.delete("n-second");
    tell();
    await pause(1000);
    // The saved list can still be the one without it.
    await until("the restored session", async () => {
      await page.goto(url + "?session=n-second");
      const own = page.getByText(history("n-second")).filter({ visible: true }).first();
      return own.waitFor({ timeout: 3000 }).then(() => true, () => false);
    });
    await until("the text after the restore", kept);
    assert(asks().every((row) => row["text"] === text));
    // The page may keep it as a draft by now, under its first ID and never twice.
    assert(draftTexts("n-second").length <= 1);
    assert(asks().filter(row => row["tag"] === "save_draft" && row["operation"] !== undefined)
      .every((row, _, saves) => row["operation"] === saves[0]?.["operation"]));
    assert.deepEqual(sessions.get("n-second"), []);
  },
  // The question stays open while another device changes what it is about.
  async purgeSeen(context, url, phone) {
    const page = await opened(context, url, phone, ["trash", "delete_permanently", "empty_trash"]);
    called.set("n-second", "finished");
    const erases = () => commands.filter((row) => row["tag"] === "erase").map((row) => row["sessions"]);
    const tell = (id: string) => {
      for (const watcher of pages) watcher.write(JSON.stringify({ session: id }) + "\n");
    };
    const at = time() - 86_400_000;
    const root = move("n-first", at);
    trashRoots.set(move("n-second", at), root);
    tell("n-first");
    tell("n-second");
    if (phone) await page.getByRole("button", { name: /^Open sessions$/ }).click();
    await openTrash(page, phone);
    const row = page.locator('[data-desktop-item="trash:session:n-first"]').filter({ visible: true });
    const button = (name: RegExp) => page.getByRole("dialog").getByRole("button", { name }).filter({ visible: true });
    const changed = page.getByText(/^The list changed since this question was opened\. Nothing was deleted\./);
    commands = [];
    // An independent second move leaves the original group. The single-item
    // count changes, while Empty Trash still shows the same total.
    const again = async (press: () => Promise<void>, late = false) => {
      const words = await page.getByRole("dialog").innerText();
      // Or another device left a draft in it, which this list does not show.
      if (late) contents.set("n-second", (contents.get("n-second") ?? 0) + 1);
      else move("n-second", at);
      tell("n-second");
      await pause(1500);
      const now = await page.getByRole("dialog").innerText();
      if (!late && words.includes("1 sub-session")) assert.match(now, /Delete “Title n-first” permanently\?/);
      else assert.equal(now, words);
      await press();
      await changed.first().waitFor();
      assert.deepEqual(erases(), []);
      assert.equal(trashed.size, 2);
    };
    await row.click();
    await button(/^Delete permanently…/).click();
    await page.getByText(/and its 1 sub-session permanently\?$/).waitFor();
    await again(() => button(/^Delete permanently/).click(), true);
    await button(/^Back/).click();
    await button(/^Delete permanently…/).click();
    await page.getByText(/and its 1 sub-session permanently\?$/).waitFor();
    await again(() => button(/^Delete permanently/).click());
    await button(/^Back/).click();
    await button(/^Close/).click();
    await page.getByRole("button", { name: "Trash actions", exact: true }).filter({ visible: true }).click();
    await button(/^Empty Trash/).click();
    await page.getByText(/^2 sessions, 0 drafts/).waitFor();
    await again(() => (phone ? button(/^Delete permanently/).click() : shortcut(page, "Enter")));
    await button(/^Back/).click();
    await button(/^Empty Trash/).click();
    await again(() => button(/^Delete permanently/).click(), true);
    // A new question is about the new list.
    await button(/^Back/).click();
    await button(/^Empty Trash/).click();
    await button(/^Delete permanently/).click();
    await row.waitFor({ state: "detached" });
    assert.deepEqual(erases(), [
      ["n-first", "n-second"].map((session) => ({ session, version: moves.get(session), content: 1 + (contents.get(session) ?? 0) })),
    ]);
  },
  // The browser keeps nothing more at the moment of the Undo. A newer move stays.
  async undoStorage(context, url, phone) {
    await context.addInitScript(() => {
      const set = Storage.prototype.setItem;
      Storage.prototype.setItem = function (key: string, value: string) {
        if (value.includes('"undoing"')) throw new DOMException("full", "QuotaExceededError");
        set.call(this, key, value);
      };
    });
    await cases["undoStale"]?.(context, url, phone);
  },
  // Moved, restored elsewhere, and moved again while the clock was turned back.
  // Each entry of the history takes back its own move.
  async undoClock(context, url, phone) {
    await context.addInitScript(() => {
      const now = Date.now.bind(Date);
      Date.now = () => now() - Number(localStorage.getItem("test.clock") ?? 0);
    });
    const page = await opened(context, url, phone, ["trash", "undo", "delete_permanently", "empty_trash"]);
    const history = () =>
      page.evaluate((): unknown => JSON.parse(localStorage.getItem("matrix.undoHistory.v1") ?? "[]")).then((list) =>
        (Array.isArray(list) ? list : []).filter(record).map((entry) => String(entry["id"])));
    const away = async (): Promise<void> => {
      const menu = await rowMenu(page, phone, "n-second");
      await menu.getByRole("menuitem", { name: /^Move to Trash/ }).click();
      if (!phone) await page.locator("[data-session-trash-confirm]").click();
      await until("trash", () => trashed.has("n-second"));
      await pause(1000);
    };
    await away();
    const [first] = await history();
    const version = moves.get("n-second");
    trashed.delete("n-second");
    await page.evaluate(() => { localStorage.setItem("test.clock", "120000"); });
    await page.reload();
    await editorOf(page, phone).waitFor();
    await away();
    assert.equal((await history()).length, 2);
    const second = moves.get("n-second");
    assert.notEqual(second, version);
    commands = [];
    await openTrash(page, phone);
    await page.getByRole("button", { name: "Trash actions", exact: true }).filter({ visible: true }).click();
    await page.getByRole("button").filter({ hasText: /^Undo history$/ }).click();
    const entry = page.locator(`[data-undo-history] [data-undo-entry="${String(first)}"]`);
    await entry.getByRole("button", { name: "Undo" }).click();
    await entry.locator("[data-undo-state=unavailable]").waitFor();
    assert.deepEqual(
      commands.filter((row) => String(row["tag"]).startsWith("restore")).map((row) => [row["tag"], row["version"]]),
      [["restore", version]],
    );
    assert.equal(trashed.size, 1);
  },
  // Another device restored it and moved it again. The old Undo leaves that move alone.
  async undoStale(context, url, phone) {
    const page = await opened(context, url, phone, ["trash", "undo", "delete_permanently", "empty_trash"]);
    const menu = await rowMenu(page, phone, "n-second");
    await menu.getByRole("menuitem", { name: /^Move to Trash/ }).click();
    if (!phone) await page.locator("[data-session-trash-confirm]").click();
    await rowOf(page, "n-second").waitFor({ state: "detached" });
    await until("trash", () => trashed.has("n-second"));
    // The page has read it again before the other device comes.
    await pause(1000);
    const first = moves.get("n-second");
    if (phone) {
      await openTrash(page, phone);
      await rowOf(page, "trash:session:n-second").waitFor();
    }
    trashed.delete("n-second");
    for (const watcher of pages) watcher.write(JSON.stringify({ session: "n-second" }) + "\n");
    // The list holds newly arrived rows while someone is reading it. End
    // that interaction, without a navigation or a reload.
    if (phone) {
      await rowOf(page, "trash:session:n-second").waitFor({ state: "detached" });
      await page.mouse.move(388, 300);
      await page.locator('[data-mobile-drawer-close="left"]').first().press("Enter");
      await editorOf(page, phone).tap();
      await page.getByRole("button", { name: /^Open sessions$/ }).tap();
    } else {
      await editorOf(page, phone).click();
    }
    await rowOf(page, "n-second").waitFor({ timeout: 6000 });
    move("n-second");
    for (const watcher of pages) watcher.write(JSON.stringify({ session: "n-second" }) + "\n");
    await pause(1000);
    await openTrash(page, phone);
    await page.getByRole("button", { name: "Trash actions", exact: true }).filter({ visible: true }).click();
    await page.getByRole("button").filter({ hasText: /^Undo history$/ }).click();
    const entry = page.locator("[data-undo-history] [data-undo-entry]").filter({ hasText: "Title n-second" });
    await entry.getByRole("button", { name: "Undo" }).click();
    await entry.locator("[data-undo-state=unavailable]").waitFor();
    // Without a word of the browser it asks for nothing at all.
    for (const asked of commands.filter((row) => String(row["tag"]).startsWith("restore")))
      assert.deepEqual([asked["tag"], asked["version"]], ["restore", first]);
    assert.equal(trashed.size, 1);
  },
  // Undo pressed at once, on a line where the list is faster than the answer.
  async undoAtOnce(context, url, phone) {
    const page = await opened(context, url, phone, ["trash", "undo", "lateTrash"]);
    commands = [];
    const menu = await rowMenu(page, phone, "n-second");
    await menu.getByRole("menuitem", { name: /^Move to Trash/ }).click();
    if (!phone) await page.locator("[data-session-trash-confirm]").click();
    await rowOf(page, "n-second").waitFor({ state: "detached" });
    // The phone editor has an Undo of its own.
    await (phone ? page.locator(".MuiSnackbar-root") : page).getByRole("button", { name: /^Undo/ }).filter({ visible: true }).first().evaluate((button: HTMLElement) => button.click());
    await until("restored", () => !trashed.has("n-second"));
    assert.equal(commands.findLast((row) => row["tag"] === "restore")?.["version"], moves.get("n-second"));
    // At once, while the list is still being read.
    await rowOf(page, "n-second").waitFor({ timeout: 4000 });
  },
  // A session taken back is shown while the list is read. One that arrives
  // from elsewhere waits, but only until the reading ends.
  async returnShown(context, url, phone) {
    const page = await opened(context, url, phone, ["trash", "undo"]);
    const menu = await rowMenu(page, phone, "n-second");
    await menu.getByRole("menuitem", { name: /^Move to Trash/ }).click();
    if (!phone) await page.locator("[data-session-trash-confirm]").click();
    await rowOf(page, "n-second").waitFor({ state: "detached" });
    await until("trash", () => trashed.has("n-second"));
    await openTrash(page, phone);
    const item = page.locator('[data-desktop-item="trash:session:n-second"]').filter({ visible: true });
    await item.click();
    await page.getByRole("button", { name: /^Restore(?! and)/ }).click();
    await until("restore", () => !trashed.has("n-second"));
    if (!phone) {
      await page.getByRole("button", { name: /^Navigator/ }).click();
      await page.getByRole("menuitemradio", { name: /^Workspaces/ }).click();
    }
    await rowOf(page, "n-second").waitFor({ timeout: 4000 });
  },
  returnUnderShort: (context, url, phone) => returnUnder(context, url, phone, false),
  returnUnderLong: (context, url, phone) => returnUnder(context, url, phone, true),
  // Taking one back does not let in what another device brought back.
  async returnElsewhere(context, url, phone) {
    const page = await opened(context, url, phone, ["trash", "undo"]);
    trashed.set("n-third", time());
    for (const watcher of pages) watcher.write(JSON.stringify({ session: "n-third" }) + "\n");
    const menu = await rowMenu(page, phone, "n-second");
    await rowOf(page, "n-third").waitFor({ state: "detached" });
    await menu.getByRole("menuitem", { name: /^Move to Trash/ }).click();
    if (!phone) await page.locator("[data-session-trash-confirm]").click();
    await rowOf(page, "n-second").waitFor({ state: "detached" });
    await until("trash", () => trashed.has("n-second"));
    await pause(800);
    if (!phone) await rowOf(page, "n-first").hover();
    trashed.delete("n-third");
    for (const watcher of pages) watcher.write(JSON.stringify({ session: "n-third" }) + "\n");
    await pause(800);
    await (phone ? page.locator(".MuiSnackbar-root") : page).getByRole("button", { name: /^Undo/ }).filter({ visible: true }).first()
      .evaluate((button: HTMLElement) => button.click());
    await until("restored", () => !trashed.has("n-second"));
    if (phone) await rowOf(page, "n-second").waitFor({ timeout: 4000 });
    await pause(1500);
    assert.equal(await rowOf(page, "n-third").count(), 0);
  },
  async arrivalReleased(context, url, phone) {
    const page = await opened(context, url, phone, ["trash", "undo"]);
    const menu = await rowMenu(page, phone, "n-third");
    // The row with the focus goes away. WebKit does not tell the list.
    await menu.getByRole("menuitem", { name: /^Move to Trash/ }).click();
    if (!phone) await page.locator("[data-session-trash-confirm]").click();
    await rowOf(page, "n-third").waitFor({ state: "detached" });
    await until("trash", () => trashed.has("n-third"));
    const close = async () => {
      if (phone) {
        await page.locator('[data-mobile-drawer-close="left"]').first().press("Enter");
        // It slides away in the time of the browser, which this clock does not move.
        await page.locator("[data-mobile-drawer-presented]").waitFor({ state: "detached" });
      } else {
        await page.mouse.move(900, 400);
        await editorOf(page, phone).click();
      }
    };
    const open = async () => {
      if (phone) await page.getByRole("button", { name: /^Open sessions$/ }).tap();
    };
    const arrive = (id: string) => {
      sessions.set(id, []);
      for (const watcher of pages) watcher.write(JSON.stringify({ session: id }) + "\n");
    };
    // The phone reads the list for as long as its drawer is open.
    arrive("n-meanwhile");
    if (phone) {
      await pause(1500);
      assert.equal(await rowOf(page, "n-meanwhile").count(), 0);
    }
    await close();
    await pause(500);
    await open();
    await rowOf(page, "n-meanwhile").waitFor({ timeout: 4000 });
    // Also one that arrives after the list was closed.
    await close();
    await pause(500);
    arrive("n-later");
    await pause(500);
    await open();
    await rowOf(page, "n-later").waitFor({ timeout: 4000 });
  },
  // This device takes back its own change, once. What another device did first stays.
  async undo(context, url, phone) {
    const page = await opened(context, url, phone, ["trash", "undo"]);
    const sent = () => commands.flatMap((row) => (["trash", "restore"].includes(String(row["tag"])) ? [`${String(row["tag"])} ${String(row["session"])}`] : []));
    commands = [];
    for (const id of ["n-second", "n-third"]) {
      let menu = await rowMenu(page, phone, id);
      if (!phone) {
        const name = `Title ${id} actions`;
        // Focus restoration after the previous move can win the race
        // with the shortcut. Dismiss a neighbour's menu before acting.
        if (await menu.getAttribute("aria-label") !== name) {
          await page.keyboard.press("Escape");
          await menu.waitFor({ state: "hidden" });
          menu = await rowMenu(page, phone, id);
        }
        menu = page.getByRole("menu", { name, exact: true });
      }
      const move = menu.getByRole("menuitem", { name: /^Move to Trash/ });
      await settledControl(move);
      await move.click();
      if (!phone) {
        await page.locator("[data-delete-session-name]").filter({hasText: `Title ${id}`}).waitFor();
        await page.locator("[data-session-trash-confirm]").click();
      }
      await rowOf(page, id).waitFor({ state: "detached" });
    }
    await openTrash(page, phone);
    await page.getByRole("button", { name: "Trash actions", exact: true }).filter({ visible: true }).click();
    const history = page.getByRole("button").filter({ hasText: /^Undo history$/ });
    assert.equal(await history.getAttribute("data-service-later"), null);
    await history.click();
    const list = page.locator("[data-undo-history]");
    const entry = (id: string) => list.locator("[data-undo-entry]").filter({ hasText: `Title ${id}` });
    // Restored elsewhere: there is nothing left to undo.
    trashed.delete("n-third");
    for (const watcher of pages) watcher.write(JSON.stringify({ session: "n-third" }) + "\n");
    await entry("n-third").locator("[data-undo-state=unavailable]").waitFor();
    await entry("n-second").getByRole("button", { name: "Undo" }).click();
    await entry("n-second").locator("[data-undo-state=used]").waitFor();
    assert.equal(await list.getByRole("button", { name: "Undo" }).count(), 0);
    assert.deepEqual(sent(), ["trash n-second", "trash n-third", "restore n-second"]);
    assert.equal(commands.findLast((row) => row["tag"] === "restore")?.["version"], moves.get("n-second"));
    assert.equal(trashed.size, 0);
    await page.reload();
    await page.getByText(/^History of /).filter({ visible: true }).first().waitFor();
    await pause(1000);
    assert.deepEqual(sent().length, 3, "a reload repeats nothing");
  },
  // Every form and approval of the released Codex adapter, answered by hand.
  async answers(context, url, phone) {
    const page = await opened(context, url, phone);
    asks = new Questions();
    sessions.set(asking, []);
    commands = [];
    await page.goto(url + "?session=" + asking);
    await answerAll(page, phone, asks);
    assert.equal(await page.getByText(/old Matrix/i).count(), 0);
  },
  // Two long instructions that differ at their end: the end can be read before allowing.
  async wholeCard(context, url, phone) {
    const page = await opened(context, url, phone);
    asks = new Questions(starts);
    sessions.set(asking, []);
    commands = [];
    await page.goto(url + "?session=" + asking);
    await readWhole(page, asks);
  },
  // The service restarts with everything switched on while text stands in the page.
  async switched(context, url, phone) {
    const page = await opened(context, url, phone);
    await page.goto(url + "?session=n-second");
    await page.getByText(history("n-second")).filter({ visible: true }).first().waitFor();
    await type(page, phone, "typed before");
    await page.evaluate(() => Object.assign(globalThis, { sameLoad: true }));
    offers = new Set(["mode", "rename", "trash", "options", "uploads", "steer", "later"]);
    move("n-third");
    const watches = requests.filter(path => path === "/v1/watch").length;
    addOnConnect = true;
    for (const watcher of pages) watcher.end();
    const control = page.getByRole("button", { name: /^Attach/i });
    await until("the new function", async () => (await control.first().getAttribute("aria-disabled")) !== "true");
    await pause(6000);
    assert.equal(await page.getByText(/cannot be reached|Can't reach Matrix/).filter({ visible: true }).count(), 0);
    assert.equal(await read(page, phone), "typed before");
    assert.deepEqual(prompts(), [], "nothing is sent by itself");
    await send(page, phone, 5000);
    await until("prompt", () => prompts().length > 0);
    assert.deepEqual(prompts().map((row) => [row["session"], row["text"]]), [["n-second", "typed before"]]);
    const menu = await rowMenu(page, phone, "n-second");
    assert.notEqual(await menu.getByRole("menuitem", { name: /^Rename/ }).getAttribute("aria-disabled"), "true");
    await page.keyboard.press("Escape");
    await arrived(page, phone);
    assert.equal(requests.filter(path => path === "/v1/watch").length, watches + 1, "reconnected once without a restart loop");
    await rowOf(page, "n-third").waitFor({ state: "detached" });
    assert.equal(await page.evaluate(() => "sameLoad" in globalThis), true, "without a reload");
  },
  // The original Retry button also appears for an unknown start. Check
  // its visible refusal and the kept prompt before allowing a manual retry.
  async retry(context, url, phone) {
    const page = await opened(context, url, phone);
    const id = "n-refused";
    sessions.set(id, [{ operation: "p-first", text: "kept first" }]);
    failedStart = { id, start: { tag: "unknown", attempt_id: "a", link: "fixture" } };
    commands = [];
    await page.goto(url + "?session=" + id);
    await page.getByText("Session didn't start").first().waitFor();
    const button = page.locator("[data-session-start-retry]");
    await button.click();
    await page.getByText(/Check the session and account before retrying|This session cannot be started again now/).first().waitFor();
    assert(!commands.some(q => q["tag"] === "resume" || q["tag"] === "prompt"));
    failedStart = { id, start: { tag: "refused", reason: "Machine full" } };
    for (const watcher of pages) watcher.write(JSON.stringify({ session: id }) + "\n");
    await pause(500);
    await button.click();
    await page.getByText(history(id)).filter({ visible: true }).first().waitFor();
    await button.waitFor({ state: "detached" });
    assert.deepEqual(commands.map((row) => row["tag"]).filter((tag) => tag === "resume" || tag === "prompt"), ["resume"]);
    assert.deepEqual(sessions.get(id), [{ operation: "p-first", text: "kept first" }]);
    assert.equal(await page.getByText(/\{"error"/).count(), 0);
  },
  // The service restarts with a newer page while the page is open and idle.
  async updateInstalled(context, url, phone) {
    assert(bundle && before);
    const page = await old(context, url, phone);
    await page.waitForFunction(() => Boolean(navigator.serviceWorker.controller));
    requests = [];
    renew();
    await until("the replacement shell", () => runs(page, newest));
    await editorOf(page, phone).waitFor();
    await page.waitForFunction(async () => {
      const r = await navigator.serviceWorker.getRegistration();
      return r?.waiting?.state === "installed" && r.active === navigator.serviceWorker.controller;
    });
    if (transition === "off") {
      const adapter = (await readFile(join(newest, "index.html"), "utf8")).match(/src="(\/assets\/adapter-[^"]+)"/)?.[1];
      assert(adapter && requests.includes(adapter));
      return;
    }
    await page.getByText(history("n-second")).filter({ visible: true }).first().waitFor();
    unreachable = true;
    for (const line of lines) line.destroy();
    if (context.browser()?.browserType().name() === "webkit") {
      await page.evaluate(() => new Promise<void>((resolve) => {
        const channel = new MessageChannel();
        channel.port1.onmessage = () => resolve();
        navigator.serviceWorker.controller?.postMessage("reset-installed-bundle", [channel.port2]);
      }));
    } else {
      const cdp = await context.newCDPSession(page);
      await cdp.send("ServiceWorker.enable");
      await cdp.send("ServiceWorker.stopAllWorkers");
      await pause(1000);
    }
    await page.reload({ waitUntil: "commit" });
    await editorOf(page, phone).waitFor();
    await page.getByText(history("n-second")).filter({ visible: true }).first().waitFor();
    assert(await runs(page, newest));
  },
  // On a fast line the first reload is the deployed page.
  async updateReload(context, url, phone) {
    const page = await old(context, url, phone);
    offers.add("shellValidator");
    dist = newest;
    await page.reload({ waitUntil: "commit" });
    await editorOf(page, phone).waitFor();
    // WebKit does not tell a worker that a navigation is a reload. There the
    // stored page opens and takes the update by itself.
    if (context.browser()?.browserType().name() === "webkit") {
      await until("the new page", () => runs(page, newest));
      await editorOf(page, phone).waitFor();
    }
    assert(await runs(page, newest));
    unreachable = true;
    for (const line of lines) line.destroy();
    await page.reload({ waitUntil: "commit" });
    await page.getByText(history("n-second")).filter({ visible: true }).first().waitFor();
    unreachable = false;
  },
  // On a slow line a reload shows the stored page after four seconds. More
  // reloads and an opened conversation do not cancel the download, and the page
  // offers the update once it is complete.
  async updateReloadSlow(context, url, phone) {
    const page = await old(context, url, phone);
    offers.add("shellValidator");
    await type(page, phone, "still typing");
    await pause(1500);
    rate = RATE;
    latency = LATENCY;
    dist = newest;
    lineBytes.clear();
    const since = time();
    for (let press = 0; press < 3; press++) {
      const pressed = time();
      await page.reload({ waitUntil: "commit" });
      await editorOf(page, phone).waitFor();
      const ms = time() - pressed;
      console.log("reload", press + 1, ms, "ms, new:", await runs(page, newest));
      assert(ms < 9_000, `waited ${String(ms)} ms`);
      await pause(1500);
    }
    if (!(await runs(page, newest))) {
      await until("the bar", () => updateButton(page).isVisible(), 200_000);
      console.log("bar after", Math.round((time() - since) / 1000), "s");
      assert(await runs(page, before ?? ""));
      assert.equal(await read(page, phone), "still typing");
      await takeUpdate(page);
    }
    await editorOf(page, phone).waitFor();
    assert.equal(await read(page, phone), "still typing");
    console.log("bytes", JSON.stringify([...lineBytes].filter(([path]) => !path.startsWith("/v1/"))));
    rate = undefined;
  },
  // An open page hears of the release on a slow line within a minute or two
  // checks, also when only the adapter changed, and keeps what was typed.
  async updateSlow(context, url, phone) {
    const page = await old(context, url, phone);
    offers.add("shellValidator");
    await type(page, phone, "still typing");
    rate = RATE;
    latency = LATENCY;
    dist = newest;
    lineBytes.clear();
    const since = time();
    // As a person who returns to the tab.
    await page.evaluate(() => dispatchEvent(new Event("focus")));
    await until("the bar", () => updateButton(page).isVisible(), 200_000);
    console.log("bar after", Math.round((time() - since) / 1000), "s");
    assert(await runs(page, before ?? ""));
    assert.equal(await read(page, phone), "still typing");
    await takeUpdate(page);
    await editorOf(page, phone).waitFor();
    assert.equal(await read(page, phone), "still typing");
    console.log("bytes", JSON.stringify([...lineBytes].filter(([path]) => !path.startsWith("/v1/"))));
  },
  // A device without anything, on a slow line. No file comes twice, and what
  // the first conversation does not need comes after it.
  async firstVisitSlow(context, url, _phone) {
    start(["shellValidator"]);
    rate = RATE;
    latency = LATENCY;
    free = 0;
    lineBytes.clear();
    const page = context.pages()[0] ?? await context.newPage();
    const since = time();
    const seconds = (from: number): number => Math.round((time() - from) / 100) / 10;
    const sum = (): number => [...lineBytes.values()].reduce((sum, [bytes]) => sum + bytes, 0);
    const listed = new Map<string, number>();
    const list = (when: string): void => {
      if (!process.env["LIST"]) return;
      const rows = [...lineBytes].map(([path, [bytes]]) => [path, bytes - (listed.get(path) ?? 0)] as const).filter(([, bytes]) => bytes > 3000);
      console.log("LIST", when, rows.sort((a, b) => b[1] - a[1]).map(([path, bytes]) => `${String(Math.round(bytes / 1000))} ${path.replace("/assets/", "").slice(0, 34)}`).join(" | "));
      for (const [path, [bytes]] of lineBytes) listed.set(path, bytes);
    };
    await page.goto(url + "?session=n-second", { waitUntil: "commit", timeout: 60_000 });
    await page.getByText("History of n-second").filter({ visible: true }).first().waitFor({ timeout: 240_000 });
    console.log("readable after", seconds(since), "s, bytes", sum(), "files", lineBytes.size);
    list("before the text");
    await until("the formatted text", () => page.evaluate(() => !document.querySelector("[data-markdown-fallback]")), 240_000);
    console.log("readable, formatted after", seconds(since), "s, bytes", sum());
    list("before the formatted text");
    await page.locator("[data-composer-loading]").waitFor({ state: "detached", timeout: 240_000 });
    console.log("readable, message field after", seconds(since), "s, bytes", sum());
    await until("the stored app", () => page.evaluate(async () => Boolean(await caches.match("/"))).catch(() => false), 240_000);
    await pause(4000);
    const repeated = [...lineBytes.values()].reduce((sum, [bytes, times]) => sum + bytes - bytes / times, 0);
    const lineTimes = [...lineBytes.values()].map(([, times]) => times);
    const twice = [...lineBytes].filter(([, [, times]]) => times > 1).map(([path, [bytes, times]]) => `${path.replace(/[0-9a-f]{50,}/, "")} ${String(times)}x ${String(bytes)}`);
    console.log("stored after", seconds(since), "s, bytes", sum(), "files", lineBytes.size, "twice:", twice.join(", ") || "none");
    lineBytes.clear();
    const again = time();
    await page.goto(url + "?session=n-second", { waitUntil: "commit" });
    await page.getByText("History of n-second").filter({ visible: true }).first().waitFor({ timeout: 60_000 });
    console.log("readable again after", time() - again, "ms");
    await pause(8000);
    console.log("bytes of that opening", JSON.stringify([...lineBytes]));
    if (!process.env["COMPARE"]) assert(repeated < 10_000 && lineTimes.every((times) => times < 3), "files came twice: " + twice.join(", "));
  },
  // Settings are not part of the start. A tap before they are here says so, and
  // they open without another tap, also after the line refused them.
  async laterTap(context, url, phone) {
    start(["shellValidator"]);
    gap = { file: /\/SettingsShell-.*js$/, times: 6, how: "refused" };
    const page = context.pages()[0] ?? await context.newPage();
    await page.goto(url + "?session=n-second", { waitUntil: "commit" });
    await page.getByText(history("n-second")).filter({ visible: true }).first().waitFor({ timeout: 60_000 });
    if (phone) {
      await page.getByRole("button", { name: /^Open sessions$/ }).first().click();
      await page.getByRole("button", { name: "Settings", exact: true }).last().click();
    } else await page.evaluate(() => globalThis.dispatchEvent(new CustomEvent("cowboy:open-app-settings", { detail: {} })));
    const loading = page.getByText("Loading Settings…");
    await loading.waitFor({ timeout: 10_000 });
    await loading.waitFor({ state: "detached", timeout: 60_000 });
    await page.getByText(/Appearance|Notifications/).filter({ visible: true }).first().waitFor({ timeout: 20_000 });
    gap = undefined;
  },
  // The settings of a session follow in the same way.
  async laterSession(context, url, phone) {
    if (!phone) return;
    start(["shellValidator"]);
    gap = { file: /\/(?:session-settings|ComposerSheet)-.*js$/, times: 6, how: "refused" };
    const page = context.pages()[0] ?? await context.newPage();
    await page.goto(url + "?session=n-second", { waitUntil: "commit" });
    await page.getByText(history("n-second")).filter({ visible: true }).first().waitFor({ timeout: 60_000 });
    await settings(page, true);
    const loading = page.getByText("Loading session settings…");
    await loading.waitFor({ timeout: 10_000 });
    await loading.waitFor({ state: "detached", timeout: 60_000 });
    gap = undefined;
    await page.getByRole("dialog").filter({ visible: true }).getByText(/account/i).first().waitFor({ timeout: 20_000 });
  },
  // On a new device the message field follows the text. Its place says so, has
  // its height, and the field takes text once it is here.
  async laterComposer(context, url, phone) {
    if (!phone) return;
    start(["shellValidator"]);
    gap = { file: /\/MobileComposer-.*js$/, times: 4, how: "refused" };
    const page = context.pages()[0] ?? await context.newPage();
    await page.goto(url + "?session=n-second", { waitUntil: "commit" });
    await page.getByText(history("n-second")).filter({ visible: true }).first().waitFor({ timeout: 60_000 });
    const loading = page.locator("[data-composer-loading]");
    await loading.waitFor({ timeout: 10_000 });
    const footer = page.locator("[data-mobile-session-footer]");
    const before = await footer.boundingBox();
    const field = page.locator("[data-mobile-native-textarea]").first();
    await field.waitFor({ timeout: 60_000 });
    gap = undefined;
    assert.equal(await loading.count(), 0);
    await pause(1000);
    const after = await footer.boundingBox();
    await field.fill("Text for the field");
    assert.equal(await field.inputValue(), "Text for the field");
    await until("the stored app", () => page.evaluate(async () => Boolean(await caches.match("/"))).catch(() => false), 60_000);
    // The stored app never shows the place without the field.
    await page.addInitScript(() => {
      new MutationObserver(() => {
        if (document.querySelector("[data-composer-loading]")) (globalThis as { sawLoading?: boolean }).sawLoading = true;
      }).observe(document, { subtree: true, childList: true });
    });
    await page.goto(url + "?session=n-second", { waitUntil: "commit" });
    await field.waitFor({ timeout: 60_000 });
    assert.equal(await page.evaluate(() => Boolean((globalThis as { sawLoading?: boolean }).sawLoading)), false);
    assert(Math.abs((before?.height ?? 0) - (after?.height ?? 0)) <= 1, "the text moved");
  },
  // The text stands in the font of the system until the page closes. The reading
  // font is stored after the app, and the next opening has it from the start.
  async laterFonts(context, url, phone) {
    if (!phone) return;
    start(["shellValidator", "chinese"]);
    const page = context.pages()[0] ?? await context.newPage();
    const text = page.getByText("History of n-second").filter({ visible: true }).first();
    const faces = () => page.evaluate(() => [...document.fonts].filter((face) => /Noto Serif SC|Source Serif/.test(face.family) && face.status === "loaded").length);
    const kept = () => page.evaluate(async () => {
      const names = await caches.keys();
      const paths = await Promise.all(names.map(async (name) => (await (await caches.open(name)).keys()).map((it) => new URL(it.url).pathname)));
      return paths.flat().filter((path) => /(?:source-serif-4-latin-wght|noto-serif-sc-).*woff2$/.test(path)).length;
    }).catch(() => 0);
    await page.goto(url + "?session=n-second", { waitUntil: "commit" });
    await text.waitFor({ timeout: 60_000 });
    await until("the formatted text", () => page.evaluate(() => !document.querySelector("[data-markdown-fallback]")), 60_000);
    const before = await text.boundingBox();
    await until("the stored fonts", async () => await kept() === 3, 90_000);
    await pause(3000);
    assert.equal(await faces(), 0, "a font came while the text was read");
    assert.deepEqual(await text.boundingBox(), before);
    await page.goto(url + "?session=n-second", { waitUntil: "commit" });
    await text.waitFor({ timeout: 60_000 });
    await until("the reading fonts", async () => await faces() >= 2, 10_000);
  },
  // A tap while an update is on its way. The line is the conversation's while it
  // opens, and the update still arrives.
  async updateTap(context, url, phone) {
    const page = await old(context, url, phone);
    offers.add("shellValidator");
    await type(page, phone, "still typing");
    if (phone) await page.getByRole("button", { name: /^Open sessions$/ }).first().click();
    rate = RATE;
    latency = LATENCY;
    dist = newest;
    lineBytes.clear();
    const total = (): number => [...lineBytes].filter(([path]) => path.startsWith("/assets/")).reduce((sum, [, [bytes]]) => sum + bytes, 0);
    const since = time();
    await page.evaluate(() => navigator.serviceWorker.controller?.postMessage({ type: "matrix.refresh-shell" }));
    await until("the update on its way", () => total() > 8000, 60_000);
    // The conversation takes a while, like on a line of this kind.
    slow = () => 2500;
    const tapped = time();
    await rowOf(page, "n-third").click();
    // What was on the line already.
    await pause(LATENCY + 300);
    const early = total();
    await destination(page, phone, "n-third");
    const meanwhile = total() - early;
    console.log("conversation after", time() - tapped, "ms, update bytes meanwhile", meanwhile);
    slow = undefined;
    const stored = build(await readFile(join(newest, "index.html"), "utf8"));
    await until("the stored update", () => page.evaluate(async (stored) => {
      for (const name of await caches.keys())
        if ((await (await (await caches.open(name)).match("/"))?.text() ?? "").includes(stored)) return true;
      return false;
    }, stored).catch(() => false), 180_000);
    console.log("stored after", Math.round((time() - since) / 100) / 10, "s, bytes", total());
    // The line has a rest of 4 KB pieces at most.
    if (!process.env["COMPARE"]) assert(meanwhile < 10_000, "the update held the line");
  },
  // A tab of the earlier release stays open while the newer page is already
  // stored and the worker has started again. It still gets its own files.
  async updateOldFile(context, url, phone) {
    const page = await old(context, url, phone);
    await type(page, phone, "still typing");
    dist = newest;
    await page.evaluate(() => navigator.serviceWorker.controller?.postMessage({ type: "matrix.refresh-shell" }));
    const wanted = build(await readFile(join(newest, "index.html"), "utf8"));
    await until("the stored new page", () => page.evaluate(async (wanted) =>
      (await (await caches.match("/"))?.text() ?? "").includes(wanted), wanted));
    // Only Chromium can stop a worker on request. The file must come in any engine.
    if (context.browser()?.browserType().name() !== "webkit") {
      const cdp = await context.newCDPSession(page);
      await cdp.send("ServiceWorker.enable");
      await cdp.send("ServiceWorker.stopAllWorkers");
    }
    await pause(1000);
    requests = [];
    const loaded = await page.evaluate(async () => {
      const path = new URL(document.querySelector<HTMLScriptElement>("script[data-old]")?.src ?? "").pathname;
      for (const name of await caches.keys()) await (await caches.open(name)).delete(path);
      const answer = await fetch(path);
      const digest = await crypto.subtle.digest("SHA-256", await answer.arrayBuffer());
      const text = Array.from(new Uint8Array(digest), (n) => n.toString(16).padStart(2, "0")).join("");
      return { ok: answer.ok && path.includes(text), missing: (await fetch("/assets/nobody-12345678.js")).status };
    });
    assert.deepEqual(loaded, { ok: true, missing: 404 });
    console.log("new list read:", requests.filter((path) => path === "/bundle-hashes.json").length);
  },
  // A release goes live and is taken back. The open page follows both ways, and a
  // file that the device holds under its digest never comes a second time.
  async updateBack(context, url, phone) {
    const page = await old(context, url, phone);
    const earlier = dist;
    for (const next of [newest, earlier]) {
      const held = await page.evaluate(async () => {
        const paths: string[] = [];
        for (const name of await caches.keys())
          for (const { url } of await (await caches.open(name)).keys()) paths.push(new URL(url).pathname);
        return paths.filter((path) => path.startsWith("/assets/"));
      });
      requests = [];
      renew();
      dist = next;
      await until("the other page", () => runs(page, next), 60_000);
      await editorOf(page, phone).waitFor();
      await page.getByText(history("n-second")).filter({ visible: true }).first().waitFor();
      const wanted = build(await readFile(join(next, "index.html"), "utf8"));
      await until("the stored page", () => page.evaluate(async (wanted) =>
        (await (await caches.match("/"))?.text() ?? "").includes(wanted), wanted));
      assert.deepEqual(requests.filter((path) => held.includes(path)), [], "a stored file came again");
      console.log("held", held.length, "came", requests.filter((path) => path.startsWith("/assets/")).length);
    }
  },
  async update(context, url, phone) {
    const page = await old(context, url, phone);
    let loads = 0;
    page.on("domcontentloaded", () => loads++);
    renew();
    await until("the new page", () => runs(page, newest));
    await editorOf(page, phone).waitFor();
    // The new worker waits. Replacing the busy old one can hang a load.
    await page.waitForFunction(async () => {
      const it = await navigator.serviceWorker.getRegistration();
      return it?.waiting?.state === "installed" && it.active === navigator.serviceWorker.controller;
    });
    await pause(5000);
    assert.equal(loads, 1, "one reload");
    // An older page had no policy. The one reload already brings it.
    const kept = await page.evaluate(async () => (await caches.match("/"))?.headers.get("content-security-policy"));
    assert.match(String(kept), /sha256-/);
    assert.deepEqual(prompts(), []);
  },
  // Text in the editor holds the reload back until a person asks for it. A
  // prompt whose answer was lost with the old service is not sent again.
  async updateTyped(context, url, phone) {
    const page = await old(context, url, phone);
    const prompt = "cowboy managed by cowboy COWBOY SECURITY";
    const draft = "columbus/cowboy Cowboy _cowboy";
    lost = true;
    await type(page, phone, prompt);
    await send(page, phone, 5000);
    await until("prompt", () => prompts().length === 1);
    await type(page, phone, draft);
    assert.equal(await read(page, phone), draft);
    let loads = 0;
    page.on("domcontentloaded", () => loads++);
    renew();
    const button = updateButton(page);
    await button.waitFor();
    await pause(6000);
    assert.equal(loads, 0, "no reload while there is text");
    await button.click();
    await until("the new page", () => runs(page, newest));
    await editorOf(page, phone).waitFor();
    await pause(4000);
    assert.equal(loads, 1, "one reload");
    assert.equal(await read(page, phone), draft);
    assert.deepEqual(prompts().map((row) => row["text"]), [prompt]);
    // The first start of the new release without a network has the text as well.
    unreachable = true;
    for (const line of lines) line.destroy();
    await page.reload({ waitUntil: "commit" });
    // Desktop can show a read-only composer until the identity check finishes.
    const savedDraft = phone ? editorOf(page, true) :
      page.locator("[data-desktop-region='prompt.composer'] .cm-content").filter({ visible: true }).first();
    await savedDraft.waitFor();
    await until("the offline draft", async () =>
      (await savedDraft.evaluate(el => el instanceof HTMLTextAreaElement ? el.value : el.textContent)) === draft);
    unreachable = false;
    await editorOf(page, phone).waitFor();
    assert.equal(await read(page, phone), draft);
    assert.deepEqual(prompts().map(row => row["text"]), [prompt]);
  },
  // A device without room for a copy. The text of the earlier release stays, then
  // becomes a draft, and never takes the place of what was typed since.
  async updateFull(context, url, phone) {
    await fullDevice(context, url, phone, 0);
  },
  async updateNearlyFull(context, url, phone) {
    await fullDevice(context, url, phone, 8192);
  },
  // Two tabs show the text that was moved. Sent from one, it is over in both.
  async updateSent(context, url, phone) {
    const page = await old(context, url, phone);
    offers.add("drafts");
    await type(page, phone, "sent once");
    await until("the stored text", () => page.evaluate(() => (localStorage.getItem("matrix:joined-draft:n-second") ?? "").includes("sent once")));
    renew();
    await updateButton(page).waitFor();
    await updateButton(page).click();
    await until("the new page", () => runs(page, newest));
    await until("the moved text", async () => (await read(page, phone)) === "sent once");
    const other = await context.newPage();
    await other.goto(url + "?session=n-second");
    await until("the moved text", async () => (await read(other, phone)) === "sent once");
    assert(await runs(other, newest));
    await other.getByText(history("n-second")).filter({ visible: true }).first().waitFor();
    await send(other, phone, 5000);
    await until("prompt", () => prompts().length === 1);
    // Longer than a tab waits before it tries to save a text again.
    await pause(8000);
    for (const tab of [other, page]) {
      await tab.reload();
      await editorOf(tab, phone).waitFor();
      await pause(3000);
      assert(!(await read(tab, phone))?.includes("sent once"), "the text returned");
    }
    assert.deepEqual(draftTexts("n-second"), [], "no draft of a sent text");
    assert.equal(await page.evaluate(() => localStorage.getItem("matrix:joined-draft:n-second")), null);
    assert.deepEqual(prompts().map((row) => row["text"]), ["sent once"]);
  },
  // Two tabs: a person writes over the moved text in the other one. The newer text
  // stays, and the moved one does not return.
  async updateTabs(context, url, phone) {
    const page = await old(context, url, phone);
    offers.add("drafts");
    await page.evaluate(() => localStorage.setItem("matrix:joined-draft:n-second", JSON.stringify({ text: "in between", attachments: [] })));
    dist = newest;
    const other = await context.newPage();
    // The first tab holds the old release and its text. This one moves it.
    for (const end = time() + 30_000; !(await runs(other, newest)); await pause(1000)) {
      assert(time() < end, "the new page");
      await other.goto(url + "?session=n-second");
      await editorOf(other, phone).waitFor();
    }
    await until("the moved text", async () => (await read(other, phone)) === "in between");
    await page.evaluate(() => localStorage.setItem("matrix:composer-draft:n-second", JSON.stringify({ text: "newer", attachments: [] })));
    await pause(8000);
    await other.reload();
    await until("the newer text", async () => (await read(other, phone)) === "newer");
    await pause(3000);
    assert.deepEqual(draftTexts("n-second"), []);
    assert.equal(await other.evaluate(() => localStorage.getItem("matrix:joined-draft:n-second")), null);
    assert.deepEqual(prompts(), []);
  },
  // The stored old page asks for a part that is gone, and recovers by itself.
  async updateMissing(context, url, phone) {
    const page = await old(context, url, phone);
    await type(page, phone, "kept");
    await pause(700);
    const part = phone ? "/assets/MobileApp" : "/assets/DesktopCockpitShell";
    const cut = await page.evaluate(async (part) => {
      const gone: string[] = [];
      for (const name of await caches.keys()) {
        const cache = await caches.open(name);
        for (const { url } of await cache.keys())
          if (new URL(url).pathname.startsWith(part) && (await cache.delete(url)))
            gone.push(new URL(url).pathname);
      }
      return gone;
    }, part);
    assert(cut.length > 0, "nothing was stored");
    renew();
    requests = [];
    await page.reload();
    await editorOf(page, phone).waitFor();
    // The new release may keep the part. The old page then works as a whole and
    // offers the update, because there is text.
    const kept = await Promise.all(cut.map((path) => readFile(join(newest, path)).then(() => true, () => false)));
    if (!kept.includes(true) && requests.some((path) => cut.includes(path))) await until("the new page", () => runs(page, newest));
    else if (!(await runs(page, newest))) {
      await updateButton(page).click();
      await until("the new page", () => runs(page, newest));
    }
    await editorOf(page, phone).waitFor();
    assert.equal(await read(page, phone), "kept");
  },
  // Loads at random moments while the new release arrives. None may hang.
  async updateLoads(context, url, phone) {
    const page = await old(context, url, phone);
    renew();
    for (let load = 0; load < 12; load++) {
      await [() => page.goto(url), () => page.goBack(), () => page.goForward(), () => page.reload()][load % 4]?.();
      await editorOf(page, phone).waitFor();
      await pause(Math.random() * 900);
    }
    // Twelve short stays can all be too short for the download. A longer one is enough.
    await pause(2000);
    await page.reload();
    await editorOf(page, phone).waitFor();
    assert(await runs(page, newest));
  },
  async missing(context, url, phone) {
    const page = await opened(context, url, phone);
    commands = [];
    await page.goto(url + "?session=n-gone");
    await page.getByText("Conversation not found", { exact: false }).first().waitFor();
    if ((await editorOf(page, phone).count()) > 0) {
      await type(page, phone, "to nobody");
      assert(await sendControl(page, phone).isDisabled());
      await attemptUnavailableSend(page, phone, 700);
      assert.equal(await read(page, phone), "to nobody");
    }
    await pause(700);
    assert.deepEqual(prompts(), []);
    assert.equal(await page.getByText(/^History of /).filter({ visible: true }).count(), 0);
  },
  async tabs(context, url, phone) {
    const one = await opened(context, url, phone);
    await one.goto(url + "?session=n-second");
    await one.getByText(history("n-second")).first().waitFor();
    const two = await context.newPage();
    await two.goto(url + "?session=n-third");
    await two.getByText(history("n-third")).first().waitFor();
    commands = [];
    await one.bringToFront();
    await one.reload();
    await settle(one, phone, "n-second");
    await two.bringToFront();
    await two.reload();
    commands = [];
    await settle(two, phone, "n-third");
  },
};

const build = (html: string): string =>
  /name="cowboy-web-build" content="([^"]+)"/.exec(html)?.[1] ?? "no build";
const runs = async (page: Page, dist: string): Promise<boolean> => {
  const wanted = build(await readFile(join(dist, "index.html"), "utf8"));
  return (await page.content().then(build, () => "")) === wanted;
};
/** The earlier page, stored as after some days of use. */
/** The sessions whose newest part is on this device. */
function heldTails(page: Page): Promise<string[]> {
  return page.evaluate(() => new Promise<string[]>((resolve) => {
    const request = indexedDB.open("shared-utils-sync");
    request.onsuccess = () => {
      const keys = request.result.transaction("clients").objectStore("clients").getAllKeys();
      keys.onsuccess = () => { request.result.close(); resolve(keys.result.map(String).filter((key) => key.endsWith(":tail"))); };
    };
  }));
}
/** Scrolls up until this text is on the screen. */
async function back(page: Page, text: string, within = 30_000): Promise<void> {
  const goal = page.getByText(text, { exact: true }).filter({ visible: true }).first();
  await until("earlier text " + text, async () => {
    if (await goal.count() > 0) return true;
    await page.getByText(/^Line \d+\.$/).filter({ visible: true }).first().evaluate((row) => {
      let at: Element | null = row;
      while (at !== null && (at.scrollHeight <= at.clientHeight + 1 || getComputedStyle(at).overflowY === "visible")) at = at.parentElement;
      if (at === null) return;
      // The page follows the newest text until a hand moves it.
      row.dispatchEvent(new WheelEvent("wheel", { deltaY: -at.clientHeight, bubbles: true, cancelable: true }));
      at.scrollBy(0, -at.clientHeight);
    }).catch(() => undefined);
    return false;
  }, within);
}
/** Whether the saved list has this session in this state. */
function storedRow(page: Page, id: string, status: string): Promise<boolean> {
  return page.evaluate(([id, status]) => new Promise<boolean>((resolve) => {
    const request = indexedDB.open("shared-utils-sync");
    request.onsuccess = () => {
      const rows = request.result.transaction("clients").objectStore("clients").openCursor();
      rows.onsuccess = () => {
        const at = rows.result;
        if (at === null) { request.result.close(); return resolve(false); }
        if (!String(at.key).endsWith(":service:sessions")) return at.continue();
        const { sessions } = at.value as { sessions: { id: string; status: string }[] };
        request.result.close();
        resolve(sessions.some((row) => row.id === id && row.status === status));
      };
    };
  }), [id, status] as const);
}
/** Renames and files a session without a line, on a desktop sorts it too. Then
 *  the sign-in has ended, and the page shows its way in again. */
async function waitingChanges(context: BrowserContext, url: string, phone: boolean): Promise<Page> {
  const page = await opened(context, url, phone, ["rename", "folders"]);
  arranged.change("made", { tag: "create", id: "work", name: "Work" });
  arranged.seen.clear();
  await page.goto(url + "?session=n-second");
  await page.getByText(history("n-second")).filter({ visible: true }).first().waitFor();
  await page.waitForFunction(() => Reflect.get(globalThis, "matrixNewAccess") === "ready");
  await until("the folder", () => stored(page, "service:folders", "Work"));
  commands = [];
  arranges = 0;
  unreachable = true;
  for (const line of lines) line.destroy();
  await clickRename((await rowMenu(page, phone, "n-second")).getByRole("menuitem", { name: /^Rename/ }));
  const field = page.locator("[data-rename-input], input[aria-label*=ename]").filter({ visible: true }).first();
  await field.fill("Away title");
  await field.press("Enter");
  await until("the title that waits", () => stored(page, "service:title", "Away title"));
  if (!phone) {
    const from = await rowOf(page, "n-second").boundingBox();
    const to = await rowOf(page, "n-first").boundingBox();
    assert(from !== null && to !== null);
    const down = to.y > from.y;
    await page.mouse.move(from.x + 40, from.y + from.height / 2);
    await page.mouse.down();
    await page.mouse.move(from.x + 40, to.y + (down ? to.height : 0), { steps: 12 });
    await page.mouse.up();
    await until("the order that waits", () => stored(page, "service:order", "reorder"));
  }
  if (phone) {
    await (await rowMenu(page, phone, "n-second")).getByRole("menuitem", { name: /^Move to folder/ }).click();
    await page.locator('[data-folder-pick="work"]').click();
  } else await fileInFirstFolder(page);
  await until("the folder that waits", () => stored(page, "service:folders", "place"));
  signedIn = false;
  unreachable = false;
  await page.evaluate(() => globalThis.dispatchEvent(new Event("online")));
  await page.locator("a[href='/auth/sign-in']").filter({ visible: true }).last().waitFor();
  assert.equal(arranges, 0);
  return page;
}
/** Where this device still holds a title or a text that the service gave it. */
function heldContent(page: Page): Promise<string[]> {
  return page.evaluate(async () => {
    const told = (value: unknown) => /History of|Title n-/.test(String(JSON.stringify(value)));
    const asked = <T,>(ask: IDBRequest<T>) => new Promise<T>((done, fail) => {
      ask.onsuccess = () => done(ask.result);
      ask.onerror = () => fail(new Error(ask.error?.message));
    });
    const held = [localStorage, sessionStorage].flatMap((store) => Object.keys(store).filter((key) => told(store.getItem(key))));
    for (const { name } of await indexedDB.databases()) {
      const database = await asked(indexedDB.open(name ?? ""));
      for (const store of database.objectStoreNames) {
        const rows = database.transaction(store).objectStore(store);
        const [keys, values] = await Promise.all([asked(rows.getAllKeys()), asked(rows.getAll())]);
        held.push(...keys.map(String).filter((_, at) => told(values[at])));
      }
      database.close();
    }
    for (const name of await caches.keys()) {
      if (name.endsWith("-assets")) continue;
      const cache = await caches.open(name);
      for (const key of await cache.keys()) if (told(await (await cache.match(key))?.text())) held.push(name);
    }
    return held;
  });
}
async function fullDevice(context: BrowserContext, url: string, phone: boolean, free: number): Promise<void> {
  const page = await old(context, url, phone);
  const typed = "earlier " + "o".repeat(32_768);
  await type(page, phone, typed);
  await until("the stored text", () => page.evaluate(() => (localStorage.getItem("matrix:joined-draft:n-second") ?? "").length > 32_768));
  // The real limit of the browser, down to the last character.
  const fill = (spare: number): Promise<void> => page.evaluate((spare) => {
    localStorage.removeItem("fill");
    let text = "";
    for (let step = 1 << 23; step >= 1; step = step >> 1)
      try {
        localStorage.setItem("fill", text + "f".repeat(step));
        text += "f".repeat(step);
      } catch { /* Too much. */ }
    if (spare > 0) localStorage.setItem("fill", text.slice(spare));
  }, spare);
  await fill(free);
  renew();
  await updateButton(page).waitFor();
  await updateButton(page).click();
  await until("the new page", () => runs(page, newest));
  await editorOf(page, phone).waitFor();
  const kept = (): Promise<string | null> => page.evaluate(() => {
    const raw = localStorage.getItem("matrix:joined-draft:n-second");
    return raw === null ? null : String(JSON.parse(raw).text);
  });
  // The service takes no draft yet: the text stays here, and the page says so.
  await page.getByText(/Storage on this device was full\. Earlier unsent text in “.*” stays on this device/).first().waitFor();
  assert.equal(await kept(), typed);
  assert.notEqual(await read(page, phone), typed);
  await page.evaluate(() => localStorage.removeItem("fill"));
  await type(page, phone, "newer");
  await until("the newer text", () => page.evaluate(() => (localStorage.getItem("matrix:composer-draft:n-second") ?? "").includes("newer")));
  for (let load = 0; load < 2; load++) {
    await page.reload();
    await until("the newer text", async () => (await read(page, phone)) === "newer");
    await page.getByText(/^Earlier unsent text in “.*” stays on this device/).first().waitFor();
    assert.equal(await kept(), typed);
  }
  offers.add("drafts");
  for (let load = 0; load < 2; load++) {
    await page.reload();
    await until("the draft", () => draftTexts("n-second").length > 0);
    await until("nothing left here", async () => (await kept()) === null);
    await until("the newer text", async () => (await read(page, phone)) === "newer");
  }
  await pause(1500);
  if (results) await page.screenshot({ path: join(results, "earlier-text.png") });
  assert.deepEqual(draftTexts("n-second"), [typed]);
  assert.deepEqual(prompts(), []);
}
async function old(context: BrowserContext, url: string, phone: boolean): Promise<Page> {
  assert(before !== undefined);
  dist = before;
  const page = await opened(context, url, phone);
  for (let load = 0; load < 2; load++) {
    await page.goto(url + "?session=n-second");
    await page.getByText(history("n-second")).filter({ visible: true }).first().waitFor();
    await pause(1500);
  }
  assert(await runs(page, before));
  commands = [];
  return page;
}
const updateButton = (page: Page) =>
  page
    .locator("[data-update-action]")
    .or(page.getByRole("button", { name: /is ready\. Reload/ }))
    .filter({ visible: true })
    .first();
/** Presses Update. The files may still be arriving: then the notice says that it
 *  waits, and the page opens by itself, however slow the line is. */
async function takeUpdate(page: Page): Promise<void> {
  const button = updateButton(page);
  const said = await button.getAttribute("data-update-action") ?? await button.textContent();
  await button.click();
  const since = time();
  await until("the new page after " + String(said), () => runs(page, newest), 120_000);
  console.log("bar said", said, "and the new page came after", time() - since, "ms");
}
/** The service restarts with the new page. */
function renew(): void {
  dist = newest;
  lost = false;
  for (const watcher of pages) watcher.end();
}

const spoken: Prompt = {
  operation: "c-spoken",
  text: "Reply with one short sentence: say hello and remember the **word** cobalt, please.",
};
const version = async (): Promise<string> =>
  /name="cowboy-web-build" content="([^"]+)"/.exec(await readFile(join(newest, "index.html"), "utf8"))?.[1] ?? "";
/** Watches the prompt until it is Markdown. It never loses its bubble, its wrap
 *  or the reading font meanwhile. Tells how long it was source text. */
async function readingDelay(page: Page, within: number): Promise<number> {
  let since: number | undefined;
  const fonts = new Set<string>();
  const end = time() + within;
  for (;;) {
    const seen = await page.evaluate(() => {
      const root = document.getElementById("root");
      if (!root) return undefined;
      const walk = document.createTreeWalker(root, NodeFilter.SHOW_TEXT);
      while (walk.nextNode()) {
        const at = walk.currentNode.parentElement;
        if (!at || !walk.currentNode.textContent?.startsWith("Reply with one short")) continue;
        const { whiteSpace, fontFamily } = getComputedStyle(at);
        let bubble = false;
        for (let up: Element | null = at; up && up !== root; up = up.parentElement)
          bubble ||= parseFloat(getComputedStyle(up).borderTopLeftRadius) > 0;
        const plain = at.closest("[data-markdown-fallback]") !== null;
        return { plain, fontFamily, look: { bubble, wraps: whiteSpace !== "pre" } };
      }
      return undefined;
    }).catch(() => undefined);
    if (seen) {
      since ??= time();
      assert.deepEqual(seen.look, { bubble: true, wraps: true }, "the look of the conversation");
      fonts.add(seen.fontFamily);
      if (!seen.plain) {
        assert.equal(fonts.size, 1, "the reading font: " + [...fonts].join(" | "));
        return time() - since;
      }
    }
    assert(time() < end, "still plain text");
    await pause(40);
  }
}
/** A new installation on a thin line, with a conversation that is shown first. */
async function reads(context: BrowserContext, url: string, phone: boolean, missing: typeof gap): Promise<void> {
  start([]);
  sessions.set("n-second", [spoken]);
  rate = 100_000;
  gap = missing && { ...missing };
  const page = context.pages()[0] ?? (await context.newPage());
  let loads = 0;
  page.on("domcontentloaded", () => loads++);
  await page.goto(url + "?session=n-second", { waitUntil: "commit" });
  const plain = await readingDelay(page, 150_000);
  console.log(`   plain text for ${String(plain)} ms`);
  assert.equal(gap?.times ?? 0, 0, "the file was missed");
  assert.equal(loads, 1, "no reload");
}
async function install(
  context: BrowserContext,
  url: string,
  phone: boolean,
  cut: NonNullable<typeof cutAt>,
  atOnce = false,
): Promise<void> {
  start([]);
  signedIn = false;
  issuer = "approve";
  rate = 150_000;
  // A worker may start caching app.js even before the sign-in click.
  // Withhold the file from its first request, including prefetches.
  const returned = Promise.withResolvers<void>();
  if (atOnce) cutAt = { ...cut };
  else if (cut.after === 0) cutAt = { ...cut, returned: returned.promise };
  const page = context.pages()[0] ?? (await context.newPage());
  await page.goto(url, { waitUntil: "commit" });
  const signIn = page.locator("a[href='/auth/sign-in']").filter({ visible: true }).last();
  await signIn.waitFor({ timeout: 120_000 });
  await signIn.click();
  await page.getByRole("link", { name: "Continue" }).waitFor();
  if (!atOnce && cut.after > 0) cutAt = { ...cut };
  // Cut the whole line only when the app has its recovery script.
  // A navigation commit can still leave WebKit with half a document.
  await Promise.all([
    cutAt?.returned && page.waitForEvent("requestfinished",
      request => request.isNavigationRequest() && request.url() === url),
    page.getByRole("link", { name: "Continue" }).click(),
  ]);
  returned.resolve();
  await opens(page, phone);
  assert.equal(cutAt?.times, 0, "the line was cut");
}
/** The app opens by itself, and says nothing worse than that it loads. */
async function opens(page: Page, phone: boolean): Promise<void> {
  for (const end = time() + 240_000; !(await editorOf(page, phone).isVisible().catch(() => false)); await pause(100)) {
    const seen = await page.evaluate(() => document.querySelector("[role=alert]")?.textContent ?? "").catch(() => "");
    assert(!/Something went wrong|Waiting for the connection/.test(seen), "red: " + seen);
    assert(time() < end, "it never opened");
  }
}

/** Sent while the page connects, on a line whose answers take their own time.
 *  The text stays in sight and arrives exactly once by itself, also when the page
 *  is loaded again or the app is closed in that moment, or when the line is cut. */
async function early(
  context: BrowserContext,
  url: string,
  phone: boolean,
  then: "stay" | "reload" | "close",
  cut: boolean,
): Promise<void> {
  let page = await opened(context, url, phone, ["holdMarks", ...(cut ? ["drafts"] : [])]);
  let answers = 0;
  slow = () => (++answers % 3 === 0 ? 4000 : 300);
  dropped = cut;
  beat(10_000);
  commands = [];
  await page.goto(url + "?session=n-second");
  const text = "early text";
  await editorOf(page, phone).waitFor();
  await type(page, phone, text);
  assert.equal(await read(page, phone), text);
  // Press immediately. Let WebKit finish animating the delivery menu.
  await sendControl(page, phone).click({ timeout: 30_000 });
  if (!phone) await page.locator("[role=menuitem][data-delivery-command=next]").click();
  await until("composer cleared", async () => !(await read(page, phone))?.includes(text), 5000);
  if (then === "reload") await page.reload();
  if (then === "close") {
    const next = await context.newPage();
    await page.close();
    page = next;
    await page.goto(url + "?session=n-second");
  }
  const seen = (what: string) => page.getByText(what).filter({ visible: true }).first();
  await seen(history("n-second")).waitFor({ timeout: 45_000 });
  if (cut) {
    // Every copy is lost. It stands in the conversation all the time, and the
    // page says that it is late.
    await until("first copy", () => cuts.length > 0, 75_000);
    // WebKit can take fifteen seconds to notice a lost answer.
    const begun = time();
    for (; time() < begun + 12_000 || (cuts.length < 2 && time() < begun + 45_000); await pause(500))
      assert(await seen(text).isVisible(), "gone");
    await page.getByRole("button", { name: "Check message", exact: true }).filter({ visible: true }).first().waitFor();
    if (results !== undefined)
      await page.screenshot({ path: join(results, `late-${phone ? "phone" : "desktop"}.png`) });
    assert.deepEqual(prompts(), []);
    assert(cuts.length > 1, "it repeats");
    dropped = false;
  } else for (const end = time() + 75_000; prompts().length === 0 && time() < end; await pause(500))
    assert(await seen(text).isVisible(), "gone");
  slow = undefined;
  await until("one prompt", () => prompts().length > 0);
  await seen(text).waitFor();
  await page.reload();
  await seen(text).waitFor();
  await pause(6000);
  const copies = [...cuts, ...prompts()];
  for (const copy of copies)
    assert.deepEqual([copy["session"], copy["operation"], copy["text"]], ["n-second", copies[0]?.["operation"], text]);
  assert.deepEqual(sessions.get("n-second"), [{ operation: copies[0]?.["operation"], text }]);
  if (cut) assert(!commands.some(row => row["tag"] === "save_draft"));
  await seen(text).waitFor();
}

async function arrived(page: Page, phone: boolean): Promise<void> {
  const drawer = page.getByRole("button", { name: /^Open sessions$/ });
  if (phone && await drawer.isVisible()) await drawer.click();
  await rowOf(page, "n-arrived").filter({ hasText: "Title n-arrived" }).waitFor();
}

async function line(
  context: BrowserContext,
  url: string,
  phone: boolean,
  delay: () => number,
  told = true,
): Promise<void> {
  const page = await opened(context, url, phone, ["holdMarks"]);
  listGate = Promise.withResolvers<void>();
  slow = delay;
  const watches = requests.filter(path => path === "/v1/watch").length;
  addOnConnect = true;
  await page.goto(url + "?session=n-second");
  // The original phone pill stays hidden for a single slow connection.
  // Open its status sheet by the same request as the Sessions drawer.
  const status = () => page.evaluate(() => globalThis.dispatchEvent(new CustomEvent("cowboy:open-sync-sheet")));
  const notice = page.getByText(/^Reconnecting/i).filter({ visible: true });
  if (told) {
    await editorOf(page, phone).waitFor();
    await pause(3000);
    if (phone) await status();
    await notice.first().waitFor();
    if (phone) await page.getByRole("button", { name: "Close", exact: true }).last().click();
  }
  await settle(page, phone, "n-second", undefined, true);
  if (told && phone) await status();
  if (told) await page.getByText(phone ? /^Connected$/ : /^LIVE$/).filter({ visible: true }).first().waitFor();
  assert.equal(await notice.count(), 0, "the notice goes away");
  if (told && phone) await page.getByRole("button", { name: "Close", exact: true }).last().click();
  await arrived(page, phone);
  assert.equal(requests.filter(path => path === "/v1/watch").length, watches + 1, "slow progress must not restart the connection");
}

async function openTrash(page: Page, phone: boolean): Promise<void> {
  if (!phone) {
    await page.getByRole("button", { name: /^Navigator/ }).click();
    await page.getByRole("menuitemradio", { name: /^Trash/ }).click();
  }
  const root = page.locator("[data-session-trash-root]").filter({ visible: true });
  await root.waitFor();
  if ((await root.getAttribute("aria-expanded")) !== "true") await root.click();
}
const rowOf = (page: Page, id: string) =>
  page.locator(`[data-desktop-item="${id}"]`).filter({ visible: true }).first();
/** Restored history can paint before the sign-in is confirmed. Until then the
 *  shortcuts are inactive and nothing is read from the service. */
const confirmed = (page: Page): Promise<unknown> =>
  page.waitForFunction(() => Reflect.get(globalThis, "matrixNewAccess") === "ready");
async function shortcut(page: Page, keys: string): Promise<void> {
  // The keys work from the first answer to the sign-in on, also without a line.
  await page.waitForFunction(() => Reflect.get(globalThis, "matrixNewAccess") !== undefined);
  // WebKit can advertise a Mac even when the test runner runs on Linux.
  const mac = await page.evaluate(() => /mac/i.test(navigator.platform) || /Macintosh/i.test(navigator.userAgent));
  await page.keyboard.press((mac ? "Meta+" : "Control+") + keys);
}
async function fileInFirstFolder(page: Page): Promise<void> {
  // Let Create restore sidebar focus on the next frame before choosing the source.
  await page.evaluate(() => new Promise<void>((done) => requestAnimationFrame(() => requestAnimationFrame(() => done()))));
  await rowOf(page, "n-second").press("m");
  const pick = page.locator("[data-desktop-folder-row] [data-move-pick-label]").first();
  await page.keyboard.press(String(await pick.getAttribute("data-move-pick-label")));
}

/** Expansion can scroll a choice between pointer-down and pointer-up.
 * Charge settling and the click to the same original Playwright deadline. */
async function clickExpanded(control: Locator, timeout = 30_000): Promise<void> {
  const deadline = performance.now() + timeout;
  let timer: ReturnType<typeof setTimeout> | undefined;
  try {
    await Promise.race([
      settledControl(control),
      new Promise<never>((_, reject) => {
        timer = setTimeout(() => reject(new Error(`Expansion timed out for ${control}`)), timeout);
      }),
    ]);
  } finally {
    clearTimeout(timer);
  }
  const remaining = deadline - performance.now();
  assert(remaining > 0, `No click time left for ${control}`);
  await control.click({ timeout: remaining });
}

// The settings sheet slides and the desktop menu grows. Wait for the
// enclosing surface before aiming a pointer at a moving control.
async function settledControl(control: Locator): Promise<void> {
  await control.waitFor();
  await control.evaluate(async (el) => {
    for (let node: Element | null = el; node; node = node.parentElement) {
      await Promise.all(node.getAnimations().filter(a => a.effect?.getTiming().iterations !== Infinity)
        .map(a => a.finished.catch(() => undefined)));
    }
  });
}

async function rowMenu(page: Page, phone: boolean, id: string) {
  const menu = page.getByRole("menu");
  const press = async () => {
    if (phone) return page.getByRole("button", { name: `row actions ${id}`, exact: true }).click();
    await rowOf(page, id).focus();
    await page.keyboard.press("s");
  };
  if (phone) {
    const drawer = page.getByRole("button", { name: /^Open sessions$/ });
    const actions = page.getByRole("button", { name: `row actions ${id}`, exact: true });
    await until("the list or its button", async () => await drawer.isVisible() || await actions.isVisible());
    if (await drawer.isVisible()) await drawer.click();
  }
  await press();
  // A page that has just opened can still move the focus once.
  if (!phone && !(await menu.waitFor({ timeout: 2000 }).then(() => true, () => false))) await press();
  await menu.waitFor();
  // Only the desktop menu names its row.
  if (phone) return menu;
  // A list that still settles opens the menu of a neighbour.
  const label = `${titles.get(id) ?? "Title " + id} actions`;
  const own = async () => await menu.getAttribute("aria-label") === label;
  if (!(await until(label, own, 2000).then(() => true, () => false))) {
    await page.keyboard.press("Escape");
    await menu.waitFor({ state: "hidden" });
    await press();
    await menu.waitFor();
  }
  await until(label, own);
  // The label is present before the popup finishes growing. Wait for the
  // transition on the menu and its ancestors, then check the target again.
  await settledControl(menu);
  assert(await own(), label);
  return menu;
}
/** Types a title into the open field and waits until the service has it. */
async function heldMenu(item: Locator): Promise<void> {
  await item.waitFor();
  await until("unavailable menu item", async () => await item.getAttribute("aria-disabled") === "true");
  assert(await item.isDisabled());
  // The keyboard shortcut uses click(), which must also be refused.
  await item.evaluate(element => (element as HTMLElement).click());
  assert(await item.isVisible());
}

async function clickRename(item: Locator): Promise<void> {
  await settledControl(item);
  await item.click();
}

async function renamed(page: Page, before: string, after: string): Promise<void> {
  const field = page.locator("[data-rename-input], input[aria-label*=ename]").filter({ visible: true }).first();
  await field.waitFor();
  assert.equal(await field.inputValue(), before);
  const count = commands.length;
  await field.fill(after);
  await field.press("Enter");
  await until("rename", () => commands.slice(count).some((row) => row["tag"] === "rename" && row["title"] === after));
  await field.waitFor({ state: "detached" });
  await page.getByText(after).filter({ visible: true }).first().waitFor();
  // The optimistic title precedes acknowledgement. Until then the page
  // refuses a second edit of this session, including the R shortcut.
  await page.locator("[data-rename-pending]").waitFor({ state: "detached" });
  assert.equal(titles.get("n-second"), after);
  assert.equal(commands.filter((row) => row["title"] === after).length, 1);
}
/** The conversation that is open now. */
async function open(page: Page): Promise<string> {
  const shown = page.getByText(/^History of /).filter({ visible: true }).first();
  return String(await shown.textContent()).slice(history("").length);
}
/** One row under the text that is being written. */
const row = (page: Page, text: string) =>
  page.locator("[role=option]").filter({ hasText: text }).filter({ visible: true }).first();
async function fresh(page: Page, phone: boolean, text: string): Promise<void> {
  await editorOf(page, phone).click();
  if (!phone) await page.keyboard.press("i");
  await page.keyboard.press("Control+A");
  await page.keyboard.press("Backspace");
  await page.keyboard.insertText(text);
}
async function said(page: Page, phone: boolean, text: string, within = 12_000): Promise<void> {
  const count = prompts().length;
  const start = time();
  await send(page, phone, 5000);
  await until("prompt " + text, () => prompts().length > count);
  await until("empty editor", async () => (await read(page, phone))?.trimEnd() !== text.replace("\u2060", ""));
  await pause(300);
  assert(time() - start < within, "waited to send");
  assert.equal(String(prompts().at(-1)?.["text"]).trimEnd(), text);
}
async function whole(page: Page, part: Locator): Promise<void> {
  const width = page.viewportSize()?.width ?? 0;
  // The dialog still slides in at first.
  await until("whole part", async () => {
    const box = await part.boundingBox();
    return box !== null && box.x >= 0 && box.x + box.width <= width;
  });
  await pause(400);
}
async function shot(page: Page, name: string, phone: boolean): Promise<void> {
  const engine = page.context().browser()?.browserType().name() ?? "browser";
  if (results !== undefined) await page.screenshot({ path: join(results, `${engine} ${phone ? "phone" : "desktop"} ${name}.png`) });
}
async function creation(page: Page, phone: boolean) {
  if (phone) await page.getByRole("button", { name: /^Open sessions$/ }).click();
  await page.getByRole("button", { name: /new session|create/i }).first().click();
  const form = page.getByRole("dialog", { name: "Create" });
  await until("choices", () => form.getByRole("button", { name: START }).isEnabled());
  return form;
}
/** A started call stands where it was started, live and after a reload. Older
 *  sessions have no anchor, only the card of the tool that started it. */
async function callRows(context: BrowserContext, url: string, phone: boolean, anchored: boolean): Promise<void> {
  const page = await opened(context, url, phone, ["calls", ...(anchored ? ["callAnchor"] : [])]);
  const rows = page.locator("[data-call-row]").filter({ visible: true });
  const tell = (id: string): void => {
    for (const watcher of pages) watcher.write(JSON.stringify({ session: id }) + "\n");
  };
  assert.equal(await rows.count(), 0);
  offers.add("callRows");
  tell("n-open");
  tell("n-first");
  const once = async (when: string): Promise<void> => {
    await rows.first().waitFor({ timeout: 8000 });
    await pause(300);
    assert.equal(await rows.count(), 1, when);
    assert.equal(await rows.first().getAttribute("data-call-row"), callNumber("n-open"), when);
    assert.match(await rows.first().innerText(), /Check n-open/, when);
    const [start, row, read] = await Promise.all([page.getByText(/review\.start/), rows, page.getByText(/not finished yet/)]
      .map(async (found) => (await found.filter({ visible: true }).first().boundingBox())?.y ?? Number.NaN));
    assert(start! < row! && row! < read!, `${when}: ${String(start)} ${String(row)} ${String(read)}`);
    assert.equal(await page.locator('[data-tool-status="failed"]').count(), 0, when);
  };
  await once("live");
  if (results !== undefined) await page.screenshot({ path: join(results, `callRows-${phone ? "phone" : "desktop"}-${anchored ? "anchor" : "old"}.png`) });
  await page.reload();
  await once("reload");
  called.set("n-open", "finished");
  tell("n-open");
  tell("n-first");
  await once("ended");
  await page.reload();
  await once("ended and reload");
  // The same call goes on: a new round, and the one before stays where it was.
  offers.add("callRounds");
  called.set("n-open", "open");
  tell("n-open");
  tell("n-first");
  // The list is virtual: its order in the page is not the order on the screen.
  const one = (id: string) => page.locator(`[data-call-row="${id}"]`).filter({ visible: true });
  const both = async (when: string, last: RegExp): Promise<void> => {
    await rows.nth(1).waitFor({ timeout: 8000 });
    await pause(300);
    assert.equal(await rows.count(), 2, when);
    assert.match(await one(firstRound).innerText(), /Done/, when);
    assert.match(await one(callNumber("n-open")).innerText(), last, when);
    const tops = await Promise.all([page.getByText(/review\.start/), one(firstRound), page.getByText(/not finished yet/), page.getByText(/calls\.continue/), one(callNumber("n-open"))]
      .map(async (found) => (await found.filter({ visible: true }).first().boundingBox())?.y ?? Number.NaN));
    assert(tops.every((top, n) => n === 0 || top > tops[n - 1]!), `${when}: ${tops.join(" ")}`);
  };
  await both("continued", /Working/);
  await page.reload();
  await both("continued and reload", /Working/);
  if (results !== undefined) await page.screenshot({ path: join(results, `callRounds-${phone ? "phone" : "desktop"}-${anchored ? "anchor" : "old"}.png`) });
  called.set("n-open", "finished");
  tell("n-open");
  tell("n-first");
  await until("both ended", async () => /Done/.test(await one(callNumber("n-open")).innerText()));
  await both("both ended", /Done/);
  unreachable = true;
  for (const line of lines) line.destroy();
  await page.reload({ waitUntil: "commit" });
  const pending = page.locator("[data-call-row-pending]");
  await pending.first().waitFor({ timeout: 10000 });
  assert.equal(await pending.count(), 2);
  assert.deepEqual(await pending.evaluateAll(nodes => nodes.flatMap(node =>
    node.getAnimations({ subtree: true }).filter(a => a.effect?.getTiming().iterations === Infinity)
      .map(a => a.id))), []);
}
async function opened(
  context: BrowserContext,
  url: string,
  phone: boolean,
  offered: readonly string[] = [],
): Promise<Page> {
  start(offered);
  const page = context.pages()[0] ?? (await context.newPage());
  await page.goto(url);
  await page.waitForFunction(() => navigator.serviceWorker.controller?.state === "activated");
  await editorOf(page, phone).waitFor();
  await page.getByText(/^History of /).filter({ visible: true }).first().waitFor();
  await confirmed(page);
  // The saved list is written after the live one. Later loads start from it.
  await until("saved list", async () => await saved(page));
  return page;
}
/** Whether the page has written this text of a session down on the device. */
async function stored(page: Page, id: string, text: string): Promise<boolean> {
  return page.evaluate(([id, text]) => new Promise<boolean>((resolve) => {
    const request = indexedDB.open("shared-utils-sync");
    request.onerror = () => resolve(false);
    request.onsuccess = () => {
      const db = request.result;
      const names = [...db.objectStoreNames];
      let left = names.length, found = false;
      const done = () => { db.close(); resolve(found); };
      if (left === 0) return done();
      for (const name of names) {
        const cursor = db.transaction(name).objectStore(name).openCursor();
        cursor.onerror = () => { if (--left === 0) done(); };
        cursor.onsuccess = () => {
          const at = cursor.result;
          if (!at) { if (--left === 0) done(); return; }
          if (JSON.stringify([at.key, at.value]).includes(id!) && JSON.stringify(at.value).includes(text!)) found = true;
          at.continue();
        };
      }
    };
  }), [id, text] as const);
}
/** What the service holds when a case begins. */
function start(offered: readonly string[]): void {
  layoutRevision = 0;
  replies.clear();
  layoutValues = {};
  renews = { revision: 0, values: { ...renewalValues }, choice: null };
  uploadRefusal = undefined;
  projectsBad = 0;
  unsent.clear();
  ledgerMark = "a".repeat(24);
  keptBack.clear();
  pauseAnswer = pauseRead = undefined;
  moved.clear();
  // A completed call gets a named chip for ten minutes. A long suite
  // must start this fixture clock per case, not at process launch.
  at = time() - 60_000;
  rate = undefined;
  cutAt = undefined;
  gap = undefined;
  offers = new Set(offered);
  installedExtension = false;
  installAnswers = [];
  Object.assign(signIn, { provider: offers.has("google") ? "antigravity" : offers.has("apiKey") ? "matrix-pi-deepseek" : "codex", id: "", state: "", code: "", until: 0, slow: 0, polls: 0, verdict: "" });
  chosenModes.clear();
  distant.clear();
  titles.clear();
  trashed.clear();
  contents.clear();
  erased.clear();
  notes.clear();
  purged.length = 0;
  kept.clear();
  retention = { revision: 0, days: 30 };
  loseErase = false;
  asleep.clear();
  if (offers.has("changing")) {
    asleep.add("n-first");
    asleep.add("n-third");
  }
  pushRefuses = false;
  muted.clear();
  drafted.clear();
  arranged = new Arrangement();
  copies.clear();
  forkReceipts.clear();
  loseFork = false;
  named.clear();
  if (offers.has("quota")) named.add("n-second");
  searches = [];
  looks = [];
  machine = "here";
  agentShows = undefined;
  running = undefined;
  failedStart = undefined;
  signedIn = true;
  unreachable = false;
  hanging = false;
  dropped = false;
  cuts.length = 0;
  commandFailure = undefined;
  beats?.();
  addOnConnect = false;
  awayEnd = 0;
  busyTail = undefined;
  extended = false;
  tailGate?.resolve();
  tailGate = undefined;
  devices = [];
  listGate?.resolve();
  listGate = undefined;
  held = 0;
  slow = undefined;
  lost = false;
  requests = [];
  commands = [];
  sessions.clear();
  for (const id of ["n-first", "n-second", "n-third"]) sessions.set(id, []);
  called.clear();
  trashRoots.clear();
  if (offers.has("calls"))
    for (const [id, state] of [["n-open", "open"], ["n-done", "finished"]] as const) {
      sessions.set(id, []);
      called.set(id, state);
      titles.set(id, "Check " + id);
    }
}
/** The device copy of the list, which paints before the service answers. */
const saved = (page: Page): Promise<boolean> =>
  page.evaluate(async () => {
    for (const { name } of await indexedDB.databases()) {
      const db = await new Promise<IDBDatabase>((ok, no) => {
        const open = indexedDB.open(name ?? "");
        open.onsuccess = () => ok(open.result);
        open.onerror = () => no(open.error);
      });
      try {
        for (const store of db.objectStoreNames) {
          const rows = await new Promise<unknown[]>((ok, no) => {
            const all = db.transaction(store).objectStore(store).getAll();
            all.onsuccess = () => ok(all.result);
            all.onerror = () => no(all.error);
          });
          if (rows.some((row) => /"sessions":\[.*n-third/.test(JSON.stringify(row)))) return true;
        }
      } finally {
        db.close();
      }
    }
    return false;
  }).catch((error: unknown) => {
    // WebKit can refuse a read of its own storage for a moment. The page reads
    // again then, and so does the caller.
    if (String(error).includes("UnknownError")) return false;
    throw error;
  });
const sendControl = (page: Page, phone: boolean) =>
  page.locator(phone ? '[data-mobile-primary-composer] button:is([aria-label="send"],[aria-label="Choose delivery"],[aria-label="Enqueue message"])' : '[data-composer-action="send"]').first();

/** Assert the rendered title and the transcript before pressing Send. */
async function destination(page: Page, phone: boolean, id: string, expectedTitle = "Title " + id): Promise<void> {
  const title = phone
    ? `[data-rename-surface="title"][data-rename-key="${id}"]`
    : `[data-desktop-tab="${id}"][aria-selected="true"]`;
  await page.locator(title).filter({ visible: true, hasText: expectedTitle }).first().waitFor();
  await page.locator(`[data-transcript-session="${id}"]`).getByText(history(id)).filter({visible:true}).first().waitFor();
}
/** Type and send at once. A session that this device knows takes the text into
 *  the outbox of the page, and it goes when the list is there. For another one
 *  Send stays off, and the person sends it then. */
async function settle(page: Page, phone: boolean, id: string, expectedTitle?: string, known = false): Promise<void> {
  const early = "early " + id;
  const waiting = !!listGate || held > 0 || slow !== undefined;
  if (waiting) {
    await editorOf(page, phone).waitFor();
    // For a moment the page shows the conversation of before, with its editor.
    await page.locator(`[data-transcript-session="${id}"]`).filter({ visible: true }).first().waitFor();
    await type(page, phone, early);
    if (listGate && !known) {
      assert(await sendControl(page, phone).isDisabled(), "Send is on before the live list");
      assert.equal(await page.locator("[data-transcript-session]").filter({visible:true}).first().getAttribute("data-transcript-session"), id);
      await page.keyboard.press("Control+Enter");
    }
    if (known) await send(page, phone, 5000);
    else await attemptUnavailableSend(page, phone, 500);
    if (known) {
      await until("in the outbox", async () => !(await read(page, phone))?.includes(early));
      await page.getByText(early, { exact: true }).filter({ visible: true }).first().waitFor();
      await pause(1500);
    }
    assert.deepEqual(prompts(), [], "sent before the live list");
    listGate?.resolve();
    listGate = undefined;
  }
  await until(
    "history of " + id,
    async () => (await page.getByText(history(id)).filter({ visible: true }).count()) > 0,
  ).catch(async (error: unknown) => {
    console.error("Expected", id, "saw", await page.locator("[data-transcript-session]").first().getAttribute("data-transcript-session", { timeout: 500 }).catch(() => null));
    throw error;
  });
  await destination(page, phone, id, expectedTitle);
  if (waiting && !known) await until("Send enabled", () => sendControl(page, phone).isEnabled());
  await pause(600);
  held = 0;
  if (waiting && known) {
    await until("sent by itself", () => prompts().length > 0);
    await pause(3000);
    assert.equal((await read(page, phone))?.includes(early), false);
    await page.getByText(early, { exact: true }).filter({ visible: true }).first().waitFor();
    assert.deepEqual(sessions.get(id)?.map(row => row.text), [early]);
  } else if (waiting) {
    assert.deepEqual(prompts(), [], "sent by itself after the live list");
    assert.equal(await read(page, phone), early, "typed text is kept");
  } else await type(page, phone, early);
  if (!waiting || !known) await send(page, phone, 5000);
  await until("prompt", () => prompts().length > 0);
  await pause(300);
  assert.deepEqual(
    prompts().map((row) => [row["session"], row["text"]]),
    [[id, early]],
  );
  const shown = await page.getByText(/^History of /).filter({ visible: true }).allTextContents();
  assert(shown.length > 0 && shown.every((text) => text === history(id)), shown.join());
}

// Release jobs reconcile the complete inventory before launching any shards.
if (process.argv[2] === "--inventory") {
  console.log(JSON.stringify(Object.keys(cases)));
  process.exit(0);
}
const dir = await mkdtemp(join(tmpdir(), "matrix-select-"));
const [key, cert] = [join(dir, "key"), join(dir, "cert")];
execFileSync(
  "openssl",
  ["req", "-x509", "-newkey", "rsa:2048", "-nodes", "-days", "1", "-subj", "/CN=localhost"].concat(
    ["-keyout", key, "-out", cert],
  ),
  { stdio: "ignore" },
);
// Chromium stores nothing from a host whose certificate errors are ignored as a
// whole. This key alone is trusted, so the browser's cache works as in life.
const spki = createHash("sha256").update(new X509Certificate(await readFile(cert)).publicKey.export({ type: "spki", format: "der" })).digest("base64");
const server = createSecureServer({ allowHTTP1: true, key: await readFile(key), cert: await readFile(cert) }, (ask, answer) => {
  const reply = answer as unknown as ServerResponse;
  if (ask.url === CLOCK) return void reply.writeHead(204).end();
  serving(() => readText(ask))
    .then((body) => serving(() => serve(new URL(ask.url ?? "/", "https://localhost").pathname, body, reply)))
    .catch((error: unknown) => {
      console.error(error);
      reply.destroy();
    });
});
const lines = new Set<{ destroy(): unknown }>();
const counted = (line: { destroy(): unknown; on(event: string, done: () => void): unknown }): void => {
  if (unreachable) return void line.destroy();
  lines.add(line);
  line.on("close", () => lines.delete(line));
  line.on("error", () => undefined);
};
/** Without a network there is no handshake either. */
const reachable = (line: { destroy(): unknown }): void => {
  if (unreachable) line.destroy();
};
server.on("connection", reachable);
server.on("secureConnection", counted);
server.on("sessionError", () => undefined);
await new Promise<void>((ready) => server.listen(0, "127.0.0.1", ready));
const address = server.address();
assert(record(address));
const url = `https://localhost:${String(address["port"])}/`;
/** An earlier page can name a second host for its files. Here it must do without. */
const elsewhere = before && /<meta name="matrix-bundle" content="([^"]+)"/.exec(await readFile(join(before, "index.html"), "utf8").catch(() => ""))?.[1];
const chosen = process.argv.slice(2);
const exact = chosen[0] === "--exact";
if (exact) chosen.shift();
let failed = 0;
try {
  for (const [engine, browser] of [["chromium", chromium], ["webkit", webkit]] as const)
    for (const phone of [true, false])
      for (const [name, run] of Object.entries(cases)) {
        if (!exact && bundle && phone !== (engine === "webkit")) continue;
        if ((name === "updateInstalled") !== Boolean(transition)) continue;
        const label = `${engine}-${phone ? "phone" : "desktop"} ${name}`;
        // Only the earlier editor writes the legacy joined-draft format.
        before = ["updateFull", "updateNearlyFull", "updateTabs", "updateSent"].includes(name)
          ? process.env["PAGE_MIGRATION"] ?? process.env["PAGE_BEFORE"]
          : process.env["PAGE_BEFORE"];
        if (name.startsWith("update") && before === undefined) continue;
        dist = newest;
        if (name.startsWith("gap-") && !chosen.some(part => part.includes("gap-"))) continue;
        if (exact ? !chosen.includes(label) : chosen.length > 0 && !chosen.some((part) => label.includes(part))) continue;
        for (let round = 1; round <= rounds; round++) {
          fault = "";
          const context = await browser.launchPersistentContext(join(dir, label + String(round)), {
            args: engine === "chromium" ? ["--ignore-certificate-errors-spki-list=" + spki] : [],
            ignoreHTTPSErrors: true,
            isMobile: phone,
            hasTouch: phone,
            // A worker would answer the second request from what it stored.
            serviceWorkers: name === "textFont" ? "block" : "allow",
            viewport: phone ? { width: 390, height: 844 } : { width: 1400, height: 920 },
          });
          context.setDefaultTimeout(30_000);
          const broken: string[] = [];
          await context.exposeFunction("policyBroken", (what: string) => broken.push(what));
          await context.addInitScript(() =>
            addEventListener("securitypolicyviolation", (event) => {
              (globalThis as unknown as { policyBroken: (what: string) => void }).policyBroken(
                `${event.violatedDirective} ${event.blockedURI} ${event.sourceFile}:${String(event.lineNumber)}`,
              );
            }),
          );
          const foreign: string[] = [];
          const under = new Set<Asked>();
          for (const end of ["requestfinished", "requestfailed"] as const) context.on(end as "requestfinished", asked => { under.delete(asked); });
          context.on("request", (asked) => {
            under.add(asked);
            const { protocol, host, pathname } = new URL(asked.url());
            if (name.startsWith("loginChoices") && asked.isNavigationRequest() && [signInAddress,deviceAddress].includes(asked.url())) return;
            if (new URL(asked.url()).origin === elsewhere) return;
            if (/^https?:$/.test(protocol) && host !== new URL(url).host && pathname !== "/issuer" && pathname !== CLOCK && !(name === "linkKinds" && host.endsWith(".example.invalid"))) foreign.push(asked.url());
          });
          const stopped = await follow(context);
          const began = performance.now();
          try {
            await run(context, url, phone);
            assert.deepEqual([broken, foreign], [[], []], "policy or foreign requests");
            assert.deepEqual(requests.filter((path) => /^\/(api|ws|v1\/archive)/.test(path)), []);
            console.log("ok", label, round, Math.round(performance.now() - began), "ms");
          } catch (error) {
            failed++;
            if (bundle) console.error("requests", requests.slice(0, 6), "policy", broken.slice(0, 2));
            console.error(error instanceof Error ? error.stack?.split("\n").filter(line => line.includes("select.mts") || line.includes("gap.mts")).slice(0, 6).join("\n") : error);
            console.error("under way", [...under].slice(0, 12).map(asked => new URL(asked.url()).pathname));
            const sent = prompts().map((row) => row["session"]);
            console.log("FAILED", label, round, String(error).slice(0, 400), "prompts to:", sent);
            if (results !== undefined)
              await context.pages()[0]?.screenshot({ path: join(results, `${label}-${String(round)}.png`) }).catch(() => undefined);
          } finally {
            listGate?.resolve();
            listGate = undefined;
            await stopped();
            await context.close();
          }
        }
      }
} finally {
  beats?.();
  for (const line of lines) line.destroy();
  server.close();
  await rm(dir, { recursive: true, force: true });
}

process.exitCode = failed === 0 ? 0 : 1;
