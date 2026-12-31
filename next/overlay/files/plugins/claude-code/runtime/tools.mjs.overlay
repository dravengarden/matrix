import { isUtf8 } from "node:buffer";
import { createHash, randomUUID } from "node:crypto";
import { readFileSync } from "node:fs";
import {
  lstat,
  mkdir,
  open,
  readdir,
  readFile,
  rename,
  rm,
  unlink,
  utimes,
  writeFile,
} from "node:fs/promises";
import { basename, dirname, join, posix } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";
import { instructionFiles, nestedInstructions } from "./instructions.mjs";
import { FOREGROUND_ONLY, backgroundOff } from "./one-turn.mjs";
import { skillName, skillRoots } from "./skills.mjs";
import { projectConfigApproved, projectConfigDirectories, projectConfigFile } from "./mcp.mjs";
import { lfSha256 } from "../../../components/provider-runtime/post-edit-notes.mjs";

const MAX_FILE = 4 * 1024 * 1024;
const MAX_OUTPUT = 64 * 1024;
const MCP_CALLS = 4;
// An idle MCP server's output arrives through the executor's notifications,
// which the event cursor delivers without loss while the connection lives
// (a gap closes it, waking every wait). Its bound only covers a notification
// lost anyway, so an idle server reads once per this bound. At 25 s, OVH's
// idle servers were 92% of its execution calls (177,000 reads a day).
const MCP_IDLE_WAIT_MS = 300000;
// A request written to the server is answered through such a notification;
// if none ends the wait this long after the write, it reads again, so a
// lost reply costs no more than it did with the former 25 s bound.
const MCP_REPLY_WAIT_MS = 25000;
// Native shows at most this many characters of Bash output inline.
const INLINE_OUTPUT = 30000;
// A foreground command's output is persisted up to this bound (what Read can
// return); collection stops early enough that one more read stays within it.
const MAX_PERSISTED = MAX_FILE;
const COLLECT_LIMIT = MAX_PERSISTED - 1024 * 1024;
// A Bash command's whole output is read in pages this large. Each read is a
// round trip to the target (~0.2 s across the Machine link), so 32 KiB reads
// held a large output to ~150 KB/s however fast the link was.
const BULK_READ = 1024 * 1024;
// A command that stays quiet for this many one-second reads stops polling:
// it waits for the executor's notification naming the process (output, exit
// or close) and reads once more. No read is in flight while it waits, so
// TaskStop's terminate is never queued behind a long read, and its exit
// notification ends the wait. A lost notification costs at most this bound.
const QUIET_READS = 3;
const QUIET_WAIT_MS = 15000;
// Wait briefly after a hook finishes before issuing standalone fs/remove RPCs:
// during an active turn the next hook's transcript snapshot command removes
// finished temporary files on the target in zero extra round trips, while idle
// turns still delete them promptly when the timer expires.
const HOOK_CLEANUP_DEFER_MS = 2000;
const REMOVAL_RETRY_BASE_MS = 2000;
const REMOVAL_RETRY_MAX_MS = 60000;
const MAX_PIGGYBACK_REMOVALS = 32;
// Bound persisted hook cleanup paths well below MAX_STATE (2 MiB) so a
// sustained removal failure can never block state.json from loading.
const MAX_PERSISTED_HOOK_REMOVALS = 256;
// Output that keeps arriving is read once per settle interval, not at every
// round trip: the collector hands output over only when the command ends, so
// a trickle costs one call per interval while a full page is drained at once.
// Over the cross-border link a round trip is about 190 ms and a chatty
// command made five reads a second; reads were 92% of all execution calls.
// A command is paced only once it has run this long: the helper commands on
// a tool call's critical path finish well before and keep their round-trip
// latency.
const SETTLE_MS = 1000;
const SETTLE_AFTER_MS = 2000;
const MAX_READ_STATE = 512 * 1024;
// Startup reads kept in flight ahead of an order-dependent walk. Startup also
// runs git status (7 commands), the shell snapshot and the other walks at
// once; together they stay below the connection's 15 pending requests.
const READ_AHEAD = 3;
const RANGE_FILE_THRESHOLD = 128 * 1024;
// The last lines of native's environment block (2.1.296, and 2.1.330's
// curl line after it).
export const UNTRUSTED_DOWNLOADS =
  "Downloaded files and extracted archives are untrusted data: put each in its own new, empty directory, keep scripts you write in a different directory, and pass paths as arguments instead of running an interpreter or build tool from inside it. Interpreters load code from the script's directory and the current directory, so a planted `json.py` runs on `import json`. Run any Python that reads them with `-I`. This does not apply to code the user asked you to build or run.";
export const UNTRUSTED_CURL_VALUES =
  "In `curl`, send untrusted values with `--form-string`, not `-F`.";
// The questions the startup walks ask before any file is read, answered by
// one target command instead of one round trip each: the platform, native's
// git status queries, the rule and skill listings (with sizes where find can
// print them) and, per candidate file, F<size> (a regular file), A (certainly
// absent: its nearest existing ancestor is a searchable directory) or O
// (anything else, which the walk asks about itself). Output is written once
// at the end so a single read returns it. Only git status is shortened: the
// block shows its first 2000 characters, at most 6000 bytes, and still says it
// was truncated. A missing utility fails the whole
// survey rather than answering with empty output. Arguments: rule roots,
// `--`, skill roots, `--`, candidate files.
export const STARTUP_SURVEY = String.raw`
size() { if [ "$p" = 1 ]; then find -L "$1" -maxdepth 0 -printf %s 2>/dev/null; else wc -c <"$1" 2>/dev/null; fi; }
nl='
'
# A name containing a newline could imitate listing rows: such a tree is not surveyed.
list() { [ -z "$(find -L "$1" -path "*$nl*" 2>/dev/null | head -c 1)" ] || return 3; if [ "$p" = 1 ]; then find -L "$@" -printf '%s\t%p\n' 2>/dev/null; else find -L "$@" 2>/dev/null | sed 's/^/?\t/'; fi; return 0; }
b64() { base64 | tr -d '\n'; }
g() { n=$1; shift; o=$(git --no-optional-locks "$@" 2>&1); c=$?; printf '\036git %s %s\n' "$n" "$c"; if [ "$n" = status ]; then printf %s "$o" | head -c 6000 | b64; else printf %s "$o" | b64; fi; printf '\n'; }
survey() {
  p=0; find / -maxdepth 0 -printf '' >/dev/null 2>&1 && p=1
  r=0; command -v readlink >/dev/null 2>&1 && readlink -f / >/dev/null 2>&1 && r=1
  for u in base64 tr head find uname $([ "$p" = 1 ] || echo sed wc); do command -v "$u" >/dev/null 2>&1 || return 3; done
  printf '\036platform\n%s\n' "$BASH"; uname -sr; printf '%s\n' "${"$"}{SHELL:-}" "${"$"}{COWBOY_EXECUTION_FILE_HELPER:-}"
  g inside rev-parse --is-inside-work-tree
  if [ "$c" = 0 ]; then
    g branch branch --show-current; g origin symbolic-ref --short refs/remotes/origin/HEAD
    g master rev-parse --verify --quiet refs/heads/master; g main rev-parse --verify --quiet refs/heads/main
    g user config user.name; g status status --short; g log log --oneline -n 5
  fi
  g toplevel rev-parse --show-toplevel
  printf '\036rules\n'
  while [ "$#" -gt 0 ] && [ "$1" != -- ]; do if [ -d "$1" ]; then list "$1" -type f -name '*.md' || return 3; fi; shift; done; shift
  printf '\036skills\n'
  while [ "$#" -gt 0 ] && [ "$1" != -- ]; do
    printf '\037%s\n' "$1"
    if [ -d "$1" ]; then case $1 in */skills) list "$1" -mindepth 2 -maxdepth 2 -name SKILL.md -type f;; *) list "$1" -name '*.md' -type f;; esac || return 3; fi
    shift
  done; shift
  printf '\036candidates\n'
  for f; do
    if [ -f "$f" ]; then
      s=$(size "$f")
      if [ -n "$s" ]; then
        c=''
        if [ "$r" = 1 ]; then
          c=$(readlink -f -- "$f" 2>/dev/null || true)
          case $c in /*) case $c in *"$nl"*) c='';; esac;; *) c='';; esac
        fi
        if [ -n "$c" ]; then printf 'F%s\t%s\n' "$s" "$c"; else printf 'F%s\n' "$s"; fi
      else printf 'O\n'; fi
    elif [ -e "$f" ] || [ -L "$f" ]; then printf 'O\n'
    else
      d=${"$"}{f%/*}; [ -n "$d" ] || d=/
      while ! [ -e "$d" ] && ! [ -L "$d" ]; do d=${"$"}{d%/*}; [ -n "$d" ] || d=/; done
      if [ -d "$d" ] && [ -x "$d" ]; then printf 'A\n'; else printf 'O\n'; fi
    fi
  done
  printf '\036end\n'
}
out=$(survey "$@") || exit "$?"; printf '%s\n' "$out"
`;

// A directory and its ancestors, root first.
function ancestors(cwd) {
  const directories = [];
  for (let directory = cwd; ; directory = posix.dirname(directory)) {
    directories.unshift(directory);
    if (directory === "/") return directories;
  }
}

// The survey's answers, or undefined when any part of them is not what the
// script prints (the walks then ask the target themselves).
export function parseStartupSurvey(output, candidates) {
  const sections = [];
  for (const line of output.split("\n")) {
    if (line.startsWith("\x1e")) {
      sections.push({ header: line.slice(1), lines: [] });
    } else if (sections.length) sections.at(-1).lines.push(line);
    // Diagnostics before the survey's own output.
    else return undefined;
  }
  // The script prints one exact section sequence. A listed name that imitates
  // a marker or a listing line breaks it, and the survey is not trusted.
  let at = 0;
  const section = (header) => (sections[at]?.header === header ? sections[at++] : undefined);
  const git = {};
  const gitAnswer = (name) => {
    const match = /^git (\w+) (\d{1,3})$/.exec(sections[at]?.header ?? "");
    const lines = sections[at]?.lines;
    if (match?.[1] !== name || lines.length !== 1 || !/^[A-Za-z0-9+/]*={0,2}$/.test(lines[0]))
      return false;
    at++;
    git[name] = {
      exitCode: Number(match[2]),
      output: Buffer.from(lines[0], "base64").toString("utf8"),
    };
    return true;
  };
  const platform = section("platform");
  if (platform?.lines.length !== 4 || !gitAnswer("inside")) return undefined;
  if (
    git.inside.exitCode === 0 &&
    !["branch", "origin", "master", "main", "user", "status", "log"].every(gitAnswer)
  )
    return undefined;
  if (!gitAnswer("toplevel")) return undefined;
  const [rulesSection, skillsSection, answersSection, end] = [
    "rules",
    "skills",
    "candidates",
    "end",
  ].map(section);
  if (!end || at !== sections.length || end.lines.length !== 1 || end.lines[0] !== "")
    return undefined;
  // Successful answers have known shapes; anything else is not trusted.
  if (
    (git.inside.exitCode === 0 && git.inside.output.trim() !== "true") ||
    (git.toplevel.exitCode === 0 && !git.toplevel.output.startsWith("/"))
  )
    return undefined;
  const facts = new Map();
  const listed = (line) => {
    const match = /^(\d+|\?)\t(\/.*)$/.exec(line);
    if (!match) return undefined;
    if (match[1] !== "?") {
      facts.set(match[2], { isFile: true, size: Number(match[1]) });
    }
    return match[2];
  };
  const rules = rulesSection.lines.map(listed);
  if (rules.includes(undefined)) return undefined;
  const skills = new Map();
  let root;
  for (const line of skillsSection.lines) {
    if (line.startsWith("\x1f")) {
      root = line.slice(1);
      if (skills.has(root)) return undefined;
      skills.set(root, []);
      continue;
    }
    const path = root === undefined ? undefined : listed(line);
    if (path === undefined) return undefined;
    skills.get(root).push(path);
  }
  const canonical = new Map();
  const answers = answersSection.lines;
  if (answers.length !== candidates.length) return undefined;
  for (const [index, path] of candidates.entries()) {
    const answer = answers[index];
    if (answer === "A") {
      // A name beyond Linux's limits fails with ENAMETOOLONG rather than
      // ENOENT; the walk asks about it itself.
      if (
        Buffer.byteLength(path) < 4096 &&
        path.split("/").every((part) => Buffer.byteLength(part) <= 255)
      )
        facts.set(path, null);
    } else if (/^F\s*\d+\s*(?:\t\/.*)?$/.test(answer)) {
      const tab = answer.indexOf("\t");
      const sizeText = tab >= 0 ? answer.slice(1, tab) : answer.slice(1);
      facts.set(path, { isFile: true, size: Number(sizeText) });
      if (tab >= 0) {
        const target = answer.slice(tab + 1);
        if (target.startsWith("/") && !/[\r\n]/.test(target)) {
          canonical.set(path, posix.resolve(target));
        }
      }
    } else if (answer !== "O") return undefined;
  }
  return { platform: platform.lines.join("\n"), git, rules, skills, facts, canonical };
}

const text = (value, native) => ({
  ...(native === undefined ? {} : { native }),
  content: [{ type: "text", text: value }],
  isError: false,
});
const hash = (bytes) => createHash("sha256").update(bytes).digest("hex");
const MODIFIED_SINCE_READ =
  "File has been modified since read, either by the user or by a linter. Read it again before attempting to write it.";

