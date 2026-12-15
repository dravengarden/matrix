// Remote FileSystem provider for DeepSeek Harness over Matrix execution JSON-RPC.
// Runs inside dsh on the runtime host (e.g. OVH) and performs every workspace
// filesystem operation on the bound execution Machine (e.g. Hawk/Falcon).
import { randomUUID } from "node:crypto";
import { posix } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";
import { FileSystem, FsError, FsTargetKey, FsVersion } from "@deepseek-ai/dsh-fs";
import { applyHunks } from "@deepseek-ai/dsh-fs-patch";

const DEFAULT_DIFF_BASIS_MAX_BYTES = 8 * 1024 * 1024;
const MAX_SINGLE_READ_BYTES = 8 * 1024 * 1024;
const STREAM_THRESHOLD_BYTES = 256 * 1024;
const BLOCK_READ_BYTES = 256 * 1024;
const NUL_SAMPLE_BYTES = 8192;
const CRLF_SAMPLE_CHARS = 4096;

function fileUrlOf(absPath) {
  return pathToFileURL(absPath).href;
}

function remoteText(error) {
  if (!error?.remote) return "";
  return JSON.stringify(error.remote);
}

export function isMissingRemoteError(error) {
  if (!error?.remote) return false;
  return (
    error.remote.code === -32004 ||
    /No such file|not found|NotFound|ENOENT|ENOTDIR/i.test(remoteText(error))
  );
}

function isPermissionRemoteError(error) {
  if (!error?.remote) return false;
  return /permission denied|EACCES|EPERM|PermissionDenied|read-only|refuses/i.test(
    remoteText(error),
  );
}

function isDirectoryRemoteError(error) {
  if (!error?.remote) return false;
  return /Is a directory|EISDIR|IsADirectory/i.test(remoteText(error));
}

function isNotDirectoryRemoteError(error) {
  if (!error?.remote) return false;
  return /Not a directory|ENOTDIR|NotADirectory/i.test(remoteText(error));
}

export function isUncertainTransportError(error, dispatched = true) {
  if (!error) return false;
  if (error.remote) {
    return error.remote?.data?.outcome === "unknown";
  }
  if (!dispatched) return false;
  return /result unknown|Execution unavailable|timed out/i.test(error.message ?? "");
}

function throwIfAborted(signal, verb) {
  if (signal?.aborted) {
    throw new FsError(`${verb} aborted`, "FS_ABORTED");
  }
}

export function mapRemoteFsError(verb, displayPath, error) {
  if (error instanceof FsError) return error;
  if (error?.name === "AbortError") return new FsError(`${verb} aborted`, "FS_ABORTED");
  const detail = error?.remote?.message ?? error?.message ?? String(error);
  const failure = `cannot ${verb} "${displayPath}"`;
  if (isMissingRemoteError(error)) {
    return new FsError(`${failure}: not found`, "FS_NOT_FOUND", { cause: error });
  }
  if (isPermissionRemoteError(error)) {
    return new FsError(`${failure}: permission denied (${detail})`, "FS_PERMISSION_DENIED", {
      cause: error,
    });
  }
  if (isDirectoryRemoteError(error)) {
    return new FsError(`${failure}: not a regular file`, "FS_NOT_REGULAR_FILE", { cause: error });
  }
  if (isNotDirectoryRemoteError(error)) {
    return new FsError(`${failure}: not a directory`, "FS_NOT_DIRECTORY", { cause: error });
  }
  return new FsError(`${failure}: ${detail}`, "FS_IO_ERROR", { cause: error });
}

function metadataType(meta, followLinks) {
  if (!followLinks && meta.isSymlink === true) return "symlink";
  if (meta.isFile === true) return "file";
  if (meta.isDirectory === true) return "directory";
  return "other";
}

function versionOfMetadata(meta) {
  const kind = meta.isFile ? "f" : meta.isDirectory ? "d" : meta.isSymlink ? "l" : "o";
  const size = typeof meta.size === "number" ? meta.size : 0;
  const modified = typeof meta.modifiedAtMs === "number" ? meta.modifiedAtMs : 0;
  const created = typeof meta.createdAtMs === "number" ? meta.createdAtMs : 0;
  return FsVersion(`${kind}:${size}:${modified}:${created}`);
}

