import { useState } from "react";
import { flushSync } from "react-dom";
import { createRoot } from "react-dom/client";
import { CssBaseline } from "@mui/material";
import { BrowserProductTheme } from "./browserProductTheme";
import { SurfaceContext } from "./surface/SurfaceProfile";
import { classifySurface } from "./surface/profile";
import { FolderDefaultsView } from "./FolderDefaultsSheet";
import { DirectorySessionsView } from "./DirectorySessionsSheet";
import { ReviewDirectoryPicker } from "./ReviewDirectoryPicker";
import type { MachineSummary, SessionMeta } from "./protocol";
import type { SessionFoldersValue } from "./sessionFolders";

const tree: SessionFoldersValue = {
  folders: [
    {
      id: "parent",
      name: "Projects",
      parent: null,
      position: 0,
      project: null,
      defaults: { provider: "claude-code" },
    },
    { id: "root", name: "Acme", parent: "parent", position: 0, project: null },
    { id: "child", name: "Review", parent: "root", position: 0, project: null },
  ],
  placement: { a: "root", b: "root", nested: "child", late: "root" },
};
const machine = {
  id: "hawk",
  display_name: "Hawk",
  local: true,
  connected: true,
  platform: "linux",
  architecture: "x86_64",
  status: "online",
  schedulable: true,
  components: [],
  plugins: [],
  capacity: { max_sessions: 8, draining: false },
  active_sessions: 0,
  picker_hidden_workspaces: ["od-1"],
  workspaces: [
    {
      id: "columbus",
      display_name: "columbus",
      canonical_path: "/work/columbus",
    },
    ...["argus", "books", "cardea", "stormbird"].map((id) => ({
      id,
      display_name: `columbus/${id}`,
      canonical_path: `/work/columbus/projects/${id}`,
    })),
    { id: "acme", display_name: "acme", canonical_path: "/work/acme" },
    { id: "cowboy", display_name: "cowboy", canonical_path: "/work/cowboy" },
    { id: "od-1", display_name: "open-design", canonical_path: "/work/design" },
    { id: "shared", display_name: "open-design/shared", canonical_path: "/work/design/shared" },
  ],
} as MachineSummary;
const session = (id: string): SessionMeta => ({
  id,
  title: ({
    a: "Review billing changes",
    b: "Fix authentication flow",
    nested: "Verify release",
    late: "New session",
  } as Record<string, string>)[id] ?? id,
  provider: "claude-code",
  status: "running",
  cwd: "/work/acme",
});
const tick = () => new Promise((resolve) => setTimeout(resolve, 60));
function check(value: unknown, message: string): void {
  if (!value) throw new Error(message);
}
const button = (text: string) =>
  [...document.querySelectorAll<HTMLButtonElement>("button")].find((element) =>
    element.textContent?.trim().startsWith(text)
  );
const click = async (element: HTMLElement | null | undefined) => {
  check(element, "expected visible control");
  flushSync(() => element!.click());
  await tick();
};
// The decision now owns a portal for the entire acknowledged operation.
// Check the actual mounted decision (not the last dialog or a fixed delay
// after a click): a covered Directory workbench also has close controls.
async function waitForSessionDecision(label: string): Promise<HTMLButtonElement> {
  for (let n = 0; n < 80; n++) {
    const control = document.querySelector<HTMLButtonElement>("[data-session-action-primary]");
    if (control?.getClientRects().length && control.textContent?.trim().startsWith(label))
      return control;
    await tick();
  }
  throw new Error(`Session decision did not render: ${label}`);
}
async function waitForSessionDecisionClosed(): Promise<void> {
  for (let n = 0; n < 80; n++) {
    if (!document.querySelector("[data-session-action-primary]")) return;
    await tick();
  }
  throw new Error("Session decision did not close after settlement");
}
const typeSearch = async (label: string, value: string) => {
  const input = document.querySelector<HTMLInputElement>(`input[aria-label="${label}"]`)!;
  flushSync(() => {
    Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!
      .set!.call(input, value);
    input.dispatchEvent(new Event("input", { bubbles: true }));
  });
  await tick();
};

