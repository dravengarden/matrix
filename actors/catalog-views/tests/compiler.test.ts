import { test } from "bun:test";
import { assert, assertEquals, assertNotEquals } from "../../../tools/test-assert.ts";
import { decodeCommand, Refusal, type T_Compiled } from "../contract.generated.ts";
import { digest } from "../digest.ts";
import { view } from "../rules.ts";

type File = { readonly path: string; readonly text: string };
function doc(kind: string, id: string, fields: unknown, dependencies?: readonly string[]): File {
  const leaf = kind.slice(0, -1);
  const file = kind === "preferences" ? "preference" : leaf;
  return {
    path: kind + "/" + id + "/" + file + ".json",
    text: JSON.stringify({ version: 1, kind, id, fields, dependencies }),
  };
}
function attempt(files: readonly File[], options: Readonly<Record<string, unknown>> = {}) {
  const cmd = decodeCommand({
    nowMs: 0,
    facts: [{ tag: "compile", mode: "preview", current: [], originals: [], files, ...options }],
  });
  if (cmd instanceof Refusal) return cmd;
  return view(cmd);
}
function compile(
  files: readonly File[],
  options: Readonly<Record<string, unknown>> = {},
): T_Compiled {
  const result = attempt(files, options);
  assert(!(result instanceof Refusal) && result.tag === "compile");
  return result;
}

const about = doc("preferences", "about", { usage_order: ["a"] });
const key = "preferences/about";
const skill = doc("skills", "test", { description: "Test" });
const prose = { path: "skills/test/SKILL.md", text: "One" };
const validation = { mode: "validate" };