function detectCrlf(raw) {
  const sample = raw.slice(0, CRLF_SAMPLE_CHARS);
  let crlf = 0;
  let lf = 0;
  for (let i = 0; i < sample.length; i += 1) {
    if (sample[i] === "\n") {
      if (i > 0 && sample[i - 1] === "\r") crlf += 1;
      else lf += 1;
    }
  }
  return crlf > lf;
}

function decodeUtf8Text(bytes, displayPath, { rejectAnyNul = false } = {}) {
  const sample = rejectAnyNul ? bytes : bytes.subarray(0, NUL_SAMPLE_BYTES);
  if (sample.includes(0)) {
    throw new FsError(
      `cannot read "${displayPath}": binary file (contains NUL bytes)`,
      "FS_NOT_TEXT",
    );
  }
  try {
    return new TextDecoder("utf-8", { fatal: true, ignoreBOM: true }).decode(bytes);
  } catch (error) {
    throw new FsError(`cannot read "${displayPath}": file is not valid UTF-8`, "FS_NOT_TEXT", {
      cause: error,
    });
  }
}

function normalizeLf(text) {
  return text.replaceAll("\r\n", "\n");
}

function restoreLineEndings(text, crlf) {
  const lf = normalizeLf(text);
  return crlf ? lf.replaceAll("\n", "\r\n") : lf;
}

function literalEdit(content, edit, displayPath) {
  const needle = normalizeLf(edit.oldString);
  const replacement = normalizeLf(edit.newString);
  if (needle.length === 0) {
    throw new FsError(
      `cannot edit "${displayPath}": oldString must not be empty`,
      "FS_EDIT_NOT_FOUND",
    );
  }
  let count = 0;
  let at = 0;
  while ((at = content.indexOf(needle, at)) !== -1) {
    count += 1;
    at += needle.length;
    if (!edit.replaceAll && count > 1) {
      throw new FsError(
        `cannot edit "${displayPath}": oldString matches multiple locations; provide more context or set replace_all`,
        "FS_AMBIGUOUS_EDIT",
      );
    }
  }
  if (count === 0) {
    throw new FsError(
      `cannot edit "${displayPath}": oldString not found in file`,
      "FS_EDIT_NOT_FOUND",
    );
  }
  return edit.replaceAll
    ? content.replaceAll(needle, () => replacement)
    : content.replace(needle, () => replacement);
}

/**
 * Remote `FileSystem` backed by a Matrix `Connection` (`provider.execution-jsonrpc.v1`).
 * Never touches the runtime host's local filesystem; every read and mutation executes
 * on the bound project Machine.
 */
export class RemoteFileSystem extends FileSystem {
  static inject = ["cowboyExecution"];

  locks = new Map();

  constructor(ctx, config = {}) {
    super(ctx);
    this.execution = ctx.cowboyExecution;
    this.defaultCwd = config.cwd ?? this.execution.workspaceCwd;
    this.diffBasisMaxBytes = config.diffBasisMaxBytes ?? DEFAULT_DIFF_BASIS_MAX_BYTES;
  }

  get connection() {
    return this.execution.connection;
  }

  get sandboxMode() {
    return undefined;
  }

  targetHome() {
    const home = this.connection.info?.userHomeDir;
    if (!home) return undefined;
    try {
      const resolved = fileURLToPath(home);
      return posix.isAbsolute(resolved) ? posix.resolve(resolved) : undefined;
    } catch {
      return undefined;
    }
  }

  expandPath(rawPath, verb) {
    if (typeof rawPath !== "string" || rawPath.length === 0 || rawPath.includes("\0")) {
      throw new FsError(`cannot ${verb} "${String(rawPath)}": invalid path`, "FS_IO_ERROR");
    }
    if (rawPath === "~" || rawPath.startsWith("~/")) {
      const home = this.targetHome();
      if (!home) {
        throw new FsError(
          `cannot ${verb} "${rawPath}": target home directory is unavailable`,
          "FS_NOT_FOUND",
        );
      }
      return `${home}${rawPath.slice(1)}`;
    }
    return rawPath;
  }

