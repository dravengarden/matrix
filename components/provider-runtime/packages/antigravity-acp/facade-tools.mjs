// The Cowboy tool facade's fixed parts: its bounds, the MCP tool list, the
// target-side publication script and the error and output types the facade
// and its tests share (see `facade.mjs`).
import { createHash } from "node:crypto";
import { posix } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

export const LIMITS = Object.freeze({
  readBytes: 256 * 1024,
  wholeFile: 8 * 1024 * 1024,
  // An image ReadFile returns as an MCP image block, as Claude's Read does.
  imageBytes: 5 * 1024 * 1024,
  listEntries: 2000,
  searchMatches: 500,
  searchBytes: 512 * 1024,
  searchTimeoutMs: 30_000,
  commandOutput: 256 * 1024,
  commandDefaultSeconds: 120,
  commandMaxSeconds: 600,
  // A new file's bytes are base64 in the helper request, which is base64
  // again in its `fs/writeFile` payload (~16/9 of the bytes); the execution
  // invocation admits at most 7 MiB, so 3 MiB (~5.6 MB encoded) fits.
  writeBytes: 3 * 1024 * 1024,
  publishTimeoutMs: 30_000,
  // How long a helper's stop is observed before its outcome counts as
  // unknown: a process tree may take a while to exit after its signal.
  stopConfirmMs: 60_000,
  // A running command's output shown in the transcript: its last 16 KiB,
  // at most every 2 s (each update rewrites the call's one stored row).
  progressMs: 2_000,
  progressBytes: 16 * 1024,
  // A process that stays quiet for this many one-second reads stops
  // polling: it waits for the executor's notification naming it (output,
  // exit or close) and reads again, so a lost notification costs at most
  // `quietWaitMs`. Each read is a round trip across the Machine link
  // (~0.2 s from OVH); polling made 22 reads per command, 81% of the
  // Provider's execution calls (OVH, 2026-11-22), against Claude's two.
  quietReads: 3,
  quietWaitMs: 15_000,
  // Continuous-stream output throttling for RunCommand: drain larger bursts
  // per read (256 KiB) and pace trickling commands after 2 s to ~1 read/s
  // while still waking immediately on process exit or cancellation.
  bulkReadBytes: 256 * 1024,
  settleAfterMs: 2_000,
  settleMs: 1_000,
  // Bounded target-side PDF page rendering (pdftoppm -> JPEG blocks).
  pdfMaxPages: 10,
  pdfDefaultEndPage: 5,
  pdfWholeBytes: 100 * 1024 * 1024,
  pdfRenderBytes: 4 * 1024 * 1024,
  pdfRenderTimeoutMs: 60_000,
  // Per-session in-memory keyed read cache cap (never exceeds file_buffers policy).
  readCacheMaxBytes: 32 * 1024 * 1024,
  // Subagents (design "Subagents"): no artificial concurrency or per-turn cap;
  // a wait call waits at most `subagentWaitSeconds` (default and maximum, like a command).
  subagentWaitSeconds: 600,
  subagentPromptBytes: 64 * 1024,
  subagentReportChars: 64 * 1024,
  subagentTitleChars: 80,
});

/**
 * `fn` over `items` with at most `limit` calls in flight; the results keep
 * the input order. Independent target reads overlap their round trips
 * (~0.2 s each across the Machine link) instead of queueing them; the
 * bound keeps them well inside the connection's 15 pending requests.
 */
export async function mapBounded(items, limit, fn) {
  const results = new Array(items.length);
  let next = 0;
  const worker = async () => {
    while (next < items.length) {
      const index = next++;
      results[index] = await fn(items[index], index);
    }
  };
  await Promise.all(Array.from({ length: Math.min(limit, items.length) }, worker));
  return results;
}

// Commands see the target user's whole environment, as a Claude or Codex
// session's commands do on the same Machine.
export const ENV_POLICY = Object.freeze({
  inherit: "all",
  ignoreDefaultExcludes: true,
  exclude: [],
  set: {},
  includeOnly: [],
});

// Conditional publication runs the execution helper's `apply`, the same
// primitive the Claude runtime publishes buffered edits with: it writes the
// result only while the file still hashes to the base (or is absent for a
// new file), creates parents, keeps the original until the replacement is in
// place, and leaves the file either unchanged or exactly at the expected
// digest. The executor exports the helper as COWBOY_EXECUTION_FILE_HELPER.
export const APPLY = 'exec "$COWBOY_EXECUTION_FILE_HELPER" apply "$@"';
/** Requests up to this size travel inline in the helper's arguments. */
export const INLINE_APPLY = 48 * 1024;
/** The private directory request files larger than that are written to. */
export const PAYLOAD_DIRECTORY = `umask 077 && d="$HOME/.cache/cowboy/file-buffers" && mkdir -p -- "$d" && test -d "$d" && test ! -L "$d" && test -O "$d" && chmod 700 -- "$d" && printf %s "$d"`;

