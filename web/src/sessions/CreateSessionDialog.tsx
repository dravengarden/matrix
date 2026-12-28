import { AccessField, useAccessMode } from "../agents/AccessField";
import { ServiceGate } from "../service/ServiceGate";
import { heldReason } from "../service/serviceFunctions";
import { useCardAccess } from "../useCardAccess";
import { useCreationPlacement } from "../agents/useCreationPlacement";
import { AgentFields } from "../agents/AgentPicker";
import { agentProvider, useAgentChoice } from "../agents/useAgents";
import { DetentSheet } from "@cowboy/app-shell";
import {
  Alert,
  Box,
  Button,
  MenuItem,
  Stack,
  Typography,
  useTheme,
} from "@mui/material";
import { useEffect, useMemo, useRef, useState } from "react";
import { flushSync } from "react-dom";
import { AiInstallationPicker, installationCapacity } from "../AiInstallationPicker";
import { createDefaultsChanges, createDefaultsSummary } from "../createDefaultsSummary";
import {
  type CreateVariant,
  CreateVariantPicker,
} from "../CreateVariantPicker";
import { useBrowserRequest, CreateBrowserFields, useCreateBrowser } from "../standaloneBrowser/CreateBrowserFields";
import { desktopKeyIntent, installNativeCompositionTracker } from "../desktop/commands/keyIntent";
import { isModalTextField } from "../desktop/commands/modalNavigation";
import { CockpitTextField } from "../desktop/modalCockpitViews";
import { Action } from "../ui/primitives/Action";
import { CreateFormPane, CreateSessionDesktopForm, CreateSessionGrid } from "./CreateSessionDesktopForm";
import { uiSize } from "../ui/tokens/designTokens";
import { isInputVimNormal, subscribeInputVimMode } from "../desktop/vim/inputVim";
import { FolderCreationDefaults } from "../FolderCreationDefaults";
import {
  FOLDER_DEFAULT_FIELDS,
  type FolderDefaultKey,
  type FolderDefaults,
  resolveFolderDefaults,
} from "../folderDefaults";
import { folderSessionHints } from "../folderSessionHints";
import { isImeKeyEvent } from "../imeKey";
import { Kbd, useConfirmEnter } from "../Kbd";
import { useKeyboardOpen } from "../keyboardInset";
import { MobileDecisionActions } from "../MobileDecisionActions";
import { useNavbarAtBottom } from "../navbarSettings";
import { installationPresetsForAccount, resolveCreateSessionPreset } from "../newSessionPreset";
import { ENTER_LABEL, MOD_LABEL } from "../platform";
import type { SessionMeta } from "../protocol";
import { useProviderCatalog } from "../providerCatalog";
import { SessionContextPicker } from "../SessionContextPicker";
import { sessionDirectoryChoices } from "../sessionDirectoryChoices";
import { normalizeSessionFolderName, sessionFolderById } from "../sessionFolders";
import { announceSessionFolderCreated } from "../SessionFolderUi";
import { SessionPresetPicker } from "../SessionPresetPicker";
import { SessionSubscription, useSessionSubscription } from "../SessionSubscription";
import { ConfirmSheet, Sheet } from "../Sheet";
import { useSheetKeyboardDiagnostics } from "../sheetKeyboardDiagnostics";
import {
  createSessionFolder,
  markSessionHydrated,
  renameSession,
  setSessionFolderDefaults,
  useCreateSessionStoreState,
} from "./useCreateSessionStore";
import { useSurfaceProfile } from "../surface/SurfaceProfile";
import { useProjectPlacement } from "../useProjectPlacement";
import { newUuid } from "../uuid";
import { WorkspacePicker } from "../WorkspacePicker";

import { pendingKey } from "./pendingCreation";
import { PendingCreation, createSessionFailureMessage, postCreateSession, type WorkspaceChoice, type WorkspaceWorkItem } from "./createSessionSubmit";
export type { WorkspaceChoice, WorkspaceWorkItem };

export const NO_SESSIONS: readonly SessionMeta[] = [];