  lexicalPath(rawPath, cwd, verb) {
    const expanded = this.expandPath(rawPath, verb);
    const base = cwd ?? this.defaultCwd;
    if (!posix.isAbsolute(base)) {
      throw new FsError(
        `cannot ${verb} "${rawPath}": working directory must be absolute`,
        "FS_IO_ERROR",
      );
    }
    return posix.resolve(base, expanded);
  }

  async rpc(method, params, { mutating = false } = {}) {
    let dispatched = false;
    try {
      return await this.connection.call(method, params, {
        beforeSend: () => {
          dispatched = true;
        },
      });
    } catch (error) {
      if (mutating && isUncertainTransportError(error, dispatched)) {
        this.execution.reportUncertain(method);
      }
      throw error;
    }
  }

  withLock(targetKey, op) {
    return this.withLocks([targetKey], op);
  }

  withLocks(keys, op) {
    const ordered = [...new Set(keys)].sort();
    const acquire = async (index) => {
      const key = ordered[index];
      if (key === undefined) return op();
      const prior = this.locks.get(key) ?? Promise.resolve();
      const run = prior.then(() => acquire(index + 1));
      const tail = run.then(
        () => undefined,
        () => undefined,
      );
      this.locks.set(key, tail);
      try {
        return await run;
      } finally {
        if (this.locks.get(key) === tail) this.locks.delete(key);
      }
    };
    return acquire(0);
  }

  rawJoinedPath(rawPath, cwd, verb) {
    const expanded = this.expandPath(rawPath, verb);
    const base = cwd ?? this.defaultCwd;
    if (!posix.isAbsolute(base)) {
      throw new FsError(
        `cannot ${verb} "${rawPath}": working directory must be absolute`,
        "FS_IO_ERROR",
      );
    }
    if (posix.isAbsolute(expanded)) return expanded;
    return base.endsWith("/") ? `${base}${expanded}` : `${base}/${expanded}`;
  }

  async canonicalizeNoDotDot(absPath, displayPath, signal) {
    let existing = absPath;
    const missingTail = [];
    let canonical;
    for (;;) {
      throwIfAborted(signal, "resolve");
      try {
        const res = await this.rpc("fs/canonicalize", { path: fileUrlOf(existing) });
        canonical = posix.resolve(fileURLToPath(res.path));
        break;
      } catch (error) {
        if (!isMissingRemoteError(error)) {
          throw mapRemoteFsError("resolve", displayPath, error);
        }
        if (existing === "/") {
          canonical = "/";
          break;
        }
        missingTail.unshift(posix.basename(existing));
        existing = posix.dirname(existing);
      }
    }
    return missingTail.length ? posix.join(canonical, ...missingTail) : canonical;
  }

  async resolve(path, opts) {
    const signal = opts?.signal;
    throwIfAborted(signal, "resolve");
    const displayPath = this.lexicalPath(path, opts?.cwd, "resolve");
    const rawJoined = this.rawJoinedPath(path, opts?.cwd, "resolve");
    const segments = rawJoined.split("/").filter((part) => part.length > 0 && part !== ".");
    if (!segments.includes("..")) {
      const real = await this.canonicalizeNoDotDot(displayPath, displayPath, signal);
      return { targetKey: FsTargetKey(real), displayPath };
    }
    // `file://` URLs collapse `..` lexically per RFC 3986, so expand any symlink
    // prefix physically on the target before each `..` segment.
    let current = "/";
    for (const segment of segments) {
      throwIfAborted(signal, "resolve");
      if (segment === "..") {
        const expanded = await this.canonicalizeNoDotDot(current, displayPath, signal);
        current = posix.dirname(expanded);
      } else {
        current = posix.join(current, segment);
      }
    }
    const real = await this.canonicalizeNoDotDot(current, displayPath, signal);
    return { targetKey: FsTargetKey(real), displayPath };
  }

  processPath(target) {
    return String(target.targetKey);
  }

