import { matcher, textBody } from "./fixture/inspect.ts";
import { expect, test } from "bun:test";
import { array, record } from "../crates/service/contract.generated.ts";
import { catalog, hosts } from "./providerMarks.ts";

const drawn = (choice: unknown, sessions: string[] = []) =>
  new Map(catalog(choice, sessions.map((provider) => ({ provider }))).filter(record).map((row) => [textBody(row["provider_id"]), row]));

test("every provider of an account or a session has a mark", () => {
  const choice = {
    accounts: [
      { machine: "m-one", provider: "codex", scope: "one" },
      { machine: "m-one", provider: "antigravity", scope: "two" },
    ],
    projects: [],
  };
  const rows = drawn(choice, ["claude-code", "codex", "not-known"]);
  expect([...rows.keys()].sort((a,b)=>a.localeCompare(b))).toEqual(["antigravity", "claude-code", "codex"]);
  for (const row of rows.values()) {
    const manifest = record(row["manifest"]) ? row["manifest"] : {};
    const ui = record(manifest["ui"]) ? manifest["ui"] : {};
    const icon = array(ui["assets"])
      ? ui["assets"].filter(record).find((asset) => asset["role"] === "icon")
      : undefined;
    expect(icon?.["content"]).toMatchObject({ kind: "vector_path" });
    // The page drops an entry without these digests, and then draws nothing.
    expect(manifest["compatibility"]).toMatchObject({
      ui_component_fingerprint: matcher(expect.stringMatching(/^sha256:[0-9a-f]{64}$/)),
      auth_contract_fingerprint: matcher(expect.stringMatching(/^sha256:[0-9a-f]{64}$/)),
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

test("the display the service sends keeps the motion of a running turn", () => {
  const digest = "sha256:" + "b".repeat(64);
  const assets = ["icon", "loading"].map((role) => ({ role, id: "sent-" + role, media_type: "image/svg+xml", digest,
    accessible_label: role, content: { kind: "vector_path", view_box: "0 0 1 1", path: "M0 0" } }));
  const sent = { version: "9.9.9", schema: 2, assets };
  const moving = (choice: unknown, provider: string) => {
    const row = drawn(choice, [provider]).get(provider);
    const manifest = record(row?.["manifest"]) ? row["manifest"] : {};
    const ui = record(manifest["ui"]) ? manifest["ui"] : {};
    const host = record(manifest["host"]) ? manifest["host"] : {};
    return { version: manifest["version"], loading: record(ui["surfaces"]) ? ui["surfaces"]["loading"] : undefined,
      host: host["schema_version"], transcript: host["transcript"] };
  };
  const choice = { settings_quota: true, compact: true, context_display: sent, context_display_antigravity: sent };
  for (const provider of ["codex", "antigravity"]) {
    const own = moving({}, provider);
    const shown = moving(choice, provider);
    expect(own.loading).toMatchObject({ component: "activity" });
    expect(shown.version).toBe("9.9.9");
    // The same motion, with the picture from the service's own list.
    const text = JSON.stringify(own.loading).replace(provider + "-loading", "sent-loading");
    expect(shown.loading).toEqual(JSON.parse(text));
    expect([shown.host, shown.transcript]).toEqual([2, own.transcript]);
    expect(own.transcript).toBeDefined();
  }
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

test("the status bar can show the quota of an account, and of a session on another release", () => {
  const digest = "sha256:" + "a".repeat(64);
  const rows = hosts(
    { accounts: [{ machine: "m-one", provider: "codex", scope: "one" }] },
    [{ provider: "codex", version: "1.2.3", digest }],
  ).filter(record);
  // The page draws no quota for an entry without a shape or without this renderer.
  for (const row of rows)
    expect(row).toMatchObject({
      id: "codex",
      usage: { account: "openai", widget_shape: "percent", top_bar_windows: [300, 10080] },
      ui: { renderers: { "provider.usage": "provider-usage-v1" } },
    });
  expect(rows.map((row) => row["default_for_id"])).toEqual([true, false]);
  expect(rows[1]).toMatchObject({ plugin_version: "1.2.3", artifact_digest: digest });
  expect(hosts(undefined)).toEqual([]);
});

test("the isolated DeepSeek client needs its own account or session", () => {
  expect(drawn({accounts: []}).has("claude-deepseek")).toBe(false);
  const ids = drawn({accounts: [{provider:"claude-deepseek", machine:"work",scope:"paid"}]});
  expect(ids.has("claude-deepseek")).toBe(true);
  expect(ids.has("claude-code")).toBe(false);
});

test("Create can resolve the original presets on both catalogs and the actual account default", () => {
  for (const compact of [false,true]) {
    const rows = drawn({
      settings_quota:true, compact, context_display:{version:"1"}, context_display_antigravity:{version:"2"},
      session_options:true, accounts:[{provider:"codex"},{provider:"antigravity",models:[
        {value:"chosen",name:"Chosen",default:"low",efforts:[{value:"low",name:"Low"}]},
      ]}],
    });
    const presets = (id: string) => {
      const manifest = rows.get(id)?.["manifest"];
      const config = record(manifest) && manifest["configuration"];
      const list = record(config) && config["presets"];
      return array(list) ? list.filter(record) : [];
    };
    expect(presets("codex").filter(p => p["is_default"] === true)).toMatchObject([
      {name:"Astra 6.3 · Medium",values:{model:"gpt-6.3-astra",reasoning_effort:"medium"}},
    ]);
    expect(presets("antigravity").filter(p => p["is_default"] === true)).toMatchObject([
      {name:"Chosen · Low",values:{model:"chosen",thought_level:"low"}},
    ]);
  }
});

test("the service default of Antigravity marks the package's own preset", () => {
  const models = [{value:"gemini-4-neon",name:"Gemini Neon",default:"high",efforts:[{value:"high",name:"High"}]}];
  const manifest = drawn({session_options:true,accounts:[{provider:"antigravity",models}]}).get("antigravity")?.["manifest"];
  const config = record(manifest) && manifest["configuration"];
  const list = record(config) && config["presets"];
  const rows = array(list) ? list.filter(record) : [];
  expect(rows.filter(p => p["is_default"] === true).map(p => p["id"])).toEqual(["gemini-neon-high"]);
  expect(new Set(rows.map(p => p["name"])).size).toBe(rows.length);
});
