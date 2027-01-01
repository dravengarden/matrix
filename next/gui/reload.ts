import { isTruthy, nonEmpty } from "./truth.ts";
import type { T_RecordPage } from "../crates/service/contract.generated.ts";
import type { Service } from "./service.ts";

const conflict = (reason: string): Response => new Response(reason, { status: 409 });

/** Only the initial gesture may stop a turn. Wait for terminal evidence
 * before asking for a reload. A lost answer never causes a second stop. */
export async function reload(
  service: Service,
  session: string,
  confirm: boolean,
  current: string | undefined,
  history: () => Promise<Pick<T_RecordPage,"summary">>,
  seen?:string,
): Promise<Response> {
  const operation = "c-" + crypto.randomUUID();
  if ((current != null && current !== "") && !confirm) return conflict("session has an active turn; confirm reload to stop it before retrying");
  if (confirm) {
    if ((current == null || current === "")) return conflict("Open the running conversation and check the turn before stopping.");
    const stopped = await service.command({ tag: "stop", session, operation: "s-" + operation, prompt: current },seen);
    if (stopped.tag !== "ok" || stopped.response.tag !== "accepted" ||
        stopped.response.session !== session || stopped.response.operation !== "s-" + operation)
      return conflict("Stop was not confirmed. Check the conversation before reloading.");
    let ended = false;
    let last: Summary | undefined;
    for (let step = 0; step < 20; step++) {
      const latest = await history();
      last = latest.summary;
      if (latest.summary.queued > 0) return conflict("Check the waiting prompts before reloading.");
      if (latest.summary.activity === "idle") {
        ended = true;
        break;
      }
      await new Promise<void>((resolve) => setTimeout(resolve, 250));
    }
    if (!ended) return conflict(keptStop(last) ?? "Still waiting for the turn to end. Check the conversation.");
  }
  const answer = await service.command({ tag: "hibernate", session, operation, reload: true });
  if (answer.tag === "refused") return conflict(answer.reason.replace(/^not accepted: /, ""));
  if (answer.tag === "ok" && answer.response.tag === "stored" &&
      answer.response.session === session && answer.response.operation === operation)
    return new Response(null, { status: 202 });
  return new Response("Reload unconfirmed. Check the session before trying again.", { status: 503 });
}

/** The Machine is back and its worker is not. The service settles it within a minute. */
export function gone(row: Summary): boolean {
  return row.issue?.input_id.startsWith("worker:") === true &&
    row.issue.reason.includes("The Machine came back without the agent's process.");
}
const STOP_KEPT = "The Machine is not connected. Stop is kept and takes effect when it is back.";
/** A Stop the Machine cannot hear yet. */
export function keptStop(row: Summary | undefined): string | undefined {
  return row?.activity === "stopping" && row.issue?.input_id === "floor" && row.issue.reason === "Machine disconnected"
    ? STOP_KEPT : undefined;
}

const DELIVERY = "worker:delivery:";

export function deliveryAttempt(row: T_RecordPage["summary"]): string | undefined {
  const key = row.issue?.input_id;
  return key?.startsWith(DELIVERY) === true || key?.startsWith("worker:end:") === true ? key : undefined;
}

// An explicit Reload can end only the attempt named by the visible warning.
// Never fold the later Resume into this click, even if the worker exits now.
export async function endDelivery(
  service: Service,
  session: string,
  issue: string,
  history: () => Promise<Pick<T_RecordPage,"summary">>,
): Promise<Response> {
  const { summary } = await history();
  const worker = summary.worker;
  const end = /^worker:end:([^:]+):(0|[1-9][0-9]*)$/.exec(issue);
  const attempt = worker?.attempt_id;
  if (summary.session !== session || deliveryAttempt(summary) !== issue ||
      isTruthy(summary.holds?.length) || summary.trashed_ms !== undefined || worker == null || (attempt == null || attempt === "") ||
      !(end != null ? end[1] === attempt && (worker.state === "unknown" || worker.state === "ending")
            : issue === DELIVERY + attempt && worker.state === "available"))
    return conflict("The worker changed. Check the conversation before reloading.");
  const operation = "end-" + attempt + (end != null && end[2] !== "0" ? "-" + end[2] : "");
  const result = await service.command({ tag: "end_worker", session, operation, attempt_id: attempt });
  if (result.tag === "refused") return conflict(result.reason);
  if (result.tag === "ok" && result.response.tag === "accepted" &&
      result.response.session === session && result.response.operation === operation)
    return new Response(null, { status: 202 });
  return new Response("End unconfirmed. Check the worker before continuing.", { status: 503 });
}