  processPathFromHostPath() {
    // Runtime host (e.g. OVH) files are not reachable by target execution paths.
    return undefined;
  }

  fileUrl(target) {
    return fileUrlOf(this.processPath(target));
  }

  contains(parent, child) {
    const rel = posix.relative(this.processPath(parent), this.processPath(child));
    return rel === "" || (rel !== ".." && !rel.startsWith("../") && !posix.isAbsolute(rel));
  }

  async rawMetadata(absPath, verb, displayPath, signal) {
    throwIfAborted(signal, verb);
    try {
      const meta = await this.rpc("fs/getMetadata", { path: fileUrlOf(absPath) });
      throwIfAborted(signal, verb);
      return meta;
    } catch (error) {
      if (isMissingRemoteError(error)) return undefined;
      throw mapRemoteFsError(verb, displayPath, error);
    }
  }

  async stat(target, signal) {
    const meta = await this.rawMetadata(
      this.processPath(target),
      "stat",
      target.displayPath,
      signal,
    );
    if (!meta) return undefined;
    const type = metadataType(meta, true);
    return {
      version: versionOfMetadata(meta),
      type,
      ...(typeof meta.size === "number" ? { size: meta.size } : {}),
    };
  }

  async lstat(path, opts, signal) {
    throwIfAborted(signal, "lstat");
    const resolved = this.lexicalPath(path, opts?.cwd, "lstat");
    const meta = await this.rawMetadata(resolved, "lstat", resolved, signal);
    if (!meta) return undefined;
    return {
      version: versionOfMetadata(meta),
      type: metadataType(meta, false),
      ...(typeof meta.size === "number" ? { size: meta.size } : {}),
    };
  }

  async readRegularBytes(target, signal, maxBytes, verb = "read") {
    const info = await this.stat(target, signal);
    if (!info) {
      throw new FsError(`cannot ${verb} "${target.displayPath}": not found`, "FS_NOT_FOUND");
    }
    if (info.type !== "file") {
      throw new FsError(
        `cannot ${verb} "${target.displayPath}": not a regular file`,
        "FS_NOT_REGULAR_FILE",
      );
    }
    if (typeof info.size === "number" && info.size > maxBytes) {
      throw new FsError(
        `cannot ${verb} "${target.displayPath}": file size ${info.size} exceeds ${maxBytes}-byte limit`,
        "FS_TOO_LARGE",
      );
    }
    const absPath = this.processPath(target);
    if (typeof info.size !== "number" || info.size <= MAX_SINGLE_READ_BYTES) {
      let res;
      try {
        res = await this.rpc("fs/readFile", { path: fileUrlOf(absPath) });
      } catch (error) {
        throw mapRemoteFsError(verb, target.displayPath, error);
      }
      throwIfAborted(signal, verb);
      const bytes = Buffer.from(res.dataBase64, "base64");
      if (bytes.length > maxBytes) {
        throw new FsError(
          `cannot ${verb} "${target.displayPath}": file size ${bytes.length} exceeds ${maxBytes}-byte limit`,
          "FS_TOO_LARGE",
        );
      }
      return { bytes, info };
    }
    const handleId = `dsh-${randomUUID()}`;
    try {
      await this.rpc("fs/open", { handleId, path: fileUrlOf(absPath) });
    } catch (error) {
      throw mapRemoteFsError(verb, target.displayPath, error);
    }
    const chunks = [];
    let total = 0;
    try {
      for (;;) {
        throwIfAborted(signal, verb);
        const remaining = maxBytes - total + 1;
        const len = Math.min(BLOCK_READ_BYTES, remaining);
        const block = await this.rpc("fs/readBlock", { handleId, offset: total, len });
        const chunk = Buffer.from(block.chunk, "base64");
        if (chunk.length === 0) break;
        total += chunk.length;
        if (total > maxBytes) {
          throw new FsError(
            `cannot ${verb} "${target.displayPath}": file size exceeds ${maxBytes}-byte limit`,
            "FS_TOO_LARGE",
          );
        }
        chunks.push(chunk);
        if (chunk.length < len) break;
      }
    } catch (error) {
      throw mapRemoteFsError(verb, target.displayPath, error);
    } finally {
      await this.rpc("fs/close", { handleId }).catch(() => {});
    }
    return { bytes: Buffer.concat(chunks, total), info };
  }

