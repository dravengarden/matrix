import { expect, test } from "bun:test";
import { accountName, labelled, Names } from "./names.ts";

const choice = {
  accounts: [
    { machine: "host-one", provider: "codex", scope: "codex-main" },
    { machine: "host-two", provider: "codex", scope: "codex-spare" },
  ],
  projects: [{ machine: "host-one", name: "demo" }],
  display_names: { machines: { "host-one": "studio" }, accounts: { "codex-main": "Personal" } },
};

test("a label is the name from the settings, an unnamed account keeps its scope", () => {
  expect(accountName(choice, "codex-main")).toBe("Personal");
  expect(accountName(choice, "codex-spare")).toBe("codex-spare");
  expect(accountName({}, "codex-main")).toBe("codex-main");
  expect(labelled(choice, [{ id: "a", account_label: "codex-main" }])).toEqual([
    { id: "a", account_label: "Personal" },
  ]);
});

/** A page side and a service side with one recorded answer per path. */
function border(answers: Record<string, unknown>) {
  const asked: { path: string; body: unknown }[] = [];
  const names = new Names();
  const fetch = names.wrap((input, init) => {
    const path = typeof input === "string" ? input : "";
    asked.push({
      path,
      body: typeof init?.body === "string" ? JSON.parse(init.body) : undefined,
    });
    return Promise.resolve(Response.json(answers[path] ?? {}));
  });
  const ask = async (path: string, body?: unknown): Promise<unknown> =>
    (
      await fetch(path, body === undefined ? undefined : { method: "POST", body: JSON.stringify(body) })
    ).json();
  return { ask, asked };
}

test("the page reads Machine names and the service still gets its IDs", async () => {
  const { ask, asked } = border({
    "/v1/projects": choice,
    "/v1/settings/machines": { machines: [{ machine: "host-one" }, { machine: "host-two" }] },
    "/v1/settings/capacity": { capacity: [{ label: "codex-main", machine: "host-one" }] },
    "/v1/settings/layout": { preferences: { values: { machine_order: ["host-two", "host-one"] } } },
    "/v1/extension-management": { machines: { "host-one": { targets: {} } } },
    "/v1/handoff": { machine: "host-one" },
    "/v1/commands": { tag: "info", machine: "host-one" },
    "/v1/folders": { folders: [{ id: "f", defaults: [{ field: "machine", value: "host-one" }] }] },
  });
  expect(await ask("/v1/projects")).toMatchObject({
    accounts: [{ machine: "studio", scope: "codex-main" }, { machine: "host-two" }],
    projects: [{ machine: "studio", name: "demo" }],
  });
  expect(await ask("/v1/settings/machines")).toEqual({
    machines: [{ machine: "studio" }, { machine: "host-two" }],
  });
  expect(await ask("/v1/settings/capacity")).toEqual({
    capacity: [{ label: "codex-main", machine: "studio" }],
  });
  expect(await ask("/v1/extension-management")).toEqual({ machines: { studio: { targets: {} } } });
  expect(await ask("/v1/commands", { tag: "info", session: "n-a" })).toMatchObject({
    machine: "studio",
  });

  expect(
    await ask("/v1/settings/layout", { changes: { machine_order: ["studio", "host-two"] } }),
  ).toEqual({ preferences: { values: { machine_order: ["host-two", "studio"] } } });
  expect(asked.at(-1)?.body).toEqual({ changes: { machine_order: ["host-one", "host-two"] } });
  expect(await ask("/v1/handoff", { machine: "studio" })).toEqual({ machine: "studio" });
  expect(asked.at(-1)?.body).toEqual({ machine: "host-one" });
  const defaults = [{ field: "machine", value: "studio" }];
  expect(await ask("/v1/folders", { change: { tag: "create", defaults } })).toEqual({
    folders: [{ id: "f", defaults }],
  });
  expect(asked.at(-1)?.body).toEqual({
    change: { tag: "create", defaults: [{ field: "machine", value: "host-one" }] },
  });
  await ask("/v1/extension-management/studio/tool/install", {});
  expect(asked.at(-1)?.path).toBe("/v1/extension-management/host-one/tool/install");
});

test("a name which could stand for two Machines is not used", async () => {
  for (const machines of [
    { "host-one": "studio", "host-two": "studio" },
    { "host-one": "host-two" },
    { "host-one": "not an ID" },
  ]) {
    const { ask, asked } = border({ "/v1/projects": { ...choice, display_names: { machines } } });
    expect(await ask("/v1/projects")).toMatchObject({ projects: [{ machine: "host-one" }] });
    await ask("/v1/handoff", { machine: "host-two" });
    expect(asked.at(-1)?.body).toEqual({ machine: "host-two" });
  }
});

test("without the setting every answer passes unchanged", async () => {
  const { ask } = border({ "/v1/projects": { ...choice, display_names: undefined } });
  expect(await ask("/v1/projects")).toMatchObject({ projects: [{ machine: "host-one" }] });
});
