import { projectConfigOptions } from "../../configOptionProjection";
import type { ConfigOption, Envelope, SessionBootstrapResponse, SessionMeta } from "../../protocol";
import { compactModelDisplayLabel } from "../../modelPresentation";
import { contextModel } from "../../modelUsage";
import { currentConfigOptionName } from "../../providerConfigOptions";
import { derive } from "../../derive";
import { waitingOnBackground } from "../../backgroundActivity";
import { RELOAD_HELP, START_TURN_LABEL } from "../../resourceWait";
import { sessionMachinePresentation } from "../../sessionExecution";
import { providerName } from "../../providerPresentation";
import type { SessionFoldersValue } from "../../sessionFolders";
import { folderAncestors, sessionFolderById } from "../../sessionFolders";

export interface PaletteSessionOptions {
  readonly model?: { readonly label: string; readonly raw: string } | undefined;
  readonly reasoning?: string | undefined;
}

export function paletteSessionOptions(
  session: SessionMeta,
  options: readonly ConfigOption[] = [],
): PaletteSessionOptions {
  const model = options.find((option) => option.category === "model" || option.id === "model");
  const raw = typeof model?.currentValue === "string" ? model.currentValue : contextModel(session);
  const reasoning = options.find(
    (option) =>
      option.category === "thought_level" ||
      ["effort", "reasoning_effort", "thought_level"].includes(option.id),
  );
  return {
    ...(raw
      ? { model: { raw, label: compactModelDisplayLabel(currentConfigOptionName(model) ?? raw) } }
      : {}),
    reasoning: currentConfigOptionName(reasoning) ?? undefined,
  };
}

/** Approval/question attention takes precedence over an in-flight turn.
 * Keep the wire status as a separate facet; a session may be both. */
export function paletteSessionState(session: SessionMeta): string {
  const attention = session.attention;
  if (
    (attention?.approvals ?? 0) + (attention?.questions ?? 0) + (attention?.other ?? 0) > 0 ||
    session.awaiting?.needs_owner
  )
    return "Needs you";
  if (session.startup_failed) return "Failed to start";
  if (session.history_unavailable) return "History unavailable";
  if (
    (session.status === "running" || session.status === "exited") &&
    (session.awaiting?.delegations ?? 0) > 0
  )
    return "Waiting for delegated tasks";
  if (
    waitingOnBackground(session.status, session.background_tasks, session.passive_background_tasks)
  )
    return "Waiting for background tasks";
  if (session.resource_wait && session.status !== "busy" && session.status !== "starting")
    return session.resource_wait_action === "reload"
      ? RELOAD_HELP
      : session.resource_wait_kind === "start_turn" ? START_TURN_LABEL : "Waiting for resources";
  if (session.status === "busy") return "Running";
  if (session.status === "running") return "Live";
  if (session.status === "exited") return "Dormant";
  if (session.status === "crashed") return "Crashed";
  if (session.status === "interrupted") return "Interrupted";
  return "Starting";
}

export function paletteSessionIdentity(session: SessionMeta, options: PaletteSessionOptions) {
  return [
    {
      label: "Provider",
      value: providerName(
        session.provider,
        session.provider_version,
        session.provider_generation_digest,
      ),
    },
    { label: "Model", value: options.model?.raw ?? "Not reported" },
    { label: "Reasoning", value: options.reasoning ?? "Not reported" },
    { label: "Machine", value: sessionMachinePresentation(session).label },
    { label: "Workspace", value: session.workspace_source_path ?? session.cwd },
    { label: "State", value: paletteSessionState(session) },
  ];
}

export function paletteFolderPath(
  folders: SessionFoldersValue | undefined,
  id: string | null,
): string {
  if (!folders || !id) return "Global";
  return (
    [...folderAncestors(folders, id).reverse(), id]
      .map((key) => sessionFolderById(folders, key)?.name)
      .filter(Boolean)
      .join("/") || "Global"
  );
}

export function paletteExcerpt(text: string, limit = 420): string {
  const trimmed = text.trim();
  return trimmed.length > limit ? `${trimmed.slice(0, limit).trimEnd()}…` : trimmed;
}

/** Project the actual conversation tail, not tool output or hidden thought.
 * Only the selected preview's bounded tail is derived. */
export function paletteConversationExcerpt(events: Envelope[]): { user?: string; agent?: string } {
  const items = derive(events);
  const excerpts: { user?: string; agent?: string } = {};
  for (let index = items.length - 1; index >= 0; index--) {
    const item = items[index]!;
    if (item.kind !== "message") continue;
    const text = item.chunks
      .map((chunk) =>
        chunk.type === "text"
          ? chunk.text
          : chunk.type === "file"
            ? `[File: ${chunk.name}]`
            : "[Image]",
      )
      .join("")
      .trim();
    if (!text) continue;
    if (item.role === "user" && excerpts.user === undefined) excerpts.user = paletteExcerpt(text);
    if (item.role === "assistant" && excerpts.agent === undefined) {
      const last = text.split("\n").findLast((line) => line.trim()) ?? text;
      excerpts.agent = paletteExcerpt(last, 280);
    }
    if (excerpts.user !== undefined && excerpts.agent !== undefined) break;
  }
  return excerpts;
}

export interface PaletteBootstrapReading {
  readonly timeline?: Envelope[] | undefined;
  readonly options?: ConfigOption[] | undefined;
  readonly queued?: number | undefined;
  readonly drafts?: number | undefined;
}

export function paletteBootstrapReading(
  payload: SessionBootstrapResponse,
  id: string,
): PaletteBootstrapReading {
  const reading: {
    timeline?: Envelope[];
    options?: ConfigOption[];
    queued?: number;
    drafts?: number;
  } = {};
  for (const message of payload.messages ?? []) {
    if (message.type === "snapshot" && message.session_id === id)
      reading.timeline = message.events.filter((event) => event.session_id === id);
    else if (message.type === "config_options" && message.session_id === id)
      reading.options = projectConfigOptions(message.options);
    else if (message.type === "sync_patch" && message.state === `queue:${id}`) {
      const value = message.value as { queue?: unknown; drafts?: unknown } | null;
      if (Array.isArray(value?.queue)) reading.queued = value.queue.length;
      if (Array.isArray(value?.drafts)) reading.drafts = value.drafts.length;
    }
  }
  return reading;
}
