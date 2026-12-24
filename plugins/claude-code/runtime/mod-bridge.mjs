import { createHash, randomBytes, timingSafeEqual } from "node:crypto";
import { chmod, lstat, mkdtemp, readFile, rm } from "node:fs/promises";
import { createServer } from "node:http";
import { join } from "node:path";
import { AGENT_ID, NATIVE_TOOLS } from "./tools.mjs";
import { SpentCalls } from "./mod-bridge-ledger.mjs";
import {
  formatPostEditNote,
  PostEditDedupe,
  postEditDedupeKey,
} from "../../../components/provider-runtime/post-edit-notes.mjs";

const MAX_FRAME = 16 * 1024 * 1024;

// The session values native puts in a Bash command's environment.
function shellSession(value) {
  return (
    value &&
    typeof value === "object" &&
    !Array.isArray(value) &&
    Object.keys(value).every((key) => ["sessionId", "effort"].includes(key)) &&
    (value.sessionId === undefined || /^[a-zA-Z0-9-]{1,128}$/.test(value.sessionId)) &&
    (value.effort === undefined || /^[a-z]{1,16}$/.test(value.effort))
  );
}
const BODY_KEYS = {
  "/tool": [
    "id,input,tool",
    "id,input,owner,tool",
    "id,input,shell,tool",
    "id,input,owner,shell,tool",
  ],
  "/result": ["id"],
  "/cancel": ["id"],
  "/withdraw": ["id"],
  "/task-wait": ["afterSeq,id"],
  "/keeper-task-list": ["id"],
  "/keeper-task-stop": ["generation,id,owner"],
  "/keeper-task-ack": ["generation,id,nativeTaskId,owner"],
  "/task-bind": ["id,nativeTaskId,ownerSessionId,toolUseId"],
  "/task-mirror-state": ["id,nativeTaskId"],
  "/task-mirror-stop": ["id,nativeTaskId"],
  "/task-mirror-stop-ack": ["id,nativeTaskId"],
  "/task-deadline": ["id"],
  "/agent": ["agentId,outputFile,owner,toolUseId"],
  "/agent-complete": ["agentId,answer,isAborted,reason"],
  "/agent-stop": ["agentId"],
  "/agent-resume": ["agentId"],
  "/agent-idle": ["agentId"],
  "/permission": ["id,input,reason,source,tool", "id,input,owner,reason,source,tool"],
  "/resolve": ["path"],
  "/hook": null,
  "/link": ["path"],
  "/local-release": ["path"],
  "/post-edit": ["path", "callId,path"],
  "/post-edit-ack": ["ackToken,delivered"],
  "/mcp-start": ["env,server"],
  "/mcp-write": ["data,id"],
  "/mcp-read": ["afterSeq,id"],
  "/mcp-stop": ["id"],
};

// The session variables native gives a stdio MCP server, as the relay
// received them.
function mcpEnvironment(value) {
  return (
    value &&
    typeof value === "object" &&
    !Array.isArray(value) &&
    Object.entries(value).every(
      ([key, item]) =>
        ["CLAUDECODE", "CLAUDE_CODE_SESSION_ID"].includes(key) &&
        typeof item === "string" &&
        /^[a-zA-Z0-9-]{1,128}$/.test(item),
    )
  );
}
const MCP_ID = /^[a-f0-9]{8}(?:-[a-f0-9]{4}){3}-[a-f0-9]{12}$/;

// Private per-process endpoint. The existing authenticated Cowboy execution
// connection still owns remote operations, reconnect and effect deduplication.
// Each observation holds a pending Mods fetch. Meanwhile Claude 2.1.287 starts
// no new turn (a running turn's TaskStop and other agents' calls still
// proceed; tools/claude_mods_native_baseline.json), so keep the idle hold
// short; a ready result is still answered immediately.
// A hook may read native's transcript; the target gets a bounded copy of
// one under native's own projects directory, never another runtime file.
const MAX_TRANSCRIPT = 8 * 1024 * 1024;

// The target cache of one native transcript file.
function transcriptKey(path) {
  return createHash("sha256").update(path).digest("hex").slice(0, 16);
}

