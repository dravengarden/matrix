// Zero-dependency fail-closed reader/validator for COWBOY_EXECUTION_DESCRIPTOR.
// Shared by launch.mjs (pre-spawn guard) and remote-execution.mjs (in-process plugin).
import { constants } from "node:fs";
import { open } from "node:fs/promises";
import { isAbsolute } from "node:path";

export const EXECUTION_DESCRIPTOR_ENV = "COWBOY_EXECUTION_DESCRIPTOR";
export const REMOTE_WORKSPACE_CWD_ENV = "COWBOY_REMOTE_WORKSPACE_CWD";

/**
 * Validate a Matrix execution endpoint string (loopback ws://127.0.0.1:<port>/
 * or unix:<abs-path> bounded by sockaddr_un sun_path length).
 */
export function validateExecutionEndpoint(endpoint) {
  if (typeof endpoint !== "string" || endpoint.length === 0) {
    throw new Error("Unsupported execution endpoint");
  }
  if (endpoint.startsWith("unix:")) {
    const socketPath = endpoint.slice("unix:".length);
    if (
      !isAbsolute(socketPath) ||
      socketPath.includes(":") ||
      socketPath.includes("\0") ||
      socketPath.length > 107
    ) {
      throw new Error("Unsupported execution endpoint");
    }
    return endpoint;
  }
  const url = new URL(endpoint);
  if (
    url.protocol !== "ws:" ||
    url.hostname !== "127.0.0.1" ||
    !url.port ||
    url.username ||
    url.password ||
    url.search ||
    url.hash ||
    url.pathname !== "/"
  ) {
    throw new Error("Unsupported execution endpoint");
  }
  return endpoint;
}

/**
 * Read and strictly validate the Matrix execution descriptor file.
 * Fail-closed: rejects relative paths, symlinks, non-private permissions,
 * malformed endpoints, or unsupported schema/binding fields.
 */
export async function readExecutionDescriptor(path) {
  if (typeof path !== "string" || !isAbsolute(path)) {
    throw new Error("Execution descriptor must be an absolute path");
  }
  let handle;
  try {
    handle = await open(path, constants.O_RDONLY | constants.O_NOFOLLOW);
  } catch (error) {
    if (error?.code === "ELOOP") {
      throw new Error("Execution descriptor must be a private regular file");
    }
    throw error;
  }
  let raw;
  try {
    const info = await handle.stat();
    if (!info.isFile() || info.size > 32768 || (info.mode & 0o077) !== 0) {
      throw new Error("Execution descriptor must be a private regular file");
    }
    raw = await handle.readFile("utf8");
  } finally {
    await handle.close();
  }
  const descriptor = JSON.parse(raw);
  if (
    descriptor?.schema !== 1 ||
    descriptor.binding?.schema !== 1 ||
    descriptor.binding.environment?.protocol !== 1 ||
    typeof descriptor.endpoint !== "string" ||
    !/^[a-f0-9]{64}$/.test(descriptor.bearer_token ?? "") ||
    !/^[a-zA-Z0-9_-]{1,128}$/.test(descriptor.binding.environment?.id ?? "") ||
    !isAbsolute(descriptor.binding.workspace?.cwd ?? "") ||
    (descriptor.binding.runtime?.cwd !== undefined && !isAbsolute(descriptor.binding.runtime.cwd))
  ) {
    throw new Error("Unsupported execution descriptor");
  }
  validateExecutionEndpoint(descriptor.endpoint);
  return descriptor;
}
