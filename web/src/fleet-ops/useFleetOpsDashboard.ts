// Layer 2 controller hook for the strictly read-only Fleet CI/CD Ops dashboard.
// Fetches GET /api/ci/fleet/state ONLY when mounted or explicitly refreshed.
// Zero background polling, zero boot-time network requests, zero mutations.
import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { useServices } from "../services";
import {
  fetchFleetState,
  type ChangeState,
  type FleetStateRead,
  type FleetStateSnapshot,
  type FleetTruncation,
  type RiskTier,
} from "./fleetOpsApi";
import {
  fleetRepos,
  projectChangesView,
  projectFleetOpsTabCounts,
  projectFleetView,
  projectIncidentsView,
  projectReleasesView,
  projectTrainView,
  projectWorkersView,
  type FleetOpsFilter,
  type FleetOpsTab,
} from "./fleetOpsModel";

export type FleetOpsDashboardRead = FleetStateRead | { status: "loading" };

export interface CliCopyState {
  command: string;
  copied: boolean;
}

export interface FleetOpsClipboardActions {
  copy: (command: string) => void;
  feedback: CliCopyState | null;
}

const EMPTY_TRUNCATION: FleetTruncation = { truncated: false, sections: [], limit: 500 };

export function useFleetOpsDashboard(initialTab: FleetOpsTab = "changes") {
  const { clipboard } = useServices();
  const [tab, setTab] = useState<FleetOpsTab>(initialTab);
  const [repo, setRepo] = useState<string | null>(null);
  const [search, setSearch] = useState("");
  const [changeState, setChangeState] = useState<ChangeState | "all">("all");
  const [riskTier, setRiskTier] = useState<RiskTier | "all">("all");
  const [selectedChangeId, setSelectedChangeId] = useState<string | null>(null);
  const [read, setRead] = useState<FleetOpsDashboardRead>({ status: "loading" });
  const [snapshot, setSnapshot] = useState<FleetStateSnapshot | null>(null);
  const [truncation, setTruncation] = useState<FleetTruncation>(EMPTY_TRUNCATION);
  const [fetchedAtMs, setFetchedAtMs] = useState<number | null>(null);
  const [knownRepos, setKnownRepos] = useState<string[]>([]);
  const [copyFeedback, setCopyFeedback] = useState<CliCopyState | null>(null);

  const activeRequest = useRef<AbortController | null>(null);
  const copyGeneration = useRef(0);

  const load = useCallback((targetRepo: string | null) => {
    activeRequest.current?.abort();
    const controller = new AbortController();
    activeRequest.current = controller;
    setRead({ status: "loading" });
    void fetchFleetState({ repo: targetRepo, signal: controller.signal }).then(
      (result) => {
        if (controller.signal.aborted) return;
        if (result.status === "ready") {
          setSnapshot(result.data);
          setTruncation(result.truncation);
          setFetchedAtMs(result.fetchedAtMs);
          const discovered = fleetRepos(result.data);
          setKnownRepos((previous) => {
            const merged = new Set([...previous, ...discovered]);
            if (targetRepo) merged.add(targetRepo);
            return [...merged].sort((a, b) => a.localeCompare(b));
          });
        } else {
          setSnapshot(null);
          setTruncation(EMPTY_TRUNCATION);
          setFetchedAtMs(null);
        }
        setRead(result);
      },
      (error: unknown) => {
        if (controller.signal.aborted) return;
        if (error instanceof Error && error.name === "AbortError") return;
        setSnapshot(null);
        setTruncation(EMPTY_TRUNCATION);
        setFetchedAtMs(null);
        setRead({
          status: "error",
          message: "Could not read fleet CI/CD state. Try Refresh.",
        });
      },
    );
  }, []);

  useEffect(() => {
    load(repo);
    return () => {
      activeRequest.current?.abort();
    };
  }, [load, repo]);

  const copyCommand = useCallback(
    (command: string) => {
      const generation = ++copyGeneration.current;
      clipboard.copyText(command).then(
        (copied) => {
          if (generation === copyGeneration.current) {
            setCopyFeedback({ command, copied });
          }
        },
        () => {
          if (generation === copyGeneration.current) {
            setCopyFeedback({ command, copied: false });
          }
        },
      );
    },
    [clipboard],
  );

  const cliClipboard = useMemo<FleetOpsClipboardActions>(
    () => ({ copy: copyCommand, feedback: copyFeedback }),
    [copyCommand, copyFeedback],
  );

  const filter = useMemo<FleetOpsFilter>(
    () => ({ repo, search, changeState, riskTier }),
    [repo, search, changeState, riskTier],
  );

  const projections = useMemo(() => {
    if (!snapshot) return null;
    return {
      tabCounts: projectFleetOpsTabCounts(snapshot, filter),
      changes: projectChangesView(snapshot, filter),
      train: projectTrainView(snapshot, filter),
      workers: projectWorkersView(snapshot, filter),
      releases: projectReleasesView(snapshot, filter),
      fleet: projectFleetView(snapshot, filter),
      incidents: projectIncidentsView(snapshot, filter),
    };
  }, [snapshot, filter]);

  const toggleChangeDetail = useCallback((changeId: string) => {
    setSelectedChangeId((current) => (current === changeId ? null : changeId));
  }, []);

  return {
    tab,
    setTab,
    repo,
    setRepo,
    knownRepos,
    search,
    setSearch,
    changeState,
    setChangeState,
    riskTier,
    setRiskTier,
    selectedChangeId,
    toggleChangeDetail,
    read,
    snapshot,
    truncation,
    fetchedAtMs,
    projections,
    cliClipboard,
    refresh: () => load(repo),
  };
}

export type FleetOpsController = ReturnType<typeof useFleetOpsDashboard>;
