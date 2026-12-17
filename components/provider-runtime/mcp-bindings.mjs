// Native bindings are launcher metadata, never execution grants. Probe the
// exact execution-side command once before adding any server to native config.
import { execFile } from "node:child_process";
import { createHash } from "node:crypto";
import { posix } from "node:path";

const namePattern = /^[A-Za-z0-9_-]{1,64}$/;
const absolute = (value) =>
  typeof value === "string" &&
  value.startsWith("/") &&
  value.length <= 4096 &&
  !value.includes("\0");
const object = (value, keys) =>
  value !== null &&
  typeof value === "object" &&
  !Array.isArray(value) &&
  Object.keys(value).length === keys.length &&
  keys.every((key) => Object.hasOwn(value, key));

/**
 * @param {unknown} extensions
 * @param {{managed?: boolean, servers?: Array<string | undefined>, probe?: (argv: string[]) => Promise<{exitCode: number | null, exited: boolean, output: string, output_limit?: boolean}>}} [options]
 */
export async function prepareMcpBindings(
  extensions,
  { managed = false, servers = [], probe } = {},
) {
  if (managed || extensions?.mcp == null) return [];
  const plan = extensions.mcp;
  if (
    !object(plan, ["schema", "command", "bindings"]) ||
    plan.schema !== 1 ||
    !absolute(plan.command) ||
    !Array.isArray(plan.bindings) ||
    plan.bindings.length < 1 ||
    plan.bindings.length > 8
  )
    throw new Error("Invalid native MCP binding plan");
  const names = new Set();
  for (const binding of plan.bindings) {
    if (
      !object(binding, ["name", "descriptor"]) ||
      typeof binding.name !== "string" ||
      !namePattern.test(binding.name) ||
      names.has(binding.name) ||
      !absolute(binding.descriptor)
    )
      throw new Error("Invalid native MCP binding selection");
    names.add(binding.name);
  }
  // Copy before awaiting so a mutable caller cannot change the probed command.
  const command = plan.command;
  const bindings = plan.bindings.map((binding) => ({ ...binding }));
  const occupied = new Set(servers);
  if (typeof probe !== "function") throw new Error("Native MCP capability probe unavailable");
  const result = await probe([command, "mcp", "--binding-capabilities"]);
  if (
    result?.exitCode !== 0 ||
    result.exited !== true ||
    result.output_limit ||
    typeof result.output !== "string" ||
    Buffer.byteLength(result.output) > 4096
  )
    throw new Error("Native MCP capability probe failed");
  let capabilities;
  try {
    capabilities = JSON.parse(result.output);
  } catch {
    throw new Error("Invalid native MCP capability report");
  }
  if (
    !object(capabilities, [
      "schema",
      "descriptor_schema",
      "relay_schema",
      "grant_mcp",
      "transport",
    ]) ||
    capabilities.schema !== 1 ||
    capabilities.descriptor_schema !== 1 ||
    capabilities.relay_schema !== 1 ||
    capabilities.grant_mcp !== true ||
    capabilities.transport !== "stdio_tool_only_v1"
  )
    throw new Error("Incompatible native MCP bridge");
  return bindings.map(({ name, descriptor }) => {
    const base = "cowboy_binding_" + name;
    let nativeName = base;
    for (let suffix = 2; occupied.has(nativeName); suffix++) nativeName = base + "_" + suffix;
    occupied.add(nativeName);
    return {
      name: nativeName,
      scope: "session",
      placement: "target",
      argv: [command, "mcp", "--binding", descriptor],
      env: {},
    };
  });
}

/**
 * The capability probe of a session whose tools run beside its launcher.
 * @param {string[]} argv
 * @returns {Promise<{exitCode: number | null, exited: boolean, output: string, output_limit: boolean}>}
 */
export function probeLocalCli([command, ...args]) {
  return new Promise((resolve) => {
    execFile(
      command,
      args,
      { encoding: "utf8", timeout: 10_000, maxBuffer: 64 * 1024, env: {} },
      (error, output) => {
        const limited = error?.code === "ERR_CHILD_PROCESS_STDIO_MAXBUFFER";
        resolve({
          exitCode: error ? (typeof error.code === "number" ? error.code : null) : 0,
          exited: !error || typeof error.code === "number",
          output,
          output_limit: limited,
        });
      },
    );
  });
}

// A project `.mcp.json` is repository content: the operator approves one exact
// file in their own ~/.claude.json, by canonical path and SHA-256.
const APPROVALS = "matrixApprovedMcpConfigs";

/**
 * @param {string} text
 * @returns {any}
 */
export function parseMcpConfig(text) {
  try {
    const value = JSON.parse(text.replace(/^\ufeff/, ""));
    return value && typeof value === "object" && !Array.isArray(value) ? value : undefined;
  } catch {
    return undefined;
  }
}

/** @param {string | undefined} userConfig */
function approvals(userConfig) {
  const value = parseMcpConfig(userConfig ?? "")?.[APPROVALS];
  return value && typeof value === "object" && !Array.isArray(value) ? value : {};
}

// One `.mcp.json` as read: the digest covers exactly the bytes whose text is
// parsed. `canonicalize` resolves a path or returns undefined; it is asked
// only when some approval names these bytes. A file reached through a symlink
// has no identity here, because its commands would start in another directory.
/**
 * @param {string} path
 * @param {Uint8Array} bytes
 * @param {string | undefined} userConfig
 * @param {(path: string) => Promise<string | undefined>} canonicalize
 * @returns {Promise<{path: string, digest: string, text: string, canonicalPath?: string}>}
 */
export async function projectConfigFile(path, bytes, userConfig, canonicalize) {
  const digest = "sha256:" + createHash("sha256").update(bytes).digest("hex");
  const file = { path, digest, text: new TextDecoder().decode(bytes) };
  if (!Object.values(approvals(userConfig)).includes(digest)) return file;
  const [canonicalPath, directory] = await Promise.all([
    canonicalize(path),
    canonicalize(posix.dirname(path)),
  ]);
  return canonicalPath && directory && canonicalPath === posix.join(directory, ".mcp.json")
    ? { ...file, canonicalPath }
    : file;
}

/**
 * @param {string | undefined} userConfig
 * @param {{digest: string, canonicalPath?: string}} file
 */
export function projectConfigApproved(userConfig, file) {
  const approved = approvals(userConfig);
  return (
    typeof file.canonicalPath === "string" &&
    Object.hasOwn(approved, file.canonicalPath) &&
    approved[file.canonicalPath] === file.digest
  );
}

// What the operator reads when a project file is not loaded.
/** @param {{path: string, digest: string}} file */
export function projectConfigNotice({ path, digest }) {
  return `Matrix did not load the MCP servers of ${JSON.stringify(path)}: the file is not approved. To approve this exact content, set ${APPROVALS}[<its canonical path>] to "${digest}" in your ~/.claude.json\n`;
}
