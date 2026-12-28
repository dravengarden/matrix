const URL_LIKE = /^(?:\/\/|#|[a-z][a-z0-9+.-]*:(?!\d))/i;
const LINE = /(?::(\d{1,9})(?::\d+)?(?:-\d+(?::\d+)?)?|#L(\d{1,9})(?:C\d+)?(?:-L?\d+(?:C\d+)?)?)$/;

interface FileLink {
  readonly path: string;
  readonly line?: number;
}

// Return a relative path, never a root supplied by the worker. Older
// summaries expose the checkout's session and subfolder but no full path.
export function fileLink(
  session: string,
  folder: string,
  href: string,
  worktree?: string,
): FileLink | "outside" | undefined {
  let text = href.trim();
  if (!text || text === "/" || URL_LIKE.test(text)) return;
  const found = LINE.exec(text);
  const line = Number(found?.[1] ?? found?.[2] ?? 0);
  if (found) text = text.slice(0, found.index);
  try {
    text = decodeURIComponent(text);
  } catch {
    // A file name may have a plain percent sign.
  }
  if (text.startsWith("/")) {
    if (worktree) {
      if (!text.startsWith(worktree + "/")) return "outside";
      text = text.slice(worktree.length + 1);
    } else {
      const top = "/" + session + "/" + (folder ? folder + "/" : "");
      const at = text.indexOf(top);
      if (at < 0) return "outside";
      text = text.slice(at + top.length);
    }
  }
  if (text.startsWith("~") || /[\\\p{Cc}]/u.test(text)) return "outside";
  const parts: string[] = [];
  for (const part of text.split("/")) {
    if (!part || part === ".") continue;
    if (part === "..") {
      if (!parts.pop()) return "outside";
    } else parts.push(part);
  }
  if (!parts.length) return "outside";
  return { path: parts.join("/"), ...(line ? { line } : {}) };
}

// Only links in transcript Markdown belong to this adapter. Leave file
// previews, product links and web addresses to their own navigation.
export function transcriptLink(
  event: MouseEvent,
  follow: (session: string, href: string) => boolean,
): void {
  if (
    !(event.target instanceof Element) ||
    event.defaultPrevented ||
    event.button !== 0 ||
    event.metaKey ||
    event.ctrlKey ||
    event.shiftKey ||
    event.altKey
  )
    return;
  const link = event.target.closest("a[target='_blank']");
  const session = link
    ?.closest("[data-transcript-session]")
    ?.getAttribute("data-transcript-session");
  const href = link?.getAttribute("href");
  if (!session?.startsWith("n-") || !href || !follow(session, href)) return;
  event.preventDefault();
  event.stopPropagation();
}
