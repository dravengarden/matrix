import { joinedSession } from "../joinedSession";
import { resolveWorkspacePath } from "../mobile/review/reviewLinkTarget";
import type { WorkspaceOpenRef } from "../widgets/widgetDocument";
import { heldReason } from "./serviceFunctions";
import { sessionMeta } from "./sessionOffers";

const URL_LIKE = /^(?:\/\/|#|[a-z][a-z0-9+.-]*:(?!\d))/i;
const LINE = /(?::(\d{1,9})(?::\d+)?(?:-\d+(?::\d+)?)?|#L(\d{1,9})(?:C\d+)?(?:-L?\d+(?:C\d+)?)?)$/;

export interface FileLink {
  readonly path: string;
  readonly line?: number;
}

/** A link of an answer that names a file: where it is in the checkout,
 * "outside" for any other place, or nothing for a web address. Agents write
 * the path on the Machine, whose checkout directory carries the session ID. */
export function fileLink(session: string, folder: string, href: string): FileLink | "outside" | undefined {
  let text = href.trim();
  if (text === "" || text === "/" || URL_LIKE.test(text)) return undefined;
  const found = LINE.exec(text);
  const line = Number(found?.[1] ?? found?.[2] ?? 0);
  if (found) text = text.slice(0, found.index);
  try {
    text = decodeURIComponent(text);
  } catch {
    // A name with a plain percent sign.
  }
  if (text.startsWith("/")) {
    const top = `/${session}/`;
    const at = text.indexOf(top);
    if (at < 0) return "outside";
    text = text.slice(at + top.length);
    if (folder !== "") {
      if (!text.startsWith(folder + "/")) return "outside";
      text = text.slice(folder.length + 1);
    }
  } else if (text.startsWith("~")) return "outside";
  const path = resolveWorkspacePath("", text);
  if (path === undefined) return "outside";
  return line > 0 ? { path, line } : { path };
}

/** Takes a click on a link of a conversation. False leaves it to the page. */
export function followFileLink(
  session: string,
  href: string,
  open: (ref: Extract<WorkspaceOpenRef, { kind: "file" }>) => void,
  tell: (reason: string) => void,
): boolean {
  if (!joinedSession(session)) return false;
  const row = sessionMeta(session);
  const link = fileLink(session, row?.next_folder ?? "", href);
  if (link === undefined) return false;
  const held = heldReason("session.files", session, row);
  if (held) tell(held);
  else if (link === "outside") tell("This file is not in the checkout of this session.");
  else open({ kind: "file", ...link });
  return true;
}