/** The single splice that turns `base` into `written` (shared prefix and suffix kept). */
export function splice(base, written) {
  const limit = Math.min(base.length, written.length);
  let prefix = 0;
  while (prefix < limit && base[prefix] === written[prefix]) prefix++;
  let suffix = 0;
  while (
    suffix < limit - prefix &&
    base[base.length - 1 - suffix] === written[written.length - 1 - suffix]
  )
    suffix++;
  if (prefix === base.length && prefix === written.length) return [];
  return [
    {
      offset: prefix,
      delete: base.length - prefix - suffix,
      insert: written.subarray(prefix, written.length - suffix).toString("base64"),
    },
  ];
}

export const TOOLS = [
  {
    name: "ReadFile",
    description:
      "Read a file: a path relative to the workspace root, or an absolute path anywhere the user can read. Returns at most 256 KiB per call; use offset/length for 0-based byte paging, start_line/end_line for 1-based line ranges, or pages (e.g. '1-5') for bounded PDF rendering (these three modes are mutually exclusive). A PNG, JPEG, GIF or WebP image up to 5 MiB is returned as an image.",
    inputSchema: {
      type: "object",
      properties: {
        path: {
          type: "string",
          description: "Path relative to the workspace root, or absolute (anywhere readable)",
        },
        offset: {
          type: "integer",
          minimum: 0,
          description:
            "0-based byte offset to start at (mutually exclusive with start_line/end_line/pages)",
        },
        length: {
          type: "integer",
          minimum: 1,
          maximum: LIMITS.readBytes,
          description: "Byte length to read (mutually exclusive with start_line/end_line/pages)",
        },
        start_line: {
          type: "integer",
          minimum: 1,
          description: "1-based inclusive start line (mutually exclusive with offset/length/pages)",
        },
        end_line: {
          type: "integer",
          minimum: 1,
          description: "1-based inclusive end line (mutually exclusive with offset/length/pages)",
        },
        pages: {
          type: "string",
          description: `PDF page range such as "1-5" or "3" (at most ${LIMITS.pdfMaxPages} pages per call; mutually exclusive with offset/length/start_line/end_line)`,
        },
      },
      required: ["path"],
      additionalProperties: false,
    },
  },
  {
    name: "ListDirectory",
    description:
      "List one directory, relative to the workspace root or absolute anywhere the user can read (not recursive, at most 2000 entries).",
    inputSchema: {
      type: "object",
      properties: { path: { type: "string", description: "Directory; default the root" } },
      additionalProperties: false,
    },
  },
  {
    name: "SearchFiles",
    description:
      'Search file contents with ripgrep, or find files by name: give pattern to search contents (optionally limited by glob), or only glob (e.g. "**/*.png") to list matching file paths. Works in the workspace or any absolute path the user can read; honors .gitignore. Returns at most 500 lines and 512 KiB; stops after 30 s.',
    inputSchema: {
      type: "object",
      properties: {
        pattern: {
          type: "string",
          description: "Regular expression (ripgrep syntax); omit to list files matching glob",
        },
        path: { type: "string", description: "File or directory to search; default the root" },
        glob: {
          type: "string",
          description: "Only files matching this glob; alone, lists the matching file paths",
        },
        ignore_case: { type: "boolean" },
      },
      additionalProperties: false,
    },
  },
  {
    name: "WriteFile",
    description:
      "Create a file, or replace a file you read in this session with ReadFile: a path relative to the workspace root, or an absolute path anywhere the user can write. Fails if the file changed since it was read.",
    inputSchema: {
      type: "object",
      properties: { path: { type: "string" }, content: { type: "string" } },
      required: ["path", "content"],
      additionalProperties: false,
    },
  },
  {
    name: "EditFile",
    description:
      "Replace text in a file you read in this session with ReadFile: a path relative to the workspace root, or an absolute path anywhere the user can write. old_string must occur exactly once unless replace_all is true.",
    inputSchema: {
      type: "object",
      properties: {
        path: { type: "string" },
        old_string: { type: "string" },
        new_string: { type: "string" },
        replace_all: { type: "boolean" },
      },
      required: ["path", "old_string", "new_string"],
      additionalProperties: false,
    },
  },
  {
    name: "RunCommand",
    description:
      "Run a shell command in the workspace (foreground sessions persist working directory changes within the workspace root across calls). Waits up to wait_seconds (default: until it ends); a command still running returns its command_id, which RunCommand continues and StopCommand stops. timeout_seconds (default 120, at most 600) ends the command. Each call is a turn, so wait in few long calls: a continuation may use wait_seconds up to 600. Output keeps at most 256 KiB (head and tail).",
    inputSchema: {
      type: "object",
      properties: {
        command: { type: "string" },
        command_id: { type: "string", description: "Continue reading a running command" },
        timeout_seconds: { type: "integer", minimum: 1, maximum: LIMITS.commandMaxSeconds },
        wait_seconds: { type: "integer", minimum: 0, maximum: LIMITS.commandMaxSeconds },
      },
      additionalProperties: false,
    },
  },
  {
    name: "StopCommand",
    description: "Stop a running command started by RunCommand.",
    inputSchema: {
      type: "object",
      properties: { command_id: { type: "string" } },
      required: ["command_id"],
      additionalProperties: false,
    },
  },
  {
    name: "UpdatePlan",
    description:
      "Show the owner your plan for a multi-step task as a checklist. Send the whole list each time a step starts or finishes; keep one step in_progress.",
    inputSchema: {
      type: "object",
      properties: {
        plan: {
          type: "array",
          minItems: 1,
          maxItems: 50,
          items: {
            type: "object",
            properties: {
              step: { type: "string" },
              status: {
                type: "string",
                enum: ["pending", "in_progress", "completed", "skipped", "failed"],
              },
            },
            required: ["step", "status"],
            additionalProperties: false,
          },
        },
      },
      required: ["plan"],
      additionalProperties: false,
    },
  },
  {
    name: "Subagent",
    description: `Delegate a self-contained task to another Antigravity session in this workspace (it sees nothing of this conversation and cannot start subagents). Give prompt and description/role to start one; type_name is "self" (default), "research" (read-only, allowed in plan mode), or a DefineSubagent name. Waits up to wait_seconds (default/max ${LIMITS.subagentWaitSeconds}; 0 returns immediately). Completed in-turn subagents stay idle for SendSubagentMessage until ManageSubagents(kill); pass subagent_id without prompt to keep waiting or StopSubagent to stop.`,
    inputSchema: {
      type: "object",
      properties: {
        prompt: { type: "string", description: "The task, complete in itself" },
        description: {
          type: "string",
          description: "A title of a few words shown to the owner",
        },
        role: {
          type: "string",
          description:
            "Optional 2-5 word role label shown to the owner (e.g. 'Codebase Researcher')",
        },
        type_name: {
          type: "string",
          description:
            'Subagent type: "self" (default), "research" (strictly read-only), or a custom type from DefineSubagent',
        },
        subagent_id: { type: "string", description: "Keep waiting for a running subagent" },
        wait_seconds: { type: "integer", minimum: 0, maximum: LIMITS.subagentWaitSeconds },
        model: {
          type: "string",
          description:
            "Optional model ID override from this session's confirmed models within the same quota group as the parent session (omit to inherit the parent's model)",
        },
      },
      additionalProperties: false,
    },
  },
  {
    name: "SendSubagentMessage",
    description:
      "Send a follow-up message to an existing idle subagent (keeping its conversation context) and wait for its next report.",
    inputSchema: {
      type: "object",
      properties: {
        subagent_id: { type: "string", description: "The subagent_id returned by Subagent" },
        message: { type: "string", description: "Follow-up task or guidance for the subagent" },
        wait_seconds: { type: "integer", minimum: 0, maximum: LIMITS.subagentWaitSeconds },
      },
      required: ["subagent_id", "message"],
      additionalProperties: false,
    },
  },
  {
    name: "ManageSubagents",
    description:
      "Inspect or permanently terminate subagents of this session: action 'list' reports live and idle subagents; 'status' inspects one subagent_id; 'kill' terminates the specified subagent_ids; 'kill_all' terminates all subagents of this session.",
    inputSchema: {
      type: "object",
      properties: {
        action: { type: "string", enum: ["list", "status", "kill", "kill_all"] },
        subagent_id: {
          type: "string",
          description: "Required for action 'status'",
        },
        subagent_ids: {
          type: "array",
          items: { type: "string" },
          description: "Required for action 'kill'",
        },
      },
      required: ["action"],
      additionalProperties: false,
    },
  },
  {
    name: "DefineSubagent",
    description:
      "Define a custom reusable subagent type for this session (cannot redefine built-in 'self' or 'research').",
    inputSchema: {
      type: "object",
      properties: {
        name: {
          type: "string",
          description: "Unique lowercase identifier matching ^[a-z][a-z0-9_-]{0,47}$",
        },
        description: { type: "string", description: "What this subagent type does" },
        system_prompt: {
          type: "string",
          description: "Custom system instructions appended for subagents of this type",
        },
        enable_write_tools: {
          type: "boolean",
          description: "Grant WriteFile, EditFile, RunCommand, and StopCommand (default false)",
        },
        enable_mcp_tools: {
          type: "boolean",
          description: "Grant child-allowed MCP tools (default false)",
        },
      },
      required: ["name", "description", "system_prompt"],
      additionalProperties: false,
    },
  },
  {
    name: "StopSubagent",
    description: "Stop a running subagent started by Subagent.",
    inputSchema: {
      type: "object",
      properties: { subagent_id: { type: "string" } },
      required: ["subagent_id"],
      additionalProperties: false,
    },
  },
];
export const TOOL_NAMES = Object.freeze(TOOLS.map((tool) => tool.name));
export const SUBAGENT_TOOL_NAMES = Object.freeze([
  "Subagent",
  "SendSubagentMessage",
  "ManageSubagents",
  "DefineSubagent",
  "StopSubagent",
]);
export const READ_ONLY_SUBAGENT_TOOLS = Object.freeze([
  "ReadFile",
  "ListDirectory",
  "SearchFiles",
  "UpdatePlan",
]);
export const WRITABLE_SUBAGENT_TOOLS = Object.freeze([
  "ReadFile",
  "ListDirectory",
  "SearchFiles",
  "WriteFile",
  "EditFile",
  "RunCommand",
  "StopCommand",
  "UpdatePlan",
]);