  async readBytes(target, signal, maxBytes) {
    const { bytes } = await this.readRegularBytes(target, signal, maxBytes, "read");
    return new Uint8Array(bytes.buffer, bytes.byteOffset, bytes.byteLength);
  }

  async readByteRange(target, range, signal) {
    const info = await this.stat(target, signal);
    if (!info) {
      throw new FsError(`cannot read "${target.displayPath}": not found`, "FS_NOT_FOUND");
    }
    if (info.type !== "file") {
      throw new FsError(
        `cannot read "${target.displayPath}": not a regular file`,
        "FS_NOT_REGULAR_FILE",
      );
    }
    if (range.length === 0) return new Uint8Array(0);
    const absPath = this.processPath(target);
    const handleId = `dsh-${randomUUID()}`;
    try {
      await this.rpc("fs/open", { handleId, path: fileUrlOf(absPath) });
    } catch (error) {
      throw mapRemoteFsError("read", target.displayPath, error);
    }
    const chunks = [];
    let collected = 0;
    try {
      while (collected < range.length) {
        throwIfAborted(signal, "read");
        const len = Math.min(BLOCK_READ_BYTES, range.length - collected);
        const block = await this.rpc("fs/readBlock", {
          handleId,
          offset: range.offset + collected,
          len,
        });
        const chunk = Buffer.from(block.chunk, "base64");
        if (chunk.length === 0) break;
        chunks.push(chunk);
        collected += chunk.length;
        if (chunk.length < len) break;
      }
    } catch (error) {
      throw mapRemoteFsError("read", target.displayPath, error);
    } finally {
      await this.rpc("fs/close", { handleId }).catch(() => {});
    }
    const out = Buffer.concat(chunks, collected);
    return new Uint8Array(out.buffer, out.byteOffset, out.byteLength);
  }

  async readText(target, signal) {
    const { bytes } = await this.readRegularBytes(target, signal, MAX_SINGLE_READ_BYTES, "read");
    return decodeUtf8Text(bytes, target.displayPath);
  }

  async streamText(target, signal) {
    const info = await this.stat(target, signal);
    if (!info) {
      throw new FsError(`cannot read "${target.displayPath}": not found`, "FS_NOT_FOUND");
    }
    if (info.type !== "file") {
      throw new FsError(
        `cannot read "${target.displayPath}": not a regular file`,
        "FS_NOT_REGULAR_FILE",
      );
    }
    const self = this;
    if (typeof info.size === "number" && info.size <= STREAM_THRESHOLD_BYTES) {
      let res;
      try {
        res = await this.rpc("fs/readFile", { path: fileUrlOf(this.processPath(target)) });
      } catch (error) {
        throw mapRemoteFsError("read", target.displayPath, error);
      }
      throwIfAborted(signal, "read");
      const text = decodeUtf8Text(Buffer.from(res.dataBase64, "base64"), target.displayPath);
      return (async function* singleChunk() {
        yield text;
      })();
    }
    return (async function* remoteTextChunks() {
      const handleId = `dsh-${randomUUID()}`;
      try {
        await self.rpc("fs/open", { handleId, path: fileUrlOf(self.processPath(target)) });
      } catch (error) {
        throw mapRemoteFsError("read", target.displayPath, error);
      }
      const decoder = new TextDecoder("utf-8", { fatal: true, ignoreBOM: true });
      let offset = 0;
      try {
        for (;;) {
          throwIfAborted(signal, "read");
          const block = await self.rpc("fs/readBlock", {
            handleId,
            offset,
            len: BLOCK_READ_BYTES,
          });
          const chunk = Buffer.from(block.chunk, "base64");
          if (chunk.length === 0) break;
          if (offset < NUL_SAMPLE_BYTES) {
            const sample = chunk.subarray(0, NUL_SAMPLE_BYTES - offset);
            if (sample.includes(0)) {
              throw new FsError(
                `cannot read "${target.displayPath}": binary file (contains NUL bytes)`,
                "FS_NOT_TEXT",
              );
            }
          }
          offset += chunk.length;
          let decoded;
          try {
            decoded = decoder.decode(chunk, { stream: true });
          } catch (error) {
            throw new FsError(
              `cannot read "${target.displayPath}": file is not valid UTF-8`,
              "FS_NOT_TEXT",
              { cause: error },
            );
          }
          if (decoded.length > 0) yield decoded;
          if (chunk.length < BLOCK_READ_BYTES) break;
        }
        let tail;
        try {
          tail = decoder.decode();
        } catch (error) {
          throw new FsError(
            `cannot read "${target.displayPath}": file is not valid UTF-8`,
            "FS_NOT_TEXT",
            { cause: error },
          );
        }
        if (tail.length > 0) yield tail;
      } catch (error) {
        throw mapRemoteFsError("read", target.displayPath, error);
      } finally {
        await self.rpc("fs/close", { handleId }).catch(() => {});
      }
    })();
  }

