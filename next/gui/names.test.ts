import { expect, test } from "bun:test";
import { accountName, labelled, machineName } from "./names.ts";
import { ExtensionManagement } from "./extensionManagement.ts";
import { inventory } from "./placements.ts";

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

test("a Machine keeps its ID beside a name of any form", () => {
  for (const name of ["studio", "studio.one", "node:one", "Two words"]) {
    const named = { ...choice, display_names: { machines: { "host-one": name } } };
    expect(machineName(named, "host-one")).toBe(name);
    expect(inventory(named, 1)["machines"]).toMatchObject([
      { id: "host-one", display_name: name },
      { id: "host-two", display_name: "host-two" },
    ]);
  }
});

test("an extension of a named Machine can be removed", async () => {
  const manager = new ExtensionManagement();
  const asked: string[] = [];
  const call = async (path: string): Promise<Response> => {
    asked.push(path);
    if (path === "/v1/extension-management")
      return Response.json({ machines: { "host-one": { targets: { tools: "revision" }, plugins: [] } }, plugins: [] });
    if (path.endsWith("/uninstall-plan"))
      return Response.json({ machine_id: "host-one", plugin_id: "tools", plan_id: "plan-one" });
    return Response.json({ state: "done" });
  };
  let shown: unknown;
  const ask = (path: string, body?: unknown) =>
    manager.answer(
      new Request("https://example.test/api/" + path, {
        method: path === "plugins" ? "GET" : "POST",
        ...(body === undefined ? {} : { body: JSON.stringify(body) }),
      }),
      call,
      (extensionMachines) => {
        shown = inventory(
          { ...choice, settings_extension_management: true, extensionMachines },
          1,
        )["machines"];
      },
    );
  await ask("plugins");
  expect(shown).toMatchObject([{ id: "host-one", display_name: "studio" }, {}]);
  const plan: unknown = await (await ask("machines/host-one/plugins/tools/uninstall-plan"))?.json();
  // The page confirms with the Machine of the plan.
  expect(plan).toMatchObject({ machine_id: "host-one" });
  const done = await ask("machines/host-one/plugins/tools/uninstall", {
    plan_id: "plan-one",
    confirm_active_sessions: false,
  });
  expect(done?.status).toBe(200);
  expect(asked.filter((path) => path.endsWith("/uninstall"))).toEqual([
    "/v1/extension-management/host-one/tools/uninstall",
  ]);
});

test("a browser-only Machine has a label, no project or runtime, and no unoffered extension target", () => {
  const id="east-browser-01";
  const raw={...choice,settings_machines:true,accounts:[{...choice.accounts[0],machine_browser:true}],
    machine_rows:[{machine:id,connected:true,since_ms:1,used:0}]};
  expect(machineName(raw,id)).toBe("Sign-in browser 01");
  expect(inventory(raw,1)["machines"]).toContainEqual(expect.objectContaining({
    id,display_name:"Sign-in browser 01",schedulable:false,workspaces:[],extension_target:false,
  }));
});