export const SWARM_TOOL = Object.freeze({
  name: "Swarm",
  description:
    "Manage a Matrix-hosted multi-agent Swarm: 'status', 'models', 'add' (spawn workers with brief, workspace inherit/share/branch, optional n/tasks/model/fork/channel), 'model' (switch waiting worker or self), 'kill', 'stop', 'resume', 'title', 'plan', 'close'.",
  inputSchema: {
    type: "object",
    properties: {
      action: {
        type: "string",
        enum: [
          "status",
          "models",
          "add",
          "model",
          "kill",
          "stop",
          "resume",
          "title",
          "plan",
          "close",
        ],
      },
      name: { type: "string", description: "Worker roster name (or base name for n/tasks)" },
      brief: { type: "string", description: "Worker assignment brief (for add)" },
      workspace: { type: "string", enum: ["inherit", "share", "branch"] },
      n: { type: "integer", minimum: 1, maximum: 6 },
      tasks: { type: "array", items: { type: "string" } },
      model: { type: "string" },
      fork: { type: "string", description: "Optional source member or 'coordinator' to snapshot" },
      channel: { type: "string" },
      read_only: { type: "boolean" },
      enable_write_tools: { type: "boolean" },
      enable_mcp_tools: { type: "boolean" },
      title: { type: "string" },
      plan: { type: "object" },
    },
    required: ["action"],
    additionalProperties: false,
  },
});

