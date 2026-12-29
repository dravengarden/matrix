import { expect, test } from "bun:test";
import { array, record } from "../crates/service/contract.generated.ts";
import { catalog } from "./providerMarks.ts";

const drawn = (choice: unknown, sessions: string[] = []) =>
  new Map(catalog(choice, sessions.map((provider) => ({ provider }))).filter(record).map((row) => [row["provider_id"], row]));

test("every provider of an account or a session has a mark without the quota display", () => {
  const choice = {
    accounts: [
      { machine: "m-one", provider: "codex", scope: "one" },
      { machine: "m-one", provider: "antigravity", scope: "two" },
    ],
    projects: [],
  };
  const rows = drawn(choice, ["claude-code", "codex", "not-known"]);
  expect([...rows.keys()].sort()).toEqual(["antigravity", "claude-code", "codex"]);
  for (const row of rows.values()) {
    const manifest = record(row["manifest"]) ? row["manifest"] : {};
    const ui = record(manifest["ui"]) ? manifest["ui"] : {};
    const icon = array(ui["assets"])
      ? ui["assets"].filter(record).find((asset) => asset["role"] === "icon")
      : undefined;
    expect(icon?.["content"]).toMatchObject({ kind: "vector_path" });
    // The page drops an entry without these digests, and then draws nothing.
    expect(manifest["compatibility"]).toMatchObject({
      ui_component_fingerprint: expect.stringMatching(/^sha256:[0-9a-f]{64}$/),
      auth_contract_fingerprint: expect.stringMatching(/^sha256:[0-9a-f]{64}$/),
    });
    // Nothing can be installed or signed in from an entry which only draws.
    expect(row["supported_platforms"]).toEqual([]);
    expect(manifest["authentication"]).toMatchObject({ required: false, methods: [] });
  }
  expect(drawn(undefined).size).toBe(0);
});

test("the display the service sends itself stays the only one of its provider", () => {
  const rows = catalog({
    settings_quota: true,
    compact: true,
    context_display: { version: "9.9.9" },
    accounts: [{ machine: "m-one", provider: "codex", scope: "one" }],
  }).filter(record);
  expect(rows.map((row) => row["provider_version"])).toEqual(["9.9.9"]);
});

test("a session pinned to another release has an entry of exactly that release", () => {
  const digest = "sha256:" + "a".repeat(64);
  const pinned = { provider: "codex", version: "1.2.3", digest };
  const rows = catalog({}, [pinned, pinned, { provider: "codex" }]).filter(record);
  expect(rows).toHaveLength(2);
  expect(rows[1]).toMatchObject({
    provider_id: "codex",
    provider_version: "1.2.3",
    artifact_digest: digest,
    manifest: { version: "1.2.3", display: { name: "Codex" } },
  });
});
