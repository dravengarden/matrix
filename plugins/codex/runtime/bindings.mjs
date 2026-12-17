import {
  prepareMcpBindings,
  probeLocalCli,
} from "../../../components/provider-runtime/mcp-bindings.mjs";
import {
  probeExecutionCli,
  verifyExecutionCli,
} from "../../../components/provider-runtime/execution-probe.mjs";

export { verifyExecutionCli };

const LEGACY_CONTEXT = "COWBOY_CALL_CONTEXT";

export async function codexMcpBindings(
  extensions,
  descriptor,
  servers,
  probe = descriptor ? probeExecutionCli : (_descriptor, argv) => probeLocalCli(argv),
) {
  if (extensions?.mcp == null) return [];
  if (descriptor?.binding.managed) {
    throw new Error("Native MCP bindings require an ordinary execution");
  }
  return prepareMcpBindings(extensions, {
    servers,
    probe: (argv) => probe(descriptor, argv),
  });
}

export function bindingConfiguration(entries, descriptor) {
  if (!entries.length) return [];
  // A local session has no keeper to inject the call context, so the bridge
  // reads it from Codex's environment as the Matrix server does (memory.mjs).
  if (!descriptor) {
    return entries.flatMap(({ name, argv }) => [
      "-c",
      `mcp_servers.${name}={command=${JSON.stringify(argv[0])},args=${JSON.stringify(argv.slice(1))},env_vars=["MATRIX_CALL_CONTEXT","${LEGACY_CONTEXT}"],enabled=true,tool_timeout_sec=75}`,
    ]);
  }
  const environment = descriptor?.binding?.environment?.id;
  const cwd = descriptor?.binding?.workspace?.cwd;
  if (!environment || typeof cwd !== "string" || !cwd.startsWith("/")) {
    throw new Error("Native MCP bindings require target placement");
  }
  return entries.flatMap(({ name, argv }) => [
    "-c",
    `mcp_servers.${name}={command=${JSON.stringify(argv[0])},args=${JSON.stringify(argv.slice(1))},environment_id=${JSON.stringify(environment)},cwd=${JSON.stringify(cwd)},env={${LEGACY_CONTEXT}=""},enabled=true,tool_timeout_sec=75}`,
  ]);
}
