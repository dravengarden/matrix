import { ProductAuthGate } from "./auth/ProductAuthGate";
import { DesktopCommandProvider } from "./desktop/commands/DesktopCommandProvider";
import { DesktopWorkspaceProvider } from "./desktop/DesktopWorkspaceController";
import { StrictMode } from "react";
import { SessionDestinationTree } from "./SessionDestinationTree";
import type { SessionMeta } from "./protocol";
import { MobileApp } from "./mobile/MobileApp";
import { openMobileProduct } from "./mobile/appPagerMotion";
import { AppErrorBoundary } from "./AppErrorBoundary";
import { type QueuedMessage } from "./store";
import { App, CreateDialog } from "./App";
import { createRoot } from "react-dom/client";
import { flushSync } from "react-dom";
import { CssBaseline } from "@mui/material";
import { EditorView } from "@codemirror/view";
import { undo } from "@codemirror/commands";
import { BrowserProductTheme } from "./browserProductTheme";
import { SurfaceProvider } from "./surface/SurfaceProfile";
import { bindProductSyncPrincipal } from "./productSyncIdentity";
import { DraftWorkspace } from "./documents/DraftWorkspace";
import { draftRepository } from "./documents/store";
import { useDraftRoute } from "./documents/navigation";
import {
  type DraftDocument,
  draftMetadata,
  type DraftMutationArgs,
  expectedRevision,
  projectDraft,
} from "./documents/model";
import {
  activeEditorExtensionPort,
  closeEditorExtensions,
  openEditorExtensions,
} from "./editorExtensions/host";
import {
  EditorExtensionsCommand,
  EditorExtensionsDialog,
} from "./editorExtensions/EditorExtensionsDialog";
import { editorPluginHost } from "./editorPlugins/appHost";
import { DocumentNotifications } from "./documents/DocumentNotifications";
import { isMac } from "./platform";
import { managementEntryFixture } from "./providerManagement.fixture";
import codexProvider from "../../plugins/codex/provider.json";
import claudeProvider from "../../plugins/claude-code/provider.json";
import { useKeyboardInset } from "./keyboardInset";
import { getVimSetting, setVimSetting } from "./vimSetting";

/** Visible operable controls without any keyboard slot (FOCUS.md "Leader").
 *  A control counts as keyboard-reachable when it shows a keycap, declares
 *  aria-keyshortcuts, is a navigable list item (item verbs), lives inside an
 *  editor, or sits in a `data-desktop-shortcut-owner` whose one slot drives
 *  the whole group (the History/Explore toggle). */
export function shortcutAudit(root: Document): string[] {
  const covered = (element: HTMLElement): boolean => {
    const owner = element.closest("[data-desktop-shortcut-owner]");
    if (owner?.querySelector("[data-shortcut-state], kbd")) return true;
    // The compact Prompt toolbar omits duplicate caps. More formatting
    // exposes the format actions and the Files and Commands leader slots
    // own the insert cluster. The empty Agents dropdown is a native tab stop.
    return (
      (element.closest('[data-desktop-region="prompt.composer"]') !== null &&
        element.matches(
          '[data-composer-action="codeBlock"],[data-composer-action="quote"],[data-composer-action="heading"],[data-composer-action="slash"],[data-composer-action="reference"],[data-composer-action="attach"]',
        )) ||
      (element.matches('button[aria-label="Agents · No folded agents"]') && element.tabIndex === 0)
    );
  };
  const controls = [
    ...root.querySelectorAll<HTMLElement>(
      "button, [role=button], [role=tab], [role=menuitem], [role=switch], a[href]",
    ),
  ].filter((element) =>
    element.getClientRects().length > 0 &&
    !element.matches(":disabled, [aria-disabled=true]") &&
    !element.closest("[aria-hidden=true], .cm-editor, [data-desktop-item]") &&
    !element.querySelector("[data-shortcut-state], kbd") &&
    !element.closest("[data-shortcut-state]") &&
    !element.hasAttribute("aria-keyshortcuts") &&
    !covered(element)
  );
  return controls.map((element) => {
    const name = (element.getAttribute("aria-label") || element.title ||
      element.textContent || element.tagName).replace(/\s+/g, " ").trim()
      .slice(0, 60);
    const region = element.closest<HTMLElement>("[data-desktop-region]")
      ?.dataset.desktopRegion ??
      element.closest<HTMLElement>("[data-desktop-pane]")?.dataset.desktopPane ??
      (element.closest("[data-desktop-status-line]") ? "status-line" : "chrome");
    return `${region} :: ${name}`;
  });
}

/** Visible Desktop controls whose box or glyph keeps its size when the global
 *  font size changes (the reading settings scale the root font). Every
 *  control must grow with it; a fixed pixel height or a native button's fixed
 *  13.33px font leaves text and glyphs one size at every scale. */
export async function fontScaleAudit(
  root: Document,
  settle: () => Promise<void>,
): Promise<string[]> {
  const html = root.documentElement;
  const previousSize = html.style.fontSize;
  const previousScale = html.style.getPropertyValue("--cowboy-font-scale");
  const controls = [
    ...root.querySelectorAll<HTMLElement>(
      "button, [role=button], [role=tab], [role=menuitem], a[href]",
    ),
  ].filter((element) =>
    element.getClientRects().length > 0 &&
    !element.closest("[aria-hidden=true], .cm-editor")
  );
  const measure = (element: HTMLElement) => {
    const glyph = element.querySelector("svg")?.getBoundingClientRect().height ?? null;
    return { height: element.getBoundingClientRect().height, glyph };
  };
  const scaleTo = async (scale: number): Promise<void> => {
    html.style.fontSize = `${String(scale * 100)}%`;
    html.style.setProperty("--cowboy-font-scale", String(scale));
    await settle();
  };
  try {
    await scaleTo(1);
    const base = controls.map(measure);
    await scaleTo(1.5);
    return controls.flatMap((element, index) => {
      const before = base[index]!;
      const after = measure(element);
      if (before.height === 0 || after.height === 0) return [];
      const fixedBox = after.height / before.height < 1.2;
      const fixedGlyph = before.glyph !== null && after.glyph !== null &&
        after.glyph / before.glyph < 1.2;
      if (!fixedBox && !fixedGlyph) return [];
      const name = (element.getAttribute("aria-label") || element.textContent ||
        element.tagName).replace(/\s+/g, " ").trim().slice(0, 50);
      const region = element.closest<HTMLElement>("[data-desktop-region]")
        ?.dataset.desktopRegion ??
        element.closest<HTMLElement>("[data-desktop-pane]")?.dataset.desktopPane ??
        "chrome";
      return [`${region} :: ${name} (${fixedBox ? "box" : "glyph"})`];
    });
  } finally {
    html.style.fontSize = previousSize;
    if (previousScale) html.style.setProperty("--cowboy-font-scale", previousScale);
    else html.style.removeProperty("--cowboy-font-scale");
    await settle();
  }
}

function check(value: unknown, message: string): asserts value {
  if (!value) throw new Error(message);
}
const tick = (ms = 60) =>
  new Promise<void>((resolve) => setTimeout(resolve, ms));
async function until(predicate: () => boolean, label: string): Promise<void> {
  for (let i = 0; i < 120; i++) {
    if (predicate()) return;
    await tick();
  }
  throw new Error(
    `Timed out: ${label}; ${
      document.body.textContent?.slice(-1200)
    }; hash=${location.hash}`,
  );
}
function button(label: string): HTMLElement {
  const element = [
    ...document.querySelectorAll<HTMLElement>("button,[role=button]"),
  ].find((item) =>
    item.getClientRects().length &&
    (item.getAttribute("aria-label") === label ||
      item.textContent?.trim() === label ||
      (label.startsWith("Create ") &&
        item.textContent?.trim().startsWith(label)))
  );
  check(element, `Missing button: ${label}`);
  return element;
}

/** Real Draft workspace, shared editor/extension host and dataset-owned IndexedDB.
 * Only remote HTTP is a fixture. Native keyboard acceptance is a separate run. */