declare global {
  var matrixLaunchAsk: ((question: Parameters<NonNullable<typeof globalThis.matrixAsk>>[0] & {
    readonly session: string;
  }) => Promise<boolean>) | undefined;
}

type Summary = T_RecordPage["summary"];
const FORCE = "worker:force:";
const RETURNED = "worker:returned:";
const LATE = "worker:late:";

/** Reload is only the entry point. Each action requires a separate decision. */
export function launchAction(row: Summary): "End" | "End again" | "End anyway" | "Resume" | "新建工作目录" | "重试准备" | undefined {
  if (row.trashed_ms !== undefined || isTruthy(row.holds?.length) ||
      (row.provider !== "codex" && row.provider !== "antigravity")) return;
  const key: string | undefined = row.issue?.input_id;
  if (row.issue?.state === "held" && key?.startsWith("worktree-") === true && row.worker == null) {
    if (row.issue.reason.startsWith("The worktree existed already")) return row.provider === "antigravity" ? "重试准备" : "新建工作目录";
    if (row.issue.reason.startsWith("Worktree preparation failed.") || row.issue.reason.startsWith("Checkout attestation failed.")) return "重试准备";
  }
  if (row.start.tag === "unknown" && row.again === "offered" && row.worker == null && (key == null || key === ""))
    return "Resume";
  if ((row.again != null) || (key == null || key === "") || row.worker == null) return;
  const effect = "end:" + row.session + ":";
  if (key.startsWith(RETURNED + effect) &&
      (row.worker.state === "available" || row.worker.state === "unknown")) return "End again";
  // A worker that attached after its start was settled as failed.
  if (key === LATE + row.worker.attempt_id && row.worker.state === "available") return "End";
  if (row.start.tag !== "unknown" || row.worker.state !== "unknown" ||
      row.worker.attempt_id !== row.start.attempt_id) return;
  if (key === row.start.attempt_id) return "End";
  if (key.startsWith(FORCE + effect)) return "End anyway";
  return undefined;
}

/** A start without a worker. Only a worker gets prompts, so none was sent.
 * "checking": nobody knows yet whether it runs. The service settles that when
 * the Machine is there. Reload still leads to End for a case it cannot settle.
 * Only for the providers whose lost starts the service settles. */
export function startGap(row: Summary): "failed" | "checking" | undefined {
  if (row.trashed_ms !== undefined || isTruthy(row.holds?.length) ||
      (row.provider !== "codex" && row.provider !== "antigravity")) return;
  if (row.start.tag === "refused")
    return row.issue?.input_id.startsWith(LATE) === true || row.worker?.state === "ending" ? undefined : "failed";
  const action = launchAction(row);
  if (action === "Resume") return "failed";
  return action === "End" || action === "End anyway" ? "checking" : undefined;
}

/** What a person reads. A missing worker program or an unanswered start says nothing more to them. */
export function startGapText(row: Summary, gap: "failed" | "checking"): string {
  const waits = row.queued > 0;
  if (gap === "checking")
    return (waits ? "Not sent yet. " : "") + "Checking whether the session started. If this takes more than a minute, reload the session runtime";
  const why = row.start.tag === "refused" ? row.start.reason.replace(/\.$/, "") : "";
  const plain = why === "" || why === "No worker started" || why.startsWith("no worker executable registered for generation ");
  return (waits ? "Not sent. " : "") + "The session did not start" + (plain ? "" : ": " + why);
}

