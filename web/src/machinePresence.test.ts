import { test } from "bun:test";
import { assertEquals } from "../../tools/test-assert.ts";
import { machineAway, machinePresencePresentation } from "./machinePresence.ts";

test("machine reconnect grace is distinct from true offline presence", () => {
  assertEquals(machinePresencePresentation("online"), {
    indicator: "running",
    label: "online",
  });
  assertEquals(machinePresencePresentation("reconnecting"), {
    indicator: "starting",
    label: "Reconnecting",
  });
  assertEquals(machinePresencePresentation("offline"), {
    indicator: "exited",
    label: "offline",
  });
});

test("only the laptop sleeps; any other Machine that is away is offline", () => {
  assertEquals(machineAway({ id: "portable" }), "Asleep");
  assertEquals(machineAway({ id: "hawk-next-01" }), "Offline");
  assertEquals(machinePresencePresentation("offline", "portable").label, "asleep");
  assertEquals(machinePresencePresentation("online", "portable").label, "online");
});
