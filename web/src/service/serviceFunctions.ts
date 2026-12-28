import { joinedSession } from "../joinedSession";
import type { SessionMeta } from "../protocol";

/** The one list of functions the new Matrix does not serve everywhere yet.
 *
 * Components, commands and deep links ask here, never the session ID. To
 * switch a finished function on, delete its line, or name the offer the
 * service makes for it. A function that is not listed works. */
export const SERVICE_LATER = "Not available in the new Matrix yet";

type SessionOffers = Pick<
  SessionMeta,
  "next_options" | "next_mode" | "next_uploads" | "next_steer_prompt" | "next_queue" | "next_files" | "next_tree" | "next_changes" | "next_calls" | "next_commands"
>;
type RowOffer = "options" | "mode" | "uploads" | "steer" | "queue" | "files" | "tree" | "changes" | "calls" | "code" | "workTabs" | "commands";
/** Offered for every session alike, so the adapter names it once. */
type PageOffer = "rename" | "trash";
type Offer = RowOffer | PageOffer;
interface Rule {
  /** "session" follows the conversation, "page" the whole page. */
  readonly scope: "session" | "page";
  /** Enabled once the service offers this. Without it: later. */
  readonly offer?: Offer;
  /** Said instead of the common sentence when that would be untrue. */
  readonly reason?: string;
}
const session: Rule = { scope: "session" };
const page: Rule = { scope: "page" };

export const SERVICE_RULES = {
  // Composer
  "composer.attach": { scope: "session", offer: "uploads" },
  "composer.model": { scope: "session", offer: "options" },
  "composer.mode": { scope: "session", offer: "mode" },
  "composer.steer": {
    scope: "session",
    offer: "steer",
    reason: "Steer is available only while a turn runs that accepts it",
  },
  // The delivery menu targets a turn the old way. The new Matrix has a button.
  "delivery.steer": { scope: "session", reason: "Use the Steer button beside the message" },
  "composer.slash": { scope: "session", offer: "commands" },
  "composer.mention": { scope: "session", offer: "files" },
  "composer.sendFirst": session,
  "composer.checkpoint": session,
  "composer.sendAndPause": session,
  "composer.saveDraft": session,
  "composer.drafts": session,
  "composer.sideQuestion": session,
  "composer.activity": { scope: "session", offer: "calls" },
  // Queue rows
  "queue.edit": { scope: "session", offer: "queue" },
  "queue.withdraw": { scope: "session", offer: "queue" },
  "queue.reorder": { scope: "session", offer: "queue" },
  "queue.sendNow": session,
  "queue.toDraft": session,
  "queue.pause": session,
  "queue.clear": session,
  // The running session
  "session.settings": session,
  "session.context": session,
  "session.compact": session,
  "session.clear": session,
  "session.reload": session,
  "session.fork": session,
  "session.signIn": session,
  "session.providerUpdate": session,
  // The calls of the session: each one opens, none can be stopped or cleared.
  "session.subagents": { scope: "session", offer: "calls" },
  "call.stop": session,
  "call.clear": session,
  // Beside the conversation: files and changes, the other kinds of tab are held.
  "session.workTabs": { scope: "session", offer: "workTabs" },
  // The code screen of a phone, which shows files and changes but no calls.
  "session.code": { scope: "session", offer: "code" },
  "session.files": { scope: "session", offer: "tree" },
  "session.changes": { scope: "session", offer: "changes" },
  "session.otherTabs": session,
  "session.review": session,
  "session.extensions": session,
  // The conversation
  "message.fork": session,
  "message.pin": session,
  "message.document": session,
  "conversation.branches": session,
  "conversation.pages": session,
  // One row of the session list
  "session.info": session,
  "session.rename": { scope: "session", offer: "rename" },
  "session.move": session,
  "session.mute": session,
  "session.hibernate": session,
  "session.trash": { scope: "session", offer: "trash" },
  "session.deletePermanently": session,
  // The rest of the page
  "page.folders": page,
  "page.trash": { scope: "page", offer: "trash" },
  "page.emptyTrash": page,
  "page.browsers": page,
  "page.documents": page,
  "page.drafts": page,
  "page.undo": page,
  "page.evals": page,
  "settings.agents": page,
  "settings.providers": page,
  "settings.machines": page,
  "settings.usage": page,
  "settings.integration": page,
  "settings.automations": page,
  "settings.observability": page,
  "settings.upgrades": page,
  // Push of the new Matrix sits with its sign-out on the account page.
  "settings.notifications": { scope: "page", reason: "Notifications of the new Matrix are under Account" },
  "settings.experiments": page,
  "settings.about": page,
  "settings.security": page,
  "settings.translation": page,
} satisfies Record<string, Rule>;
export type ServiceFunction = keyof typeof SERVICE_RULES;