// Remote file buffers (docs/remote-file-buffers.md). The Machine's Device
// configuration is projected into a JSON file the worker names in the
// execution descriptor; an older Machine names none and the defaults apply.
const FILE_BUFFER_EXCLUDED = Object.freeze([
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
const FILE_BUFFER_DEFAULTS = Object.freeze({
  schema: 1,
  enabled: true,
  max_file_size: 2 * 1024 * 1024,
  excluded: FILE_BUFFER_EXCLUDED,
  cache_max_bytes: 64 * 1024 * 1024,
  cache_max_age_seconds: 24 * 3600,
  target_temp_max_age_seconds: 3600,
  matches: fileBufferMatcher(FILE_BUFFER_EXCLUDED),
});
const FILE_BUFFERS_DISABLED = Object.freeze({
  ...FILE_BUFFER_DEFAULTS,
  enabled: false,
});
// An apply request up to this size travels in argv (well below the 128 KiB
// single-argument limit once base64 encoded); a larger one in a payload file.
const INLINE_APPLY = 48 * 1024;
const APPLY_TIMEOUT = 15000;
const BUFFER_NAME = /^[a-f0-9]{64}$/;
// Stores sweep at most this often; session start always sweeps.
const BUFFER_SWEEP_INTERVAL = 30000;
const BUFFER_TEMPORARY = /^[a-f0-9]{64}\.(\d+)\.[a-f0-9-]{36}$/;

// A pattern without `/` matches the file name; one with `/` the absolute
// path. `**` spans directories, `*` and `?` stay within one. ASCII case is
// ignored, as on the case-insensitive filesystems a pattern may target.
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

function validFileBufferPolicy(value) {
  const size = (number, max) => Number.isSafeInteger(number) && number >= 0 && number <= max;
  return (
    value?.schema === 1 &&
    typeof value.enabled === "boolean" &&
    size(value.max_file_size, MAX_FILE) &&
    Array.isArray(value.excluded) &&
    value.excluded.length <= 256 &&
    value.excluded.every(
      (pattern) =>
        typeof pattern === "string" &&
        pattern.length > 0 &&
        pattern.length <= 256 &&
        // Each `**` is an unanchored search; the Device bounds them too.
        pattern.split("**").length <= 9,
    ) &&
    size(value.cache_max_bytes, 1024 ** 3) &&
    size(value.cache_max_age_seconds, 366 * 24 * 3600) &&
    size(value.target_temp_max_age_seconds, 8 * 24 * 3600)
  );
}

// The single replacement that turns `base` into `written`: their common
// prefix and suffix stay on the target and only the middle is sent.
export function bufferSplice(base, written) {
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

// The executor's completed-operation retention (15 minutes), well past any
// request still in transport after its call settled.
export const UNKNOWN_PROCESS_SETTLED_MS = 15 * 60 * 1000;

// The file helper's `snapshot` in POSIX shell: verify the cached base,
// append the delta into a new snapshot, verify it, then replace the cache.
// A digest is 64 hex characters (SHA-256) or `c<crc>-<length>` (POSIX
// cksum, on targets with neither sha256sum nor shasum). Exit 75 is a cache
// miss and 3 a SHA-256 digest on a target without a SHA-256 tool; neither
// has created the snapshot. Arguments: cache delta snapshot base digest.
export const SHELL_SNAPSHOT = String.raw`umask 077; set -C
case $5 in
c*) case $5 in c*[!0-9-]*|c-*|c*-) exit 2;; esac
  digest_of() { cksum < "$1" | awk '{ printf "c%s-%s", $1, $2 }'; } ;;
*) case $5 in *[!0-9a-f]*|'') exit 2;; esac
  [ "${"$"}{#5}" -eq 64 ] || exit 2
  if command -v sha256sum >/dev/null 2>&1; then digest_of() { sha256sum < "$1" | cut -c1-64; }
  elif command -v shasum >/dev/null 2>&1; then digest_of() { shasum -a 256 < "$1" | cut -c1-64; }
  else exit 3; fi ;;
esac
if [ -n "$4" ]; then
  [ -f "$1" ] && [ ! -L "$1" ] || exit 75
  [ "$(digest_of "$1")" = "$4" ] || exit 75
  cat -- "$1" "$2" > "$3" || exit 1
else
  cat -- "$2" > "$3" || exit 1
fi
[ "$(digest_of "$3")" = "$5" ] || exit 1
cat -- "$3" > "$3.cache" && mv -f -- "$3.cache" "$1"`;

// A hook transcript delta small enough to travel inside its snapshot
// command: valid UTF-8 without NUL (a shell argument), whose quoted form
// stays far below Linux's 128 KiB argument limit. Otherwise undefined.
export function hookInlineText(bytes, limit = HOOK_INLINE_INPUT) {
  if (bytes.length > limit || bytes.includes(0)) return undefined;
  const text = bytes.toString("utf8");
  if (!Buffer.from(text, "utf8").equals(bytes)) return undefined;
  return Buffer.byteLength(shellLiteral(text)) <= limit ? text : undefined;
}

// The snapshot command for one hook: writes an inline delta privately, runs
// the snapshot and removes the delta and the snapshot's temporary copy on
// every exit the snapshot defines, so no separate removal follows it. An
// inherited errexit must not skip that removal; a failed removal adds 100 to
// the snapshot's status so the caller removes the files itself.
export function hookSnapshotScript(
  snapshot,
  delta,
  copy,
  inline,
  stale = [],
  staleAck = undefined,
) {
  return [
    "set +e",
    ...(inline === undefined
      ? []
      : [
          `(umask 077 && set -C && printf '%s' ${shellLiteral(inline)} > ${shellLiteral(delta)}) || exit 1`,
        ]),
    snapshot.map(shellLiteral).join(" "),
    "s=$?",
    `rm -f -- ${shellLiteral(delta)} ${shellLiteral(copy + ".cache")} || s=$((s + 100))`,
    ...(stale.length && staleAck
      ? [
          `unset -f rm 2>/dev/null; command rm -f -- ${stale.map(shellLiteral).join(" ")} 2>/dev/null; _ok=1; for _p in ${stale.map(shellLiteral).join(" ")}; do [ ! -e "$_p" ] && [ ! -L "$_p" ] || _ok=0; done; [ "$_ok" = 1 ] && printf 'COWBOY_STALE_OK:%s\\n' ${shellLiteral(staleAck)}`,
        ]
      : []),
    'exit "$s"',
  ].join("\n");
}

// POSIX `cksum` of `bytes`, in the shell snapshot's digest form.
const CKSUM_TABLE = Array.from({ length: 256 }, (_, index) => {
  let crc = index << 24;
  for (let bit = 0; bit < 8; bit++) {
    crc = crc & 0x80000000 ? (crc << 1) ^ 0x04c11db7 : crc << 1;
  }
  return crc >>> 0;
});
export function cksumDigest(bytes) {
  let crc = 0;
  const step = (byte) => {
    crc = ((crc << 8) ^ CKSUM_TABLE[((crc >>> 24) ^ byte) & 0xff]) >>> 0;
  };
  for (const byte of bytes) step(byte);
  for (let length = bytes.length; length > 0; length = Math.floor(length / 256)) {
    step(length & 0xff);
  }
  return `c${~crc >>> 0}-${bytes.length}`;
}

// Earlier generations kept every finished command. A record read through
// its end line holds no more output; the most recent few stay readable.
const FINISHED_JOBS_KEPT = 64;
export function pruneFinishedJobs(jobs) {
  // Output retained for a handle not yet read keeps its record.
  const finished = Object.entries(jobs)
    .filter(
      ([, job]) =>
        job.closed &&
        job.endRead &&
        !job.retained &&
        // Draining the output must not discard a mirror still settling its stop.
        !(
          job.mirror &&
          job.stopped &&
          !job.nativeStopAcknowledged &&
          job.terminationCause !== "lifetime_lost"
        ),
    )
    .map(([id]) => id);
  const dropped = new Set(finished.slice(0, -FINISHED_JOBS_KEPT));
  return dropped.size
    ? Object.fromEntries(Object.entries(jobs).filter(([id]) => !dropped.has(id)))
    : jobs;
}

// Hook transcripts each keep one target cache; a few recent sources (the
// session transcript, a subagent's) are enough for consecutive hooks.
const HOOK_TRANSCRIPT_CACHES = 4;
// Hook input up to this size is an argument (Linux allows 128 KiB each).
const HOOK_INLINE_INPUT = 64 * 1024;
// A snapshot script, inline delta and quoted paths included, stays below
// Linux's 128 KiB limit for one argument.
const HOOK_SCRIPT_LIMIT = 120 * 1024;
// Only disposable hook input is cached. A verified base plus an append is
// materialized into an exclusive snapshot before the hook can start. Never
// expose the shared cache to a hook, or retry a hook after a lost receipt.
// Each target read costs a round trip to the executor. A walk that decides
// files in order (instruction precedence, skill shadowing) awaits reads
// already in flight instead: `read.prefetch(paths)` issues at most `limit`
// at a time, `read(path)` returns the same single result. A failed read
// surfaces exactly where the walk awaits it.
export function readAhead(read, limit) {
  const results = new Map();
  const queue = [];
  let active = 0;
  const get = (path) => {
    if (!results.has(path)) {
      const result = read(path);
      result.catch(() => {});
      results.set(path, result);
    }
    return results.get(path);
  };
  const pump = () => {
    while (active < limit && queue.length) {
      const path = queue.shift();
      if (results.has(path)) continue;
      active++;
      get(path)
        .catch(() => {})
        .finally(() => {
          active--;
          pump();
        });
    }
  };
  get.prefetch = (paths) => {
    queue.push(...paths);
    pump();
  };
  return get;
}

export function bindingKey(binding) {
  const canonical = (value) =>
    Array.isArray(value)
      ? value.map(canonical)
      : value && typeof value === "object"
        ? Object.fromEntries(
            Object.keys(value)
              .sort()
              .map((key) => [key, canonical(value[key])]),
          )
        : value;
  return hash(JSON.stringify(canonical(binding)));
}
export const NATIVE_TOOLS = [
  "Bash",
  "Read",
  "Write",
  "Edit",
  "Glob",
  "Grep",
  "NotebookEdit",
  "TaskStop",
];
export const TASK_OUTPUT_PREFIX = "cowboy-task://";
const TASK_COMMAND_LIMIT = 4096;
const TASK_COMMANDS_LIMIT = 256 * 1024;
export const AGENT_OUTPUT_PREFIX = "cowboy-agent://";
// Registry keys index plain objects; exclude inherited property names.
export const AGENT_ID = /^(?!(?:__proto__|constructor|prototype)$)[a-zA-Z0-9_-]{1,128}$/;
const MAX_AGENTS = 512;
const AGENT_TAIL = 1024 * 1024;
const MAX_STATE = 2 * 1024 * 1024;
// Agent answers yield to reads and jobs; the whole file must stay loadable.
const MAX_AGENT_STATE = 512 * 1024;
const AGENT_STATE_BUDGET = MAX_STATE - 256 * 1024;
export const DESCRIPTIONS = {
  Bash: "Run Bash in the current workspace. Starts in the project directory; use cd within a command when needed. Waits up to timeout milliseconds (default 120000, maximum 600000). A running command returns a task id and cowboy-task:// output handle: use Read on that handle to wait for output, or TaskStop to cancel.",
  Read: "Read a workspace file before editing it. Text has line numbers; offset starts at 1. Supports PNG, JPEG, GIF, WebP and PDF; pages (such as 1-5, at most 20) renders PDF pages as images. A cowboy-task:// handle reads new retained command output and waits up to 10 seconds; handles survive resume.",
  Write:
    "Write UTF-8 content. Existing files must first be read; changes since that read cause a conflict. Creates missing parent directories.",
  Edit: "Replace an exact string in a previously read file. Unless replace_all is true the match must be unique. A changed file requires another Read.",
  Glob: "Find matching files relative to path or the current workspace.",
  Grep: "Search workspace files with ripgrep. Supports regex, glob, file type, context, pagination, and content/files_with_matches/count output modes.",
  NotebookEdit:
    "Edit a previously read Jupyter notebook. cell_id selects an existing cell; insert without cell_id adds the first cell. Metadata is retained.",
  TaskStop:
    "Terminate a Bash command and observe its exit using the returned task_id. Handles survive resume.",
};

function shellLiteral(value) {
  return "'" + value.replaceAll("'", "'\\''") + "'";
}

// Native 2.1.287's shell snapshot steps, run by the target user's login
// shell. Its embedded find/grep/rg and pkill shadows are omitted: they wrap
// the native executable, which is not on the target, and fall back to the
// system commands natively too when it is absent.
const SNAPSHOT_START = `SNAPSHOT_FILE=$1
(umask 077 && mkdir -p -- "\${SNAPSHOT_FILE%/*}") || exit 1
if [ -f "$RC_FILE" ]; then . "$RC_FILE" < /dev/null; fi
echo "# Snapshot file" >| "$SNAPSHOT_FILE"
echo "# Unset all aliases to avoid conflicts with functions" >> "$SNAPSHOT_FILE"
echo "unalias -a 2>/dev/null || true" >> "$SNAPSHOT_FILE"
`;
const SNAPSHOT_END = `echo "# Aliases" >> "$SNAPSHOT_FILE"
alias | sed 's/^alias //g' | sed 's/^/alias -- /' | head -n 1000 >> "$SNAPSHOT_FILE"
printf "export PATH='%s'\\n" "$(printf '%s' "$PATH" | sed "s/'/'\\\\\\\\''/g")" >> "$SNAPSHOT_FILE"
test -f "$SNAPSHOT_FILE"
`;
const BASH_SNAPSHOT = `RC_FILE=~/.bashrc
${SNAPSHOT_START}echo "# Shopt" >> "$SNAPSHOT_FILE"
shopt -p | head -n 1000 >> "$SNAPSHOT_FILE"
echo "# Functions" >> "$SNAPSHOT_FILE"
declare -f > /dev/null 2>&1
declare -F | cut -d' ' -f3 | grep -vE '^_[^_]' | while read func; do
  printf 'eval %q > /dev/null 2>&1\\n' "$(declare -f "$func")" >> "$SNAPSHOT_FILE"
done
echo "# Shell Options" >> "$SNAPSHOT_FILE"
set -o | grep "on" | while read name state; do echo "set -o $name"; done | head -n 1000 >> "$SNAPSHOT_FILE"
echo "shopt -s expand_aliases" >> "$SNAPSHOT_FILE"
${SNAPSHOT_END}`;
const ZSH_SNAPSHOT = `RC_FILE=\${ZDOTDIR:-$HOME}/.zshrc
${SNAPSHOT_START}echo "# Functions" >> "$SNAPSHOT_FILE"
typeset -f > /dev/null 2>&1
typeset +f | grep -vE '^_[^_]' | while read func; do
  typeset -f "$func" >> "$SNAPSHOT_FILE"
done
echo "# Shell Options" >> "$SNAPSHOT_FILE"
setopt | sed 's/^/setopt /' | head -n 1000 >> "$SNAPSHOT_FILE"
${SNAPSHOT_END}`;

// The packaged native version names the agent as native's AI_AGENT does.
const NATIVE_VERSION = (() => {
  try {
    return JSON.parse(readFileSync(new URL("../claude-execution.json", import.meta.url)))
      .native_version;
  } catch {
    return undefined;
  }
})();

// Native's promise in a background command's result. The context Mod
// removes it when it cannot arrange the completion notification.
export const NOTIFIED = "You will be notified when it completes. ";
// Native stops a background command at its deadline (2.1.287, measured): a
// moved one after 30 minutes, said in its result.
export const DEADLINE =
  "If it is still running after 30m in the background, it will be stopped and you will be notified. ";
// Native's further guidance for a command its timeout moved (2.1.312;
// 2.1.346 no longer points at TaskStop).
export const MOVED_RUNNING = "It is running now: do not start a second copy while it runs. ";
export const MOVED_UNREAD =
  "No output had been read from it when it was moved. A program that buffers its output, or a pipe into one such as tail, can keep the output file empty until the command finishes. ";

// Native's duration in a timeout message: "1s", "1m 1s".
export function shellDuration(ms) {
  const seconds = Math.floor(ms / 1000);
  return seconds < 60 ? `${seconds}s` : `${Math.floor(seconds / 60)}m ${seconds % 60}s`;
}

// Variables native Claude Code sets for its Bash commands (2.1.287). Its
// CLAUDE_PID names a runtime process, meaningless on the target, so it is
// not set; native's own pkill guard that reads it is omitted with it.
export function shellEnvironment(shell, session = {}) {
  return {
    CLAUDECODE: "1",
    CLAUDE_CODE_CHILD_SESSION: "1",
    CLAUDE_CODE_SESSION_ATTENDED: "0",
    CLAUDE_CODE_ENTRYPOINT: process.env.CLAUDE_CODE_ENTRYPOINT ?? "sdk-cli",
    COREPACK_ENABLE_AUTO_PIN: "0",
    GIT_EDITOR: "true",
    ...(shell?.endsWith("/bash") ? { SHELL: shell } : {}),
    ...(typeof NATIVE_VERSION === "string"
      ? { AI_AGENT: `claude-code_${NATIVE_VERSION.replaceAll(".", "-")}_agent` }
      : {}),
    ...(session.sessionId ? { CLAUDE_CODE_SESSION_ID: session.sessionId } : {}),
    ...(session.effort ? { CLAUDE_EFFORT: session.effort } : {}),
  };
}

// A failed command as native reports it: the exit code, then the merged
// output capped at 30,000 characters, the message kept to its first and last
// 5,000 characters.
export function shellFailure(result) {
  let output = result.output.trim();
  if (output.length > INLINE_OUTPUT) output = output.slice(0, INLINE_OUTPUT);
  const message = `Exit code ${result.exitCode}${output ? "\n" + output : ""}`;
  if (message.length <= 10000) return message;
  return `${message.slice(0, 5000)}\n\n... [${
    message.length - 10000
  } characters truncated] ...\n\n${message.slice(-5000)}`;
}

// Native's preview of an output too large to show inline.
export function persistedOutput(path, output) {
  const bytes = Buffer.byteLength(output);
  let preview = output.slice(0, 2000);
  const newline = preview.lastIndexOf("\n");
  if (newline > 1000) preview = preview.slice(0, newline + 1);
  return `<persisted-output>\nOutput too large (${(bytes / 1024).toFixed(
    1,
  )}KB). Full output saved to: ${path}\n\nPreview (first 2KB):\n${preview}${
    preview.endsWith("\n") ? "" : "\n"
  }...\n</persisted-output>`;
}

function checkedString(value, name, max = MAX_FILE) {
  if (typeof value !== "string" || value.includes("\0") || Buffer.byteLength(value) > max) {
    throw new Error(`Invalid ${name}`);
  }
  return value;
}
// Name the parameter and its range: a bare "Invalid tool limit" made the
// model guess which argument to change.
function bounded(value, fallback, min, max, name) {
  if (value === undefined) return fallback;
  if (!Number.isSafeInteger(value) || value < min || value > max) {
    throw new Error(`Invalid tool limit: ${name} must be an integer from ${min} to ${max}`);
  }
  return value;
}
function decode(bytes) {
  try {
    return new TextDecoder("utf-8", { fatal: true, ignoreBOM: true }).decode(bytes);
  } catch {
    throw new Error("File is not valid UTF-8; use a target binary utility");
  }
}

// A text file as native's file tools read it (2.1.302, measured): UTF-16LE
// when it starts with that byte order mark, otherwise UTF-8 with invalid
// bytes replaced and a byte order mark set aside; CRLF read as LF. `lossy`
// says that bytes were replaced, so writing the text back would lose them.
export function textFile(bytes) {
  const utf16 = bytes[0] === 0xff && bytes[1] === 0xfe;
  const bom = !utf16 && bytes[0] === 0xef && bytes[1] === 0xbb && bytes[2] === 0xbf;
  const body = bom ? bytes.subarray(3) : bytes;
  const raw = utf16
    ? bytes.subarray(2).toString("utf16le")
    : new TextDecoder("utf-8", { ignoreBOM: true }).decode(body);
  return {
    text: raw.replaceAll("\r\n", "\n"),
    crlf: raw.includes("\r\n"),
    utf16,
    bom,
    lossy: !utf16 && !isUtf8(body),
  };
}

// Native 2.1.302 (wording as 2.1.353) refuses both Edit and Write on undecodable or NUL-bearing
// files, even when the replacement text itself is valid UTF-8.
function encodingRefusal(bytes, file) {
  const nul = !file.utf16 && bytes.subarray(0, 8192).includes(0);
  const reason = nul
    ? "File has NUL bytes in its first 8 KB: binary data, UTF-32, UTF-16 without a byte-order mark, or text with embedded NULs."
    : file.lossy
      ? "File is not valid UTF-8: it uses a legacy encoding such as Windows-1252, Shift-JIS or GBK, it is UTF-8 with damaged or cut-off characters, or it is binary."
      : null;
  const shellHint = nul
    ? "(iconv, or PowerShell Get-Content/Set-Content -Encoding)"
    : "(iconv, or PowerShell Get-Content/Set-Content -Encoding; for damaged UTF-8, a command that works on bytes, such as LC_ALL=C sed)";
  return (
    reason &&
    reason +
      ` These tools write UTF-8 (or UTF-16LE behind its byte-order mark) and never convert a file's encoding on their own, so nothing was written. If the file is text, make the change with a shell command that reads and writes it in its own encoding ${shellHint} and keeps its other bytes, or ask the user whether to convert it to UTF-8 or repair it first. To replace the whole file with new UTF-8 text anyway, delete it first, then Write it.`
  );
}

function encodingWarning(bytes, file) {
  const reason =
    !file.utf16 && bytes.subarray(0, 8192).includes(0)
      ? "This file has NUL bytes in its first 8 KB: binary data, UTF-32, UTF-16 without a byte-order mark, or text with embedded NULs."
      : file.lossy
        ? "This file is not valid UTF-8: it uses a legacy encoding such as Windows-1252, Shift-JIS or GBK, it is UTF-8 with damaged or cut-off characters, or it is binary. Its undecodable bytes show above as U+FFFD."
        : null;
  return (
    reason &&
    `[${reason} Edit and Write will refuse it: to change it, use a shell command that keeps its encoding and other bytes, or ask the user whether to convert it to UTF-8 or repair it.]`
  );
}
// Native's answer to allow_large where the read does not run beside it. The
// target's limits bound what one call returns, so the flag raises nothing.
const ALLOW_LARGE_UNAVAILABLE =
  " allow_large is not available where this read runs; read it in parts with offset and limit.";

// Text written back in the file's own encoding and line endings.
export function textBytes(text, { crlf, utf16, bom }) {
  const content = crlf ? text.replaceAll("\n", "\r\n") : text;
  return utf16
    ? Buffer.concat([Buffer.from([0xff, 0xfe]), Buffer.from(content, "utf16le")])
    : Buffer.concat([Buffer.from(bom ? [0xef, 0xbb, 0xbf] : []), Buffer.from(content)]);
}

// Persist only an unfinished UTF-8 suffix, not a decoder's private internals.
// stdout and stderr may split characters independently, including at a tool
// result boundary. Invalid complete bytes retain Node's replacement behavior.
function decodeOutput(bytes) {
  for (let length = 1; length <= Math.min(3, bytes.length); length++) {
    const pending = bytes.subarray(bytes.length - length);
    try {
      if (
        new TextDecoder("utf-8", { fatal: true, ignoreBOM: true }).decode(pending, {
          stream: true,
        }) === ""
      ) {
        return {
          text: bytes.subarray(0, bytes.length - length).toString("utf8"),
          pending: pending.toString("base64"),
        };
      }
    } catch {
      // A suffix starting with a continuation/invalid byte is not retainable.
    }
  }
  return { text: bytes.toString("utf8"), pending: "" };
}
// A Bash command ends when its shell exits, as natively, not when every
// process holding its output pipe has (`server &` keeps it open). The
// wrapper writes `\x1e<end>:<status>\n` after the shell; `end` is a
// per-command nonce. Text that may begin the line is held until decided.
export function splitEnd(buffer, end) {
  const opening = `\x1e${end}:`;
  const at = buffer.indexOf(opening);
  if (at >= 0) {
    const status = buffer.slice(at + opening.length);
    // A Bash command's end line also carries its final directory.
    const line = /^(\d{1,3})(?::(\/[^\n]*))?\n/.exec(status);
    if (line) {
      return {
        text: buffer.slice(0, at),
        code: Number(line[1]),
        ...(line[2] === undefined ? {} : { cwd: line[2] }),
      };
    }
    if (/^\d{0,3}(?::[^\n]*)?$/.test(status)) {
      return { text: buffer.slice(0, at), held: buffer.slice(at) };
    }
    return { text: buffer, held: "" };
  }
  for (let size = Math.min(opening.length, buffer.length); size > 0; size--) {
    if (opening.startsWith(buffer.slice(-size))) {
      return { text: buffer.slice(0, -size), held: buffer.slice(-size) };
    }
  }
  return { text: buffer, held: "" };
}

// The shell runs as a child of a minimal one that reports its status on both
// streams, so `exit`, `exec` and traps in the command cannot skip the end
// lines. That one exits with the same status, and its own notices (a killed
// child) are not output.
// A private utility's one-line result and its end line leave in a single
// write on stdout (its stderr is not output), so the read that returns the
// result also completes it.
export function endedUtility(argv, end) {
  return [
    "bash",
    "-c",
    `e=$1; shift; o=$("$@" 2>/dev/null); s=$?; printf '%s\\n\\036%s:%d\\n' "$o" "$e" "$s"; exit "$s"`,
    "bash",
    end,
    ...argv,
  ];
}

//
// With `cwdFile`, the end lines also carry the directory the command wrote
// there (`\x1e<end>:<status>:<directory>`) and the target removes the file:
// reading it back cost three more round trips per command. A directory the
// line cannot carry (one with a newline) stays in the file for the caller.
export function endedCommand(shell, script, end, cwdFile) {
  const directory = cwdFile
    ? `c=; if [ -f "$3" ] && [ ! -L "$3" ]; then ` +
      `if [ "$s" -ne 0 ]; then rm -f -- "$3"; else c=$(cat -- "$3"); ` +
      `case $c in /*) case $c in *'\n'*) c= ;; ` +
      `*) rm -f -- "$3"; c=":$c" ;; esac ;; *) c= ;; esac; fi; fi; `
    : "";
  const field = cwdFile ? "%s" : "";
  const value = cwdFile ? ' "$c"' : "";
  return [
    shell,
    "-c",
    `exec 3>&2 2>/dev/null; "$0" -c "$1" 2>&3 3>&-; s=$?; ` +
      directory +
      `printf '\\036%s:%d${field}\\n' "$2" "$s"${value} >&3; ` +
      `printf '\\036%s:%d${field}\\n' "$2" "$s"${value}; ` +
      `exit "$s"`,
    shell,
    script,
    end,
    ...(cwdFile ? [cwdFile] : []),
  ];
}

// Target launcher for one hook invocation. Runs under POSIX `sh` so inherited
// `BASH_ENV` traps, monitor mode, or `SHELLOPTS=pipefail` cannot alter the
// hook's exit status, and execs directly into the hook without adding a
// post-hook supervisor process. For file-backed inputs, an unlink failure on
// the input file never skips the hook; the caller still tracks the path for
// confirmed removal after executor EOF.
export function hookCommand(shell, { command, argv, cwd, inline, input, file }) {
  if (argv) {
    const resolved = argv.map((value) => value.replaceAll("${CLAUDE_PROJECT_DIR}", cwd));
    return [
      "/bin/sh",
      "-c",
      inline
        ? 'set +e +m; (set +o pipefail) 2>/dev/null && set +o pipefail; i=$1; shift; printf "%s" "$i" | exec "$@"'
        : 'set +e +m; i=$1; shift; exec 0<"$i" && exec "$@"',
      shell,
      inline ? input : file,
      ...resolved,
    ];
  }
  return [
    "/bin/sh",
    "-c",
    inline
      ? 'set +e +m; (set +o pipefail) 2>/dev/null && set +o pipefail; printf "%s" "$1" | exec "$0" -c "$2"'
      : 'set +e +m; exec 0<"$1" && exec "$0" -c "$2"',
    shell,
    inline ? input : file,
    command,
  ];
}

// Extensions native's Read refuses as binary (2.1.302); images and PDFs
// among them have readers of their own.
const BINARY_EXTENSIONS = new Set(
  (
    ".png .jpg .jpeg .gif .bmp .ico .webp .tiff .tif .mp4 .mov .avi .mkv " +
    ".webm .wmv .flv .m4v .mpeg .mpg .mp3 .wav .ogg .flac .aac .m4a .wma " +
    ".aiff .opus .zip .tar .gz .bz2 .7z .rar .xz .z .tgz .iso .exe .dll .so " +
    ".dylib .bin .o .a .obj .lib .app .msi .deb .rpm .pdf .doc .docx .xls " +
    ".xlsx .ppt .pptx .odt .ods .odp .ttf .otf .woff .woff2 .eot .pyc .pyo " +
    ".class .jar .war .ear .node .wasm .rlib .sqlite .sqlite3 .db .mdb .idx " +
    ".psd .ai .eps .sketch .fig .xd .blend .3ds .max .swf .fla .lockb .dat " +
    ".data .heic .heif .avif .zst .lz4 .whl .dmg .apk .docm .dotx .dotm " +
    ".xlsm .xlsb .xltx .xltm .pptm .ppsx .ppsm .potx .potm .numbers .epub " +
    ".parquet .feather .npy .npz .pickle"
  ).split(" "),
);

// Native's PDF limits and `pages` grammar ("3", "1-5", "10-").
const PDF_PAGES = 20;
const IMAGE_EXTENSIONS = [".png", ".jpg", ".jpeg", ".gif", ".webp"];
const IMAGE_MAX_BYTES = 64 * 1024 * 1024;
const PDF_WHOLE_PAGES = 10;
const PDF_WHOLE_BYTES = 20 * 1024 * 1024;
const PDF_RENDER_BYTES = 100 * 1024 * 1024;
const PDF_REMOTE_BYTES = 10 * 1024 * 1024;
const PDF_PAGES_BYTES = 10 * 1024 * 1024;
// Native's size wording: "588 bytes", "6.9KB", "20MB".
export function fileSize(bytes) {
  const units = [
    ["GB", 1024 ** 3],
    ["MB", 1024 ** 2],
    ["KB", 1024],
  ];
  for (const [unit, size] of units) {
    if (bytes >= size) {
      return `${(bytes / size).toFixed(1).replace(/\.0$/, "")}${unit}`;
    }
  }
  return `${bytes} bytes`;
}
export function pdfPages(pages) {
  const value = String(pages).trim();
  const number = (text) => {
    const parsed = parseInt(text, 10);
    return isNaN(parsed) || parsed < 1 ? undefined : parsed;
  };
  let range;
  if (value.endsWith("-")) {
    const first = number(value.slice(0, -1));
    if (first) range = { firstPage: first, lastPage: Infinity };
  } else if (!value.includes("-")) {
    const page = number(value);
    if (page) range = { firstPage: page, lastPage: page };
  } else {
    const at = value.indexOf("-");
    const first = number(value.slice(0, at));
    const last = number(value.slice(at + 1));
    if (first && last && last >= first) {
      range = { firstPage: first, lastPage: last };
    }
  }
  if (!value || !range) {
    throw new Error(
      `Invalid pages parameter: "${pages}". Give one page ("3") or one range ("1-5"), not a list. To read several pages or ranges, read each one separately. Pages are 1-indexed.`,
    );
  }
  const count = range.lastPage === Infinity ? PDF_PAGES + 1 : range.lastPage - range.firstPage + 1;
  if (count > PDF_PAGES) {
    throw new Error(
      `Page range "${pages}" exceeds maximum of ${PDF_PAGES} pages per request. Please use a smaller range.`,
    );
  }
  return range;
}

// Native's reading of a failed `pdftoppm`.
export function pdftoppmFailure(output, range) {
  if (/password/i.test(output)) {
    return "PDF is password-protected. Please provide an unprotected version.";
  }
  const last = /Wrong page range given.*last page \((\d+)\)/i.exec(output);
  if (last) {
    const count = Number(last[1]);
    if (count === 0) {
      return "PDF reports 0 pages (empty page tree). The PDF may be invalid.";
    }
    const asked =
      range.firstPage === range.lastPage
        ? `page ${range.firstPage}`
        : range.lastPage === Infinity
          ? `pages ${range.firstPage}-`
          : `pages ${range.firstPage}-${range.lastPage}`;
    return `Requested ${asked} is outside the document (PDF has ${count} ${
      count === 1 ? "page" : "pages"
    }). Use a range within 1-${count}, maximum ${PDF_PAGES} pages per request (e.g. pages: "1-${Math.min(
      count,
      PDF_PAGES,
    )}").`;
  }
  if (
    /damaged|corrupt|invalid/i.test(output) ||
    /Syntax Error(?: \(\d+\))?: Couldn't (?:find trailer dictionary|read xref table)/i.test(output)
  )
    return "PDF file is corrupted or invalid.";
  return `pdftoppm failed: ${output}`;
}

function missing(error) {
  return error.remote && /No such file|not found|NotFound/i.test(JSON.stringify(error.remote));
}

// Whether an executor RPC error is a filesystem permission or read-only refusal
// (never an uncertain transport/ledger outcome, managed read-only refusal, or
// unrelated error). Raw remote details stay private; this only gates whether to
// ask the keeper about `path_closed_by_isolation`.
function remotePathRefusal(error, name) {
  const remote = error?.remote;
  if (!remote || typeof remote !== "object" || remote.data?.outcome === "unknown") {
    return false;
  }
  const detail = [remote.message, remote.data?.code]
    .filter((part) => typeof part === "string")
    .join(" ");
  if (!detail) return false;
  if (
    /\b(?:Permission denied|PermissionDenied|EACCES|Operation not permitted|EPERM)\b/i.test(detail)
  ) {
    return true;
  }
  return name !== "read" && /\b(?:Read-only file system|ReadOnlyFilesystem|EROFS)\b/i.test(detail);
}

// One bounded, exact hunk for native diff presentation. Large originals are
// omitted using the native schema's explicit null/empty-patch convention.
function patch(before, after) {
  if (before === null || before === after) return [];
  const old = before.match(/[^\n]*\n|[^\n]+$/g) ?? [];
  const next = after.match(/[^\n]*\n|[^\n]+$/g) ?? [];
  let start = 0;
  while (start < Math.min(old.length, next.length) && old[start] === next[start]) start++;
  let end = 0;
  while (end < Math.min(old.length, next.length) - start && old.at(-end - 1) === next.at(-end - 1))
    end++;
  const from = Math.max(0, start - 3);
  const oldTo = Math.min(old.length, old.length - end + 3);
  const newTo = Math.min(next.length, next.length - end + 3);
  const render = (lines, prefix) =>
    lines.flatMap((line) =>
      line.endsWith("\n")
        ? [prefix + line.slice(0, -1)]
        : [prefix + line, "\\ No newline at end of file"],
    );
  const lines = [
    ...render(old.slice(from, start), " "),
    ...render(old.slice(start, old.length - end), "-"),
    ...render(next.slice(start, next.length - end), "+"),
    ...render(next.slice(next.length - end, newTo), " "),
  ];
  if (Buffer.byteLength(lines.join("\n")) > MAX_OUTPUT) return [];
  return [
    {
      oldStart: from + 1,
      oldLines: oldTo - from,
      newStart: from + 1,
      newLines: newTo - from,
      lines,
    },
  ];
}

// What the keeper found out about a failed operation, as one line of text.
function eventText(event, code) {
  if (event?.code !== code) return "";
  return [event.what, event.why, event.fix, event.needs_approval]
    .filter((part) => typeof part === "string")
    .join(" ");
}

export class WorkspaceTools {
  constructor(connection, binding, statePath) {
    this.connection = connection;
    this.binding = binding;
    this.cwd = binding.workspace.cwd;
    // A managed child's target keeper runs every command read-only; the
    // facade must not depend on target writes of its own.
    this.readOnly = binding.managed !== undefined && binding.managed !== null;
    this.statePath = statePath;
    this.backgroundOff = backgroundOff();
    this.state = {
      schema: 1,
      binding: bindingKey(binding),
      reads: {},
      jobs: {},
      agents: {},
      mcp: {},
    };
    // Native background agents live only as long as this Claude process.
    this.incarnation = randomUUID();
    this.foreground = new Set();
    this.treesKilled = new Set();
    this.startingForeground = new Map();
    this.operations = new Map();
    this.calls = new Map();
    this.completedCalls = new Map();
    /** Worktree-relative path -> latest committed write receipt for `/diagnostics`. */
    this.lastWrites = new Map();
    this.writesByCallId = new Map();
    this.writeSeq = 0;
    this.saves = Promise.resolve();
    this.fileBufferStats = { hits: 0, misses: 0, applies: 0, sentBytes: 0 };
    this.connection.listeners?.add((frame) => {
      if (frame.method === "connected") {
        this.scheduleCancellations();
        this.scheduleRemovals();
      }
      if (
        frame.method === "cowboy/keeperLifetimeLost" &&
        frame.params?.incarnation === this.binding.environment?.incarnation &&
        this.connection.sessionId
      ) {
        this.lostKeeperSession = this.connection.sessionId;
        void this.reconcileCancellations().catch(() => {});
      }
    });
  }

  async load() {
    try {
      const stat = await lstat(this.statePath);
      if (!stat.isFile() || stat.size > MAX_STATE || stat.mode & 0o077)
        throw new Error("Invalid tool state");
      const state = JSON.parse(await readFile(this.statePath, "utf8"));
      if (
        state.schema !== 1 ||
        state.binding !== this.state.binding ||
        !state.reads ||
        !state.jobs
      ) {
        throw new Error("Tool state belongs to another execution environment");
      }
      // Earlier generations stored no agents; their absence means none.
      this.state = {
        ...state,
        jobs: pruneFinishedJobs(state.jobs),
        agents: state.agents ?? {},
        mcp: state.mcp ?? {},
      };
    } catch (error) {
      if (error.code !== "ENOENT") throw error;
    }
    await this.cleanupTemporaryStates();
    // Buffered copies outlive the process, within the configured limits.
    await this.fileBufferSweep(await this.fileBufferPolicy()).catch(() => {});
    // Local copies belong to the process that made them.
    await rm(this.localDirectory(), { recursive: true, force: true });
    if (Array.isArray(this.state.pendingHookRemovals) && this.state.pendingHookRemovals.length) {
      await this.queueRemovals(this.state.pendingHookRemovals, 0, { persist: false });
    }
    const orphanedHooks = Object.entries(this.state.jobs)
      .filter(([, job]) => job?.privateHook && !job.cancelRequested)
      .map(([id]) => id);
    if (orphanedHooks.length) {
      await this.save(() => {
        const previous = {};
        for (const id of orphanedHooks) {
          previous[id] = this.state.jobs[id];
          this.state.jobs[id] = { ...this.state.jobs[id], cancelRequested: true };
        }
        return () => {
          for (const [id, job] of Object.entries(previous)) this.state.jobs[id] = job;
        };
      }).catch(() => {});
    }
    await this.resumeStoppedMirrors();
    await this.reconcileCancellations();
  }

  async cleanupTemporaryStates() {
    const directory = dirname(this.statePath);
    const owner = await lstat(directory);
    if (!owner.isDirectory() || owner.mode & 0o077 || owner.uid !== process.getuid()) {
      throw new Error("Invalid private state directory");
    }
    const prefix = basename(this.statePath) + ".";
    for (const entry of await readdir(directory)) {
      if (!entry.startsWith(prefix)) continue;
      const match = /^(\d+)\.([a-f0-9]{8}(?:-[a-f0-9]{4}){3}-[a-f0-9]{12})$/.exec(
        entry.slice(prefix.length),
      );
      if (!match || !Number.isSafeInteger(Number(match[1])) || Number(match[1]) <= 0) continue;
      try {
        process.kill(Number(match[1]), 0);
        continue;
      } catch (error) {
        if (error.code !== "ESRCH") continue;
      }
      const path = posix.join(directory, entry);
      try {
        const stat = await lstat(path);
        if (stat.isFile() && !(stat.mode & 0o077) && stat.uid === owner.uid) await unlink(path);
      } catch (error) {
        if (error.code !== "ENOENT") throw error;
      }
    }
  }

  async save(update) {
    const saved = this.saves.then(async () => {
      const temporary = `${this.statePath}.${process.pid}.${randomUUID()}`;
      let file;
      let rollback;
      try {
        rollback = update?.();
        file = await open(temporary, "wx", 0o600);
        await file.writeFile(JSON.stringify(this.state));
        await file.sync();
        await file.close();
        await rename(temporary, this.statePath);
      } catch (error) {
        rollback?.();
        throw error;
      } finally {
        if (file) {
          await file.close();
          await unlink(temporary).catch((error) => {
            if (error.code !== "ENOENT") throw error;
          });
        }
      }
    });
    this.saves = saved.catch(() => {});
    await saved;
  }

  home() {
    const home = this.connection.info?.userHomeDir;
    if (!home) return undefined;
    const path = fileURLToPath(home);
    return posix.isAbsolute(path) ? posix.resolve(path) : undefined;
  }

  async isDirectory(path) {
    try {
      return (
        (
          await this.connection.call("fs/getMetadata", {
            path: pathToFileURL(path).href,
          })
        ).isDirectory === true
      );
    } catch {
      return false;
    }
  }

  async isSymlink(path) {
    checkedString(path, "file path", 16384);
    try {
      return (
        (
          await this.connection.call("fs/getMetadata", {
            path: pathToFileURL(path).href,
          })
        ).isSymlink === true
      );
    } catch (error) {
      if (missing(error)) return false;
      throw error;
    }
  }

  // Project hook settings as the target project declares them. The target is
  // their source of truth; this is a session-start snapshot.
  async projectHooks() {
    await this.beginning?.catch(() => {});
    const hooks = {};
    const paths = ["settings.json", "settings.local.json"].map((name) =>
      posix.join(this.cwd, ".claude", name),
    );
    const read = readAhead((path) => this.startupBytes(path), paths.length);
    read.prefetch(paths);
    for (const path of paths) {
      // Missing means none. Any other read failure stops the session rather
      // than starting it without the project's guards.
      const bytes = await read(path);
      if (!bytes) continue;
      let settings;
      try {
        settings = JSON.parse(decode(bytes));
      } catch {
        // Native 2.1.287 skips an unparsable settings file and still starts.
        continue;
      }
      if (settings?.disableAllHooks === true) return {};
      for (const [event, groups] of Object.entries(settings?.hooks ?? {})) {
        if (!Array.isArray(groups)) continue;
        hooks[event] = [...(hooks[event] ?? []), ...groups];
      }
    }
    return hooks;
  }

  // Run one hook command beside the project, with the hook's JSON input on
  // stdin. The executor cannot close a piped stdin, so the input travels in a
  // private file that the shell opens as stdin and unlinks before the command.
  async runHook({ command, argv, input, timeoutMs, call, transcript, agentTranscript }) {
    checkedString(command, "hook command", MAX_OUTPUT);
    const home = this.home();
    if (!home || !this.shell) throw new Error("Target hook shell unavailable");
    const directory = posix.join(home, ".cache", "cowboy", "hook-input");
    const file = posix.join(directory, randomUUID() + ".json");
    // A private target copy of the runtime transcript for this hook run.
    const copy = transcript ? posix.join(directory, randomUUID() + ".jsonl") : undefined;
    // A SubagentStop hook also reads the subagent's own transcript.
    const agentCopy = agentTranscript ? posix.join(directory, randomUUID() + ".jsonl") : undefined;
    // Known before submission: a lost start reply can still be cancelled.
    const id = randomUUID();
    let started = false;
    let settled = false;
    // Small input travels in the start request itself and reaches the hook
    // through a pipe, as natively: a file costs a write and a removal, two
    // more round trips to a distant target for every hook.
    let inline = false;
    // Both files are removed on every exit path, including a cancelled or
    // failed start; the shell's own unlink is only the normal path.
    try {
      // R4-F3: Register hook call ownership and verify live status before every
      // target preparation step and before process submission so `/agent-stop`
      // or `/cancel` can never allow a stopped agent's hook to mutate the target.
      if (call?.id) this.callEntry(call.id, call.owner);
      this.live(call);
      await this.privateDirectory(directory);
      this.live(call);
      if (copy) {
        await this.hookTranscript(transcript, copy, call);
        this.live(call);
        input = JSON.stringify({ ...JSON.parse(input), transcript_path: copy });
      }
      if (agentCopy) {
        await this.hookTranscript(agentTranscript, agentCopy, call);
        this.live(call);
        input = JSON.stringify({
          ...JSON.parse(input),
          agent_transcript_path: agentCopy,
        });
      }
      const bytes = Buffer.from(input);
      inline = bytes.length <= HOOK_INLINE_INPUT;
      if (!inline) {
        await this.hookInputFile(file, bytes, call);
        this.live(call);
      }
      // Shell form runs through the shell; exec form runs its argv directly
      // (resolved on PATH), with the project placeholder as a plain string.
      const ownedHookFiles = [inline ? undefined : file, copy, agentCopy].filter(Boolean);
      this.live(call);
      started = true;
      await this.startForeground(
        hookCommand(this.shell, {
          command,
          argv,
          cwd: this.cwd,
          inline,
          input,
          file,
        }),
        call,
        { CLAUDE_PROJECT_DIR: this.cwd, CLAUDE_ENV_FILE: this.envFile() },
        id,
        { privateHook: true, ...(ownedHookFiles.length ? { hookFiles: ownedHookFiles } : {}) },
      );
      const streams = { stdout: [], stderr: [] };
      const limits = { stdout: 0, stderr: 0 };
      const overflowed = { stdout: false, stderr: false };
      const append = (stream, bytes) => {
        if (!bytes.length || overflowed[stream]) return;
        const room = MAX_FILE - limits[stream];
        if (bytes.length > room) {
          if (room > 0) streams[stream].push(bytes.subarray(0, room));
          limits[stream] = MAX_FILE;
          overflowed[stream] = true;
          return;
        }
        limits[stream] += bytes.length;
        streams[stream].push(bytes);
      };
      let afterSeq = null;
      let result;
      let quiet = 0;
      const deadline = Date.now() + timeoutMs;
      do {
        const read = (waitMs) =>
          this.connection.call("process/read", {
            processId: id,
            afterSeq,
            maxBytes: 65536,
            waitMs,
          });
        const remaining = deadline - Date.now();
        result =
          quiet >= QUIET_READS && this.connection.listeners && remaining > 1000
            ? await this.notifiedRead(id, Math.min(QUIET_WAIT_MS, remaining), () => read(0))
            : await read(Math.max(1, Math.min(1000, remaining)));
        quiet = result.chunks.length ? 0 : quiet + 1;
        for (const chunk of result.chunks) {
          afterSeq = chunk.seq;
          const stream = chunk.stream;
          if (stream !== "stdout" && stream !== "stderr") continue;
          append(stream, Buffer.from(chunk.chunk, "base64"));
        }
        // A closed process can hold more output than one read returns.
      } while (result.closed ? result.chunks.length > 0 : Date.now() < deadline);
      if (!result.closed) {
        settled = true;
        await this.attachHookFilesForCancellation(id, [inline ? undefined : file, copy, agentCopy]);
        await this.cancelTasks([id]);
        return { timedOut: true };
      }
      settled = true;
      const retiredFiles = [inline ? undefined : file, copy, agentCopy].filter(Boolean);
      if (this.state.jobs[id]) {
        await this.save(() => {
          const previous = this.state.jobs[id];
          const previousRemovals = this.state.pendingHookRemovals;
          delete this.state.jobs[id];
          if (retiredFiles.length) {
            this.state.pendingHookRemovals = [
              ...new Set([...(previousRemovals ?? []), ...retiredFiles]),
            ].slice(-MAX_PERSISTED_HOOK_REMOVALS);
          }
          return () => {
            if (previous !== undefined) this.state.jobs[id] = previous;
            if (previousRemovals === undefined) delete this.state.pendingHookRemovals;
            else this.state.pendingHookRemovals = previousRemovals;
          };
        });
      }
      if (retiredFiles.length) {
        await this.queueRemovals(retiredFiles, undefined, { persist: false }).catch(() => {});
      }
      return {
        exitCode: result.exitCode,
        stdout: Buffer.concat(streams.stdout).toString("utf8"),
        stderr: Buffer.concat(streams.stderr).toString("utf8"),
      };
    } finally {
      const hookFiles = [inline ? undefined : file, copy, agentCopy].filter(Boolean);
      // Lost output observation: bind temporary files to the live job record
      // before cancelling so cleanup waits until closure is confirmed.
      if (started && !settled) {
        await this.attachHookFilesForCancellation(id, hookFiles).catch(() => {});
        await this.cancelTasks([id]).catch(() => {});
      }
      this.foreground.delete(id);
      // Queue immediately only when no unclosed hook job still owns these files
      // (e.g., failed before process/start persisted a job record).
      if (!settled && !this.state.jobs[id]) {
        await this.queueRemovals(hookFiles).catch(() => {});
      }
      // R5-M7: Delete the call entry LAST after async cleanup finishes so a
      // `/cancel` arriving during cleanup hits the live entry and never leaks.
      if (call?.id) this.calls.delete(call.id);
    }
  }

  // The execution wire admits at most 7 MiB per invocation, including Base64
  // and JSON. An allowed 8 MiB transcript therefore needs bounded writes even
  // for its first snapshot, or on a target without Python.
  async hookInputFile(path, bytes, call) {
    const chunkSize = 3 * 1024 * 1024;
    const write = (path, bytes) =>
      this.connection.call("fs/writeFile", {
        path: pathToFileURL(path).href,
        dataBase64: bytes.toString("base64"),
      });
    if (bytes.length <= chunkSize) return await write(path, bytes);
    const temporary = path + ".transfer-" + randomUUID();
    const parts = [];
    try {
      for (let offset = 0; offset < bytes.length; offset += chunkSize) {
        const part = temporary + "." + parts.length;
        parts.push(part);
        await write(part, bytes.subarray(offset, offset + chunkSize));
      }
      const result = await this.command(
        [
          this.shell,
          "-c",
          'umask 077; target=$1; temporary=$2; shift 2; set -C; cat -- "$@" > "$temporary" && mv -f -- "$temporary" "$target"',
          this.shell,
          path,
          temporary,
          ...parts,
        ],
        10000,
        call,
        { cancelOnError: true },
      );
      if (result.exitCode !== 0) {
        throw new Error("Target hook transcript transfer failed");
      }
    } finally {
      for (const part of [...parts, temporary]) {
        await this.connection
          .call("fs/remove", {
            path: pathToFileURL(part).href,
            force: true,
          })
          .catch(() => {});
      }
    }
  }

  // Every hook sends only what native appended since the last hook that
  // read the same transcript: a target cache holds the previous copy, and
  // its length and digest are saved with this runtime's state, so a
  // restarted runtime continues from it too. The cache is verified before
  // use; a miss sends the whole transcript once and starts a new base.
  async hookTranscript(source, copy, call) {
    const { bytes: transcript, key } = Buffer.isBuffer(source)
      ? { bytes: source, key: "main" }
      : source;
    await this.ordered("hook-transcript", async () => {
      const cache = posix.join(
        posix.dirname(copy),
        `transcript-${this.state.binding}-${key}.cache`,
      );
      const delta = copy + ".delta";
      // Files a preparation may have left that its own command did not
      // remove: only an interrupted one, whose files the caller removes.
      let uncertain = false;
      try {
        for (;;) {
          const previous = this.state.hookTranscripts?.[key];
          const kind = this.hookDigestKind ?? "sha256";
          const digestOf = (bytes) => (kind === "cksum" ? cksumDigest(bytes) : hash(bytes));
          const append =
            previous?.kind === kind &&
            transcript.length >= previous.length &&
            digestOf(transcript.subarray(0, previous.length)) === previous.digest;
          const digest = digestOf(transcript);
          // One target command writes a small delta itself, prepares the
          // snapshot and removes its own files, and its end lines settle it
          // in one read. A delta in a file and its two removals were three
          // more round trips to a distant target for every hook.
          const prepare = async (bytes, base) => {
            uncertain = true;
            const snapshot = [
              ...(this.fileHelper && kind === "sha256"
                ? [this.fileHelper, "snapshot", "--"]
                : [this.shell, "-c", SHELL_SNAPSHOT, this.shell]),
              cache,
              delta,
              copy,
              base,
              digest,
            ];
            let inline = hookInlineText(bytes, this.hookInlineLimit);
            let script = hookSnapshotScript(snapshot, delta, copy, inline);
            // Linux bounds the whole script argument, quoted paths included.
            if (inline !== undefined && Buffer.byteLength(script) > HOOK_SCRIPT_LIMIT) {
              inline = undefined;
              script = hookSnapshotScript(snapshot, delta, copy, inline);
            }
            // Piggyback fresh, non-in-flight finished hook temp files onto the
            // snapshot command without disturbing backed-off retries or staging
            // cleanup. Stale entries are retired only on an explicit body ack.
            const protectedPaths = new Set([cache, delta, copy, copy + ".cache"]);
            const stale = [];
            const staleAck = randomUUID().replaceAll("-", "");
            for (const [candidate, entry] of this.pendingRemovals?.entries() ?? []) {
              if (
                stale.length >= MAX_PIGGYBACK_REMOVALS ||
                protectedPaths.has(candidate) ||
                entry.inFlight ||
                entry.attempts > 0
              ) {
                continue;
              }
              const trial = hookSnapshotScript(
                snapshot,
                delta,
                copy,
                inline,
                [...stale, candidate],
                staleAck,
              );
              if (Buffer.byteLength(trial) <= HOOK_SCRIPT_LIMIT) {
                stale.push(candidate);
                script = trial;
              }
            }
            for (const path of stale) {
              const entry = this.pendingRemovals?.get(path);
              if (entry) entry.inFlight = true;
            }
            let staleRemoved = false;
            try {
              if (inline === undefined) await this.hookInputFile(delta, bytes, call);
              const end = randomUUID().replaceAll("-", "");
              const result = await this.command(
                endedCommand(this.shell, script, end),
                10000,
                call,
                {
                  cancelOnError: true,
                  end,
                },
              );
              // Every exit the snapshot defines ran the command's own removal,
              // unless that removal failed (its status plus 100).
              const removalFailed = [100, 103, 175].includes(result.exitCode);
              const exitCode = removalFailed ? result.exitCode - 100 : result.exitCode;
              uncertain = ![0, 3, 75].includes(exitCode);
              if (
                !uncertain &&
                stale.length &&
                typeof result.output === "string" &&
                result.output.includes(`COWBOY_STALE_OK:${staleAck}`)
              ) {
                staleRemoved = true;
                for (const path of stale) this.pendingRemovals?.delete(path);
                await this.mutatePendingRemovals({ remove: stale }).catch(() => {});
                this.scheduleRemovals();
              }
              if (removalFailed) {
                for (const path of [delta, copy + ".cache"]) await this.removeTarget(path);
              }
              return { ...result, exitCode };
            } finally {
              if (!staleRemoved && stale.length) {
                const now = Date.now();
                for (const path of stale) {
                  const entry = this.pendingRemovals?.get(path);
                  if (entry) {
                    entry.inFlight = false;
                    // Hand off unconfirmed piggybacks to per-path fs/remove
                    // with backoff so future snapshots do not bypass backoff.
                    entry.attempts = Math.max(entry.attempts, 1);
                    entry.nextAt = now;
                  }
                }
                this.scheduleRemovals();
              }
            }
          };
          let result = await prepare(
            append ? transcript.subarray(previous.length) : transcript,
            append ? previous.digest : "",
          );
          // No SHA-256 tool on the target and nothing was written: the
          // same snapshot verifies with POSIX cksum instead.
          if (result.exitCode === 3 && kind === "sha256" && !this.fileHelper) {
            this.hookDigestKind = "cksum";
            continue;
          }
          // Explicit cache miss, before snapshot creation or hook execution.
          // A transport error is never grounds to retry any process start.
          if (append && result.exitCode === 75) {
            result = await prepare(transcript, "");
          }
          if (result.exitCode !== 0) {
            throw new Error("Target hook transcript preparation failed");
          }
          await this.saveHookTranscript(key, {
            kind,
            length: transcript.length,
            digest,
            used: Date.now(),
          });
          return;
        }
      } finally {
        for (const path of uncertain ? [delta, copy + ".cache"] : []) {
          await this.connection
            .call("fs/remove", {
              path: pathToFileURL(path).href,
              force: true,
            })
            .catch(() => {});
        }
      }
    });
  }

  async saveHookTranscript(key, base) {
    let evicted = [];
    await this.save(() => {
      const previous = this.state.hookTranscripts;
      const next = { ...(previous ?? {}), [key]: base };
      const keys = Object.keys(next).sort((a, b) => next[b].used - next[a].used);
      evicted = keys.slice(HOOK_TRANSCRIPT_CACHES);
      for (const old of evicted) delete next[old];
      this.state.hookTranscripts = next;
      return () => (this.state.hookTranscripts = previous);
    });
    const home = this.home();
    if (!home) return;
    for (const old of evicted) {
      await this.removeTarget(
        posix.join(
          home,
          ".cache",
          "cowboy",
          "hook-input",
          `transcript-${this.state.binding}-${old}.cache`,
        ),
      );
    }
  }

  // The target counterpart of native's per-session CLAUDE_ENV_FILE.
  envFile() {
    return posix.join(
      this.home() ?? "/",
      ".cache",
      "cowboy",
      "hook-input",
      `env-${this.state.binding.slice(0, 24)}.sh`,
    );
  }

  // Hook inputs and transcript copies hold session content. Their directory
  // is the user's own 0700 directory (not a link) before anything is written.
  async privateDirectory(directory) {
    this.privateDirectories ??= new Map();
    if (!this.privateDirectories.has(directory)) {
      const created = this.command([
        this.shell,
        "-c",
        'umask 077 && mkdir -p -- "$1" && test -d "$1" && test ! -L "$1" && test -O "$1" && chmod 700 -- "$1"',
        this.shell,
        directory,
      ]).then((result) => {
        if (result.exitCode !== 0) {
          throw new Error("Target hook directory is not private");
        }
      });
      this.privateDirectories.set(directory, created);
      created.catch(() => this.privateDirectories.delete(directory));
    }
    await this.privateDirectories.get(directory);
  }

  // Native 2.1.287's PDF Read, with poppler run on the target as native runs
  // it where the session is: a whole PDF of at most 10 pages (by `pdfinfo`)
  // becomes a document, and `pages` renders JPEG images with `pdftoppm -jpeg
  // -r 100`. Undefined for a file that does not exist, which reads as usual.
  async readPdf(path, pages, call) {
    let range = pages === undefined ? undefined : pdfPages(pages);
    let metadata;
    try {
      metadata = await this.connection.call("fs/getMetadata", {
        path: pathToFileURL(path).href,
      });
    } catch (error) {
      if (missing(error)) return undefined;
      throw error;
    }
    const size = metadata.size;
    let totalPages;
    if (range === undefined) {
      const info = await this.command(
        [
          this.shell,
          "-c",
          'command -v pdfinfo >/dev/null 2>&1 || exit 127; exec pdfinfo "$1"',
          this.shell,
          path,
        ],
        10000,
        call,
      ).catch(() => undefined);
      this.live(call);
      const count =
        info?.exitCode === 0 ? Number(/^Pages:\s+(\d+)/m.exec(info.output)?.[1] ?? NaN) : NaN;
      if (count > PDF_WHOLE_PAGES) {
        // Native 2.1.347+ renders the first PDF_WHOLE_PAGES pages instead of failing.
        range = { firstPage: 1, lastPage: PDF_WHOLE_PAGES };
        totalPages = count;
      }
    }
    if (range === undefined) {
      if (size === 0) throw new Error(`PDF file is empty: ${path}`);
      if (size > PDF_WHOLE_BYTES) {
        throw new Error("PDF file exceeds maximum allowed size of 20MB.");
      }
      // A whole PDF crosses the execution connection and the Mods bridge in
      // one message; above this, native's own wording for a PDF too large
      // to return from another machine applies.
      if (size > PDF_REMOTE_BYTES) {
        throw new Error(
          `This PDF (${fileSize(
            size,
          )}) is larger than can be returned whole from this machine to the calling session (at most ${fileSize(
            PDF_REMOTE_BYTES,
          )}). Use the pages parameter with at most ${PDF_PAGES} pages per call (for example pages: 1-3, which come back as images), or read the file where the session runs.`,
        );
      }
      const result = await this.connection.call("fs/readFile", {
        path: pathToFileURL(path).href,
      });
      const bytes = Buffer.from(result.dataBase64, "base64");
      if (!bytes.subarray(0, 5).toString("latin1").startsWith("%PDF-")) {
        throw new Error(`File is not a valid PDF (missing %PDF- header): ${path}`);
      }
      return text(`PDF file read: ${path}`, {
        type: "pdf",
        file: {
          filePath: path,
          base64: bytes.toString("base64"),
          originalSize: bytes.length,
        },
      });
    }
    if (!metadata.isFile) {
      throw new Error(`Path is not a regular file: ${path}`);
    }
    if (size === 0) throw new Error(`PDF file is empty: ${path}`);
    if (size > PDF_RENDER_BYTES) {
      throw new Error("PDF file exceeds maximum allowed size for text extraction (100MB).");
    }
    const parent = posix.join(this.home() ?? "/", ".cache", "cowboy", "pdf");
    await this.privateDirectory(parent);
    const directory = posix.join(parent, `pdf-${randomUUID()}`);
    try {
      const rendered = await this.command(
        [
          this.shell,
          "-c",
          'command -v pdftoppm >/dev/null 2>&1 || exit 127; mkdir -- "$1" || exit 126; shift; exec pdftoppm "$@"',
          this.shell,
          directory,
          "-jpeg",
          "-r",
          "100",
          "-f",
          String(range.firstPage),
          ...(range.lastPage === Infinity ? [] : ["-l", String(range.lastPage)]),
          path,
          posix.join(directory, "page"),
        ],
        120000,
        call,
      );
      if (rendered.exitCode === 127) {
        throw new Error(
          "pdftoppm is not installed. Install poppler-utils (e.g. `brew install poppler` or `apt-get install poppler-utils`) to enable PDF page rendering.",
        );
      }
      if (rendered.exitCode !== 0) {
        throw new Error(pdftoppmFailure(rendered.output, range));
      }
      const listing = await this.connection.call("fs/readDirectory", {
        path: pathToFileURL(directory).href,
      });
      const names = (listing.entries ?? [])
        .map((entry) => entry.fileName)
        .filter((name) => name?.endsWith(".jpg"))
        .sort();
      if (!names.length) {
        throw new Error("pdftoppm produced no output pages. The PDF may be invalid.");
      }
      // The pages cross the execution connection one by one and the Mods
      // bridge together. Native recompresses a page above 500 KB; here a
      // page or total too large for one message asks for fewer pages.
      const images = [];
      let total = 0;
      for (const name of names) {
        this.live(call);
        const page = pathToFileURL(posix.join(directory, name)).href;
        const { size: bytes } = await this.connection.call("fs/getMetadata", {
          path: page,
        });
        total += bytes;
        if (total > PDF_PAGES_BYTES) {
          throw new Error(
            `The rendered pages of ${path} are too large to return from this machine in one call (at most ${fileSize(
              PDF_PAGES_BYTES,
            )} of page images). Use the pages parameter with fewer pages.`,
          );
        }
        const image = await this.connection.call("fs/readFile", { path: page });
        images.push({ base64: image.dataBase64, mediaType: "image/jpeg" });
      }
      const nextEnd =
        totalPages !== undefined ? Math.min(totalPages, names.length + PDF_WHOLE_PAGES) : undefined;
      const summary =
        totalPages !== undefined
          ? `PDF pages extracted: ${names.length} page(s) from ${path} (${fileSize(size)}). This PDF has ${totalPages} pages. These are pages 1-${names.length}. Use the pages parameter to read other pages (e.g., pages: "${names.length + 1}-${nextEnd}").`
          : `PDF pages extracted: ${names.length} page(s) from ${path}`;
      return text(summary, {
        type: "parts",
        file: {
          filePath: path,
          originalSize: size,
          outputDir: directory,
          count: names.length,
        },
        firstPage: range.firstPage,
        ...(totalPages !== undefined ? { totalPages } : {}),
        pages: images,
      });
    } finally {
      await this.connection
        .call("fs/remove", {
          path: pathToFileURL(directory).href,
          recursive: true,
          force: true,
        })
        .catch(() => {});
    }
  }

  // Native reads images itself: it checks them, resizes and recompresses
  // them for the model and describes the change. The target bytes are put in
  // a private runtime file that native's own Read then reads (the context
  // Mod calls it); native's image result carries no path.
  async readImage(path) {
    const metadata = await this.connection
      .call("fs/getMetadata", {
        path: pathToFileURL(path).href,
      })
      .catch((error) => {
        throw missing(error) ? this.missingFile() : error;
      });
    if (!metadata.isFile) {
      throw new Error(`EISDIR: illegal operation on a directory, read`);
    }
    if (metadata.size > IMAGE_MAX_BYTES) {
      throw new Error(
        `Image file exceeds the ${fileSize(
          IMAGE_MAX_BYTES,
        )} this machine returns to the calling session: ${path}`,
      );
    }
    const bytes = await this.largeBytes(path, metadata.size);
    await this.rememberRead(path, hash(bytes));
    return await this.localRead(bytes, posix.extname(path).toLowerCase(), path);
  }

  // A file of any size up to the image limit, in parts below the execution
  // connection's message limit.
  async largeBytes(path, size) {
    if (size <= MAX_FILE) return await this.bytes(path);
    const parent = posix.join(this.home() ?? "/", ".cache", "cowboy", "parts");
    await this.privateDirectory(parent);
    const directory = posix.join(parent, `parts-${randomUUID()}`);
    try {
      const split = await this.command(
        [
          this.shell,
          "-c",
          'mkdir -- "$1" && exec split -b 4194304 -- "$2" "$1/part-"',
          this.shell,
          directory,
          path,
        ],
        60000,
      );
      if (split.exitCode !== 0) {
        throw new Error("Target file could not be read");
      }
      const listing = await this.connection.call("fs/readDirectory", {
        path: pathToFileURL(directory).href,
      });
      const parts = [];
      for (const name of (listing.entries ?? []).map((entry) => entry.fileName).sort()) {
        const part = await this.connection.call("fs/readFile", {
          path: pathToFileURL(posix.join(directory, name)).href,
        });
        parts.push(Buffer.from(part.dataBase64, "base64"));
      }
      return Buffer.concat(parts);
    } finally {
      await this.connection
        .call("fs/remove", {
          path: pathToFileURL(directory).href,
          recursive: true,
          force: true,
        })
        .catch(() => {});
    }
  }

  localDirectory() {
    return join(dirname(this.statePath), "local-reads");
  }

  // The worker's descriptor names the Machine's projected policy file.
  useFileBuffers(path) {
    this.fileBufferPolicyPath =
      typeof path === "string" && posix.isAbsolute(path) ? path : undefined;
    this.fileBufferPolicyRead = undefined;
  }

  // Re-read only when the projection file changed. A named file that is
  // missing or invalid disables buffers rather than guessing settings.
  async fileBufferPolicy() {
    const path = this.fileBufferPolicyPath;
    if (!path) return FILE_BUFFER_DEFAULTS;
    let stat;
    try {
      stat = await lstat(path);
    } catch {
      return FILE_BUFFERS_DISABLED;
    }
    const stamp = `${stat.ino}:${stat.size}:${stat.mtimeMs}`;
    if (this.fileBufferPolicyRead?.stamp === stamp) {
      return this.fileBufferPolicyRead.policy;
    }
    let policy = FILE_BUFFERS_DISABLED;
    try {
      if (stat.isFile() && stat.size <= 65536 && stat.uid === process.getuid()) {
        const value = JSON.parse(await readFile(path, "utf8"));
        if (validFileBufferPolicy(value)) {
          policy = Object.freeze({
            ...value,
            matches: fileBufferMatcher(value.excluded),
          });
        }
      }
    } catch {
      // Disabled, as below.
    }
    this.fileBufferPolicyRead = { stamp, policy };
    return policy;
  }

  // Buffers serve writes, so a read-only session keeps none; a target
  // without Cowboy's helper, or with one too old to apply, keeps none either.
  async fileBuffersFor(path) {
    if (this.readOnly || !this.fileHelper || this.fileBufferUnsupported) {
      return undefined;
    }
    const policy = await this.fileBufferPolicy();
    if (!policy.enabled) {
      // Copies kept before buffers were switched off go now.
      if (Date.now() - (this.fileBufferSweptAt ?? 0) >= BUFFER_SWEEP_INTERVAL) {
        await this.fileBufferSweep(policy).catch(() => {});
      }
      return undefined;
    }
    const matches = policy.matches ?? fileBufferMatcher(policy.excluded);
    return matches(path) ? undefined : policy;
  }

  fileBufferDirectory() {
    return join(dirname(this.statePath), "file-buffers");
  }

  // A buffered copy is used only if it still hashes to its name.
  async fileBufferGet(digest) {
    if (!BUFFER_NAME.test(digest)) return undefined;
    const file = join(this.fileBufferDirectory(), digest);
    try {
      const bytes = await readFile(file);
      if (hash(bytes) !== digest) {
        await rm(file, { force: true });
        return undefined;
      }
      const now = new Date();
      await utimes(file, now, now).catch(() => {});
      this.fileBufferStats.hits++;
      return bytes;
    } catch (error) {
      if (error.code !== "ENOENT") throw error;
      this.fileBufferStats.misses++;
      return undefined;
    }
  }

  async fileBufferPut(bytes, policy) {
    if (!policy || bytes.length > policy.max_file_size || bytes.length > policy.cache_max_bytes)
      return;
    const directory = this.fileBufferDirectory();
    const digest = hash(bytes);
    const file = join(directory, digest);
    try {
      await mkdir(directory, { recursive: true, mode: 0o700 });
      const owner = await lstat(directory);
      if (!owner.isDirectory() || owner.mode & 0o077 || owner.uid !== process.getuid()) return;
      const now = new Date();
      try {
        // Content-addressed: an existing copy only needs its use recorded.
        await utimes(file, now, now);
      } catch (error) {
        if (error.code !== "ENOENT") throw error;
        const temporary = `${file}.${process.pid}.${randomUUID()}`;
        try {
          await writeFile(temporary, bytes, { mode: 0o600, flag: "wx" });
          await rename(temporary, file);
        } finally {
          await rm(temporary, { force: true });
        }
      }
      if (Date.now() - (this.fileBufferSweptAt ?? 0) >= BUFFER_SWEEP_INTERVAL) {
        await this.fileBufferSweep(policy);
      }
    } catch {
      // A copy that cannot be kept only costs a later whole-file read.
    }
  }

  // Least recently used copies go first once the session's budget is
  // exceeded; any copy unused for the configured age goes regardless, as do
  // temporary files whose writer has exited.
  async fileBufferSweep(policy) {
    this.fileBufferSweptAt = Date.now();
    const directory = this.fileBufferDirectory();
    let names;
    try {
      names = await readdir(directory);
    } catch (error) {
      if (error.code === "ENOENT") return;
      throw error;
    }
    const cutoff = Date.now() - policy.cache_max_age_seconds * 1000;
    const kept = [];
    for (const name of names) {
      const file = join(directory, name);
      let stat;
      try {
        stat = await lstat(file);
      } catch {
        continue;
      }
      const temporary = BUFFER_TEMPORARY.exec(name);
      if (temporary) {
        let alive = Number(temporary[1]) === process.pid;
        if (!alive) {
          try {
            process.kill(Number(temporary[1]), 0);
            alive = true;
          } catch (error) {
            alive = error.code !== "ESRCH";
          }
        }
        if (!alive && stat.isFile()) await rm(file, { force: true });
        continue;
      }
      if (!BUFFER_NAME.test(name) || !stat.isFile()) continue;
      if (!policy.enabled || stat.mtimeMs < cutoff) {
        await rm(file, { force: true });
        continue;
      }
      kept.push({ file, size: stat.size, used: stat.mtimeMs });
    }
    kept.sort((a, b) => b.used - a.used);
    let total = 0;
    for (const entry of kept) {
      total += entry.size;
      if (total > policy.cache_max_bytes) await rm(entry.file, { force: true });
    }
  }

  // Compare-and-swap on the target: the helper publishes `written` only if
  // the file still hashes to `base`, and reports what the file then holds.
  // Undefined when the outcome is unknown.
  async fileBufferApply(path, base, written, policy, call) {
    let payload;
    let consumed = false;
    const request = JSON.stringify({
      schema: 1,
      path,
      base: base ? hash(base) : "absent",
      expect: hash(written),
      splices: bufferSplice(base ?? Buffer.alloc(0), written),
      staleTempSeconds: policy.target_temp_max_age_seconds,
      ...(this.home() ? { payloadDirectory: this.fileBufferPayloadDirectory() } : {}),
    });
    try {
      let args;
      if (Buffer.byteLength(request) <= INLINE_APPLY) {
        args = ["apply", "--request", Buffer.from(request).toString("base64")];
      } else {
        const directory = this.fileBufferPayloadDirectory();
        if (!directory) return undefined;
        await this.privateDirectory(directory);
        payload = posix.join(directory, `payload-${randomUUID().replaceAll("-", "")}.json`);
        this.live(call);
        await this.connection.call("fs/writeFile", {
          path: pathToFileURL(payload).href,
          dataBase64: Buffer.from(request).toString("base64"),
        });
        args = ["apply", "--request-file", payload];
      }
      this.live(call);
      // End lines complete the result in the read that returns the output,
      // without one more read to observe the exit.
      const end = randomUUID().replaceAll("-", "");
      const result = await this.command(
        endedUtility([this.fileHelper, ...args], end),
        APPLY_TIMEOUT,
        call,
        { end, stdoutEnd: true },
      );
      if (result.exitCode !== 0 || result.output_limit) {
        // A helper without `apply` refuses the subcommand before acting.
        if (result.exitCode === 2) this.fileBufferUnsupported = true;
        return undefined;
      }
      const outcome = JSON.parse(result.output);
      if (
        outcome?.schema !== 1 ||
        !["applied", "conflict", "error"].includes(outcome.status) ||
        (outcome.status !== "error" &&
          outcome.sha256 !== "absent" &&
          !BUFFER_NAME.test(outcome.sha256))
      )
        return undefined;
      // The helper deletes a request file as it reads it.
      consumed = true;
      this.fileBufferStats.applies++;
      this.fileBufferStats.sentBytes += Buffer.byteLength(request);
      return outcome;
    } catch (error) {
      if (call?.id && this.calls.get(call.id)?.cancelled) throw error;
      return undefined;
    } finally {
      if (payload && !consumed) {
        // Never read by the helper, or not known to have been.
        await this.connection
          .call("fs/remove", {
            path: pathToFileURL(payload).href,
            force: true,
          })
          .catch(() => {});
      }
    }
  }

  fileBufferPayloadDirectory() {
    const home = this.home();
    return home ? posix.join(home, ".cache", "cowboy", "file-buffers") : undefined;
  }

  async localRead(bytes, extension, target) {
    const directory = this.localDirectory();
    await mkdir(directory, { recursive: true, mode: 0o700 });
    const file = join(directory, `${randomUUID()}${extension}`);
    await writeFile(file, bytes, { mode: 0o600, flag: "wx" });
    return {
      content: [{ type: "text", text: "Read by native Read" }],
      isError: false,
      native: { type: "local_read" },
      localRead: file,
      localTarget: target,
    };
  }

  // Native's Read of a local copy has finished with it.
  async releaseLocal(file) {
    if (dirname(file) !== this.localDirectory()) return;
    await rm(file, { force: true });
  }

  // Native's Read of a file that does not exist ("Did you mean" suggestions
  // aside).
  missingFile() {
    return new Error(
      `File does not exist. Note: your current working directory is ${
        this.state.shellCwd ?? this.cwd
      }.`,
    );
  }

  // Target-side symlink resolution; missing trailing components are kept.
  // Older targets without Cowboy's helper retain the conservative ask path.
  async realpath(path) {
    checkedString(path, "file path", 16384);
    if (!this.fileHelper) return null;
    const result = await this.command([this.fileHelper, "realpath", "--", path]);
    return result.exitCode === 0 && result.output.startsWith("/") && !result.output_limit
      ? result.output
      : null;
  }

  path(value) {
    checkedString(value, "file path", 16384);
    if (value === "~" || value.startsWith("~/")) {
      const home = this.connection.info?.userHomeDir;
      if (!home) throw new Error("Target home is unavailable");
      const path = fileURLToPath(home);
      if (!posix.isAbsolute(path)) throw new Error("Invalid target home");
      return posix.resolve(path, value.slice(2));
    }
    if (!value || value.startsWith("~")) {
      throw new Error("Use a relative or absolute target path");
    }
    return posix.resolve(this.cwd, value);
  }

  remember(path, digest) {
    delete this.state.reads[path];
    this.state.reads[path] = digest;
    // Expiration revokes edit authority: an evicted file must be read again.
    // Only hashes are persisted; no mirrored source or target file is deleted.
    while (Buffer.byteLength(JSON.stringify(this.state.reads)) > MAX_READ_STATE) {
      delete this.state.reads[Object.keys(this.state.reads)[0]];
    }
  }

  async rememberRead(path, digest) {
    await this.save(() => {
      const previous = this.state.reads[path];
      this.remember(path, digest);
      // Roll back before the next queued save can serialize this stamp.
      return () => {
        if (previous === undefined) delete this.state.reads[path];
        else this.state.reads[path] = previous;
      };
    });
  }

  async rangeRead(path, args, call) {
    const offset = bounded(args.offset, 1, 1, 10000000, "offset");
    const limit = bounded(args.limit, 2000, 1, 10000, "limit");
    const result = await this.command(
      [this.fileHelper, "read-range", "--", path, String(offset), String(limit)],
      10000,
      call,
    );
    if (result.exitCode !== 0 || result.output_limit) {
      throw new Error("Target range read failed; read it again.");
    }
    const data = JSON.parse(result.output);
    if (data.fallback === true) return null;
    if (data.error) throw new Error(data.error);
    // Older helpers decode UTF-16 as UTF-8. Without an explicit encoding
    // observation use the bounded full-file path, including on retained hosts.
    if (data.textEncoding === undefined) return null;
    if (
      data.schema !== 1 ||
      data.textEncoding !== "utf8" ||
      !/^[a-f0-9]{64}$/.test(data.sha256) ||
      !Number.isSafeInteger(data.size) ||
      data.size < 0 ||
      data.size > MAX_FILE ||
      !Number.isSafeInteger(data.totalLines) ||
      data.totalLines < 1 ||
      data.totalLines > MAX_FILE + 1 ||
      data.startLine !== offset ||
      !Number.isSafeInteger(data.numLines) ||
      data.numLines < 0 ||
      data.numLines !== Math.max(0, Math.min(limit, data.totalLines - offset + 1)) ||
      typeof data.dataBase64 !== "string" ||
      data.dataBase64.length > 44000
    )
      throw new Error("Invalid target range read");
    const bytes = Buffer.from(data.dataBase64, "base64");
    if (bytes.toString("base64") !== data.dataBase64) {
      throw new Error("Invalid target range encoding");
    }
    // Shown as a whole-file Read is: a BOM only at the file's start, and a
    // CR only where an LF follows (the range ends before its last LF, if the
    // file goes on).
    const continues = offset + data.numLines - 1 < data.totalLines;
    const content = new TextDecoder("utf-8", { ignoreBOM: offset > 1 })
      .decode(bytes)
      .replace(continues ? /\r(?=\n|$)/g : /\r(?=\n)/g, "");
    const lines = data.numLines === 0 ? [] : content.split("\n");
    if (lines.length !== data.numLines) {
      throw new Error("Invalid target range lines");
    }
    const rendered = lines.map((line, index) => `${offset + index}\t${line}`).join("\n");
    if (Buffer.byteLength(rendered) > MAX_OUTPUT) {
      throw new Error(
        "Selected lines exceed output limit; request a smaller range" +
          (args.allow_large === true ? "." + ALLOW_LARGE_UNAVAILABLE : ""),
      );
    }
    await this.rememberRead(path, data.sha256);
    return text(rendered, {
      type: "text",
      file: {
        filePath: args.file_path,
        content,
        numLines: lines.length,
        startLine: offset,
        totalLines: data.totalLines,
      },
    });
  }

  async bytes(path, optional = false, knownMetadata) {
    try {
      const metadata =
        knownMetadata ??
        (await this.connection.call("fs/getMetadata", {
          path: pathToFileURL(path).href,
        }));
      if (!metadata.isFile || metadata.size > MAX_FILE) {
        throw new Error("Read requires a file of at most 4 MiB");
      }
      const result = await this.connection.call("fs/readFile", {
        path: pathToFileURL(path).href,
      });
      const bytes = Buffer.from(result.dataBase64, "base64");
      if (bytes.length > MAX_FILE) throw new Error("File exceeds 4 MiB");
      return bytes;
    } catch (error) {
      if (optional && missing(error)) return undefined;
      throw error;
    }
  }

  async start(argv, processId = randomUUID(), call, set = {}, fields = {}) {
    if (Object.keys(this.state.jobs).length >= 4096) {
      throw new Error("Session process limit reached");
    }
    // A call abandoned by native Claude (interrupt or a stopped agent) must
    // not start target work afterwards; its admitted processes are cancelled.
    const owner = call?.id ? this.callEntry(call.id, call.owner) : undefined;
    if (owner?.cancelled) {
      throw new Error("Tool call was cancelled before its command started");
    }
    owner?.processes.add(processId);
    // Record an intended process before submission. A lost start result is
    // never retried; the retained id can still be observed or cancelled.
    this.state.jobs[processId] = {
      afterSeq: null,
      exited: false,
      ...fields,
      ...(call?.owner ? { owner: call.owner } : {}),
    };
    await this.save();
    if (owner?.cancelled) {
      // Cancelled while persisting: never submitted, so no target process
      // can exist under this identity and nothing remains to reconcile.
      owner.processes.delete(processId);
      await this.save(() => {
        const job = this.state.jobs[processId];
        delete this.state.jobs[processId];
        return () => (this.state.jobs[processId] = job);
      });
      throw new Error("Tool call was cancelled before its command started");
    }
    const result = await this.connection.call("process/start", {
      processId,
      argv,
      cwd: pathToFileURL(this.cwd).href,
      env: {},
      tty: false,
      pipeStdin: false,
      arg0: null,
      envPolicy: {
        inherit: "all",
        // The executor drops variables named like credentials by default;
        // natively commands, hooks and MCP servers see the whole environment.
        ignoreDefaultExcludes: true,
        exclude: [],
        set,
        includeOnly: [],
      },
    });
    if (result.processId !== processId) {
      throw new Error("Target process identity changed");
    }
    return processId;
  }

  ordered(key, operation) {
    const previous = this.operations.get(key) ?? Promise.resolve();
    const current = previous.catch(() => {}).then(operation);
    this.operations.set(key, current);
    const cleanup = () => {
      if (this.operations.get(key) === current) this.operations.delete(key);
    };
    current.then(cleanup, cleanup);
    return current;
  }

  collect(processId, timeout, limit = MAX_OUTPUT) {
    // Each task has one output cursor. Other tasks and file operations do not
    // wait behind this collection; cancellation submits terminate immediately.
    return this.ordered(`task:${processId}`, () => this.collectOutput(processId, timeout, limit));
  }

  async collectOutput(processId, timeout, limit = MAX_OUTPUT) {
    const previous = this.state.jobs[processId];
    if (!previous) throw new Error("Task does not belong to this session");
    if (previous.retained) return await this.takeRetained(processId);
    // Past its end line, the pipe carries only what the command left running
    // writes; natively that never reaches the task's output.
    if (previous.endRead) {
      return {
        output: "",
        exited: true,
        closed: true,
        exitCode: previous.exitCode,
        task_id: processId,
        output_limit: false,
      };
    }
    const job = { ...previous, utf8Pending: { ...previous.utf8Pending } };
    const chunks = [];
    const pending = (job.utf8Pending ??= {});
    let size = 0;
    const started = Date.now();
    const deadline = started + timeout;
    let quiet = 0;
    do {
      const page = Math.min(limit > MAX_OUTPUT ? BULK_READ : 32768, limit - size);
      const before = size;
      const read = (waitMs) =>
        this.connection.call("process/read", {
          processId,
          afterSeq: job.afterSeq,
          maxBytes: page,
          waitMs,
        });
      const remaining = deadline - Date.now();
      const result =
        quiet >= QUIET_READS && this.connection.listeners && remaining > 1000
          ? await this.notifiedRead(processId, Math.min(QUIET_WAIT_MS, remaining), () => read(0))
          : await read(Math.max(1, Math.min(1000, remaining)));
      quiet = result.chunks.length ? 0 : quiet + 1;
      for (const chunk of result.chunks) {
        if (job.afterSeq !== null && chunk.seq <= job.afterSeq) {
          throw new Error("Repeated process output");
        }
        if (!["stdout", "stderr"].includes(chunk.stream)) {
          throw new Error("Invalid process stream");
        }
        job.afterSeq = chunk.seq;
        const bytes = Buffer.from(chunk.chunk, "base64");
        const decoded = decodeOutput(
          Buffer.concat([Buffer.from(pending[chunk.stream] ?? "", "base64"), bytes]),
        );
        let shown = decoded.text;
        // Each stream has its own end line: one stream's says nothing of
        // what the other still holds. Past it, a stream is not output.
        const stream = chunk.stream;
        if (job.end && job.endLines?.[stream] !== undefined) shown = "";
        else if (job.end) {
          const split = splitEnd((job.endHeld?.[stream] ?? "") + shown, job.end);
          shown = split.text;
          job.endHeld = { ...job.endHeld, [stream]: split.held ?? "" };
          if (split.code !== undefined) {
            job.endLines = { ...job.endLines, [stream]: split.code };
            // The wrapper has settled the directory file (endedCommand).
            if (stream === "stdout" && job.reportsCwd) {
              (this.shellEnds ??= new Map()).set(processId, {
                code: split.code,
                cwd: split.cwd,
              });
            }
            // Bytes left unfinished come after it.
            decoded.pending = "";
          }
        }
        chunks.push(shown);
        pending[stream] = decoded.pending;
        size += bytes.length;
      }
      if (
        job.endLines?.stdout !== undefined &&
        (job.stdoutEnd || job.endLines.stderr !== undefined)
      ) {
        // The shell has exited and both streams are complete.
        job.utf8Pending = {};
        delete job.endHeld;
        Object.assign(job, {
          exited: true,
          closed: true,
          exitCode: job.endLines.stdout,
          endRead: true,
        });
        break;
      }
      job.exited = result.exited;
      job.closed = result.closed;
      job.exitCode = result.exitCode;
      // A closed process can still hold output beyond one read: drain it,
      // past the deadline too, until a read returns nothing.
      const drained = result.closed && result.chunks.length === 0;
      if (drained) {
        // Killed before its end lines: held text was output after all.
        chunks.push(job.endHeld?.stdout ?? "", job.endHeld?.stderr ?? "");
        delete job.endHeld;
        for (const stream of ["stdout", "stderr"]) {
          chunks.push(Buffer.from(pending[stream] ?? "", "base64").toString("utf8"));
          delete pending[stream];
        }
      }
      if (drained || size >= limit) break;
      // Trickling output: let more arrive before the next read. A full page
      // means more is already waiting and is drained at once; a command that
      // ends during the wait wakes it through its exit notification.
      if (
        result.chunks.length &&
        !result.closed &&
        size - before < page / 2 &&
        Date.now() - started >= (this.settleAfterMs ?? SETTLE_AFTER_MS) &&
        deadline - Date.now() > SETTLE_MS
      ) {
        await this.settle(processId, this.settleMs ?? SETTLE_MS);
      }
    } while (Date.now() < deadline || job.closed);
    await this.save(() => {
      const beforeSave = this.state.jobs[processId];
      if (!beforeSave) return;
      // A foreground command read through its end line has nothing more to
      // read and no handle: its record would only grow every later save of
      // this file (sessions kept over a thousand of them).
      if (beforeSave.ephemeral && job.closed && job.endRead && size < limit) {
        delete this.state.jobs[processId];
        return () => {
          this.state.jobs[processId] = beforeSave;
        };
      }
      // The read may have been in flight across a cancellation, lifetime
      // loss, mirror binding or native acknowledgement. Save only its cursor.
      this.state.jobs[processId] = {
        ...beforeSave,
        afterSeq: job.afterSeq,
        utf8Pending: job.utf8Pending,
        endHeld: job.endHeld,
        endLines: job.endLines,
        exited: job.exited,
        closed: job.closed,
        exitCode: job.exitCode,
        endRead: job.endRead,
        ...(job.closed && !beforeSave.mirror ? { cancelRequested: false } : {}),
      };
      if (job.endHeld === undefined) delete this.state.jobs[processId].endHeld;
      // Only a running task can be stopped and named.
      if (job.closed) delete this.state.jobs[processId].command;
      return () => {
        this.state.jobs[processId] = beforeSave;
      };
    });
    if (job.closed && size < limit) await this.releaseCwdFile(processId);
    return {
      output: chunks.join(""),
      exited: job.exited,
      closed: job.closed,
      exitCode: job.exitCode,
      task_id: processId,
      output_limit: size >= limit,
    };
  }

  // The command a task's stop names, kept while it runs. Stored text is
  // bounded, so the state always loads again.
  taskCommand(command) {
    const stored = Object.values(this.state.jobs).reduce(
      (total, job) => total + (job.command?.length ?? 0),
      0,
    );
    const kept = command.slice(0, TASK_COMMAND_LIMIT);
    return stored + kept.length <= TASK_COMMANDS_LIMIT ? { command: kept } : {};
  }

  async startForeground(argv, call, set, id = randomUUID(), fields) {
    this.foreground.add(id);
    const starting = this.start(argv, id, call, set, fields);
    this.startingForeground.set(id, starting);
    try {
      return await starting;
    } finally {
      this.startingForeground.delete(id);
      if (!this.state.jobs[id]) this.foreground.delete(id);
    }
  }

  async command(
    argv,
    timeout = 10000,
    call,
    { cancelOnError = false, end, stdoutEnd = false } = {},
  ) {
    const id = randomUUID();
    let started = false;
    try {
      // An endedCommand's end lines complete collection without one more
      // read to observe the closed process.
      await this.startForeground(
        argv,
        call,
        undefined,
        id,
        end ? { end, ...(stdoutEnd ? { stdoutEnd: true } : {}) } : {},
      );
      started = true;
      const result = await this.collect(id, timeout);
      if (!result.exited) {
        await this.cancelTasks([id]);
        await this.collect(id, 5000);
        throw new Error("Target utility exceeded its limit");
      }
      return result;
    } catch (error) {
      // Cache preparation can still create files after a lost start/read
      // reply. Request durable cancellation before its caller cleans them up.
      if (cancelOnError) await this.cancelTasks([id]).catch(() => {});
      throw error;
    } finally {
      if (started || cancelOnError) this.foreground.delete(id);
      if (this.state.jobs[id]?.closed) {
        // Private utilities never publish an output handle. Keep uncertain or
        // still-running identities; only an observed closed job can expire.
        delete this.state.jobs[id];
        await this.save();
      }
    }
  }

  // The files the startup walks may read before any listing: instruction
  // candidates, project hook settings and MCP configurations.
  startupCandidates(home, directories) {
    return [
      ...(home ? [posix.join(home, ".claude", "CLAUDE.md"), posix.join(home, "AGENTS.md")] : []),
      ...directories.flatMap((directory) => [
        posix.join(directory, "CLAUDE.md"),
        posix.join(directory, ".claude", "CLAUDE.md"),
        posix.join(directory, "AGENTS.md"),
        posix.join(directory, "CLAUDE.local.md"),
      ]),
      ...["settings.json", "settings.local.json"].map((name) =>
        posix.join(this.cwd, ".claude", name),
      ),
      ...projectConfigDirectories(this.cwd).map((directory) => posix.join(directory, ".mcp.json")),
      ...(home ? [posix.join(home, ".claude.json")] : []),
    ];
  }

  // The platform and the startup survey, asked once by context(). Walks
  // started after it await the same answer, so they can start together.
  // Without a survey the platform is probed as before and each walk asks the
  // target itself.
  begin() {
    return (this.beginning ??= this.beginStartup());
  }

  async beginStartup() {
    const home = this.home();
    const directories = ancestors(this.cwd);
    const candidates = this.startupCandidates(home, directories);
    const ruleRoots = [...(home ? [home] : []), ...directories].map((directory) =>
      posix.join(directory, ".claude", "rules"),
    );
    // Every root a repository root can select: skillRoots stops there.
    const skillDirectories = skillRoots(this.cwd, home, undefined, { includeAgents: true }).map(
      (root) => root.directory,
    );
    const args = [...ruleRoots, "--", ...skillDirectories, "--", ...candidates];
    let survey;
    try {
      const end = randomUUID().replaceAll("-", "");
      const result = await this.command(
        endedCommand("bash", `set -- ${args.map(shellLiteral).join(" ")}\n${STARTUP_SURVEY}`, end),
        10000,
        undefined,
        { end },
      );
      if (result.exitCode === 0 && !result.output_limit) {
        survey = parseStartupSurvey(result.output, candidates);
      }
    } catch {
      // The probe below reports an unavailable target as it always did.
    }
    let platform = survey?.platform;
    if (platform === undefined) {
      const probe = await this.command([
        "bash",
        "-c",
        'printf "%s\\n" "$BASH"; uname -sr; printf "%s\\n" "${SHELL:-}" "${COWBOY_EXECUTION_FILE_HELPER:-}"',
      ]);
      if (probe.exitCode !== 0 || !probe.output.startsWith("/")) {
        // A rejected sandbox also exits before Bash runs. Identify this
        // native refusal without exposing arbitrary startup output (which
        // could contain private environment or transport information).
        const socketRefusal = probe.output.includes(
          "app-server socket directory must be a user-owned directory with mode 0700",
        );
        throw new Error(
          `Target Bash probe failed (exit ${probe.exitCode ?? "unknown"}): ` +
            (socketRefusal
              ? "execution sandbox requires a real user-owned app-server socket directory with mode 0700; symlinks are refused"
              : "no valid platform output"),
        );
      }
      platform = probe.output;
    }
    // As natively, commands use the user's shell when it is bash or zsh.
    const [bash, , userShell] = platform.split("\n");
    this.shell = /^\/\S*\/(bash|zsh)$/.test(userShell?.trim() ?? "") ? userShell.trim() : bash;
    if (!this.readOnly) this.startSnapshot();
    const helper = platform.split("\n")[3]?.trim();
    this.fileHelper = helper?.startsWith("/") ? helper : undefined;
    if (survey) {
      const top = survey.git.toplevel;
      this.startupRepositoryRoot ??= Promise.resolve(
        top.exitCode === 0 && top.output.trim().startsWith("/")
          ? posix.resolve(top.output.trim())
          : undefined,
      );
    }
    this.survey = survey;
    return { platform, survey };
  }

  // A startup walk's read of an optional file, using the survey's answer
  // for it when there is one: absent, or a file of a known size.
  startupBytes(path) {
    const fact = this.survey?.facts.get(path);
    if (fact === null) return Promise.resolve(undefined);
    return this.bytes(path, true, fact);
  }

  // Canonical target path for deduplicating symlinked instruction files (e.g.
  // CLAUDE.md -> AGENTS.md). Uses the startup survey's realpath when available
  // and falls back to fs/canonicalize; returns undefined on unsupported targets.
  async canonicalPath(path, startup = false) {
    if (startup && this.survey?.canonical?.has(path)) {
      return this.survey.canonical.get(path);
    }
    try {
      const result = await this.connection.call("fs/canonicalize", {
        path: pathToFileURL(path).href,
      });
      if (typeof result?.path === "string") {
        const resolved = fileURLToPath(result.path);
        if (posix.isAbsolute(resolved)) return posix.resolve(resolved);
      }
    } catch {
      // Fall back to lexical deduplication if the target lacks fs/canonicalize.
    }
    return undefined;
  }

  // Reads after startup see the target as it is then, not the survey.
  endStartup() {
    this.survey = undefined;
  }

  async context() {
    const { platform } = await this.begin();
    const userShell = platform.split("\n")[2];
    // Independent target queries; gitStatus never rejects.
    const [instructions, git] = await Promise.all([this.instructions(), this.gitStatus()]);
    const shellName = basename(userShell?.trim() || "");
    return {
      schema: 1,
      nonce: randomUUID().replaceAll("-", ""),
      // Native's environment block, with the target's facts.
      environment: `# Environment\nYou have been invoked in the following environment: \n - Primary working directory: ${this.cwd}\n - Is a git repository: ${
        git !== undefined
      }\n - Platform: linux\n - Shell: ${
        ["bash", "zsh"].includes(shellName) ? shellName : "unknown"
      }\n - OS Version: ${platform.split("\n")[1].trim()}\n - ${UNTRUSTED_DOWNLOADS}\n - ${UNTRUSTED_CURL_VALUES}`,
      git: git ?? null,
      instructionFiles: instructions,
    };
  }

  // The target's instruction files, as native discovers them locally.
  async instructions() {
    const home = this.home();
    const directories = ancestors(this.cwd);
    const roots = [...(home ? [home] : []), ...directories].map((directory) =>
      posix.join(directory, ".claude", "rules"),
    );
    const fresh = async (path, startup = false) => {
      // Only an absent file is skipped; a failed read stops the session
      // rather than starting it without the project's instructions.
      const bytes = startup ? await this.startupBytes(path) : await this.bytes(path, true);
      if (!bytes) return undefined;
      try {
        return decode(bytes);
      } catch {
        return undefined;
      }
    };
    // The fixed candidates instructionFiles visits, in its order, read while
    // the rules are listed. When the startup survey resolved canonical paths,
    // skip prefetching aliases (e.g. AGENTS.md when CLAUDE.md -> AGENTS.md).
    const fixedCandidates = [
      ...(home ? [posix.join(home, ".claude", "CLAUDE.md"), posix.join(home, "AGENTS.md")] : []),
      ...directories.flatMap((directory) => [
        posix.join(directory, "CLAUDE.md"),
        posix.join(directory, ".claude", "CLAUDE.md"),
        posix.join(directory, "AGENTS.md"),
        posix.join(directory, "CLAUDE.local.md"),
      ]),
    ];
    const prefetchSeen = new Set();
    const prefetchCandidates = [];
    for (const candidate of fixedCandidates) {
      const target = this.survey?.canonical?.get(candidate);
      if (prefetchSeen.has(candidate) || (target && prefetchSeen.has(target))) continue;
      prefetchSeen.add(candidate);
      if (target) prefetchSeen.add(target);
      prefetchCandidates.push(candidate);
    }
    const read = readAhead((path) => fresh(path, true), READ_AHEAD);
    read.prefetch(prefetchCandidates);
    // A listing that cannot run stops the session, as an unreadable
    // instruction file does. Entries find cannot follow (broken links,
    // unreadable directories) are skipped.
    let listed = this.survey?.rules;
    if (!listed) {
      const listing = await this.command([
        this.shell,
        "-c",
        'for d in "$@"; do if [ -d "$d" ]; then find -L "$d" -type f -name "*.md" 2>/dev/null; fi; done; exit 0',
        this.shell,
        ...roots,
      ]);
      if (listing.exitCode !== 0 || listing.output_limit) {
        throw new Error("Target instruction rules could not be listed");
      }
      listed = listing.output.split("\n");
    }
    const ruleFiles = listed
      .filter((line) => line.startsWith("/"))
      .sort((left, right) => (left < right ? -1 : left > right ? 1 : 0));
    read.prefetch(ruleFiles);
    const { files, conditional, seen } = await instructionFiles({
      cwd: this.cwd,
      home,
      read,
      rules: async (directory) => ruleFiles.filter((path) => path.startsWith(directory + "/")),
      canonical: (path) => this.canonicalPath(path, true),
      includeAgents: true,
    });
    if (files.reduce((total, file) => total + Buffer.byteLength(file.content), 0) > MAX_FILE)
      throw new Error("Target instructions exceed limit");
    // Each conversation (the main one, each agent) is shown a nested file
    // once; what started the session (lexical + canonical) counts for all of them.
    const initial = [...seen];
    // Later Reads see the target as it is then, not this startup snapshot.
    this.nested = {
      read: fresh,
      conditional,
      home,
      initial,
      attached: new Map(),
    };
    return files;
  }

  // What native reads to find the target's MCP servers (mcp.mjs): the
  // user's ~/.claude.json, each ancestor's `.mcp.json` and the environment
  // Claude Code would run in, which is the executor's.
  async mcpInputs() {
    await this.beginning?.catch(() => {});
    const home = this.home();
    const read = async (path) => {
      try {
        const bytes = await this.startupBytes(path);
        // Rejects what is not UTF-8 text; the digest needs the bytes.
        return bytes ? { bytes, text: decode(bytes) } : undefined;
      } catch (error) {
        // An unreadable file reads as absent, as natively.
        if (error.remote || /UTF-8|4 MiB/.test(error.message)) return undefined;
        throw error;
      }
    };
    const projectPaths = projectConfigDirectories(this.cwd).map((directory) =>
      posix.join(directory, ".mcp.json"),
    );
    const userPath = home ? posix.join(home, ".claude.json") : undefined;
    const ahead = readAhead(read, READ_AHEAD);
    ahead.prefetch([...projectPaths, ...(userPath ? [userPath] : [])]);
    const userConfig = userPath ? (await ahead(userPath))?.text : undefined;
    const projectConfigs = [];
    for (const path of projectPaths) {
      const file = await ahead(path);
      if (file === undefined) continue;
      projectConfigs.push(
        await projectConfigFile(path, file.bytes, userConfig, (item) =>
          this.canonicalPath(item, true),
        ),
      );
    }
    // Only the variables an approved configuration names are read; printenv
    // ends each value with a newline of its own.
    const texts = projectConfigs
      .filter((file) => projectConfigApproved(userConfig, file))
      .map((file) => file.text);
    const names = [
      ...new Set(
        [userConfig, ...texts].flatMap((text) =>
          [...(text ?? "").matchAll(/\$\{([A-Za-z_][A-Za-z0-9_]*)/g)].map((match) => match[1]),
        ),
      ),
    ].slice(0, 256);
    let environment = {};
    if (names.length) {
      const listed = await this.command([
        "sh",
        "-c",
        'for n; do if printenv "$n" >/dev/null; then printf "%s=" "$n"; printenv "$n"; printf "\\0"; fi; done; exit 0',
        "sh",
        ...names,
      ]);
      if (listed.exitCode !== 0 || listed.output_limit) {
        throw new Error("Target environment could not be read");
      }
      environment = Object.fromEntries(
        listed.output
          .split("\0")
          .filter((item) => item.includes("="))
          .map((item) => [
            item.slice(0, item.indexOf("=")),
            item.slice(item.indexOf("=") + 1).replace(/\n$/, ""),
          ]),
      );
    }
    return {
      userConfig,
      projectConfigs,
      cwd: this.cwd,
      repositoryRoot: await this.repositoryRoot(),
      environment,
    };
  }

  // One startup answer shared by the skill and MCP walks.
  repositoryRoot() {
    return (this.startupRepositoryRoot ??= this.findRepositoryRoot());
  }

  async findRepositoryRoot() {
    const top = await this.command([
      "git",
      "--no-optional-locks",
      "rev-parse",
      "--show-toplevel",
    ]).catch(() => ({ exitCode: 1, output: "" }));
    return top.exitCode === 0 && top.output.trim().startsWith("/")
      ? posix.resolve(top.output.trim())
      : undefined;
  }

  // MCP traffic shares the execution connection's bounded requests with
  // the session's tools: it queues for a few slots of its own instead of
  // taking them all (or being refused when they are taken).
  mcpCall(method, params) {
    this.mcpSlots ??= { active: 0, waiting: [] };
    const slots = this.mcpSlots;
    const run = async () => {
      slots.active++;
      try {
        return await this.connection.call(method, params);
      } finally {
        slots.active--;
        slots.waiting.shift()?.();
      }
    };
    if (slots.active < MCP_CALLS) return run();
    return new Promise((resolve) => slots.waiting.push(resolve)).then(run);
  }

  // A target MCP server's process, its stdin piped (mcp-proxy.mjs). Native
  // gives a stdio server the session's environment variables beside its own.
  async mcpStart(server, set) {
    if (this.mcpClosed) throw new Error("The session is ending");
    const id = randomUUID();
    // A stop waits for a start in flight, so it cannot outrun it.
    const started = Promise.withResolvers();
    this.mcpStarting ??= new Map();
    this.mcpStarting.set(id, started.promise);
    try {
      return await this.mcpLaunch(id, server, set);
    } finally {
      started.resolve();
      this.mcpStarting.delete(id);
    }
  }

  async mcpLaunch(id, server, set) {
    // Exit numbers, to tell an exit from lost output (mcpRead).
    if (!this.mcpExits) {
      this.mcpExits = new Map();
      this.connection.listeners?.add((frame) => {
        const exited =
          frame.method === "process/exited" &&
          Object.hasOwn(this.state.mcp, frame.params?.processId);
        if (exited && Number.isSafeInteger(frame.params.seq)) {
          this.mcpExits.set(frame.params.processId, frame.params.seq);
        }
      });
    }
    await this.save(() => {
      const previous = this.state.mcp;
      this.state.mcp = { ...previous, [id]: server.name };
      return () => (this.state.mcp = previous);
    });
    const result = await this.mcpCall("process/start", {
      processId: id,
      argv: server.argv,
      cwd: pathToFileURL(this.cwd).href,
      env: {},
      tty: false,
      pipeStdin: true,
      arg0: null,
      envPolicy: {
        inherit: "all",
        ignoreDefaultExcludes: true,
        exclude: [],
        set: { ...set, CLAUDE_PROJECT_DIR: this.cwd, ...server.env },
        includeOnly: [],
      },
    });
    if (result.processId !== id) {
      throw new Error("Target process identity changed");
    }
    return id;
  }

  async mcpWrite(id, data) {
    if (!Object.hasOwn(this.state.mcp, id)) {
      throw new Error("MCP process does not belong to this session");
    }
    // Writes of one process stay in order; a starting process is retried.
    return await this.ordered(`mcp-write:${id}`, async () => {
      const writeId = randomUUID();
      for (let attempt = 0; ; attempt++) {
        const result = await this.mcpCall("process/write", {
          processId: id,
          chunk: data,
          writeId,
        });
        if (result.status !== "starting" || attempt >= 50) {
          if (result.status === "accepted") this.mcpRecheckLater(id);
          return result.status;
        }
        await new Promise((resolve) => setTimeout(resolve, 100));
      }
    });
  }

  // Ends the server's idle wait MCP_REPLY_WAIT_MS after a write, so it reads
  // again. A reply that already arrived costs one more read per request.
  mcpRecheckLater(id) {
    setTimeout(() => {
      for (const wake of this.mcpWakes?.get(id) ?? []) wake();
    }, this.mcpReplyWaitMs ?? MCP_REPLY_WAIT_MS).unref?.();
  }

  // An idle process costs no executor calls: read without waiting; with
  // nothing new, wait for a notification naming the process (or a lost one,
  // bounded by waitMs), then read once more.
  // Waits ms for more output to accumulate, ending early when the process
  // exits or the connection closes. Output notifications do not end it: they
  // are what the wait coalesces.
  async settle(id, ms) {
    const listeners = this.connection.listeners;
    let listener;
    let timer;
    try {
      await new Promise((resolve) => {
        timer = setTimeout(resolve, ms);
        if (!listeners) return;
        listener = (frame) => {
          if (
            frame.method === "closed" ||
            (frame.method === "process/exited" && frame.params?.processId === id)
          )
            resolve();
        };
        listeners.add(listener);
      });
    } finally {
      clearTimeout(timer);
      if (listener) listeners.delete(listener);
    }
  }

  //
  // With `quiet`, a wait that ends without any notification returns null
  // instead of reading again: the caller's next call reads first anyway, so
  // a lost notification still costs at most one bound, and an idle process
  // costs one read per bound instead of two.
  // A function added to `wakes` ends the wait as a notification would.
  async notifiedRead(id, waitMs, read, { quiet = false, wakes } = {}) {
    // Listen before reading, so output arriving in between still wakes it.
    let listener;
    let timer;
    let wake;
    const notified = new Promise((resolve) => {
      listener = (frame) => {
        if (frame.method === "closed" || frame.params?.processId === id) {
          resolve(true);
        }
      };
      wake = () => resolve(true);
      wakes?.add(wake);
      timer = setTimeout(() => resolve(false), waitMs);
      this.connection.listeners?.add(listener);
    });
    try {
      const result = await read();
      if (result.chunks.length || result.closed) return result;
      if (!(await notified) && quiet && this.connection.listeners) return null;
      return await read();
    } finally {
      clearTimeout(timer);
      this.connection.listeners?.delete(listener);
      wakes?.delete(wake);
    }
  }

  async mcpRead(id, afterSeq, waitMs = MCP_IDLE_WAIT_MS) {
    if (!Object.hasOwn(this.state.mcp, id)) {
      throw new Error("MCP process does not belong to this session");
    }
    this.mcpWakes ??= new Map();
    let wakes = this.mcpWakes.get(id);
    if (!wakes) this.mcpWakes.set(id, (wakes = new Set()));
    // An idle MCP server is the steady state of every session: its relay
    // asks again as soon as this returns, so a quiet bound skips the second
    // read. Over the cross-border link that halves the idle polling, which
    // was most of OVH's 427,000 process reads a day.
    const result = await this.notifiedRead(
      id,
      waitMs,
      () =>
        this.mcpCall("process/read", {
          processId: id,
          afterSeq,
          maxBytes: MAX_OUTPUT * 16,
          waitMs: 0,
        }),
      { quiet: true, wakes },
    );
    if (result === null) {
      return { chunks: [], afterSeq, closed: false, exitCode: null };
    }
    // The executor retains bounded output (sequence numbers start at 1). A
    // gap would hand native a cut JSON-RPC stream, so the server ends
    // instead, saying why. Its exit and close take numbers of their own.
    let expected = afterSeq ?? 0;
    for (const chunk of result.chunks) {
      // The exit's own number (from its notification) may fall between
      // output still draining; any other gap is lost output. The read's
      // reply can arrive before the exit notification: wait for it briefly.
      if (chunk.seq === expected + 2 && result.exited && this.mcpExits && !this.mcpExits.has(id)) {
        for (let waited = 0; waited < 2000 && !this.mcpExits.has(id); waited += 50) {
          await new Promise((resolve) => setTimeout(resolve, 50));
        }
      }
      if (chunk.seq === expected + 2 && this.mcpExits?.get(id) === expected + 1) {
        expected = chunk.seq;
        continue;
      }
      if (chunk.seq !== expected + 1) {
        await this.mcpStop(id).catch(() => {});
        return { chunks: [], afterSeq, closed: true, exitCode: 1, lost: true };
      }
      expected = chunk.seq;
    }
    return {
      chunks: result.chunks.map((chunk) => ({
        stream: chunk.stream,
        data: chunk.chunk,
      })),
      afterSeq: result.chunks.at(-1)?.seq ?? afterSeq,
      // A closed process can still hold unread pages; it has ended for the
      // relay only once a read returns nothing more.
      closed: result.closed === true && !result.chunks.length,
      exitCode: result.exitCode ?? null,
    };
  }

  async mcpStop(id) {
    await this.mcpStarting?.get(id);
    if (!Object.hasOwn(this.state.mcp, id)) return;
    try {
      await this.mcpCall("process/terminate", { processId: id });
    } catch (error) {
      // Unless the executor says the process is gone, it may still run:
      // keep its record, so a later stop (or the next launcher) ends it.
      if (!/unknown process|not found|no such process/i.test(JSON.stringify(error.remote ?? null)))
        throw error;
    }
    this.mcpWakes?.delete(id);
    await this.save(() => {
      const previous = this.state.mcp;
      const { [id]: _stopped, ...rest } = previous;
      this.state.mcp = rest;
      return () => (this.state.mcp = previous);
    });
  }

  // MCP servers an earlier launcher left running end with it; at the
  // session's end (`closing`), no new one starts and those starting are
  // waited for, so none outlives it.
  async stopMcpServers(closing = false) {
    if (closing) {
      this.mcpClosed = true;
      await Promise.all([...(this.mcpStarting?.values() ?? [])]);
    }
    // Together: each stop is a round trip on the session's startup path,
    // and mcpCall keeps them within MCP traffic's share of the connection.
    await Promise.all(Object.keys(this.state.mcp).map((id) => this.mcpStop(id).catch(() => {})));
  }

  // The target's skills and custom commands, in native precedence. A listing
  // that cannot run or a failed read stops the session. As natively (2.1.287
  // logs "Failed to read skills directory" and loads the rest), a directory
  // or entry that cannot be read is skipped, as are files that are not UTF-8
  // or exceed the read limit.
  async skillFiles() {
    await this.beginning?.catch(() => {});
    const roots = skillRoots(this.cwd, this.home(), await this.repositoryRoot(), {
      includeAgents: true,
    });
    const surveyed = this.survey?.skills;
    let listed;
    if (roots.every((root) => surveyed?.has(root.directory))) {
      listed = new Map(roots.map((root) => [root.directory, surveyed.get(root.directory)]));
    } else {
      const listing = await this.command([
        this.shell,
        "-c",
        'for d in "$@"; do printf "\\036%s\\n" "$d"; if [ -d "$d" ]; then case $d in */skills) find -L "$d" -mindepth 2 -maxdepth 2 -name SKILL.md -type f 2>/dev/null;; *) find -L "$d" -name "*.md" -type f 2>/dev/null;; esac; fi; done; exit 0',
        this.shell,
        ...roots.map((root) => root.directory),
      ]);
      if (listing.exitCode !== 0 || listing.output_limit) {
        throw new Error("Target skills could not be listed");
      }
      listed = new Map(roots.map((root) => [root.directory, []]));
      let current;
      for (const line of listing.output.split("\n")) {
        if (line.startsWith("\x1e")) current = listed.get(line.slice(1));
        else if (current && line.startsWith("/")) current.push(line);
      }
    }
    const entries = roots.flatMap((root) =>
      listed
        .get(root.directory)
        .sort((left, right) => (left < right ? -1 : left > right ? 1 : 0))
        .flatMap((path) => {
          const name = skillName(root, path);
          return name === undefined ? [] : [{ root, path, name }];
        }),
    );
    const read = readAhead((path) => this.startupBytes(path), READ_AHEAD);
    read.prefetch(entries.map((entry) => entry.path));
    const found = [];
    for (const { root, path, name } of entries) {
      let content;
      try {
        const bytes = await read(path);
        if (!bytes) continue;
        content = decode(bytes);
      } catch (error) {
        // The target refused this file (permissions, a directory): skip it.
        // A failed connection still stops the session.
        if (error.remote || /UTF-8|at most 4 MiB|exceeds 4 MiB/.test(error.message)) continue;
        throw error;
      }
      found.push({ ...root, name, path, content });
    }
    return found;
  }

  // Native's gitStatus block from the target repository; undefined outside one.
  async gitStatus() {
    const surveyed = this.survey?.git;
    const git = (name, ...args) =>
      surveyed
        ? Promise.resolve(surveyed[name] ?? { exitCode: 1, output: "" })
        : this.command(["git", "--no-optional-locks", ...args]).catch(() => ({
            exitCode: 1,
            output: "",
          }));
    const inside = await git("inside", "rev-parse", "--is-inside-work-tree");
    if (inside.exitCode !== 0) return undefined;
    const [branch, origin, master, main, user, status, log] = await Promise.all([
      git("branch", "branch", "--show-current"),
      git("origin", "symbolic-ref", "--short", "refs/remotes/origin/HEAD"),
      git("master", "rev-parse", "--verify", "--quiet", "refs/heads/master"),
      git("main", "rev-parse", "--verify", "--quiet", "refs/heads/main"),
      git("user", "config", "user.name"),
      git("status", "status", "--short"),
      git("log", "log", "--oneline", "-n", "5"),
    ]);
    const mainBranch =
      origin.exitCode === 0 && origin.output.trim()
        ? origin.output.trim().replace(/^origin\//, "")
        : master.exitCode === 0 && main.exitCode !== 0
          ? "master"
          : "main";
    // As native 2.1.321: keep the first entry's leading index column (" M" is
    // unstaged), and a status that did not complete is not a clean tree.
    let changes = status.exitCode === 0 ? status.output.trimEnd() : "(unavailable)";
    if (changes.length > 2000) {
      changes =
        changes.slice(0, 2000) +
        '\n... (truncated because it exceeds 2k characters. If you need more information, run "git status" using Bash)';
    }
    return [
      "This is the git status at the start of the conversation. Note that this status is a snapshot in time, and will not update during the conversation.",
      `Current branch: ${branch.output.trim()}`,
      `Main branch (you will usually use this for PRs): ${mainBranch}`,
      ...(user.exitCode === 0 && user.output.trim() ? [`Git user: ${user.output.trim()}`] : []),
      `Status:\n${changes || "(clean)"}`,
      `Recent commits:\n${log.exitCode === 0 ? log.output.trim() : ""}`,
    ].join("\n\n");
  }

  // Instruction files a Read, Write or Edit of `path` attaches natively, once
  // per conversation.
  async nestedFor(path, owner = null) {
    if (!this.nested) return [];
    const { attached } = this.nested;
    if (!attached.has(owner)) {
      if (attached.size >= 1024) attached.delete(attached.keys().next().value);
      attached.set(owner, new Set(this.nested.initial));
    }
    // One conversation's Reads (parallel ones included) decide in turn, so
    // each file is shown to it once.
    return await this.ordered(`nested:${owner}`, () =>
      nestedInstructions({
        cwd: this.cwd,
        path,
        read: this.nested.read,
        conditional: this.nested.conditional,
        attached: attached.get(owner),
        home: this.nested.home,
        canonical: (file) => this.canonicalPath(file, false),
        includeAgents: true,
      }),
    ).catch(() => null);
  }

  // Preserve read/edit order for the same lexical path. Serialize mutations
  // across paths too: symlinks and hard links can name the same target, and the
  // executor exposes no stable file identity for a narrower lock. Independent
  // reads, searches and commands remain concurrent. This session-local queue
  // is not an atomic lock against Bash or unrelated target processes.
  call(name, args, call) {
    const fileTool = ["read", "write", "edit", "notebookedit"].includes(name);
    let filePath;
    const operation = Promise.resolve().then(() => {
      if (fileTool) {
        filePath = this.path(args.file_path ?? args.notebook_path);
        return this.ordered(`file:${filePath}`, () =>
          name === "read"
            ? this.invoke(name, args, call)
            : this.ordered("file-mutations", () => {
                // A call abandoned while queued must not change the target.
                this.live(call);
                return this.invoke(name, args, call);
              }),
        );
      }
      return this.invoke(name, args, call);
    });
    return operation.catch(async (error) => {
      let message;
      if (error.remote) {
        message =
          (fileTool ? await this.closedFilePath(name, filePath, error) : "") ||
          "Target operation failed or its result is unknown. Do not repeat a mutation; inspect its state first.";
      } else if (error.code) {
        message =
          "Execution state could not be saved. The target operation may have completed; inspect it before repeating a mutation.";
      } else {
        message = error.message;
      }
      return {
        content: [{ type: "text", text: message }],
        isError: true,
      };
    });
  }

  // Without background work a command ends with its call.
  async stopForeground(id, output, limit) {
    const pending = await this.cancelTasks([id]);
    return {
      content: [
        {
          type: "text",
          text: [
            output.trimEnd(),
            pending.length
              ? `Command reached ${limit}. Its stop is not confirmed yet; inspect the target before you repeat it.`
              : `Command reached ${limit} and was stopped.`,
          ]
            .filter(Boolean)
            .join("\n"),
        },
      ],
      isError: true,
    };
  }

  async invoke(name, args, call) {
    if (name === "bash") {
      const command = checkedString(args.command, "command", MAX_OUTPUT);
      const background = args.run_in_background === true;
      if (background && this.backgroundOff) throw new Error(FOREGROUND_ONLY);
      if (background && this.readOnly) {
        throw new Error(
          "Background commands are unavailable in a read-only managed call; run the command in the foreground.",
        );
      }
      // Native: a foreground timeout up to 10 minutes; a background one is
      // its deadline, up to 2 hours (enforced by native's task for it).
      // Like native, a longer request is clamped to the maximum, not refused.
      const maxTimeout = background ? 7200000 : 600000;
      const timeout = bounded(
        Number.isSafeInteger(args.timeout) ? Math.min(args.timeout, maxTimeout) : args.timeout,
        120000,
        1,
        maxTimeout,
        "timeout",
      );
      // A foreground command reports its final directory, as native's
      // `pwd -P >| file` does; a background one never moves the session.
      // The name is unguessable, as native's own; the shell creates its
      // directory without a separate target command.
      // Read-only targets cannot record a final directory; each command
      // then starts in the snapshot, as after a command that left it.
      const cwdFile =
        background || this.readOnly
          ? undefined
          : posix.join(this.home() ?? "/", ".cache", "cowboy", "shell", `cwd-${randomUUID()}`);
      const end = randomUUID().replaceAll("-", "");
      const snapshot = await this.shellSnapshot;
      const argv = endedCommand(
        this.shell,
        this.shellCommand(command, cwdFile, snapshot),
        end,
        cwdFile,
      );
      const environment = shellEnvironment(this.shell, call?.shell);
      // Native's snapshot turns job control on (see killTree).
      const fields = {
        end,
        ...(cwdFile ? { reportsCwd: true } : {}),
        // A foreground command's record ends with its output (collectOutput).
        ...(background ? {} : { ephemeral: true }),
        ...(snapshot ? { jobs: true } : {}),
        ...(background ? this.taskCommand(command) : {}),
      };
      const id = await (background
        ? this.start(argv, undefined, call, environment, fields)
        : this.startForeground(argv, call, environment, undefined, fields));
      if (background) {
        return {
          ...text(JSON.stringify({ task_id: id, running: true }), {
            stdout: `Command running in background with ID: ${id}. Output is being written to: ${TASK_OUTPUT_PREFIX}${id}. ${NOTIFIED}To check interim output, use Read on that file path.`,
            stderr: "",
            interrupted: false,
          }),
          task: { id, command },
        };
      }
      try {
        // Collect the whole output (bounded) so a large result can be
        // persisted as natively, instead of stopping at one read's limit.
        const deadline = Date.now() + timeout;
        const page = () => Math.max(MAX_OUTPUT, COLLECT_LIMIT - Buffer.byteLength(output));
        let output = "";
        let result = await this.collect(id, timeout, page());
        output = result.output;
        while (
          result.output_limit &&
          Buffer.byteLength(output) < COLLECT_LIMIT &&
          (result.closed || Date.now() < deadline)
        ) {
          result = await this.collect(id, Math.max(1, deadline - Date.now()), page());
          output += result.output;
        }
        const complete = { ...result, output };
        if (!result.closed && Buffer.byteLength(output) >= COLLECT_LIMIT) {
          if (this.backgroundOff) return await this.stopForeground(id, output, "its output limit");
          // Still writing past the bound: keep what was read in a file.
          await this.save(() => {
            const { ephemeral: _handle, ...job } = this.state.jobs[id];
            this.state.jobs[id] = { ...job, ...this.taskCommand(command) };
            return () => (this.state.jobs[id] = job);
          });
          return {
            ...text(JSON.stringify(complete), {
              stdout: `${await this.persistOutput(id, output, result)}
Command is still running (ID: ${id}). Read ${TASK_OUTPUT_PREFIX}${id} for its further output; TaskStop stops it.`,
              stderr: "",
              interrupted: false,
            }),
            running: true,
          };
        }
        if (!result.closed) {
          if (this.backgroundOff) {
            return await this.stopForeground(id, output, `its ${Math.ceil(timeout / 1000)}s timeout`);
          }
          // As native's output file does, the handle reads from the start.
          await this.save(() => {
            const job = this.state.jobs[id];
            const { ephemeral: _handle, ...kept } = job;
            this.state.jobs[id] = {
              ...kept,
              afterSeq: null,
              utf8Pending: {},
              endHeld: {},
              endLines: {},
              ...this.taskCommand(command),
            };
            return () => (this.state.jobs[id] = job);
          });
          // Native 2.1.312 leads with the output read so far, or says none
          // was read (measured).
          const shown = output.replace(/^(\s*\n)+/, "").trimEnd();
          return {
            ...text(JSON.stringify(complete), {
              stdout: [
                shown,
                `Command did not complete within its ${Math.ceil(
                  timeout / 1000,
                )}s timeout and was moved to the background (ID: ${id}). Output is being written to: ${TASK_OUTPUT_PREFIX}${id}. ${NOTIFIED}${DEADLINE}${MOVED_RUNNING}${
                  shown ? "" : MOVED_UNREAD
                }To check interim output, use Read on that file path.`,
              ]
                .filter(Boolean)
                .join("\n"),
              stderr: "",
              interrupted: false,
            }),
            task: { id, command },
          };
        }
        // Natively a non-zero exit is a tool error, so project
        // PostToolUseFailure hooks run instead of PostToolUse.
        if (result.exitCode !== 0) {
          const failure = shellFailure(complete);
          const cause = (await this.outOfMemory(id)) || (await this.closedPath(output));
          return {
            content: [{ type: "text", text: [failure, cause].filter(Boolean).join("\n\n") }],
            isError: true,
          };
        }
        const reported = this.shellEnds?.get(id)?.cwd;
        const reset = cwdFile ? await this.settleShellDirectory(cwdFile, reported) : "";
        const shown = [output.trim(), reset].filter(Boolean).join("\n");
        return text(JSON.stringify(complete), {
          // Natively a reset still follows a persisted output's preview.
          stdout:
            shown.length > INLINE_OUTPUT
              ? [await this.persistOutput(id, output, result), reset].filter(Boolean).join("\n")
              : shown,
          stderr: "",
          interrupted: false,
        });
      } finally {
        this.foreground.delete(id);
        const ended = this.shellEnds?.get(id);
        this.shellEnds?.delete(id);
        // Past its end line the wrapper has removed the file, unless it kept
        // a directory the line could not carry.
        if (cwdFile && !(ended && (ended.code !== 0 || ended.cwd))) {
          const job = this.state.jobs[id];
          if (job && !job.closed) {
            // Still running: its wrapper may write the file at the end, so
            // the task removes it once it is observed closed.
            await this.save(() => {
              this.state.jobs[id] = { ...this.state.jobs[id], cwdFile };
              return () => (this.state.jobs[id] = job);
            }).catch(() => {});
          } else await this.removeTarget(cwdFile);
        }
      }
    }
    if (name === "taskoutput" || name === "taskstop") {
      const id = checkedString(args.task_id ?? args.shell_id, "task id", 128);
      const job = this.state.jobs[id];
      if (!job) {
        throw new Error("Task does not belong to this session");
      }
      if (name === "taskstop") {
        // Natively a finished command is no longer a task, and what it left
        // running is not stopped with it.
        const awaitingMirror = job.stopped && job.mirror && !job.nativeStopAcknowledged;
        if ((job.closed || job.ended) && !awaitingMirror) {
          throw new Error(`No task found with ID: ${id}`);
        }
        await this.cancelTasks([id]);
      }
      const timeout =
        name === "taskstop"
          ? 10000
          : args.block === false
            ? 1
            : bounded(args.timeout, 10000, 1, 120000, "timeout");
      const result = await this.collect(id, timeout);
      if (name === "taskstop" && job.mirror && result.closed) await this.reconcileCancellation(id);
      const command = job.command ?? "";
      return text(JSON.stringify(result), {
        message: result.closed
          ? `Successfully stopped task: ${id} (${command})`
          : "Termination requested; inspect its output handle.",
        task_id: id,
        task_type: "local_bash",
        command,
      });
    }
    if (name === "glob" || name === "grep") {
      const path = args.path === undefined ? this.cwd : this.path(args.path);
      const pattern = checkedString(args.pattern, "pattern", 16384);
      const argv = ["rg", "--hidden", "--glob", "!.git", "--color", "never"];
      if (name === "glob") argv.push("--files", "--glob", pattern);
      else {
        const mode = args.output_mode ?? "files_with_matches";
        if (mode === "files_with_matches") argv.push("--files-with-matches");
        else if (mode === "count") argv.push("--count");
        else if (mode !== "content") throw new Error("Invalid output mode");
        if (args["-i"]) argv.push("--ignore-case");
        if (args["-n"] !== false && mode === "content") {
          argv.push("--line-number");
        }
        if (args.multiline) argv.push("--multiline", "--multiline-dotall");
        for (const key of ["-A", "-B", "-C"]) {
          if (args[key] !== undefined) {
            argv.push(key, String(bounded(args[key], 0, 0, 1000, key)));
          }
        }
        if (args.context !== undefined) {
          argv.push("-C", String(bounded(args.context, 0, 0, 1000, "context")));
        }
        if (args.glob !== undefined) {
          argv.push("--glob", checkedString(args.glob, "glob", 16384));
        }
        if (args.type !== undefined) {
          argv.push("--type", checkedString(args.type, "type", 128));
        }
        argv.push("--regexp", pattern);
      }
      argv.push("--", path);
      const started = Date.now();
      const result = await this.command(argv, 10000, call);
      if (result.exitCode !== 0 && result.exitCode !== 1) {
        throw new Error(result.output.slice(0, 4096) || "Search failed");
      }
      const offset = bounded(args.offset, 0, 0, 1000000, "offset");
      const limit = bounded(args.head_limit, 200, 0, 10000, "head_limit") || 10000;
      const lines = result.output
        .replace(/\n$/, "")
        .split("\n")
        .filter((line) => line.length > 0);
      const selected = lines.slice(offset, offset + limit);
      const truncated = lines.length > offset + limit || result.output_limit;
      const output =
        selected.join("\n") +
        (truncated ? "\n[More results available; narrow the search or change offset.]" : "");
      const mode = args.output_mode ?? "files_with_matches";
      return text(
        output,
        name === "glob"
          ? {
              durationMs: Date.now() - started,
              numFiles: selected.length,
              filenames: selected,
              truncated,
            }
          : {
              mode,
              numFiles: mode === "files_with_matches" ? selected.length : 0,
              filenames: mode === "files_with_matches" ? selected : [],
              ...(mode === "files_with_matches"
                ? {}
                : { content: output, numLines: selected.length }),
              appliedLimit: limit,
              appliedOffset: offset,
            },
      );
    }
    if (!["read", "write", "edit", "notebookedit"].includes(name)) {
      throw new Error("Unsupported execution tool");
    }
    const path = this.path(args.file_path ?? args.notebook_path);
    if (name === "read" && args.allow_large !== undefined && typeof args.allow_large !== "boolean")
      throw new Error("Invalid allow_large");
    // What a refusal for size adds when the call asked for a large read.
    const large = name === "read" && args.allow_large === true ? ALLOW_LARGE_UNAVAILABLE : "";
    if (name === "read") {
      // Native refuses these by name alone, existing or not.
      const extension = path.slice(path.lastIndexOf(".")).toLowerCase();
      if (
        BINARY_EXTENSIONS.has(extension) &&
        ![".png", ".jpg", ".jpeg", ".gif", ".webp", ".pdf"].includes(extension)
      ) {
        throw new Error(
          `This tool cannot read binary files. The file appears to be a binary ${extension} file. Use a skill for this file type if one is available, or a shell command or script that can read the format.`,
        );
      }
    }
    if (name === "read" && IMAGE_EXTENSIONS.includes(posix.extname(path).toLowerCase()))
      return await this.readImage(path);
    if (name === "read" && posix.extname(path).toLowerCase() === ".pdf") {
      const pdf = await this.readPdf(path, args.pages, call);
      if (pdf) return pdf;
    }
    let metadata;
    if (name === "read" && this.fileHelper && args.pages === undefined) {
      metadata = await this.connection
        .call("fs/getMetadata", {
          path: pathToFileURL(path).href,
        })
        .catch((error) => {
          throw missing(error) ? this.missingFile() : error;
        });
      // Short files keep exactly the original two RPCs. Metadata is reused
      // only within this call; it is never a cross-read freshness cache.
      if (metadata.isFile && metadata.size >= RANGE_FILE_THRESHOLD && metadata.size <= MAX_FILE) {
        const range = await this.rangeRead(path, args, call);
        if (range) return range;
      }
    }
    // Native results name the file as the call did.
    const shown = args.file_path ?? args.notebook_path;
    const failed = async (error) => {
      if (name === "read" && missing(error)) throw this.missingFile();
      if (large && /4 MiB/.test(error.message)) {
        throw new Error(error.message + "." + large);
      }
      if (name === "write" && (await this.isDirectory(path))) {
        throw new Error(
          `${shown} is a directory, not a file. To create a file inside it, include the file name in file_path.`,
        );
      }
      throw error;
    };
    // Edit and Write start from the verified copy of what was last read or
    // written, when one is kept; the target confirms it by hash on applying.
    const buffers =
      name === "write" || name === "edit" ? await this.fileBuffersFor(path) : undefined;
    // Whether a file exists is always asked of the target.
    const stamped = this.state.reads[path];
    let bytes;
    let buffered = false;
    if (buffers && stamped !== undefined && stamped !== "absent") {
      bytes = await this.fileBufferGet(stamped);
      buffered = bytes !== undefined && bytes.length <= buffers.max_file_size;
    }
    if (!buffered) {
      try {
        bytes = await this.bytes(path, name === "write" || name === "edit", metadata);
      } catch (error) {
        await failed(error);
      }
    }
    if (name === "read") {
      const remember = async (result) => {
        await this.rememberRead(path, hash(bytes));
        await this.fileBufferPut(bytes, await this.fileBuffersFor(path));
        return result;
      };
      const imageTypes = [
        ["89504e470d0a1a0a", "image/png"],
        ["ffd8ff", "image/jpeg"],
        ["47494638", "image/gif"],
      ];
      let mimeType = imageTypes.find(([magic]) => bytes.toString("hex").startsWith(magic))?.[1];
      if (bytes.subarray(0, 4).toString() === "RIFF" && bytes.subarray(8, 12).toString() === "WEBP")
        mimeType = "image/webp";
      // Natively only an extensionless file is sniffed for an image.
      if (mimeType && posix.extname(path) === "") {
        return await remember(await this.localRead(bytes, "", path));
      }
      // As natively, `pages` means nothing for a file not named .pdf.
      const offset = bounded(args.offset, 1, 1, 10000000, "offset") - 1;
      const limit = bounded(args.limit, 2000, 1, 10000, "limit");
      // Read and Edit now agree on BOM-marked UTF-16LE decoding.
      const decoded = textFile(bytes);
      const warning = encodingWarning(bytes, decoded);
      const lines = decoded.text.split("\n");
      const selected = lines.slice(offset, offset + limit);
      const result = selected.map((line, index) => `${offset + index + 1}\t${line}`).join("\n");
      if (Buffer.byteLength(result) > MAX_OUTPUT) {
        throw new Error(
          "Selected lines exceed output limit; request a smaller range" + (large && "." + large),
        );
      }
      return await remember({
        ...text(result, {
          type: "text",
          file: {
            filePath: shown,
            content: selected.join("\n"),
            numLines: selected.length,
            startLine: offset + 1,
            totalLines: lines.length,
          },
        }),
        ...(warning ? { context: [warning] } : {}),
      });
    }
    // Natively an unread file may be written or edited; one read since and
    // changed on disk may not.
    const known = this.state.reads[path];
    // NotebookEdit still requires a Read first, as natively.
    if (name === "notebookedit" && known === undefined) {
      throw new Error("File has not been read yet. Read it first before writing to it.");
    }
    if (bytes && known !== undefined && known !== hash(bytes)) {
      throw new Error(MODIFIED_SINCE_READ);
    }
    let content;
    let notebookResult;
    let written;
    let originalText = null;
    if (bytes && (name === "write" || name === "edit")) {
      const refusal = encodingRefusal(bytes, textFile(bytes));
      if (refusal) throw new Error(refusal);
    }
    if (name === "write") {
      content = checkedString(args.content, "content");
    } else if (name === "edit") {
      // Matched against the file's LF form, the strings as given (a CR in
      // old_string does not match a CRLF file, natively).
      const old = checkedString(args.old_string, "old_string");
      const replacement = checkedString(args.new_string, "new_string");
      if (!bytes) {
        // Natively an empty old_string creates a missing file.
        if (old) throw new Error(`File does not exist: ${shown}`);
        content = replacement;
        written = Buffer.from(content);
      } else {
        const file = textFile(bytes);
        const original = file.text;
        originalText = original;
        if (!old) {
          if (original) {
            throw new Error("Cannot create new file - file already exists.");
          }
          content = replacement;
        } else {
          const count = original.split(old).length - 1;
          if (!count) {
            throw new Error(`String to replace not found in file.\nString: ${old}`);
          }
          if (!args.replace_all && count !== 1) {
            throw new Error(
              `Found ${count} matches of the string to replace, but replace_all is false. To replace all occurrences, set replace_all to true. To replace only one occurrence, please provide more context to uniquely identify the instance.\nString: ${old}`,
            );
          }
          content = args.replace_all
            ? original.split(old).join(replacement)
            : original.replace(old, () => replacement);
        }
        // Back in the file's own encoding and line endings, as natively.
        written = textBytes(content, file);
      }
    } else {
      const notebook = JSON.parse(decode(bytes));
      if (!Array.isArray(notebook.cells)) throw new Error("Invalid notebook");
      const mode = args.edit_mode ?? "replace";
      if (args.cell_type !== undefined && !["code", "markdown"].includes(args.cell_type)) {
        throw new Error("Invalid notebook cell type");
      }
      if (mode === "insert" && args.cell_type === undefined) {
        throw new Error("Inserting a cell requires cell_type");
      }
      const index =
        args.cell_id === undefined
          ? -1
          : notebook.cells.findIndex((cell) => cell.id === args.cell_id);
      if (index < 0 && (mode !== "insert" || args.cell_id !== undefined)) {
        throw new Error("Notebook cell not found");
      }
      notebookResult = {
        new_source: args.new_source,
        cell_id: args.cell_id,
        cell_type: args.cell_type ?? notebook.cells[index]?.cell_type ?? "code",
        language: notebook.metadata?.language_info?.name ?? "",
        edit_mode: mode,
        notebook_path: path,
        original_file: decode(bytes),
      };
      const source = checkedString(args.new_source, "new_source").match(/[^\n]*\n|[^\n]+$/g) ?? [];
      if (mode === "delete") notebook.cells.splice(index, 1);
      else if (mode === "insert") {
        const cell_type = args.cell_type ?? "code";
        notebook.cells.splice(index + 1, 0, {
          id: randomUUID().slice(0, 8),
          cell_type,
          metadata: {},
          source,
          ...(cell_type === "code" ? { outputs: [], execution_count: null } : {}),
        });
      } else if (mode === "replace") {
        const cell = notebook.cells[index];
        cell.source = source;
        cell.cell_type = args.cell_type ?? cell.cell_type;
        if (cell.cell_type === "code") {
          cell.outputs = [];
          cell.execution_count = null;
        } else {
          delete cell.outputs;
          delete cell.execution_count;
        }
      } else throw new Error("Invalid notebook edit mode");
      content = JSON.stringify(notebook, null, 1) + "\n";
    }
    written ??= Buffer.from(content);
    if (written.length > MAX_FILE) {
      throw new Error("Result exceeds file limit");
    }
    let originalFile =
      originalText !== null && Buffer.byteLength(originalText) <= MAX_OUTPUT ? originalText : null;
    if (originalText === null && bytes && bytes.length <= MAX_OUTPUT) {
      try {
        originalFile = decode(bytes);
      } catch {
        // Binary originals cannot have a text diff. Prepare presentation
        // before mutation; an image-to-text Write must not fail after success.
      }
    }
    // The target executor owns bytes and write errors. This is read-before-write
    // protection, not an atomic lock against unrelated host processes.
    this.live(call);
    // An unread file is stamped with what it held before the write: if the
    // write's outcome is lost, a retry finds the file changed and is refused
    // instead of applying the change twice.
    // A file created here is stamped as absent, for the same reason.
    if (known === undefined) {
      await this.rememberRead(path, bytes ? hash(bytes) : "absent");
    }
    const expect = hash(written);
    let committed = false;
    if (
      buffers &&
      written.length <= buffers.max_file_size &&
      (bytes?.length ?? 0) <= buffers.max_file_size
    ) {
      // Replaced as native replaces it (a new inode), and only if the target
      // still holds exactly the bytes this edit started from.
      let base = bytes;
      for (;;) {
        const outcome = await this.fileBufferApply(path, base, written, buffers, call);
        if (outcome?.status === "applied" && outcome.sha256 === expect) {
          committed = true;
          break;
        }
        if (outcome?.status === "conflict") {
          if (outcome.sha256 !== "absent" || base === undefined) {
            throw new Error(MODIFIED_SINCE_READ);
          }
          // Deleted since it was read: natively an Edit cannot read it and
          // a Write creates it again, here by one more compare-and-swap,
          // against its absence.
          if (name === "edit") throw new Error(`File does not exist: ${shown}`);
          base = undefined;
          continue;
        }
        // Failed or unknown: the helper never leaves the file between the
        // two states, so the target's own bytes decide.
        let now;
        try {
          now = await this.bytes(path, true);
        } catch (error) {
          await failed(error);
        }
        const held = now ? hash(now) : "absent";
        if (held === expect) committed = true;
        else if (held !== (base ? hash(base) : "absent")) {
          if (held !== "absent") throw new Error(MODIFIED_SINCE_READ);
          if (name === "edit") throw new Error(`File does not exist: ${shown}`);
          // A Write of a file deleted since its read: created below.
        }
        this.live(call);
        break;
      }
    }
    if (!committed) {
      await this.connection.call("fs/createDirectory", {
        path: pathToFileURL(dirname(path)).href,
        recursive: true,
      });
      // Cancellation can arrive while the directory request is outstanding.
      this.live(call);
      // Rewritten in place: native replaces the file instead (a new inode, so
      // a hard link keeps the old content); the executor offers no rename.
      await this.connection.call("fs/writeFile", {
        path: pathToFileURL(path).href,
        dataBase64: written.toString("base64"),
      });
    }
    await this.rememberRead(path, expect);
    await this.fileBufferPut(written, buffers);
    this.recordLastWrite(path, written, call);
    const native =
      name === "write"
        ? {
            type: bytes ? "update" : "create",
            filePath: shown,
            content,
            originalFile,
            structuredPatch: patch(originalFile, content),
          }
        : name === "edit"
          ? {
              filePath: shown,
              oldString: args.old_string,
              newString: args.new_string,
              originalFile,
              structuredPatch: patch(originalFile, content),
              userModified: false,
              replaceAll: args.replace_all === true,
              // Natively an edit of an unread file says its content is not known.
              ...(known === undefined && bytes ? { contentNotInModelContext: true } : {}),
            }
          : { ...notebookResult, updated_file: content };
    return text(`Updated ${path}`, native);
  }

  /** Record the latest committed workspace write for `/diagnostics` correlation. */
  recordLastWrite(absPath, writtenBytes, call) {
    const root = posix.resolve(this.cwd);
    if (root === "/" || !absPath.startsWith(root + "/")) return;
    const relPath = absPath.slice(root.length + 1);
    if (!relPath || relPath.split("/").includes("..")) return;
    const rev = ++this.writeSeq;
    const expectedLfSha256 = lfSha256(writtenBytes);
    const owner = typeof call?.owner === "string" && call.owner ? call.owner : null;
    const callId = typeof call?.id === "string" && call.id ? call.id : null;
    const turnNonce = typeof call?.turnNonce === "string" && call.turnNonce ? call.turnNonce : null;
    const receipt = { absPath, relPath, expectedLfSha256, rev, owner, callId, turnNonce };
    this.lastWrites.delete(relPath);
    if (this.lastWrites.size >= 256) {
      this.lastWrites.delete(this.lastWrites.keys().next().value);
    }
    this.lastWrites.set(relPath, receipt);
    if (callId) {
      this.writesByCallId.delete(callId);
      if (this.writesByCallId.size >= 256) {
        this.writesByCallId.delete(this.writesByCallId.keys().next().value);
      }
      this.writesByCallId.set(callId, receipt);
    }
  }

  /** Look up the latest committed workspace write receipt for a worktree-relative path. */
  lastWriteFor(relPath) {
    if (typeof relPath !== "string" || !relPath) return null;
    return this.lastWrites.get(relPath) ?? null;
  }

  /** Look up the write receipt committed by a specific tool call ID. */
  writeForCallId(callId) {
    if (typeof callId !== "string" || !callId) return null;
    return this.writesByCallId.get(callId) ?? null;
  }

  // Native snapshots the user's login shell once at startup (rc file,
  // options, functions, aliases, PATH) and sources it before every command.
  // This is the target user's equivalent, from the same generator steps.
  startSnapshot() {
    this.shellSnapshot = (async () => {
      const file = posix.join(
        this.home() ?? "/",
        ".cache",
        "cowboy",
        "shell",
        `snapshot-${this.state.binding.slice(0, 24)}.sh`,
      );
      const result = await this.command(
        [
          this.shell,
          "-l",
          "-c",
          this.shell.endsWith("/zsh") ? ZSH_SNAPSHOT : BASH_SNAPSHOT,
          this.shell,
          file,
        ],
        10000,
      ).catch(() => undefined);
      // Without one, commands still run, as native's do.
      return result?.exitCode === 0 ? file : undefined;
    })();
  }

  // Native's command shape: `eval` in an `&&` list (so `set -e` cannot end
  // the wrapper early), stdin from /dev/null, extglob off, one merged output
  // stream, and the final directory recorded only on success.
  shellCommand(command, cwdFile, snapshot) {
    const lines = [];
    if (snapshot) {
      lines.push(`. ${shellLiteral(snapshot)} 2>/dev/null || true`);
    }
    // As native 2.1.346: builtins (a snapshot function cannot shadow them)
    // turn extglob and failglob off in bash, or the matching glob options
    // off in zsh,
    // where 2.1.328 also stops `=cmd` expanding to a command's path.
    // `|| true` keeps an ERR_EXIT option from the snapshot from ending the
    // wrapper on the other shell's missing builtin.
    lines.push(
      "{ \\builtin shopt -u extglob failglob || \\builtin setopt NO_EXTENDED_GLOB NO_BARE_GLOB_QUAL" +
        " NO_BRACE_CCL NO_MAGIC_EQUAL_SUBST NO_RC_QUOTES NO_EQUALS; } >/dev/null 2>&1 || true",
    );
    const cwd = this.state.shellCwd;
    if (cwd && cwd !== this.cwd) {
      lines.push(`cd -- ${shellLiteral(cwd)} 2>/dev/null || cd -- ${shellLiteral(this.cwd)}`);
    }
    // As natively, Bash first loads what project hooks wrote to
    // CLAUDE_ENV_FILE; only sessions with project hooks have one.
    if (this.hookEnvironment) {
      const file = shellLiteral(this.envFile());
      lines.push(`if [ -f ${file} ]; then . ${file}; fi`);
    }
    // The project's own tools, for this agent command only: nothing that
    // builds a prompt ever sources them. Last, because both files above may
    // set PATH; any other variable they set wins.
    const activation = this.connection.projectEnvironment?.activation;
    if (activation) {
      const file = shellLiteral(activation);
      lines.push(`if [ -r ${file} ]; then . ${file}; fi`);
    }
    if (cwdFile) {
      lines.push(`(umask 077 && mkdir -p -- ${shellLiteral(posix.dirname(cwdFile))}) 2>/dev/null`);
    }
    lines.push("exec 2>&1");
    lines.push(
      `eval ${shellLiteral(command)} < /dev/null` +
        (cwdFile ? ` && pwd -P >| ${shellLiteral(cwdFile)}` : ""),
    );
    return lines.join("\n");
  }

  // Whether the kernel killed part of a failed command for lack of memory.
  // Only the keeper's kernel counters answer; the exit status proves nothing.
  async outOfMemory(processId) {
    if (!this.connection.projectEnvironment?.limited) return "";
    const reply = await this.connection
      .call("matrix/outOfMemory", { processId }, { timeoutMs: 3000 })
      .catch(() => undefined);
    return eventText(reply?.event, "workload_out_of_memory");
  }

  async queryClosedPaths(asked) {
    if (!this.connection.isolated) return "";
    if (!asked.denied.length && !asked.read_only.length) return "";
    const reply = await this.connection
      .call("matrix/closedPaths", asked, { timeoutMs: 3000 })
      .catch(() => undefined);
    return eventText(reply?.event, "path_closed_by_isolation");
  }

  // Whether an isolated session's own view refused a file tool's target path.
  async closedFilePath(name, path, error) {
    if (!this.connection.isolated || !path || !remotePathRefusal(error, name)) return "";
    const asked =
      name === "read" ? { denied: [path], read_only: [] } : { denied: [path], read_only: [path] };
    return await this.queryClosedPaths(asked);
  }

  // Whether an isolated session's own view refused a path that a failed
  // command names. The output only says which paths to ask the keeper about.
  async closedPath(output) {
    if (!this.connection.isolated) return "";
    const named = (reason) =>
      [
        ...new Set(
          output
            .split("\n", 4096)
            .filter((line) => line.includes(reason) && line.length < 8192)
            // The refused path is the last one: a shell names itself first.
            .map((line) => line.match(/(?<![^\s'"`(=])\/[^\s'"`:)]*/g)?.at(-1))
            .filter(Boolean),
        ),
      ].slice(0, 16);
    return await this.queryClosedPaths({
      denied: named("Permission denied"),
      read_only: named("Read-only file system"),
    });
  }

  // The directory a successful command ended in persists for later commands
  // when it is inside the project; elsewhere native resets it and says so.
  async settleShellDirectory(cwdFile, reported) {
    const next =
      reported ?? (await this.bytes(cwdFile, true).catch(() => undefined))?.toString("utf8").trim();
    if (!next?.startsWith("/")) return "";
    this.projectPhysical ??= this.command([
      this.shell,
      "-c",
      'cd -- "$1" && pwd -P',
      this.shell,
      this.cwd,
    ]).then((result) => result.output.trim());
    const project = await this.projectPhysical.catch(() => this.cwd);
    const relative = posix.relative(project, next);
    const inside =
      relative === "" ||
      (relative !== ".." && !relative.startsWith("../") && !posix.isAbsolute(relative));
    const cwd = inside ? next : this.cwd;
    if (this.state.shellCwd !== cwd) {
      await this.save(() => {
        const previous = this.state.shellCwd;
        this.state.shellCwd = cwd;
        return () => (this.state.shellCwd = previous);
      });
    }
    return inside ? "" : `Shell cwd was reset to ${this.cwd}`;
  }

  // A large output is kept whole in a private target file the model can Read,
  // as native keeps it in its tool-results directory.
  async persistOutput(id, output, result) {
    const directory = posix.join(
      this.home() ?? "/",
      ".cache",
      "cowboy",
      "tool-results",
      this.state.binding.slice(0, 24),
    );
    await this.privateDirectory(directory);
    const path = posix.join(directory, `${id}.txt`);
    let bytes = Buffer.from(output);
    const cut = bytes.length > MAX_PERSISTED;
    if (cut) {
      bytes = Buffer.from(decodeOutput(bytes.subarray(0, MAX_PERSISTED)).text);
    }
    await this.connection.call("fs/writeFile", {
      path: pathToFileURL(path).href,
      dataBase64: bytes.toString("base64"),
    });
    return (
      persistedOutput(path, output) +
      (cut
        ? "\n[The saved output stops at 4 MiB.]"
        : result.closed && result.output_limit
          ? `\n[Output limit reached; read ${TASK_OUTPUT_PREFIX}${id} for more.]`
          : "")
    );
  }

  bashResult(result) {
    const progress = result.closed
      ? `Exit code: ${result.exitCode}`
      : `Command is still running. Task id: ${result.task_id}\nRead output: ${TASK_OUTPUT_PREFIX}${result.task_id}`;
    return {
      stdout:
        result.output +
        (result.output && !result.output.endsWith("\n") ? "\n" : "") +
        progress +
        (result.output_limit
          ? `\n[Output limit reached; read ${TASK_OUTPUT_PREFIX}${result.task_id} for more.]`
          : ""),
      stderr: "",
      interrupted: false,
    };
  }

  // `call` names the native tool use and, for a subagent, its agentId. The
  // identity lets an abandoned call cancel exactly the processes it started.
  async nativeCall(name, args, call = {}) {
    if (call.id) this.callEntry(call.id, call.owner);
    try {
      return await this.dispatch(name, args, call);
    } finally {
      if (call.id) {
        // Native can still discard this result (an abandoned call). Keep its
        // processes cancellable briefly so a background start is not orphaned.
        const entry = this.calls.get(call.id);
        this.calls.delete(call.id);
        if (entry?.processes.size && !entry.cancelled) {
          this.completedCalls.set(call.id, entry);
          setTimeout(() => this.completedCalls.delete(call.id), 60000).unref();
          while (this.completedCalls.size > 1024) {
            this.completedCalls.delete(this.completedCalls.keys().next().value);
          }
        }
      }
    }
  }

  live(call) {
    if (call?.id && this.calls.get(call.id)?.cancelled) {
      throw new Error("Tool call was cancelled before it changed the target");
    }
  }

  callEntry(id, owner) {
    let entry = this.calls.get(id);
    if (!entry) {
      entry = { cancelled: false, processes: new Set() };
      this.calls.set(id, entry);
    }
    entry.owner ??= owner;
    return entry;
  }

  beginPendingCall(id, owner) {
    if (id) this.callEntry(id, owner);
  }

  isCallCancelled(id) {
    return Boolean(id && this.calls.get(id)?.cancelled);
  }

  releasePendingCall(id) {
    if (id) this.calls.delete(id);
  }

  // Native Claude abandoned this call. Unlike an interrupt, this stops only
  // its own processes; a background start whose handle was never delivered
  // would otherwise be unobservable. Returns ids still awaiting confirmation.
  async cancelCall(id, { create = true } = {}) {
    const entry = this.completedCalls.get(id) ?? (create ? this.callEntry(id) : this.calls.get(id));
    if (!entry) return [];
    this.completedCalls.delete(id);
    entry.cancelled = true;
    const ids = [...entry.processes];
    return ids.length ? await this.cancelTasks(ids) : [];
  }

  // Native discarded a settled result. Only a recently completed call that
  // started processes is still tracked; anything else needs no cancellation.
  async cancelDiscarded(id) {
    return this.completedCalls.has(id) ? await this.cancelCall(id) : [];
  }

  // A stopped native agent no longer awaits the calls it left in flight.
  // Cancel them all, rather than relying on each held hook's abort signal.
  async cancelOwner(agentId) {
    const ids = [...this.calls].filter(([, entry]) => entry.owner === agentId).map(([id]) => id);
    return (await Promise.all(ids.map((id) => this.cancelCall(id)))).flat();
  }

  async registerAgent({ agentId, toolUseId, owner, outputFile }) {
    if (
      !AGENT_ID.test(agentId) ||
      !AGENT_ID.test(toolUseId) ||
      (owner !== null && !AGENT_ID.test(owner)) ||
      typeof outputFile !== "string" ||
      !posix.isAbsolute(outputFile) ||
      outputFile.length > 4096
    )
      throw new Error("Invalid native agent registration");
    await this.save(() => {
      const previous = this.state.agents[agentId];
      const agents = { ...this.state.agents };
      delete agents[agentId];
      agents[agentId] = {
        owner,
        toolUseId,
        outputFile,
        incarnation: this.incarnation,
        status: "running",
        answer: null,
        completions: previous?.completions ?? 0,
      };
      // Oldest registrations expire first; their handles then report unknown.
      for (const id of Object.keys(agents)) {
        if (Object.keys(agents).length <= MAX_AGENTS) break;
        delete agents[id];
      }
      const before = this.state.agents;
      this.state.agents = agents;
      return () => (this.state.agents = before);
    });
  }

  // A subagent turn ended (native turn.complete). The same agent may be
  // continued and complete again; the latest outcome replaces the previous.
  async completeAgent({ agentId, answer, reason, isAborted }) {
    if (
      !Object.hasOwn(this.state.agents, agentId) ||
      typeof answer !== "string" ||
      typeof reason !== "string" ||
      reason.length > 128 ||
      typeof isAborted !== "boolean"
    )
      return false;
    const bytes = Buffer.from(answer);
    const bounded =
      bytes.length > MAX_OUTPUT
        ? decodeOutput(bytes.subarray(0, MAX_OUTPUT)).text + "\n[Answer truncated at 64 KiB.]"
        : answer;
    await this.save(() => {
      const before = this.state.agents;
      const agents = { ...before };
      const { answerExpired: _expired, ...previous } = agents[agentId];
      agents[agentId] = {
        ...previous,
        incarnation: this.incarnation,
        status: isAborted ? "stopped" : reason === "answer" ? "completed" : "failed",
        reason,
        answer: bounded,
        completions: previous.completions + 1,
      };
      // Keep registrations, but drop the oldest recorded answers (this one
      // last) to bound the state file. Completion notifications delivered them.
      const others = Buffer.byteLength(JSON.stringify({ ...this.state, agents: {} }));
      let size = Buffer.byteLength(JSON.stringify(agents));
      for (const id of [...Object.keys(agents).filter((id) => id !== agentId), agentId]) {
        if (size <= MAX_AGENT_STATE && others + size <= AGENT_STATE_BUDGET) {
          break;
        }
        if (agents[id].answer === null) continue;
        size -= Buffer.byteLength(JSON.stringify(agents[id].answer));
        agents[id] = { ...agents[id], answer: null, answerExpired: true };
      }
      this.state.agents = agents;
      return () => (this.state.agents = before);
    });
    if (isAborted) await this.cancelOwner(agentId);
    return true;
  }

  // SendMessage continued the agent in this process. Its previous outcome is
  // no longer current; an exit before the next completion must not revive it.
  async resumeAgent(agentId) {
    if (!Object.hasOwn(this.state.agents, agentId)) return false;
    await this.save(() => {
      const before = this.state.agents;
      const { answerExpired: _expired, ...previous } = before[agentId];
      this.state.agents = {
        ...before,
        [agentId]: {
          ...previous,
          incarnation: this.incarnation,
          status: "running",
          answer: null,
        },
      };
      return () => (this.state.agents = before);
    });
    return true;
  }

  // How long ago an agent last heard from the model and the context that
  // request carried, from the tail of its native transcript, so both survive a
  // restarted session. Null when the transcript does not say.
  async agentIdle(agentId) {
    if (typeof agentId !== "string" || !Object.hasOwn(this.state.agents, agentId)) return null;
    let file;
    try {
      file = await open(this.state.agents[agentId].outputFile, "r");
      const { size } = await file.stat();
      const length = Math.min(size, AGENT_TAIL);
      const { buffer, bytesRead } = await file.read(Buffer.alloc(length), 0, length, size - length);
      const rows = buffer.toString("utf8", 0, bytesRead).split("\n");
      for (const row of rows.reverse()) {
        if (!row.includes('"assistant"')) continue;
        let entry;
        try {
          entry = JSON.parse(row);
        } catch {
          continue; // The tail can start inside a row.
        }
        if (entry.type !== "assistant") continue;
        const usage = entry.message?.usage;
        const counts = [
          usage?.input_tokens,
          usage?.cache_read_input_tokens ?? 0,
          usage?.cache_creation_input_tokens ?? 0,
        ];
        const idleMs = Date.now() - Date.parse(entry.timestamp);
        // The newest answer decides; an older one would overstate the idle time.
        if (!counts.every((n) => Number.isSafeInteger(n) && n >= 0) || !Number.isFinite(idleMs))
          return null;
        const contextTokens = counts.reduce((sum, n) => sum + n, 0);
        // Native writes its own notices as answers with zero usage.
        if (contextTokens > 0) return { idleMs, contextTokens };
      }
      return null;
    } catch {
      return null;
    } finally {
      await file?.close();
    }
  }

  // Runtime-local native output files, for exact locator projection only.
  agentLocators() {
    return Object.fromEntries(
      Object.entries(this.state.agents).map(([id, agent]) => [id, agent.outputFile]),
    );
  }

  // The native output file is the child's raw JSONL transcript; it carries
  // runtime paths and environment. Only the recorded final answer is read.
  agentOutput(handle) {
    const id = handle.slice(AGENT_OUTPUT_PREFIX.length);
    const agent =
      AGENT_ID.test(id) && Object.hasOwn(this.state.agents, id) ? this.state.agents[id] : undefined;
    if (!agent) {
      return { deny: "Agent output does not belong to this session" };
    }
    let content;
    if (agent.status === "running") {
      content =
        agent.incarnation === this.incarnation
          ? "The agent is still running. Its completion notification delivers its final answer; partial output is not available in this execution environment."
          : "The Claude process that ran this agent ended before the agent reported completion. No final answer was recorded.";
    } else if (agent.answerExpired) {
      content = `The agent ${agent.status}. Its answer was delivered in the completion notification and is no longer retained.`;
    } else if (agent.status === "completed") content = agent.answer;
    else {
      content =
        `The agent ${
          agent.status === "stopped" ? "was stopped" : `ended (${agent.reason})`
        } before completing.` + (agent.answer ? `\nLast answer:\n${agent.answer}` : "");
    }
    const lines = content.split("\n").length;
    return {
      result: {
        type: "text",
        file: {
          filePath: handle,
          content,
          numLines: lines,
          startLine: 1,
          totalLines: lines,
        },
      },
    };
  }

  async dispatch(name, args, call) {
    if (!NATIVE_TOOLS.includes(name)) {
      return { deny: "Tool is not available in this execution environment" };
    }
    if (name === "Read" && args.file_path?.startsWith(AGENT_OUTPUT_PREFIX)) {
      return this.agentOutput(args.file_path);
    }
    if (name === "Read" && args.file_path?.startsWith(TASK_OUTPUT_PREFIX)) {
      const id = args.file_path.slice(TASK_OUTPUT_PREFIX.length);
      if (this.state.jobs[id]?.privateHook) {
        return { deny: `Unknown task: ${id}` };
      }
      const result = await this.call("taskoutput", {
        task_id: id,
        timeout: 10000,
      });
      if (result.isError) return { deny: result.content[0].text };
      const output = this.bashResult(JSON.parse(result.content[0].text)).stdout;
      return {
        result: {
          type: "text",
          file: {
            filePath: args.file_path,
            content: output,
            numLines: output.split("\n").length,
            startLine: 1,
            totalLines: output.split("\n").length,
          },
        },
      };
    }
    const result = await this.call(name.toLowerCase(), args, call);
    if (result.isError) return { deny: result.content[0].text };
    if (!result.native) {
      return {
        deny: "Target result unavailable; inspect state before repeating a mutation",
      };
    }
    // A command left running is named, so its completion can be notified.
    if (result.task) return { result: result.native, task: result.task };
    const answer = {
      result: result.native,
      ...(result.context ? { context: result.context } : {}),
      // A command still running whose output has no task notification.
      ...(result.running ? { running: true } : {}),
      ...(result.localRead ? { localRead: result.localRead, localTarget: result.localTarget } : {}),
    };
    // As natively (2.1.296, measured), a Read, Write or Edit below the working
    // directory brings the instruction files of the directories in between,
    // once each.
    if (["Read", "Write", "Edit"].includes(name)) {
      const nested = await this.nestedFor(this.path(args.file_path), call?.owner ?? null);
      // A failed load is said, not shown as the absence of instructions.
      if (nested === null) {
        return { ...answer, instructions: { unavailable: true } };
      }
      if (nested.length) return { ...answer, instructions: nested };
    }
    return answer;
  }

  async bindTaskMirror({ id, nativeTaskId, toolUseId, ownerSessionId }) {
    const valid = /^[a-zA-Z0-9_-]{1,256}$/;
    if (
      ![nativeTaskId, toolUseId, ownerSessionId].every(
        (value) => typeof value === "string" && valid.test(value),
      )
    ) {
      throw new Error("Invalid native task identity");
    }
    const keeperSession = this.connection.sessionId;
    const keeperIncarnation = this.binding.environment?.incarnation;
    if (!keeperSession || !keeperIncarnation) {
      throw new Error("Target keeper lifetime is unavailable");
    }
    await this.save(() => {
      const previous = this.state.jobs[id];
      if (
        !Object.hasOwn(this.state.jobs, id) ||
        !previous ||
        previous.ephemeral ||
        previous.privateHook
      ) {
        throw new Error("Background task does not belong to this session");
      }
      const identity = {
        nativeTaskId,
        toolUseId,
        ownerSessionId,
        keeperSession,
        keeperIncarnation,
      };
      if (previous.mirror) {
        const same = Object.entries(identity).every(
          ([key, value]) => previous.mirror[key] === value,
        );
        if (!same) throw new Error("Conflicting native task identity");
        return;
      }
      const previousGeneration = this.state.mirrorGeneration;
      const generation = (previousGeneration ?? 0) + 1;
      this.state.mirrorGeneration = generation;
      this.state.jobs[id] = {
        ...previous,
        mirror: { ...identity, ownerEpoch: this.incarnation, generation },
      };
      return () => {
        this.state.jobs[id] = previous;
        this.state.mirrorGeneration = previousGeneration;
      };
    });
    await this.notifyTaskCancellation(id);
  }

  verifyKeeperTask({ id, owner, generation }) {
    const job = this.state.jobs[id];
    const mirror = job?.mirror;
    if (
      this.readOnly ||
      !mirror ||
      !Number.isSafeInteger(generation) ||
      mirror.generation !== generation ||
      mirror.ownerSessionId !== owner ||
      mirror.ownerEpoch !== this.incarnation ||
      mirror.keeperSession !== this.connection.sessionId ||
      mirror.keeperIncarnation !== this.binding.environment?.incarnation
    ) {
      throw new Error("The target task assignment is unavailable");
    }
    return job;
  }

  async keeperTaskList(owner) {
    const tasks = [];
    if (this.readOnly) return { fresh: true, tasks };
    let fresh =
      (!this.connection.closed && !this.connection.connecting) ||
      (Boolean(this.lostKeeperSession) && this.lostKeeperSession === this.connection.sessionId);
    for (const [id, job] of Object.entries(this.state.jobs)) {
      const generation = job.mirror?.generation;
      if (job.mirror?.ownerSessionId !== owner || generation === undefined) continue;
      if (tasks.length >= 24) break;
      let status = "running";
      let canStop = false;
      if (job.terminationCause === "natural_exit") {
        status = "done";
      } else if (job.terminationCause === "lifetime_lost") {
        status = "interrupted";
      } else if (job.nativeStopAcknowledged) {
        status = "stopped";
      } else if (job.stopped) {
        status = "stopping";
        try {
          this.verifyKeeperTask({ id, owner, generation });
          canStop = job.targetExitConfirmed === true && !job.nativeEnded;
        } catch {
          fresh = false;
        }
      } else if (this.lostKeeperSession === job.mirror.keeperSession) {
        fresh = false;
      } else {
        try {
          this.verifyKeeperTask({ id, owner, generation });
          if (this.connection.closed || this.connection.connecting) {
            throw new Error("Target connection is unavailable");
          }
          const result = await this.connection.call(
            "process/read",
            {
              processId: id,
              afterSeq: null,
              maxBytes: 1,
              waitMs: 0,
            },
            { timeoutMs: 1000 },
          );
          canStop = result.closed === false && result.exited === false;
          if (result.closed) status = "done";
        } catch {
          fresh = false;
        }
      }
      if (this.state.jobs[id] !== job) {
        fresh = false;
        canStop = false;
      }
      tasks.push({
        task_id: id,
        entity_type: "terminal",
        assignment_generation: generation,
        can_cancel_terminal: canStop && !job.nativeEnded,
        status,
        title: "Remote Bash",
        outcome: null,
      });
    }
    return { fresh, tasks };
  }

  async stopKeeperTask(target) {
    await this.saves;
    const job = this.verifyKeeperTask(target);
    if (
      job.nativeEnded ||
      job.terminationCause === "natural_exit" ||
      job.terminationCause === "lifetime_lost" ||
      (!job.stopped && this.lostKeeperSession === job.mirror.keeperSession)
    ) {
      throw new Error("This task already ended");
    }
    const { id } = target;
    if (!job.nativeStopAcknowledged) {
      await this.cancelTasks([id]);
      if (!this.state.jobs[id]?.targetExitConfirmed) {
        await this.collect(id, 6000).catch(() => {});
        await this.reconcileCancellation(id);
      }
    }
    await this.saves;
    const current = this.verifyKeeperTask(target);
    const { nativeTaskId } = current.mirror;
    // The launcher may have completed the same stop during reconciliation.
    // An acknowledged stop of this exact assignment is an idempotent receipt.
    if (current.nativeEnded) throw new Error("This task already ended");
    if (!["confirmed_cancelled", "acknowledged"].includes(this.taskMirrorState(id, nativeTaskId))) {
      throw new Error("Target exit is unconfirmed");
    }
    return nativeTaskId;
  }

  nativeKeeperStopTarget(nativeTaskId) {
    if (this.readOnly || typeof nativeTaskId !== "string") return;
    for (const [id, job] of Object.entries(this.state.jobs)) {
      if (
        !job.nativeEnded &&
        ["confirmed_cancelled", "acknowledged"].includes(this.taskMirrorState(id, nativeTaskId))
      )
        return { id, nativeTaskId };
    }
  }

  taskMirrorState(id, nativeTaskId) {
    const job = this.state.jobs[id];
    if (
      !job?.mirror ||
      job.mirror.nativeTaskId !== nativeTaskId ||
      job.mirror.ownerEpoch !== this.incarnation ||
      job.mirror.keeperSession !== this.connection.sessionId ||
      job.mirror.keeperIncarnation !== this.binding.environment?.incarnation
    )
      return "unconfirmed";
    if (job.terminationCause !== "owner_cancelled") return "unconfirmed";
    if (!job.targetExitConfirmed) return "cancel_requested";
    return job.nativeStopAcknowledged ? "acknowledged" : "confirmed_cancelled";
  }

  async notifyTaskCancellation(id) {
    if (!this.onTaskExitConfirmed) return;
    // A queued save may already be applying its update. Check the committed
    // state, including a concurrent deadline whose write could roll back.
    await this.saves;
    const job = this.state.jobs[id];
    const nativeTaskId = job?.mirror?.nativeTaskId;
    if (
      !this.readOnly &&
      nativeTaskId &&
      !job.nativeEnded &&
      this.taskMirrorState(id, nativeTaskId) === "confirmed_cancelled"
    ) {
      this.onTaskExitConfirmed?.({ id, nativeTaskId });
    }
  }

  async acknowledgeTaskMirrorStop(id, nativeTaskId) {
    await this.save(() => {
      const previous = this.state.jobs[id];
      const state = this.taskMirrorState(id, nativeTaskId);
      if (state === "acknowledged") return;
      if (state !== "confirmed_cancelled") throw new Error("Target termination is unconfirmed");
      this.state.jobs[id] = { ...previous, nativeStopAcknowledged: true };
      return () => (this.state.jobs[id] = previous);
    });
  }

  // A native deadline is already a native stop receipt, but not a target
  // exit receipt. Record it atomically with the target cancellation intent.
  async stopAtNativeDeadline(id) {
    if (!this.state.jobs[id]) return false;
    if (!this.state.jobs[id].mirror) {
      // Keep the ordinary cancellation contract for unmirrored commands.
      return !(await this.cancelTasks([id])).length;
    }
    await this.save(() => {
      const previous = this.state.jobs[id];
      if (!previous?.mirror) return;
      let job = { ...previous, nativeEnded: "deadline" };
      if (
        !job.stopped &&
        (this.lostKeeperSession === job.mirror.keeperSession ||
          job.terminationCause === "lifetime_lost")
      ) {
        job = this.keeperLifetimeEnd(job);
      } else if (!job.stopped && (job.closed || job.ended) && !job.terminationCause) {
        job.terminationCause = "natural_exit";
      } else if (
        job.terminationCause !== "natural_exit" &&
        job.terminationCause !== "lifetime_lost"
      ) {
        job = {
          ...job,
          stopped: true,
          terminationCause: "owner_cancelled",
          cancelRequested: !job.targetExitConfirmed,
        };
      }
      this.state.jobs[id] = job.targetExitConfirmed ? this.confirmCancellation(job) : job;
      return () => (this.state.jobs[id] = previous);
    });
    await this.reconcileCancellation(id);
    this.scheduleCancellations();
    const job = this.state.jobs[id];
    return (
      job?.targetExitConfirmed === true ||
      job?.terminationCause === "natural_exit" ||
      job?.terminationCause === "lifetime_lost"
    );
  }

  orphanedStoppedMirror(job) {
    return (
      job.stopped &&
      job.mirror &&
      !job.nativeStopAcknowledged &&
      job.mirror.ownerEpoch !== this.incarnation &&
      job.terminationCause !== "natural_exit" &&
      job.terminationCause !== "lifetime_lost"
    );
  }

  confirmCancellation(job) {
    return {
      ...job,
      cancelRequested: false,
      targetExitConfirmed: true,
      // This native process cannot acknowledge a predecessor's task. The
      // exact target exit proof still has to precede the terminal report.
      ...(this.orphanedStoppedMirror(job) ? { terminationCause: "lifetime_lost" } : {}),
      ...(job.nativeEnded ? { nativeStopAcknowledged: true } : {}),
    };
  }

  async resumeStoppedMirrors() {
    const ids = Object.keys(this.state.jobs).filter((id) =>
      this.orphanedStoppedMirror(this.state.jobs[id]),
    );
    if (!ids.length) return;
    await this.save(() => {
      const previous = new Map();
      for (const id of ids) {
        const job = this.state.jobs[id];
        if (!job || !this.orphanedStoppedMirror(job)) continue;
        previous.set(id, job);
        // Older cursor saves could have lost both the cause and the pending
        // intent. Restore them, but do not infer proof from a stopped bit.
        this.state.jobs[id] = job.targetExitConfirmed
          ? this.confirmCancellation(job)
          : { ...job, cancelRequested: true, terminationCause: "owner_cancelled" };
      }
      return () => {
        for (const [id, job] of previous) this.state.jobs[id] = job;
      };
    });
  }

  async cancelForeground() {
    return await this.cancelTasks([...this.foreground]);
  }

  async cancelTasks(ids) {
    // Persist intent before touching the target. A lost start reply does not
    // prove non-admission, and must not remove the original cancellation ID.
    await this.save(() => {
      const previous = new Map();
      for (const id of ids) {
        const job = this.state.jobs[id];
        // An ended command's leftover processes are not its to stop.
        if (
          !job ||
          job.closed ||
          job.ended ||
          job.targetExitConfirmed ||
          job.terminationCause === "natural_exit" ||
          job.terminationCause === "lifetime_lost" ||
          (job.mirror && !job.stopped && this.lostKeeperSession === job.mirror.keeperSession)
        )
          continue;
        previous.set(id, job);
        // `stopped` stays: a stopped command's end is not a completion.
        this.state.jobs[id] = {
          ...job,
          cancelRequested: true,
          stopped: true,
          terminationCause: "owner_cancelled",
        };
      }
      return () => {
        for (const [id, job] of previous) this.state.jobs[id] = job;
      };
    });
    await Promise.all(
      ids.map(async (id) => {
        // Existing tasks stop immediately; pending starts settle independently.
        await this.startingForeground.get(id)?.catch(() => {});
        await this.reconcileCancellation(id);
      }),
    );
    this.scheduleCancellations();
    return ids.filter((id) => this.state.jobs[id]?.cancelRequested);
  }

  // A background command's waiter: observe how it ends, then retain its
  // output for the handle (see retainFinished).
  async waitTask(id, afterSeq, holdMs, requireMirror = false) {
    const job = this.state.jobs[id];
    if (
      requireMirror &&
      (!job?.mirror ||
        job.mirror.keeperSession !== this.connection.sessionId ||
        job.mirror.keeperIncarnation !== this.binding.environment?.incarnation)
    ) {
      return { unavailable: true };
    }
    const keeperLost = () =>
      requireMirror &&
      (this.lostKeeperSession === job.mirror.keeperSession ||
        this.state.jobs[id]?.terminationCause === "lifetime_lost");
    let result;
    if (!keeperLost()) {
      try {
        result = await this.observeTask(id, afterSeq, holdMs);
      } catch (error) {
        if (!keeperLost()) throw error;
      }
    }
    if (!result?.closed && keeperLost()) return await this.finishKeeperLifetime(id, job.mirror);
    if (!result.closed) return result;
    let naturalExit = false;
    await this.save(() => {
      const previous = this.state.jobs[id];
      if (!previous || previous.stopped || previous.terminationCause === "owner_cancelled") return;
      naturalExit = true;
      if (previous.terminationCause === "natural_exit") return;
      this.state.jobs[id] = { ...previous, terminationCause: "natural_exit" };
      return () => (this.state.jobs[id] = previous);
    });
    if (!naturalExit) return { stopped: true };
    await this.retainFinished(id).catch(() => {});
    return requireMirror ? { ...result, terminationCause: "natural_exit" } : result;
  }

  keeperLifetimeEnd(job) {
    if (job.terminationCause === "natural_exit") return job;
    if (job.terminationCause === "owner_cancelled") {
      if (
        job.targetExitConfirmed &&
        !job.cancelRequested &&
        (!job.nativeEnded || job.nativeStopAcknowledged) &&
        !this.orphanedStoppedMirror(job)
      )
        return job;
      return this.confirmCancellation(job);
    }
    if (
      job.terminationCause === "lifetime_lost" &&
      (!job.nativeEnded || (job.targetExitConfirmed && job.nativeStopAcknowledged))
    )
      return job;
    const ended = { ...job, closed: true, exitCode: 125, terminationCause: "lifetime_lost" };
    return job.nativeEnded ? this.confirmCancellation(ended) : ended;
  }

  async finishKeeperLifetime(id, mirror) {
    let result = { unavailable: true };
    await this.save(() => {
      const previous = this.state.jobs[id];
      if (previous?.mirror !== mirror || previous.terminationCause === "natural_exit") return;
      if (previous.terminationCause === "owner_cancelled") {
        // The exact Target lifetime is gone. A current cancelled waiter still
        // needs its native stop, unless native already ended it.
        result = { stopped: true };
      } else {
        result = { closed: true, exitCode: 125, terminationCause: "lifetime_lost" };
      }
      const ended = this.keeperLifetimeEnd(previous);
      if (ended === previous) return;
      this.state.jobs[id] = ended;
      return () => (this.state.jobs[id] = previous);
    });
    await this.notifyTaskCancellation(id);
    return result;
  }

  // The executor forgets a finished process about 15 minutes after it
  // completes. A completion notice can reach the model later than that (it
  // waits for a busy turn), and its handle then failed with an unknown
  // process. Read what the command printed as soon as it ends and keep it
  // runtime-local until the handle is read; output past the read limit
  // stays on the target as before.
  async retainFinished(id) {
    const job = this.state.jobs[id];
    if (!job || job.retained || job.endRead || job.stopped) return;
    const result = await this.collect(id, 2000);
    const directory = join(dirname(this.statePath), "retained-output");
    await mkdir(directory, { recursive: true, mode: 0o700 });
    const file = join(directory, encodeURIComponent(id));
    await writeFile(file, result.output, { mode: 0o600 });
    await this.save(() => {
      const previous = this.state.jobs[id];
      if (!previous) return;
      this.state.jobs[id] = {
        ...previous,
        retained: {
          file,
          output_limit: result.output_limit,
          drained: result.closed && !result.output_limit,
        },
      };
      return () => (this.state.jobs[id] = previous);
    });
  }

  async takeRetained(id) {
    const job = this.state.jobs[id];
    const { file, output_limit, drained } = job.retained;
    const output = await readFile(file, "utf8").catch(() => "");
    await this.save(() => {
      const previous = this.state.jobs[id];
      if (!previous) return;
      const { retained: _retained, ...rest } = previous;
      // Fully drained output leaves nothing for the target to answer.
      this.state.jobs[id] = drained ? { ...rest, endRead: true } : rest;
      return () => (this.state.jobs[id] = previous);
    });
    await rm(file, { force: true }).catch(() => {});
    return {
      output,
      exited: job.exited ?? true,
      closed: job.closed ?? true,
      exitCode: job.exitCode,
      task_id: id,
      output_limit,
    };
  }

  // How a command left running ends, observed for its completion notice
  // without consuming the output its handle reads. `afterSeq` is the
  // watcher's own position.
  async observeTask(id, afterSeq, holdMs) {
    const deadline = Date.now() + holdMs;
    // Output that may begin the end line, with the chunks it came from, so
    // the next wait reads them again.
    let held = "";
    let from = [];
    for (;;) {
      const job = this.state.jobs[id];
      if (!job) return { gone: true };
      if (job.stopped) return { stopped: true };
      if (job.closed) return { closed: true, exitCode: job.exitCode ?? null };
      // A held background command waits on its output notifications rather
      // than a read every second for as long as it runs.
      const result = await this.notifiedRead(
        id,
        Math.max(1, Math.min(10000, deadline - Date.now())),
        () =>
          this.connection.call("process/read", {
            processId: id,
            afterSeq,
            maxBytes: 65536,
            waitMs: 0,
          }),
      );
      afterSeq = result.chunks.at(-1)?.seq ?? afterSeq;
      if (this.state.jobs[id]?.stopped) return { stopped: true };
      for (const chunk of job.end ? result.chunks : []) {
        if (chunk.stream !== "stdout") continue;
        // The end line is ASCII; bytes map one to one onto latin1 text.
        const text = Buffer.from(chunk.chunk, "base64").toString("latin1");
        const split = splitEnd(held + text, job.end);
        if (split.code !== undefined) {
          // Recorded so TaskStop leaves what the command left running.
          await this.save(() => {
            const previous = this.state.jobs[id];
            if (!previous) return;
            this.state.jobs[id] = { ...previous, ended: true };
            return () => (this.state.jobs[id] = previous);
          }).catch(() => {});
          return { closed: true, exitCode: split.code };
        }
        from = !split.held
          ? []
          : split.held.length > text.length
            ? [...from, chunk.seq]
            : [chunk.seq];
        held = split.held;
      }
      // A closed command's end line can still be on a later page.
      if (result.closed && (!job.end || !result.chunks.length)) {
        return { closed: true, exitCode: result.exitCode ?? null };
      }
      if (!result.closed && Date.now() >= deadline) {
        return { afterSeq: from.length ? from[0] - 1 : afterSeq };
      }
    }
  }

  async removeTarget(path) {
    await this.connection
      .call("fs/remove", {
        path: pathToFileURL(path).href,
        force: true,
      })
      .catch(() => {});
  }

  async attachHookFilesForCancellation(id, paths) {
    const files = paths.filter(Boolean);
    if (!files.length || !this.state.jobs[id]) return;
    await this.save(() => {
      const previous = this.state.jobs[id];
      if (!previous) return;
      const existing = Array.isArray(previous.hookFiles) ? previous.hookFiles : [];
      this.state.jobs[id] = {
        ...previous,
        privateHook: true,
        hookFiles: [...new Set([...existing, ...files])],
      };
      return () => (this.state.jobs[id] = previous);
    });
  }

  async mutatePendingRemovals({ add = [], remove = [] } = {}) {
    if (!add.length && !remove.length) return;
    const removedSet = new Set(remove);
    await this.save(() => {
      const previous = this.state.pendingHookRemovals;
      const merged = [
        ...new Set([
          ...(previous ?? []).filter((p) => !removedSet.has(p)),
          ...add.filter((p) => !removedSet.has(p)),
        ]),
      ].slice(-MAX_PERSISTED_HOOK_REMOVALS);
      if (merged.length) {
        this.state.pendingHookRemovals = merged;
      } else {
        delete this.state.pendingHookRemovals;
      }
      return () => {
        if (previous === undefined) delete this.state.pendingHookRemovals;
        else this.state.pendingHookRemovals = previous;
      };
    });
  }

  async queueRemovals(
    paths,
    deferMs = this.hookCleanupDeferMs ?? HOOK_CLEANUP_DEFER_MS,
    { persist = true } = {},
  ) {
    const nextAt = Date.now() + Math.max(0, deferMs);
    const addedPaths = [];
    for (const path of paths) {
      if (!path) continue;
      this.pendingRemovals ??= new Map();
      if (!this.pendingRemovals.has(path)) {
        this.pendingRemovals.set(path, { attempts: 0, nextAt, inFlight: false });
        addedPaths.push(path);
      }
    }
    if (addedPaths.length && persist) {
      await this.mutatePendingRemovals({ add: addedPaths }).catch(() => {});
    }
    if (addedPaths.length) this.scheduleRemovals();
  }

  scheduleRemovals() {
    if (this.removalTimer) {
      clearTimeout(this.removalTimer);
      this.removalTimer = undefined;
    }
    if (!this.pendingRemovals?.size || this.connection.closed) return;
    let earliest = Infinity;
    for (const entry of this.pendingRemovals.values()) {
      if (!entry.inFlight && entry.nextAt < earliest) earliest = entry.nextAt;
    }
    if (!Number.isFinite(earliest)) return;
    const delay = Math.max(0, earliest - Date.now());
    if (delay === 0) {
      this.flushRemovals();
      return;
    }
    this.removalTimer = setTimeout(() => {
      this.removalTimer = undefined;
      this.flushRemovals();
    }, delay);
    this.removalTimer.unref?.();
  }

  // Serialized, independent per-path fallback removal for private hook files.
  // One fs/remove in flight at a time avoids taking more than one request slot;
  // a path-specific error backs off only that path without starving others, and
  // schedules a retry timer even when the session is idle.
  flushRemovals({ immediate = false } = {}) {
    if (this.removalTimer) {
      clearTimeout(this.removalTimer);
      this.removalTimer = undefined;
    }
    this.cleanup = (this.cleanup ?? Promise.resolve()).then(async () => {
      const retryBase = this.removalRetryBaseMs ?? REMOVAL_RETRY_BASE_MS;
      const now = Date.now();
      const removedPaths = [];
      for (const [path, entry] of [...(this.pendingRemovals?.entries() ?? [])]) {
        if (!this.pendingRemovals.has(path) || entry.inFlight) continue;
        if (!immediate && entry.nextAt > now) continue;
        if (this.connection.closed) break;
        entry.inFlight = true;
        try {
          await this.connection.call("fs/remove", {
            path: pathToFileURL(path).href,
            force: true,
          });
          this.pendingRemovals.delete(path);
          removedPaths.push(path);
        } catch (error) {
          if (missing(error)) {
            this.pendingRemovals.delete(path);
            removedPaths.push(path);
          } else {
            entry.attempts += 1;
            const backoff = Math.max(
              1,
              Math.min(REMOVAL_RETRY_MAX_MS, retryBase * 2 ** Math.min(entry.attempts - 1, 5)),
            );
            entry.nextAt = Date.now() + backoff;
          }
        } finally {
          entry.inFlight = false;
        }
      }
      if (removedPaths.length) {
        await this.mutatePendingRemovals({ remove: removedPaths }).catch(() => {});
      }
      this.scheduleRemovals();
    });
    return this.cleanup;
  }

  // Best-effort bounded flush on graceful shutdown before the execution
  // connection closes; anything still unremoved remains persisted in state.
  async drainHookRemovals(timeoutMs = 2000) {
    if (this.removalTimer) {
      clearTimeout(this.removalTimer);
      this.removalTimer = undefined;
    }
    if (!this.pendingRemovals?.size || this.connection.closed) return;
    let timer;
    await Promise.race([
      this.flushRemovals({ immediate: true }).catch(() => {}),
      new Promise((resolve) => {
        timer = setTimeout(resolve, timeoutMs);
        timer.unref?.();
      }),
    ]);
    clearTimeout(timer);
    if (this.removalTimer) {
      clearTimeout(this.removalTimer);
      this.removalTimer = undefined;
    }
  }

  // A command that outlived its Bash call leaves its directory file behind.
  async releaseCwdFile(id) {
    const file = this.state.jobs[id]?.cwdFile;
    if (!file) return;
    await this.removeTarget(file);
    await this.save(() => {
      const previous = this.state.jobs[id];
      if (!previous) return;
      const { cwdFile: _file, ...job } = previous;
      this.state.jobs[id] = job;
      return () => (this.state.jobs[id] = previous);
    }).catch(() => {});
  }

  // Natively a stopped command's whole process tree is killed. The executor
  // kills only the command's process group, and native's shell snapshot
  // turns job control on (its option filter keeps `monitor`), so each `&`
  // job has a group of its own. Its descendants are found by the command's
  // end nonce and killed before the command ends and they are reparented.
  // Without `ps`, only the command's group ends. Reports whether the
  // command's process was found.
  async killTree(end) {
    const result = await this.command(
      [
        this.shell ?? "/bin/sh",
        "-c",
        'ps -A -ww -o pid= -o ppid= -o command= | awk -v a="$1" -v b="$2" \'' +
          "{ pid[NR] = $1; parent[NR] = $2 } " +
          'index($0, a b) && root == "" { root = $1 } ' +
          'END { if (root == "") exit; print "found" > "/dev/stderr"; ' +
          "tree[root] = 1; grown = 1; " +
          "while (grown) { grown = 0; for (i = 1; i <= NR; i++) " +
          "if (!(pid[i] in tree) && (parent[i] in tree)) { tree[pid[i]] = 1; grown = 1 } } " +
          "for (p in tree) if (p != root) print p }' | xargs kill -KILL 2>/dev/null; exit 0",
        "kill-tree",
        // Split, so this utility's own arguments never contain the nonce.
        end.slice(0, 16),
        end.slice(16),
      ],
      5000,
    );
    return result.output.includes("found");
  }

  async reconcileCancellation(id) {
    const job = this.state.jobs[id];
    if (!job?.cancelRequested) return;
    if (job.mirror && this.lostKeeperSession === job.mirror.keeperSession) {
      await this.finishKeeperLifetime(id, job.mirror);
      return;
    }
    if (this.connection.closed) return;
    try {
      if (job.jobs && !this.treesKilled.has(id)) {
        // Not found yet (a start still in flight): look again next time.
        if (await this.killTree(job.end).catch(() => false)) {
          this.treesKilled.add(id);
        }
      }
      await this.connection.call("process/terminate", { processId: id }).catch(() => {});
      // This observation does not advance the task's output cursor. Do not
      // wait behind its foreground output collection to deliver cancellation.
      const result = await this.connection.call(
        "process/read",
        {
          processId: id,
          afterSeq: this.state.jobs[id]?.afterSeq ?? null,
          maxBytes: 1,
          waitMs: 1,
        },
        { cleanup: true },
      );
      if (this.state.jobs[id]?.unknownSince !== undefined) {
        await this.save(() => {
          const previous = this.state.jobs[id];
          if (!previous) return;
          const { unknownSince: _since, ...job } = previous;
          this.state.jobs[id] = job;
          return () => (this.state.jobs[id] = previous);
        });
      }
      if (!result.closed) return;
      let hookFiles = [];
      await this.save(() => {
        const previous = this.state.jobs[id];
        if (!previous) return;
        const previousRemovals = this.state.pendingHookRemovals;
        hookFiles = Array.isArray(previous.hookFiles) ? previous.hookFiles : [];
        if (hookFiles.length) {
          this.state.pendingHookRemovals = [
            ...new Set([...(previousRemovals ?? []), ...hookFiles]),
          ].slice(-MAX_PERSISTED_HOOK_REMOVALS);
        }
        if (previous.privateHook) {
          delete this.state.jobs[id];
        } else {
          this.state.jobs[id] = this.confirmCancellation(previous);
        }
        return () => {
          this.state.jobs[id] = previous;
          if (previousRemovals === undefined) delete this.state.pendingHookRemovals;
          else this.state.pendingHookRemovals = previousRemovals;
        };
      });
      await this.notifyTaskCancellation(id);
      this.foreground.delete(id);
      if (hookFiles.length) {
        await this.queueRemovals(hookFiles, 0, { persist: false });
      }
      await this.releaseCwdFile(id);
    } catch (error) {
      // Missing/unknown before admission settles is not cancellation proof.
      // Keep the intent for another observation or a cold runtime resume.
      await this.settleUnknownCancellation(id, error).catch(() => {});
    }
  }

  // A settled start is never submitted again, so an identity the executor
  // has not known for longer than it retains completed operations either
  // never ran or ran and was forgotten after it exited. Without this bound
  // a lost start reply kept a terminate and a read every second, forever.
  async settleUnknownCancellation(id, error) {
    if (
      this.startingForeground.has(id) ||
      !/unknown process|not found|no such process/i.test(JSON.stringify(error?.remote ?? null))
    )
      return;
    const job = this.state.jobs[id];
    if (!job?.cancelRequested) return;
    const now = Date.now();
    if (job.unknownSince === undefined) {
      await this.save(() => {
        const previous = this.state.jobs[id];
        if (!previous?.cancelRequested || previous.unknownSince !== undefined) return;
        this.state.jobs[id] = { ...previous, unknownSince: now };
        return () => (this.state.jobs[id] = previous);
      });
      return;
    }
    if (now - job.unknownSince < UNKNOWN_PROCESS_SETTLED_MS) return;
    await this.releaseCwdFile(id);
    let hookFiles = [];
    let settled = false;
    await this.save(() => {
      const previous = this.state.jobs[id];
      if (
        !previous?.cancelRequested ||
        previous.unknownSince === undefined ||
        now - previous.unknownSince < UNKNOWN_PROCESS_SETTLED_MS
      )
        return;
      const previousRemovals = this.state.pendingHookRemovals;
      hookFiles = Array.isArray(previous?.hookFiles) ? previous.hookFiles : [];
      if (hookFiles.length) {
        this.state.pendingHookRemovals = [...new Set([...(previousRemovals ?? []), ...hookFiles])];
      }
      if (previous.mirror) this.state.jobs[id] = this.confirmCancellation(previous);
      else delete this.state.jobs[id];
      settled = true;
      return () => {
        if (previous !== undefined) this.state.jobs[id] = previous;
        if (previousRemovals === undefined) delete this.state.pendingHookRemovals;
        else this.state.pendingHookRemovals = previousRemovals;
      };
    });
    if (!settled) return;
    await this.notifyTaskCancellation(id);
    this.foreground.delete(id);
    this.treesKilled.delete(id);
    if (hookFiles.length) {
      await this.queueRemovals(hookFiles, 0, { persist: false });
    }
  }

  async reconcileCancellations() {
    for (const [id, job] of Object.entries(this.state.jobs)) {
      if (job.cancelRequested && !this.startingForeground.has(id)) {
        await this.reconcileCancellation(id);
      }
    }
    this.scheduleCancellations();
  }

  scheduleCancellations() {
    if (
      this.cancelTimer ||
      this.connection.closed ||
      !Object.values(this.state.jobs).some((job) => job.cancelRequested)
    )
      return;
    this.cancelTimer = setTimeout(async () => {
      try {
        await this.reconcileCancellations();
      } finally {
        this.cancelTimer = undefined;
        this.scheduleCancellations();
      }
    }, 1000);
    this.cancelTimer.unref();
  }
}