export function renderDirectoryUxPreview(
  mode: "defaults" | "projects" | "sessions",
  mobile = false,
) {
  const container = document.createElement("div");
  document.body.append(container);
  const root = createRoot(container);
  const profile = classifySurface({
    finePointer: !mobile,
    hover: !mobile,
    tabletWidth: false,
    touchCapable: mobile,
    desktopHost: !mobile,
  });
  const calls: string[] = [];
  const backgroundFailures: number[] = [];
  let gate: Promise<void> | undefined;
  let release: (() => void) | undefined;
  let fail = true;
  let addSession = () => {};
  function Fixture() {
    const [folders, setFolders] = useState(tree);
    const [sessions, setSessions] = useState([
      session("a"),
      session("b"),
      session("nested"),
    ]);
    addSession = () => setSessions((current) => [...current, session("late")]);
    return (
      <SurfaceContext.Provider value={profile}>
        <BrowserProductTheme>
          <CssBaseline />
          {mode === "sessions"
            ? (
              <DirectorySessionsView
                id="root"
                tree={folders}
                sessions={sessions}
                deleting={new Set()}
                onClose={() => {}}
                removeSession={async (id) => {
                  calls.push(id);
                  if (gate) await gate;
                  if (id === "b" && fail) throw new Error("Machine offline");
                  setSessions((current) => current.filter((s) => s.id !== id));
                }}
                onBackgroundFailure={(count) => backgroundFailures.push(count)}
              />
            )
            : (
              <FolderDefaultsView
                id="root"
                tree={folders}
                machines={[machine]}
                catalog={null}
                onClose={() => {}}
                onSetDefault={(id, key, value) =>
                  setFolders((current) => ({
                    ...current,
                    folders: current.folders.map((folder) => {
                      if (folder.id !== id) return folder;
                      const defaults = { ...folder.defaults };
                      if (value === undefined) delete defaults[key];
                      else defaults[key] = value;
                      return { ...folder, defaults };
                    }),
                  }))}
              />
            )}
        </BrowserProductTheme>
      </SurfaceContext.Provider>
    );
  }
  flushSync(() => root.render(<Fixture />));
  return {
    calls,
    backgroundFailures,
    pause: () => {
      gate = new Promise<void>((resolve) => {
        release = resolve;
      });
    },
    resume: () => release?.(),
    addSession: () => flushSync(addSession),
    allowRetry: () => {
      fail = false;
    },
    close: () => {
      flushSync(() => root.unmount());
      container.remove();
    },
  };
}

export async function runDirectoryUxBrowserChecks(): Promise<void> {
  for (const mobile of [false, true]) {
    const defaults = renderDirectoryUxPreview("projects", mobile);
    try {
      await tick();
      await click(document.querySelector('[data-default-field="project"]'));
      check(
        document.querySelectorAll('[role="dialog"]').length === 1,
        "project choice must use one sheet",
      );
      check(
        document.querySelector('[data-default-value="argus"]'),
        "registered child projects are visible in hierarchy",
      );
      const project = (id: string) => document.querySelector<HTMLElement>(`[data-default-value="${id}"]`);
      const toggle = (label: string) =>
        [...document.querySelectorAll<HTMLElement>('[role="menuitem"]')]
          .find((item) => item.textContent?.trim() === label);
      check(!project("od-1") && project("shared"), "hidden folder project does not hide visible descendants");
      await click(toggle("Show 1 hidden project"));
      check(project("od-1")?.textContent?.includes("Hidden"), "folder reveal labels hidden project");
      await click(toggle("Hide hidden projects"));
      check(!project("od-1"), "folder project can be concealed again");
      await click(document.querySelector('[aria-label="Collapse columbus"]'));
      check(
        !document.querySelector('[data-default-value="argus"]'),
        "collapsing parent hides its children",
      );
      await typeSearch("Search defaults", "argus");
      await click(document.querySelector('[data-default-value="argus"]'));
      check(
        document.querySelector('[data-default-field="project"]')?.textContent
          ?.includes("argus"),
        "project selection returns to overview and saves",
      );
      check(
        document.body.textContent?.includes("Inherited from Projects"),
        "overview preserves inheritance provenance",
      );
      await click(document.querySelector('[data-default-field="project"]'));
      await typeSearch("Search defaults", "open-design");
      await click(project("od-1"));
      await click(document.querySelector('[data-default-field="project"]'));
      check(project("od-1")?.classList.contains("Mui-selected"), "selected hidden folder default stays visible");
      await click(document.querySelector('[data-default-mode="clear"]'));
      check(
        document.querySelector('[data-default-field="project"]')?.textContent
          ?.includes("Choose when creating"),
        "explicit clear is distinct from inheritance",
      );
    } finally {
      defaults.close();
    }
    await checkHiddenReviewDirectory(mobile);
    const batch = renderDirectoryUxPreview("sessions", mobile);
    try {
      await tick();
      check(
        document.querySelectorAll('[role="menuitemcheckbox"]').length === 2,
        "bulk selection initially excludes subdirectories",
      );
      await click(button("Select all in directory (2)"));
      batch.addSession();
      await tick();
      check(
        button("Move to Trash (2)"),
        "new sessions never join an existing selection",
      );
      await click(button("Move to Trash (2)"));
      check(
        batch.calls.length === 0,
        "opening confirmation sends no destructive request",
      );
      const initialDecision = await waitForSessionDecision("Move 2 to Trash");
      const dialog = initialDecision.closest('[role="dialog"]');
      const cancel = mobile
        ? [...(dialog?.querySelectorAll<HTMLButtonElement>("button") ?? [])].find((item) => item.textContent?.trim() === "Cancel")
        : dialog?.querySelector<HTMLElement>('[aria-label="Close dialog (Esc)"]');
      await click(cancel);
      await waitForSessionDecisionClosed();
      check(
        batch.calls.length === 0,
        "cancelling sends no destructive request",
      );
      await click(button("Move to Trash (2)"));
      await click(await waitForSessionDecision("Move 2 to Trash"));
      await waitForSessionDecisionClosed();
      check(
        batch.calls.length === 2 && batch.calls.includes("a") &&
          batch.calls.includes("b"),
        "only confirmed identities are deleted",
      );
      check(
        document.body.textContent?.includes("Machine offline"),
        "failed item retains actionable error",
      );
      check(
        button("Move to Trash (1)"),
        "only retained failure stays selected after success disappears",
      );
      batch.allowRetry();
      await click(button("Move to Trash (1)"));
      await click(await waitForSessionDecision("Move 1 to Trash"));
      await waitForSessionDecisionClosed();
      check(
        batch.calls.join(",") === "b,a,b",
        "retry never resends a successful deletion",
      );
    } finally {
      batch.close();
    }
    const detached = renderDirectoryUxPreview("sessions", mobile);
    await tick();
    detached.pause();
    await click(button("Select all in directory (2)"));
    await click(button("Move to Trash (2)"));
    const primary = await waitForSessionDecision("Move 2 to Trash");
    const confirmation = primary.closest('[role="dialog"]');
    await click(primary);
    const pending = await waitForSessionDecision("Moving to Trash…");
    check(
      pending.closest('[role="dialog"]') === confirmation && pending.disabled &&
      pending.getAttribute("aria-busy") === "true",
      "the batch keeps its original confirmation busy while it waits",
    );
    detached.close();
    detached.resume();
    for (let n = 0; n < 80 && detached.backgroundFailures.length === 0; n++) await tick();
    check(
      detached.backgroundFailures.join(",") === "1",
      "closing a running batch still reports its failures globally",
    );
  }
}