  async listDir(target, signal) {
    throwIfAborted(signal, "list");
    const absDir = this.processPath(target);
    let res;
    try {
      res = await this.rpc("fs/readDirectory", { path: fileUrlOf(absDir) });
    } catch (error) {
      throw mapRemoteFsError("list", target.displayPath, error);
    }
    throwIfAborted(signal, "list");
    const entries = [...(res.entries ?? [])]
      .filter((entry) => typeof entry?.fileName === "string")
      .sort((a, b) => (a.fileName < b.fileName ? -1 : a.fileName > b.fileName ? 1 : 0));
    return entries.map((entry) => {
      const childReal = posix.join(absDir, entry.fileName);
      const childDisplay = posix.join(target.displayPath, entry.fileName);
      const type = entry.isFile ? "file" : entry.isDirectory ? "directory" : "other";
      return {
        name: entry.fileName,
        type,
        target: { targetKey: FsTargetKey(childReal), displayPath: childDisplay },
      };
    });
  }

  async ensureParentDirectory(absPath, displayPath, signal) {
    const parent = posix.dirname(absPath);
    if (parent === "/" || parent === absPath) return;
    const parentMeta = await this.rawMetadata(parent, "write", displayPath, signal);
    if (parentMeta) {
      if (!parentMeta.isDirectory) {
        throw new FsError(
          `cannot write "${displayPath}": parent "${parent}" is not a directory`,
          "FS_NOT_DIRECTORY",
        );
      }
      return;
    }
    try {
      await this.rpc(
        "fs/createDirectory",
        { path: fileUrlOf(parent), recursive: true },
        { mutating: true },
      );
    } catch (error) {
      throw mapRemoteFsError("write", displayPath, error);
    }
  }

  async captureBasis(target, info, signal) {
    if (!info || info.type !== "file") return null;
    if (typeof info.size === "number" && info.size >= this.diffBasisMaxBytes) return null;
    try {
      const { bytes } = await this.readRegularBytes(
        target,
        signal,
        this.diffBasisMaxBytes - 1,
        "read",
      );
      return normalizeLf(decodeUtf8Text(bytes, target.displayPath));
    } catch {
      return null;
    }
  }

  checkWriteGuard(target, existing, expected) {
    if (existing && existing.type !== "file") {
      throw new FsError(
        `cannot write "${target.displayPath}": not a regular file`,
        "FS_NOT_REGULAR_FILE",
      );
    }
    if (!expected) return;
    if (expected.kind === "createIfAbsent") {
      if (existing) {
        throw new FsError(
          `cannot write "${target.displayPath}": file already exists and was not observed`,
          "FS_NOT_OBSERVED",
        );
      }
      return;
    }
    if (expected.kind === "replaceIfVersion") {
      if (!existing || existing.version !== expected.version) {
        throw new FsError(
          `cannot write "${target.displayPath}": file changed since it was read`,
          "FS_STALE_VERSION",
        );
      }
    }
  }

