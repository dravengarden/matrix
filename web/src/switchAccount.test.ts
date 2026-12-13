import { test } from "bun:test";
import { assertEquals } from "../../tools/test-assert";
import { switchAccount } from "./useSessionSubscription";

const provider = "antigravity";
const ids = ["disabled", "unadmitted", "blocked", "work", "home"];
const data = {
  registry: {
    accounts: ids.map((id) => ({ id, label: id, provider_id: provider, enabled: id !== "disabled" })),
    defaults: {},
  },
  session_admission: "enabled",
  session_providers: [provider],
  named_only_providers: [provider],
  account_controls: {
    loaded: true,
    accounts: ids.map((id) => ({
      account_id: id,
      provider_id: provider,
      admitted: id !== "unadmitted",
      state: id === "blocked" ? "blocked" : "ok",
      revision: 1,
      fences: [],
      stop_confirmed: false,
      uncertain_effects: [],
    })),
  },
};
const observations = ids.map((account_id) => ({ account_id, provider_id: provider, signed_in: true }));
const session = (provider_account_id: string, created_at_ms: number) => ({
  provider, provider_account_id, created_at_ms,
});

test("Replace leaves the subscription empty without a confirmed usable account", () => {
  const preference = { sessions: [session("home", 10)], saved: "work" };
  assertEquals(switchAccount(undefined, provider, observations, preference), "");
  assertEquals(switchAccount(data, provider, observations.slice(0, 3), preference), "");
  assertEquals(switchAccount({ ...data, session_admission: "disabled" }, provider, observations, preference), "");
});

test("Replace selects the only usable account despite an unavailable saved account", () => {
  const logins = observations.map((item) =>
    item.account_id === "work" ? { ...item, signed_in: false, reason: "native_login_required" } : item,
  );
  assertEquals(switchAccount(data, provider, logins, { sessions: [], saved: "work" }), "home");
});

test("Replace prefers the newest usable account on this Provider, then picker order", () => {
  const sessions = [
    session("work", 1),
    session("home", 3),
    session("work", 2),
    session("blocked", 4),
    { ...session("work", 5), provider: "claude-code" },
    { ...session("work", 6), trashed_at_ms: 7 },
  ];
  assertEquals(switchAccount(data, provider, observations, { sessions, saved: "" }), "home");
  assertEquals(switchAccount(data, provider, observations, { sessions, saved: "work" }), "work");
  assertEquals(switchAccount(data, provider, observations, { sessions: [], saved: "" }), "work");
});

test("Replace skips unsigned accounts when Claude Code has retired its service default", () => {
  const claude = "claude-code";
  const inventory = {
    registry: {
      accounts: ["work", "home"].map((id) => ({ id, label: id, provider_id: claude, enabled: true })),
      defaults: { [claude]: "work" },
    },
    retired_default_providers: [claude],
    session_admission: "enabled",
    session_providers: [claude],
  };
  const logins = [{ account_id: "home", provider_id: claude, signed_in: true }];
  assertEquals(switchAccount(inventory, claude, logins, { sessions: [], saved: "" }), "home");
});
