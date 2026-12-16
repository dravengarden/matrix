import { sessionDirectoryChoices } from "./sessionDirectoryChoices";
import { StrictMode, useState } from "react";
import { flushSync } from "react-dom";
import { createRoot } from "react-dom/client";
import { ThemeProvider } from "@mui/material";
import { useThemeMode } from "./theme";
import { WorkspacePicker } from "./WorkspacePicker";
import { SurfaceContext } from "./surface/SurfaceProfile";
import { classifySurface } from "./surface/profile";
import { assertCreateFieldChrome } from "./newSessionDefaultsBrowserChecks";

export async function runWorkspacePickerBrowserConformance(): Promise<
  string[]
> {
  localStorage.removeItem("matrix.workspaceHierarchy");
  localStorage.removeItem("matrix.projectHierarchy");
  localStorage.removeItem("matrix.sessionDirectoryHierarchy");
  localStorage.removeItem("cowboy.workspaceHierarchy");
  localStorage.removeItem("cowboy.projectHierarchy");
  localStorage.removeItem("cowboy.sessionDirectoryHierarchy");
  const container = document.createElement("div");
  container.style.width = "360px";
  container.style.display = "flex";
  container.style.flexDirection = "column";
  document.body.append(container);
  const root = createRoot(container);
  const selections: string[] = [];
  const entries = [
    { value: "parent-id", label: "hawk/columbus", help: "Parent root" },
    { value: "child-id", label: "hawk/columbus/cowboy", help: "Project root" },
    { value: "other-id", label: "falcon/suger", help: "Other root" },
  ];
  const hiddenEntries = [
    ...entries,
    { value: "od-1", label: "integration/open-design", help: "/work/design", hidden: true },
    { value: "hidden-parent", label: "hawk/Parent", help: "Registered parent", hidden: true },
    { value: "visible-child", label: "hawk/Parent/Area/Child", help: "Visible descendant" },
  ];
  function Harness({ label = "Working directory", hidden = false }: { label?: string; hidden?: boolean }) {
    const [value, setValue] = useState("other-id");
    const { theme } = useThemeMode();
    return (
      <ThemeProvider theme={theme}>
        <WorkspacePicker
          label={label}
          entries={hidden ? hiddenEntries : entries}
          value={value}
          onChange={(id) => {
            selections.push(id);
            setValue(id);
          }}
        />
      </ThemeProvider>
    );
  }
  function DirectoryHarness() {
    const [value, setValue] = useState("");
    const { theme } = useThemeMode();
    const directoryEntries = sessionDirectoryChoices({
      folders: [
        { id: "work", name: "Work", parent: null, position: 0, project: null },
        {
          id: "nested",
          name: "Nested",
          parent: "work",
          position: 0,
          project: null,
        },
      ],
      placement: {},
    });
    return (
      <ThemeProvider theme={theme}>
        <WorkspacePicker
          label="Sessions directory (optional)"
          clearable
          hierarchyPreferenceKey="matrix.sessionDirectoryHierarchy"
          legacyHierarchyPreferenceKey="cowboy.sessionDirectoryHierarchy"
          entries={directoryEntries}
          value={value}
          onChange={(id) => {
            selections.push(id);
            setValue(id);
          }}
        />
      </ThemeProvider>
    );
  }
  // Popover's automatic Grow duration depends on its measured content height.
  const settle = () => new Promise<void>((resolve) => setTimeout(resolve, 400));
  const closed = async (): Promise<void> => {
    for (let attempt = 0; attempt < 80; attempt++) {
      if (!document.querySelector('[role="menu"]')) return;
      await new Promise((resolve) => setTimeout(resolve, 25));
    }
    throw new Error("Selection did not close the picker");
  };
  function item(text: string): HTMLElement {
    const target = [
      ...document.querySelectorAll<HTMLElement>('[role="menuitem"]'),
    ]
      .find((element) =>
        element.textContent?.trim() === text ||
        element.querySelector(".MuiTypography-root")?.textContent?.trim() ===
          text
      );
    if (!target) throw new Error(`Missing menu item: ${text}`);
    return target;
  }
  function click(selector: string, text?: string): void {
    const target = [...document.querySelectorAll<HTMLElement>(selector)]
      .find((element) =>
        text === undefined || element.textContent?.includes(text)
      );
    if (!target) throw new Error(`Missing ${selector}: ${text}`);
    flushSync(() => target.click());
  }
  function check(value: unknown, message: string): asserts value {
    if (!value) throw new Error(message);
  }
  function searchFor(query: string) {
    const search = document.querySelector<HTMLInputElement>(
      'input:not([type="checkbox"]):not([role="combobox"])',
    )!;
    flushSync(() => {
      Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!
        .set!.call(search, query);
      search.dispatchEvent(new Event("input", { bubbles: true }));
    });
  }
  const openProjectRoot = async () => {
    click('[role="combobox"]');
    await settle();
    if (document.querySelector(".MuiBreadcrumbs-root button")) {
      click(".MuiBreadcrumbs-root button");
    }
  };
  try {
    flushSync(() =>
      root.render(
        <StrictMode>
          <Harness />
        </StrictMode>,
      )
    );
    click('[role="combobox"]');
    await settle();
    if (document.querySelector(".MuiBreadcrumbs-root")) {
      check(
        document.querySelector("[role='menuitem'].Mui-selected"),
        "Opening reveals the selected directory without changing it",
      );
      click(".MuiBreadcrumbs-root button");
      await settle();
    }
    check(
      document.querySelector<HTMLInputElement>('input[type="checkbox"]')
        ?.checked,
      "Grouping defaults on",
    );
    click('[role="menuitem"]', "hawk");
    await settle();
    click('[role="menuitem"]', "columbus");
    await settle();
    check(
      selections.length === 0,
      "Browsing registered parents preserves the selected project",
    );
    check(
      document.querySelector('[role="menu"]') && item("cowboy"),
      "Parent expands and leaves picker open",
    );
    const parent = document.querySelector<HTMLElement>(
      '[data-current-directory="true"]',
    );
    check(
      parent?.textContent?.includes("Use this directory"),
      "Current parent has an explicit caption",
    );
    check(
      parseFloat(getComputedStyle(parent!).borderTopWidth) > 0,
      "Current parent has a distinct outlined surface",
    );
    check(
      parent!.getBoundingClientRect().bottom <
        item("cowboy").getBoundingClientRect().top,
      "Current parent is separated from children",
    );
    flushSync(() => parent!.click());
    await closed();
    check(
      selections.at(-1) === "parent-id",
      "Explicit parent selection closes the picker",
    );
    click('[role="combobox"]');
    await settle();
    if (document.querySelector(".MuiBreadcrumbs-root")) {
      check(
        document.querySelector("[role='menuitem'].Mui-selected"),
        "Opening reveals the selected directory without changing it",
      );
      click(".MuiBreadcrumbs-root button");
      await settle();
    }
    click('[role="menuitem"]', "hawk");
    await settle();
    click('[role="menuitem"]', "columbus");
    await settle();
    click('[role="menuitem"]', "cowboy");
    await closed();
    check(
      selections.at(-1) === "child-id",
      "Child selection closes the picker",
    );
    click('[role="combobox"]');
    await settle();
    if (document.querySelector(".MuiBreadcrumbs-root")) {
      check(
        document.querySelector("[role='menuitem'].Mui-selected"),
        "Opening reveals the selected directory without changing it",
      );
      click(".MuiBreadcrumbs-root button");
      await settle();
    }
    click('[role="menuitem"]', "hawk");
    await settle();
    const count = selections.length;
    flushSync(() => {
      const row = item("columbus");
      row.focus();
      row.dispatchEvent(
        new KeyboardEvent("keydown", { key: "Enter", bubbles: true }),
      );
    });
    await settle();
    check(
      document.querySelector('[role="menu"]') && item("cowboy") &&
        selections.length === count,
      "Keyboard Enter expands without changing selection",
    );
    flushSync(() =>
      item("cowboy").dispatchEvent(
        new KeyboardEvent("keydown", { key: "ArrowLeft", bubbles: true }),
      )
    );
    await settle();
    flushSync(() =>
      item("columbus").dispatchEvent(
        new KeyboardEvent("keydown", { key: "ArrowRight", bubbles: true }),
      )
    );
    await settle();
    check(
      item("cowboy") && selections.length === count,
      "Right arrow follows parent expansion semantics",
    );
    check(selections.length === count, "Parent reentry preserves selection");
    click('[role="menuitem"]', "cowboy");
    await closed();
    click('[role="combobox"]');
    await settle();
    if (document.querySelector(".MuiBreadcrumbs-root")) {
      check(
        document.querySelector("[role='menuitem'].Mui-selected"),
        "Opening reveals the selected directory without changing it",
      );
      click(".MuiBreadcrumbs-root button");
      await settle();
    }
    click('input[type="checkbox"]');
    await settle();
    click('[role="menuitem"]', "hawk/columbus/cowboy");
    await closed();
    check(selections.at(-1) === "child-id", "Flat mode selects the full path");
    click('[role="combobox"]');
    await settle();
    if (document.querySelector(".MuiBreadcrumbs-root")) {
      check(
        document.querySelector("[role='menuitem'].Mui-selected"),
        "Opening reveals the selected directory without changing it",
      );
      click(".MuiBreadcrumbs-root button");
      await settle();
    }
    check(
      !document.querySelector<HTMLInputElement>('input[type="checkbox"]')
        ?.checked,
      "Preference survives reopening",
    );
    check(
      localStorage.getItem("matrix.workspaceHierarchy") === "false",
      "Preference is saved",
    );
    // An older local directory picker must not flatten the unified project
    // picker. Both local and remote projects use the same component and tree.
    click('[role="menuitem"]', "hawk/columbus/cowboy");
    await closed();
    flushSync(() => root.render(<Harness key="project" label="Project" />));
    click('[role="combobox"]');
    await settle();
    if (document.querySelector(".MuiBreadcrumbs-root")) {
      check(
        document.querySelector("[role='menuitem'].Mui-selected"),
        "Opening reveals the selected directory without changing it",
      );
      click(".MuiBreadcrumbs-root button");
      await settle();
    }
    check(
      document.querySelector<HTMLInputElement>('input[type="checkbox"]')
        ?.checked,
      "Projects default to hierarchy despite the old flat directory preference",
    );
    check(
      document.querySelectorAll('[role="menuitem"]').length === 2 &&
        item("hawk") && item("falcon"),
      "Project root shows Machines instead of all projects",
    );
    searchFor("Project root");
    await settle();
    check(
      document.querySelectorAll('[role="menuitem"]').length === 1 &&
        item("hawk/columbus/cowboy"),
      "Search finds nested projects by source path without browsing each Machine",
    );
    click('[role="menuitem"]', "hawk/columbus/cowboy");
    await closed();
    check(
      selections.at(-1) === "child-id",
      "Search preserves project identity",
    );
    for (const width of [320, 720]) {
      container.style.width = `${width}px`;
      flushSync(() => root.render(<Harness key={width} label="Project" hidden />));
      await openProjectRoot();
      const menu = document.querySelector('[role="menu"]')!;
      check(
        !menu.textContent?.includes("integration") && item("Show 2 hidden projects"),
        "default project tree prunes hidden-only groups",
      );
      click('[role="menuitem"]', "hawk");
      check(
        !menu.textContent?.includes("Parent") && item("Area"),
        "concealed registered ancestor is skipped and ordinary groups remain",
      );
      click('[role="menuitem"]', "Area");
      check(item("Child"), "a visible grandchild remains reachable");
      click(".MuiBreadcrumbs-root button");
      const toggle = item("Show 2 hidden projects");
      check(toggle.getBoundingClientRect().height >= 44, "toggle has a touch-sized target");
      flushSync(() => {
        if (width === 320) toggle.click();
        else {
          toggle.focus();
          toggle.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true }));
        }
      });
      click('[role="menuitem"]', "hawk");
      check(item("Parent").textContent?.includes("Hidden"), "reveal restores the registered ancestor");
      click(".MuiBreadcrumbs-root button");
      click('[role="menuitem"]', "integration");
      check(item("open-design").textContent?.includes("Hidden"), "reveal labels hidden rows");
      click('[role="menuitem"]', "Hide hidden projects");
      check(!menu.textContent?.includes("integration"), "toggle conceals hidden projects again");
      searchFor("/work/design");
      check(item("integration/open-design").textContent?.includes("Hidden"), "search finds hidden projects");
      flushSync(() => item("integration/open-design").click());
      await closed();
      check(selections.at(-1) === "od-1", "hidden project is selectable by stable identity");
      click('[role="combobox"]');
      await settle();
      check(
        item("open-design").classList.contains("Mui-selected"),
        "reopening shows a selected hidden project",
      );
      searchFor("unrelated");
      check(
        item("integration/open-design").classList.contains("Mui-selected"),
        "a selected hidden row remains visible during search",
      );
    }
    container.style.width = "360px";
    flushSync(() => root.render(<DirectoryHarness />));
    click('[role="combobox"]');
    await settle();
    check(
      !document.querySelector('[role="menu"]')?.textContent?.includes(
        "Global",
      ) &&
        container.querySelector<HTMLInputElement>('[role="combobox"]')
            ?.value === "",
      "Optional directory starts blank with no synthetic Global row",
    );
    click('[role="menuitem"]', "Work");
    await settle();
    click('[data-current-directory="true"]', "Work");
    await closed();
    check(
      selections.at(-1) === "work",
      "A Sessions directory itself is selectable",
    );
    click('[role="combobox"]');
    await settle();
    check(
      item("Work").classList.contains("Mui-selected") && item("Nested"),
      "Selected directory opens its own branch",
    );
    click('[role="menuitem"]', "Nested");
    await closed();
    click('[role="combobox"]');
    await settle();
    check(
      item("Nested").classList.contains("Mui-selected"),
      "Selected nested directory is revealed",
    );
    click("button", "Clear selection");
    await closed();
    check(
      selections.at(-1) === "" &&
        container.querySelector<HTMLInputElement>('[role="combobox"]')
            ?.value === "",
      "Popup clear returns to a genuinely empty directory",
    );
    click('[role="combobox"]');
    await settle();
    click('[role="menuitem"]', "Work");
    await settle();
    click('[role="menuitem"]', "Nested");
    await closed();
    click('button[aria-label="Clear Sessions directory (optional)"]');
    check(
      selections.at(-1) === "" && !document.querySelector('[role="menu"]'),
      "Field clear empties selection without opening the dropdown",
    );
    function CockpitHarness() {
      const [value, setValue] = useState("other-id");
      const { theme } = useThemeMode();
      return (
        <SurfaceContext.Provider value={classifySurface({
          finePointer: true, hover: true, tabletWidth: false, touchCapable: false, desktopHost: true,
        })}>
          <ThemeProvider theme={theme}>
            <WorkspacePicker cockpit label="Project" clearable entries={entries} value={value}
              onChange={(id) => { selections.push(id); setValue(id); }} />
          </ThemeProvider>
        </SurfaceContext.Provider>
      );
    }
    // Exercise the same read-only input and popup, now inside Desktop Create.
    flushSync(() => root.render(<CockpitHarness />));
    assertCreateFieldChrome(container, true);
    const trigger = container.querySelector<HTMLInputElement>('input[role="combobox"]')!;
    check(trigger.readOnly && container.querySelector("[data-ui-dropdown-caret]"), "Desktop read-only trigger and caret");
    trigger.focus();
    const press = (target: Element, key: string, code: string, ctrlKey = false) =>
      flushSync(() => target.dispatchEvent(new KeyboardEvent("keydown", {
        key, code, ctrlKey, bubbles: true, cancelable: true,
      })));
    press(trigger, "Enter", "Enter");
    await settle();
    const search = document.querySelector<HTMLInputElement>('input[aria-label="Search projects"]')!;
    check(search && document.activeElement === search, "Desktop Enter opens the in-place picker at search");
    searchFor("Project root");
    check(item("hawk/columbus/cowboy"), "Desktop search finds the nested project");
    press(search, "l", "KeyL", true);
    await closed();
    check(selections.at(-1) === "child-id" && trigger.value === "hawk/columbus/cowboy", "Desktop Control-L commits the project");
    click('button[aria-label="Clear Project"]');
    check(selections.at(-1) === "" && !document.querySelector('[role="menu"]'), "Desktop compact clear remains a separate action");
    return [
      "default hierarchy",
      "parent browsing preserves selection",
      "current parent has a distinct outlined surface",
      "explicit parent and child choices close the picker",
      "keyboard browsing preserves selection",
      "flat full paths",
      "saved preference",
      "project hierarchy independent of old directory preference",
      "cross-Machine project search by source path",
      "hidden project tree, search, selection and reveal at phone and desktop widths",
      "optional Sessions directory: blank, real directories only, parent/child reveal and clear in field/popup; Desktop Create inset field, keyboard selection and clear",
    ];
  } finally {
    flushSync(() => root.unmount());
    container.remove();
    localStorage.removeItem("cowboy.workspaceHierarchy");
    localStorage.removeItem("cowboy.projectHierarchy");
    localStorage.removeItem("cowboy.sessionDirectoryHierarchy");
  }
}
