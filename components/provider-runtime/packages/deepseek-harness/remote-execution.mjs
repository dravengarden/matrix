// Cordis plugin for DeepSeek Harness remote / OVH split-execution mode.
// Opens one authenticated Matrix execution Connection from COWBOY_EXECUTION_DESCRIPTOR,
// provides ctx.fs (RemoteFileSystem) and ctx.subprocess (RemoteSubprocessRuntime),
// and settles remote processes + drains/acknowledges the channel cleanly on disposal.
import { Connection } from "../../execution-connection.mjs";
import { EXECUTION_DESCRIPTOR_ENV, readExecutionDescriptor } from "./execution-descriptor.mjs";
import { RemoteFileSystem } from "./remote-fs.mjs";
import { RemoteSubprocessRuntime } from "./remote-subprocess.mjs";

export const name = "cowboy-remote-execution";
export { EXECUTION_DESCRIPTOR_ENV, readExecutionDescriptor };

const IDLE_DRAIN_MS = 5000;
const DRAINED_ACK_MS = 3000;

export async function apply(ctx, config = {}) {
  const descriptorPath = config.descriptorPath ?? process.env[EXECUTION_DESCRIPTOR_ENV];
  let descriptor;
  let connection;
  try {
    if (!descriptorPath) {
      throw new Error(`${EXECUTION_DESCRIPTOR_ENV} is required in remote execution mode`);
    }
    descriptor = await readExecutionDescriptor(descriptorPath);
    connection = await Connection.open(descriptor, {
      clientName: "cowboy-deepseek-harness",
    });
  } catch (error) {
    process.stderr.write(
      `matrix dsh remote execution failed: ${error instanceof Error ? error.message : String(error)}\n`,
    );
    if (config.exitOnStartupError !== false) {
      process.exitCode = 1;
      process.nextTick(() => process.exit(1));
    }
    throw error;
  }
  const beforeClose = [];
  const execution = {
    descriptor,
    connection,
    workspaceCwd: descriptor.binding.workspace.cwd,
    onBeforeClose(fn) {
      beforeClose.push(fn);
    },
    reportUncertain(method) {
      if (!connection || connection.stopped) return;
      void connection
        .call("cowboy/uncertainEffect", { method }, { timeoutMs: 3000 })
        .catch(() => {});
    },
  };
  let closed = false;
  ctx.effect(
    () => async () => {
      if (closed) return;
      closed = true;
      try {
        await Promise.allSettled(beforeClose.map((fn) => fn()));
        const isIdle = await connection.idle(IDLE_DRAIN_MS);
        if (isIdle) {
          await connection.drained(DRAINED_ACK_MS);
        }
      } finally {
        connection.close();
      }
    },
    "cowboy remote execution connection teardown",
  );
  ctx.provide("cowboyExecution", execution);
  ctx.plugin(RemoteFileSystem);
  ctx.plugin(RemoteSubprocessRuntime);
}

export default { name, apply };
