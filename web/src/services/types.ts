import type { PerformanceMonitor } from "./performanceMonitor";

/** Wall-clock reads for relative ages and timestamps shown in Views. */
export interface Clock {
  /** Milliseconds since the epoch, like `Date.now()`. */
  now(): number;
}

/** Plain-text clipboard write port for containers and controller hooks. */
export interface ClipboardService {
  copyText(text: string): Promise<boolean>;
}

/** Semantic haptic feedback port (intent-based, never raw durations). */
export interface HapticsService {
  navigation(): void;
  magnetic(): void;
  confirmation(): void;
  important(): void;
  notify(type: "success" | "warning" | "error"): void;
}

/** Transient user-facing status/toast notifications. */
export interface NotificationService {
  notify(message: string): void;
}

/**
 * Pure object ports containers and controller hooks read through `useServices()`.
 * Never put React hooks inside Services — expose plain functions and promises
 * so story scenes and unit tests can inject fakes cleanly with
 * `ServicesProvider`.
 */
export interface Services {
  clock: Clock;
  clipboard: ClipboardService;
  haptics: HapticsService;
  notifications: NotificationService;
  performanceMonitor: PerformanceMonitor;
}