test("revision digests match UTF-8 SHA-256 vectors", () => {
  assertEquals(digest(""), "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855");
  assertEquals(digest("abc"), "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
  assertEquals(
    digest("a".repeat(1000000)),
    "cdc76e5c9914fb9281a1c7e284d73e67f1809a48a497200e046d39ccc7112cd0",
  );
});

test("compiler gates refuse malformed documents and unsafe sidecars without diagnostics", () => {
  for (const files of [
    [skill],
    [prose],
    [about, about],
    [{ ...about, path: "preferences/about/other.json" }],
    ...["-x", "x--y", "x-", "X", "..", "a/b", "_"].map((id) => [doc("agents", id, { name: "A" })]),
    ...[
      " \n---\n",
      "\ufeff",
      "\u0085",
      "\u007f",
      "\0",
      "\r",
      "e\u0301",
      "password=test",
      "Bearer confidential",
      "\u0024{VAR}",
      "{{name}}",
      "x".repeat(65537),
    ].map((text) => [skill, { ...prose, text }]),
    [doc("preferences", "about", { path: true })],
    [{ ...skill, text: skill.text.replace("test", "other") }, prose],
    [{ ...about, text: about.text.replace('"version":1', '"version":1,"version":1') }],
    [doc("agents", "a", { concurrency: 0 })],
    [doc("notifications", "x", { extra: false })],
    [doc("defaults", "a", { turn_budget: 257 })],
  ])
    assertEquals(attempt(files, validation), new Refusal());
});

test("exact sibling identity and prose are part of each revision", () => {
  const a = compile([prose, skill], validation).revisions[0];
  const b = compile([skill, { ...prose, text: "Two" }], validation).revisions[0];
  assertEquals(a?.runtime_skill, '---\nname: "test"\ndescription: "Test"\n---\nOne');
  assertNotEquals(a?.revision, b?.revision);
  assertEquals(attempt([prose, skill]), new Refusal());
});

test("current revision and semantic equality independently suppress an impact", () => {
  const revision = compile([about]).revisions[0]?.revision;
  assertEquals(revision, "4a98f180a59da6af8d876b9ea33735e4b607eb97e0bc43d3a04aa8dbdad3df67");
  assertEquals(compile([about], { current: [{ key, revision }] }).impact, []);
  const old = { key, fields: '{"usage_order":["a"],"machine_order":["one"]}', dependencies: [] };
  assertEquals(compile([about], { originals: [old] }).impact, []);
  const changed = compile([about], {
    originals: [{ ...old, fields: '{"usage_order":["b"],"machine_order":["one"]}' }],
  });
  assertEquals(changed.impact[0]?.changes, [
    { field: "usage_order", before: '["b"]', after: '["a"]' },
  ]);
  assertEquals(
    changed.impact[0]?.effective_revision,
    digest('{"machine_order":["one"],"usage_order":["a"]}'),
  );
});

test("defaults merge one level and complete project documents reset omitted fields", () => {
  const defaults = doc("defaults", "a", { agent_tools: { enabled: true } });
  const prior = { key: "defaults/a", fields: '{"agent_tools":{"images":false}}', dependencies: [] };
  assertEquals(
    compile([defaults], { originals: [prior] }).impact[0]?.changes[0]?.after,
    '{"enabled":true,"images":false}',
  );
  const project = doc("project-environments", "a", { project: "matrix" });
  const previous = {
    key: "project-environments/a",
    fields: '{"project":"matrix","resources":{"memory_mib":8192}}',
    dependencies: [],
  };
  assertEquals(compile([project], { originals: [previous] }).impact[0]?.changes, [
    { field: "resources", before: '{"memory_mib":8192}', after: "null" },
  ]);
  for (const extra of [{ resources: { memory_mib: 1 } }, { template: "x" }, { write: ["../m"] }])
    assertEquals(
      attempt([doc("project-environments", "a", { project: "matrix", ...extra })]),
      new Refusal(),
    );
  assertEquals(
    attempt([doc("project-environments", "a", { project: "matrix" }, [])]),
    new Refusal(),
  );
});

test("resolution handles candidate order, external heads, missing references and cycles", () => {
  const route = doc("routes", "r", { agent_ids: ["a"] }, ["agents/a"]);
  const agent = doc("agents", "a", { name: "A" });
  assertEquals(
    compile([route, agent]).revisions.map((r) => r.key),
    ["agents/a", "routes/r"],
  );
  assertEquals(
    compile([route], { current: [{ key: "agents/a", revision: "existing" }] }).impact.length,
    1,
  );
  for (const files of [
    [route],
    [route, doc("agents", "a", { name: "A" }, ["routes/r"])],
    [agent, doc("routes", "r", { agent_ids: ["a"] })],
    [doc("agents", "a", { name: "A" }, ["agents/a"])],
    [agent, doc("routes", "r", { agent_ids: ["a"] }, ["agents/a", "agents/a"])],
  ])
    assertEquals(attempt(files), new Refusal());
});

test("a tombstone is a preview only and cannot orphan known dependents", () => {
  const files = [doc("agents", "a", { delete: true })];
  const old = { key: "agents/a", fields: '{"name":"A"}', dependencies: [] };
  assertEquals(attempt(files), new Refusal());
  assertEquals(
    attempt(files, {
      originals: [old, { key: "routes/r", fields: "{}", dependencies: ["agents/a"] }],
    }),
    new Refusal(),
  );
  const diff = compile(files, { originals: [old] }).impact[0];
  assertEquals(diff?.action, "delete");
  assertEquals(diff?.effective_revision, null);
});

test("resources require complete projections and nested profiles reject foreign fields", () => {
  const resource = { definition: { catalog_ref: "review" }, archived: false, revision: 2 };
  assertEquals(compile([doc("resources", "skl-one", resource)]).impact.length, 1);
  for (const fields of [
    { ...resource, revision: 0 },
    { ...resource, extra: true },
    { definition: resource.definition, revision: 1 },
  ])
    assertEquals(attempt([doc("resources", "skl-one", fields)]), new Refusal());
  const placement = { runtime: {}, execution: {}, descendants: { runtime: {}, execution: {} } };
  assertEquals(compile([doc("placement-profiles", "x", placement)]).impact.length, 1);
  assertEquals(
    attempt([doc("placement-profiles", "x", { ...placement, runtime: { unexpected: 1 } })]),
    new Refusal(),
  );
  assertEquals(attempt([doc("environment-profiles", "x", { execution: {} })]), new Refusal());
});

test("policy and environment structural checks stay independent of permissions", () => {
  const fields = {
    classes: ["interactive"],
    targets: ["m"],
    tiers: [],
    risks: [],
    efforts: [],
    lineages: [],
    offerings: [],
    max_depth: 1,
    design_rounds: 2,
    implementation_rounds: 1,
  };
  const call = (data: unknown) => ({
    path: "call-policies/x/call-policy.json",
    text: JSON.stringify({ kind: "call-policies", id: "x", version: 1, fields: data }),
  });
  assertEquals(compile([call(fields)]).impact.length, 1);
  for (const extra of [
    { remaining_floor_percent: 101 },
    { max_age_seconds: 901 },
    { account_id: "bad" },
    { max_depth: -1 },
  ])
    assertEquals(attempt([call({ ...fields, ...extra })]), new Refusal());
  const role = {
    classes: ["isolate"],
    drivers: ["systemd"],
    isolated: true,
    mounts: [],
    network: { deny: [] },
    mediated_egress: true,
  };
  const profile = (runtime: unknown) =>
    doc("environment-profiles", "x", { runtime, execution: null });
  assertEquals(compile([profile(role)]).impact.length, 1);
  assertEquals(attempt([profile({ ...role, drivers: [] })]), new Refusal());
});

test("unchanged imported references need no fresh resolution", () => {
  const self = doc("agents", "a", { name: "A" }, ["agents/a"]);
  const revision = compile([self], validation).revisions[0]?.revision;
  assertEquals(compile([self], { current: [{ key: "agents/a", revision }] }).impact, []);
  assertEquals(
    attempt([self], {
      current: [
        { key: "agents/a", revision },
        { key: "agents/a", revision },
      ],
    }),
    new Refusal(),
  );
});

test("the original snapshot cannot silently lose repeated keys", () => {
  const old = { key, fields: '{"usage_order":[],"usage_order":["b"]}', dependencies: [] };
  assertEquals(attempt([about], { originals: [old] }), new Refusal());
});

test("default omissions keep explicit null distinct from an absent field", () => {
  const item = doc("defaults", "x", { turn_budget: null });
  const diff = compile([item]).impact[0];
  assertEquals(diff?.changes, [{ field: "turn_budget", before: "null", after: "null" }]);
  assertEquals(diff?.effective_revision, digest('{"turn_budget":null}'));
  assertEquals(
    compile([item], {
      originals: [{ key: "defaults/x", fields: '{"turn_budget":null}', dependencies: [] }],
    }).impact,
    [],
  );
});