async function transcriptCopy(path, root) {
  if (
    typeof path !== "string" ||
    !root ||
    !path.startsWith(root + "/") ||
    !path.endsWith(".jsonl") ||
    path.split("/").includes("..")
  )
    return undefined;
  try {
    const stat = await lstat(path);
    return stat.isFile() && stat.size <= MAX_TRANSCRIPT ? await readFile(path) : undefined;
  } catch {
    return undefined;
  }
}

export async function startModBridge(
  tools,
  {
    waitMs = 1000,
    permissions,
    transcriptRoot,
    onReady,
    diagnostics,
    readTurnNonce,
    stopTaskMirror,
  } = {},
) {
  const directory = await mkdtemp("/tmp/cowboy-claude-mod-");
  await chmod(directory, 0o700);
  const socketPath = join(directory, "bridge.sock");
  const token = randomBytes(32).toString("hex");
  const authorization = Buffer.from(`Bearer ${token}`);
  const admitted = new Map();
  const stoppedOwners = new Set();
  const spent = new SpentCalls(directory);
  const postEditDedupe = new PostEditDedupe();
  const pendingPostEditAcks = new Map();
  const markOwnerStopped = (agentId) => {
    if (typeof agentId !== "string" || !agentId) return;
    stoppedOwners.delete(agentId);
    if (stoppedOwners.size >= 4096) {
      stoppedOwners.delete(stoppedOwners.values().next().value);
    }
    stoppedOwners.add(agentId);
  };
  const normalizeTurnNonce = (value) => {
    if (value && typeof value === "object") {
      const turnNonce =
        typeof value.turnNonce === "string" && value.turnNonce.length > 0 ? value.turnNonce : null;
      return { supported: value.supported === true || turnNonce !== null, turnNonce };
    }
    if (typeof value === "string" && value.length > 0) {
      return { supported: true, turnNonce: value };
    }
    return { supported: false, turnNonce: null };
  };
  const releaseAllPostEditAcks = () => {
    for (const entry of pendingPostEditAcks.values()) {
      clearTimeout(entry.timer);
      postEditDedupe.release(entry.token);
    }
    pendingPostEditAcks.clear();
  };
  // Host approvals in progress; one request per native tool use.
  const approvals = new Map();
  let retainedBytes = 0;
  let outstanding = 0;
  let active = true;
  // The context module reports that it loaded this process's context.
  let moduleReady = false;
  const consume = (id, operation) => {
    if (admitted.get(id) !== operation) return;
    admitted.delete(id);
    clearTimeout(operation.expiry);
    retainedBytes -= operation.bytes;
    outstanding--;
  };
  const server = createServer(async (request, response) => {
    const answer = (status, value) => {
      if (response.destroyed) return;
      response.writeHead(status, {
        "content-type": "application/json",
        "cache-control": "no-store",
      });
      response.end(JSON.stringify(value));
    };
    try {
      const supplied = Buffer.from(request.headers.authorization ?? "");
      if (
        !active ||
        supplied.length !== authorization.length ||
        !timingSafeEqual(supplied, authorization)
      ) {
        answer(403, { deny: "Execution endpoint unavailable" });
        return;
      }
      if (
        request.method !== "POST" ||
        (request.url !== "/ready" && !Object.hasOwn(BODY_KEYS, request.url))
      ) {
        answer(404, { deny: "Unknown execution operation" });
        return;
      }
      let size = 0;
      const chunks = [];
      for await (const chunk of request) {
        size += chunk.length;
        if (size > MAX_FRAME) {
          answer(413, { deny: "Execution request exceeds limit" });
          return;
        }
        chunks.push(chunk);
      }
      if (request.url === "/ready") {
        if (!moduleReady) {
          moduleReady = true;
          onReady?.();
        }
        answer(200, { ready: true });
        return;
      }
      const call = JSON.parse(Buffer.concat(chunks).toString("utf8"));
      // /hook has required fields and independent optional ones.
      const hookKeys = ["command", "id", "input", "timeout"];
      const hookOptional = ["argv", "owner", "transcriptPath", "agentTranscriptPath"];
      if (
        !call ||
        typeof call !== "object" ||
        (request.url === "/hook"
          ? !hookKeys.every((key) => key in call) ||
            !Object.keys(call).every((key) => hookKeys.includes(key) || hookOptional.includes(key))
          : !BODY_KEYS[request.url].includes(Object.keys(call).sort().join(",")))
      ) {
        answer(400, { deny: "Invalid execution call" });
        return;
      }
      if (request.url === "/link") {
        // Whether the target path itself is a symbolic link; null if unknown.
        const symlink =
          typeof call.path === "string" && call.path.startsWith("/")
            ? await tools.isSymlink(call.path).catch(() => null)
            : null;
        answer(200, { symlink });
        return;
      }
      if (request.url.startsWith("/mcp-")) {
        // A target stdio MCP server's relay (mcp-proxy.mjs).
        if (request.url === "/mcp-start") {
          const server = tools.mcpServers?.get(call.server);
          if (!server || !mcpEnvironment(call.env)) {
            answer(400, { deny: "Invalid execution call" });
            return;
          }
          answer(200, { id: await tools.mcpStart(server, call.env) });
          return;
        }
        if (typeof call.id !== "string" || !MCP_ID.test(call.id)) {
          answer(400, { deny: "Invalid execution call" });
          return;
        }
        if (request.url === "/mcp-write") {
          if (
            typeof call.data !== "string" ||
            !call.data ||
            !/^[A-Za-z0-9+/]*={0,2}$/.test(call.data)
          ) {
            answer(400, { deny: "Invalid execution call" });
            return;
          }
          answer(200, { status: await tools.mcpWrite(call.id, call.data) });
          return;
        }
        if (request.url === "/mcp-read") {
          if (call.afterSeq !== null && !Number.isSafeInteger(call.afterSeq)) {
            answer(400, { deny: "Invalid execution call" });
            return;
          }
          answer(200, await tools.mcpRead(call.id, call.afterSeq));
          return;
        }
        await tools.mcpStop(call.id);
        answer(200, { stopped: true });
        return;
      }
      if (request.url === "/local-release") {
        // Native's Read has finished with a local copy of a target file.
        if (typeof call.path === "string") {
          await tools.releaseLocal(call.path).catch(() => {});
        }
        answer(200, { released: true });
        return;
      }
      if (request.url === "/post-edit-ack") {
        if (
          typeof call.ackToken !== "string" ||
          !/^[a-f0-9]{1,64}$/.test(call.ackToken) ||
          typeof call.delivered !== "boolean"
        ) {
          answer(400, { deny: "Invalid execution call" });
          return;
        }
        const pending = pendingPostEditAcks.get(call.ackToken);
        if (pending) {
          pendingPostEditAcks.delete(call.ackToken);
          clearTimeout(pending.timer);
          if (call.delivered) postEditDedupe.commit(pending.token);
          else postEditDedupe.release(pending.token);
        }
        answer(200, { ok: true });
        return;
      }
      if (request.url === "/post-edit") {
        if (
          typeof call.path !== "string" ||
          !call.path ||
          call.path.length > 4096 ||
          call.path.startsWith("/") ||
          call.path.split("/").includes("..") ||
          (call.callId !== undefined &&
            (typeof call.callId !== "string" || !/^[a-zA-Z0-9_-]{1,256}$/.test(call.callId)))
        ) {
          answer(400, { deny: "Invalid execution call" });
          return;
        }
        if (!diagnostics) {
          answer(200, { handled: false, note: null });
          return;
        }
        // M20: Preserve fallback to `code.post_edit` when connected to a retained
        // worker that never negotiated attempt-nonce support for Claude.
        const turnState = normalizeTurnNonce(
          await Promise.resolve(readTurnNonce?.()).catch(() => null),
        );
        if (!turnState.supported) {
          answer(200, { handled: false, note: null });
          return;
        }
        const turnNonce = turnState.turnNonce;
        if (!turnNonce) {
          answer(200, { handled: true, note: null });
          return;
        }
        // M21: Bind delivery strictly to the originating root write receipt so
        // an intervening subagent or later edit can never swap its diagnostics.
        const origin =
          typeof call.callId === "string"
            ? (tools.writeForCallId?.(call.callId) ?? null)
            : (tools.lastWriteFor?.(call.path) ?? null);
        if (!origin) {
          answer(200, { handled: false, note: null });
          return;
        }
        if (
          (origin.owner ?? null) !== null ||
          origin.relPath !== call.path ||
          typeof origin.turnNonce !== "string" ||
          origin.turnNonce !== turnNonce
        ) {
          answer(200, { handled: true, note: null });
          return;
        }
        const currentBefore = tools.lastWriteFor?.(call.path) ?? null;
        if (
          !currentBefore ||
          currentBefore.rev !== origin.rev ||
          (currentBefore.owner ?? null) !== null ||
          currentBefore.turnNonce !== origin.turnNonce
        ) {
          answer(200, { handled: true, note: null });
          return;
        }
        if (!origin.expectedLfSha256) {
          answer(200, { handled: true, note: null });
          return;
        }
        const reply = await diagnostics.postEdit({
          path: origin.relPath,
          expectedLfSha256: origin.expectedLfSha256,
          turnNonce: origin.turnNonce,
          timeoutMs: 4000,
        });
        // R3-F11: Await the post-diagnostics nonce read FIRST, then verify
        // bridge liveness and the latest write revision synchronously so a
        // superseding root or subagent write committing during the nonce read
        // can never let a stale diagnostic note through.
        const currentAfter = normalizeTurnNonce(
          await Promise.resolve(readTurnNonce?.()).catch(() => null),
        );
        if (!active) {
          answer(200, { handled: true, note: null });
          return;
        }
        const latest = tools.lastWriteFor?.(call.path) ?? null;
        if (
          !currentAfter.supported ||
          currentAfter.turnNonce !== origin.turnNonce ||
          !latest ||
          latest.rev !== origin.rev ||
          (latest.owner ?? null) !== null ||
          latest.turnNonce !== origin.turnNonce
        ) {
          answer(200, { handled: true, note: null });
          return;
        }
        if (reply?.state === "refused" && reply.reason === "unsupported") {
          answer(200, { handled: false, note: null });
          return;
        }
        if (reply?.state !== "projected") {
          answer(200, { handled: true, note: null });
          return;
        }
        const formatted = formatPostEditNote({
          payload: reply.payload,
          matchesExpected: reply.matchesExpected,
          expectedPath: origin.relPath,
        });
        if (!formatted) {
          answer(200, { handled: true, note: null });
          return;
        }
        const scope = typeof tools.state?.binding === "string" ? tools.state.binding : "";
        const key = postEditDedupeKey(
          scope,
          origin.absPath,
          origin.expectedLfSha256,
          formatted.digest,
        );
        const token = postEditDedupe.reserve(key);
        if (token === null) {
          answer(200, { handled: true, note: null });
          return;
        }
        if (response.destroyed) {
          postEditDedupe.release(token);
          return;
        }
        // M22: Defer dedupe commit until the Mod confirms `session.append` succeeded.
        const ackToken = randomBytes(12).toString("hex");
        const timer = setTimeout(() => {
          const stale = pendingPostEditAcks.get(ackToken);
          if (stale) {
            pendingPostEditAcks.delete(ackToken);
            postEditDedupe.release(stale.token);
          }
        }, 30_000);
        timer.unref?.();
        if (pendingPostEditAcks.size >= 128) {
          const oldestKey = pendingPostEditAcks.keys().next().value;
          const oldest = pendingPostEditAcks.get(oldestKey);
          pendingPostEditAcks.delete(oldestKey);
          if (oldest) {
            clearTimeout(oldest.timer);
            postEditDedupe.release(oldest.token);
          }
        }
        pendingPostEditAcks.set(ackToken, { token, timer });
        answer(200, {
          handled: true,
          note: formatted.note,
          ackToken,
          turnNonce: origin.turnNonce,
          writeRev: origin.rev,
        });
        return;
      }
      if (request.url === "/resolve") {
        // Target symlink resolution for workspace-scoped permission decisions.
        const path =
          typeof call.path === "string" && call.path.startsWith("/")
            ? await tools.realpath(call.path).catch(() => null)
            : null;
        answer(200, { path });
        return;
      }
      if (request.url === "/agent-stop") {
        // Native TaskStop succeeded for this agent; fence delayed owned
        // admissions until resume and cancel every live call synchronously.
        if (typeof call.agentId !== "string" || !AGENT_ID.test(call.agentId)) {
          answer(400, { deny: "Invalid execution call" });
          return;
        }
        markOwnerStopped(call.agentId);
        for (const operation of admitted.values()) {
          if (operation.owner === call.agentId && !operation.result) {
            operation.cancelled = true;
          }
        }
        tools.cancelOwner(call.agentId).catch(() => {});
        answer(200, { cancelled: true });
        return;
      }
      if (request.url === "/agent-idle") {
        answer(200, (await tools.agentIdle(call.agentId)) ?? {});
        return;
      }
      if (["/agent", "/agent-complete", "/agent-resume"].includes(request.url)) {
        if (
          (request.url === "/agent" || request.url === "/agent-resume") &&
          typeof call.agentId === "string"
        ) {
          stoppedOwners.delete(call.agentId);
        }
        if (
          request.url === "/agent-complete" &&
          call.isAborted === true &&
          typeof call.agentId === "string"
        ) {
          // R5-M1 + R5-M2: Fence delayed admissions and cancel the tool-layer
          // owner synchronously BEFORE awaiting `completeAgent` state persistence
          // so an in-flight hook cannot start a target command during `save()`.
          markOwnerStopped(call.agentId);
          for (const operation of admitted.values()) {
            if (operation.owner === call.agentId && !operation.result) {
              operation.cancelled = true;
            }
          }
          tools.cancelOwner?.(call.agentId)?.catch?.(() => {});
        }
        // Native agent lifecycle observations; the registry validates fields.
        const registered =
          request.url === "/agent"
            ? await tools.registerAgent(call).then(() => true)
            : request.url === "/agent-resume"
              ? await tools.resumeAgent(call.agentId)
              : await tools.completeAgent(call);
        answer(200, { registered });
        return;
      }
      const polling = request.url === "/result";
      if (
        typeof call.id !== "string" ||
        !/^[a-zA-Z0-9_-]{1,256}$/.test(call.id) ||
        (request.url === "/tool" &&
          (!NATIVE_TOOLS.includes(call.tool) ||
            !call.input ||
            typeof call.input !== "object" ||
            Array.isArray(call.input) ||
            (call.owner !== undefined && !AGENT_ID.test(call.owner)) ||
            (call.shell !== undefined && !shellSession(call.shell)))) ||
        (request.url === "/hook" &&
          (typeof call.command !== "string" ||
            !call.input ||
            typeof call.input !== "object" ||
            Array.isArray(call.input) ||
            !Number.isSafeInteger(call.timeout) ||
            call.timeout < 1 ||
            call.timeout > 3600 ||
            (call.argv !== undefined &&
              (!Array.isArray(call.argv) ||
                !call.argv.length ||
                !call.argv.every((value) => typeof value === "string"))) ||
            (call.owner !== undefined && !AGENT_ID.test(call.owner))))
      ) {
        answer(400, { deny: "Invalid execution call" });
        return;
      }
      if (request.url === "/permission") {
        if (
          !NATIVE_TOOLS.includes(call.tool) ||
          !call.input ||
          typeof call.input !== "object" ||
          Array.isArray(call.input) ||
          typeof call.reason !== "string" ||
          !call.reason.trim() ||
          !["native-check", "runtime-path", "symlink-resolve", "hook"].includes(call.source) ||
          (call.owner !== undefined && !AGENT_ID.test(call.owner))
        ) {
          answer(400, { deny: "Invalid execution call" });
          return;
        }
        if (spent.get(call.id) !== undefined || !permissions) {
          answer(200, {
            behavior: "deny",
            message: "Approval is unavailable for this tool call",
          });
          return;
        }
        let approval = approvals.get(call.id);
        if (!approval) {
          if (approvals.size >= 256) {
            answer(409, { deny: "Too many pending approvals" });
            return;
          }
          approval = {};
          approval.ready = Promise.resolve()
            .then(() => permissions.request(call))
            .catch(() => ({
              behavior: "deny",
              message: "Approval failed; the tool did not run",
            }))
            .then((result) => {
              approval.result = result;
              // An abandoned caller never collects it.
              setTimeout(() => {
                if (approvals.get(call.id) === approval) {
                  approvals.delete(call.id);
                }
              }, 60000).unref();
            });
          approvals.set(call.id, approval);
        }
        let timer;
        try {
          await Promise.race([
            approval.ready,
            new Promise((resolve) => (timer = setTimeout(resolve, waitMs))),
          ]);
        } finally {
          clearTimeout(timer);
        }
        if (response.destroyed) return;
        if (!approval.result) {
          answer(202, { pending: call.id });
          return;
        }
        approvals.delete(call.id);
        answer(200, approval.result);
        return;
      }
      if (request.url === "/keeper-task-list") {
        answer(200, await tools.keeperTaskList(call.id));
        return;
      }
      if (request.url === "/keeper-task-stop") {
        answer(200, { nativeTaskId: await tools.stopKeeperTask(call) });
        return;
      }
      if (request.url === "/keeper-task-ack") {
        tools.verifyKeeperTask(call);
        await tools.acknowledgeTaskMirrorStop(call.id, call.nativeTaskId);
        answer(200, { acknowledged: true });
        return;
      }
      if (request.url === "/task-bind") {
        await tools.bindTaskMirror(call);
        answer(200, { bound: true });
        return;
      }
      if (request.url === "/task-mirror-state") {
        answer(200, { state: tools.taskMirrorState(call.id, call.nativeTaskId) });
        return;
      }
      if (request.url === "/task-mirror-stop") {
        answer(200, { acknowledged: (await stopTaskMirror?.(call)) === true });
        return;
      }
      if (request.url === "/task-mirror-stop-ack") {
        await tools.acknowledgeTaskMirrorStop(call.id, call.nativeTaskId);
        answer(200, { acknowledged: true });
        return;
      }
      if (request.url === "/task-deadline") {
        // Native stopped the task standing for this command at its
        // background deadline: the command stops too.
        // Stopped only when the target confirmed it; pending ids are not.
        const stopped = await tools.stopAtNativeDeadline(call.id).catch(() => false);
        answer(200, { stopped });
        return;
      }
      if (request.url === "/task-wait") {
        // The runtime-local waiter behind a native background task that
        // stands for a target command; it never holds a Mods fetch.
        if (call.afterSeq !== null && !Number.isSafeInteger(call.afterSeq)) {
          answer(400, { deny: "Invalid execution call" });
          return;
        }
        answer(
          200,
          await tools.waitTask(call.id, call.afterSeq, 25000, true).catch(() => ({
            unavailable: true,
          })),
        );
        return;
      }
      if (request.url === "/withdraw") {
        // A project PermissionRequest hook answered: withdraw only the host
        // prompt. The call itself stays admissible.
        const approval = approvals.get(call.id);
        if (approval && !approval.result) permissions.cancel(call.id);
        approvals.delete(call.id);
        answer(200, { withdrawn: true });
        return;
      }
      if (request.url === "/cancel") {
        // A pending approval is withdrawn from the host as well.
        if (approvals.get(call.id) && !approvals.get(call.id).result) {
          permissions.cancel(call.id);
        }
        // Abandonment can race admission. An unadmitted identity is spent so
        // a late /tool cannot start work native Claude no longer awaits.
        const operation = admitted.get(call.id);
        if (operation === undefined) {
          if (spent.claim(call.id, "cancelled") === "admitted") {
            tools.cancelDiscarded(call.id).catch(() => {});
          }
        } else if (!operation.result) {
          operation.cancelled = true;
          // R4-F11: Only call `tools.cancelCall` once dispatch into `tools` has
          // started; cancelling a pending root nonce read or transcript copy
          // through the bridge alone avoids leaking entries in `tools.calls`.
          if (operation.dispatched) {
            tools.cancelCall(call.id, { create: false }).catch(() => {});
          } else if (operation.registeredInTools) {
            tools.releasePendingCall?.(call.id);
            operation.registeredInTools = false;
          }
        } else {
          // Settled, but native abandoned it before delivery.
          tools.cancelDiscarded(call.id).catch(() => {});
        }
        answer(200, { cancelled: true });
        return;
      }
      // Admission and observation are separate: Mods HTTP has a fixed 30s
      // timeout. A long tool waits through read-only /result requests, never
      // a second /tool submission or another model turn.
      if (!polling && outstanding >= 32) {
        answer(409, {
          code: "bridge_busy",
          deny: "Too many outstanding execution calls; inspect state before retrying",
        });
        return;
      }
      if (!polling) {
        if (call.owner !== undefined && stoppedOwners.has(call.owner)) {
          spent.claim(call.id, "cancelled");
          answer(200, {
            code: "call_cancelled",
            deny: "Tool call was cancelled because its agent was stopped",
          });
          return;
        }
        const previous = spent.claim(call.id, "admitted");
        if (previous !== undefined) {
          answer(409, {
            code: previous === "cancelled" ? "call_cancelled" : "duplicate_call",
            deny:
              previous === "cancelled"
                ? "Tool call was cancelled before the target received it"
                : "Execution call already admitted; inspect state before retrying",
          });
          return;
        }
        const operation = {
          bytes: 0,
          owner: call.owner ?? null,
          cancelled: false,
          dispatched: false,
          registeredInTools: false,
        };
        outstanding++;
        admitted.set(call.id, operation);
        const owned = {
          id: call.id,
          ...(call.owner === undefined ? {} : { owner: call.owner }),
          ...(call.shell === undefined ? {} : { shell: call.shell }),
        };
        // R3-F4 / R4-F3 / R4-F11: Register hook ownership synchronously before
        // async transcript preparation, start owned tool calls synchronously,
        // and track `operation.dispatched` so cancellations before dispatch
        // never leak `tools.calls` entries or start cancelled hooks.
        let dispatchPromise;
        if (request.url === "/hook") {
          if (typeof tools.beginPendingCall === "function") {
            tools.beginPendingCall(call.id, call.owner);
            operation.registeredInTools = true;
          }
          dispatchPromise = Promise.resolve().then(() =>
            Promise.all([
              transcriptCopy(call.transcriptPath, transcriptRoot),
              transcriptCopy(call.agentTranscriptPath, transcriptRoot),
            ])
              .then(([transcript, agentTranscript]) => {
                if (operation.cancelled || tools.isCallCancelled?.(call.id)) {
                  if (operation.registeredInTools) {
                    tools.releasePendingCall?.(call.id);
                    operation.registeredInTools = false;
                  }
                  return {
                    code: "call_cancelled",
                    deny: "Hook call was cancelled before the target received it",
                  };
                }
                operation.dispatched = true;
                return Promise.resolve(
                  tools.runHook({
                    transcript: transcript && {
                      bytes: transcript,
                      key: transcriptKey(call.transcriptPath),
                    },
                    agentTranscript: agentTranscript && {
                      bytes: agentTranscript,
                      key: transcriptKey(call.agentTranscriptPath),
                    },
                    argv: call.argv,
                    command: call.command,
                    // The launcher's live mode, not one recorded at the last prompt.
                    input: JSON.stringify({
                      ...call.input,
                      ...(permissions?.mode ? { permission_mode: permissions.mode } : {}),
                    }),
                    timeoutMs: call.timeout * 1000,
                    call: owned,
                  }),
                ).then((hook) => ({ hook }));
              })
              .catch((error) => {
                if (!operation.dispatched && operation.registeredInTools) {
                  tools.releasePendingCall?.(call.id);
                  operation.registeredInTools = false;
                }
                throw error;
              }),
          );
        } else if (call.owner !== undefined) {
          operation.dispatched = true;
          try {
            dispatchPromise = Promise.resolve(tools.nativeCall(call.tool, call.input, owned));
          } catch (error) {
            dispatchPromise = Promise.reject(error);
          }
        } else {
          dispatchPromise = Promise.resolve()
            .then(() => readTurnNonce?.())
            .catch(() => null)
            .then((rawTurnState) => {
              if (operation.cancelled) {
                return {
                  code: "call_cancelled",
                  deny: "Tool call was cancelled before the target received it",
                };
              }
              const turnState = normalizeTurnNonce(rawTurnState);
              operation.dispatched = true;
              return tools.nativeCall(call.tool, call.input, {
                ...owned,
                ...(turnState.supported && turnState.turnNonce
                  ? { turnNonce: turnState.turnNonce }
                  : {}),
              });
            });
        }
        // A target hook command shares admission, observation and
        // cancellation with tools; the session's mode completes its input.
        operation.ready = dispatchPromise
          .catch((error) => ({
            code: executionFailureCode(error),
            deny: "Execution result unavailable; inspect state before repeating a mutation",
          }))
          .then((result) => {
            let serialized = JSON.stringify(result);
            const bytes = Buffer.byteLength(serialized ?? "");
            if (!serialized || bytes > MAX_FRAME || retainedBytes + bytes > 64 * 1024 * 1024) {
              serialized = JSON.stringify({
                code: "bridge_result_limit",
                deny: "Target operation finished but its result exceeds the bridge limit; inspect state before repeating a mutation",
              });
            }
            operation.bytes = Buffer.byteLength(serialized);
            retainedBytes += operation.bytes;
            operation.result = JSON.parse(serialized);
            // Completed, unobserved results must not accumulate after a turn is
            // interrupted. Admission identity remains spent for this process.
            operation.expiry = setTimeout(() => consume(call.id, operation), 60000);
            operation.expiry.unref();
            return true;
          });
      }
      const operation = admitted.get(call.id);
      if (!operation) {
        answer(409, {
          deny: "Result already observed, expired or unknown; inspect target state before retrying",
        });
        return;
      }
      let timer;
      try {
        await Promise.race([
          operation.ready,
          new Promise((resolve) => {
            timer = setTimeout(resolve, waitMs);
          }),
        ]);
      } finally {
        clearTimeout(timer);
      }
      if (response.destroyed) return;
      if (!operation.result) {
        answer(202, { pending: call.id });
      } else if (admitted.get(call.id) !== operation) {
        answer(409, {
          deny: "Result already observed; inspect target state before retrying",
        });
      } else {
        answer(200, operation.result);
        consume(call.id, operation);
      }
    } catch (error) {
      answer(500, {
        code: executionFailureCode(error),
        deny: "Execution result unavailable; inspect state before repeating a mutation",
      });
    }
  });
  server.requestTimeout = 15000;
  server.headersTimeout = 10000;
  server.timeout = 0;
  try {
    await new Promise((resolve, reject) => {
      server.once("error", reject);
      server.listen(socketPath, resolve);
    });
    await chmod(socketPath, 0o600);
  } catch (error) {
    server.close();
    await rm(directory, { recursive: true, force: true });
    throw error;
  }
  return {
    socketPath,
    token,
    moduleReady: () => moduleReady,
    async close() {
      active = false;
      releaseAllPostEditAcks();
      for (const operation of admitted.values()) {
        clearTimeout(operation?.expiry);
      }
      server.closeAllConnections();
      await new Promise((resolve) => server.close(resolve));
      await rm(directory, { recursive: true, force: true });
    },
  };
}

// Closed diagnostic codes only. Never echo target stderr, commands, paths or
// transport exception messages, which may carry project or credential data.
function executionFailureCode(error) {
  if (error?.code === "bridge_storage_unavailable") return error.code;
  if (error?.message === "Too many execution requests") return "execution_request_limit";
  if (error?.message === "Target hook transcript preparation failed")
    return "hook_transcript_failed";
  if (/^Execution (?:unavailable|connection)/.test(error?.message ?? "")) {
    return "execution_connection_lost";
  }
  return "execution_unavailable";
}
