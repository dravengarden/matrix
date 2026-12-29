import { createContext, type ReactNode, useContext, useMemo } from "react";
import { copyText } from "../clipboard";
import {
  confirmationHaptic,
  importantHaptic,
  magneticHaptic,
  navigationHaptic,
  notifyHaptic,
} from "../haptic";
import { noopPerformanceMonitor } from "./performanceMonitor";
import type {
  ClipboardService,
  Clock,
  HapticsService,
  NotificationService,
  Services,
} from "./types";

export const systemClock: Clock = { now: () => Date.now() };

export const browserClipboard: ClipboardService = {
  copyText: (text: string): Promise<boolean> => copyText(text),
};

export const browserHaptics: HapticsService = {
  navigation: navigationHaptic,
  magnetic: magneticHaptic,
  confirmation: confirmationHaptic,
  important: importantHaptic,
  notify: notifyHaptic,
};

let notificationSink: ((message: string) => void) | null = null;

/**
 * Connects the default notification port to the active shell's notice host
 * without coupling `services/` to store or UI modules.
 */
export function registerNotificationSink(sink: ((message: string) => void) | null): void {
  notificationSink = sink;
}

export const defaultNotifications: NotificationService = {
  notify(message: string): void {
    notificationSink?.(message);
  },
};

/** The production services. The context defaults to them, so the product
 *  root needs no provider and its behaviour does not change. */
export const defaultServices: Services = {
  clock: systemClock,
  clipboard: browserClipboard,
  haptics: browserHaptics,
  notifications: defaultNotifications,
  performanceMonitor: noopPerformanceMonitor,
};

const noopHaptics: HapticsService = {
  navigation() {},
  magnetic() {},
  confirmation() {},
  important() {},
  notify() {},
};

/** Deterministic no-op services for unit tests and story scenes. */
export function createNoopServices(overrides: Partial<Services> = {}): Services {
  return {
    clock: overrides.clock ?? systemClock,
    clipboard: overrides.clipboard ?? { copyText: async () => true },
    haptics: overrides.haptics ?? noopHaptics,
    notifications: overrides.notifications ?? { notify() {} },
    performanceMonitor: overrides.performanceMonitor ?? noopPerformanceMonitor,
  };
}

const ServicesContext = createContext<Services>(defaultServices);

/**
 * Injects one or more services containers read with `useServices()`,
 * inheriting unspecified ports from the enclosing `ServicesProvider`.
 * @ux-role provider
 * @ux-usage Scenes and tests wrap containers in it with fakes; production
 * relies on `defaultServices`.
 * @ux-status experimental
 */
export function ServicesProvider({
  services,
  children,
}: {
  services: Partial<Services>;
  children: ReactNode;
}): React.JSX.Element {
  const parent = useContext(ServicesContext);
  const clock = services.clock ?? parent.clock;
  const clipboard = services.clipboard ?? parent.clipboard;
  const haptics = services.haptics ?? parent.haptics;
  const notifications = services.notifications ?? parent.notifications;
  const performanceMonitor = services.performanceMonitor ?? parent.performanceMonitor;
  const merged = useMemo<Services>(
    () => ({ clock, clipboard, haptics, notifications, performanceMonitor }),
    [clock, clipboard, haptics, notifications, performanceMonitor],
  );
  return <ServicesContext.Provider value={merged}>{children}</ServicesContext.Provider>;
}

/** The injected services (container hooks only; pure Views take props). */
export function useServices(): Services {
  return useContext(ServicesContext);
}