export const SWARM_BOARD_TOOL = Object.freeze({
  name: "SwarmBoard",
  description:
    "Shared Swarm message board and task queue: 'post' (channel, body with @name/@coordinator/@all mentions), 'read' (default since=last_read_seq, advances cursor unless peek:true), 'claim' (claim next pending task), 'complete_task' (task_id, summary).",
  inputSchema: {
    type: "object",
    properties: {
      action: { type: "string", enum: ["post", "read", "claim", "complete_task"] },
      channel: { type: "string" },
      body: { type: "string" },
      mentions: { type: "array", items: { type: "string" } },
      screenshot: { type: "object" },
      since: { type: "integer", minimum: 0 },
      limit: { type: "integer", minimum: 1, maximum: 100 },
      peek: { type: "boolean" },
      task_id: { type: "string" },
      summary: { type: "string" },
    },
    required: ["action"],
    additionalProperties: false,
  },
});

export const SWARM_TOOL_NAMES = Object.freeze(["Swarm", "SwarmBoard"]);

// Antigravity (`agy`) silently evicts the largest MCP tools when a server's
// combined tool declarations exceed ~64 KiB / ~104 tools (which otherwise drops
// ReadFile, Subagent, and memory_put when many user MCP tools are present).
// Reserve full capacity for Priority 1 (core facade + Cowboy + Matrix tools)
// and admit Priority 2 (folder/user MCP) tools only within this safe budget.
export const AGY_MCP_TOOL_BUDGET_BYTES = 52_000;
export const AGY_MCP_MAX_TOOLS = 90;
const AGY_TOOL_OVERHEAD_BYTES = 64;

export function applyAgyToolBudget(baseTools, extTools, extensions) {
  const priority1 = [];
  const priority2 = [];
  for (const tool of Array.isArray(extTools) ? extTools : []) {
    if (extensions?.isCoreTool?.(tool?.name)) {
      priority1.push(tool);
    } else {
      priority2.push(tool);
    }
  }
  const out = [...baseTools, ...priority1];
  let usedBytes = 0;
  for (const tool of out) {
    usedBytes += Buffer.byteLength(JSON.stringify(tool), "utf8") + AGY_TOOL_OVERHEAD_BYTES;
  }
  if (out.length > AGY_MCP_MAX_TOOLS || usedBytes > AGY_MCP_TOOL_BUDGET_BYTES) {
    throw new ToolError("Mandatory Antigravity MCP tools exceed the supported tool budget.");
  }
  for (const tool of priority2) {
    if (out.length >= AGY_MCP_MAX_TOOLS) break;
    const size = Buffer.byteLength(JSON.stringify(tool), "utf8") + AGY_TOOL_OVERHEAD_BYTES;
    if (usedBytes + size > AGY_MCP_TOOL_BUDGET_BYTES) continue;
    out.push(tool);
    usedBytes += size;
  }
  return out;
}

/** A tool failure with a message the model may see. */
export class ToolError extends Error {}
/** A request whose reply was lost after the target may have applied it. */
export class UncertainEffect extends Error {
  constructor(method, callId = null) {
    super(`outcome unknown: ${method}`);
    this.method = method;
    if (typeof callId === "string" && callId.length > 0) {
      this.callId = callId;
    }
  }
}