async function checkHiddenReviewDirectory(mobile: boolean) {
  const container = document.createElement("div");
  container.style.width = mobile ? "320px" : "720px";
  document.body.append(container);
  const root = createRoot(container);
  const profile = classifySurface({
    finePointer: !mobile,
    hover: !mobile,
    tabletWidth: false,
    touchCapable: mobile,
    desktopHost: !mobile,
  });
  const designSession: SessionMeta = {
    ...session("design-session"),
    workspace_id: "od-1",
    cwd: "/worktrees/design-session",
  };
  function Fixture() {
    const [value, setValue] = useState<string | null>();
    return (
      <SurfaceContext.Provider value={profile}>
        <BrowserProductTheme>
          <ReviewDirectoryPicker
            machines={[machine]}
            sessions={[designSession]}
            value={value}
            inherited={undefined}
            onChange={setValue}
          />
        </BrowserProductTheme>
      </SurfaceContext.Provider>
    );
  }
  const row = (id: string) =>
    container.querySelector<HTMLElement>(`[data-review-directory="${id}"]`);
  const project = () => row("workspace::hawk::od-1");
  const worktree = () => row("session::design-session");
  const toggle = (label: string) =>
    [...container.querySelectorAll<HTMLElement>('[role="button"]')]
      .find((item) => item.textContent?.trim() === label);
  try {
    flushSync(() => root.render(<Fixture />));
    check(!project() && worktree() && row("workspace::hawk::shared"), "Review keeps sessions and visible descendants of hidden projects");
    await click(worktree());
    await click(toggle("Show 1 hidden project"));
    check(project()?.textContent?.includes("Hidden"), "Review reveal labels hidden project");
    await click(container.querySelector('[aria-label="Collapse open-design"]'));
    check(worktree()?.classList.contains("Mui-selected"), "selected Review worktree stays reachable when its project collapses");
    await click(toggle("Hide hidden projects"));
    await typeSearch("Find a Review directory", "/work/design");
    check(project()?.textContent?.includes("Hidden"), "Review search finds hidden project by path");
    await click(project());
    await typeSearch("Find a Review directory", "");
    check(project()?.classList.contains("Mui-selected"), "selected hidden Review project stays visible");
  } finally {
    flushSync(() => root.unmount());
    container.remove();
  }
}
