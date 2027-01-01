import { machineAway } from "./machinePresence";
import type { MachineSummary } from "./protocol";

export interface DirectoryProject {
  value: string;
  label: string;
  name: string;
  detail: string;
  parent: string | null;
  hidden: boolean;
}

/** Only registered canonical paths on the same Machine establish ancestry.
 * Display labels and slash-separated names never become identities. */
export function directoryProjects(
  machines: readonly MachineSummary[],
  machineId?: string | null,
): DirectoryProject[] {
  const result = new Map<string, DirectoryProject>();
  const ordered = [...machines].sort((a, b) =>
    Number(b.local) - Number(a.local) || a.id.localeCompare(b.id)
  );
  for (const machine of ordered) {
    if (machineId && machine.id !== machineId) continue;
    for (const workspace of machine.workspaces) {
      const path = workspace.canonical_path.replace(/\/+$/, "");
      const parent = machine.workspaces.filter((candidate) => {
        const prefix = candidate.canonical_path.replace(/\/+$/, "");
        return candidate.id !== workspace.id && prefix &&
          path.startsWith(`${prefix}/`);
      }).sort((a, b) => b.canonical_path.length - a.canonical_path.length)[0];
      const existing = result.get(workspace.id);
      if (existing) {
        existing.detail += ` · ${machine.display_name}`;
      } else {
        result.set(workspace.id, {
          value: workspace.id,
          label: parent
            ? workspace.display_name.split("/").at(-1)!
            : workspace.display_name,
          detail: `${workspace.display_name} · ${machine.display_name}${
            machine.connected ? "" : ` · ${machineAway(machine)}`
          }`,
          name: workspace.display_name,
          parent: parent?.id ?? null,
          hidden: machine.picker_hidden_workspaces?.includes(workspace.id) ?? false,
        });
      }
    }
  }
  // Different Machines may publish different layouts for a shared identity.
  // Keep the preferred Machine's tree and discard dangling/cyclic ancestry.
  for (const entry of result.values()) {
    const seen = new Set([entry.value]);
    let parent = entry.parent;
    while (parent) {
      if (seen.has(parent) || !result.has(parent)) {
        entry.parent = null;
        break;
      }
      seen.add(parent);
      parent = result.get(parent)!.parent;
    }
  }
  return [...result.values()].sort((a, b) => a.label.localeCompare(b.label));
}

/** Resolve canonical IDs before legacy raw display names. */
export function findDirectoryProject(
  projects: readonly DirectoryProject[],
  value: string | null | undefined,
): DirectoryProject | undefined {
  return projects.find((project) => project.value === value) ??
    projects.find((project) => project.name === value);
}

/** Skip concealed rows while keeping their visible descendants reachable. */
export function visibleDirectoryProjects(
  projects: readonly DirectoryProject[],
  selected: string | null | undefined,
  showHidden: boolean,
): readonly DirectoryProject[] {
  if (showHidden) return projects;
  const hidden = new Map(
    projects.filter((project) => project.hidden && project.value !== selected)
      .map((project) => [project.value, project.parent]),
  );
  return projects.filter((project) => !hidden.has(project.value)).map((project) => {
    let parent = project.parent;
    while (parent !== null && hidden.has(parent)) {
      parent = hidden.get(parent) ?? null;
    }
    return project.parent === parent ? project : { ...project, parent };
  });
}

export interface DirectoryProjectRow {
  project: DirectoryProject;
  depth: number;
  branch: boolean;
}

export function directoryProjectRows(
  projects: readonly DirectoryProject[],
  expanded: ReadonlySet<string>,
  search: string,
  selected?: string | null,
  showHidden = false,
): DirectoryProjectRow[] {
  const query = search.trim().toLocaleLowerCase();
  if (query) {
    return projects.filter((p) =>
      (p.hidden && p.value === selected) ||
      `${p.label} ${p.detail}`.toLocaleLowerCase().includes(query)
    )
      .map((project) => ({ project, depth: 0, branch: false }));
  }
  const visible = visibleDirectoryProjects(projects, selected, showHidden);
  const rows: DirectoryProjectRow[] = [];
  const append = (parent: string | null, depth: number) => {
    for (const project of visible.filter((p) => p.parent === parent)) {
      const branch = visible.some((p) => p.parent === project.value);
      rows.push({ project, depth, branch });
      if (branch && expanded.has(project.value)) {
        append(project.value, depth + 1);
      }
    }
  };
  append(null, 0);
  const selectedHidden = visible.find((p) => p.hidden && p.value === selected);
  if (selectedHidden && !rows.some((row) => row.project === selectedHidden)) {
    rows.unshift({ project: selectedHidden, depth: 0, branch: false });
  }
  return rows;
}
