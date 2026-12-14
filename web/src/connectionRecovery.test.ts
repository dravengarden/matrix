import { test } from "bun:test";
import { assertEquals } from "../../tools/test-assert.ts";
import {
  checkReconnectAdmission,
  classifySocketClose,
  ForegroundProbe,
  isAppleTouchWebView,
  nextGoingAwayCloseStreak,
  reconnectDelayAfterClose,
  shouldReconnectOnForeground,
  shouldStartImmediateReconnect,
} from "./connectionRecovery.ts";

test("an admitted socket retries without waiting on unavailable HTTP probes", async () => {
  const calls: string[] = [];
  const hung = new Promise<never>(() => {});
  const decision = await checkReconnectAdmission(true, {
    dataset: () => {
      calls.push("dataset");
      return hung;
    },
    auth: () => {
      calls.push("auth");
      return hung;
    },
    isDatasetChanged: () => false,
  });
  assertEquals(decision, "retry");
  assertEquals(calls, []);
});

test("failed admission checks HTTP concurrently and preserves authentication loss", async () => {
  let finishDataset!: () => void;
  let finishAuth!: (result: "logout") => void;
  const calls: string[] = [];
  const decision = checkReconnectAdmission(false, {
    dataset: () => {
      calls.push("dataset");
      return new Promise<void>((resolve) => {
        finishDataset = resolve;
      });
    },
    auth: () => {
      calls.push("auth");
      return new Promise<"logout">((resolve) => {
        finishAuth = resolve;
      });
    },
    isDatasetChanged: () => false,
  });
  assertEquals(calls, ["dataset", "auth"]);
  finishAuth("logout");
  finishDataset();
  assertEquals(await decision, "logout");
});

test("failed admission fences a changed dataset even with a valid cookie", async () => {
  const changed = new Error("dataset replaced");
  assertEquals(
    await checkReconnectAdmission(false, {
      dataset: () => Promise.reject(changed),
      auth: () => Promise.resolve("reconnect"),
      isDatasetChanged: (error) => error === changed,
    }),
    "dataset_changed",
  );
});

test("temporary HTTP failures keep the session and retry failed admission", async () => {
  for (
    const auth of [
      () => Promise.resolve("keep" as const),
      () => Promise.reject(new Error("offline")),
    ]
  ) {
    assertEquals(
      await checkReconnectAdmission(false, {
        dataset: () => Promise.reject(new Error("offline")),
        auth,
        isDatasetChanged: () => false,
      }),
      "retry",
    );
  }
});

test("foreground recovery preserves an in-flight replacement", () => {
  assertEquals(shouldReconnectOnForeground(undefined, 0, 30_000), true);
  assertEquals(shouldReconnectOnForeground(0, 0, 30_000), false);
  assertEquals(shouldReconnectOnForeground(2, 0, 30_000), true);
  assertEquals(shouldReconnectOnForeground(3, 0, 30_000), true);
  assertEquals(shouldStartImmediateReconnect(0), false);
  assertEquals(shouldStartImmediateReconnect(1), true);
});

test("foreground recovery preserves a fresh open socket", () => {
  assertEquals(shouldReconnectOnForeground(1, 29_999, 30_000), false);
  assertEquals(shouldReconnectOnForeground(1, 30_001, 30_000), true);
});

test("Apple touch foreground recovery checks a ready socket and preserves bootstrap", () => {
  assertEquals(shouldReconnectOnForeground(1, 0, 30_000, true), true);
  assertEquals(shouldReconnectOnForeground(0, 0, 30_000, true), false);
  assertEquals(shouldReconnectOnForeground(1, 0, 30_000, true, false), false);
  assertEquals(shouldStartImmediateReconnect(1, false), false);
  // A live capacity queue keeps its socket; a dead queue must still recover.
  assertEquals(shouldStartImmediateReconnect(1, false, false, true), true);
  assertEquals(shouldStartImmediateReconnect(0, false, false, true), false);
  assertEquals(shouldStartImmediateReconnect(undefined, false, true), false);
  assertEquals(shouldReconnectOnForeground(undefined, 60_000, 30_000, true, false, true), false);
});

function probeHarness(): {
  probe: ForegroundProbe;
  expire: () => void;
  pending: () => number;
} {
  let id = 0;
  const callbacks = new Map<number, () => void>();
  const probe = new ForegroundProbe(4000, (callback, delay) => {
    assertEquals(delay, 4000);
    const timer = ++id;
    callbacks.set(timer, callback);
    return () => { callbacks.delete(timer); };
  });
  return {
    probe,
    expire: () => {
      const jobs = [...callbacks.values()];
      callbacks.clear();
      for (const job of jobs) job();
    },
    pending: () => callbacks.size,
  };
}

