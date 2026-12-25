import { spyOn, test } from "bun:test";
import { act, createElement, Fragment, useState } from "react";
import * as jsx from "react/jsx-runtime";
import { createRoot } from "react-dom/client";
import { assert, assertEquals } from "../../tools/test-assert.ts";
import type { Envelope, SessionMeta } from "./protocol";
// The store modules import each other; enter through the product entry.
import "./store";
import { useAppDesktopTabsAndVisits } from "./app/useAppDesktopTabs";
import { desktopTabs } from "./desktop/workspaceTabs";
import { useDesktopVisits } from "./desktop/sessionVisits";
import { useApprovalDockOwns } from "./approvalDockStore";
import { receiveTaskAcknowledgements, useAcknowledgements } from "./backgroundTaskAcknowledgements";
import { ProviderQuotaStatus } from "./ProviderQuotaStatus";
import { useSettledState } from "./settledState";
import { Transcript } from "./Transcript";
import { useSortable } from "./useSortable";
import { KeyScope, Keycap } from "./ui";
import { KeyClaim } from "./ui/primitives/KeyClaim";

const noop = () => {};
const COUNTED = ["Transcript", "ProviderQuotaStatus", "Keycap"] as const;

function timeline(sessionId: string): Envelope[] {
  return ["user_message_chunk", "agent_message_chunk"].map((sessionUpdate, index) => ({
    seq: index + 1,
    kind: "update",
    session_id: sessionId,
    update: { sessionUpdate, content: { type: "text", text: `${sessionId} ${index}` } },
  })) as unknown as Envelope[];
}

/** Enough of a browser for React to commit components that render no element. */
function fakeBrowser(): { host: Element; restore: () => void } {
  const doc = Object.assign(new EventTarget(), {
    nodeType: 9,
    visibilityState: "visible",
    documentElement: { style: {}, dataset: {} },
    querySelector: () => null,
    querySelectorAll: () => [],
  });
  const host = Object.assign(new EventTarget(), {
    nodeType: 1,
    tagName: "DIV",
    ownerDocument: doc,
  });
  const fakes = {
    IS_REACT_ACT_ENVIRONMENT: true,
    document: doc,
    window: Object.assign(new EventTarget(), { document: doc, HTMLIFrameElement: class {} }),
    getComputedStyle: () => ({ getPropertyValue: () => "" }),
    requestAnimationFrame: () => 1,
    cancelAnimationFrame: noop,
    fetch: () => new Promise(noop),
  };
  const globals = Object.keys(fakes).map(
    (key) => [key, Object.getOwnPropertyDescriptor(globalThis, key)] as const,
  );
  Object.assign(globalThis, fakes);
  return {
    host: host as unknown as Element,
    restore: () => {
      for (const [key, descriptor] of globals) {
        if (descriptor) Object.defineProperty(globalThis, key, descriptor);
        else Reflect.deleteProperty(globalThis, key);
      }
    },
  };
}

// Real React, real components and hooks; the DOM and every uncounted child are
// stripped at the JSX boundary, so the result is a count and never a time.
test("[PERF-CI-20] one session switch renders the transcript, quota notice and keycaps once", () => {
  const renders = { Transcript: 0, ProviderQuotaStatus: 0, Keycap: 0 };
  const counted = new Map<unknown, unknown>();
  for (const [name, type] of Object.entries({ Transcript, ProviderQuotaStatus, Keycap })) {
    counted.set(
      type,
      new Proxy(type, {
        apply(component, receiver, args) {
          renders[name as (typeof COUNTED)[number]] += 1;
          return Reflect.apply(component as never, receiver, args);
        },
      }),
    );
  }
  const kept = new Set<unknown>([KeyScope, KeyClaim]);
  const render = (type: any, props: any, key: any) => {
    const target = counted.get(type) ?? type;
    if (counted.has(type) || kept.has(type) || type?.$$typeof === Symbol.for("react.context"))
      return createElement(target, { ...props, key });
    return createElement(
      Fragment,
      { key },
      ...(Array.isArray(props.children) ? props.children : [props.children]).filter(
        (child: unknown) => typeof child === "object",
      ),
    );
  };
  const { host, restore } = fakeBrowser();
  const timelines = new Map(["a", "b"].map((id) => [id, timeline(id)]));
  // As on Desktop: a reader per session, the composer and its keys kept.
  const pane = (sessionId: string) =>
    render(
      Fragment,
      {
        children: [
          render(
            Transcript,
            {
              sessionId,
              timeline: timelines.get(sessionId),
              status: "running",
              provider: "codex",
              cwd: "/",
              loading: false,
              connected: true,
              desktopNavigation: true,
              seedHistoryWindow: true,
            },
            sessionId,
          ),
          render(
            ProviderQuotaStatus,
            { sessionId, provider: "codex", status: "running", desktop: true },
            `quota-${sessionId}`,
          ),
          render(
            KeyScope,
            { focused: true, children: render(Keycap, { keys: "J" }, "cap") },
            "scope",
          ),
          // The arriving session claims a key that no cap here shows.
          render(KeyClaim, { keys: ["X"], active: sessionId === "b", children: null }, "claim"),
        ],
      },
      "pane",
    );
  let now = 1_000_000;
  const spies = [
    // Every reading differs, so a clock read again after the commit shows up.
    spyOn(Date, "now").mockImplementation(() => ++now),
    spyOn(jsx, "jsx").mockImplementation(render as never),
    spyOn(jsx, "jsxs").mockImplementation(render as never),
  ];
  const root = createRoot(host);
  try {
    act(() => root.render(pane("a")));
    assert(COUNTED.every((name) => renders[name] > 0));
    for (const target of ["b", "a", "b"]) {
      for (const name of COUNTED) renders[name] = 0;
      act(() => root.render(pane(target)));
      assertEquals(renders, { Transcript: 1, ProviderQuotaStatus: 1, Keycap: 1 });
    }
  } finally {
    act(() => root.unmount());
    for (const spy of spies) spy.mockRestore();
    restore();
  }
});

