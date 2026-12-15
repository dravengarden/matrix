import { useCollapsedSessionFolders, withFoldersCollapsed } from "../SessionFolderUi";
import { BROWSER_SECTION_KEY } from "../sessionTree";
import { flushSync } from "react-dom";
import { createRoot } from "react-dom/client";
import { BrowserProductTheme } from "../browserProductTheme";
import { buildSessionListRowStyles } from "../sessions/sessionListRowStyles";
import type { SessionListRowsContext } from "../sessions/SessionListRows";
import { BrowserSection } from "./BrowserSection";
import { sidebarBrowsers } from "./sidebar";

export function checkBrowserSection() {
  const host = document.createElement("ul");
  host.style.cssText = "width:240px;padding:0";
  document.body.append(host);
  const root = createRoot(host);
  const account = { id: "fox", label: "Fox", provider: "codex", browser_enabled: true };
  const common = {
    pinned: true,
    pinned_machine: "ovh",
    pinned_guarded: true,
    deleting: false,
    accounts: [account],
  };
  const browsers = sidebarBrowsers({
    status: "ready",
    list: { gate: "enabled", limit: 8, capable_machines: [], browsers: [] },
    index: [
      { ...common, origin: "account", id: "otter", label: "Otter", state: null, machines: [] },
      {
        ...common,
        origin: "shared",
        id: "heron",
        label: "Heron",
        state: "attached",
        machines: [{ machine_id: "ovh", guarded: true }],
      },
    ],
  });
  const actions: string[] = [];
  const ctx = {
    desktop: true,
    styles: buildSessionListRowStyles(true, false),
    allowNewSession: true,
    onNewInFolder: (id: string | null) => actions.push("new:" + id),
    onPick: (key: string) => actions.push(key),
    sortable: { registerItem: () => () => {}, itemStyle: () => ({}) },
  } as unknown as SessionListRowsContext;
  function Fixture() {
    const [folds, setFolds] = useCollapsedSessionFolders();
    return (
      <BrowserSection
        ctx={{
          ...ctx,
          setFolderCollapsed: (ids, value) =>
            setFolds((previous) => withFoldersCollapsed(previous, ids, value)),
        }}
        row={{
          kind: "browser",
          folder: null,
          depth: 0,
          browsers,
          creatable: true,
          collapsed: folds.has(BROWSER_SECTION_KEY),
        }}
      />
    );
  }
  const render = (key: string) =>
    flushSync(() =>
      root.render(
        <BrowserProductTheme>
          <Fixture key={key} />
        </BrowserProductTheme>,
      ),
    );
  function click(selector: string) {
    const el = host.querySelector<HTMLElement>(selector);
    if (!el) throw new Error("Missing " + selector);
    flushSync(() => el.click());
  }
  try {
    render("first");
    const shared = host.querySelector<HTMLElement>('[data-desktop-item="browser:shared/heron"]');
    if (
      !shared?.title.includes("Claude and Anthropic") ||
      !shared.textContent?.includes("Running · OVH · Fox") ||
      host.textContent?.includes("Otter") ||
      host.scrollWidth > host.clientWidth
    )
      throw new Error("Browser summary, policy, width or grouping");
    click('[aria-expanded="false"]');
    if (!host.textContent?.includes("Not started")) throw new Error("Missing unopened account");
    click('[aria-label="Actions for Otter"]');
    const menu = document.querySelector('[role="menu"]');
    if (!menu?.textContent?.includes("Manage accounts") || menu.textContent.includes("Delete"))
      throw new Error("Account actions");
    flushSync(() => menu.querySelector<HTMLElement>('[role="menuitem"]')?.click());
    click('[aria-expanded="true"]');
    render("second");
    if (!host.textContent?.includes("1 running") || host.textContent.includes("Heron"))
      throw new Error("Browser fold persistence");
    click('[aria-expanded="false"]');
    click('[aria-label="New Browser"]');
    if (actions.join(",") !== "browser:account/otter,new:null")
      throw new Error("Browser action handoff " + actions.join(","));
  } finally {
    root.unmount();
    host.remove();
  }
}
