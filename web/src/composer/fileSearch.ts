import { apiFetch, apiFetchJson } from "../api/httpClient";

export interface FoundFiles {
  readonly files: readonly string[];
  /** Why nothing could be searched. Shown in the place of the files. */
  readonly notice?: string;
}

/** File names for an `@` reference, already ranked. A failure finds nothing. */
export async function searchFiles(sessionId: string, query: string): Promise<FoundFiles> {
  const url = `/api/sessions/${encodeURIComponent(sessionId)}/files?q=${encodeURIComponent(query)}&limit=20`;
  try {
    const r = await apiFetch(url);
    if (!r.ok) return { files: [] };
    const found = (await apiFetchJson(r)) as { files?: unknown; notice?: unknown };
    return {
      files: Array.isArray(found.files) ? found.files : [],
      ...(typeof found.notice === "string" && { notice: found.notice }),
    };
  } catch {
    return { files: [] }; // transient, drop silently
  }
}