test("[PERF-CI-20] a picked session, its tab and its visit arrive in one render of the shell", () => {
  const { host, restore } = fakeBrowser();
  const sessions = ["pick-a", "pick-b"].map((id) => ({
    id,
    title: id,
    cwd: "/",
    provider: "codex",
    status: "running",
  })) as unknown as SessionMeta[];
  const drafts = { entries: [], loaded: true, error: null };
  let renders = 0;
  let shown: { active: string | undefined; tabs: string[]; visit: string | undefined };
  let pick: (id: string) => void = noop;
  function Shell() {
    renders += 1;
    const [activeId, setActiveId] = useState<string | null>("pick-a");
    const nav = useAppDesktopTabsAndVisits({
      surface: "desktop",
      sessions,
      trashedSessions: [],
      sessionsLoaded: true,
      activeId,
      pendingCreatedSession: null,
      sessionsCollapsed: false,
      draftRoute: { active: false, id: null } as never,
      draftLibrary: drafts as never,
    });
    pick = (id) => {
      setActiveId(id);
      nav.arriveAtSession(id);
    };
    shown = {
      active: nav.active?.id,
      tabs: nav.desktopTabItems.map((tab) => tab.key),
      visit: useDesktopVisits()[0]?.key,
    };
    return null;
  }
  const root = createRoot(host);
  try {
    act(() => root.render(createElement(Shell)));
    for (const id of ["pick-b", "pick-a"]) {
      renders = 0;
      act(() => pick(id));
      assertEquals(renders, 1);
      assertEquals(shown!.active, id);
      assertEquals(shown!.visit, id);
      assert(shown!.tabs.includes(id));
      assert(desktopTabs().tabs.some((tab) => tab.key === id));
    }
  } finally {
    act(() => root.unmount());
    restore();
  }
});

test("[PERF-CI-20] settled state renders for a new value and never for the last one set", () => {
  const { host, restore } = fakeBrowser();
  const seen: number[] = [];
  let set: (value: number | ((previous: number) => number)) => void = noop;
  function Probe() {
    const [value, setValue] = useSettledState(() => 0);
    set = setValue;
    seen.push(value);
    return null;
  }
  const root = createRoot(host);
  try {
    act(() => root.render(createElement(Probe)));
    act(() => set(1));
    act(() => set(1)); // `useState` would render once more here.
    act(() => set((previous) => previous));
    assertEquals(seen, [0, 1]);
    act(() => {
      set((previous) => previous + 1);
      set((previous) => previous + 1);
    });
    assertEquals(seen, [0, 1, 3]);
  } finally {
    act(() => root.unmount());
    restore();
  }
});

test("[PERF-CI-20] an arriving session's unchanged answers are not published again", () => {
  const { host, restore } = fakeBrowser();
  const row = { task_key: "task-1", marker: "done" };
  let renders = 0;
  let acknowledged: (key: string, marker: string) => boolean = () => false;
  function Reader() {
    renders += 1;
    acknowledged = useAcknowledgements("ack-session");
    useApprovalDockOwns(null);
    return null;
  }
  const root = createRoot(host);
  try {
    act(() => root.render(createElement(Reader)));
    act(() => receiveTaskAcknowledgements("ack-session", []));
    assertEquals(renders, 1);
    act(() => receiveTaskAcknowledgements("ack-session", [row]));
    assertEquals([renders, acknowledged("task-1", "done")], [2, true]);
    act(() => receiveTaskAcknowledgements("ack-session", [{ ...row }]));
    assertEquals(renders, 2);
    act(() => receiveTaskAcknowledgements("ack-session", []));
    assertEquals([renders, acknowledged("task-1", "done")], [3, false]);
  } finally {
    act(() => root.unmount());
    restore();
  }
});

test("[PERF-CI-20] pressing a sidebar row adds no blocking pointermove listener to the window", () => {
  const { host, restore } = fakeBrowser();
  const element = Object.getOwnPropertyDescriptor(globalThis, "Element");
  Object.defineProperty(globalThis, "Element", { configurable: true, value: class {} });
  const added: string[] = [];
  const spy = spyOn(window, "addEventListener").mockImplementation(((
    type: string,
    _listener: unknown,
    options?: boolean | AddEventListenerOptions,
  ) => {
    added.push(type);
    if (type === "pointermove")
      assert(typeof options === "object" && options.passive === true, "blocking pointermove");
  }) as never);
  let sortable: ReturnType<typeof useSortable> | undefined;
  function List() {
    sortable = useSortable({ ids: ["a", "b"], onReorder: noop });
    return null;
  }
  const root = createRoot(host);
  try {
    act(() => root.render(createElement(List)));
    added.length = 0;
    sortable!.rowDragProps("a").onPointerDown({
      pointerType: "mouse",
      button: 0,
      isPrimary: true,
      pointerId: 1,
      clientX: 0,
      clientY: 0,
      target: {},
      currentTarget: { parentElement: null },
    } as never);
    assert(added.includes("pointermove"));
  } finally {
    act(() => root.unmount());
    spy.mockRestore();
    if (element) Object.defineProperty(globalThis, "Element", element);
    else Reflect.deleteProperty(globalThis, "Element");
    restore();
  }
});