export const url = (path) => pathToFileURL(path).href;
export const sha256 = (bytes) => createHash("sha256").update(bytes).digest("hex");
export const missing = (error) => error?.remote?.code === -32004;
export const lost = (error) => !error?.remote && /result unknown/.test(error?.message ?? "");
/**
 * Whether a request's effect on the target is unknown: its reply was lost on
 * the way, or the worker reports the request may have been admitted before
 * the keeper's reply was lost (`data.outcome: "unknown"`).
 */
export const unknownOutcome = (error) => lost(error) || error?.remote?.data?.outcome === "unknown";
/** The execution connection is closed and could not be opened again (no
 * request was sent); never a target's own error. */
export const unreachable = (error) =>
  !error?.remote &&
  /^Execution (unavailable|connection (refused|closed))/.test(error?.message ?? "");
/** The connection refused a request before sending it: no connection could
 * be opened, or every request slot was taken. Never a lost reply. */
export const notSent = (error) =>
  !error?.remote &&
  !unknownOutcome(error) &&
  (unreachable(error) || /^Too many execution requests$/.test(error?.message ?? ""));
/**
 * Evidence rule E1 (docs/uncertain-effect-recovery.md): the executor itself
 * answered that it no longer knows `processId`. The pinned executor forgets a
 * process only 30 s after it closed (or when a stop cancels a start, which
 * cannot follow a received start reply), so for a process whose start this
 * facade saw succeed it proves the process ended. Never a transport loss and
 * never the worker's or ledger's own refusal (`-32000`).
 */
export const forgotten = (error, processId) =>
  error?.remote !== undefined &&
  error.remote.code !== -32000 &&
  error.remote.message === `unknown process id ${processId}`;

/**
 * Strict UTF-8 text of `bytes`; never a lossy replacement. A leading BOM is
 * kept in the text, so encoding it again reproduces it.
 */
export function decodeText(bytes) {
  try {
    return new TextDecoder("utf-8", { fatal: true, ignoreBOM: true }).decode(bytes);
  } catch {
    return undefined;
  }
}

/** Image types by extension, with the signature their bytes must start with. */
const IMAGES = {
  png: ["image/png", (b) => b.subarray(0, 8).equals(Buffer.from("89504e470d0a1a0a", "hex"))],
  jpg: ["image/jpeg", (b) => b[0] === 0xff && b[1] === 0xd8 && b[2] === 0xff],
  jpeg: ["image/jpeg", (b) => b[0] === 0xff && b[1] === 0xd8 && b[2] === 0xff],
  gif: ["image/gif", (b) => /^GIF8[79]a$/.test(b.subarray(0, 6).toString("latin1"))],
  webp: [
    "image/webp",
    (b) =>
      b.subarray(0, 4).toString("latin1") === "RIFF" &&
      b.subarray(8, 12).toString("latin1") === "WEBP",
  ],
};

/** The MIME type of an image file whose name and bytes agree, else `undefined`. */
export function imageType(path, bytes) {
  const extension = /\.([A-Za-z]+)$/.exec(path)?.[1]?.toLowerCase();
  const image = extension && Object.hasOwn(IMAGES, extension) ? IMAGES[extension] : undefined;
  return image?.[1](bytes) ? image[0] : undefined;
}

export function inside(root, path) {
  return path === root || path.startsWith(root === "/" ? "/" : `${root}/`);
}

/** How long one read of the user's home may take (design: a stalled home
 * mount must not push `initialize` past the worker's deadline). */
export const HOME_READ_MS = 3000;
/** The whole home discovery of one projection (guidance and skills). */
export const HOME_BUDGET_MS = 10_000;

/**
 * Reads of the target user's home for its guidance and skills. The home is
 * the user's own, not the repository's, so its symlinks (commonly Home
 * Manager links into a store) are followed, with two rules on canonical
 * paths:
 *
 * - a home inside the repository, or equal to it, contributes nothing;
 * - otherwise (the normal case is a repository under the home) a candidate
 *   is skipped when its canonical path, or that of any directory on its
 *   path below the home, lies inside the repository, so the repository
 *   cannot inject content through the home.
 *
 * Each request races a `HOME_READ_MS` timer, and the whole discovery a
 * `HOME_BUDGET_MS` budget of wall time with a home request in flight, without cancelling the
 * request (the connection has no per-request cancel); a late answer is
 * ignored, and once one read timed out or the budget is spent no further
 * home request is sent.
 */
/** Wall-clock time and unreferenced timers; tests substitute a manual clock. */
export const REAL_CLOCK = {
  now: () => Date.now(),
  after(ms, fire) {
    const timer = setTimeout(fire, ms);
    timer.unref?.();
    return () => clearTimeout(timer);
  },
};

export class HomeReads {
  /**
   * The reads of `home` against the repository `root`, or `undefined`
   * without a home. Nothing is sent until a home candidate is needed: the
   * overlap check (`usable`) runs with the first one.
   */
  static for(
    call,
    home,
    root,
    { deadlineMs = HOME_READ_MS, budgetMs = HOME_BUDGET_MS, clock = REAL_CLOCK } = {},
  ) {
    return home ? new HomeReads(call, home, root, deadlineMs, budgetMs, clock) : undefined;
  }

