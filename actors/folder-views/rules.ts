import { decodeAnswer, Refusal, type T_Command, type T_Answer } from "./contract.generated.ts";

// The host has already scoped every folder, session and explicit placement.
export function view(command: T_Command): T_Answer | Refusal {
  const [fact] = command.facts;
  if (fact === undefined) return new Refusal();
  const ids = new Set<string>();
  const projects = new Map<string, string>();
  for (const folder of fact.folders) {
    ids.add(folder.id);
    if (
      folder.project !== null &&
      folder.trashed_at_ms === undefined &&
      !projects.has(folder.project)
    )
      projects.set(folder.project, folder.id);
  }
  const placement = Object.fromEntries(
    Object.entries(fact.placement).filter(([, id]) => id === "" || ids.has(id)),
  );
  const display = fact.queries.map(({ session, project }) => {
    if (Object.hasOwn(placement, session)) {
      const id = placement[session];
      return id === "" ? null : id;
    }
    return project === null ? null : (projects.get(project) ?? null);
  });
  return decodeAnswer({ display, snapshot: { folders: fact.folders, placement } });
}
