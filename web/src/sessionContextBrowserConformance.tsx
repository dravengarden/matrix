import { runAgentBrowserChecks } from "./agents/agentBrowserChecks";
/** Product components with isolated HTTP/socket fixtures; no Provider calls. */
import { createRoot } from "react-dom/client";
import { flushSync } from "react-dom";
import { useState } from "react";
import { Box, CssBaseline, Divider, Typography } from "@mui/material";
import { BrowserProductTheme } from "./browserProductTheme";
import { SurfaceContext } from "./surface/SurfaceProfile";
import { classifySurface } from "./surface/profile";
import { SessionContextSettings } from "./SessionContextSettings";
import { ComposerWorkspace } from "./Composer";
import { DesktopWorkspaceProvider } from "./desktop/DesktopWorkspaceController";
import { DesktopCommandProvider } from "./desktop/commands/DesktopCommandProvider";
import { expandComposerStackPanel } from "./composerStackAccordion";
import { PreparingConversation } from "./PreparingConversation";
import { DeleteSessionShell } from "./DeleteSessionShell";
import { SessionContextCue, SessionContinuedFrom, SessionHandedOffDock, SessionNextMessageBadge, SessionProvenance } from "./SessionContextCue";
import {
  CLOSE_SESSION_SETTINGS_EVENT,
  COMPOSER_FOCUS_EVENT,
  requestNewFrom,
  SESSION_NEW_FROM_EVENT,
} from "./sessionSettingsOpen";
import { Sheet } from "./Sheet";
import { announceContext, type SessionContext } from "./sessionContext";
import { shouldShowSessionErrorSnackbar } from "./sessionErrorNotice";
import { confirmedPending, frontPrompt, removeSessionFolder, requestSendQueued, submitPrompt, useStore } from "./store";
import { bindProductSyncPrincipal } from "./productSyncIdentity";
import { getDraft, setDraft } from "./draftStore";
import { managementEntryFixture } from "./providerManagement.fixture";
import { runCreateDefaultsBrowserChecks } from "./createDefaultsBrowserChecks";
import { resetProviderCatalog } from "./providerCatalogRegistry";
import { CreateDialog } from "./sessions/CreateSessionDialog";
import { assertCreateFieldChrome } from "./newSessionDefaultsBrowserChecks";
import { getVimSetting, setVimSetting } from "./vimSetting";
import { isMac } from "./platform";
import { uiSize, UI_RADIUS } from "./ui/tokens/designTokens";
import type { Inbound, MachineSummary, SessionMeta, WireQueued } from "./protocol";