  constructor(call, home, root, deadlineMs, budgetMs, clock) {
    this.clock = clock;
    this.budgetMs = budgetMs;
    // Wall time with at least one home request in flight: concurrent home
    // reads share it instead of each adding its own wait.
    this.spent = 0;
    this.inFlight = 0;
    this.since = 0;
    this.send = call;
    this.home = home;
    this.root = root;
    this.roots = [root];
    this.deadlineMs = deadlineMs;
    this.stalled = false;
    this.canonicals = new Map();
  }

  /**
   * Whether the home may contribute: its canonical path resolves and is
   * neither inside nor equal to the repository root (as reported or
   * canonicalized). Checked once.
   */
  usable() {
    this.ready ??= (async () => {
      const [home, root] = await Promise.all([
        this.canonical(this.home),
        // Bounded like every home request: a stalled lookup skips the home.
        this.call("fs/canonicalize", { path: pathToFileURL(this.root).href }).then(
          (result) => fileURLToPath(result.path),
          () => undefined,
        ),
      ]);
      if (!home || !root) return false;
      this.roots.push(root);
      return !this.inRepository(home);
    })();
    return this.ready;
  }

  elapsed() {
    return this.spent + (this.inFlight > 0 ? this.clock.now() - this.since : 0);
  }

  inRepository(path) {
    return this.roots.some((root) => inside(root, path));
  }

  /** One request within the deadline; rejects when the home stalled. */
  async call(method, params) {
    // The budget counts only time spent waiting on home requests, so
    // repository reads interleaved with them (guidance, skills) never use
    // it up.
    const wait = Math.min(this.deadlineMs, this.budgetMs - this.elapsed());
    if (this.stalled || wait <= 0) {
      this.stalled = true;
      throw new Error("The home did not answer in time");
    }
    if (this.inFlight++ === 0) this.since = this.clock.now();
    // The connection rejects only this request at its deadline and ignores
    // a late reply, so a stalled home never ends the shared connection.
    const request = this.send(method, params, { timeoutMs: wait });
    request.catch(() => {});
    let cancel;
    const timeout = new Promise((_, reject) => {
      cancel = this.clock.after(wait, () => {
        this.stalled = true;
        reject(new Error("The home did not answer in time"));
      });
    });
    try {
      return await Promise.race([request, timeout]);
    } finally {
      cancel();
      if (--this.inFlight === 0) this.spent += this.clock.now() - this.since;
    }
  }

  /** The canonical path of `path`, or `undefined` (cached per path). */
  canonical(path) {
    if (!this.canonicals.has(path)) {
      this.canonicals.set(
        path,
        this.call("fs/canonicalize", { path: pathToFileURL(path).href }).then(
          (result) => fileURLToPath(result.path),
          () => undefined,
        ),
      );
    }
    return this.canonicals.get(path);
  }

  /**
   * The canonical target of `path` (under the home), or `undefined` when it
   * or any directory on its path below the home resolves into the
   * repository, or cannot be resolved.
   */
  async target(path) {
    if (!(await this.usable())) return undefined;
    const parts = posix.relative(this.home, path).split("/").filter(Boolean);
    if (!parts.length || parts[0] === "..") return undefined;
    let prefix = this.home;
    let canonical;
    for (const part of parts) {
      prefix = posix.join(prefix, part);
      canonical = await this.canonical(prefix);
      if (!canonical || this.inRepository(canonical)) return undefined;
    }
    return canonical;
  }
}

export function remoteMessage(error) {
  const message = error?.remote?.message;
  return typeof message === "string" ? message.slice(0, 500) : "the target refused the request";
}

/** Output kept from one command: its head and its tail, in arrival order. */
export class Retained {
  constructor(limit) {
    this.half = Math.floor(limit / 2);
    this.head = [];
    this.headSize = 0;
    this.tail = Buffer.alloc(0);
    this.omitted = 0;
  }

  push(bytes) {
    if (this.headSize < this.half) {
      const part = bytes.subarray(0, this.half - this.headSize);
      this.head.push(part);
      this.headSize += part.length;
      bytes = bytes.subarray(part.length);
    }
    if (!bytes.length) return;
    const tail = Buffer.concat([this.tail, bytes]);
    const excess = Math.max(0, tail.length - this.half);
    this.omitted += excess;
    this.tail = tail.subarray(excess);
  }

  /** The last `limit` bytes retained so far, without resetting. */
  peek(limit) {
    const tail = this.tail.length >= limit ? this.tail.subarray(-limit) : undefined;
    const bytes = tail ?? Buffer.concat([...this.head, this.tail]).subarray(-limit);
    const cut = this.omitted > 0 || bytes.length < this.headSize + this.tail.length;
    // A cut may split a UTF-8 sequence; the replacement character marks it.
    return `${cut ? "[cowboy: earlier output omitted]\n" : ""}${bytes.toString("utf8")}`;
  }