export function CreateDialog({
    open,
    onClose,
    onCreated,
    initialFolder = null,
    initialVariant = "session",
    folderOnly = false,
    onFolderCreated,
}: {
    open: boolean;
    onClose: () => void;
    /** Called with a local projection so the UI can focus it before the WS list catches up. */
    onCreated: (session: SessionMeta, folder: string | null) => void;
    initialFolder?: string | null;
    initialVariant?: CreateVariant;
    /** Folder-tree shortcuts keep one focused task; Create still offers all types. */
    folderOnly?: boolean;
    onFolderCreated?: (id: string, parent: string | null) => void;
}): React.JSX.Element {
    const keyboardOpen = useKeyboardOpen();
    const [variant, setVariant] = useState<CreateVariant>(folderOnly ? "folder" : initialVariant);
    const creatingRef = useRef(false);
    // One key per opened sheet: a repeated submit of the same Create names the
    // same session to the daemon instead of creating a second one.
    const createKeyRef = useRef("");
    const { machines, sessionDirectories, allSessions, sessionCount } = useCreateSessionStoreState(open);
    const [directory, setDirectory] = useState(initialFolder ?? "");
    const directoryDefaults = resolveFolderDefaults(sessionDirectories, directory || null);
    // The sheet stays mounted: a closed one must not re-render on session frames.
    // Fields the directory leaves unset follow its most recent session, so a
    // directory used for one project needs no configuration to stay consistent.
    const sessionHints = useMemo(
        () => folderSessionHints(allSessions, sessionDirectories, directory || null),
        [allSessions, sessionDirectories, directory],
    );
    const access = useCardAccess(open && !folderOnly);
    const choice = useAgentChoice(open && access?.mode !== "denied", directoryDefaults.values.default_agent_id, directory, true, { preset: directoryDefaults.values.preset });
    const sourcePlacement = useProjectPlacement(open && !folderOnly, machines, choice.agent ? { ...directoryDefaults.values, provider: agentProvider(choice.agent) } : directoryDefaults.values, sessionHints, Boolean(choice.agent), variant === "session" && access?.mode !== "legacy");
    const { placement, provider, derived, retry } = useCreationPlacement(open && variant === "session", directory, sourcePlacement, choice, access);
    const accessMode = useAccessMode(open, choice.agent);
    const [presetOverride, setPresetOverride] = useState<string | undefined>();
    const fullInstallation = placement.installations.find((installation) => installation.full);
    const machineId = placement.machineId;
    const cwd = placement.project?.projectId ?? "";
    const subscription = useSessionSubscription(
        open && variant === "session" && choice.legacy,
        provider,
        sessionHints?.provider === provider ? sessionHints.account : undefined,
    );
    const desktop = useSurfaceProfile().kind === "desktop";
    // Desktop keyboard layer (FOCUS.md "Modals"): a text field is Insert,
    // everything else is Normal, where the shared modal grammar runs (digits
    // and H/L pick the type, J/K move, I edits). Drives the visible slots.
    const [focusZone, setFocusZone] = useState<"tabs" | "text" | "other">("text");
    // Session and Folder share one Sessions-tree location: both place an
    // item in the same tree, so switching between them keeps the choice.
    const directoryChoices = useMemo(() => sessionDirectoryChoices(sessionDirectories, true), [sessionDirectories]);
    const [folderName, setFolderName] = useState("");
    const [folderDefaults, setFolderDefaults] = useState<FolderDefaults>({});
    const [folderDefaultsExpanded, setFolderDefaultsExpanded] = useState(false);
    const [folderDefaultField, setFolderDefaultField] = useState<FolderDefaultKey | null>(null);
    const editingFolderDefault = variant === "folder" && folderDefaultField !== null;
    const folderEffective = { ...directoryDefaults.values, ...folderDefaults };
    const folderPresetMismatch = choice.legacy && Boolean(folderEffective.preset && !folderEffective.preset.startsWith(`${folderEffective.provider ?? "claude-code"}/`));
    const { catalog: folderCatalog, error: folderCatalogError } = useProviderCatalog(open && variant === "folder");
    // Cancel, Esc, backdrop and swipe-down ask before throwing away input.
    // Captured at open, so the generated default titles do not count as edits.
    const openedDefaults = useRef({ title: "" });
    const [confirmDiscard, setConfirmDiscard] = useState(false);
    const requestClose = (): void => {
        if (!formDirty()) { onClose(); return; }
        // Open after the initiating Escape finishes bubbling, or the new
        // confirmation's own escape listener would close it at once.
        globalThis.requestAnimationFrame(() => setConfirmDiscard(true));
    };
    const discardAndClose = (): void => { setConfirmDiscard(false); onClose(); };
    const closeLevel = (): void => { if (editingFolderDefault) setFolderDefaultField(null); else requestClose(); };
    const [workItemId, setWorkItemId] = useState("");
    const [contextSources, setContextSources] = useState<string[]>([]);
    const [creating, setCreating] = useState(false);
    const browser = useCreateBrowser(open && desktop && !folderOnly);
    const browserRequested = useBrowserRequest(desktop && !folderOnly, open);
    const [createError, setCreateError] = useState("");
    const selectedWorkspace: WorkspaceChoice | undefined = placement.project ? {
        value: placement.project.projectId,
        label: placement.project.name,
        help: machines.find((m) => m.id === machineId)?.workspaces.find((w) => w.id === cwd)?.canonical_path ?? "",
        active_work_items: [],
    } : undefined;
    const selectedProviderEntry = placement.installation?.entry;
    const selectedInstalledProvider = placement.installation?.installed;
    const availablePresets = installationPresetsForAccount(provider, placement.installation, subscription.data, subscription.value);
    const presetState = resolveCreateSessionPreset(provider, availablePresets, directoryDefaults.values, placement.installationChosen, presetOverride);
    const { inherited: inheritedPreset, override: effectivePresetOverride, selected: selectedPreset, available: presetAvailable } = presetState;
    const providerAvailable = (candidate: string): boolean => Boolean(candidate && placement.ready && candidate === provider);
    const selectedWorkItem = selectedWorkspace?.active_work_items.find((item) => item.id === workItemId);
    // Editable session title. Empty on Create → renameSession no-ops → the
    // daemon's default + first-prompt auto-title apply. RESET to a fresh default
    // on every open (below): the sheet stays mounted, so this state would
    // otherwise survive and show the last-typed value.
    const [title, setTitle] = useState<string>("");
    const titleRef = useRef<HTMLInputElement>(null);
    const createPaperRef = useRef<HTMLDivElement>(null);
    const titleFocusTimer = useRef<ReturnType<typeof globalThis.setTimeout> | undefined>(undefined);
    // Session count, captured in a ref so its default name is computed at open
    // time WITHOUT a session arriving mid-edit clobbering what you're typing.
    const sessionCountRef = useRef(sessionCount);
    sessionCountRef.current = sessionCount;
    // A fresh Create selects its default title for immediate replacement.
    // Touch transfers the opener's in-gesture keyboard claim after mounting.
    useEffect(() => {
        if (!open) return undefined;
        installNativeCompositionTracker();
        setFocusZone("text");
        setVariant(folderOnly ? "folder" : browserRequested.current && browser.available ? "browser" : initialVariant);
        browserRequested.current = false;
        // A title nobody can store is not offered.
        const initialTitle = heldReason("session.rename") ? "" : `New session ${sessionCountRef.current + 1}`;
        openedDefaults.current = { title: initialTitle };
        setConfirmDiscard(false);
        creatingRef.current = false;
        createKeyRef.current = newUuid();
        setTitle(initialTitle);
        setDirectory(initialFolder ?? "");
        setPresetOverride(undefined);
        setFolderName("");
        browser.reset();
        setFolderDefaults({});
        setFolderDefaultsExpanded(false);
        setFolderDefaultField(null);
        setWorkItemId("");
        setContextSources([]);
        setCreating(false);
        setCreateError(pendingKey() ? "Check the previous creation before starting another session." : "");
        const unsubscribeVim = subscribeInputVimMode(() => {
            const active = document.activeElement;
            if (!(active instanceof Element) || !active.closest("[role='dialog']")) return;
            setFocusZone(
                active.closest("[role='tablist']")
                    ? "tabs"
                    : isModalTextField(active) && !isInputVimNormal(active) ? "text" : "other",
            );
        });
        const t = globalThis.setTimeout(() => {
            titleRef.current?.focus({ preventScroll: true });
            titleRef.current?.select();
        }, 120);
        titleFocusTimer.current = t;
        return () => {
            unsubscribeVim();
            globalThis.clearTimeout(t);
            if (titleFocusTimer.current === t) titleFocusTimer.current = undefined;
        };
    }, [open]);
    function formDirty(): boolean {
        return folderName.trim() !== "" || Object.keys(folderDefaults).length > 0 ||
            title !== openedDefaults.current.title ||
            directory !== (initialFolder ?? "") || effectivePresetOverride !== undefined ||
            workItemId !== "" || contextSources.length > 0 ||
            choice.changed || placement.chosen || subscription.chosen;
    }
    const navbarAtBottom = useNavbarAtBottom();
    // Field geometry for the touch Create cover, whose sheet a phone has
    // shown stranded part-way down above the keyboard (sheetKeyboardDiagnostics).
    useSheetKeyboardDiagnostics(
        "create",
        open && !desktop,
        () => titleRef.current?.closest("[role='dialog']") ?? null,
    );
    const theme = useTheme();
    const create = (): void => {
        if (creatingRef.current) return;
        if (editingFolderDefault) { setFolderDefaultField(null); return; }
        if (variant === "browser") {
            // A standalone browser (chg-9c8gx3) lands in the dialog's folder
            // and opens as a workspace item once the Controller created it.
            if (!browser.ready) return;
            creatingRef.current = true;
            setCreating(true);
            void browser.create(folderName, directory || null).then(onClose, (error: Error) => {
                creatingRef.current = false;
                setCreating(false);
                setCreateError(error.message);
            });
            return;
        }
        if (variant === "folder") {
            if (folderPresetMismatch) return;
            const name = normalizeSessionFolderName(folderName);
            if (name === null) return;
            if (directory && !sessionDirectories.folders.some((folder) => folder.id === directory)) {
                setCreateError("The Sessions directory was removed. Choose another directory or Global.");
                return;
            }
            // Folders are synced presentation state: the create is optimistic
            // and local, so the sheet closes at once and the Sessions list
            // reveals the new row.
            creatingRef.current = true;
            const id = createSessionFolder(name, directory || null, null, folderDefaults);
            if (id) {
                announceSessionFolderCreated(id, directory || null);
                onFolderCreated?.(id, directory || null);
            }
            onClose();
            return;
        }
        const pending = pendingKey();
        if (pending) {
            creatingRef.current = true;
            setCreating(true);
            void postCreateSession({ separate: false, idempotencyKey: pending }).then(
                ({ session_id }) => setCreateError(`Creation completed. Open ${session_id} in Sessions.`),
                (error) => setCreateError(createSessionFailureMessage(error)),
            ).finally(() => {
                if (!pendingKey()) createKeyRef.current = newUuid();
                creatingRef.current = false;
                setCreating(false);
            });
            return;
        }
        if (creating || !placement.ready || !providerAvailable(provider) || !(choice.legacy ? presetAvailable : choice.selection) || !machineId || !cwd) return;
        if (directory && !sessionDirectories.folders.some((folder) => folder.id === directory)) {
            setCreateError("The Sessions directory was removed. Choose another directory or Global.");
            return;
        }
        if (choice.legacy && !subscription.allowed) {
            setCreateError("Choose an available subscription before creating this session.");
            return;
        }
        // POST (not the fire-and-forget WS `new_session`) so we get the assigned
        // id back synchronously and can focus the new session the moment it's
        // created.
        creatingRef.current = true;
        setCreating(true);
        setCreateError("");
        void (async (): Promise<void> => {
            let created = false;
            try {
                const data = await postCreateSession({
                    separate: placement.separate,
                    idempotencyKey: createKeyRef.current,
                    payload: {
                        ...(choice.selection ?? { provider, provider_account_id: subscription.value || undefined, preset: selectedPreset }),
                        ...(derived ? { agent_revision: choice.agent!.revision, agent_id: choice.agent!.id } : {}),
                        ...accessMode.payload,
                        context_sources: contextSources,
                        machine_id: machineId,
                        runtime_machine_id: placement.runtimeMachineId,
                        cwd,
                        folder_id: directory,
                        initial_prompt: selectedWorkItem
                            ? `Resume Columbus work item ${selectedWorkItem.id}. Read its durable metadata and relevant artifact, then set the native agent goal when supported. Keep plan, progress, review, and session state in the active agent runtime.`
                            : undefined,
                    },
                });

                // Known-empty: no history is coming (the agent only starts on the
                // first prompt, and OpenSession doesn't snapshot), so mark it
                // hydrated now — otherwise the transcript skeleton spins forever.
                markSessionHydrated(data.session_id);
                // Apply the title set in the modal. renameSession trims +
                // no-ops on empty, so a cleared title falls back to the
                // daemon default + first-prompt auto-title.
                renameSession(data.session_id, title);
                const sourcePath = selectedWorkspace?.help ?? cwd;
                const trimmedTitle = title.trim();
                onCreated({
                    id: data.session_id,
                    provider,
                    ...(data.agent_id ? { agent_id: data.agent_id, agent_revision: data.agent_revision ?? null } : choice.selection ? { agent_id: choice.selection.agent_id } : {}),
                    ...(selectedProviderEntry
                        ? {
                            provider_version:
                                data.provider_version || selectedProviderEntry.provider_version,
                            provider_generation_digest:
                                data.provider_generation_digest ||
                                (selectedInstalledProvider?.generation_digest ??
                                    selectedProviderEntry.artifact_digest ?? ""),
                            ...(data.provider_auth_generation !== undefined
                                ? { provider_auth_generation: data.provider_auth_generation }
                                : selectedInstalledProvider?.auth_generation !== undefined
                                ? { provider_auth_generation: selectedInstalledProvider.auth_generation }
                                : {}),
                        }
                        : {}),
                    machine_id: data.machine_id ?? placement.runtimeMachineId,
                    ...(data.provider_account_id ? { provider_account_id: data.provider_account_id } : {}),
                    cwd: data.cwd ?? sourcePath,
                    ...(Object.hasOwn(data, "execution_binding") ? { execution_binding: data.execution_binding } : {}),
                    title: trimmedTitle || `${provider} · ${sourcePath}`,
                    status: "starting",
                    origin: "web",
                    ...(selectedWorkspace
                        ? {
                            workspace_id: selectedWorkspace.value,
                            workspace_name: selectedWorkspace.label,
                            workspace_source_path: selectedWorkspace.help,
                        }
                        : {}),
                }, directory || null);
                created = true;
                onClose();
            } catch (error) {
                if (derived && !(error instanceof PendingCreation)) { createKeyRef.current = newUuid(); retry(); }
                setCreateError(createSessionFailureMessage(error));
            } finally {
                // A created session keeps the sheet submitted while it closes;
                // the next open resets it. Releasing here would let a second
                // activation during the close animation create a duplicate.
                if (!created) {
                    creatingRef.current = false;
                    setCreating(false);
                }
            }
        })();
    };
    // Desktop confirmations consistently require Mod+Enter. Keep bare Enter
    // available to the Select controls in this form; the title field and
    // focused Create button suppress their own native bare-Enter activation.
    // Mobile retains its established single-Enter form behaviour.
    useConfirmEnter(open && desktop && !confirmDiscard, create, {
        suppressBareEnter: false,
        owner: createPaperRef,
    });
    // The shared modal grammar (modalNavigation) owns Insert/Normal and hjkl.
    // A composing IME keeps every key: its Esc cancels the marked text, never
    // the modal.
    const onDesktopFormKeyDown = (e: React.KeyboardEvent<HTMLDivElement>): void => {
        if (!desktop || e.defaultPrevented) return;
        if (desktopKeyIntent(e.nativeEvent).owner === "ime" && e.key === "Escape") {
            e.stopPropagation();
        }
    };
    const directoryName = sessionFolderById(sessionDirectories, directory)?.name ?? "directory";
    const projectFromDirectory = placement.hinted.project ||
        Boolean(directoryDefaults.sources.project || directoryDefaults.sources.machine);
    const defaultsSummary = createDefaultsSummary({
        directoryName,
        explicitSources: Object.values(directoryDefaults.sources).map((id) => sessionFolderById(sessionDirectories, id)?.name ?? "directory"),
        hintSession: placement.hinted.project || placement.hinted.installation || subscription.hinted ? sessionHints?.session.title : undefined,
    });
    const saveableDefaults = variant === "session" && (choice.legacy || choice.selection) && directory && placement.ready && placement.project && (derived || placement.installation)
        ? createDefaultsChanges(directoryDefaults.values, {
            project: placement.project.projectId,
            projectName: placement.project.name,
            machine: placement.project.machineId,
            runtime_machine: placement.runtimeMachineId,
            provider,
            agentId: choice.selection?.agent_id,
            // Only a picked preset is pinned; the agent default stays live.
            preset: effectivePresetOverride || undefined,
        })
        : undefined;
    const form = (
            <Stack
                spacing={desktop ? uiSize(10) : 2}
                sx={{ mt: desktop ? 0 : 1 }}
                onKeyDown={onDesktopFormKeyDown}
                onFocus={(e): void => {
                    setFocusZone(
                        e.target instanceof Element && e.target.closest("[role='tablist']")
                            ? "tabs"
                            : e.target instanceof Element && isModalTextField(e.target) && !isInputVimNormal(e.target) ? "text" : "other",
                    );
                }}
                onBlur={(e): void => {
                    if (!(e.relatedTarget instanceof Node && e.currentTarget.contains(e.relatedTarget))) {
                        setFocusZone("other");
                    }
                }}
            >
                {createError ? <Alert severity="error">{createError}</Alert> : null}
                {variant === "session" && choice.legacy && !presetAvailable && <Alert severity="warning">The inherited preset is unavailable for this agent. Choose a compatible preset or Agent default.</Alert>}
                {!editingFolderDefault && <>
                {!folderOnly && <CreateFormPane desktop={desktop} pane="type" label="Type" entry="[aria-selected='true']"><CreateVariantPicker
                    value={variant}
                    disabled={creating}
                    keyboard={desktop}
                    cockpit={desktop}
                    browser={desktop && (browser.available || heldReason("page.browsers") !== undefined)}
                    digitsAvailable={focusZone !== "text" && !creating}
                    onChange={(next, source): void => {
                        if (source === "roving") {
                            // A keyboard pick (digit, H/L) keeps the Normal
                            // cursor where it is; I edits the title.
                            setVariant(next);
                            setCreateError("");
                            return;
                        }
                        // Flush the new title while still inside the tap gesture:
                        // WebKit can raise the keyboard only for this synchronous focus.
                        globalThis.clearTimeout(titleFocusTimer.current);
                        const select = next === "session";
                        flushSync(() => {
                            setVariant(next);
                            setCreateError("");
                        });
                        const input = titleRef.current;
                        input?.focus({ preventScroll: true });
                        if (input && select) {
                            input.select();
                            requestAnimationFrame(() => {
                                if (document.activeElement === input) input.select();
                            });
                        }
                    }}
                /></CreateFormPane>}
                </>}
                <Stack spacing={desktop ? uiSize(8) : 1.5} id="create-variant-panel" role="tabpanel" aria-labelledby={folderOnly || editingFolderDefault ? undefined : `create-${variant}-tab`} aria-label={folderOnly || editingFolderDefault ? "Folder settings" : undefined}>
                    <Stack spacing={desktop ? uiSize(8) : 1.5} sx={{ display: editingFolderDefault ? "none" : "flex" }}>
                    {variant === "session" && placement.error ? <Alert severity="error">{placement.error}</Alert> : null}
                    <CreateFormPane desktop={desktop} pane="title" label={variant === "session" ? "Title" : "Name"} entry="input" entryMode="input">
                    <ServiceGate fn={variant === "session" ? "session.rename" : undefined}><CockpitTextField
                        cockpit={desktop}
                        fullWidth={desktop}
                        size={desktop ? "small" : "medium"}
                        label={variant === "folder" ? "Folder name" : variant === "browser" ? "Browser name" : "Title"}
                        value={variant === "session" ? title : folderName}
                        onChange={(e): void => {
                            if (variant === "session") setTitle(e.target.value);
                            else setFolderName(e.target.value);
                        }}
                        // A folder is not a contact: without this iOS reads
                        // "name" and raises the AutoFill Contact bar
                        // (FolderNameShell, physical iPad 2026-09-17).
                        autoComplete={variant === "session" ? undefined : "off"}
                        name={variant === "folder" ? "matrix-session-folder" : undefined}
                        disabled={creating || (variant === "session" && heldReason("session.rename") !== undefined)}
                        inputRef={titleRef}
                        autoFocus
                        onFocus={(e): void => {
                            // Select the whole default ("New session N") on EVERY focus, so
                            // tapping the field replaces it in one go. Deferred a frame — iOS
                            // collapses a synchronous select() back to a caret. Same logic as
                            // the session-rename field (Composer.tsx).
                            const input = e.target as HTMLInputElement;
                            if (variant === "session") {
                                requestAnimationFrame(() => {
                                    if (document.activeElement === input) input.select();
                                });
                            }
                        }}
                        onKeyDown={(e): void => {
                            // Mobile keeps its touch-form Enter behaviour. Desktop uses the
                            // modal-wide Mod+Enter handler; bare Enter must never confirm.
                            if (
                                e.key === "Enter" && !e.shiftKey &&
                                !isImeKeyEvent(e.nativeEvent)
                            ) {
                                e.preventDefault();
                                if (!desktop) create();
                            }
                        }}
                        placeholder={variant === "folder" ? "Name this folder" : variant === "browser" ? browser.defaultLabel : "Name this session"}
                        helperText={variant === "folder"
                            ? "Organize your sessions."
                            : variant === "browser" ? "A remote browser, not tied to any account."
                            : "Clear to auto-name from the first message"}
                    /></ServiceGate>
                    </CreateFormPane>
                    {variant === "browser" ? <CreateFormPane desktop={desktop} pane="browser" label="Browser" entry="input" entryMode="input">
                        <CreateBrowserFields state={browser} disabled={creating} desktop={desktop} />
                    </CreateFormPane> : variant === "folder" ? <CreateFormPane desktop={desktop} pane="directory" label="Directory">
                        <WorkspacePicker
                            cockpit={desktop}
                            label="Inside folder (optional)"
                            clearable
                            hierarchyPreferenceKey="matrix.sessionDirectoryHierarchy"
                            legacyHierarchyPreferenceKey="cowboy.sessionDirectoryHierarchy"
                            entries={directoryChoices}
                            value={directory}
                            onChange={setDirectory}
                        />
                    </CreateFormPane> : (
                        <CreateSessionGrid desktop={desktop}>
                            <CreateFormPane desktop={desktop} pane="placement" label="Directory & Project" section="Workspace">
                            <Stack spacing={desktop ? uiSize(12) : 1.5} sx={{ minWidth: 0 }}>
                                {/* The directory decides every default below, so it is chosen first. */}
                                <ServiceGate fn="page.folders"><WorkspacePicker
                                    cockpit={desktop}
                                    label="Directory (optional)"
                                    clearable
                                    hierarchyPreferenceKey="matrix.sessionDirectoryHierarchy"
                            legacyHierarchyPreferenceKey="cowboy.sessionDirectoryHierarchy"
                                    entries={directoryChoices}
                                    value={directory}
                                    onChange={(next): void => { setDirectory(next); choice.reset(); setPresetOverride(undefined); }}
                                /></ServiceGate>
                                {directory && (
                                    <Stack direction="row" alignItems="center" flexWrap="wrap" data-create-defaults-summary sx={{ gap: desktop ? uiSize(4) : 1, mt: desktop ? 0 : "4px !important" }}>
                                        <Typography variant="caption" color="text.secondary" sx={{ mr: "auto" }}>
                                            {defaultsSummary}
                                        </Typography>
                                        {saveableDefaults && (desktop ? (
                                            <Action variant="ghost" disabled={creating} onClick={(): void => setSessionFolderDefaults(directory, saveableDefaults)}
                                                sx={{ maxWidth: "100%", minWidth: 0, "& > span": { minWidth: 0, overflow: "hidden", textOverflow: "ellipsis" } }}>
                                                Save as {directoryName} defaults
                                            </Action>
                                        ) : (
                                            <Button size="small" disabled={creating} onClick={(): void => setSessionFolderDefaults(directory, saveableDefaults)}>
                                                Save as {directoryName} defaults
                                            </Button>
                                        ))}
                                    </Stack>
                                )}
                                <WorkspacePicker
                                    cockpit={desktop}
                                    label="Project"
                                    entries={placement.projects}
                                    value={placement.project?.value ?? ""}
                                    defaultValue={placement.defaultProjectValue}
                                    configuredDefault={placement.configuredDefaultProject}
                                    // A directory-supplied project is not this device's default.
                                    onDefaultChange={projectFromDirectory ? undefined : placement.setDefaultProject}
                                    onChange={(value): void => {
                                        placement.selectProject(value);
                                        setWorkItemId("");
                                    }}
                                />
                                {selectedWorkspace && selectedWorkspace.active_work_items.length > 0 ? (
                                    <CockpitTextField
                                        cockpit={desktop}
                                        select
                                        label="Durable work item"
                                        slotProps={{ select: { displayEmpty: true }, inputLabel: { shrink: true } }}
                                        value={workItemId}
                                        onChange={(e): void => setWorkItemId(e.target.value)}
                                        helperText="Optional · resumes durable context in the selected Provider runtime"
                                    >
                                        <MenuItem value="">New task</MenuItem>
                                        {selectedWorkspace.active_work_items.map((item) => (
                                            <MenuItem key={item.id} value={item.id}>
                                                {item.title}{item.blocked ? " · blocked" : ""}
                                            </MenuItem>
                                        ))}
                                    </CockpitTextField>
                                ) : null}
                            </Stack>
                            </CreateFormPane>
                            <CreateFormPane desktop={desktop} pane="provider" label={choice.legacy ? "Provider & Preset" : "Agent"} section={choice.legacy ? "Runtime / Provider & Preset" : "Agent"}>
                            <Stack spacing={desktop ? uiSize(12) : 1.5} sx={{ minWidth: 0 }}>
                                <AgentFields choice={choice} placement={placement} disabled={creating} unavailable={Boolean(placement.project && !placement.loading && !placement.ready)}>
                                <AiInstallationPicker
                                    cockpit={desktop}
                                    installations={placement.installations}
                                    value={placement.installation?.value ?? ""}
                                    onChange={(value): void => {
                                        placement.selectInstallation(value);
                                        if (placement.installations.find((i) => i.value === value)?.provider !== provider) setPresetOverride(undefined);
                                    }}
                                    helperText={placement.loading ? "Checking available AI installations…" : placement.installation
                                        ? `${placement.separate ? "Remote" : "Local"} · AI on ${placement.installation.machine.display_name} · Files and commands on ${machines.find((m) => m.id === machineId)?.display_name ?? machineId}`
                                        : fullInstallation
                                        ? `${fullInstallation.machine.display_name} is full (${installationCapacity(fullInstallation)}). Choose another AI installation.`
                                        : placement.installations.length ? "Choose an available AI installation; the preferred Machine is unavailable."
                                        : "No ready AI installation can use this project. Check Machines in Settings."}
                                />
                                <SessionSubscription cockpit={desktop} state={subscription} disabled={creating} desktop={desktop} helperText={subscription.hinted ? `Same as “${sessionHints?.session.title ?? "latest session"}”` : undefined} />
                                <SessionPresetPicker cockpit={desktop} provider={provider} presets={availablePresets} value={selectedPreset} onChange={setPresetOverride} helperText={effectivePresetOverride === undefined && inheritedPreset && directoryDefaults.sources.preset ? `Inherited from ${sessionFolderById(sessionDirectories, directoryDefaults.sources.preset)?.name ?? "directory"}` : "Applied before the first prompt"} />
                                </AgentFields>
                                <AccessField state={accessMode} disabled={creating} />
                                <ServiceGate fn="create.context" block><SessionContextPicker cockpit={desktop} value={contextSources} onChange={setContextSources} disabled={creating} /></ServiceGate>
                                <Typography variant="caption" color="text.secondary">
                                    Git projects open in a session worktree. Other directories are shared in place.
                                </Typography>
                            </Stack>
                            </CreateFormPane>
                        </CreateSessionGrid>
                    )}
                    </Stack>
                    {variant === "folder" && <>
                        {!editingFolderDefault && folderPresetMismatch && <Alert severity="warning" action={<Button onClick={(): void => { setFolderDefaultsExpanded(true); setFolderDefaultField("preset"); }}>Choose preset</Button>}>The preset belongs to another agent. Choose a compatible preset or use the agent default.</Alert>}
                        <CreateFormPane desktop={desktop} pane="defaults" label="Folder defaults">
                        <ServiceGate fn="folder.defaults" block>
                        <FolderCreationDefaults
                            cockpit={desktop}
                            name={folderName}
                            parent={directory || null}
                            defaults={folderDefaults}
                            onChange={setFolderDefaults}
                            field={folderDefaultField}
                            onFieldChange={setFolderDefaultField}
                            expanded={folderDefaultsExpanded}
                            onExpandedChange={setFolderDefaultsExpanded}
                            tree={sessionDirectories}
                            machines={machines}
                            catalog={folderCatalog}
                            error={folderCatalogError}
                        />
                        </ServiceGate>
                        </CreateFormPane>
                    </>}
                </Stack>
            </Stack>
    );
    const canCreate = !creating && (editingFolderDefault || (variant === "browser" ? browser.ready && (!folderName.trim() || folderName.trim().length <= 80) :
        variant === "folder" ? normalizeSessionFolderName(folderName) !== null && !folderPresetMismatch
            : Boolean(pendingKey()) || (choice.legacy ? subscription.allowed && presetAvailable : Boolean(choice.selection)) && placement.ready && providerAvailable(provider) && Boolean(provider && machineId && cwd)));
    const createLabel = editingFolderDefault ? "Back to folder" : variant === "folder" ? "Create folder" : variant === "browser" ? "Create browser" : pendingKey() ? "Check creation" : choice.legacy ? "Create session" : "Start";
    const dialogTitle = editingFolderDefault ? FOLDER_DEFAULT_FIELDS[folderDefaultField!] : folderOnly ? "New folder" : "Create";
    // The cover sheet is the touch presentation. A Desktop window below the
    // lg breakpoint is still Desktop: it keeps the dialog whose Esc, Mod+Enter
    // and leader layers the keyboard contract relies on.
    const discardSheet = (
        <ConfirmSheet
            open={confirmDiscard}
            onClose={(): void => setConfirmDiscard(false)}
            title={variant === "folder" ? "Discard this folder?" : "Discard this session?"}
            confirm={{ label: "Discard", cancelLabel: "Keep editing", color: "error", onConfirm: discardAndClose }}
        >
            <Typography variant="body2" color="text.secondary">Your changes will be lost.</Typography>
        </ConfirmSheet>
    );
    if (desktop) {
        return (
            <>
                <CreateSessionDesktopForm
                    open={open}
                    onClose={creating ? (): void => {} : closeLevel}
                    title={dialogTitle}
                    paperRef={createPaperRef}
                    threeTabs={!folderOnly && (browser.available || heldReason("page.browsers") !== undefined) && !editingFolderDefault}
                    wide={variant === "session" && !editingFolderDefault}
                    editingFolderDefault={editingFolderDefault}
                    creating={creating}
                    canCreate={canCreate}
                    createLabel={createLabel}
                    onCreate={create}
                >
                    {form}
                </CreateSessionDesktopForm>
                {discardSheet}
            </>
        );
    }
    if (navbarAtBottom && !desktop) {
        return (
            <>
            <DetentSheet
                open={open}
                onClose={creating ? (): void => {} : closeLevel}
                cover
                frosted
                ariaLabel={dialogTitle}
                keyboardOpen={keyboardOpen}
                surfaceColor={theme.palette.background.default}
                footer={
                    <Box data-new-session-footer-actions sx={{ width: "100%" }}>
                        <MobileDecisionActions
                            shelf
                            flat
                            onCancel={creating ? (): void => {} : requestClose}
                            cancelDisabled={creating}
                            confirmLabel={creating ? "Creating…" : createLabel}
                            onConfirm={create}
                            confirmDisabled={!canCreate}
                            confirmBusy={creating}
                            keyboardOpen={keyboardOpen}
                            preserveFocus
                        />
                    </Box>
                }
                header={
                    <Box sx={{ pl: 2, pr: 2, pb: 1 }}>
                        <Typography variant="subtitle1" sx={{ fontWeight: 700 }}>
                            {dialogTitle}
                        </Typography>
                    </Box>
                }
            >
                <Box sx={{ px: 2 }}>
                    {form}
                </Box>
            </DetentSheet>
            {discardSheet}
            </>
        );
    }
    return (
        <>
        <Sheet
            open={open}
            onClose={creating ? (): void => {} : closeLevel}
            title={dialogTitle}
            wide={desktop}
            desktopPaperRef={createPaperRef}
            desktopDialogWidth={desktop && variant === "session" && !editingFolderDefault ? 860 : undefined}
            actions={
                <>
                    <Button onClick={requestClose} color="inherit" disabled={creating}>
                        Cancel
                        {!editingFolderDefault && <Kbd keys="Esc" availability={focusZone === "text" ? "inactive" : "available"} />}
                    </Button>
                    <Button
                        onClick={create}
                        onKeyDown={(e): void => {
                            if (
                                desktop &&
                                (e.key === "Enter" || e.code === "Enter" || e.code === "NumpadEnter")
                            ) {
                                e.preventDefault();
                            }
                        }}
                        variant="contained"
                        disabled={!canCreate}
                    >
                        {creating ? "Creating…" : createLabel}
                        <Kbd keys={`${MOD_LABEL}${ENTER_LABEL}`} />
                    </Button>
                </>
            }
        >
            {form}
        </Sheet>
        {discardSheet}
        </>
    );
}