/** The function behind one kind of tab beside the conversation. */
export function tabFunction(surface: { readonly kind: string; readonly itemId?: string }): ServiceFunction {
  if (surface.kind === "review")
    return surface.itemId?.startsWith("file:") ? "session.files" : "session.changes";
  if (surface.kind === "doc" && surface.itemId?.startsWith("message:")) return "message.document";
  if (["tasks", "call", "session"].includes(surface.kind)) return "session.subagents";
  return surface.kind === "artifact" || surface.kind === "doc" ? "session.files" : "session.otherTabs";
}

/** Set by the adapter when the page has no old server behind it. */
export function newServiceOnly(): boolean {
  return (globalThis as { matrixOnlyNew?: unknown }).matrixOnlyNew === true;
}

function pageOffered(offer: PageOffer): boolean {
  return (
    (globalThis as { matrixOffers?: Partial<Record<PageOffer, unknown>> }).matrixOffers?.[offer] ===
    true
  );
}
const offered: Record<RowOffer, (row: SessionOffers) => boolean> = {
  options: (row) => row.next_options === true,
  mode: (row) => row.next_mode === true,
  uploads: (row) => row.next_uploads === true,
  steer: (row) => Boolean(row.next_steer_prompt?.trim()),
  queue: (row) => row.next_queue !== undefined,
  files: (row) => row.next_files === true,
  tree: (row) => row.next_tree === true,
  changes: (row) => row.next_changes === true,
  calls: (row) => row.next_calls === true,
  code: (row) => row.next_tree === true || row.next_changes === true,
  workTabs: (row) => row.next_tree === true || row.next_changes === true || row.next_calls === true,
  commands: (row) => Array.isArray(row.next_commands),
};

/** Why the function is held, or undefined when it works. */
export function heldReason(
  fn: ServiceFunction,
  id?: string | null,
  offers?: SessionOffers,
): string | undefined {
  const rule: Rule = SERVICE_RULES[fn];
  const applies = newServiceOnly() || (rule.scope === "session" && joinedSession(id ?? undefined));
  if (!applies) return undefined;
  if (rule.offer === "rename" || rule.offer === "trash") {
    if (pageOffered(rule.offer)) return undefined;
  } else if (rule.offer && offers && offered[rule.offer](offers)) return undefined;
  // The service offers them, only this session has none yet.
  if (rule.offer === "commands" && typeof offers?.next_commands === "string")
    return offers.next_commands;
  return rule.reason ?? SERVICE_LATER;
}

export interface ServiceMark {
  "data-service-later"?: string;
  "aria-disabled"?: true;
  "aria-description"?: string;
}
/** Spread on one control. Nothing at all is added while the function works. */
export function heldMark(reason: string | undefined): ServiceMark {
  return reason
    ? { "data-service-later": reason, "aria-disabled": true, "aria-description": reason }
    : {};
}
export function serviceMark(
  fn: ServiceFunction,
  id?: string | null,
  offers?: SessionOffers,
): ServiceMark {
  return heldMark(heldReason(fn, id, offers));
}

/** Desktop command IDs (exact, or a prefix ending in "."), so no shortcut,
 * palette entry or leader key reaches a held function. */
const COMMANDS: readonly (readonly [string, ServiceFunction, "row"?])[] = [
  ["composer.slash", "composer.slash"],
  ["composer.reference", "composer.mention"],
  ["composer.attach", "composer.attach"],
  ["composer.attachLocal", "composer.attach"],
  ["composer.jumpFront", "composer.sendFirst"],
  ["composer.savePending", "composer.saveDraft"],
  ["composer.currentTurn", "composer.steer"],
  ["prompt.focusDrafts", "composer.drafts"],
  ["prompt.focusCalls", "session.subagents"],
  ["prompt.compact", "session.compact"],
  ["prompt.clear", "session.clear"],
  ["prompt.pauseQueue", "queue.pause"],
  ["pending.", "queue.sendNow"],
  ["topbar.runConfiguration", "session.settings"],
  ["topbar.replaceOrFork", "session.fork"],
  ["session.replaceOrFork", "session.fork"],
  ["topbar.usage", "settings.usage"],
  ["topbar.reauthenticate", "session.signIn"],
  ["topbar.providerUpdate", "session.providerUpdate"],
  ["topbar.reload", "session.reload"],
  ["conversation.toggleProjection", "conversation.pages"],
  ["conversation.stopSubagent", "call.stop"],
  ["tasks.stop", "call.stop"],
  ["conversation.reader.branches", "conversation.branches"],
  ["session.branches", "conversation.branches"],
  ["stage.wn", "session.workTabs"],
  ["stage.wo", "session.workTabs"],
  ["workspace.btw", "composer.sideQuestion"],
  ["workspace.reviewSwitcher", "session.review"],
  ["workspace.extensions", "session.extensions"],
  ["review.history", "session.review"],
  ["review.worktrees", "session.review"],
  ["review.pulls", "session.review"],
  ["review.context", "session.review"],
  ["review.explain", "session.review"],
  ["review.delegate", "session.review"],
  ["review.check", "session.review"],
  ["review.", "session.changes"],
  ["item.rename", "session.rename", "row"],
  ["tabs.renameFocused", "session.rename", "row"],
  ["session.moveToFolder", "session.move", "row"],
  ["session.folder.new", "page.folders"],
  ["session.folders.organize", "page.folders"],
  ["undo.history", "page.undo"],
  ["evals.open", "page.evals"],
  ["sessions.view.trash", "page.trash"],
  ["sessions.view.automations", "settings.automations"],
  ["account.devices", "settings.security"],
  ["account.passkeys", "settings.security"],
  ["account.sessions", "settings.security"],
];
const commandRule = (id: string) =>
  COMMANDS.find(([key]) => (key.endsWith(".") ? id.startsWith(key) : id === key));