export async function recoverLaunch(
  service: Service,
  row: Summary,
  history: () => Promise<Pick<T_RecordPage,"summary">>,
  resume: () => Promise<Response>,
  signal: AbortSignal,
): Promise<Response> {
  const action = launchAction(row);
  if ((action == null)) return conflict("Check the worker before continuing.");
  const { session, issue, start, worker } = row;
  if ((action === "新建工作目录" || action === "重试准备") && issue != null) {
    const fresh = action === "新建工作目录";
    const ticket = issue.input_id;
    if (await globalThis.matrixLaunchAsk?.({
      session, title: action + " · " + (nonEmpty(row.title) ?? session),
      text: fresh ? "原目录可能不完整。保留原目录，在新目录中继续处理等待的消息。" :
        issue.reason.startsWith("The worktree existed already") ? "请先在机器上移走并保留原目录。重试会在原位置准备新目录，继续处理等待的消息。"
          : "修复原因后再试。准备好工作目录后，会继续处理等待的消息。",
      confirm: action, cancel: "取消", signal,
    }) !== true) return conflict("已取消，没有改动。");
    const { summary: now } = await history();
    if (signal.aborted || now.session !== session || now.issue?.input_id !== ticket || launchAction(now) !== action)
      return conflict("会话状态已变化，请重新查看。");
    const operation = "c-" + crypto.randomUUID();
    const result = await service.command({ tag: "reevaluate", session, operation, input_id: (fresh ? "fresh:" : "retry:") + ticket });
    if (result.tag === "refused") return conflict(result.reason);
    return result.tag === "ok" && result.response.tag === "accepted" &&
      result.response.session === session && result.response.operation === operation
      ? new Response(null, { status: 202 }) : new Response("尚未确认，请先查看会话。", { status: 503 });
  }
  // Nothing was sent and no worker is left. The Reload dialog was the question.
  if (action === "Resume") {
    const { summary: now } = await history();
    return signal.aborted || now.session !== session || launchAction(now) !== action ||
      start.tag !== "unknown" || now.start.tag !== "unknown" || now.start.attempt_id !== start.attempt_id
      ? conflict("The session changed. Check the conversation before continuing.") : resume();
  }
  const text = action === "End anyway"
    ? "Check that the original process has stopped. Its exit is unconfirmed and it may still be running. End anyway releases its place. The saved message needs a separate Resume."
    : "Ask this worker to end. Your saved message will wait for a separate Resume.";
  if (await globalThis.matrixLaunchAsk?.({
    session, title: action + " · " + (nonEmpty(row.title) ?? session), text, confirm: action, cancel: "Cancel", signal,
  }) !== true) return conflict("Cancelled. Nothing changed.");
  const { summary: now } = await history();
  if (signal.aborted || now.session !== session || launchAction(now) !== action ||
      now.issue?.input_id !== issue?.input_id || now.worker?.attempt_id !== worker?.attempt_id ||
      (start.tag === "unknown" && (now.start.tag !== "unknown" || now.start.attempt_id !== start.attempt_id)))
    return conflict("The worker changed. Check the conversation before continuing.");
  if (worker == null || issue == null) return conflict("Check the worker.");
  const operation = "c-" + crypto.randomUUID();
  const result = await service.command(action === "End anyway"
    ? { tag: "end_anyway", session, operation, end_id: issue.input_id.slice(FORCE.length) }
    : { tag: "end_worker", session, operation, attempt_id: worker.attempt_id });
  if (result.tag === "refused") return conflict(result.reason);
  if (result.tag === "ok" && result.response.tag === "accepted" &&
      result.response.session === session && result.response.operation === operation)
    return new Response(null, { status: 202 });
  return new Response("End unconfirmed. Check the conversation.", { status: 503 });
}
