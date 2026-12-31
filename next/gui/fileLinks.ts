import { isTruthy } from "./truth.ts";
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
  if (text === "" || text === "/" || URL_LIKE.test(text)) return;
  const found = LINE.exec(text);
  const line = Number(found?.[1] ?? found?.[2] ?? 0);
  if (found != null) text = text.slice(0, found.index);
  try {
    text = decodeURIComponent(text);
  } catch {
    // A file name may have a plain percent sign.
  }
  if (text.startsWith("/")) {
    if ((worktree != null && worktree !== "")) {
      if (!text.startsWith(worktree + "/")) return "outside";
      text = text.slice(worktree.length + 1);
    } else {
      const top = "/" + session + "/" + (folder !== "" ? folder + "/" : "");
      const at = text.indexOf(top);
      if (at < 0) return "outside";
      text = text.slice(at + top.length);
    }
  }
  if (text.startsWith("~") || /[\\\p{Cc}]/u.test(text)) return "outside";
  const parts: string[] = [];
  for (const part of text.split("/")) {
    if (part === "" || part === ".") continue;
    if (part === "..") {
      if (!isTruthy(parts.pop())) return "outside";
    } else parts.push(part);
  }
  if (parts.length === 0) return "outside";
  return { path: parts.join("/"), ...((line !== 0 && !Number.isNaN(line)) ? { line } : {}) };
}

const host = (text: string): string | undefined => {
  try {
    return new URL(/^www\./i.test(text) ? "https://" + text : text).host.replace(/^www\./, "");
  } catch {
    return undefined;
  }
};

/** Why a link of an answer should not simply open, or undefined. */
export function linkDoubt(text: string, href: string): { readonly notice: string; readonly again?: true } | undefined {
  const shown = text.trim();
  // The page removes addresses of kinds it does not allow, and a section
  // names no place here. Both would open this page once more in a new window.
  // "#name=…" and "#name/…" are places of this page and stay its own.
  if (href === "" || /^#[^=/]*$/.test(href)) return { notice: "This link has no address that Matrix opens." };
  // Markdown takes the address of a repository for a mail address.
  if (/^mailto:git@/i.test(href)) return { notice: shown + " is a repository address, not a mail address. Select it to copy it." };
  // Only a text that is itself an address can promise another place. A file
  // name such as main.rs looks like a host, so a bare name is not compared.
  if (!/^(?:https?:\/\/|www\.)\S+$/i.test(shown)) return undefined;
  const promised = host(shown);
  const real = /^https?:/i.test(href) ? host(href) : undefined;
  return promised !== undefined && real !== undefined && promised !== real
    ? { notice: `This link shows ${promised} but leads to ${real}. Press it again to open ${real}.`, again: true }
    : undefined;
}

let warned: { readonly link: Element; readonly until: number } | undefined;

/** The real target on hover, also in the installed page without a status bar. */
export function linkTarget(event: Event): void {
  const link = event.target instanceof Element
    ? event.target.closest("[data-transcript-session^='n-'] [data-md-root] a[target='_blank']") : null;
  const href = link?.getAttribute("href");
  if (link != null && (href != null && href !== "") && /^(?:https?|mailto|tel):/i.test(href)) link.setAttribute("title", href);
}

// Only links in transcript Markdown belong to this adapter. Leave file
// previews, product links and web addresses to their own navigation.
export function transcriptLink(
  event: MouseEvent,
  follow: (session: string, href: string) => boolean,
  tell: (notice: string) => void,
): void {
  // The middle button opens a window too, the right one only its menu.
  if (!(event.target instanceof Element) || event.defaultPrevented || event.button > 1) return;
  const link = event.target.closest("a[target='_blank']");
  const session = link
    ?.closest("[data-transcript-session]")
    ?.getAttribute("data-transcript-session");
  const href = link?.getAttribute("href");
  if (link == null || session?.startsWith("n-") !== true || href === undefined || href === null) return;
  const doubt = linkDoubt(link.textContent, href);
  if (doubt != null && !(doubt.again && warned?.link === link && warned.until > Date.now())) {
    if (doubt.again) warned = { link, until: Date.now() + 15_000 };
    event.preventDefault();
    event.stopPropagation();
    tell(doubt.notice);
    return;
  }
  if (event.button !== 0 || event.metaKey || event.ctrlKey || event.shiftKey || event.altKey ||
      !follow(session, href)) return;
  event.preventDefault();
  event.stopPropagation();
}