export function commandCanBeHeld(id: string): boolean {
  return commandRule(id) !== undefined;
}
/** A "row" command acts on the focused row, which need not be the open
 * session. The row's own check answers for it when both servers are here. */
export function commandHeld(
  id: string,
  session?: string | null,
  offers?: SessionOffers,
): string | undefined {
  const rule = commandRule(id);
  return rule && heldReason(rule[1], rule[2] ? null : session, offers);
}

/** Composer toolbar commands by their ID in composerCommands.tsx. */
export function heldToolbar(
  id: string,
  session: string,
  offers?: SessionOffers,
): string | undefined {
  if (id === "mention") return heldReason("composer.mention", session, offers);
  if (id === "slash") return heldReason("composer.slash", session, offers);
  return id === "attach" ? heldReason("composer.attach", session, offers) : undefined;
}

const DELIVERY: Readonly<Record<string, ServiceFunction>> = {
  steer: "delivery.steer",
  wrap_up: "delivery.steer",
  checkpoint: "composer.checkpoint",
  front: "composer.sendFirst",
  pause: "composer.sendAndPause",
  save_draft: "composer.saveDraft",
};
/** Rows of the delivery menu. "Next turn" and "Stop turn" work. */
export function heldDelivery(id: string | undefined, session: string): string | undefined {
  const fn = id === undefined ? undefined : DELIVERY[id];
  return fn && heldReason(fn, session);
}

/** Every address a settings page can be opened with. Appearance, reading,
 * code and editor belong to the device; the account page carries sign-out
 * and push of the new Matrix. */
const SETTINGS: Readonly<Record<string, ServiceFunction>> = {
  agent: "settings.agents",
  agents: "settings.agents",
  providers: "settings.providers",
  machines: "settings.machines",
  usage: "settings.usage",
  integration: "settings.integration",
  automations: "settings.automations",
  observability: "settings.observability",
  logs: "settings.observability",
  upgrades: "settings.upgrades",
  notifications: "settings.notifications",
  experiments: "settings.experiments",
  evals: "page.evals",
  info: "settings.about",
};
/** The desktop sections by their fixed index (see controlCenterTabs.ts). */
const SECTIONS: readonly (keyof typeof SETTINGS | undefined)[] = [
  undefined, // Appearance & Reading
  undefined, // Editor & Keys
  "notifications",
  "agent",
  "providers",
  "machines",
  "usage",
  "observability",
  "upgrades",
  undefined, // Account, Security & Diagnostics
  "integration",
  "automations",
];
export function heldSettings(tab: string | null | undefined): string | undefined {
  const fn = tab ? SETTINGS[tab] : undefined;
  return fn && heldReason(fn);
}
export function heldSection(index: number): string | undefined {
  return heldSettings(SECTIONS[index]);
}

/** The views of the desktop navigator, and the rows the phone shows instead. */
export function heldView(view: string): string | undefined {
  if (view === "trash") return heldReason("page.trash");
  return view === "automations" ? heldReason("settings.automations") : undefined;
}

/** Row commands of the session list, which keys and events also reach. */
const ROWS: Readonly<Record<string, readonly [ServiceFunction, ServiceFunction]>> = {
  // command: [on a session, on a folder, draft or other row]
  move: ["session.move", "page.folders"],
  newFolder: ["page.folders", "page.folders"],
  rename: ["session.rename", "page.folders"],
  trash: ["session.trash", "page.folders"],
  preferences: ["session.settings", "page.folders"],
  replaceOrFork: ["session.fork", "page.folders"],
};
export function heldRow(command: string, id: string | undefined): string | undefined {
  const fns = Object.hasOwn(ROWS, command) ? ROWS[command] : undefined;
  return fns && heldReason(id === undefined ? fns[1] : fns[0], id);
}