export async function runSessionContextBrowserConformance(
  observe?: (stage: string) => Promise<void>,
  { createOnly = false }: { createOnly?: boolean } = {},
): Promise<string[]> {
  const realFetch = globalThis.fetch;
  const realSocket = globalThis.WebSocket;
  const checks: string[] = [];
  const duplicateKeys: string[] = [];
  const optionReads: Record<string, unknown>[] = [];
  const targetOptions = [
    { id: "model", name: "Model", category: "model", currentValue: "opus", options: [{ value: "opus", name: "Opus" }, { value: "sonnet", name: "Sonnet" }] },
    { id: "effort", name: "Reasoning", category: "thought_level", currentValue: "high", options: [{ value: "high", name: "High" }, { value: "max", name: "Max" }] },
    { id: "fast", name: "Fast mode", currentValue: false, options: [{ value: false, name: "Off" }, { value: true, name: "On" }] },
  ];
  const entry = managementEntryFixture("claude-code");
  entry.publisher = entry.manifest.publisher;
  const sessions: SessionMeta[] = [
    "Current",
    "API decisions",
    "Mobile findings",
    ...Array.from({ length: 36 }, (_, index) => `History ${index + 1}`),
  ].map((title, index) => ({
    id: `context-fixture-${index}`,
    title,
    provider: "claude-code",
    provider_account_id: index === 1 ? "mink" : "default",
    machine_id: "hawk",
    cwd: `/worktrees/${index}`,
    workspace_id: "project",
    workspace_name: "Matrix",
    status: "exited",
    owner_user_id: "context-fixture",
  }));
  const machine = {
    id: "hawk",
    display_name: "Hawk",
    platform: "linux",
    architecture: "x86_64",
    status: "online",
    components: [],
    capacity: { max_sessions: 20, draining: false },
    active_sessions: 0,
    local: true,
    connected: true,
    schedulable: true,
    workspaces: [{
      id: "project",
      display_name: "Matrix",
      canonical_path: "/project",
    }],
    plugins: [{
      plugin_id: entry.provider_id,
      plugin_kind: "agent_provider",
      plugin_version: entry.provider_version,
      generation_digest: entry.artifact_digest,
      contract_fingerprint: entry.contract_fingerprint,
      state: "active",
      materialization_state: "current",
      replica_state: "current",
      active_session_leases: 0,
    }],
  } as MachineSummary;
  let context!: SessionContext;
  let sendFailure: number | null = null;
  let parentDismissals = 0;
  const writes: { url: string; body: Record<string, unknown>; targetAccount?: string }[] = [];
  const contextReads: string[] = [];
  const contextRequests = () =>
    contextReads.filter((url) => url.endsWith(`/${sessions[0]!.id}/context`)).length;
  let heldMessage: WireQueued | undefined;
  let staleQueueView = false;
  let legacyQueueSend = false;
  const queueCommands: Inbound[] = [];
  class Socket {
    static active: Socket[] = [];
    static OPEN = 1;
    static CONNECTING = 0;
    static CLOSED = 3;
    readyState = 1;
    protocol = "cowboy-sync-v1";
    onopen: (() => void) | null = null;
    onmessage: ((event: { data: string }) => void) | null = null;
    onclose: (() => void) | null = null;
    onerror = null;
    constructor() {
      Socket.active.push(this);
      setTimeout(() => {
        this.onopen?.();
        this.publish({ type: "sessions", sessions });
        this.publish({ type: "machines", machines: [machine] });
        this.publish({ type: "bootstrap_complete" });
      }, 10);
    }
    publish(value: unknown) {
      this.onmessage?.({ data: JSON.stringify(value) });
    }
    send(raw: string) {
      const command = JSON.parse(raw) as Inbound;
      if (command.type === "activate_draft" || command.type === "request_send_queued" ||
        command.type === "queued_to_draft") queueCommands.push(command);
      if (command.type === "request_send_queued" && !legacyQueueSend) {
        setTimeout(() => this.publish({
          type: "command_result", session_id: command.session_id, cmid: command.cmid,
          outcome: "rejected", message: "Context changes are pending",
        }), 20);
      }
      if (command.type !== "queued_to_draft" || heldMessage?.id !== command.id) return;
      const draft = heldMessage;
      setTimeout(() => this.publish({
        type: "sync_patch",
        state: `queue:${command.session_id}`,
        version: 2,
        value: { queue: [], drafts: [draft] },
        confirmed: [draft.cmid],
      }), 20);
    }
    close() {
      this.readyState = 3;
    }
  }
  globalThis.WebSocket = Socket as unknown as typeof WebSocket;
  bindProductSyncPrincipal("context-fixture");
  globalThis.fetch = (async (input: RequestInfo | URL, init?: RequestInit) => {
    // A focused bootstrap names the client's cached high-water seq
    // (`?since_seq=`, docs/background-tasks.md); route it by its path.
    const url = String(input).replace(/(\/bootstrap)\?since_seq=\d+$/, "$1");
    if (!url.startsWith("/api/")) return realFetch(input, init);
    if (url === "/api/auth/status") return Response.json({me:{user_id:"context-fixture",account:"Context"}});
    if (url === "/api/sync/dataset") {
      return Response.json({
        schema: "dravengarden.cowboy.product-sync-dataset/v1",
        dataset_id: `dataset-${"c".repeat(64)}`,
        user_id: "context-fixture",
        database_version: 2,
        outbox_contract: "atomic-delta-v1",
      });
    }
    if (url.endsWith("/hibernate") || url.endsWith("/reload")) {
      writes.push({ url, body: {} });
      return new Response(null, { status: 204 });
    }
    if (url.endsWith("/continue-here")) {
      writes.push({ url, body: {} });
      return Response.json({ session: null });
    }
    if (url.endsWith("/duplicate/options")) {
      const body = JSON.parse(String(init?.body)) as Record<string, unknown>;
      optionReads.push(body);
      // The target's preview: what the new agent would start on.
      return Response.json({ options: targetOptions });
    }
    if (url.endsWith("/fork") || url.endsWith("/duplicate")) {
      const body = JSON.parse(String(init?.body)) as Record<string, unknown>;
      writes.push({ url, body });
      duplicateKeys.push(new Headers(init?.headers).get("idempotency-key") ?? "");
      return Response.json({
        session_id: url.endsWith("/fork") ? "fork-copy" : "linked-copy",
        session: null,
      }, { status: 201 });
    }
    if (url.endsWith("/context/cancel")) {
      const body = JSON.parse(String(init?.body)) as Record<string, unknown>;
      writes.push({ url, body });
      return Response.json({
        source_session_id: sessions[1]!.id,
        text: "keep going",
        content: [],
        session: null,
      });
    }
    if (url.endsWith("/context/send")) {
      const body = JSON.parse(String(init?.body)) as Record<string, unknown>;
      writes.push({
        url, body,
        ...(context.next_agent && { targetAccount: context.next_agent.provider_account_id }),
      });
      if (sendFailure) {
        return new Response("Payload too large", { status: sendFailure });
      }
      context.revision++;
      context.applied_revision = context.revision;
      context.next_agent = null;
      context.sources = [];
      context.pending_links = [];
      context.delivery = {
        operation: String(body.operation),
        session_id: "fresh-destination",
        state: "accepted",
      };
      return Response.json(context.delivery);
    }
    if (url.endsWith("/context")) {
      contextReads.push(url);
      if (init?.method === "PUT") {
        const body = JSON.parse(String(init.body)) as Record<string, unknown>;
        writes.push({ url, body });
        if (body.revision !== context.revision) {
          return Response.json({ error: "Context changed" }, { status: 409 });
        }
        context = {
          ...context,
          sources: body.sources as string[],
          next_agent: body.next_agent as SessionContext["next_agent"],
          revision: context.revision + 1,
          pending_links: body.sources as string[],
          applied_revision: !body.next_agent
            ? context.revision + 1
            : context.applied_revision,
        };
      }
      return Response.json(staleQueueView
        ? { ...context, revision: context.applied_revision, next_agent: null }
        : context);
    }
    if (url === "/api/plugins") {
      return Response.json({
        providers: [entry],
        authentications: [],
        authentication_executors: [],
      });
    }
    if (url === "/api/project-policies") {
      return Response.json({
        schema: 1,
        revision: "fixture",
        default_runtime_machine_id: "hawk",
        machines: {},
      });
    }
    if (url.startsWith("/api/project-placements")) {
      return Response.json({
        machine_id: "hawk",
        default_runtime_machine_id: "hawk",
        placements: [{
          runtime_machine_id: "hawk",
          provider: "claude-code",
          mode: "local",
        }],
      });
    }
    if (url === "/api/provider-accounts") {
      return Response.json({
        dataset: {
          dataset_id: `dataset-${"c".repeat(64)}`,
          user_id: "context-fixture",
        },
        registry: {
          revision: 1,
          accounts: [{
            id: "mink",
            provider_id: "claude-code",
            label: "Claude · Mink",
            enabled: true,
          }],
          defaults: {},
        },
        session_admission: "enabled",
        session_providers: ["claude-code"],
      });
    }
    if (url.endsWith("/bootstrap")) return Response.json({ messages: [] });
    return new Response("fixture unavailable", { status: 404 });
  }) as typeof fetch;
  resetProviderCatalog();
  const container = document.createElement("div");
  document.body.append(container);
  const root = createRoot(container);
  const check = (ok: unknown, name: string) => {
    if (!ok) throw new Error(name);
    checks.push(name);
  };
  const until = async (ready: () => boolean) => {
    for (let attempt = 0; attempt < 150; attempt++) {
      if (ready()) return;
      await new Promise((resolve) => setTimeout(resolve, 20));
    }
    throw new Error(`Context fixture timeout after "${checks.at(-1)}": ${container.textContent}`);
  };
  const button = (text: string) =>
    [...container.querySelectorAll<HTMLButtonElement>("button")].find((
      button,
    ) => button.textContent?.includes(text))!;
  // The commit label "Switch" is also a prefix of the section toggle.
  const continueRun = () =>
    container.querySelector<HTMLButtonElement>("[data-new-session-continue-run]")!;
  const exactButton = (text: string) =>
    [...container.querySelectorAll<HTMLButtonElement>("button")].find((
      button,
    ) => button.textContent?.trim() === text)!;
  // Both surfaces open a picker: touch a sheet list, Desktop the Sessions
  // folder tree in a modal.
  const openChoices = async (_desktop: boolean) => {
    button("Select sessions").click();
    await until(() =>
      document.querySelector("[data-context-choices]") !== null
    );
  };
  const option = (text: string) =>
    [
      ...document.querySelectorAll<HTMLElement>(
        '[role="option"], [role="treeitem"][data-session-destination-session]',
      ),
    ].find((option) => option.textContent?.includes(text))!;
  const closeChoices = async (_desktop: boolean) => {
    [...document.querySelectorAll<HTMLButtonElement>(
      '[role="dialog"] button',
    )]
      .find((button) => button.textContent === "Done")!.click();
    await until(() => document.querySelector("[data-context-choices]") === null);
  };
  const searchChoices = async (query: string) => {
    const input = document.querySelector<HTMLInputElement>(
      '[aria-label="Search context sessions"]',
    )!;
    input.focus();
    Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!
      .call(input, query);
    input.dispatchEvent(new Event("input", { bubbles: true }));
    await new Promise((resolve) => setTimeout(resolve, 20));
  };
  function Fixture({ desktop }: { desktop: boolean }) {
    const state = useStore();
    const composer = (
      <ComposerWorkspace
        sessionId={sessions[0]!.id}
        status={state.sessions.find((row) => row.id === sessions[0]!.id)?.status ?? "exited"}
        surface={desktop ? "desktop" : "mobile"}
      />
    );
    return (
      <SurfaceContext.Provider
        value={classifySurface({
          finePointer: desktop,
          hover: desktop,
          tabletWidth: false,
          touchCapable: !desktop,
          desktopHost: desktop,
        })}
      >
        <BrowserProductTheme>
          <CssBaseline />
          <output
            hidden
            data-context-error
            data-visible-at-destination={shouldShowSessionErrorSnackbar(
              state.lastError,
              context.delivery?.session_id,
              0,
            )}
          >
            {state.lastError?.message}
          </output>
          <output hidden data-queue-recovery={JSON.stringify([
            state.queues.get(sessions[0]!.id)?.map((row) => row.id) ?? [],
            state.optimisticMessages.get(sessions[0]!.id)?.length ?? 0,
          ])} />
          <SessionContinuedFrom sessionId={sessions[3]!.id} />
          <SessionProvenance sessionId={sessions[3]!.id} />
          <SessionContinuedFrom sessionId={sessions[2]!.id} />
          <SessionHandedOffDock sessionId={sessions[1]!.id} desktop={desktop} />
          <SessionHandedOffDock sessionId={sessions[2]!.id} desktop={desktop} />
          {desktop
            ? (
              <DesktopWorkspaceProvider>
                <DesktopCommandProvider>{composer}</DesktopCommandProvider>
              </DesktopWorkspaceProvider>
            )
            : composer}
          <SessionNextMessageBadge sessionId={sessions[0]!.id} />
          <SessionContextCue sessionId={sessions[0]!.id} desktop={desktop} placement="end" />
          {desktop ? (
            <SessionContextSettings session={sessions[0]!} />
          ) : (
            <Sheet
              open
              cover
              forceSheet
              title="Session settings"
              onClose={() => {
                parentDismissals++;
              }}
            >
              <Box sx={{ py: 2 }}>
                <Box sx={{ height: 1600 }} />
                <SessionContextSettings session={sessions[0]!} />
                <Divider sx={{ my: 2 }} />
                <Typography variant="overline">Session</Typography>
                <Typography>{sessions[0]!.title}</Typography>
              </Box>
            </Sheet>
          )}
        </BrowserProductTheme>
      </SurfaceContext.Provider>
    );
  }
  try {
    // The visual/keyboard probe can run in isolation over this same fixture
    // without paying for every preceding Settings and handoff scenario.
    if (createOnly) {
      await runDesktopCreateCockpitChecks(sessions[1]!, observe);
      return ["Desktop Create v4 forms, keyboard, pending and discard"];
    }
    for (const desktop of [false, true]) {
      const mode = desktop ? "desktop" : "mobile";
      sessions.forEach((session, index) => {
        session.id = `context-fixture-${mode}-${index}`;
      });
      // Another tab's handoff: only the synced mark links sessions[1] here.
      sessions[3]!.continued_from = sessions[1]!.id;
      context = {
        revision: 0,
        applied_revision: 0,
        sources: [],
        next_agent: null,
        source_sessions: [],
        links: [{ id: "deleted-link", available: false, title: "Old work" }],
        delivery: null,
        max_sources: 32,
      };
      writes.length = 0;
      parentDismissals = 0;
      for (const socket of Socket.active) {
        socket.publish({ type: "sessions", sessions });
      }
      container.style.cssText = `width:${
        desktop ? 680 : 360
      }px;max-width:100%;padding:16px;box-sizing:border-box;margin:auto`;
      flushSync(() => root.render(<Fixture key={mode} desktop={desktop} />));
      await until(() => Boolean(button("Replace or fork")));
      await until(() =>
        contextReads.some((url) => url.includes(`/${sessions[3]!.id}/context`))
      );
      await until(() => Boolean(container.querySelector("[data-session-links-toggle]")));
      check(
        !container.querySelector("[data-session-link]"),
        `${mode}: links start folded`,
      );
      container.querySelector<HTMLElement>("[data-session-links-toggle]")!.click();
      await until(() => Boolean(container.querySelector('[data-session-link="deleted"]')));
      check(
        container.querySelector('[data-session-link="deleted"]')?.textContent
          ?.includes("Old work") === true &&
          container.querySelector<HTMLButtonElement>('[data-session-link="deleted"]')!.disabled,
        `${mode}: a deleted link stays named and cannot be opened`,
      );
      check(
        Boolean(container.querySelector('[data-session-link="open"]')?.textContent
          ?.includes("Continued from")),
        `${mode}: links show how each session relates to this one`,
      );
      await until(() => Boolean(exactButton("Fork…")));
      check(
        container.querySelectorAll("[data-session-handed-off]").length === 1 &&
          Boolean(exactButton("Move to Trash")),
        `${mode}: only a session that was continued is history, and it can be cleared away`,
      );
      const forkRequests: unknown[] = [];
      const takeForkRequest = (event: Event) =>
        forkRequests.push((event as CustomEvent).detail?.sessionId);
      document.addEventListener(SESSION_NEW_FROM_EVENT, takeForkRequest);
      exactButton("Fork…").click();
      document.removeEventListener(SESSION_NEW_FROM_EVENT, takeForkRequest);
      check(
        forkRequests.length === 1 && forkRequests[0] === sessions[1]!.id &&
          !writes.some((write) => write.url.endsWith("/duplicate") || write.url.endsWith("/fork")),
        `${mode}: Fork opens this session's options instead of forking at once`,
      );
      exactButton("Continue here").click();
      await until(() => writes.some((write) => write.url.endsWith("/continue-here")));
      check(
        writes.some((write) => write.url.endsWith(`/${sessions[1]!.id}/continue-here`)),
        `${mode}: Continue here asks to keep working in the source`,
      );
      await until(() => !button("Reopening"));
      const resumed = sessions.map((session) =>
        session.id === sessions[1]!.id ? { ...session, handoff_resumed: true } : session
      );
      Socket.active.at(-1)?.publish({ type: "sessions", sessions: resumed });
      await until(() => container.querySelectorAll("[data-session-handed-off]").length === 0);
      check(true, `${mode}: a source kept as a second line of work leaves history`);
      Socket.active.at(-1)?.publish({ type: "sessions", sessions });
      await until(() => container.querySelectorAll("[data-session-handed-off]").length === 1);
      writes.length = 0;
      check(
        !contextReads.some((url) => url.includes(`/${sessions[2]!.id}/context`)),
        `${mode}: a reloaded handoff is read from its synced mark, an ordinary session is not`,
      );
      check(
        writes.length === 0,
        `${mode}: opening settings starts no agent or writes`,
      );
      check(
        !button("Save changes") && !button("Discard"),
        `${mode}: links have no save step`,
      );
      await openChoices(desktop);
      if (desktop) {
        check(
          document.querySelector(
            "[data-context-choices] [role=\"tree\"][aria-multiselectable=\"true\"]",
          ) !== null &&
            document.activeElement?.getAttribute("aria-label") ===
              "Search context sessions",
          "desktop: sources are chosen from the Sessions folder tree, search first",
        );
      }
      if (!desktop) {
        const panel = document.querySelector<HTMLElement>(
          "[data-context-choices]",
        )!;
        check(
          document.activeElement === panel && !container.contains(panel),
          "mobile: nested picker escapes the settings scroller without opening an input",
        );
        await until(() =>
          !panel.closest("[data-obsidian-sheet]")!.hasAttribute(
            "data-detent-moving",
          )
        );
        await observe?.("mobile-picker");
        const searchTop =
          panel.querySelector("input")!.getBoundingClientRect().top;
        await searchChoices("Mink");
        await until(() =>
          document.querySelectorAll('[role="option"]').length === 1
        );
        check(
          Boolean(option("API decisions")),
          "mobile: search finds the account as well as the session title",
        );
        check(
          Math.abs(
            panel.querySelector("input")!.getBoundingClientRect().top -
              searchTop,
          ) < 1,
          "mobile: filtering results does not move the search field",
        );
        await searchChoices("no matching context");
        check(
          Boolean(
            document.querySelector("[data-context-choices]")?.textContent
              ?.includes("No matching sessions"),
          ),
          "mobile: empty search has a visible result",
        );
        await searchChoices("");
        const input = panel.querySelector("input")!;
        input.dispatchEvent(
          new KeyboardEvent("keydown", {
            key: "Escape",
            isComposing: true,
            bubbles: true,
          }),
        );
        check(
          document.activeElement === input && panel.isConnected,
          "mobile: composition keys never dismiss the search or picker",
        );
        input.dispatchEvent(
          new KeyboardEvent("keydown", { key: "Escape", bubbles: true }),
        );
        check(
          document.activeElement === panel && panel.isConnected,
          "mobile: Escape leaves search before dismissing the picker",
        );
        input.focus();
        const oldInset = document.documentElement.style.getPropertyValue(
          "--kb-inset",
        );
        document.documentElement.style.setProperty("--kb-inset", "280px");
        try {
          const body = panel.parentElement!;
          const search = panel.querySelector("input")!;
          const dialog = panel.closest('[role="dialog"]')!;
          const done = [...dialog.querySelectorAll("button")].find((button) =>
            button.textContent === "Done"
          )!;
          await until(() => !dialog.hasAttribute("data-detent-moving"));
          body.scrollTop = body.scrollHeight;
          await new Promise((resolve) => requestAnimationFrame(resolve));
          check(
            body.scrollTop > 0 &&
              search.getBoundingClientRect().top >=
                body.getBoundingClientRect().top - 1,
            "mobile: long results scroll while search remains visible",
          );
          check(
            done.getBoundingClientRect().bottom <=
                window.innerHeight - 280 + 1 &&
              done.getBoundingClientRect().top >= 0,
            "mobile: Done stays above the simulated software keyboard",
          );
          await observe?.("mobile-keyboard");
          body.scrollTop = 0;
        } finally {
          if (oldInset) {
            document.documentElement.style.setProperty("--kb-inset", oldInset);
          } else document.documentElement.style.removeProperty("--kb-inset");
        }
        const order = () =>
          [...document.querySelectorAll('[role="option"]')].map((row) =>
            row.textContent
          ).join("\n");
        const initialOrder = order();
        option("History 17").click();
        await until(() =>
          option("History 17").getAttribute("aria-selected") === "true"
        );
        check(
          order() === initialOrder,
          "mobile: selecting a later row does not move results under the pointer",
        );
        option("History 17").click();
        await until(() =>
          option("History 17").getAttribute("aria-selected") === "false"
        );
        const done = [
          ...panel.closest('[role="dialog"]')!.querySelectorAll("button"),
        ].find((button) => button.textContent === "Done")!;
        done.focus();
        done.dispatchEvent(
          new KeyboardEvent("keydown", { key: "Escape", bubbles: true }),
        );
        await until(() => !document.querySelector("[data-context-choices]"));
        await new Promise((resolve) => setTimeout(resolve, 350));
        check(
          parentDismissals === 0 &&
            document.activeElement === button("Select sessions"),
          "mobile: Escape on the footer closes only the picker and restores the trigger",
        );
        await openChoices(desktop);
      }
      option("API decisions").click();
      await until(() =>
        option("API decisions")?.getAttribute("aria-selected") === "true"
      );
      option("Mobile findings").click();
      await until(() =>
        option("Mobile findings")?.getAttribute("aria-selected") === "true"
      );
      await closeChoices(desktop);
      await until(() =>
        container.querySelectorAll(".MuiChip-root:not([data-session-next-message])").length === 2
      );
      check(
        container.querySelectorAll(".MuiChip-root:not([data-session-next-message])").length === 2,
        `${mode}: independent sources can be selected together`,
      );
      check(
        !container.textContent?.includes("credentials"),
        `${mode}: context UI exposes no credential controls`,
      );
      await observe?.(`${mode}-links`);
      await until(() => context.sources.length === 2);
      check(
        writes.every((write) => write.url.endsWith("/context")) &&
          context.revision === context.applied_revision,
        `${mode}: each selection applies at once and starts nothing`,
      );
      await until(() =>
        Boolean(document.querySelector('[data-session-context-cue="pending_links"]'))
      );
      check(true, `${mode}: the composer says the next prompt reads them`);
      await until(() =>
        document.querySelector('[data-session-next-message="pending_links"]')
          ?.textContent === "Next · +2 context"
      );
      check(true, `${mode}: the Sessions row repeats the pending links`);
      const beforeAgent = writes.length;
      button("Replace or fork").click();
      await until(() => Boolean(continueRun()) && !continueRun().disabled);
      check(
        !container.querySelector("[data-context-advanced]") &&
          container.querySelector("[data-new-session-continue]")?.textContent
              ?.includes("fresh conversation") === true,
        `${mode}: an identical target can still start a fresh conversation, with no extra fields`,
      );
      check(
        container.querySelector("[data-new-session-fork]")?.textContent
          ?.includes("uncommitted changes stay here") === true,
        `${mode}: the form says what happens to files`,
      );
      {
        // Outlined labels float half a line above their field: without real
        // gaps the first label sits on the toggle and fields overlap.
        const toggle = button("Replace or fork").getBoundingClientRect();
        const installation = [
          ...container.querySelectorAll("[data-new-session-editor] label"),
        ]
          .find((label) => label.textContent === "AI installation")!
          .closest(".MuiFormControl-root")!
          .getBoundingClientRect();
        const subscription = container.querySelector(
          "[data-new-session-editor] [data-session-subscription]",
        )!.getBoundingClientRect();
        check(
          installation.top - toggle.bottom >= 8 &&
            (desktop || subscription.top - installation.bottom >= 8),
          `${mode}: the target fields keep their spacing below the toggle and each other`,
        );
      }
      if (desktop) {
        // Desktop shows every option at once, valued as the new agent starts.
        const model = () =>
          container.querySelector('[data-fork-configuration] [data-config-option="model"]');
        await until(() => Boolean(model()));
        check(
          model()!.textContent!.includes("Opus") && !button("More options"),
          `${mode}: every option shows what the new agent starts on`,
        );
      } else {
        button("More options").click();
        await until(() =>
          Boolean(container.querySelector("[data-context-advanced]"))
        );
        check(
          container.querySelector("[data-fork-configuration]")?.textContent
            ?.includes("Inherit current model & reasoning") === true,
          `${mode}: visible preset defaults to current model and reasoning`,
        );
        button("Fewer options").click();
      }
      const beforeSelection = contextRequests();
      container.querySelector<HTMLElement>(
        '[data-new-session-editor] [data-session-subscription] [role="combobox"]',
      )!
        .dispatchEvent(
          new MouseEvent("mousedown", { bubbles: true, button: 0 }),
        );
      await until(() => Boolean(option("Claude · Mink")));
      option("Claude · Mink").click();
      await until(() =>
        container.querySelector("[data-new-session-continue]")?.textContent
          ?.includes("continues in a new session") === true
      );
      check(
        contextRequests() === beforeSelection,
        `${mode}: another subscription explains the move without refetching context`,
      );
      await observe?.(`${mode}-selection`);
      const beforeSubmit = contextRequests();
      continueRun().click();
      await until(() =>
        Boolean(context.next_agent) &&
        !container.querySelector("[data-new-session-editor]")
      );
      check(
        context.next_agent?.provider === "claude-code" &&
          writes.length === beforeAgent + 1 &&
          contextRequests() === beforeSubmit + 2,
        `${mode}: stage once with one shared context refresh until send (${contextRequests() - beforeSubmit} requests)`,
      );
      check(
        context.sources.length === 3 && context.sources[0] === sessions[0]!.id,
        `${mode}: continuing links the current session ahead of selected ones`,
      );
      check(
        context.next_agent?.provider_account_id === "mink" &&
          context.next_agent.inherit_settings === true &&
          sessions[0]!.provider_account_id === "default",
        `${mode}: changing the next account preserves the current binding`,
      );
      await until(() =>
        Boolean(
          document.querySelector('[data-session-context-cue="pending_agent"]')
            ?.textContent?.includes("Claude · Mink"),
        )
      );
      check(
        Boolean(
          document.querySelector('[data-session-context-cue="pending_agent"]')
            ?.textContent?.includes("Claude · Mink"),
        ),
        `${mode}: the composer cue names the pending agent's subscription`,
      );
      await until(() =>
        document.querySelector('[data-session-next-message="pending_agent"]')
          ?.textContent === "Next · Mink"
      );
      check(true, `${mode}: the Sessions row names the pending agent's subscription`);
      await until(() =>
        Boolean(container.querySelector("[data-session-switch-back]"))
      );
      check(
        !button("Save changes"),
        `${mode}: loading a saved agent is not an unsaved edit`,
      );
      await observe?.(`${mode}-pending`);
      await frontPrompt(sessions[0]!.id, "", []);
      check(
        writes.length === beforeAgent + 1,
        `${mode}: an empty composer never creates a context send`,
      );
      sendFailure = 413;
      await submitPrompt(sessions[0]!.id, "Too large").catch(() => undefined);
      await until(() =>
        Boolean(
          container.querySelector("[data-context-error]")?.textContent
            ?.includes("too large"),
        )
      );
      check(
        Boolean(context.next_agent),
        `${mode}: rejected sends publish a visible error without consuming context`,
      );
      sendFailure = null;
      const sourceId = sessions[0]!.id;
      heldMessage = {
        id: "held-message",
        cmid: `held-message-${mode}`,
        text: "Continue the selected work",
        content: [{ type: "image", mimeType: "image/png", data: "AQID" }],
      };
      Socket.active.at(-1)?.publish({
        type: "sync_patch",
        state: `queue:${sourceId}`,
        version: 1,
        value: { queue: [heldMessage], drafts: [] },
        confirmed: [heldMessage.cmid],
        resync: true,
      });
      const useQueued = () => container.querySelector<HTMLButtonElement>(
        '[aria-label="Use queued message in Composer"]',
      );
      await until(() => useQueued()?.disabled === false);
      staleQueueView = true;
      try {
        await requestSendQueued(sourceId, heldMessage.id);
      } finally {
        staleQueueView = false;
      }
      await until(() =>
        container.querySelector("[data-context-error]")?.textContent === "Context changes are pending" &&
        container.querySelector("[data-queue-recovery]")?.getAttribute("data-queue-recovery") ===
          JSON.stringify([[heldMessage!.id], 0])
      );
      const attemptedSend = queueCommands.at(-1);
      check(
        attemptedSend?.type === "request_send_queued" && Boolean(attemptedSend.cmid),
        `${mode}: an addressed refusal restores the original queue row and clears the waiting bubble`,
      );
      heldMessage = { ...heldMessage, cmid: `legacy-message-${mode}` };
      Socket.active.at(-1)?.publish({
        type: "sync_patch", state: `queue:${sourceId}`, version: 1,
        value: { queue: [heldMessage], drafts: [] }, confirmed: [heldMessage.cmid], resync: true,
      });
      legacyQueueSend = true;
      staleQueueView = true;
      try {
        await requestSendQueued(sourceId, heldMessage.id);
      } finally {
        legacyQueueSend = false;
        staleQueueView = false;
      }
      const queuePresentation = () => container.querySelector("[data-queue-recovery]")
        ?.getAttribute("data-queue-recovery");
      await until(() => queuePresentation() === JSON.stringify([[], 1]));
      const sendsBeforeResync = queueCommands.length;
      Socket.active.at(-1)?.publish({
        type: "sync_patch", state: `queue:${sourceId}`, version: 1,
        value: { queue: [heldMessage], drafts: [] }, confirmed: [heldMessage.cmid], resync: true,
      });
      await until(() => queuePresentation() === JSON.stringify([[heldMessage!.id], 0]));
      check(
        queueCommands.length === sendsBeforeResync && confirmedPending(sourceId)?.queue[0]?.attachments.length === 1,
        `${mode}: held queue reconciles a legacy send with no refusal receipt or replay`,
      );
      const queueCommandCount = queueCommands.length;
      setDraft(sourceId, { text: "Different local draft", attachments: [] });
      useQueued()!.click();
      await until(() => Boolean(
        container.querySelector("[data-context-error]")?.textContent?.includes("current Composer draft"),
      ) && useQueued()?.disabled === false);
      check(
        getDraft(sourceId).text === "Different local draft" &&
          queueCommands.length === queueCommandCount,
        `${mode}: recovery leaves an existing Composer draft and the queued message alone`,
      );
      setDraft(sourceId, { text: "", attachments: [] });
      expandComposerStackPanel("queued");
      const queueRowAction = () =>
        container.querySelector<HTMLButtonElement>(desktop
          ? '[data-desktop-region="prompt.queued"] [data-desktop-item-action="default"]'
          : '[data-pending-content-action="row-actions"] [data-desktop-item-action="default"]');
      const extraMessage = { ...heldMessage, id: "another-message", cmid: `another-message-${mode}` };
      Socket.active.at(-1)?.publish({
        type: "sync_patch", state: `queue:${sourceId}`, version: 1,
        value: { queue: [heldMessage, extraMessage], drafts: [] },
        confirmed: [heldMessage.cmid, extraMessage.cmid], resync: true,
      });
      await until(() => queuePresentation() === JSON.stringify([[heldMessage!.id, extraMessage.id], 0]));
      check(
        !queueRowAction() && Boolean(container.querySelector('[aria-label="Review queued messages"]')),
        `${mode}: a held queue with multiple messages offers review and hides direct send`,
      );
      Socket.active.at(-1)?.publish({
        type: "sync_patch", state: `queue:${sourceId}`, version: 1,
        value: { queue: [heldMessage], drafts: [] }, confirmed: [heldMessage.cmid], resync: true,
      });
      await until(() => queueRowAction()?.disabled === false);
      check(
        (desktop ? queueRowAction()?.getAttribute("aria-label") : queueRowAction()?.textContent) === "Use in Composer" &&
          !container.querySelector('[aria-label="send now"]'),
        `${mode}: a held queue row offers Use in Composer in place of Send now`,
      );
      const useRow = queueRowAction()!;
      if (desktop) {
        // Desktop row actions are exposed on the focused row, not in the
        // legacy touch action strip.
        useRow.closest<HTMLElement>("[data-desktop-item]")?.focus();
        useRow.click();
      }
      else {
        // iOS may omit the click when the tap first stops queue-panel scrolling.
        const touch = { bubbles: true, pointerId: 1, pointerType: "touch", isPrimary: true };
        useRow.dispatchEvent(new PointerEvent("pointerdown", touch));
        useRow.dispatchEvent(new PointerEvent("pointerup", touch));
      }
      await until(() => getDraft(sourceId).text === heldMessage?.text);
      check(
        queueCommands.length === queueCommandCount + 1 &&
          queueCommands.at(-1)?.type === "queued_to_draft" &&
          confirmedPending(sourceId)?.drafts[0]?.id === heldMessage.id &&
          getDraft(sourceId).attachments[0]?.block.data === "AQID" &&
          writes.filter((write) => write.url.endsWith("/send")).length === 1,
        `${mode}: the queue row loads its prompt and image into the Composer and keeps a saved Draft`,
      );
      const composerSend = () => container.querySelector<HTMLButtonElement>(desktop
        ? '[data-composer-action="send"]'
        : 'button[aria-label="send"]');
      await until(() => composerSend()?.disabled === false);
      composerSend()!.click();
      if (desktop) {
        // Desktop's Send chip opens the same delivery picker as Mod+Enter.
        const next = () => document.querySelector<HTMLElement>('[data-delivery-command="next"]');
        await until(() => Boolean(next()));
        next()!.click();
      }
      await until(() => writes.filter((write) => write.url.endsWith("/send")).length === 2);
      const contextSend = writes.findLast((write) => write.url.endsWith("/send"));
      check(
        contextSend?.body.text === heldMessage.text &&
          JSON.stringify(contextSend.body.content).includes("AQID") &&
          contextSend.targetAccount === "mink",
        `${mode}: pressing Send in the Composer starts the staged agent with the recovered prompt and image`,
      );
      check(
        writes.some((write) =>
          write.url.endsWith("/send") && Boolean(write.body.operation)
        ),
        `${mode}: first send uses the staged destination operation`,
      );
      check(
        writes.filter((write) => write.url.endsWith("/send")).length === 2 &&
          sessions[0]!.status === "exited",
        `${mode}: sending preserves the original agent`,
      );
      await until(() =>
        Boolean(
          document.querySelector('[data-session-context-cue="continued_in"]'),
        )
      );
      check(
        Boolean(
          document.querySelector(
            '[data-session-context-cue="continued_in"][data-session-provenance="end"]',
          ),
        ) &&
          !document.querySelector(
            '[data-composer-stack-slot="context"][data-session-context-cue^="continued"]',
          ),
        `${mode}: the original session links to where it continued from Settings, not the Composer`,
      );
      check(
        !document.querySelector("[data-session-next-message]"),
        `${mode}: the Sessions row drops the cue once the message is sent`,
      );
      // An idle original agent can be hibernated straight from the cue.
      const idle = { ...sessions[0]!, status: "running" as const };
      Socket.active.at(-1)?.publish({
        type: "sessions",
        sessions: [idle, ...sessions.slice(1)],
      });
      Socket.active.at(-1)?.publish({
        type: "machines",
        machines: [{ ...machine, capabilities: { hibernation: true } }],
        resync: true,
      });
      await until(() =>
        Boolean(document.querySelector("[data-context-cue-hibernate]"))
      );
      document.querySelector<HTMLButtonElement>("[data-context-cue-hibernate]")!
        .click();
      await until(() =>
        writes.some((write) => write.url.endsWith("/hibernate"))
      );
      check(
        writes.filter((write) => write.url.endsWith("/hibernate")).length === 1,
        `${mode}: the original idle agent can be hibernated from the cue`,
      );
      Socket.active.at(-1)?.publish({ type: "sessions", sessions });
      Socket.active.at(-1)?.publish({
        type: "machines",
        machines: [machine],
        resync: true,
      });
      await until(() =>
        !document.querySelector("[data-context-cue-hibernate]")
      );
      context = {
        ...context,
        delivery: { ...context.delivery!, operation: `unseen-${mode}` },
      };
      announceContext(sessions[0]!.id);
      await submitPrompt(sessions[0]!.id, "Potential duplicate").catch(() =>
        undefined
      );
      await until(() =>
        Boolean(
          container.querySelector("[data-context-error]")?.textContent
            ?.includes("previous message"),
        )
      );
      check(
        container.querySelector("[data-context-error]")?.getAttribute(
              "data-visible-at-destination",
            ) === "true" &&
          writes.filter((write) => write.url.endsWith("/send")).length === 2,
        `${mode}: lost-reply navigation explains the result on the destination without resending`,
      );
      await openChoices(desktop);
      option("Mobile findings").click();
      await until(() => context.sources.length === 1);
      await until(() =>
        option("Mobile findings")?.getAttribute("aria-selected") === "true"
      );
      option("Mobile findings").click();
      await until(() => context.sources.length === 0);
      await until(() =>
        option("Mobile findings")?.getAttribute("aria-selected") === "false"
      );
      check(
        !context.next_agent && context.revision === context.applied_revision,
        `${mode}: removing a selection undoes it at once`,
      );
      // The fixture's server has already updated, but the rendered context
      // may still be on the previous revision. Wait for the announced cue
      // to settle in both directions before opening a revision-bound form.
      const linkedCue = () => container.querySelector('[data-session-context-cue="pending_links"]');
      await until(() => !linkedCue());
      option("API decisions").click();
      await until(() => context.sources.length === 1);
      await until(() => Boolean(linkedCue()));
      await closeChoices(desktop);
      const surfaceEvents: string[] = [];
      const recordSurface = (event: Event) => surfaceEvents.push(event.type);
      document.addEventListener(CLOSE_SESSION_SETTINGS_EVENT, recordSurface);
      document.addEventListener(COMPOSER_FOCUS_EVENT, recordSurface);
      requestNewFrom(sessions[0]!.id);
      await until(() => Boolean(continueRun()) && !continueRun().disabled);
      check(
        Boolean(container.querySelector("[data-new-session-editor]")),
        `${mode}: the session menu opens the new session form`,
      );
      if (!desktop) {
        await new Promise((resolve) => setTimeout(resolve, 500));
        const landed = container.querySelector("[data-session-new-from-section]")!
          .getBoundingClientRect();
        check(
          landed.top >= 0 && landed.top < window.innerHeight / 2,
          "mobile: the session menu lands on that form",
        );
      }
      continueRun().click();
      await until(() => surfaceEvents.includes(COMPOSER_FOCUS_EVENT));
      check(
        surfaceEvents.includes(CLOSE_SESSION_SETTINGS_EVENT) &&
          surfaceEvents.includes(COMPOSER_FOCUS_EVENT) &&
          Boolean(context.next_agent),
        `${mode}: staging a new agent closes settings and returns to the composer`,
      );
      document.removeEventListener(CLOSE_SESSION_SETTINGS_EVENT, recordSurface);
      document.removeEventListener(COMPOSER_FOCUS_EVENT, recordSurface);
      await until(() =>
        Boolean(container.querySelector("[data-session-switch-back]"))
      );
      container.querySelector<HTMLButtonElement>("[data-session-switch-back]")!
        .click();
      await until(() => !context.next_agent);
      check(
        context.sources.length === 1 &&
          !context.sources.includes(sessions[0]!.id),
        `${mode}: Back cancels the new agent and keeps independent links`,
      );
      check(
        context.revision === context.applied_revision,
        `${mode}: links left after Back wait without holding anything`,
      );
      // Another surface stages an agent while this form is open.
      const stageElsewhere = (next: SessionContext["next_agent"]) => {
        context = {
          ...context,
          next_agent: next,
          revision: context.revision + 1,
        };
        announceContext(sessions[0]!.id);
      };
      const subscriptionShown = () =>
        container.querySelector(
          '[data-new-session-editor] [data-session-subscription] [role="combobox"]',
        )?.textContent ?? "";
      button("Replace or fork").click();
      await until(() => Boolean(continueRun()) && !continueRun().disabled);
      stageElsewhere({
        provider: "claude-code",
        provider_account_id: "mink",
        machine_id: "hawk",
        runtime_machine_id: null,
        cwd: "project",
        preset: null,
        inherit_settings: true,
      });
      await until(() =>
        subscriptionShown().includes("Mink") && !continueRun().disabled
      );
      check(
        !container.querySelector("[data-new-session-stale]"),
        `${mode}: an untouched form follows a change made elsewhere`,
      );
      // Any use marks the form as chosen.
      if (desktop) container.querySelector<HTMLElement>("[data-fork-configuration]")!.click();
      else button("More options").click();
      stageElsewhere(null);
      await until(() =>
        Boolean(container.querySelector("[data-new-session-stale]"))
      );
      check(
        continueRun().disabled && subscriptionShown().includes("Mink"),
        `${mode}: a used form keeps its choices and holds Replace on a change elsewhere`,
      );
      const scaledIcon = (selector: string) =>
        container.querySelector(selector)!.getBoundingClientRect().width;
      const iconSelectors = [
        "[data-new-session-stale] .MuiAlert-icon svg",
        "[data-session-new-from-section] .MuiButton-startIcon svg",
        "[data-context-links] .MuiChip-deleteIcon",
      ];
      const base = iconSelectors.map(scaledIcon);
      document.documentElement.style.fontSize = "24px";
      const large = iconSelectors.map(scaledIcon);
      document.documentElement.style.fontSize = "";
      check(
        base.every((size, index) => size > 0 && Math.abs(large[index]! / size - 1.5) < 0.05),
        `${mode}: alert, button and chip glyphs follow the global font size (${base.join("/")} → ${large.join("/")})`,
      );
      exactButton("Reload").click();
      await until(() =>
        !container.querySelector("[data-new-session-stale]") &&
        !subscriptionShown().includes("Mink") && !continueRun().disabled
      );
      check(true, `${mode}: Reload starts the form over from the latest context`);
      flushSync(() => root.render(null));
      const workspace = sessions[0]!.workspace_id;
      delete sessions[0]!.workspace_id;
      flushSync(() => root.render(<Fixture desktop={desktop} />));
      await until(() =>
        Boolean(button("Replace or fork")) &&
        !button("Replace or fork").disabled
      );
      button("Replace or fork").click();
      await until(() => Boolean(button("Choose project")));
      check(
        continueRun().disabled &&
          container.textContent?.includes(
              desktop ? "Choose a project below" : "Choose a project in More options",
            ) === true,
        `${mode}: missing inherited project explains why Continue is disabled`,
      );
      button("Choose project").click();
      const projectField = desktop ? "[data-fork-project]" : "[data-context-advanced]";
      await until(() =>
        Boolean(container.querySelector(projectField))
      );
      check(
        Boolean(container.querySelector(projectField)),
        `${mode}: missing project action exposes the field`,
      );
      flushSync(() => root.render(null));
      if (workspace !== undefined) sessions[0]!.workspace_id = workspace;
    }
    // One form, two outcomes: a native fork on the same agent, a linked fork
    // on another subscription; neither touches this session's pending context.
    const forkMode = () =>
      container.querySelector("[data-new-session-fork]")?.getAttribute("data-new-session-fork");
    const forkRun = () =>
      container.querySelector<HTMLButtonElement>("[data-new-session-fork-run]")!;
    const openForm = async () => {
      await until(() =>
        Boolean(button("Replace or fork")) &&
        !button("Replace or fork").disabled
      );
      button("Replace or fork").click();
      await until(() => Boolean(forkMode()) && !forkRun().disabled);
    };
    // Direct turn entry arrives before Settings mounts. The closed picker
    // must retain the selection, then expose Latest when its menu opens.
    // Start this cold-open request count without the preceding fixture’s cached context.
    announceContext(sessions[0]!.id);
    const beforeOpen = contextRequests();
    requestNewFrom(sessions[0]!.id, { itemKey: "turn", beforeSeq: 100, turnNumber: 7 });
    // Isolate the settings reader from the Composer and provenance readers.
    flushSync(() => root.render(
      <SurfaceContext.Provider value={classifySurface({
        finePointer: true, hover: true, tabletWidth: false, touchCapable: false, desktopHost: true,
      })}>
        <BrowserProductTheme>
          <SessionContextSettings session={sessions[0]!} provenance={false} inlineLinks />
        </BrowserProductTheme>
      </SurfaceContext.Provider>,
    ));
    await until(() => Boolean(container.querySelector("[data-new-session-fork-run] button:enabled")));
    const point = container.querySelector<HTMLElement>("[data-fork-point-picker] [role=combobox]")!;
    if (!point.textContent?.includes("Turn 7") || contextRequests() !== beforeOpen + 1) {
      throw new Error(`Direct fork entry: ${point.textContent}, ${contextRequests() - beforeOpen} context requests`);
    }
    point.dispatchEvent(new MouseEvent("mousedown", { bubbles: true, button: 0 }));
    await until(() => Boolean(option("Whole conversation")));
    option("Whole conversation").click();
    await until(() => Boolean(container.querySelector("[data-new-session-continue-run] button:enabled")));
    flushSync(() => root.render(null));
    flushSync(() => root.render(<Fixture desktop />));
    await openForm();
    check(
      forkMode() === "linked",
      "fork: without native fork on the Machine the fork is a linked new agent",
    );
    Socket.active.at(-1)?.publish({
      type: "machines",
      machines: [{ ...machine, capabilities: { hibernation: true, native_fork: true } }],
      resync: true,
    });
    await until(() => forkMode() === "fork");
    check(true, "fork: the same agent on a fork-capable Machine forks natively");
    // The server refuses a new agent while prompts wait, so the form explains
    // that up front and follows the live queue.
    const queue = (version: number, rows: { id: string; text: string; content: [] }[]) =>
      Socket.active.at(-1)?.publish({
        type: "sync_patch",
        state: `queue:${sessions[0]!.id}`,
        version,
        value: { queue: rows },
        confirmed: [],
        resync: true,
      });
    const waits = () => container.querySelector("[data-new-session-wait]");
    queue(3, [{ id: "q1", text: "one", content: [] }, { id: "q2", text: "two", content: [] }]);
    await until(() => Boolean(waits()));
    check(
      continueRun().disabled && forkRun().disabled &&
        waits()!.textContent!.includes("the 2 queued messages are sent or removed"),
      "queue: Replace and Fork say why they wait before being pressed",
    );
    queue(4, []);
    await until(() => !waits());
    check(!continueRun().disabled && !forkRun().disabled, "queue: the form reopens when the queue drains");
    // The prompt carrying this session's context holds Replace the same way,
    // and only while it runs.
    const idleSession = sessions[0]!;
    context = { ...context, injection_pending: true };
    sessions[0] = { ...idleSession, status: "busy" };
    flushSync(() => root.render(<Fixture desktop />));
    await until(() => Boolean(waits()));
    check(
      continueRun().disabled && waits()!.textContent!.includes("the submitted message finishes"),
      "injection: Replace says it waits for the submitted message",
    );
    context = { ...context, injection_pending: false };
    sessions[0] = idleSession;
    flushSync(() => root.render(<Fixture desktop />));
    await until(() => !waits() && !continueRun().disabled);
    check(true, "injection: the form reopens when the turn ends");
    const beforeFork = writes.length;
    forkRun().click();
    await until(() => writes.length > beforeFork);
    const forked = writes.at(-1)!;
    check(
      forked.url.endsWith("/fork") && forked.body.config === undefined,
      "fork: a native fork carries no configuration",
    );
    check(
      !writes.slice(beforeFork).some((write) => write.url.endsWith("/context")),
      "fork: the source's context and agent stay unchanged",
    );
    flushSync(() => root.render(null));
    Socket.active.at(-1)?.publish({
      type: "config_options", session_id: sessions[0]!.id,
      options: [
        { id: "model", name: "Model", currentValue: "opus", options: [{ value: "opus", name: "Opus" }] },
        { id: "effort", name: "Reasoning", currentValue: "high", options: [{ value: "high", name: "High" }, { value: "max", name: "Max" }] },
        { id: "fast", name: "Fast mode", currentValue: false, options: [{ value: false, name: "Off" }, { value: true, name: "On" }] },
      ],
    });
    flushSync(() => root.render(<Fixture desktop />));
    await openForm();
    // Desktop: every option of the new agent at once, in the Agent pane's
    // grammar (one field per option, choices pressed or stepped with H/L).
    const forkRow = (id: string) =>
      container.querySelector<HTMLElement>(`[data-fork-configuration] [data-config-option="${id}"]`);
    await until(() => Boolean(forkRow("model") && forkRow("effort") && forkRow("fast")));
    check(
      !container.querySelector("[data-fork-configuration] select") && !button("More options"),
      "fork: every option is a field at once, with no disclosure or native list",
    );
    check(
      optionReads.at(-1)?.provider === "claude-code" && optionReads.at(-1)?.inherit_settings === undefined,
      "fork: the new agent's options come from its target preview",
    );
    await observe?.("fork-core");
    const beforeDraft = writes.length;
    const pick = async (id: string, label: string) => {
      [...forkRow(id)!.querySelectorAll<HTMLElement>("[data-config-choice]")]
        .find((choice) => choice.textContent === label)!.click();
      await until(() => Boolean(forkRow(id)!.querySelector("[data-config-choice][aria-pressed='true']")?.textContent === label));
    };
    await pick("effort", "Max");
    await pick("fast", "On");
    await until(() => Boolean(forkRow("fast")?.hasAttribute("data-config-changed")));
    check(
      writes.length === beforeDraft && forkRow("effort")!.textContent!.includes("was High") &&
        !continueRun().disabled,
      "fork: configuration edits stay local, name the start value, and leave Replace available",
    );
    await observe?.("fork-advanced");
    forkRun().click();
    await until(() => writes.length > beforeDraft);
    const configuredFork = writes.at(-1)!;
    check(configuredFork.url.endsWith("/fork") && (configuredFork.body.config as Record<string, unknown>).effort === "max" && (configuredFork.body.config as Record<string, unknown>).fast === true,
      "fork: native copy receives reasoning and boolean overrides together");
    flushSync(() => root.render(null));
    flushSync(() => root.render(<Fixture desktop />));
    await openForm();
    await until(() => Boolean(forkRow("fast")));
    await pick("fast", "On");
    const beforeReplace = writes.length;
    document.querySelector<HTMLElement>("[data-new-session-editor] [data-config-choice][aria-pressed='true']")!.focus();
    document.activeElement!.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", ctrlKey: true, metaKey: true, bubbles: true }));
    await until(() => writes.length > beforeReplace);
    const replaced = writes.at(-1)!;
    check(
      replaced.url.endsWith("/context") &&
        ((replaced.body.next_agent as Record<string, unknown>).config as Record<string, unknown>).fast === true,
      "replace: Mod+Enter in the form stages the new agent with its options",
    );
    await until(() => !container.querySelector("[data-new-session-editor]"));
    context = { ...context, next_agent: null, revision: context.revision + 1, applied_revision: context.revision + 1 };
    flushSync(() => root.render(null));
    flushSync(() => root.render(<Fixture desktop />));
    await openForm();
    await until(() => Boolean(container.querySelector("[data-fork-inherit] input")));
    container.querySelector<HTMLInputElement>('[data-fork-inherit] input[type="checkbox"]')!
      .click();
    await until(() => forkMode() === "linked");
    check(true, "fork: clearing inheritance is honored by a linked fork, not ignored");
    flushSync(() => root.render(null));
    flushSync(() => root.render(<Fixture desktop />));
    await openForm();
    container.querySelector<HTMLElement>("[data-new-session-editor] [data-session-subscription] [role=\"combobox\"]")!
      .dispatchEvent(new MouseEvent("mousedown", { bubbles: true, button: 0 }));
    await until(() => Boolean(option("Claude · Mink")));
    option("Claude · Mink").click();
    await until(() => forkMode() === "linked");
    const beforeCopy = writes.length;
    forkRun().click();
    await until(() => writes.length > beforeCopy);
    const copied = writes.at(-1)!;
    check(
      copied.url.endsWith("/duplicate") && copied.body.provider_account_id === "mink" &&
        (duplicateKeys.at(-1) ?? "").startsWith("duplicate-"),
      "fork: another subscription creates a linked fork with an idempotency key",
    );
    flushSync(() => root.render(null));
    Socket.active.at(-1)?.publish({ type: "machines", machines: [machine], resync: true });
    await runCreateDefaultsBrowserChecks(sessions[1]!, "Claude · Mink");
    await runDesktopCreateCockpitChecks(sessions[1]!, observe);
    // History keeps a fork with options, but nothing that would split the work.
    container.style.cssText = "width:680px;max-width:100%;margin:auto";
    flushSync(() => root.render(
      <SurfaceContext.Provider
        value={classifySurface({
          finePointer: true,
          hover: true,
          tabletWidth: false,
          touchCapable: false,
          desktopHost: true,
        })}
      >
        <BrowserProductTheme>
          <CssBaseline />
          <SessionContextSettings session={sessions[1]!} />
        </BrowserProductTheme>
      </SurfaceContext.Provider>,
    ));
    Socket.active.at(-1)?.publish({ type: "sessions", sessions });
    await until(() => Boolean(exactButton("Fork")) && !exactButton("Fork")!.disabled);
    exactButton("Fork")!.click();
    await until(() => Boolean(container.querySelector("[data-new-session-fork-run]")));
    check(
      !container.querySelector("[data-new-session-continue-run]") &&
        !container.querySelector("[data-new-session-continue]") &&
        !button("Select sessions") && !button("Replace or fork"),
      "history: Settings offers a configurable fork and no Replace or links",
    );
    flushSync(() => root.render(null));
    sessions[1] = { ...sessions[1]!, title: "network", trashed_at_ms: Date.now() };
    sessions[3] = { ...sessions[3]!, status: "starting", continued_from: sessions[1]!.id };
    for (const width of [360, 680]) {
      container.style.cssText = `width:${width}px;max-width:100%;margin:auto`;
      flushSync(() => root.render(
        <BrowserProductTheme>
          <CssBaseline />
          <Box sx={{ height: 560, display: "flex", flexDirection: "column-reverse" }}>
            <PreparingConversation sessionId={sessions[3]!.id} location="columbus on ovh" />
          </Box>
        </BrowserProductTheme>,
      ));
      for (const socket of Socket.active) socket.publish({ type: "sessions", sessions });
      Socket.active.at(-1)?.publish({
        type: "sync_patch",
        state: `queue:${sessions[3]!.id}`,
        version: width,
        value: { queue: [{ id: "first", text: "keep going", content: [], cmid: "context-handoff-op" }] },
        confirmed: [],
        resync: true,
      });
      await until(() => Boolean(container.querySelector('[data-session-handoff-link="trash"]')));
      await until(() => Boolean(container.querySelector("[data-handoff-cancel]")));
      check(!container.textContent!.includes("keep going"),
        `preparing ${width}: the queued first message stays in the Queue panel, not repeated here`);
      const status = container.querySelector('[role="status"]')!.getBoundingClientRect();
      const bounds = container.getBoundingClientRect();
      check(Math.abs(status.top + status.height / 2 - (bounds.top + bounds.height / 2)) < 65 && container.scrollWidth <= width,
        `preparing ${width}: status is centered without horizontal overflow`);
      check(Boolean(exactButton("Restore")), `preparing ${width}: source recovery stays visible`);
      await observe?.(`preparing-${width}`);
      // A startup that failed keeps the same page: why, Retry, and the source.
      flushSync(() => root.render(
        <BrowserProductTheme>
          <CssBaseline />
          <Box sx={{ height: 560, display: "flex", flexDirection: "column-reverse" }}>
            <PreparingConversation
              sessionId={sessions[3]!.id}
              location="columbus on hawk"
              blocked={{ detail: "The selected workspace could not be prepared (hawk). This session is retained; send a message or reload it to try again." }}
            />
          </Box>
        </BrowserProductTheme>,
      ));
      await until(() => Boolean(container.querySelector('[data-conversation-empty-state="blocked"] [data-session-handoff-link="trash"]')));
      const alert = container.querySelector('[role="alert"]');
      check(Boolean(alert?.textContent?.includes("Session didn't start") && alert.textContent.includes("could not be prepared")) &&
        container.scrollWidth <= width, `blocked ${width}: the reason replaces the progress without horizontal overflow`);
      check(Boolean(exactButton("Restore")), `blocked ${width}: source recovery stays visible`);
      const beforeRetry = writes.length;
      exactButton("Retry")!.click();
      await until(() => writes.length > beforeRetry);
      check(writes.at(-1)!.url.endsWith(`/sessions/${sessions[3]!.id}/reload`), `blocked ${width}: Retry reloads the session`);
      await observe?.(`blocked-${width}`);
    }
    container.querySelector<HTMLButtonElement>("[data-handoff-cancel]")!.click();
    await until(() => writes.some((write) => write.url.endsWith("/context/cancel")));
    const cancelled = writes.find((write) => write.url.endsWith("/context/cancel"))!;
    await until(() => getDraft(sessions[1]!.id).text === "keep going");
    check(
      cancelled.url.includes(sessions[3]!.id) && cancelled.body.operation === "handoff-op",
      "preparing: Cancel takes the handoff back and returns its message to the original",
    );
    // The actual Desktop and touch confirmations name the target, its
    // project, and the whole sidebar batch. The command still names the root.
    const { trashed_at_ms: _trashed, ...live } = sessions[1]!;
    const named: SessionMeta = { ...live, status: "running", title: "Fix the flaky sync test", workspace_name: "cowboy" };
    const trashChecks: boolean[] = [];
    for (const touch of [false, true]) {
      container.style.cssText = `width:${touch ? 390 : 680}px;max-width:100%;margin:auto`;
      const profile = classifySurface({
        finePointer: !touch, hover: !touch, tabletWidth: false, touchCapable: touch, desktopHost: !touch,
      });
      let accepted = 0;
      flushSync(() => root.render(
        <SurfaceContext.Provider value={profile}>
          <BrowserProductTheme>
            <CssBaseline />
            <DeleteSessionShell session={named} descendantCount={12} onClose={() => {}} onStopAndTrash={() => { accepted++; }} onDeletePermanently={() => {}} />
          </BrowserProductTheme>
        </SurfaceContext.Provider>,
      ));
      await until(() => Boolean(document.querySelector("[data-delete-session-name]")));
      trashChecks.push(
        document.querySelector("[data-delete-session-name]")!.textContent === "Fix the flaky sync testcowboy" &&
          Boolean(document.querySelector("[data-delete-session-name]")?.closest('[role="dialog"]')?.textContent?.includes("Move “Fix the flaky sync test” and its 12 sub-sessions to Trash?")),
      );
      await observe?.(`trash-confirmation-${touch ? "touch" : "desktop"}`);
      document.querySelector<HTMLButtonElement>("[data-session-trash-confirm]")!.click();
      trashChecks.push(accepted === 1);
      flushSync(() => root.render(null));
    }
    check(trashChecks.length === 4 && trashChecks.every(Boolean),
      "trash: Desktop and touch confirmations name the session, project and cascade count, and accept once");
    flushSync(() => root.render(null));
  } finally {
    root.unmount();
    container.remove();
    globalThis.fetch = realFetch;
    globalThis.WebSocket = realSocket;
  }
  await runAgentBrowserChecks();
  return checks;
}