  /** Everything retained since the last take, then reset. */
  take() {
    const head = Buffer.concat(this.head).toString("utf8");
    const gap = this.omitted ? `\n[cowboy: ${this.omitted} bytes of output omitted]\n` : "";
    const text = head + gap + this.tail.toString("utf8");
    this.head = [];
    this.headSize = 0;
    this.tail = Buffer.alloc(0);
    this.omitted = 0;
    return text;
  }
}

/** Parse a 1-indexed PDF page selector ("3" or "1-5"), bounded to LIMITS.pdfMaxPages. */
export function parsePdfPages(pages) {
  if (typeof pages !== "string") {
    throw new ToolError('pages must be a string such as "3" or "1-5"');
  }
  const value = pages.trim();
  const parsePositive = (text) => {
    if (!/^[1-9]\d*$/.test(text)) return undefined;
    const parsed = Number.parseInt(text, 10);
    return Number.isSafeInteger(parsed) && parsed >= 1 ? parsed : undefined;
  };
  let range;
  if (!value.includes("-")) {
    const page = parsePositive(value);
    if (page !== undefined) range = { firstPage: page, lastPage: page };
  } else {
    const parts = value.split("-");
    if (parts.length === 2) {
      const first = parsePositive(parts[0].trim());
      const last = parsePositive(parts[1].trim());
      if (first !== undefined && last !== undefined && last >= first) {
        range = { firstPage: first, lastPage: last };
      }
    }
  }
  if (!range) {
    throw new ToolError(
      `Invalid pages parameter "${pages}". Give one page ("3") or one range ("1-5"). Pages are 1-indexed.`,
    );
  }
  const count = range.lastPage - range.firstPage + 1;
  if (count > LIMITS.pdfMaxPages) {
    throw new ToolError(
      `Page range "${pages}" exceeds maximum of ${LIMITS.pdfMaxPages} pages per request. Use a smaller range.`,
    );
  }
  return range;
}

/** Format 1-based inclusive line range [startLine, endLine] with line numbers, bounded to maxBytes. */
export function formatLineRange(data, startLine, endLine, maxBytes = LIMITS.readBytes) {
  if (data.includes(0)) {
    throw new ToolError("Binary file cannot be read by line range; use byte offset/length.");
  }
  const text = data.toString("utf8");
  if (text.length === 0) {
    return "[cowboy: empty file (0 lines)]";
  }
  const lines = text.split(/\r?\n/);
  if (text.endsWith("\n")) lines.pop();
  const totalLines = lines.length;
  if (totalLines === 0) {
    return "[cowboy: empty file (0 lines)]";
  }
  if (startLine > totalLines) {
    return `[cowboy: file has ${totalLines} lines; start_line ${startLine} is past end of file]`;
  }
  const stopLine = Math.min(endLine ?? totalLines, totalLines);
  const out = [];
  let bytesUsed = 0;
  let lastShown = startLine - 1;
  for (let lineNo = startLine; lineNo <= stopLine; lineNo += 1) {
    const rendered = `${lineNo}\t${lines[lineNo - 1]}`;
    const needed = Buffer.byteLength(rendered) + (out.length > 0 ? 1 : 0);
    if (bytesUsed + needed > maxBytes) {
      if (out.length === 0) {
        // Clip oversized single line cleanly at a UTF-8 boundary so we never return empty.
        const suffix = " [line truncated]";
        const budget = Math.max(0, maxBytes - Buffer.byteLength(suffix));
        const raw = Buffer.from(rendered, "utf8");
        let end = Math.min(budget, raw.length);
        while (end > 0 && end < raw.length && (raw[end] & 0xc0) === 0x80) end -= 1;
        out.push(raw.subarray(0, end).toString("utf8") + suffix);
        lastShown = lineNo;
      }
      break;
    }
    out.push(rendered);
    bytesUsed += needed;
    lastShown = lineNo;
  }
  const footer =
    lastShown < totalLines
      ? `\n[cowboy: lines ${startLine}-${lastShown} of ${totalLines}; continue with start_line=${lastShown + 1}]`
      : `\n[cowboy: lines ${startLine}-${lastShown} of ${totalLines}]`;
  return out.join("\n") + footer;
}

// Remote file_buffers policy (matching plugins/claude-code/runtime/tools.mjs &
// docs/remote-file-buffers.md): controls whether ReadFile caches file bytes in
// memory for subsequent EditFile/WriteFile calls without re-reading over the link.
export const FILE_BUFFER_EXCLUDED = Object.freeze([
  ".env",
  ".env.*",
  "*.pem",
  "*.key",
  "*.p12",
  "*.pfx",
  "*.kdbx",
  "id_rsa*",
  "id_ecdsa*",
  "id_ed25519*",
  "**/.ssh/**",
  "**/.gnupg/**",
  "*.png",
  "*.jpg",
  "*.jpeg",
  "*.gif",
  "*.webp",
  "*.pdf",
  "*.ipynb",
  "*.db",
  "*.sqlite",
  "*.sqlite3",
]);