  async requireVersionedFile(target, verb, expected, signal) {
    const existing = await this.stat(target, signal);
    if (!existing) {
      throw new FsError(
        `cannot ${verb} "${target.displayPath}": ${expected ? "file changed since it was read" : "not found"}`,
        expected ? "FS_STALE_VERSION" : "FS_NOT_FOUND",
      );
    }
    if (existing.type !== "file") {
      throw new FsError(
        `cannot ${verb} "${target.displayPath}": not a regular file`,
        "FS_NOT_REGULAR_FILE",
      );
    }
    if (expected && existing.version !== expected.version) {
      throw new FsError(
        `cannot ${verb} "${target.displayPath}": file changed since it was read`,
        "FS_STALE_VERSION",
      );
    }
    return existing;
  }

  async publishBytes(target, bytes, verb, signal) {
    const absPath = this.processPath(target);
    await this.ensureParentDirectory(absPath, target.displayPath, signal);
    throwIfAborted(signal, verb);
    try {
      await this.rpc(
        "fs/writeFile",
        {
          path: fileUrlOf(absPath),
          dataBase64: Buffer.from(bytes).toString("base64"),
        },
        { mutating: true },
      );
    } catch (error) {
      throw mapRemoteFsError(verb, target.displayPath, error);
    }
    const afterInfo = await this.stat(target, undefined);
    return afterInfo?.version ?? FsVersion(`f:${bytes.length}:${Date.now()}:0`);
  }

  writeText(target, content, expected, signal) {
    return this.withLock(target.targetKey, async () => {
      throwIfAborted(signal, "write");
      const existing = await this.stat(target, signal);
      this.checkWriteGuard(target, existing, expected);
      const after = normalizeLf(content);
      const before =
        existing && Buffer.byteLength(content, "utf8") < this.diffBasisMaxBytes
          ? await this.captureBasis(target, existing, signal)
          : null;
      const version = await this.publishBytes(
        target,
        Buffer.from(content, "utf8"),
        "write",
        signal,
      );
      return {
        operation: existing ? "update" : "create",
        version,
        before,
        after,
      };
    });
  }

  writeBytes(target, data, expected, signal) {
    return this.withLock(target.targetKey, async () => {
      throwIfAborted(signal, "write");
      const existing = await this.stat(target, signal);
      this.checkWriteGuard(target, existing, expected);
      const version = await this.publishBytes(target, data, "write", signal);
      return {
        operation: existing ? "update" : "create",
        version,
      };
    });
  }

  editText(target, edit, expected, signal) {
    return this.withLock(target.targetKey, async () => {
      throwIfAborted(signal, "edit");
      const existing = await this.requireVersionedFile(target, "edit", expected, signal);
      const { bytes } = await this.readRegularBytes(target, signal, MAX_SINGLE_READ_BYTES, "edit");
      const raw = decodeUtf8Text(bytes, target.displayPath, { rejectAnyNul: true });
      const crlf = detectCrlf(raw);
      const before = normalizeLf(raw);
      const after = literalEdit(before, edit, target.displayPath);
      const recheck = await this.stat(target, signal);
      if (!recheck || recheck.version !== existing.version) {
        throw new FsError(
          `cannot edit "${target.displayPath}": file changed since it was read`,
          "FS_STALE_VERSION",
        );
      }
      const stored = restoreLineEndings(after, crlf);
      const version = await this.publishBytes(target, Buffer.from(stored, "utf8"), "edit", signal);
      return { version, before, after };
    });
  }

  patchText(target, hunks, expected, signal) {
    return this.withLock(target.targetKey, async () => {
      throwIfAborted(signal, "patch");
      const existing = await this.requireVersionedFile(target, "patch", expected, signal);
      const { bytes } = await this.readRegularBytes(target, signal, MAX_SINGLE_READ_BYTES, "patch");
      const raw = decodeUtf8Text(bytes, target.displayPath, { rejectAnyNul: true });
      const crlf = detectCrlf(raw);
      const before = normalizeLf(raw);
      const applied = applyHunks(before, hunks);
      if (!applied.ok) {
        throw new FsError(
          `cannot patch "${target.displayPath}": hunk at patch line ${applied.failure.hunkLineNumber} (${applied.failure.stage}) does not match`,
          "FS_PATCH_MISMATCH",
        );
      }
      const recheck = await this.stat(target, signal);
      if (!recheck || recheck.version !== existing.version) {
        throw new FsError(
          `cannot patch "${target.displayPath}": file changed since it was read`,
          "FS_STALE_VERSION",
        );
      }
      const stored = restoreLineEndings(applied.after, crlf);
      const version = await this.publishBytes(target, Buffer.from(stored, "utf8"), "patch", signal);
      return { version, before, after: applied.after };
    });
  }

