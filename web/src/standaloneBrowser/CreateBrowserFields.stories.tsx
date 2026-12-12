import { CreateBrowserFields, useBrowserForm } from "./CreateBrowserFields";

export default { title: "Browsers/Create" };

export function DefaultMachine() {
  const state = useBrowserForm({
    status: "ready",
    list: {
      default_machine: "beta",
      capable_machines: [
        { machine_id: "alpha", guarded: true },
        { machine_id: "beta", guarded: false },
      ],
      gate: "enabled",
      limit: 8,
      browsers: [],
    },
  });
  return <CreateBrowserFields state={state} disabled={false} desktop />;
}
