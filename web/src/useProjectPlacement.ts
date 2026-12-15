import { useStore as usePreference } from "@cowboy/state-store";
import { defaultNewSessionProject, hintedNewSessionProject } from "./newSessionProject";
import { newSessionProjectPreference } from "./newSessionProjectPreference";
import { useEffect, useMemo, useState } from "react";
import { projectAgentPluginInventory } from "@cowboy/provider-ui";
import type { MachineSummary } from "./protocol";
import { productSyncPrincipal } from "./productSyncIdentity";
import { defaultNewSessionProvider } from "./newSessionProvider";
import type { FolderDefaults } from "./folderDefaults";
import type { FolderSessionHints } from "./folderSessionHints";
import {
  joinProviderInstallations,
  useProviderCatalog,
} from "./providerCatalog";
import {
  projectChoices,
  projectJson,
  type ProjectChoice,
  type ProjectPolicies,
} from "./projectPlacement";

interface Placement {
  runtime_machine_id: string;
  provider: string;
  mode: "local" | "remote";
}
interface Placements {
  machine_id: string;
  default_runtime_machine_id: string | null;
  placements: Placement[];
}

// The last answers on this page, per signed-in user: a reopened form shows
// them at once while the same reads revalidate them. Creation still rechecks
// the exact Machine on the server.
let lastPolicies: { owner: string; value: ProjectPolicies } | undefined;
const lastPlacements = new Map<string, Placements>();
const placementKey = (machineId: string): string =>
  JSON.stringify([productSyncPrincipal() ?? "", machineId]);
function cachedPolicies(): ProjectPolicies | undefined {
  const owner = productSyncPrincipal();
  return owner && lastPolicies?.owner === owner ? lastPolicies.value : undefined;
}
async function readPolicies(signal: AbortSignal): Promise<ProjectPolicies> {
  const owner = productSyncPrincipal();
  const value = await projectJson<ProjectPolicies>("/api/project-policies", {
    signal,
  });
  if (owner && owner === productSyncPrincipal()) lastPolicies = { owner, value };
  return value;
}
async function readPlacements(
  machineId: string,
  signal: AbortSignal,
): Promise<Placements> {
  const key = placementKey(machineId);
  const value = await projectJson<Placements>(
    `/api/project-placements?${new URLSearchParams({ machine_id: machineId })}`,
    { signal },
  );
  if (key === placementKey(machineId)) lastPlacements.set(key, value);
  return value;
}

/** Capture visibility for automatic selection as projects arrive in an open form. */
function useDefaultProjectVisibility(open: boolean, projects: readonly ProjectChoice[]) {
  const [snapshot, setSnapshot] = useState<{
    open: boolean;
    hidden: ReadonlyMap<string, boolean>;
  }>({ open: false, hidden: new Map() });
  const hidden = open && snapshot.open ? snapshot.hidden : undefined;
  if (open !== snapshot.open || (open && projects.some((project) => !hidden?.has(project.value)))) {
    const next = new Map(hidden);
    if (open) {
      for (const project of projects) {
        if (!next.has(project.value)) next.set(project.value, project.hidden);
      }
    }
    setSnapshot({ open, hidden: next });
    return next;
  }
  return hidden;
}

export function agentRuntime<T extends { provider: string; runtime_machine_id: string; value: string }>(
  installations: readonly T[], provider: string, machineId: string, chosen: string, fallback?: string | null,
) {
  const eligible = installations.filter((item) => item.provider === provider);
  return eligible.find((item) => item.value === chosen) ??
    eligible.find((item) => item.runtime_machine_id === machineId) ??
    eligible.find((item) => item.runtime_machine_id === fallback) ??
    eligible[0];
}