export function fileBufferMatcher(patterns) {
  const compiled = patterns.map((pattern) => {
    let source = "";
    for (let index = 0; index < pattern.length; index++) {
      const char = pattern[index];
      if (char === "*" && pattern[index + 1] === "*") {
        source += ".*";
        index++;
      } else if (char === "*") source += "[^/]*";
      else if (char === "?") source += "[^/]";
      else source += char.replace(/[\\^$.|+()[\]{}]/g, "\\$&");
    }
    return {
      path: pattern.includes("/"),
      regex: new RegExp(`^${source}$`, "i"),
    };
  });
  return (path) =>
    compiled.some(({ path: whole, regex }) => regex.test(whole ? path : posix.basename(path)));
}

export const FILE_BUFFER_DEFAULTS = Object.freeze({
  schema: 1,
  enabled: true,
  max_file_size: 2 * 1024 * 1024,
  excluded: FILE_BUFFER_EXCLUDED,
  cache_max_bytes: 64 * 1024 * 1024,
  cache_max_age_seconds: 24 * 3600,
  target_temp_max_age_seconds: 3600,
  matches: fileBufferMatcher(FILE_BUFFER_EXCLUDED),
});

export const FILE_BUFFERS_DISABLED = Object.freeze({
  ...FILE_BUFFER_DEFAULTS,
  enabled: false,
});

export function validFileBufferPolicy(value) {
  const size = (number, max) => Number.isSafeInteger(number) && number >= 0 && number <= max;
  return (
    value?.schema === 1 &&
    typeof value.enabled === "boolean" &&
    size(value.max_file_size, LIMITS.wholeFile) &&
    Array.isArray(value.excluded) &&
    value.excluded.length <= 256 &&
    value.excluded.every(
      (pattern) =>
        typeof pattern === "string" &&
        pattern.length > 0 &&
        pattern.length <= 256 &&
        pattern.split("**").length <= 9,
    ) &&
    size(value.cache_max_bytes, 1024 ** 3) &&
    size(value.cache_max_age_seconds, 366 * 24 * 3600) &&
    size(value.target_temp_max_age_seconds, 8 * 24 * 3600)
  );
}

/**
 * Streaming filter for stderr that strips an unforgeable per-command cwd
 * sentinel `\x1e__COWBOY_CWD_<nonce>__<path>\x1e` even when split across
 * process/read chunks, returning only clean user bytes.
 */
export class CwdMarkerFilter {
  constructor(nonce) {
    this.prefix = Buffer.from(`\x1e__COWBOY_CWD_${nonce}__`, "utf8");
    this.pending = Buffer.alloc(0);
    this.capturing = false;
    this.captured = [];
    this.capturedBytes = 0;
    this.cwd = undefined;
  }

  push(bytes) {
    if (!bytes?.length) return Buffer.alloc(0);
    const out = [];
    let buf = this.pending.length ? Buffer.concat([this.pending, bytes]) : bytes;
    this.pending = Buffer.alloc(0);
    while (buf.length > 0) {
      if (this.capturing) {
        const end = buf.indexOf(0x1e);
        if (end >= 0) {
          this.captured.push(buf.subarray(0, end));
          const text = Buffer.concat(this.captured).toString("utf8");
          if (text.startsWith("/") && !/[\r\n\0]/.test(text)) {
            this.cwd = text;
          }
          this.capturing = false;
          this.captured = [];
          this.capturedBytes = 0;
          buf = buf.subarray(end + 1);
          continue;
        }
        this.capturedBytes += buf.length;
        if (this.capturedBytes > 8192) {
          // Malformed/unterminated marker: release buffered bytes as ordinary output.
          out.push(this.prefix, ...this.captured, buf);
          this.capturing = false;
          this.captured = [];
          this.capturedBytes = 0;
          return Buffer.concat(out);
        }
        this.captured.push(buf);
        return out.length ? Buffer.concat(out) : Buffer.alloc(0);
      }
      const idx = buf.indexOf(this.prefix);
      if (idx >= 0) {
        if (idx > 0) out.push(buf.subarray(0, idx));
        this.capturing = true;
        this.captured = [];
        this.capturedBytes = 0;
        buf = buf.subarray(idx + this.prefix.length);
        continue;
      }
      // Check if buf ends with a partial prefix of `this.prefix`.
      let keep = 0;
      const maxCheck = Math.min(buf.length, this.prefix.length - 1);
      for (let len = maxCheck; len >= 1; len -= 1) {
        if (buf.subarray(buf.length - len).equals(this.prefix.subarray(0, len))) {
          keep = len;
          break;
        }
      }
      if (keep > 0) {
        if (buf.length > keep) out.push(buf.subarray(0, buf.length - keep));
        this.pending = Buffer.from(buf.subarray(buf.length - keep));
      } else {
        out.push(buf);
      }
      break;
    }
    return out.length ? Buffer.concat(out) : Buffer.alloc(0);
  }

  flush() {
    const out = [];
    if (this.capturing) {
      out.push(this.prefix, ...this.captured);
      this.capturing = false;
      this.captured = [];
      this.capturedBytes = 0;
    }
    if (this.pending.length > 0) {
      out.push(this.pending);
      this.pending = Buffer.alloc(0);
    }
    return out.length ? Buffer.concat(out) : Buffer.alloc(0);
  }
}
