import type { T_FilePart, T_Tree } from "../crates/service/contract.generated.ts";

// Use only the Machine's visible directory entries and ordinary text reads.
// The old page distinguishes a partial search from an exhaustive one.
export async function contentSearch(
  query: URLSearchParams,
  signal: AbortSignal,
  tree: (path: string) => Promise<T_Tree>,
  file: (path: string) => Promise<T_FilePart>,
): Promise<Response> {
  const needle = query.get("q") ?? "";
  const limit = Number(query.get("limit") ?? 100);
  if (
    needle === "" ||
    /[\r\n]/.test(needle) ||
    new TextEncoder().encode(needle).length > 256 ||
    !Number.isInteger(limit) ||
    limit < 1 ||
    limit > 100
  )
    return Response.json({ error: "Invalid search" }, { status: 422 });
  const pattern = new RegExp(RegExp.escape(needle), /\p{Uppercase}/u.test(needle) ? "u" : "iu");
  const end = performance.now() + 4000;
  const pending = [{ path: "", directory: true }];
  let reads = 0;
  let bytes = 0;
  let filesSkipped = 0;
  let filesScanned = 0;
  let filesCapped = 0;
  const matches: object[] = [];
  let stopped: string | null = null;
  const finish = (reason: string | null) =>
    Response.json(
      {
        apiVersion: 1,
        matches,
        filesScanned,
        filesSkipped,
        filesCapped,
        stopped: reason,
      },
      { headers: { "cache-control": "no-store" } },
    );
  for (const { path, directory } of pending) {
    signal.throwIfAborted();
    if (performance.now() >= end) return finish("deadline");
    if (++reads > 32) return finish("files");
    if (directory) {
      const list = await tree(path);
      if (list.truncated) stopped = "files";
      for (const entry of list.entries) {
        if (pending.length >= 128) {
          stopped = "files";
          break;
        }
        pending.push({
          path: path !== "" ? path + "/" + entry.name : entry.name,
          directory: entry.directory,
        });
      }
      continue;
    }
    const part = await file(path);
    signal.throwIfAborted();
    bytes += new TextEncoder().encode(part.text).length;
    if (bytes > 2 * 1024 * 1024) return finish("bytes");
    if (part.binary === true || (part.media != null && part.media !== "")) {
      filesSkipped++;
      continue;
    }
    if (part.next !== undefined || part.limited === true) stopped = "bytes";
    filesScanned++;
    let count = 0;
    for (const [index, line] of part.text.split(/\r?\n/).entries()) {
      const column = line.search(pattern);
      if (column < 0) continue;
      if (++count > 20) {
        filesCapped++;
        break;
      }
      const prefix = Array.from(line).slice(0, 400).join("");
      const textTruncated = prefix.length < line.length;
      matches.push({
        path,
        line: index + 1,
        column: column + 1,
        text: textTruncated ? prefix + "…" : prefix,
        textTruncated,
      });
      if (matches.length >= limit) return finish("limit");
    }
  }
  return finish(stopped);
}