export function useProjectPlacement(
  open: boolean,
  machines: readonly MachineSummary[],
  defaults: FolderDefaults = {},
  hints?: FolderSessionHints,
  agentSelected = false,
  controllerPlacement = false,
) {
  const [policies, setPolicies] = useState<ProjectPolicies>();
  const [projectKey, setProjectKey] = useState("");
  const [installationKey, setInstallationKey] = useState("");
  const [availability, setAvailability] = useState<Placements>();
  const [error, setError] = useState("");
  const { catalog, error: catalogError } = useProviderCatalog(open);
  const projects = useMemo(
    () => policies ? projectChoices(machines, policies) : [],
    [machines, policies],
  );
  const preferredProject = usePreference(newSessionProjectPreference);
  const hintedProject = hintedNewSessionProject(projects, defaults, hints);
  const hiddenOnOpen = useDefaultProjectVisibility(open, projects);
  const defaultProject = hintedProject ??
    defaultNewSessionProject(projects, machines, preferredProject, defaults, hiddenOnOpen);
  const project = projectKey
    ? projects.find((p) => p.value === projectKey)
    : defaultProject;
  const machineId = project?.machineId ?? "";
  // Inventory changes revalidate readiness without resetting the user's project.
  const inventoryRevision = JSON.stringify(
    machines.map((m) => [m.id, m.connected, m.schedulable, m.plugins]),
  );
  useEffect(() => {
    if (!open) return;
    const controller = new AbortController();
    setError("");
    setPolicies(cachedPolicies());
    setAvailability(undefined);
    setProjectKey("");
    setInstallationKey("");
    void readPolicies(controller.signal)
      .then((value) => {
        if (!controller.signal.aborted) setPolicies(value);
      })
      .catch((error: unknown) => {
        if (!controller.signal.aborted) setError(String(error));
      });
    return (): void => controller.abort();
  }, [open]);
  useEffect(() => {
    if (!open || !machineId || !policies || controllerPlacement) return;
    const controller = new AbortController();
    // Keep the shown answer for this Machine while it revalidates, so an
    // inventory change does not blank the installation picker.
    setAvailability((current) =>
      current?.machine_id === machineId
        ? current
        : lastPlacements.get(placementKey(machineId))
    );
    setError("");
    void readPlacements(machineId, controller.signal)
      .then((value) => {
        if (!controller.signal.aborted) setAvailability(value);
      })
      .catch((error: unknown) => {
        if (!controller.signal.aborted) setError(String(error));
      });
    return (): void => controller.abort();
  }, [open, machineId, policies, inventoryRevision,controllerPlacement]);
  const installations = useMemo(() => {
    if (availability?.machine_id !== machineId) return [];
    return availability.placements.flatMap((placement) => {
      const machine = machines.find((m) =>
        m.id === placement.runtime_machine_id
      );
      if (!machine?.connected || machine.capacity.draining) return [];
      // Creating a session prepares its workspace; a full worker pool must not block it.
      const full = false;
      const inventory = projectAgentPluginInventory(machine.plugins);
      const row = joinProviderInstallations(catalog?.providers ?? [], inventory)
        .find((row) => row.providerId === placement.provider);
      if (!row?.installedEntry || !row.installed) return [];
      return [{
        value: JSON.stringify([machine.id, placement.provider]),
        label:
          `${row.installedEntry.manifest.display.name} · ${machine.display_name}`,
        machine,
        entry: row.installedEntry,
        installed: row.installed,
        full,
        ...placement,
      }];
    });
  }, [availability, machineId, machines, catalog]);
  function resolveInstallation(provider: string | null | undefined, agentSelected: boolean) {
    if (agentSelected && provider) {
      return {
        installation: agentRuntime(installations, provider, machineId, installationKey, availability?.default_runtime_machine_id),
        hintedInstallation: undefined,
      };
    }
    const eligibleInstallations = installations.filter((i) =>
      !provider || i.provider === provider
    );
    const preferredRuntime = defaults.runtime_machine ??
      availability?.default_runtime_machine_id;
    const preferredInstallations = eligibleInstallations.filter((i) =>
      i.runtime_machine_id === preferredRuntime &&
      !i.full
    );
    const defaultCandidates = preferredRuntime && (!agentSelected || preferredInstallations.length)
      ? preferredInstallations
      : eligibleInstallations.filter((i) => !i.full);
    const defaultProvider = defaultNewSessionProvider(
      defaultCandidates.map((i) => i.provider),
    );
    const explicitProvider = agentSelected || Object.hasOwn(defaults, "provider");
    const explicitRuntime = Object.hasOwn(defaults, "runtime_machine");
    const hintedInstallation = hints && !(explicitProvider && explicitRuntime)
      ? eligibleInstallations.find((i) =>
        !i.full &&
        i.runtime_machine_id ===
          (explicitRuntime ? preferredRuntime : hints.runtime_machine) &&
        i.provider ===
          (explicitProvider ? provider ?? defaultProvider : hints.provider)
      )
      : undefined;
    const installation = installationKey && !agentSelected
      ? installations.find((i) => i.value === installationKey)
      : hintedInstallation ??
        defaultCandidates.find((i) => i.provider === defaultProvider);
    return { installation, hintedInstallation };
  }
  const { installation, hintedInstallation } = resolveInstallation(defaults.provider, agentSelected);
  return {
    projects,
    project,
    defaultProjectValue: defaultProject?.value ?? "",
    /** Which current choices came from the directory's latest session. */
    hinted: {
      project: !projectKey && Boolean(hintedProject),
      installation: !installationKey && Boolean(hintedInstallation),
    },
    /** The user picked a project or installation instead of the default. */
    chosen: Boolean(projectKey || installationKey),
    installationChosen: Boolean(installationKey),
    configuredDefaultProject: preferredProject,
    setDefaultProject: (value: string): void =>
      newSessionProjectPreference.set(value),
    installations,
    agentInstallation: (provider: string) => resolveInstallation(provider, true).installation,
    machineName: (id: string) => machines.find((m) => m.id === id)?.display_name ?? id,
    installation,
    selectProject: (value: string): void => {
      setProjectKey(value);
      setInstallationKey("");
    },
    selectInstallation: setInstallationKey,
    machineId,
    runtimeMachineId: installation?.runtime_machine_id ?? "",
    separate: installation?.mode === "remote",
    ready: Boolean(
      project && installation && !installation.full &&
        availability?.machine_id === machineId && !error && !catalogError,
    ),
    loading: Boolean(
      open &&
        (!policies || (machineId && availability?.machine_id !== machineId)),
    ),
    error: error || catalogError,
  };
}
