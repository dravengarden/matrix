import { useEffect, useRef, useState } from "react";
import { fetchUpgradeOverview, type UpgradeOverview, type UpgradeRead } from "../api/upgradesApi";
import { conn } from "../clientConnection";
import { useClientUpdateSettings } from "../clientUpdatePreferences";
import {
  type UpgradeFilters,
  type UpgradesTab,
  type WebBundleStatus,
  machineOptions,
} from "./upgradesModel";
import { useUpgradeHandoff } from "./useUpgradeHandoff";

type DashboardRead = UpgradeRead | { status: "loading" };

/** Observe the existing client update authority and the browser's local SW
 * registration. Never bring up another update engine, fetch a bundle or
 * request activation from this dashboard. */
function useWebBundleStatus(): WebBundleStatus {
  const banner = conn.useConnectionBanner();
  const settings = useClientUpdateSettings();
  const [worker, setWorker] = useState<WebBundleStatus["worker"]>("checking");
  useEffect(() => {
    let stopped = false;
    let cleanup = () => {};
    let workers: ServiceWorkerContainer | undefined;
    try {
      workers = globalThis.navigator?.serviceWorker;
    } catch {
      setWorker("unknown");
      return;
    }
    if (!workers) {
      setWorker("unsupported");
      return;
    }
    function observe(registration: ServiceWorkerRegistration | undefined) {
      if (stopped) return;
      cleanup();
      const installing = registration?.installing;
      const read = () => {
        if (stopped) return;
        setWorker(
          registration?.waiting
            ? "waiting"
            : registration?.installing
              ? "installing"
              : workers?.controller
                ? "active"
                : "uncontrolled",
        );
      };
      const changed = () => observe(registration);
      registration?.addEventListener("updatefound", changed);
      installing?.addEventListener("statechange", read);
      read();
      cleanup = () => {
        registration?.removeEventListener("updatefound", changed);
        installing?.removeEventListener("statechange", read);
      };
    }
    const readRegistration = () => {
      void workers?.getRegistration().then(observe, () => {
        if (!stopped) setWorker("unknown");
      });
    };
    workers.addEventListener("controllerchange", readRegistration);
    readRegistration();
    return () => {
      stopped = true;
      workers.removeEventListener("controllerchange", readRegistration);
      cleanup();
    };
  }, []);
  const loadedVersion = conn.version();
  return {
    worker,
    ...(loadedVersion ? { loadedVersion } : {}),
    ...(banner?.kind === "update" && banner.version ? { availableVersion: banner.version } : {}),
    reloadMode: settings.mode,
    countdownSecs: settings.countdownSecs,
  };
}

/** The full evidence read is shared across tabs and local filters. Aborting at
 * unmount and on superseding Refresh prevents stale/denied data from
 * reappearing. Keep the last successful snapshot during a refresh or a view capacity refusal. */
export function useUpgradesDashboard(initialTab: UpgradesTab = "fleet") {
  const [tab, setTab] = useState(initialTab);
  const [filters, setFilters] = useState<UpgradeFilters>({ machineId: null, status: "all" });
  const [read, setRead] = useState<DashboardRead>({ status: "loading" });
  const [report, setReport] = useState<UpgradeOverview | null>(null);
  const request = useRef<AbortController | null>(null);

  function load(refresh: boolean) {
    request.current?.abort();
    const controller = new AbortController();
    request.current = controller;
    setRead({ status: "loading" });
    void fetchUpgradeOverview(refresh, controller.signal).then((result) => {
      if (controller.signal.aborted) return;
      if (result.status === "ready") {
        setReport(result.data);
        const ids = new Set(machineOptions(result.data).map((option) => option.id));
        setFilters((current) =>
          current.machineId !== null && !ids.has(current.machineId)
            ? { ...current, machineId: null }
            : current,
        );
      } else if (result.status !== "busy") {
        // A fresh denial/unavailable/error is not authority to show evidence.
        setReport(null);
      }
      setRead(result);
    });
  }
  useEffect(() => {
    load(false);
    return () => request.current?.abort();
  }, []);

  const handoff = useUpgradeHandoff();
  const webBundle = useWebBundleStatus();
  return {
    tab,
    setTab,
    filters,
    read,
    report,
    handoff,
    webBundle,
    refresh: () => load(true),
    selectMachine: (machineId: string | null) =>
      setFilters((current) => ({ ...current, machineId })),
    selectStatus: (status: UpgradeFilters["status"]) =>
      setFilters((current) => ({ ...current, status })),
    inspectMachine(machineId: string, destination: "plugins" | "runtime") {
      setFilters((current) => ({ ...current, machineId }));
      setTab(destination);
    },
  };
}