  deleteFile(target, expected, signal) {
    return this.withLock(target.targetKey, async () => {
      throwIfAborted(signal, "delete");
      const existing = await this.requireVersionedFile(target, "delete", expected, signal);
      const before = await this.captureBasis(target, existing, signal);
      throwIfAborted(signal, "delete");
      try {
        await this.rpc(
          "fs/remove",
          { path: fileUrlOf(this.processPath(target)), recursive: false, force: false },
          { mutating: true },
        );
      } catch (error) {
        throw mapRemoteFsError("delete", target.displayPath, error);
      }
      return { before };
    });
  }

  moveFile(source, destination, options = {}, signal) {
    if (source.targetKey === destination.targetKey) {
      return Promise.reject(
        new FsError(`cannot move "${source.displayPath}" to itself`, "FS_SAME_TARGET"),
      );
    }
    return this.withLocks([source.targetKey, destination.targetKey], async () => {
      throwIfAborted(signal, "move");
      await this.requireVersionedFile(source, "move", options.expectedSource, signal);
      const destExisting = await this.stat(destination, signal);
      this.checkWriteGuard(destination, destExisting, options.expectedDestination);
      const { bytes } = await this.readRegularBytes(source, signal, MAX_SINGLE_READ_BYTES, "move");
      let publishData;
      let beforeSource = null;
      let after;
      if (options.hunks !== undefined) {
        const raw = decodeUtf8Text(bytes, source.displayPath, { rejectAnyNul: true });
        const crlf = detectCrlf(raw);
        beforeSource = normalizeLf(raw);
        const applied = applyHunks(beforeSource, options.hunks);
        if (!applied.ok) {
          throw new FsError(
            `cannot move "${source.displayPath}": hunk at patch line ${applied.failure.hunkLineNumber} (${applied.failure.stage}) does not match`,
            "FS_PATCH_MISMATCH",
          );
        }
        after = applied.after;
        publishData = Buffer.from(restoreLineEndings(after, crlf), "utf8");
      } else {
        // Plain move without hunks preserves exact file bytes verbatim.
        publishData = bytes;
        try {
          beforeSource = normalizeLf(decodeUtf8Text(bytes, source.displayPath));
          after = beforeSource;
        } catch {
          beforeSource = null;
          after = "";
        }
      }
      const destBefore =
        destExisting && publishData.length < this.diffBasisMaxBytes
          ? await this.captureBasis(destination, destExisting, signal)
          : null;
      throwIfAborted(signal, "move");
      const version = await this.publishBytes(destination, publishData, "move", undefined);
      const destinationOutcome = {
        operation: destExisting ? "update" : "create",
        version,
        before: destBefore,
        after,
      };
      const sourceBefore =
        beforeSource !== null && Buffer.byteLength(beforeSource, "utf8") < this.diffBasisMaxBytes
          ? beforeSource
          : null;
      try {
        await this.rpc(
          "fs/remove",
          { path: fileUrlOf(this.processPath(source)), recursive: false, force: false },
          { mutating: true },
        );
        return { sourceBefore, destination: destinationOutcome, sourceDeleted: true };
      } catch (error) {
        const mapped = mapRemoteFsError("move", source.displayPath, error);
        return {
          sourceBefore,
          destination: destinationOutcome,
          sourceDeleted: false,
          sourceFailure: {
            code: mapped instanceof FsError ? mapped.code : "FS_IO_ERROR",
            message: mapped instanceof Error ? mapped.message : String(mapped),
          },
        };
      }
    });
  }
}