export async function runDraftDocumentsBrowserConformance(
  nativeMode = false,
): Promise<string[]> {
  const originalVim = getVimSetting();
  const originalFetch = globalThis.fetch;
  const originalWebSocket = globalThis.WebSocket;
  const device = (globalThis as unknown as {
    CowboyDeviceProof: { proof: (url: string) => Promise<string> };
  }).CowboyDeviceProof;
  const originalProof = device.proof;
  device.proof = () => Promise.resolve("isolated-fixture");
  let socket: FixtureSocket | undefined;
  function connectSocket(opened: FixtureSocket): void {
    socket = opened;
  }
  let sharedFolder = "";
  let copied: (QueuedMessage & { content: unknown })[] = [];
  let queueVersion = 0;
  class FixtureSocket {
    static OPEN = 1;
    static CONNECTING = 0;
    static CLOSED = 3;
    readyState = 1;
    protocol = "cowboy-sync-v1";
    onopen: (() => void) | null = null;
    onmessage: ((event: { data: string }) => void) | null = null;
    onclose: (() => void) | null = null;
    onerror = null;
    constructor() {
      connectSocket(this);
      setTimeout(() => {
        this.onopen?.();
        this.publish({
          type: "sessions",
          sessions: nativeMode
            ? [{
              id: "native-session",
              title: "Session",
              provider: "codex",
              cwd: "/fixture",
              status: "running",
            }]
            : [],
        });
        this.publish({
          type: "sync_patch",
          state: "folders",
          version: 0,
          value: {
            folders: [{
              id: sharedFolder,
              name: "Research",
              parent: null,
              project: null,
              position: 0,
            }],
            placement: {},
          },
          confirmed: [],
          resync: true,
        });
        this.publish({
          type: "sync_patch",
          state: "workspace-order",
          version: 0,
          value: [],
          confirmed: [],
          resync: true,
        });
        this.publish({ type: "bootstrap_complete" });
      }, 20);
    }
    publish(message: unknown) {
      this.onmessage?.({ data: JSON.stringify(message) });
    }
    send(data: string) {
      const command = JSON.parse(data);
      if (command.type === "add_draft") {
        copied.push({
          id: `server-${command.cmid}`,
          cmid: command.cmid,
          text: command.text,
          attachments: [],
          content: command.content,
        });
        setTimeout(
          () =>
            this.publish({
              type: "sync_patch",
              state: `queue:${command.session_id}`,
              version: ++queueVersion,
              value: { queue: [], drafts: copied, inFlight: [] },
              confirmed: [command.cmid],
            }),
          10,
        );
      }
    }
    close() {
      this.readyState = 3;
    }
  }
  globalThis.WebSocket = FixtureSocket as unknown as typeof WebSocket;
  const originalMatchMedia = globalThis.matchMedia;
  // Headless Firefox defaults to pointer:none. Exercise the actual Desktop
  // product branch while keeping the real viewport/theme media queries.
  let touchCreate = false;
  globalThis.matchMedia = (query) => {
    const pointer = query.includes("(pointer: fine)") ||
      query.includes("(hover: hover)");
    const coarse = query.includes("(any-pointer: coarse)");
    if (touchCreate && /max-width: (599|1199)/.test(query)) {
      return {
        ...originalMatchMedia.call(globalThis, query),
        matches: true,
        addListener() {},
        removeListener() {},
        addEventListener() {},
        removeEventListener() {},
      };
    }
    if (!pointer && !coarse) return originalMatchMedia.call(globalThis, query);
    return {
      matches: touchCreate ? coarse : pointer,
      media: query,
      onchange: null,
      addListener() {},
      removeListener() {},
      addEventListener() {},
      removeEventListener() {},
      dispatchEvent: () => true,
    };
  };

  const originalFont = document.documentElement.style.fontSize;
  const server = new Map<string, DraftDocument>();
  const operations = new Set<string>();
  let offline = false;
  check(bindProductSyncPrincipal("draft-fixture"), "fixture principal bound");
  globalThis.fetch = (input, init) => {
    const path = String(input);
    if (!path.startsWith("/api/")) return originalFetch(input, init);
    if (offline) return Promise.reject(new Error("Fixture offline"));
    if (path === "/api/auth/status") {
      return Promise.resolve(Response.json({
        setup_required: false,
        registration: { enabled: false, mode: "disabled", accepts_registration: false },
        providers: [],
        host_plugins: [],
        me: { account: "Draft fixture", user_id: "draft-fixture", role: "owner", auth_enabled: false },
      }));
    }
    if (path === "/api/sync/dataset") {
      return Promise.resolve(Response.json({
        schema: "dravengarden.cowboy.product-sync-dataset/v1",
        dataset_id: `dataset-${"a".repeat(64)}`,
        user_id: "draft-fixture",
        database_version: 2,
        outbox_contract: "atomic-delta-v1",
      }));
    }
    if (path.includes("/draft-copies/") && init?.method === "DELETE") {
      copied = copied.filter((row) => row.cmid !== path.split("/").at(-1));
      socket?.publish({
        type: "sync_patch",
        state: "queue:integrated-session",
        version: ++queueVersion,
        value: { queue: [], drafts: copied, inFlight: [] },
        confirmed: [],
      });
      return Promise.resolve(new Response(null, { status: 204 }));
    }
    if (path.endsWith("/bootstrap")) {
      const session = path.split("/")[3]!;
      return Promise.resolve(Response.json({
        messages: [
          {
            type: "snapshot",
            session_id: session,
            events: [],
            reached_start: true,
          },
          {
            type: "sync_patch",
            state: `queue:${session}`,
            version: queueVersion,
            value: { queue: [], drafts: copied, inFlight: [] },
            confirmed: [],
            resync: true,
          },
        ],
      }));
    }
    if (path === "/api/plugins") {
      // Rows show the installed Providers' real marks, as in production, so
      // the font-size audits measure them beside the session title.
      return Promise.resolve(Response.json({
        providers: [codexProvider, claudeProvider].map((source) => {
          const entry = managementEntryFixture(source.id);
          const icon = entry.manifest.ui.assets.find((asset) =>
            asset.id === entry.manifest.display.icon_asset
          )!;
          icon.content = {
            kind: "vector_path",
            view_box: source.display.mark_view_box,
            path: source.display.mark_path,
          };
          entry.manifest.display.accent = source.display.accent;
          entry.manifest.display.name = source.display.name;
          entry.publisher = entry.manifest.publisher;
          return entry;
        }),
        authentications: [],
        authentication_executors: [],
      }));
    }
    if (path === "/api/drafts") {
      return Promise.resolve(
        Response.json({ entries: [...server.values()].map(draftMetadata) }),
      );
    }
    if (path === "/api/drafts/mutations") {
      const args = JSON.parse(String(init?.body)) as DraftMutationArgs & {
        operation_id: string;
      };
      const old = server.get(args.document_id) ?? null;
      if (operations.has(args.operation_id)) {
        return Promise.resolve(Response.json(old));
      }
      if (expectedRevision(old, args.change) !== args.expected_revision) {
        return Promise.resolve(
          Response.json({
            current: old,
            error:
              "This draft changed elsewhere. Your local version has been kept.",
          }, { status: 409 }),
        );
      }
      const next = projectDraft(old, { ...args, authored_at_ms: Date.now() })!;
      server.set(next.id, next);
      operations.add(args.operation_id);
      return Promise.resolve(Response.json(next));
    }
    if (path.endsWith("/history")) return Promise.resolve(Response.json([]));
    const row = server.get(path.split("/").at(-1)!);
    return Promise.resolve(
      row ? Response.json(row) : Response.json({}, { status: 404 }),
    );
  };
  const container = document.createElement("div");
  container.style.cssText = "width:1200px;height:800px;position:relative";
  document.body.append(container);
  const root = createRoot(container);
  const results: string[] = [];
  let scenarioFailed = false;
  const repo = draftRepository();
  function Harness() {
    const route = useDraftRoute();
    return (
      <>
        <DraftWorkspace id={route.id} />
        <EditorExtensionsDialog />
        <DocumentNotifications />
      </>
    );
  }
  try {
    if (nativeMode) globalThis.matchMedia = originalMatchMedia;
    await repo.start();
    const folder = await repo.create("Research", null, "folder");
    sharedFolder = folder;
    // Store bootstrap can connect before the async repository creates Research.
    // Publish the final fixture folder identity rather than relying on timer order.
    socket?.publish({
      type: "sync_patch",
      state: "folders",
      version: 1,
      value: {
        folders: [{
          id: folder,
          name: "Research",
          parent: null,
          project: null,
          position: 0,
        }],
        placement: {},
      },
      confirmed: [],
      resync: true,
    });
    if (nativeMode) {
      // main.tsx owns this hook in production; the isolated native fixture
      // must mount it too, including its document-focus-reveal guard.
      function NativeApp() {
        useKeyboardInset();
        return <MobileApp themeMode="light" onSetThemeMode={() => {}} />;
      }
      const id = await repo.create("Native Draft", folder, "document", "");
      globalThis.location.hash = `drafts/${id}`;
      container.style.cssText = "height:100dvh;width:100%;position:relative";
      document.body.style.margin = "0";
      for (const element of [document.documentElement, document.body]) {
        element.style.height = "100%";
        element.style.overflow = "hidden";
      }
      document.documentElement.style.setProperty(
        "--cowboy-system-top-clearance", "env(safe-area-inset-top, 0px)",
      );
      root.render(
        <SurfaceProvider>
          <BrowserProductTheme>
            <CssBaseline />
            <AppErrorBoundary>
              <NativeApp />
            </AppErrorBoundary>
            <DocumentNotifications />
          </BrowserProductTheme>
        </SurfaceProvider>,
      );
      const events: { type: string; data: string | null }[] = [];
      for (
        const type of [
          "compositionstart",
          "compositionupdate",
          "compositionend",
          "beforeinput",
        ]
      ) {
        document.addEventListener(type, (event) => {
          events.push({ type, data: (event as InputEvent).data ?? null });
          if (events.length > 120) events.shift();
        });
      }
      setInterval(() => {
        const draft = repo.document(id).get().document;
        const input = document.querySelector<HTMLTextAreaElement>(
          "textarea[data-mobile-native-textarea]",
        );
        const bridge = (globalThis as unknown as {
          webkit?: {
            messageHandlers: {
              report: { postMessage: (value: unknown) => void };
            };
          };
        }).webkit;
        bridge?.messageHandlers.report.postMessage({
          value: input?.value ?? draft?.body,
          saved: draft?.body,
          native: !!input,
          context: activeEditorExtensionPort()?.context,
          hash: location.hash,
          focus: document.activeElement === input,
          selection: input
            ? { anchor: input.selectionStart, head: input.selectionEnd }
            : null,
          events,
          product: document.querySelector("[data-mobile-product]")
            ?.getAttribute("data-mobile-product"),
          sidebarRows: document.querySelectorAll("[data-desktop-item]").length,
        });
      }, 200);
      await new Promise<void>(() => {});
    }
    // This fixture exercises the non-Vim modal cursor and direct Draft keys.
    // Vim ownership is exercised by the Composer and trusted Draft fixtures.
    setVimSetting(false);
    // Session and Folder remain; the independent-document variant is retired.
    for (const touch of [false, true]) {
      touchCreate = touch;
      let closed = false;
      const countBefore = repo.get().entries.length;
      flushSync(() =>
        root.render(
          <StrictMode>
            <SurfaceProvider>
              <BrowserProductTheme>
                <CssBaseline />
                <DesktopWorkspaceProvider>
                  <DesktopCommandProvider>
                    <CreateDialog
                      initialFolder={folder}
                      open
                      onClose={() => { closed = true; }}
                      onCreated={() => { throw new Error("No Machine is available"); }}
                    />
                  </DesktopCommandProvider>
                </DesktopWorkspaceProvider>
              </BrowserProductTheme>
            </SurfaceProvider>
          </StrictMode>,
        )
      );
      await tick(180);
      const tabs = () => [...document.querySelectorAll<HTMLElement>("[role=tab]")];
      check(tabs().map(el => el.getAttribute("aria-label")).join(",") === "Session,Folder",
        "Create offers only Session and Folder");
      check(button("Create session").hasAttribute("disabled"), "No Machine disables Session creation");
      const title = document.querySelector<HTMLInputElement>("input");
      check(title, "Session title field");
      if (!touch) {
        const press = (target: Element, code: string, init: KeyboardEventInit = {}) =>
          target.dispatchEvent(new KeyboardEvent("keydown", {
            code, key: "Process", bubbles: true, cancelable: true, ...init,
          }));
        const selected = () => document.querySelector("[role=tab][aria-selected=true]")?.getAttribute("aria-label");
        check(document.activeElement === title, "Create opens on title");
        press(title, "Escape", { key: "Escape", isComposing: true });
        await tick();
        check(!closed && document.activeElement === title, "IME owns Escape");
        press(title, "Escape", { key: "Escape" });
        await tick();
        const cursor = () => document.activeElement as HTMLElement;
        check(cursor().hasAttribute("data-desktop-field-cursor"), "Escape leaves Insert for Normal");
        check(document.querySelectorAll("[role=tab] [data-shortcut-state='available']").length === 2,
          "Normal lights only the two live types");
        press(cursor(), "Digit2");
        await tick();
        check(selected() === "Folder", "2 selects Folder");
        press(cursor(), "KeyH");
        await tick();
        check(selected() === "Session", "h returns to Session");
        press(cursor(), "KeyL");
        await tick();
        check(selected() === "Folder", "l returns to Folder");
        press(cursor(), "KeyK");
        await tick();
        check(cursor().getAttribute("aria-label") === "Folder", "k moves to the selected tab");
        press(cursor(), "Digit1");
        await tick();
        check(selected() === "Session", "1 selects Session");
      }
      tabs().find(el => el.getAttribute("aria-label") === "Folder")!.click();
      await tick();
      check(button("Create folder").hasAttribute("disabled"), "New folder still requires a name");
      const name = document.querySelector<HTMLInputElement>("input");
      check(name, "Folder name field");
      const setter = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!;
      setter.call(name, "Fixture folder");
      name.dispatchEvent(new Event("input", { bubbles: true }));
      await tick();
      check(!button("Create folder").hasAttribute("disabled"), "Folder creation remains available");
      name.dispatchEvent(new KeyboardEvent("keydown", {
        key: "Enter", ctrlKey: true, metaKey: true, isComposing: true, bubbles: true,
      }));
      await tick();
      check(!closed && repo.get().entries.length === countBefore, "IME never creates a document or closes Create");
      flushSync(() => root.render(<></>));
      await tick();
    }
    touchCreate = false;
    results.push("Desktop and touch Create omit Draft, retain Session/Folder and native title keyboard grammar");
    const id = await repo.create(
      "独立笔记",
      folder,
      "document",
      "# Heading\n\n你好 🌏\n",
    );
    await repo.document(id).whenSynced();
    globalThis.location.hash = `drafts/${id}`;
    flushSync(() =>
      root.render(
        <StrictMode>
          <SurfaceProvider>
            <BrowserProductTheme>
              <CssBaseline />
              <Harness />
            </BrowserProductTheme>
          </SurfaceProvider>
        </StrictMode>,
      )
    );
    await until(
      () => activeEditorExtensionPort()?.context.kind === "document",
      "shared editor registered after StrictMode",
    );
    check(
      container.querySelector(".cm-editor"),
      "Actual shared CodeMirror editor",
    );
    check(
      !container.querySelector("[data-machine-setup-gate], [data-code-pane]"),
      "No Machine or Code surface",
    );
    const row = container.querySelector<HTMLElement>("[role=treeitem]");
    check(row, "Draft tree is present");
    for (
      const modifiers of [{ ctrlKey: true }, { metaKey: true }, {
        altKey: true,
      }]
    ) {
      const key = new KeyboardEvent("keydown", {
        key: "j",
        bubbles: true,
        cancelable: true,
        ...modifiers,
      });
      row.dispatchEvent(key);
      check(!key.defaultPrevented, "Tree preserves modified browser shortcuts");
    }
    const port = activeEditorExtensionPort()!;
    check(
      port.context.surface === "desktop",
      "Actual Desktop surface is under test",
    );
    check(
      port.context.id === id && port.read().text.includes("你好 🌏"),
      "Independent document identity/text",
    );
    check(port.replaceSelection("中文输入 📝\n", port.read()), "Edit accepted");
    await until(
      () => server.get(id)?.body.includes("中文输入 📝") === true,
      "authored unicode persisted",
    );
    results.push(
      "Independent machine-free Draft mounts the actual shared editor under StrictMode and persists Unicode through IndexedDB",
    );

    // L44: extensions are reached through the Draft header document menu.
    button("Document menu").click();
    await until(() => [...document.querySelectorAll('[role="menuitem"]')].some((item) => item.textContent?.includes("Editor extensions")), "Document menu offers editor extensions");
    [...document.querySelectorAll<HTMLElement>('[role="menuitem"]')].find((item) => item.textContent?.includes("Editor extensions"))!.click();
    await until(
      () =>
        [...document.querySelectorAll("[role=button]")].some((e) =>
          e.textContent === "Plan"
        ),
      "extension commands",
    );
    button("Plan").click();
    await until(
      () => port.read().text.includes("## Verification"),
      "template insertion",
    );
    const content = container.querySelector<HTMLElement>(".cm-content")!;
    const view = EditorView.findFromDOM(content)!;
    check(undo(view), "Template uses normal editor undo");
    check(
      !port.read().text.includes("## Verification"),
      "Undo restores exact pre-template document",
    );
    content.dispatchEvent(
      new CompositionEvent("compositionstart", {
        bubbles: true,
        data: "zhong",
      }),
    );
    check(
      !port.replaceSelection("forbidden", port.read()),
      "Plugin is fenced during native composition",
    );
    content.dispatchEvent(
      new CompositionEvent("compositionend", { bubbles: true, data: "" }),
    );
    await tick(150);
    results.push(
      "Shared template plugin preserves editor undo and refuses composition-time writes",
    );

    button("Move draft").click();
    await tick();
    const top = document.querySelector<HTMLElement>('[role="option"][data-folder-pick=""]');
    check(top && top.textContent?.includes("Drafts · top level"), "Explicit no-directory destination");
    top.click();
    await until(
      () => server.get(id)?.parent_id === null,
      "move to root committed",
    );
    check(
      server.get(id)?.body.includes("中文输入"),
      "Moving preserves content",
    );
    results.push(
      "Directory picker moves documents to top level without changing their content or identity",
    );

    offline = true;
    check(
      port.replaceSelection("离线保存\n", port.read()),
      "Offline edit accepted",
    );
    await until(
      () => repo.document(id).get().phase === "local",
      "durable offline state",
    );
    check(
      repo.document(id).get().document?.body.includes("离线保存"),
      "Offline authored branch retained",
    );
    offline = false;
    await repo.document(id).retry();
    await repo.document(id).whenSynced();
    check(server.get(id)?.body.includes("离线保存"), "Offline outbox replayed");
    results.push(
      "Browser IndexedDB retains offline edits and replays them on reconnect",
    );

    const before = server.get(id)!;
    server.set(id, {
      ...before,
      body: `Remote writer\n\n${before.body}`,
      revision: before.revision + 1,
      body_revision: before.body_revision + 1,
    });
    // Typed here before this device has seen the other writer.
    check(
      port.replaceSelection("My competing edit\n", port.read()),
      "Local edit while another device writes",
    );
    repo.announce({ [id]: draftMetadata(server.get(id)!) });
    await until(
      () =>
        server.get(id)?.body.includes("My competing edit") === true &&
        repo.document(id).get().phase === "saved",
      "concurrent edits merged",
    );
    check(
      server.get(id)?.body.startsWith("Remote writer") &&
        port.read().text === server.get(id)?.body,
      "Both writers survive in the server and the open editor",
    );
    check(
      !document.body.textContent?.includes("changed elsewhere"),
      "Merging shows no conflict banner",
    );
    results.push(
      "Concurrent writers merge into the open editor without a conflict or copy",
    );

    const recovered = activeEditorExtensionPort()!;
    const longText = Array.from(
      { length: 1500 },
      (_, i) => `Paragraph ${i}: Markdown 中文 content, no layout widgets.\n\n`,
    ).join("");
    recovered.reveal(0);
    const began = performance.now();
    check(
      recovered.replaceSelection(longText, recovered.read()),
      "Long document insertion",
    );
    await tick();
    const duration = performance.now() - began;
    check(
      container.querySelectorAll(".cm-line").length < 300,
      "Long document keeps viewport rendering",
    );
    check(
      duration < 5000,
      `Long document update took ${duration.toFixed(0)}ms`,
    );
    results.push(
      `Long Markdown stays viewport-rendered (${longText.length} characters; insertion ${
        duration.toFixed(0)
      }ms in this browser)`,
    );

    for (const font of [8, 10.4, 16, 24, 32]) {
      for (const width of [320, 600, 960, 1440]) {
        document.documentElement.style.fontSize = `${font}px`;
        container.style.width = `${width}px`;
        await tick(100);
        const workspace = container.querySelector<HTMLElement>(
          "[data-draft-workspace]",
        )!;
        check(
          workspace.scrollWidth <= workspace.clientWidth + 1,
          `Workspace overflow at ${width}px/${font}px: ${workspace.scrollWidth}`,
        );
        for (
          const action of container.querySelectorAll<HTMLElement>(
            "button[data-draft-tool]",
          )
        ) {
          if (!action.getClientRects().length) continue;
          const icon = action.querySelector("svg")!;
          const style = getComputedStyle(action);
          check(
            icon.getBoundingClientRect().width + parseFloat(style.paddingLeft) +
                parseFloat(style.paddingRight) <=
              action.getBoundingClientRect().width + 1,
            "Desktop toolbar icon and padding follow the global font size",
          );
        }
        for (
          const label of [
            "Recovery history",
            "Export Markdown",
            "Attach file",
          ]
        ) {
          const button = container.querySelector<HTMLElement>(
            `button.MuiIconButton-root[aria-label="${label}"]`,
          )!;
          if (!button?.getClientRects().length) continue;
          const svg = button.querySelector("svg")!;
          check(
            Math.abs(button.getBoundingClientRect().width - 2.25 * font) < 1,
            `${label} target scales with root font`,
          );
          check(
            Math.abs(svg.getBoundingClientRect().width - 1.5 * font) < 1,
            `${label} glyph scales with root font`,
          );
        }
        const formatBar = container.querySelector<HTMLElement>(
          "[data-desktop-draft-header-toolbar]",
        )!;
        check(
          formatBar && !container.querySelector("[data-draft-format-toolbar]") &&
            formatBar.scrollWidth <= formatBar.clientWidth + 1,
          "V4 Draft header controls wrap without the retired bottom format bar",
        );
        const editor = container.querySelector<HTMLElement>(".cm-editor")!;
        const scroller = editor.querySelector<HTMLElement>(".cm-scroller")!;
        // A Markdown line may wrap many times at this width. Measure the
        // visual line height so the check reflects space for actual text.
        const lineHeight = EditorView.findFromDOM(editor)!.defaultLineHeight;
        const visibleHeight = scroller.clientHeight;
        check(
          lineHeight > 0 && visibleHeight >= 3 * lineHeight,
          `Editing canvas fits three text lines at ${width}px/${font}px: ${visibleHeight}px / ${lineHeight}px`,
        );
      }
    }
    results.push(
      "Actual Desktop workspace, tabs and toolbar fit 320–1440px at 8–32px fonts; modified browser shortcuts are preserved",
    );
    await repo.document(recovered.context.id).whenSynced();
    flushSync(() => root.unmount());
    check(
      !recovered.replaceSelection("late plugin", recovered.read()),
      "Unmounted editor rejects stale extension write",
    );
    results.push(
      "Unmount revokes old plugin editor authority and keeps the saved document",
    );
    document.documentElement.style.fontSize = "16px";
    const destinations = createRoot(container);
    let chosen = "";
    const destinationSessions: SessionMeta[] = [
      {
        id: "tree-first",
        title: "Same title",
        provider: "codex",
        cwd: "/first",
        status: "running",
      },
      {
        id: "tree-second",
        title: "Same title",
        provider: "codex",
        cwd: "/second",
        status: "running",
      },
      {
        id: "tree-root",
        title: "Root Session",
        provider: "codex",
        cwd: "/root",
        status: "running",
      },
      {
        id: "tree-other",
        title: "Other Session",
        provider: "codex",
        cwd: "/other",
        status: "running",
      },
      {
        id: "tree-system",
        title: "System",
        provider: "codex",
        cwd: "/system",
        status: "running",
        system: true,
      },
    ];
    const renderDestinations = (busy = false) =>
      flushSync(() =>
        destinations.render(
          <SurfaceProvider>
            <BrowserProductTheme>
              <CssBaseline />
              <SessionDestinationTree
                sessions={destinationSessions}
                folders={{
                  folders: [
                    {
                      id: "tree-parent",
                      name: "Parent",
                      parent: null,
                      position: 0,
                      project: null,
                    },
                    {
                      id: "tree-child",
                      name: "Child",
                      parent: "tree-parent",
                      position: 0,
                      project: null,
                    },
                    {
                      id: "tree-sibling",
                      name: "Sibling",
                      parent: null,
                      position: 1,
                      project: null,
                    },
                  ],
                  placement: {
                    "tree-first": "tree-child",
                    "tree-second": "tree-child",
                    "tree-other": "tree-sibling",
                  },
                }}
                order={["session:tree-second", "session:tree-first"]}
                initialFolder="tree-child"
                busy={busy}
                onPick={(session) => {
                  chosen = session.id;
                }}
              />
            </BrowserProductTheme>
          </SurfaceProvider>,
        )
      );
    renderDestinations();
    await tick();
    const destinationFolder = (id: string) =>
      container.querySelector<HTMLElement>(
        `[data-session-destination-folder="${id}"]`,
      )!;
    const destinationSession = (id: string) =>
      container.querySelector<HTMLElement>(
        `[data-session-destination-session="${id}"]`,
      );
    check(
      destinationFolder("tree-parent").getAttribute("aria-expanded") ===
          "true" &&
        destinationFolder("tree-child").getAttribute("aria-expanded") ===
          "true",
      "Draft context opens both ancestor levels",
    );
    check(
      destinationFolder("tree-sibling").getAttribute("aria-expanded") ===
          "false" && !destinationSession("tree-other"),
      "Other directories start folded",
    );
    check(
      destinationSession("tree-root") && !destinationSession("tree-system"),
      "Top-level Sessions are available; system Sessions excluded",
    );
    check(
      [...container.querySelectorAll<HTMLElement>(
        "[data-session-destination-session]",
      )].slice(0, 2).map((row) => row.dataset.sessionDestinationSession)
        .join() === "tree-second,tree-first",
      "Shared workspace order distinguishes same-title Sessions by identity",
    );
    destinationFolder("tree-parent").click();
    await tick();
    check(
      !destinationSession("tree-first"),
      "Collapsing an ancestor hides descendant leaves without selecting anything",
    );
    const destinationSearch = container.querySelector<HTMLInputElement>(
      "input",
    )!;
    const searchDestination = async (value: string) => {
      Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!
        .call(destinationSearch, value);
      destinationSearch.dispatchEvent(new Event("input", { bubbles: true }));
      await tick();
    };
    await searchDestination("Child");
    check(
      destinationSession("tree-first") && !destinationSession("tree-root") &&
        !destinationFolder("tree-sibling"),
      "Search includes matching folder paths and their ancestors",
    );
    await searchDestination("");
    check(
      !destinationSession("tree-first") &&
        destinationFolder("tree-parent").getAttribute("aria-expanded") ===
          "false",
      "Clearing search restores local folds",
    );
    const destinationKey = (target: HTMLElement, key: string) =>
      target.dispatchEvent(
        new KeyboardEvent("keydown", { key, bubbles: true }),
      );
    destinationFolder("tree-parent").focus();
    destinationKey(destinationFolder("tree-parent"), "ArrowRight");
    await tick();
    destinationSession("tree-second")!.focus();
    destinationKey(destinationSession("tree-second")!, "ArrowLeft");
    check(
      document.activeElement === destinationFolder("tree-child"),
      "Left arrow moves from a Session to its parent folder",
    );
    destinationSession("tree-second")!.focus();
    destinationSession("tree-second")!.dispatchEvent(
      new KeyboardEvent("keydown", {
        bubbles: true,
        key: "Enter",
        isComposing: true,
        keyCode: 229,
      }),
    );
    check(!chosen, "IME Enter cannot select a Session");
    destinationSession("tree-second")!.click();
    check(
      chosen === "tree-second",
      "Same-title Session picks its exact identity",
    );
    renderDestinations(true);
    await tick();
    destinationSession("tree-first")!.click();
    check(chosen === "tree-second", "Busy copy blocks another selection");
    renderDestinations();
    await tick();
    for (const font of [8, 16, 24]) {
      document.documentElement.style.fontSize = `${font}px`;
      container.style.width = "320px";
      await tick();
      check(
        container.scrollWidth <= container.clientWidth + 1,
        "Tree fits narrow panes at global font sizes",
      );
    }
    destinations.unmount();
    results.push(
      "Session destinations use a shared ordered directory tree; context expansion, folds/search, root leaves, duplicate identities, keyboard/IME guards, busy selection and font fit pass",
    );
    document.documentElement.style.fontSize = "16px";
    // Keep the document from scrolling when Firefox focuses a control near the
    // bottom of the fixture. The product shell itself is viewport-bound.
    container.style.cssText =
      "width:1200px;height:min(800px,100dvh);position:fixed;top:0;left:0;display:flex";
    globalThis.location.hash = `drafts/${id}`;
    const integrated = createRoot(container);
    flushSync(() =>
      integrated.render(
        <StrictMode>
          <SurfaceProvider>
            <BrowserProductTheme>
              <CssBaseline />
              <ProductAuthGate>
                <AppErrorBoundary>
                  <DesktopWorkspaceProvider>
                    <DesktopCommandProvider>
                      <EditorExtensionsCommand />
                      <App
                        themeMode="light"
                        onSetThemeMode={() => {}}
                        surface="desktop"
                      />
                      <EditorExtensionsDialog />
                    </DesktopCommandProvider>
                  </DesktopWorkspaceProvider>
                </AppErrorBoundary>
              </ProductAuthGate>
              <DocumentNotifications />
            </BrowserProductTheme>
          </SurfaceProvider>
        </StrictMode>,
      )
    );
    await until(
      () => !!container.querySelector("[data-workspace-document]"),
      "Draft opens in the ordinary App",
    );
    await until(
      () => !!container.querySelector(`[data-desktop-item="draft:${id}"]`),
      "Draft appears in the shared folder tree",
    );
    check(
      ![...container.querySelectorAll("button")].some((item) =>
        item.textContent?.trim() === "Drafts"
      ),
      "No standalone Drafts mode entry",
    );
    const rail = container.querySelector(
      '[data-desktop-region="sessions.list"]',
    );
    check(rail, "Draft keeps the ordinary workspace sidebar mounted");
    await until(() => !!container.querySelector("[data-desktop-draft-toolbar]"), "Integrated Draft mounts keyboard-first Desktop controls");
    const originalScale = document.documentElement.style.getPropertyValue("--cowboy-font-scale");
    for (const size of [8, 16, 24, 32]) {
      document.documentElement.style.fontSize = `${size}px`;
      document.documentElement.style.setProperty("--cowboy-font-scale", String(size / 16));
      await tick();
      // The Navigator title action is replaced by the compact rail
      // under L82 when there is not room for a full sidebar.
      const create = container.querySelector<HTMLElement>("[data-desktop-create] button");
      const navigator = container.querySelector<HTMLElement>("[data-cockpit-navigator]");
      if (navigator?.hidden) {
        check(container.querySelector('button[aria-label^="Expand Sessions"]'), "Collapsed Navigator can reopen");
      } else {
        check(create && navigator, "Create sits in the Navigator title bar");
        check(create.getBoundingClientRect().right <= navigator.getBoundingClientRect().right + 1, `Navigator Create fits at ${size}px`);
      }
    }
    document.documentElement.style.fontSize = originalFont;
    if (originalScale) document.documentElement.style.setProperty("--cowboy-font-scale", originalScale);
    else document.documentElement.style.removeProperty("--cowboy-font-scale");
    const integratedBody = repo.document(id).get().document!.body;
    socket!.publish({
      type: "sessions",
      sessions: [{
        id: "integrated-session",
        title: "Real session row",
        provider: "codex",
        cwd: "/fixture",
        status: "running",
      }],
    });
    await until(
      () =>
        !!container.querySelector('[data-desktop-item="integrated-session"]'),
      "Mixed Session and Draft entries",
    );
    container.querySelector<HTMLElement>(
      '[data-desktop-item="integrated-session"]',
    )!.click();
    await until(
      () => !container.querySelector("[data-workspace-document]"),
      "Session selects the ordinary conversation",
    );
    check(
      container.querySelector('[data-desktop-region="sessions.list"]') === rail,
      "Switching types preserves the sidebar DOM and folds",
    );
    container.querySelector<HTMLElement>(`[data-desktop-item="draft:${id}"]`)!
      .click();
    await until(
      () => !!container.querySelector("[data-workspace-document]"),
      "Draft reopens in place",
    );
    await until(
      () => activeEditorExtensionPort()?.context.kind === "document",
      "Shared editor restored",
    );
    check(
      repo.document(id).get().document!.body === integratedBody,
      "Switching to Session and back preserves exact document content",
    );
    // Legacy documents remain visible but cannot be copied or sent to Sessions.
    const draftRow = container.querySelector<HTMLElement>(`[data-desktop-item="draft:${id}"]`)!;
    const sessionRow = container.querySelector<HTMLElement>('[data-desktop-item="integrated-session"]')!;
    const dataTransfer = new DataTransfer();
    dataTransfer.setData("application/x-cowboy-draft-document", id);
    sessionRow.dispatchEvent(new DragEvent("drop", { dataTransfer, bubbles: true, cancelable: true }));
    await tick();
    check(copied.length === 0 && repo.document(id).get().document!.body === integratedBody,
      "Dropping a legacy document on a session cannot create a parked prompt");
    check(draftRow.isConnected, "Legacy source remains in the sidebar");
    button("Document menu").click();
    await until(() => !!document.querySelector('[role="menu"]'), "Document menu");
    const menu = document.querySelector<HTMLElement>('[role="menu"]')!;
    check(!/copy to session|use in session|send to session/i.test(menu.textContent ?? ""),
      "Document menu no longer transfers drafts to sessions");
    await until(() => menu.contains(document.activeElement), "Document menu owns focus");
    document.activeElement!.dispatchEvent(new KeyboardEvent("keydown", {
      key: "Escape", code: "Escape", bubbles: true, cancelable: true,
    }));
    await until(() => !menu.isConnected, "Document menu closes before returning to the tree");
    // Space opens which-key. Double Space opens global fuzzy search.
    // The Sessions jump command labels the visible rows.
    {
      const press = (target: Element, key: string, code: string) =>
        flushSync(() =>
          target.dispatchEvent(
            new KeyboardEvent("keydown", {
              key,
              code,
              bubbles: true,
              cancelable: true,
            }),
          )
        );
      const row = container.querySelector<HTMLElement>(
        '[data-desktop-item="integrated-session"]',
      )!;
      row.focus();
      await tick();
      press(row, " ", "Space");
      await until(
        () => !!document.querySelector('[data-desktop-leader-menu="root"]'),
        `Space opens the which-key leader panel (leader=${document.documentElement.dataset.desktopLeader}, active=${document.activeElement?.outerHTML.slice(0,300)}, layers=${[...document.querySelectorAll('[data-ui-exclusive-layer],[role="dialog"],[role="menu"],[data-desktop-shortcut-scope="exclusive"]')].map(e=>e.outerHTML.slice(0,180)).join('|')})`,
      );
      check(
        document.querySelector('[data-leader-entry=" "]') &&
          document.querySelector('[data-leader-entry="n"]'),
        "which-key lists global fuzzy search and New",
      );
      press(row, " ", "Space");
      const palette = () => document.querySelector("[data-desktop-palette]");
      await until(() => !!palette()?.contains(document.activeElement), "␣␣ focuses global fuzzy search");
      press(document.activeElement!, "Escape", "Escape");
      await until(() => !palette(), "Global fuzzy search closes");
      row.focus();
      press(row, " ", "Space");
      press(row, "s", "KeyS");
      press(row, "j", "KeyJ");
      await until(
        () => !!document.querySelector('[data-desktop-leader-menu="sessions"]'),
        "␣SJ opens the visible Sessions switcher",
      );
      await until(
        () => !!row.querySelector("[data-session-jump-label]"),
        "Session rows show their switcher label",
      );
      const label = row.querySelector<HTMLElement>("[data-session-jump-label]")
        ?.dataset.sessionJumpLabel;
      check(
        label && /^[a-z]$/.test(label) &&
          document.querySelector(`[data-session-jump-entry="${label}"]`),
        "The session row and the switcher show the same letter label",
      );
      press(row, label, `Key${label.toUpperCase()}`);
      await until(
        () => !container.querySelector("[data-workspace-document]"),
        "Pressing the label opens that session",
      );
      check(
        !document.querySelector("[data-desktop-leader-menu]") &&
          !row.querySelector("[data-session-jump-label]"),
        "Labels and which-key disappear after the jump",
      );
      // Top bar actions run from anywhere through the ␣T group; no focus trip.
      await until(
        () =>
          !!document.querySelector("[data-desktop-topbar-action='usage']"),
        "The open session shows its Top bar",
      );
      // tools/cdp-shortcut-audit.ts: hold the integrated Desktop App with an
      // open session and publish every visible control that has no keyboard
      // slot, so missing shortcuts are found from the real DOM.
      if ((globalThis as { __cowboyShortcutAudit?: boolean }).__cowboyShortcutAudit) {
        (globalThis as { __cowboyShortcutAuditResult?: unknown })
          .__cowboyShortcutAuditResult = [
            ...shortcutAudit(document),
            ...(await fontScaleAudit(document, () => tick(150))).map((item) => "font size: " + item),
          ];
        // The trusted runner resizes to a full three-pane viewport for its
        // spatial motion checks. The isolated Firefox fixture stays fixed.
        container.style.width = "100vw";
        container.style.height = "100dvh";
        await new Promise<void>(() => {});
      }
      const unreachable = shortcutAudit(document);
      check(
        unreachable.length === 0,
        `Every visible Desktop control has a keyboard slot: ${unreachable.join("; ")}`,
      );
      const unscaled = await fontScaleAudit(document, () => tick(150));
      check(
        unscaled.length === 0,
        `Every visible Desktop control follows the global font size: ${unscaled.join("; ")}`,
      );
      check(
        document.querySelector("[data-desktop-topbar-action='usage'] kbd[aria-label='Space TU']"),
        "Top bar actions show one ␣T slot keycap",
      );
      row.focus();
      press(row, " ", "Space");
      press(row, "t", "KeyT");
      await until(
        () => !!document.querySelector('[data-desktop-leader-menu="group:t"]'),
        "␣T opens the Top bar group in which-key",
      );
      check(
        document.querySelector('[data-leader-entry="u"]') &&
          document.querySelector('[data-leader-entry="t"]'),
        "The group lists Usage and Focus Top Bar",
      );
      press(row, "u", "KeyU");
      const usageDialog = () =>
        [...document.querySelectorAll("[role=dialog]")].some((dialog) =>
          dialog.textContent?.includes("Provider usage, quota windows, Status Bar and cache")
        );
      await until(
        usageDialog,
        "␣TU opens Usage without focusing the Top bar first",
      );
      press(document.activeElement!, "Escape", "Escape");
      await until(() => !usageDialog(), "Usage closes");
      // Unified zero-layout-shift Desktop focus primitives across ALL regions:
      // Sessions, Prompt, Conversation, and Top Bar share ONE paint-only ::after
      // perimeter frame with strict single-focus ownership and 0px layout drift.
      {
        const navigator = container.querySelector<HTMLElement>("[data-cockpit-navigator]")!;
        if (navigator.hidden) {
          const expand = [...container.querySelectorAll<HTMLButtonElement>('button[aria-label^="Expand Sessions"]')].find(button => button.getClientRects().length)!;
          check(expand, "Narrow v4 window offers explicit Navigator expansion");
          expand.click();
          await until(() => !navigator.hidden, "Navigator reopens for focus geometry");
          await tick(150);
        }
        const regions = ["sessions.list", "prompt.composer", "conversation.transcript", "topbar.controls"] as const;
        const measureAll = () => regions.map((r) => {
          const el = container.querySelector<HTMLElement>(`[data-desktop-region="${r}"]`)!;
          const rect = el.getBoundingClientRect();
          return { r, x: Math.round(rect.left * 10), y: Math.round(rect.top * 10), w: Math.round(rect.width * 10), h: Math.round(rect.height * 10) };
        });
        const baseline = measureAll();
        // The cockpit uses pane headers and a paint-only focus perimeter.
        for (const pane of ["sessions", "prompt", "conversation"] as const) {
          check(
            !!container.querySelector(`[data-desktop-pane="${pane}"] > [data-desktop-pane-header]`),
            `${pane} renders its pane header`,
          );
        }
        // App-wide hairline & seam geometry: Row-1 top strip alignment, crisp
        // single 1px Sessions splitter (no double borderRight + ::after), and
        // aligned Prompt/Conversation pane header hairlines.
        const activityBar = container.querySelector<HTMLElement>("[data-desktop-sessions-activity-bar]");
        const tabStrip = container.querySelector<HTMLElement>("[data-desktop-tabs]");
        if (activityBar && tabStrip) {
          const leftBottom = activityBar.getBoundingClientRect().bottom;
          const rightBottom = tabStrip.getBoundingClientRect().bottom;
          check(
            Math.abs(leftBottom - rightBottom) <= 0.5,
            `Row-1 top hairlines align pixel-for-pixel (sessions=${leftBottom.toFixed(2)} vs tabs=${rightBottom.toFixed(2)})`,
          );
        }
        const sessionsPane = container.querySelector<HTMLElement>('[data-desktop-pane="sessions"]');
        const sessionsSplitter = container.querySelector<HTMLElement>('[data-desktop-splitter="sessions-prompt"]');
        if (sessionsPane && sessionsSplitter) {
          const borderRight = parseFloat(getComputedStyle(sessionsPane).borderRightWidth);
          const splitterWidth = sessionsSplitter.getBoundingClientRect().width;
          check(
            borderRight === 0 && Math.abs(splitterWidth - 1) <= 0.5,
            `Sessions seam is a single crisp 1px flex hairline (borderRight=${String(borderRight)}, splitter=${splitterWidth.toFixed(2)})`,
          );
        }
        const promptHead = container.querySelector<HTMLElement>('[data-desktop-pane="prompt"] > [data-desktop-pane-header]');
        const convHead = container.querySelector<HTMLElement>('[data-desktop-pane="conversation"] > [data-desktop-pane-header]');
        if (promptHead && convHead) {
          const promptBottom = promptHead.getBoundingClientRect().bottom;
          const convBottom = convHead.getBoundingClientRect().bottom;
          check(
            Math.abs(promptBottom - convBottom) <= 0.5,
            `Prompt and Conversation pane headers align pixel-for-pixel (${promptBottom.toFixed(2)} vs ${convBottom.toFixed(2)})`,
          );
        }
        const promptPaneEl = container.querySelector<HTMLElement>('[data-desktop-pane="prompt"]');
        const composerEl = container.querySelector<HTMLElement>('[data-desktop-region="prompt.composer"]');
        if (promptPaneEl && composerEl) {
          const paneBottom = promptPaneEl.getBoundingClientRect().bottom;
          const compBottom = composerEl.getBoundingClientRect().bottom;
          check(
            Math.abs(paneBottom - compBottom) <= 0.5,
            `Prompt composer sits flush to the bottom hairline with no dead gap (pane=${paneBottom.toFixed(2)} vs composer=${compBottom.toFixed(2)})`,
          );
        }
        const assertFocusInvariant = async (targetRegion: (typeof regions)[number]) => {
          const targetEl = container.querySelector<HTMLElement>(`[data-desktop-region="${targetRegion}"]`)!;
          if (targetRegion === "topbar.controls") {
            // Cockpit chrome is keyboard-focusable without stealing pane focus on a pointer press.
            press(document.activeElement!, " ", "Space");
            press(document.activeElement!, "t", "KeyT");
            press(document.activeElement!, "t", "KeyT");
          } else {
            targetEl.dispatchEvent(new PointerEvent("pointerdown", { bubbles: true, isPrimary: true, button: 0 }));
          }
          await until(
            () => targetEl.dataset.desktopFocused === "true",
            `focus moves to ${targetRegion}`,
          );
          await tick(40);
          const focusedAll = [...container.querySelectorAll<HTMLElement>('[data-desktop-region][data-desktop-focused="true"]')];
          check(
            focusedAll.length === 1 && focusedAll[0] === targetEl,
            `strict single-focus invariant on ${targetRegion} (count=${String(focusedAll.length)})`,
          );
          const promotedHost = targetRegion === "prompt.composer"
            ? container.querySelector<HTMLElement>('[data-desktop-pane="prompt"]')!
            : targetRegion === "conversation.transcript"
            ? container.querySelector<HTMLElement>('[data-desktop-pane="conversation"]')!
            : targetEl;
          const after = getComputedStyle(promotedHost, "::after");
          const sameBorderWidths =
            after.borderTopWidth === "1px" &&
            after.borderRightWidth === "1px" &&
            after.borderBottomWidth === "1px" &&
            after.borderLeftWidth === "1px";
          const sameBorderColors =
            after.borderLeftColor === after.borderRightColor &&
            after.borderTopColor === after.borderBottomColor &&
            after.borderLeftColor === after.borderTopColor &&
            after.borderLeftColor !== "rgba(0, 0, 0, 0)";
          check(
            targetRegion === "topbar.controls" && targetEl.hasAttribute("data-cockpit-topbar")
              ? after.boxShadow === "none"
              : sameBorderWidths && sameBorderColors && after.boxShadow !== "none" && after.boxShadow.includes("inset") && after.pointerEvents === "none",
            `${targetRegion} paints a symmetrical 1px ::after perimeter border + soft inset glow on ${promotedHost === targetEl ? "region" : "promoted pane"} (widths=${after.borderTopWidth}/${after.borderRightWidth}/${after.borderBottomWidth}/${after.borderLeftWidth}, color=${after.borderLeftColor}, shadow=${after.boxShadow})`,
          );
          if (promotedHost !== targetEl) {
            const innerAfter = getComputedStyle(targetEl, "::after");
            check(
              innerAfter.boxShadow === "none" && innerAfter.borderLeftColor === "rgba(0, 0, 0, 0)",
              `promoted ${targetRegion} clears inner ::after so no double seam sits under PaneHeader`,
            );
          }
          for (const other of regions) {
            if (other === targetRegion) continue;
            const otherEl = container.querySelector<HTMLElement>(`[data-desktop-region="${other}"]`)!;
            const otherHost = other === "prompt.composer"
              ? container.querySelector<HTMLElement>('[data-desktop-pane="prompt"]')!
              : other === "conversation.transcript"
              ? container.querySelector<HTMLElement>('[data-desktop-pane="conversation"]')!
              : otherEl;
            await until(
              () => {
                const cs = getComputedStyle(otherEl, "::after");
                const hs = getComputedStyle(otherHost, "::after");
                return cs.boxShadow === "none" && cs.borderLeftColor === "rgba(0, 0, 0, 0)" &&
                  hs.boxShadow === "none" && hs.borderLeftColor === "rgba(0, 0, 0, 0)";
              },
              `unfocused ${other} clears its perimeter frame when ${targetRegion} owns focus`,
            );
          }
          const now = measureAll();
          for (let idx = 0; idx < baseline.length; idx++) {
            const b = baseline[idx]!;
            const n = now[idx]!;
            check(
              b.x === n.x && b.y === n.y && b.w === n.w && b.h === n.h,
              `0px layout shift on ${b.r} when focusing ${targetRegion} (${JSON.stringify(b)} vs ${JSON.stringify(n)})`,
            );
          }
        };
        await assertFocusInvariant("sessions.list");
        {
          const sessionRow = container.querySelector<HTMLElement>(
            '[data-desktop-region="sessions.list"] [data-desktop-item="integrated-session"]',
          )!;
          const beforeRect = sessionRow.getBoundingClientRect();
          sessionRow.focus();
          await until(
            () => {
              const s = getComputedStyle(sessionRow).boxShadow;
              return s.includes("0px 0px 0px 1px") && s.includes("inset") && !s.includes("2px 0px 0px");
            },
            `focused sessions.list row paints a symmetrical 1px inset perimeter border (shadow=${getComputedStyle(sessionRow).boxShadow}, active=${document.activeElement === sessionRow})`,
          );
          const afterRect = sessionRow.getBoundingClientRect();
          check(
            beforeRect.x === afterRect.x &&
              beforeRect.y === afterRect.y &&
              beforeRect.width === afterRect.width &&
              beforeRect.height === afterRect.height,
            `0px layout shift on focused sessions.list row (${JSON.stringify(beforeRect)} vs ${JSON.stringify(afterRect)})`,
          );
        }
        await assertFocusInvariant("prompt.composer");
        await assertFocusInvariant("conversation.transcript");
        await assertFocusInvariant("topbar.controls");
        await assertFocusInvariant("prompt.composer");
        // Multi-region demotion: mounting a visible sibling region inside Prompt
        // immediately tightens the perimeter onto the focused sub-region (`prompt.composer`)
        // and clears the outer pane frame; removing it promotes the pane frame back.
        if (promptPaneEl && composerEl) {
          const sibling = document.createElement("div");
          sibling.dataset.desktopRegion = "prompt.plan";
          sibling.textContent = "plan";
          composerEl.parentElement!.insertBefore(sibling, composerEl);
          await until(() => {
            const paneAfter = getComputedStyle(promptPaneEl, "::after");
            const compAfter = getComputedStyle(composerEl, "::after");
            return paneAfter.boxShadow === "none" && paneAfter.borderLeftColor === "rgba(0, 0, 0, 0)" &&
              compAfter.boxShadow !== "none" && compAfter.borderLeftColor !== "rgba(0, 0, 0, 0)";
          }, "multi-region Prompt demotes perimeter from outer pane to focused sub-region");
          sibling.remove();
          await until(() => {
            const paneAfter = getComputedStyle(promptPaneEl, "::after");
            const compAfter = getComputedStyle(composerEl, "::after");
            return paneAfter.boxShadow !== "none" && paneAfter.borderLeftColor !== "rgba(0, 0, 0, 0)" &&
              compAfter.boxShadow === "none" && compAfter.borderLeftColor === "rgba(0, 0, 0, 0)";
          }, "removing sibling region promotes perimeter back onto Prompt pane");
        }
      }
      // `␣SZ` presses the Sessions fold button from any focus.
      {
        const foldAction = () =>
          container.querySelector<HTMLElement>("[data-desktop-region='sessions.list'] ul")
            ?.dataset.desktopFoldAction;
        const before = foldAction();
        check(before, "Sessions offers a fold action");
        const foldSelector = "[data-cockpit-navigator] kbd[aria-label='Space SZ']";
        await until(() => !!container.querySelector(foldSelector), "Tree fold is in the v4 Navigator");
        check(
          container.querySelector(foldSelector)?.closest("button"),
          "The fold button shows its ␣SZ slot",
        );
        const settings = container.querySelector<HTMLElement>(
          '[data-desktop-region="topbar.controls"] [data-desktop-global-action="settings"]',
        );
        check(
          settings?.getAttribute("aria-keyshortcuts") &&
            settings.querySelector('kbd[aria-label="Space ,"]'),
          "Cockpit Settings shows its leader slot in the top bar",
        );
        row.focus();
        press(row, " ", "Space");
        press(row, "s", "KeyS");
        await until(
          () => !!document.querySelector('[data-desktop-leader-menu="group:s"]'),
          "␣S opens the Sessions group",
        );
        press(row, "z", "KeyZ");
        await until(() => foldAction() !== before, "␣SZ runs the Sessions fold button");
      }
      container.querySelector<HTMLElement>(`[data-desktop-item="draft:${id}"]`)!
        .click();
      await until(
        () => !!container.querySelector("[data-workspace-document]"),
        "Draft reopens after the leader jump",
      );
      // Draft title: `␣R` goes to it, Enter returns to the body start, and ↑ on
      // the first body line re-enters the title (FOCUS.md "Draft document").
      {
        const titleField = () =>
          container.querySelector<HTMLInputElement>("input[aria-label='Draft title']");
        await until(() => !!titleField(), "Draft title field");
        check(
          container.querySelector("[data-draft-title-shortcut] kbd[aria-label='Space R']"),
          "The title shows its ␣R slot",
        );
        const leader = isMac ? { metaKey: true } : { altKey: true };
        const at = document.activeElement ?? document.body;
        flushSync(() =>
          at.dispatchEvent(new KeyboardEvent("keydown", { key: "k", code: "KeyK", bubbles: true, cancelable: true, ...leader }))
        );
        press(document.activeElement ?? document.body, "r", "KeyR");
        await tick();
        const field = titleField()!;
        check(
          document.activeElement === field &&
            field.selectionStart === field.value.length &&
            field.selectionEnd === field.value.length,
          "␣R puts the cursor at the end of the title",
        );
        press(field, "Enter", "Enter");
        await tick();
        check(
          document.activeElement !== field &&
            !!document.activeElement?.closest(".cm-editor"),
          "Enter in the title returns to the body",
        );
        press(document.activeElement!, "ArrowUp", "ArrowUp");
        await tick();
        check(
          document.activeElement === field &&
            field.selectionStart === field.value.length,
          "↑ on the first body line enters the title at its end",
        );
        press(field, "Escape", "Escape");
        await tick();
        check(
          !!document.activeElement?.closest(".cm-editor"),
          "Esc in the title returns to the body without closing anything",
        );
      }
      // `␣⇥` flips back to the previous item; `␣O` lists Recent, opened on
      // that item, and a digit opens a row at once.
      {
        const leaderKey = (target: Element) =>
          flushSync(() =>
            target.dispatchEvent(
              new KeyboardEvent("keydown", {
                key: "k",
                code: "KeyK",
                bubbles: true,
                cancelable: true,
                ...(isMac ? { metaKey: true } : { altKey: true }),
              }),
            )
          );
        leaderKey(document.activeElement ?? document.body);
        press(document.activeElement ?? document.body, "Tab", "Tab");
        await until(
          () => !container.querySelector("[data-workspace-document]"),
          "␣⇥ returns to the previous Session",
        );
        leaderKey(document.activeElement ?? document.body);
        press(document.activeElement ?? document.body, "o", "KeyO");
        await until(
          () => !!document.querySelector("[data-desktop-recent]"),
          "␣O opens Recent",
        );
        const first = document.querySelector<HTMLElement>(
          '[data-desktop-recent-index="0"]',
        );
        check(
          first?.dataset.desktopRecentKey === `draft:${id}` &&
            first.getAttribute("aria-selected") === "true",
          "Recent opens on the previous item, the Draft",
        );
        check(
          !document.querySelector(
            '[data-desktop-recent-key="integrated-session"]',
          ),
          "Recent leaves out the current Session",
        );
        await tick(100);
        press(document.activeElement ?? document.body, "1", "Digit1");
        await until(
          () => !!container.querySelector("[data-workspace-document]") &&
            !document.querySelector("[data-desktop-recent]"),
          "1 in Recent reopens the Draft and closes the dialog",
        );
      }
      // `'` labels the focused list's rows; a label moves the cursor.
      const draftRow = container.querySelector<HTMLElement>(
        `[data-desktop-item="draft:${id}"]`,
      )!;
      draftRow.focus();
      await tick();
      press(draftRow, "'", "Quote");
      await until(
        () => document.querySelectorAll("[data-desktop-hint]").length >= 2,
        "' labels every visible Sessions row",
      );
      const hint = [...document.querySelectorAll<HTMLElement>("[data-desktop-hint]")]
        .find((element) => {
          const rect = element.getBoundingClientRect();
          const target = row.getBoundingClientRect();
          return rect.top >= target.top && rect.bottom <= target.bottom;
        })?.dataset.desktopHint;
      check(hint, "The session row carries a label");
      press(draftRow, hint, `Key${hint.toUpperCase()}`);
      await tick();
      check(
        document.activeElement === row &&
          !document.querySelector("[data-desktop-hint]"),
        "A label moves the list cursor and clears every label",
      );
      // Move pick: `m` on a row darkens the page, lights a letter on every
      // folder, and the letter files the row there; Esc leaves untouched.
      {
        const banner = () => document.querySelector("[data-move-pick-strip]");
        const left = () => row.getBoundingClientRect().left;
        const unfiled = left();
        press(row, "m", "KeyM");
        await until(
          () => !!banner() && !!document.querySelector("[data-desktop-move-spotlight]"),
          "m starts Move pick with the page darkened",
        );
        check(!document.querySelector('[aria-label="Move to tab gap"]'), "Move pick has no tab gaps");
        check(container.querySelector("[data-move-pick-root]")?.textContent?.includes("current"), "Top level row is current");
        check(container.querySelector('[data-move-pick-label] [data-shortcut-state="active"]'), "Destination uses a live standard keycap");
        const folderLabel = container.querySelector<HTMLElement>(
          "[data-desktop-folder-row] [data-move-pick-label]",
        )?.dataset.movePickLabel;
        check(
          folderLabel && /^[a-z]$/.test(folderLabel) && banner()?.textContent?.includes("Esc"),
          "Folders carry home-row letters and the strip shows Esc",
        );
        press(document.activeElement ?? document.body, "Escape", "Escape");
        await until(() => !banner(), "Esc leaves Move pick");
        check(left() === unfiled, "Esc moves nothing");
        row.focus();
        press(row, "m", "KeyM");
        await until(() => !!banner(), "m starts Move pick again");
        press(document.activeElement ?? document.body, "q", "KeyQ");
        await tick();
        check(banner(), "A key that names no folder keeps the pick open");
        const label = container.querySelector<HTMLElement>(
          "[data-desktop-folder-row] [data-move-pick-label]",
        )!.dataset.movePickLabel!;
        press(document.activeElement ?? document.body, label, `Key${label.toUpperCase()}`);
        await until(
          () => !banner() && left() > unfiled,
          "The folder's letter files the session into it",
        );
        const moved = container.querySelector<HTMLElement>(
          '[data-desktop-item="integrated-session"]',
        )!;
        moved.focus();
        press(moved, "m", "KeyM");
        await until(() => !!banner(), "Move pick opens for the filed session");
        const top = container.querySelector<HTMLElement>("[data-move-pick-root] [data-move-pick-label]")
          ?.dataset.movePickLabel;
        check(top, "Top level carries a letter once the session is filed");
        press(document.activeElement ?? document.body, top, `Key${top.toUpperCase()}`);
        await until(
          () => !banner() &&
            container.querySelector<HTMLElement>('[data-desktop-item="integrated-session"]')!
                .getBoundingClientRect().left === unfiled,
          "Top level's letter returns it",
        );
      }
      // Inside a modal the leader labels that modal's own controls.
      const modifier = isMac ? { metaKey: true } : { altKey: true };
      const prefix = (target: Element) =>
        flushSync(() =>
          target.dispatchEvent(
            new KeyboardEvent("keydown", {
              key: "k",
              code: "KeyK",
              bubbles: true,
              cancelable: true,
              ...modifier,
            }),
          )
        );
      prefix(row);
      press(row, "n", "KeyN");
      await until(
        () => !!document.querySelector('[role="tab"][aria-label="Session"]'),
        "␣N opens the Create Session form directly",
      );
      check(!document.querySelector('[role="tab"][aria-label="Draft"]'), "No retired Draft creation tab");
      await tick(250);
      const title = document.activeElement!;
      check(title.matches("input"), "Create focuses its title");
      prefix(title);
      await until(
        () => !!document.querySelector('[data-desktop-leader-menu="modal"]'),
        "The leader inside a dialog lists that dialog's controls",
      );
      const folderEntry = [
        ...document.querySelectorAll<HTMLElement>("[data-modal-leader-entry]"),
      ].find((entry) => entry.textContent?.endsWith("Folder"));
      check(folderEntry, "The Folder tab has a dialog label");
      const dialogLabel = folderEntry.dataset.modalLeaderEntry!;
      check(
        document.querySelector(`[data-desktop-hint="${dialogLabel}"]`),
        "Every dialog label is also painted on its control",
      );
      press(
        title,
        dialogLabel,
        /^\d$/.test(dialogLabel)
          ? `Digit${dialogLabel}`
          : `Key${dialogLabel.toUpperCase()}`,
      );
      await tick();
      check(
        document.querySelector('[role="tab"][aria-label="Folder"]')
            ?.getAttribute("aria-selected") === "true" &&
          !document.querySelector("[data-desktop-hint]"),
        "A dialog label activates its control and clears the layer",
      );
      press(document.activeElement!, "Escape", "Escape");
      press(document.activeElement!, "Escape", "Escape");
      await until(
        () => !document.querySelector('[role="tab"][aria-label="Session"]'),
        "Create closes",
      );
    }
    // Installable editor plugin through the production manager: the packed
    // example file, permission review, sandbox, toolbar + palette command,
    // editor undo, settings, plugin isolation and uninstall.
    {
      const pluginResponse = await originalFetch("/editor-plugin.cowboy-plugin");
      check(pluginResponse.ok, "Runner serves the packed example plugin");
      const pluginFile = new File(
        [await pluginResponse.text()],
        "text-tools-1.0.0.cowboy-plugin",
        { type: "application/json" },
      );
      await until(
        () => activeEditorExtensionPort()?.context.kind === "document",
        "Draft editor is bound before installing",
      );
      const content = container.querySelector<HTMLElement>(".cm-content")!;
      const view = EditorView.findFromDOM(content)!;
      view.focus();
      view.dispatch({
        changes: { from: 0, to: view.state.doc.length, insert: "pear\napple\nfig" },
        selection: { anchor: 0, head: "pear\napple\nfig".length },
        userEvent: "input.type",
      });
      const port = activeEditorExtensionPort()!;
      openEditorExtensions();
      await until(
        () => [...document.querySelectorAll('[role="tab"]')].some((t) => t.textContent === "Extensions"),
        "Editor extensions opens",
      );
      [...document.querySelectorAll<HTMLElement>('[role="tab"]')]
        .find((t) => t.textContent === "Extensions")!.click();
      await until(() => !!document.querySelector("[data-editor-plugin-file]"), "Plugin manager is shown");
      const input = document.querySelector<HTMLInputElement>("[data-editor-plugin-file]")!;
      const transfer = new DataTransfer();
      transfer.items.add(pluginFile);
      input.files = transfer.files;
      input.dispatchEvent(new Event("change", { bubbles: true }));
      await until(() => !!document.querySelector("[data-editor-plugin-review]"), "Install review lists permissions");
      const review = document.querySelector<HTMLElement>("[data-editor-plugin-review]")!;
      check(
        review.textContent?.includes("Read the text and selection") &&
          review.textContent.includes("Replace the selection"),
        "Review shows the exact requested permissions",
      );
      document.querySelector<HTMLElement>("[data-editor-plugin-confirm]")!.click();
      await until(
        () => document.querySelector('[data-editor-plugin="text-tools"]')
          ?.getAttribute("data-editor-plugin-status") === "running",
        "Installed plugin runs",
      );
      const sandbox = document.querySelector<HTMLIFrameElement>("[data-cowboy-editor-plugin-sandbox]");
      check(
        sandbox?.getAttribute("sandbox") === "allow-scripts",
        "Plugin runs in an opaque-origin sandbox",
      );
      closeEditorExtensions();
      await until(
        () => !!container.querySelector('[data-editor-plugin-command="text-tools:sort-lines"]'),
        "Plugin contributes a Desktop toolbar button",
      );
      // Plugin buttons must not push the toolbar past narrow panes or large fonts.
      const draftToolbar = container.querySelector<HTMLElement>("[data-desktop-draft-toolbar]")!;
      for (const [width, font] of [[1200, 16], [800, 32], [640, 24], [480, 24], [480, 16]] as const) {
        container.style.width = `${width}px`;
        document.documentElement.style.fontSize = `${font}px`;
        await tick();
        check(
          draftToolbar.scrollWidth <= draftToolbar.clientWidth + 1 &&
            [...draftToolbar.querySelectorAll<HTMLElement>("[data-editor-plugin-command]")]
              .every((b) => b.getBoundingClientRect().right <= draftToolbar.getBoundingClientRect().right + 1),
          `Plugin toolbar fits ${width}px at ${font}px: ${draftToolbar.scrollWidth}/${draftToolbar.clientWidth} ${[...draftToolbar.querySelectorAll<HTMLElement>("[data-editor-plugin-command]")].map((b) => Math.round(b.getBoundingClientRect().right)).join(",")} vs ${Math.round(draftToolbar.getBoundingClientRect().right)} ${getComputedStyle(draftToolbar).display} ${[...draftToolbar.children].map((c) => c.tagName + ":" + Math.round(c.getBoundingClientRect().width) + ":" + (c as HTMLElement).scrollWidth).join(" ")}`,
        );
      }
      container.style.width = "1200px";
      document.documentElement.style.fontSize = "16px";
      await tick();
      view.focus();
      view.dispatch({ selection: { anchor: 0, head: view.state.doc.length } });
      container.querySelector<HTMLElement>('[data-editor-plugin-command="text-tools:sort-lines"]')!.click();
      await until(() => port.read().text === "apple\nfig\npear", "Toolbar runs the plugin command");
      check(undo(view), "Plugin edit is one ordinary undo step");
      check(port.read().text === "pear\napple\nfig", "Undo restores the exact pre-plugin text");
      // The palette path runs the same registered command.
      view.dispatch({ selection: { anchor: 0, head: view.state.doc.length } });
      await editorPluginHost().updateSettings("text-tools", { order: "desc" });
      await tick(100);
      await editorPluginHost().runCommand("text-tools", "sort-lines", port);
      check(port.read().text === "pear\nfig\napple", "Settings reach the running plugin");
      // A hostile plugin cannot reach the network, App storage or parent DOM,
      // and its failure leaves the other plugin running.
      const probeManifest = {
        id: "probe",
        name: "Probe",
        version: "1.0.0",
        description: "Sandbox probe",
        author: "Conformance",
        api: { major: 1, minor: 0 },
        permissions: [],
        contexts: ["document"],
        surfaces: ["desktop"],
        settings: [],
      } as const;
      const probeMain = `definePlugin({ async onload(ctx) {
        const results = [];
        // Bypass the prelude's convenience shadowing: the CSP must still block.
        let realFetch;
        for (let o = self; o && !realFetch; o = Object.getPrototypeOf(o)) {
          const d = Object.getOwnPropertyDescriptor(o, "fetch");
          if (d && typeof d.value === "function") realFetch = d.value;
        }
        self.addEventListener("securitypolicyviolation", (e) => { self.__violation = e.effectiveDirective || e.violatedDirective; });
        if (!realFetch) results.push("no-fetch");
        else {
          try { await realFetch.call(self, ${JSON.stringify(`${location.origin}/api/sync/dataset`)}); results.push("fetch-open"); }
          catch { results.push("fetch-blocked"); }
        }
        await new Promise((r) => setTimeout(r, 50));
        results.push(self.origin === "null" ? "opaque-origin" : "app-origin:" + self.origin);
        results.push(typeof document === "undefined" ? "no-dom" : "dom");
        ctx.addCommand({ id: "report", title: results.join(","), description: "csp:" + (self.__violation || "none"), run() {} });
        ctx.addCommand({ id: "explode", title: "Explode", run() { throw new Error("boom"); } });
      }});`;
      const { editorPluginDigest } = await import("./editorPlugins/manifest");
      const probePackage = JSON.stringify({
        format: "cowboy-editor-plugin/1",
        manifest: probeManifest,
        main: probeMain,
        digest: await editorPluginDigest(probeManifest, probeMain),
      });
      const probe = await editorPluginHost().install(await editorPluginHost().inspect(probePackage));
      check(probe.ok, `Probe plugin installs: ${probe.message}`);
      const probeView = editorPluginHost().getSnapshot().plugins.find((p) => p.manifest.id === "probe")!;
      const report = probeView.commands.find((c) => c.id === "report")!.title;
      check(report === "fetch-blocked,opaque-origin,no-dom", `Sandbox isolation: ${report}`);
      const csp = probeView.commands.find((x) => x.id === "report")!.description;
      check(csp === "csp:connect-src", `The sandbox CSP blocks network: ${csp}`);
      (globalThis as { __pluginCsp?: string }).__pluginCsp = csp;
      let exploded = false;
      try {
        await editorPluginHost().runCommand("probe", "explode", port);
      } catch {
        exploded = true;
      }
      check(exploded, "A throwing command reports its failure");
      check(
        editorPluginHost().getSnapshot().plugins.every((p) => p.status === "running"),
        "One command failure does not stop any plugin",
      );
      // Expired authority: the document changes before the plugin writes.
      check(
        !port.replaceSelection("stale", { ...port.read(), revision: port.read().revision - 1 }),
        "A stale document version is refused",
      );
      await editorPluginHost().uninstall("probe");
      await editorPluginHost().uninstall("text-tools");
      await until(
        () => !document.querySelector("[data-cowboy-editor-plugin-sandbox]") &&
          !container.querySelector("[data-editor-plugin-toolbar]"),
        "Uninstall removes sandboxes and toolbar contributions",
      );
      results.push(
        `Installable editor plugin: packed example file installs through the review UI into an opaque-origin sandbox; toolbar and palette run one command with editor undo and live settings; network (${(globalThis as { __pluginCsp?: string }).__pluginCsp}), App storage and DOM are unreachable; failures stay isolated; uninstall removes code and contributions`,
      );
    }
    integrated.unmount();
    touchCreate = true;
    localStorage.setItem("cowboy:mobile-product", "review");
    const mobileRoot = createRoot(container);
    // This is an isolated viewport, not content in the runner's scrollable
    // page. Otherwise Chromium focus reveal can move the entire fixture
    // above y=0 and make hit-testing the floating controls meaningless.
    container.style.cssText = "width:390px;height:800px;position:fixed;top:0;left:0";
    flushSync(() =>
      mobileRoot.render(
        <SurfaceProvider>
          <BrowserProductTheme>
            <CssBaseline />
            <AppErrorBoundary>
              <MobileApp themeMode="light" onSetThemeMode={() => {}} />
            </AppErrorBoundary>
          </BrowserProductTheme>
        </SurfaceProvider>,
      )
    );
    await until(
      () => !!container.querySelector("[data-workspace-document]"),
      "Draft in the actual Mobile shell",
    );
    check(
      container.querySelector("[data-mobile-product]")?.getAttribute(
        "data-mobile-product",
      ) === "agent",
      "Restored Review cannot hide a Draft",
    );
    openMobileProduct("review");
    await tick();
    check(
      container.querySelector("[data-mobile-product]")?.getAttribute(
        "data-mobile-product",
      ) === "agent",
      "Draft rejects Code pager navigation",
    );
    check(
      !container.querySelector("[data-mobile-open-code]"),
      "Draft hides Code controls",
    );
    check(
      container.querySelector(
        "[data-mobile-drawer-surface='true'] [data-workspace-document]",
      ),
      "Draft uses the existing Sessions drawer surface",
    );
    {
      // The formatting bar rests at the bottom with the keyboard away; there
      // is no navigation capsule, and Hide keyboard needs an actual keyboard.
      // Focus alone (before the keyboard rises) must not move the bar, or it
      // flashes onto the home indicator as the keyboard opens.
      (document.activeElement as HTMLElement | null)?.blur();
      await tick();
      const bar = container.querySelector<HTMLElement>("[data-draft-mobile-toolbar]");
      check(bar, "Touch Draft renders the formatting capsule");
      const surface = container.querySelector<HTMLElement>("[data-workspace-document]")!;
      const rest = bar.getBoundingClientRect();
      check(
        getComputedStyle(bar).display === "flex" && rest.height > 0 &&
          bar.querySelectorAll("[data-draft-tool]").length > 0 &&
          !container.querySelector("[data-draft-hide-keyboard]"),
        "Formatting bar is visible with the keyboard hidden, without Hide keyboard",
      );
      check(
        !container.querySelector("[data-draft-mobile-nav]") &&
          !container.querySelector('[aria-label="Back"], [aria-label="Forward"]'),
        "No navigation capsule on the touch Draft page",
      );
      check(
        surface.getBoundingClientRect().bottom - rest.bottom < 40,
        `Resting bar sits at the bottom (${Math.round(surface.getBoundingClientRect().bottom - rest.bottom)}px)`,
      );
      container.querySelector<HTMLElement>("[data-draft-body] .cm-content, [data-draft-body] textarea")
        ?.focus();
      await tick();
      const focused = bar.getBoundingClientRect();
      check(
        Math.abs(focused.bottom - rest.bottom) < 1 && Math.abs(focused.width - rest.width) < 1 &&
          !container.querySelector("[data-draft-hide-keyboard]"),
        `Focus before the keyboard rises leaves the bar in place (${Math.round(rest.bottom)} → ${Math.round(focused.bottom)})`,
      );
      document.documentElement.style.setProperty("--kb-inset", "300px");
      await tick();
      const lifted = bar.getBoundingClientRect();
      document.documentElement.style.removeProperty("--kb-inset");
      check(
        lifted.bottom < rest.bottom - 250,
        `A keyboard inset lifts the bar (${Math.round(rest.bottom)} → ${Math.round(lifted.bottom)})`,
      );
      const strip = bar.querySelector<HTMLElement>("[data-draft-format-toolbar]")!;
      const toggle = bar.querySelector<HTMLButtonElement>("[data-draft-keyboard-toggle]")!;
      await until(() => strip.dataset.overflowRight === "true", "Hidden formatting actions have an overflow hint");
      check(strip.dataset.overflowLeft === "false", "The first visible action is not faded");
      check(getComputedStyle(strip.parentElement!, "::after").opacity === "1", "A visible chevron advertises more formatting actions");
      strip.scrollLeft = strip.scrollWidth;
      await until(() => strip.dataset.overflowRight === "false" && strip.dataset.overflowLeft === "true", "At the end, only the earlier actions are hinted");
      strip.style.width = `${strip.scrollWidth + 20}px`;
      await until(() => strip.dataset.overflowLeft === "false" && strip.dataset.overflowRight === "false", "No overflow hint when all actions fit");
      check(getComputedStyle(strip).maskImage === "none", "No mask dims a toolbar that fits");
      check(getComputedStyle(strip.parentElement!, "::after").opacity === "0", "The overflow chevron disappears when every action fits");
      strip.style.removeProperty("width");
      await tick();
      const stripWidth = strip.getBoundingClientRect().width;
      strip.scrollLeft = 90;
      const scrollLeft = strip.scrollLeft;
      const editable = container.querySelector<HTMLElement>("[data-draft-body] .cm-content, [data-draft-body] textarea")!;
      const title = container.querySelector<HTMLInputElement>('[aria-label="Draft title"]')!;
      check(title.enterKeyHint === "next", "Touch title advertises Next on the system keyboard");
      title.focus();
      const titleText = title.value;
      title.dispatchEvent(new CompositionEvent("compositionstart", { bubbles: true, data: "zhong" }));
      const confirmCandidate = new KeyboardEvent("keydown", { key: "Enter", code: "Enter", isComposing: true, bubbles: true, cancelable: true });
      title.dispatchEvent(confirmCandidate);
      check(!confirmCandidate.defaultPrevented && document.activeElement === title, "Candidate confirmation keeps title input ownership");
      title.dispatchEvent(new CompositionEvent("compositionend", { bubbles: true }));
      const finishingCandidate = new KeyboardEvent("keydown", { key: "Enter", code: "Enter", bubbles: true, cancelable: true });
      title.dispatchEvent(finishingCandidate);
      check(!finishingCandidate.defaultPrevented && document.activeElement === title, "The post-composition Enter also stays in the title");
      await tick(100);
      const next = new KeyboardEvent("keydown", { key: "Enter", code: "Enter", bubbles: true, cancelable: true });
      title.dispatchEvent(next);
      check(next.defaultPrevented && document.activeElement === editable && title.value === titleText, "Next enters the same body editor without altering the title");
      const vv = window.visualViewport!;
      const heightDescriptor = Object.getOwnPropertyDescriptor(vv, "height");
      try {
        Object.defineProperty(vv, "height", { configurable: true, value: window.innerHeight * 0.65 });
        vv.dispatchEvent(new Event("resize"));
        await until(() => toggle.getAttribute("aria-label") === "Hide keyboard", "Draft keyboard toggle follows the actual keyboard");
        check(
          bar.querySelector("[data-draft-keyboard-toggle]") === toggle &&
            Math.abs(strip.getBoundingClientRect().width - stripWidth) < 1 &&
            strip.scrollLeft === scrollLeft && editable === document.activeElement,
          "Opening the keyboard keeps the same toggle, strip width, horizontal scroll and editor focus",
        );
        toggle.click();
        check(document.activeElement !== editable, "Hide only releases the editor focus");
        Object.defineProperty(vv, "height", { configurable: true, value: window.innerHeight });
        vv.dispatchEvent(new Event("resize"));
        await until(() => toggle.getAttribute("aria-label") === "Edit draft", "Draft toggle returns to Edit");
        toggle.click();
        check(document.activeElement === editable, "Edit resumes the same editor without remounting");
      } finally {
        if (heightDescriptor) Object.defineProperty(vv, "height", heightDescriptor);
        else Reflect.deleteProperty(vv, "height");
        vv.dispatchEvent(new Event("resize"));
      }
      // Rich Markdown near the bottom used to stay under the newly raised
      // toolbar until the next keystroke. Resize the actual writing canvas.
      const longText = Array.from({ length: 1200 }, (_, index) => `Line ${index} **body**`).join("\n");
      const native = container.querySelector<HTMLTextAreaElement>("[data-draft-body] textarea");
      if (native) {
        const flow = container.querySelector<HTMLElement>(
          "[data-draft-document-scroll]",
        )!;
        check(
          flow.contains(title) && flow.contains(native),
          "Title and native body belong to one document scrollport",
        );
        check(
          parseFloat(getComputedStyle(title).fontSize) >=
            parseFloat(getComputedStyle(native).fontSize) * 1.5,
          "Inline title retains its document heading size on touch",
        );
        const html = document.documentElement;
        const previousFont = html.style.fontSize;
        const previousScale = html.style.getPropertyValue(
          "--cowboy-font-scale",
        );
        try {
          for (const scale of [0.5, 1, 1.5]) {
            html.style.fontSize = `${16 * scale}px`;
            html.style.setProperty("--cowboy-font-scale", String(scale));
            await tick();
            check(
              Math.abs(
                parseFloat(getComputedStyle(title).fontSize) /
                    parseFloat(getComputedStyle(native).fontSize) - 1.75,
              ) < 0.01,
              `Title follows font scaling exactly once at ${scale}`,
            );
          }
        } finally {
          html.style.fontSize = previousFont;
          if (previousScale) {
            html.style.setProperty("--cowboy-font-scale", previousScale);
          } else html.style.removeProperty("--cowboy-font-scale");
        }
        native.select();
        const plainPort = activeEditorExtensionPort()!;
        const prose = Array.from({ length: 80 }, (_, index) =>
          `Plain prose line ${index}`).join("\n");
        check(
          plainPort.replaceSelection(prose, plainPort.read()),
          "Insert a long plain document without changing editor engines",
        );
        await until(
          () =>
            native.scrollHeight <= native.clientHeight + 2 &&
            flow.scrollHeight > flow.clientHeight + 200,
          "Plain prose grows in the document instead of a nested textarea scroller",
        );
        flow.scrollTop = 0;
        await tick();
        const navigation = container.querySelector<HTMLElement>("[data-draft-floating-navigation]")!;
        const navigationBounds = navigation.getBoundingClientRect();
        check(
          flow.getBoundingClientRect().top <= navigationBounds.top &&
            title.getBoundingClientRect().top >= navigationBounds.bottom,
          "Floating navigation overlaps the scrollport while the initial title clears its controls",
        );
        const gapX = (button("Open sessions").getBoundingClientRect().right +
          button("Recovery history").parentElement!.getBoundingClientRect().left) / 2;
        const gapY = navigationBounds.top + 24;
        check(
          !navigation.contains(document.elementFromPoint(gapX, gapY)),
          "The gap between floating controls passes input to the document",
        );
        const titleTop = title.getBoundingClientRect().top;
        const bodyTop = native.getBoundingClientRect().top;
        const barTop = bar.getBoundingClientRect().top;
        flow.scrollTop = 120;
        await tick();
        check(
          Math.abs(title.getBoundingClientRect().top - titleTop + 120) < 2 &&
            Math.abs(native.getBoundingClientRect().top - bodyTop + 120) < 2,
          "Title and plain body move together while the document scrolls",
        );
        check(
          Math.abs(bar.getBoundingClientRect().top - barTop) < 1,
          "Formatting stays above the keyboard while the document scrolls",
        );
        check(
          Math.abs(navigation.getBoundingClientRect().top - navigationBounds.top) < 1 &&
            flow.contains(document.elementFromPoint(gapX, gapY)),
          `Scrolled document remains visible and touchable between stationary navigation controls: ${document.elementFromPoint(gapX, gapY)?.outerHTML.slice(0, 180)}; navigation ${navigation.getBoundingClientRect().top}/${navigationBounds.top}`,
        );
        native.select();
        const port = activeEditorExtensionPort()!;
        check(port.replaceSelection(longText, port.read()), "Insert rich Markdown through the actual editor gateway");
        await until(() => !!container.querySelector("[data-draft-body] .cm-content"), "Native editor promotes to rich Markdown");
      }
      const rich = container.querySelector<HTMLElement>("[data-draft-body] .cm-content");
      check(rich, "Draft fixture uses the rich editor for resize acceptance");
      const richView = EditorView.findFromDOM(rich)!;
      richView.dispatch({ changes: { from: 0, to: richView.state.doc.length, insert: longText }, selection: { anchor: longText.length }, scrollIntoView: true });
      richView.focus();
      await tick(100);
      const selection = richView.state.selection;
      const flow = container.querySelector<HTMLElement>(
        "[data-draft-document-scroll]",
      )!;
      check(
        flow.contains(title) && flow.contains(rich),
        "Rich Markdown keeps the same inline title scroll owner",
      );
      document.documentElement.style.setProperty("--kb-inset", "300px");
      await tick(150);
      const caret = richView.coordsAtPos(longText.length)!;
      const bounds = flow.getBoundingClientRect();
      check(caret.bottom <= bounds.bottom && caret.top >= bounds.top, "Canvas shrink reveals the caret above the Draft toolbar");
      check(rich.querySelectorAll(".cm-line").length < 300, "A long touch document stays viewport-rendered with the external scroll owner");
      check(
        flow.scrollTop > 0 && richView.scrollDOM.scrollTop === 0 &&
          title.getBoundingClientRect().bottom < bounds.top,
        "Keyboard reveal scrolls the title with the body, without a nested rich-editor scroll",
      );
      check(richView.hasFocus && richView.state.selection.eq(selection) && richView.state.doc.toString() === longText, "Resize preserves focus, selection and document text");
      document.documentElement.style.removeProperty("--kb-inset");
      const mobileId = container.querySelector("[data-draft-editor]")!.getAttribute("data-draft-editor")!;
      await until(() => server.get(mobileId)?.body === longText, "Long draft saved before Trash acceptance");
      const mobileOwner = repo.document(mobileId);
      await mobileOwner.change({ type: "write", body: longText, attachments: [{ id: "readonly-fixture", name: "notes.txt", mimeType: "text/plain", isImage: false, block: { type: "text", text: "Attachment content" } }] });
      await until(() => !!container.querySelector(".MuiChip-deleteIcon"), "Editable attachment offers removal");
      await mobileOwner.change({ type: "trash" });
      await until(() => container.querySelector<HTMLButtonElement>('[aria-label="Toggle bold"]')?.disabled === true, "Trash disables content formatting");
      check(container.querySelector<HTMLButtonElement>('[aria-label="Attach file"]')?.disabled && !container.querySelector(".MuiChip-deleteIcon"), "Trash disables attachment insertion and removal");
      check(!flow.contains(button("Restore draft")) && button("Restore draft").getBoundingClientRect().bottom <= bar.getBoundingClientRect().top, "A long document cannot scroll the Restore action out of reach");
      const beforeTrashClick = richView.state.doc.toString();
      container.querySelector<HTMLButtonElement>('[aria-label="Toggle bold"]')!.click();
      check(richView.state.doc.toString() === beforeTrashClick, "Disabled formatting cannot mutate a trashed document");
      button("Restore draft").click();
      await until(() => container.querySelector<HTMLButtonElement>('[aria-label="Toggle bold"]')?.disabled === false && !!container.querySelector(".MuiChip-deleteIcon"), "Restore re-enables formatting and attachment removal");
    }
    mobileRoot.unmount();
    results.push(
      "Integrated App mixes Draft and Session in the same directory tree; selection retains sidebar DOM, folds and exact shared-editor content without a separate mode; actual Mobile shell keeps Draft on Agent and rejects the Code pager",
    );
    return results;
  } catch (error) {
    scenarioFailed = true;
    throw error;
  } finally {
    try {
      root.unmount();
    } catch { /* already unmounted */ }
    // Preserve the first failed assertion. A broken scenario can leave a
    // writer waiting on its mocked transport; the isolated runner destroys
    // this profile after the failure report. Successful runs still drain.
    if (scenarioFailed) void repo.dispose().catch(() => undefined);
    else await repo.dispose();
    container.remove();
    document.documentElement.style.fontSize = originalFont;
    globalThis.WebSocket = originalWebSocket;
    device.proof = originalProof;
    globalThis.fetch = originalFetch;
    globalThis.matchMedia = originalMatchMedia;
    setVimSetting(originalVim);
  }
}

export { mountDraftNativeInputFixture } from "./draftNativeInputFixture";

export function mountIntegratedDraftNativeInputFixture(): void {
  void runDraftDocumentsBrowserConformance(true);
}
