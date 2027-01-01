import { apiFetch, apiFetchJson, apiFetchText } from "./api/httpClient";
import { machineAway } from "./machinePresence";
import type { MachineSummary } from "./protocol";

export interface MachineProjectPolicy {
  agent_mode: "disabled" | "local" | "remote" | "either";
  hosts_projects: boolean;
  remote_targets: string[] | null;
}

export interface ProjectPolicies {
  schema: number;
  revision: string;
  default_runtime_machine_id: string | null;
  machines: Record<string, MachineProjectPolicy>;
}

export const defaultProjectPolicy: MachineProjectPolicy = {
  agent_mode: "either",
  hosts_projects: true,
  remote_targets: null,
};

export interface ProjectChoice {
  value: string;
  label: string;
  help: string;
  machineId: string;
  projectId: string;
  name: string;
  hierarchyPath: string[];
  hidden: boolean;
}

/** Labels may contain slashes; neither labels nor host paths are route keys. */
export function projectChoices(
  machines: readonly MachineSummary[],
  policies: ProjectPolicies,
): ProjectChoice[] {
  return machines.filter((machine) =>
    (policies.machines[machine.id] ?? defaultProjectPolicy).hosts_projects
  ).flatMap((machine) =>
    machine.workspaces.map((project) => ({
      value: JSON.stringify([machine.id, project.id]),
      label: `${machine.display_name}/${project.display_name}`,
      help: `${project.canonical_path}${machine.connected ? "" : ` · ${machineAway(machine)}`}`,
      machineId: machine.id,
      projectId: project.id,
      name: project.display_name,
      hidden: machine.picker_hidden_workspaces?.includes(project.id) ?? false,
      hierarchyPath: [
        machine.display_name,
        ...project.display_name.split("/").filter(Boolean),
      ],
    }))
  );
}

export async function projectJson<T>(
  url: string,
  init?: RequestInit,
): Promise<T> {
  const response = await apiFetch(url, { cache: "no-store", ...init });
  if (!response.ok) {
    throw new Error(
      (await apiFetchText(response)).trim() || "Matrix project request failed",
    );
  }
  return await apiFetchJson(response) as T;
}