/** The real Create modal, over the same isolated Machine/Provider/socket
 * fixture. Keep the existing Settings and Fork assertions above unchanged. */
async function runDesktopCreateCockpitChecks(
  source: SessionMeta,
  observe?: (stage: string) => Promise<void>,
) {
  const oldVim = getVimSetting();
  const realFetch = globalThis.fetch;
  const container = document.createElement("div");
  document.body.append(container);
  const root = createRoot(container);
  const desktop = classifySurface({
    finePointer: true,
    hover: true,
    tabletWidth: false,
    touchCapable: false,
    desktopHost: true,
  });
  const createdFolders: string[] = [];
  const posts: Record<string, unknown>[] = [];
  let reply: ((response: Response) => void) | undefined;
  let closed = 0;
  let generation = 0;
  globalThis.fetch = ((input: RequestInfo | URL, init?: RequestInit) => {
    if (String(input) === "/api/sessions" && init?.method === "POST") {
      posts.push(JSON.parse(String(init.body)));
      return new Promise<Response>((resolve) => {
        reply = resolve;
      });
    }
    return realFetch(input, init);
  }) as typeof fetch;
  function Fixture({ variant }: { variant: "session" | "folder" }) {
    const [open, setOpen] = useState(true);
    return (
      <SurfaceContext.Provider value={desktop}>
        <BrowserProductTheme>
          <CssBaseline />
          <DesktopWorkspaceProvider>
            <DesktopCommandProvider>
              <CreateDialog
                open={open}
                initialVariant={variant}
                onClose={() => {
                  closed++;
                  setOpen(false);
                }}
                onCreated={() => {
                  throw new Error("fixture rejects session creation");
                }}
                onFolderCreated={(id) => createdFolders.push(id)}
              />
            </DesktopCommandProvider>
          </DesktopWorkspaceProvider>
        </BrowserProductTheme>
      </SurfaceContext.Provider>
    );
  }
  const mount = (variant: "session" | "folder") =>
    flushSync(() => root.render(<Fixture key={++generation} variant={variant} />));
  const dialog = () => document.querySelector<HTMLElement>('[role="dialog"]')!;
  const field = () => dialog().querySelector<HTMLInputElement>('[data-modal-pane="title"] input')!;
  const primary = () => dialog().querySelector<HTMLButtonElement>('[data-ui-action="primary"]')!;
  const pane = (id: string) => dialog().querySelector<HTMLElement>(`[data-modal-pane="${id}"]`)!;
  const selectedType = () =>
    dialog().querySelector('[role="tab"][aria-selected="true"]')?.getAttribute("aria-label");
  const check = (value: unknown, message: string) => {
    if (!value) throw new Error("Desktop Create: " + message);
  };
  const tick = () => new Promise<void>((resolve) => setTimeout(resolve, 30));
  const until = async (ready: () => unknown, message: string) => {
    for (let n = 0; n < 150; n++) {
      if (ready()) return;
      await tick();
    }
    throw new Error(
      "Desktop Create timeout (" + posts.length + " requests): " + message + " · " + (dialog()?.textContent ?? "").slice(0, 1000),
    );
  };
  const press = (code: string, key: string, init: KeyboardEventInit = {}) =>
    flushSync(() =>
      document.activeElement!.dispatchEvent(
        new KeyboardEvent("keydown", {
          code,
          key,
          bubbles: true,
          cancelable: true,
          ...init,
        }),
      ),
    );
  const click = (element: HTMLElement) => flushSync(() => element.click());
  const enter = (input: HTMLInputElement, value: string) =>
    flushSync(() => {
      Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!.call(input, value);
      input.dispatchEvent(new Event("input", { bubbles: true }));
    });
  const focusedPane = () =>
    (document.activeElement as HTMLElement)?.closest<HTMLElement>("[data-modal-pane]")?.dataset
      .modalPane;
  const mod = isMac ? { metaKey: true } : { ctrlKey: true };
  const closeAction = () =>
    dialog().querySelector<HTMLButtonElement>('button[aria-label^="Close "]')!;
  const confirm = (text: string) =>
    [...document.querySelectorAll<HTMLButtonElement>('[role="dialog"] button')].find((b) =>
      b.textContent?.startsWith(text),
    )!;
  try {
    setVimSetting(false);
    mount("session");
    await new Promise((resolve) => setTimeout(resolve, 160));
    await until(
      () => primary() && !primary().disabled && document.activeElement === field(),
      "ready and title focused",
    );
    assertCreateFieldChrome(dialog(), true);
    check(
      dialog().querySelectorAll("[data-cockpit-field]").length === 7,
      "all session fields use v4 chrome",
    );
    check(
      closeAction() && !confirm("Cancel"),
      "header CloseAction is the only close, no footer Cancel",
    );
    check(
      primary().querySelector("[data-ui-keycap]")?.textContent === (isMac ? "⌘↵" : "Ctrl+↵"),
      "primary advertises Mod+Enter",
    );
    check(
      pane("placement").textContent?.includes("Workspace") &&
        pane("provider").textContent?.includes("Runtime / Provider & Preset"),
      "two named flat form sections",
    );
    const a = pane("placement").getBoundingClientRect();
    const b = pane("provider").getBoundingClientRect();
    if (innerWidth >= 780)
      check(a.right <= b.left && Math.abs(a.top - b.top) < 1, "sections fit side by side");
    check(dialog().scrollWidth <= dialog().clientWidth + 1, "no horizontal overflow");
    await observe?.("create-session-v4");

    press("Escape", "Escape", { isComposing: true });
    check(document.activeElement === field() && closed === 0, "composing Escape keeps the title");
    press("Escape", "Escape");
    check(
      document.activeElement?.hasAttribute("data-desktop-field-cursor"),
      "Escape moves to Normal",
    );
    check(
      dialog().querySelectorAll("[role='tab'] [data-shortcut-state='available']").length === 2,
      "Normal exposes both digit slots",
    );
    press("Digit2", "2");
    await tick();
    check(selectedType() === "Folder", "2 switches to folder without an Insert jump");
    press("KeyK", "k");
    check(
      document.activeElement?.getAttribute("aria-label") === "Folder",
      "K reaches selected tab: " + document.activeElement?.outerHTML.slice(0, 240),
    );
    press("KeyH", "h");
    check(selectedType() === "Session", "H switches the tab");
    press("KeyL", "l");
    check(selectedType() === "Folder", "L switches back");
    press("Digit1", "1");
    press("KeyJ", "j");
    check(
      document.activeElement?.hasAttribute("data-desktop-field-cursor"),
      "J reaches title Normal",
    );
    press("KeyI", "i");
    check(document.activeElement === field(), "I reenters title");

    // Control motions move between actual modal panes, not between MUI fields.
    press("KeyJ", "j", { ctrlKey: true });
    await until(
      () => focusedPane() === "placement" || focusedPane() === "provider",
      "Control-J enters lower pane",
    );
    if (innerWidth >= 780) {
      if (focusedPane() === "provider") press("KeyH", "h", { ctrlKey: true });
      await until(() => focusedPane() === "placement", "Control-H enters Workspace");
      press("KeyL", "l", { ctrlKey: true });
      await until(
        () => focusedPane() === "provider" && pane("provider").dataset.modalPaneFocused === "true",
        "Control-L enters Runtime and moves focus paint",
      );
      check(
        pane("placement").dataset.modalPaneFocused === "false",
        "unfocused Workspace has no active perimeter",
      );
      press("KeyH", "h", { ctrlKey: true });
      await until(() => focusedPane() === "placement", "Control-H restores Workspace");
    }
    press("KeyK", "k", { ctrlKey: true });
    await until(() => focusedPane() === "title", "Control-K returns to title");
    setVimSetting(true);
    field().focus();
    press("Escape", "Escape");
    check(field().dataset.vimInputMode === "normal", "Vim Normal remains on the actual input");
    press("KeyI", "i");
    check(field().dataset.vimInputMode === "insert", "Vim I restores Insert");
    setVimSetting(false);

    // The chevron opens the independent context modal, keeps choices on return,
    // and does not let Mod+Enter submit the parent from the nested picker.
    const context = () =>
      dialog().querySelector<HTMLButtonElement>('button[aria-label="Select sessions"]')!;
    check(
      context().querySelector("[data-ui-opens]") &&
        !context().querySelector("[data-ui-dropdown-caret]"),
      "context is a drill-down trigger",
    );
    click(context());
    await until(() => document.querySelector("[data-context-choices]"), "nested context picker");
    check(
      [...dialog().querySelectorAll("[role='tab'] [data-ui-keycap]")].every(
        (cap) => cap.getAttribute("data-shortcut-state") === "inactive",
      ),
      "nested picker dims the type shortcuts",
    );
    const search = document.querySelector<HTMLInputElement>(
      'input[aria-label="Search context sessions"]',
    )!;
    enter(search, source.title);
    await until(
      () => document.querySelector(`[data-session-destination-session="${CSS.escape(source.id)}"]`),
      "context source",
    );
    click(
      document.querySelector<HTMLElement>(
        `[data-session-destination-session="${CSS.escape(source.id)}"]`,
      )!,
    );
    press("Enter", "Enter", mod);
    check(posts.length === 0, "nested modal does not confirm Create");
    click(confirm("Done"));
    await until(() => !document.querySelector("[data-context-choices]"), "return to Create");
    check(
      dialog().querySelector("[data-context-picker]")?.textContent?.includes(source.title),
      "context chip survives return",
    );
    await until(()=>!primary().disabled,"ready after context selection");
    primary().focus();
    check(!press("Enter", "Enter"), "bare Enter on primary is suppressed");
    check(posts.length === 0, "bare Enter never creates");
    field().focus();
    press("Enter", "Enter", mod);
    await until(
      () => posts.length === 1 && primary().getAttribute("aria-busy") === "true",
      "pending Create",
    );
    check(
      primary().disabled &&
        posts[0]?.provider === "claude-code" &&
        (posts[0]?.context_sources as string[])?.includes(source.id),
      "pending disables submit and carries chosen context",
    );
    press("Enter", "Enter", mod);
    check(posts.length === 1, "duplicate pending confirmation is ignored");
    reply!(new Response("Fixture creation failed", { status: 503 }));
    await until(
      () => !primary().disabled && Boolean(dialog().querySelector('[role="alert"]')),
      "failed Create restores action",
    );
    check(
      /Fixture creation failed|Needs a connection/.test(
        dialog().querySelector('[role="alert"]')?.textContent ?? "",
      ),
      "creation error stays in the form",
    );
    click(closeAction());
    await until(() => Boolean(confirm("Keep editing")), "dirty session discard confirmation");
    click(confirm("Discard"));
    await until(() => !document.querySelector('[role="dialog"]'), "session discarded");

    mount("folder");
    // The kept-mounted Create shell selects its fresh title at 120 ms.
    // Exercise navigation after that initial focus transfer has settled.
    await new Promise((resolve) => setTimeout(resolve, 160));
    await until(() => field() && document.activeElement === field(), "folder name focused");
    assertCreateFieldChrome(dialog(), true);
    check(
      primary().disabled && getComputedStyle(primary()).opacity === "1",
      "empty folder has crisp disabled action",
    );
    enter(field(), "Cockpit folder");
    await until(() => !primary().disabled, "folder ready");
    const toggle = () => dialog().querySelector<HTMLElement>("[data-folder-defaults-toggle]")!;
    check(
      toggle().querySelector("[data-ui-dropdown-caret]"),
      "folder defaults disclosure uses caret",
    );
    await observe?.("create-folder-v4");
    click(toggle());
    const provider = () => dialog().querySelector<HTMLElement>('[data-default-field="provider"]')!;
    await until(provider, "defaults expanded");
    check(
      getComputedStyle(provider()).borderTopWidth === "0px",
      "flat defaults rows do not draw nested borders",
    );
    click(provider());
    await until(
      () => document.activeElement?.getAttribute("aria-label") === "Search defaults",
      "default editor focuses its search",
    );
    const searchControl = (document.activeElement as HTMLElement).closest<HTMLElement>(
      ".MuiInputBase-root",
    )!;
    const sizeProbe = document.createElement("div");
    sizeProbe.style.borderRadius = uiSize(UI_RADIUS.control);
    document.body.append(sizeProbe);
    check(
      Math.abs(
        parseFloat(getComputedStyle(searchControl).borderRadius) -
          parseFloat(getComputedStyle(sizeProbe).borderRadius),
      ) < 0.2,
      "folder default editor uses compact control radius",
    );
    sizeProbe.remove();
    check(
      document.querySelectorAll('[role="dialog"]').length === 1 &&
        primary().textContent?.startsWith("Back to folder"),
      "defaults reuse modal and back action",
    );
    await observe?.("create-folder-default-v4");
    press("Escape", "Escape");
    await until(
      () => document.activeElement?.hasAttribute("data-desktop-field-cursor"),
      "Escape leaves defaults search",
    );
    press("Escape", "Escape");
    await until(() => document.activeElement === provider(), "Escape returns to the same default");
    check(field().value === "Cockpit folder", "folder name survives detail navigation");
    click(closeAction());
    await until(
      () => Boolean(confirm("Keep editing")),
      "header close asks before discarding folder",
    );
    click(confirm("Keep editing"));
    await until(
      () => document.querySelectorAll('[role="dialog"]').length === 1,
      "keep editing returns to Create",
    );
    check(field().value === "Cockpit folder", "keep editing preserves name");
    field().focus();
    press("Enter", "Enter", mod);
    await until(
      () => createdFolders.length === 1 && !document.querySelector('[role="dialog"]'),
      "Mod+Enter creates one folder",
    );
  } finally {
    flushSync(() => root.unmount());
    container.remove();
    for (const id of createdFolders) removeSessionFolder(id);
    globalThis.fetch = realFetch;
    setVimSetting(oldVim);
  }
}
