import type { SidebarUnavailable } from "./store/types";

/** An older server never sends this state; then nothing is known to be missing. */
export function decodeSidebarUnavailable(value: unknown): SidebarUnavailable {
  const fields = typeof value === "object" && value !== null ? value as Record<string, unknown> : {};
  return { folders: fields["folders"] === true, order: fields["order"] === true };
}

/** The words of the notice above the session list, or null if there is nothing to say. */
export function sidebarUnavailableNotice({ folders, order }: SidebarUnavailable): { title: string; body: string } | null {
  if (!folders && !order) return null;
  const what = folders && order ? "Folders and the sidebar order" : folders ? "Folders" : "The sidebar order";
  return {
    title: `${what} cannot be read now`,
    body: "This does not mean that anything was deleted. Changes are refused until the server can read them again.",
  };
}