test("foreground probe coalesces repeated triggers and requires its own reply", () => {
  const { probe, expire, pending } = probeHarness();
  const sent: number[] = [];
  let retries = 0;
  const start = (): boolean => probe.start((nonce) => sent.push(nonce), () => retries++);
  assertEquals(start(), true);
  assertEquals(start(), false);
  assertEquals(sent.length, 1);
  assertEquals(probe.acknowledge(sent[0]! + 1), false);
  assertEquals(pending(), 1);
  assertEquals(probe.acknowledge(sent[0]!), true);
  expire();
  assertEquals(retries, 0);
  assertEquals(start(), true);
  assertEquals(probe.acknowledge(sent[0]!), false);
  expire();
  assertEquals(retries, 1);
  expire();
  assertEquals(retries, 1);
});

test("closing or hiding cancels a foreground probe; send failure recovers immediately", () => {
  const { probe, expire, pending } = probeHarness();
  let retries = 0;
  probe.start(() => {}, () => retries++);
  probe.cancel();
  expire();
  assertEquals(retries, 0);
  probe.start(() => { throw new Error("socket closed"); }, () => retries++);
  assertEquals(retries, 1);
  assertEquals(pending(), 0);
});

test("Apple touch WebView detection covers iPhone and desktop-UA iPad", () => {
  assertEquals(
    isAppleTouchWebView(
      "Mozilla/5.0 (iPhone; CPU iPhone OS 18_0 like Mac OS X)",
      "iPhone",
      5,
    ),
    true,
  );
  assertEquals(
    isAppleTouchWebView(
      "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7)",
      "MacIntel",
      5,
    ),
    true,
  );
  assertEquals(
    isAppleTouchWebView(
      "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7)",
      "MacIntel",
      0,
    ),
    false,
  );
  assertEquals(
    isAppleTouchWebView(
      "Mozilla/5.0 (Linux; Android 16)",
      "Linux armv8l",
      5,
    ),
    false,
  );
});

test("socket close codes map to pause, capacity wait, or admission", () => {
  assertEquals(classifySocketClose(4001, 30_000), { kind: "pause_for_auth" });
  assertEquals(classifySocketClose(4429, undefined), { kind: "wait_for_capacity", delayMs: 5_000 });
  assertEquals(classifySocketClose(4429, 250), { kind: "wait_for_capacity", delayMs: 1_000 });
  assertEquals(classifySocketClose(4429, 12_000), { kind: "wait_for_capacity", delayMs: 12_000 });
  for (const code of [1000, 1001, 1006, 1011, 4000]) {
    assertEquals(classifySocketClose(code, 12_000), { kind: "check_admission" });
  }
});

test("clean Going Away (1001) caps first reload backoff without defeating crash-loop backoff", () => {
  let streak = nextGoingAwayCloseStreak(0, { code: 1006, wasClean: false }, 15_000);
  assertEquals(streak, 0);
  streak = nextGoingAwayCloseStreak(streak, { code: 1001, wasClean: true }, 19_000);
  assertEquals(streak, 1);
  assertEquals(
    reconnectDelayAfterClose(14_919, {
      code: 1001,
      wasClean: true,
      admitted: true,
      online: true,
      consecutiveGoingAway: streak,
    }),
    2_000,
  );
  streak = nextGoingAwayCloseStreak(streak, { code: 1001, wasClean: true }, 5_000);
  assertEquals(streak, 2);
  assertEquals(
    reconnectDelayAfterClose(14_919, {
      code: 1001,
      wasClean: true,
      admitted: true,
      online: true,
      consecutiveGoingAway: streak,
    }),
    14_919,
  );
  streak = nextGoingAwayCloseStreak(streak, { code: 1001, wasClean: true }, 60_000);
  assertEquals(streak, 1);
  for (
    const options of [
      { code: 1001, wasClean: false, admitted: true, online: true, consecutiveGoingAway: 1 },
      { code: 1001, wasClean: true, admitted: false, online: true, consecutiveGoingAway: 1 },
      { code: 1001, wasClean: true, admitted: true, online: false, consecutiveGoingAway: 1 },
      { code: 1006, wasClean: true, admitted: true, online: true, consecutiveGoingAway: 1 },
    ]
  ) {
    assertEquals(reconnectDelayAfterClose(14_919, options), 14_919);
  }
});
