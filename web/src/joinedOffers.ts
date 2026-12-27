import type { Attachment } from "./attachments";
import { joinedSession } from "./joinedSession";
import type { ConfigOption, SessionMeta } from "./protocol";

type Offers = Pick<SessionMeta, "next_options" | "next_mode" | "next_uploads" | "next_steer_prompt">;
const supported = new Set(["model", "effort", "reasoning_effort", "thought_level"]);

export function offeredControls(id: string, row: Offers | undefined, options: readonly ConfigOption[]) {
  const offer = joinedSession(id) ? row : undefined;
  const prompt = offer?.next_steer_prompt;
  const mode = options.find((option) => option.id === "mode" && option.options.length > 0);
  return {
    mode: offer?.next_mode === true ? mode : undefined,
    options: offer?.next_options === true
      ? options.filter((option) => supported.has(option.id) && option.options.length > 0)
      : [],
    attach: offer?.next_uploads === true,
    prompt: typeof prompt === "string" && prompt.trim() ? prompt : undefined,
  };
}

interface Intent {
  session: string;
  prompt: string;
  text: string;
  operation: string;
}
type Result = { state: string; reason?: string };
export type Guidance = Intent & Result;
export type Steer = (session: string, prompt: string, text: string, operation: string) => Promise<Result>;
type Tab = Pick<Storage, "getItem" | "setItem">;

export function guidanceKey(session: string) {
  return "matrix:guidance:" + session;
}

export function readGuidance(tab: Tab, session: string): Guidance | null {
  const raw = tab.getItem(guidanceKey(session));
  if (raw === null) return null;
  const saved: Guidance = JSON.parse(raw);
  if (saved.session !== session || typeof saved.text !== "string" || typeof saved.operation !== "string") {
    throw new Error("Cannot read saved guidance");
  }
  return saved;
}

// This is a read-only local receipt. Neither reopening nor losing the reply queues a prompt.
export async function sendGuidance(tab: Tab, intent: Intent, current: string | undefined, send: Steer) {
  const { session, prompt, text, operation } = intent;
  if (!joinedSession(session) || !prompt || current !== prompt || !text.trim() ||
      text.trimStart().startsWith("/") || readGuidance(tab, session)) return null;
  const key = guidanceKey(session);
  const pending = { ...intent, state: "unclear" };
  tab.setItem(key, JSON.stringify(pending));
  try {
    const { state, reason } = await send(session, prompt, text, operation);
    const result = { ...intent, state, ...(reason ? { reason } : {}) };
    if (readGuidance(tab, session)?.operation === operation) tab.setItem(key, JSON.stringify(result));
    return result;
  } catch {
    return pending;
  }
}

// Joined upload slots are images. Files travel as resource blocks from the tray.
export function inlineDraftFiles(sessionId: string, added: Attachment[]): Attachment[] {
  return joinedSession(sessionId) ? added.filter((file) => file.isImage) : added;
}
