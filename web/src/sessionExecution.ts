import type { SessionMeta } from "./protocol";

function machineLabel(id: string): string {
  return id.toLowerCase() === "ovh" ? "OVH" : id.charAt(0).toUpperCase() + id.slice(1);
}

/** What a person reads for the Machine of a session. Only a label: every
 * decision compares the Machine ID. */
export function sessionMachineName(
  session: (Pick<SessionMeta, "machine_id"> & { machine_name?: string }) | undefined,
): string | undefined {
  return session?.machine_name?.trim() || session?.machine_id?.trim() || undefined;
}

/** Never infer a target from a legacy Matrix path or a session title. */
export function sessionMachinePresentation(session: SessionMeta) {
  const runtime = session.machine_id?.trim() || "local";
  const name = sessionMachineName(session) ?? runtime;
  const execution = sessionExecution(session);
  // The persisted route describes where the files belong even when its
  // executor is unavailable. Keep launch validation in sessionExecution;
  // an unavailable executor must not make a remote session look local.
  const binding = object(session.execution_binding);
  const boundRuntime = object(binding?.runtime);
  const environment = object(binding?.environment);
  const target =
    binding?.schema === 1 && boundRuntime?.machine_id === session.machine_id
      ? binding.phase === "preparing"
        ? binding.machine_id
        : environment?.machine_id
      : undefined;
  const remote = typeof target === "string" && !!target.trim() && target !== runtime;
  const unavailable = execution.state === "unavailable";
  return {
    visible: remote || runtime !== "local",
    remote,
    unavailable,
    label: remote ? `${machineLabel(name)} → ${machineLabel(target as string)}` : name,
    description: remote
      ? `Remote · AI runtime: ${machineLabel(name)} · Files and commands: ${machineLabel(
          target as string,
        )}${unavailable ? " · Execution environment unavailable" : ""}`
      : execution.state === "unavailable"
        ? `AI runtime: ${machineLabel(name)} · Execution environment unavailable`
        : `Machine: ${machineLabel(name)}`,
  };
}

function object(value: unknown): Record<string, unknown> | null {
  return value !== null && typeof value === "object" && !Array.isArray(value)
    ? (value as Record<string, unknown>)
    : null;
}

/** Presentation only. All execution authority remains with the Controller. */
export function sessionExecution(session: SessionMeta): {
  state: "local" | "preparing" | "ready" | "unavailable";
  machineId?: string | undefined;
  cwd: string;
} {
  if (!Object.hasOwn(session, "execution_binding")) {
    return { state: "local", machineId: session.machine_id, cwd: session.cwd };
  }
  const binding = object(session.execution_binding);
  // Colocated Antigravity records are not remote keeper bindings. A pending
  // record must not expose the source checkout as a runnable worktree.
  if (binding?.phase === "colocated_pending_v1" || binding?.phase === "colocated_v1") {
    const pending = binding.phase === "colocated_pending_v1" ? binding : object(binding.pending);
    if (
      binding.schema === 1 &&
      pending?.schema === 1 &&
      pending.phase === "colocated_pending_v1" &&
      session.provider === "antigravity" &&
      session.machine_id &&
      session.machine_id !== "local" &&
      pending.machine_id === session.machine_id &&
      pending.session_id === session.id &&
      typeof pending.preparation_id === "string" &&
      pending.preparation_id.length > 0 &&
      typeof pending.workspace_id === "string" &&
      pending.workspace_id.length > 0 &&
      pending.workspace_id === session.workspace_id &&
      pending.source_path === session.workspace_source_path &&
      typeof pending.source_path === "string" &&
      pending.source_path.startsWith("/") &&
      typeof pending.account_id === "string" &&
      pending.account_id !== "default" &&
      pending.account_id === session.provider_account_id
    ) {
      if (binding.phase === "colocated_pending_v1" && session.cwd === pending.source_path) {
        return { state: "preparing", machineId: session.machine_id, cwd: "Preparing workspace…" };
      }
      const workspace = object(binding.workspace);
      if (
        binding.phase === "colocated_v1" &&
        typeof binding.worktree_incarnation === "string" &&
        binding.worktree_incarnation.length > 0 &&
        workspace?.id === pending.workspace_id &&
        workspace?.worktree_id === session.id &&
        workspace?.source_path === pending.source_path &&
        workspace?.cwd === session.cwd &&
        session.cwd.startsWith("/") &&
        session.cwd !== pending.source_path &&
        !session.cwd.startsWith(`${pending.source_path}/`) &&
        !pending.source_path.startsWith(`${session.cwd}/`)
      ) {
        return { state: "local", machineId: session.machine_id, cwd: session.cwd };
      }
    }
    return { state: "unavailable", cwd: "Execution environment unavailable" };
  }
  // A managed child runs target-local in its Machine-owned read-only snapshot.
  if (
    binding?.schema === 1 &&
    binding.phase === "managed_child" &&
    typeof binding.cwd === "string" &&
    binding.cwd === session.cwd
  ) {
    return { state: "ready", machineId: session.machine_id, cwd: session.cwd };
  }
  const runtime = object(binding?.runtime);
  if (
    binding?.schema === 1 &&
    runtime?.machine_id === session.machine_id &&
    runtime?.cwd === session.cwd
  ) {
    if (binding.phase === "preparing" && typeof binding.machine_id === "string") {
      return {
        state: "preparing",
        machineId: binding.machine_id,
        cwd: "Preparing workspace…",
      };
    }
    const environment = object(binding.environment);
    const workspace = object(binding.workspace);
    if (
      environment?.protocol === 1 &&
      typeof environment.machine_id === "string" &&
      typeof workspace?.cwd === "string" &&
      workspace.cwd.startsWith("/")
    ) {
      return {
        state: "ready",
        machineId: environment.machine_id,
        cwd: workspace.cwd,
      };
    }
  }
  return { state: "unavailable", cwd: "Execution environment unavailable" };
}
