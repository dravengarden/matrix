import { flushSync } from "react-dom";
import type { SessionMeta } from "../protocol";
import { flushNotify } from "../store/state";

// Run separately from timings with tools/desktop-perf-react-hook.ts installed.
// Prime the Fiber walk, then bracket synchronous pushes so clocks, active
// tokens and unrelated timers cannot enter the count window.
export function checkBackgroundStatus(sessions: SessionMeta[], publish: (message: unknown) => void) {
  const hook = (globalThis as typeof globalThis & {
    __reactCounts: {
      start(): void;
      stop(): { renders: Record<string, number> };
    };
  }).__reactCounts;
  const push = (running: boolean, usage: boolean) =>
    flushSync(() => {
      publish({
        type: "sessions",
        sessions: running
          ? sessions.map((session, i) => {
              if (i === 7) return { ...session, status: "running" };
              if (usage && i === 0) return { ...session, context_used: (session.context_used ?? 0) + 1 };
              return session;
            })
          : sessions,
      });
      flushNotify();
    });
  const measure = (usage: boolean) => {
    hook.start();
    push(true, usage);
    push(false, usage);
    hook.start();
    const pushes = 8;
    for (let i = 0; i < pushes; i++) push(i % 2 === 0, usage);
    const { renders } = hook.stop();
    const counts = {
      pushes,
      usage,
      app: renders.App ?? 0,
      composer: renders.BoundDesktopComposer ?? 0,
      transcript: renders.Transcript ?? 0,
      rows: renders.SessionRowContent ?? 0,
      rowTitles: renders.DesktopSessionRowTitle ?? 0,
      statusGlyphs: renders.DesktopRowStatusGlyph ?? 0,
    };
    if (
      counts.app ||
      counts.composer ||
      counts.transcript ||
      counts.rows ||
      counts.rowTitles ||
      counts.statusGlyphs !== pushes
    ) {
      throw new Error(`Unexpected background status renders ${JSON.stringify(counts)}`);
    }
    return counts;
  };
  return [measure(false), measure(true)];
}
