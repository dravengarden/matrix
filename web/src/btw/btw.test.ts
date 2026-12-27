import { afterEach, beforeEach, spyOn, test } from "bun:test";
import assert from "node:assert/strict";
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { useComposerDraftController } from "../composer/useComposerDraftController";
import { btwCommands } from "../composerCompletions";
import { usePromptSendController } from "../desktop/prompt/usePromptSendController";
import { DesktopFocusLayerStore as LayerStore } from "../desktop/desktopLayerFocusStore";
import { getDraft } from "../draftStore";
import { promoteBtwSession } from "../sessionFork";
import { handle } from "../store/inbound";
import * as actions from "../store";
import { rt } from "../store/state";
import {
  askBtw,
  cancelBtw,
  discardBtw,
  interceptBtw,
  openBtw,
  promoteBtw,
  retryBtw,
} from "./btwActions";
import { btwKey } from "./btwKeys";
import { forgetBtw, getBtw, minimizeBtw, patchBtw, reconcileBtw } from "./btwStore";

const id = "btw-test";
const caps = {
  supported: true,
  cancel: true,
  multi_turn: true,
  streaming: true,
  promote_native: true,
};
let previous, send, session;
beforeEach(() => {
  previous = rt.state;
  session = { id, btw: { ...caps }, provider: "codex", machine_id: "host", status: "busy" };
  rt.state = {
    ...previous,
    sessionsById: new Map([[id, session]]),
    machines: [{ id: "host", capabilities: { native_fork: true } }],
  };
  send = spyOn(actions, "send").mockReturnValue(true);
});
afterEach(() => {
  send.mockRestore();
  rt.state = previous;
  forgetBtw(id);
});

function event(payload, overrides = {}) {
  const state = getBtw(id);
  handle({
    type: "btw_event",
    session_id: id,
    conversation_id: state?.conversationId,
    request_id: state?.activeRequest?.requestId,
    event: payload,
    ...overrides,
  });
}
const completed = { kind: "completed", answer: "A", synthetic: false };

test("absent and false capabilities suppress commands and interception", () => {
  const builtin = [{ name: "btw", description: "provider" }];
  for (const value of [undefined, { supported: false }]) {
    session.btw = value;
    assert.deepEqual(btwCommands(builtin, value?.supported), []);
    assert.equal(interceptBtw(id, "/btw Q", false, assert.fail), false);
    openBtw(id);
    assert.equal(getBtw(id), undefined);
  }
  assert.equal(btwCommands(builtin, true).length, 1);
  session.btw = caps;
  assert.equal(interceptBtw(id, "/btw/file", false, assert.fail), false);
  assert.equal(send.mock.calls.length, 0);
});

test("mobile dismissal preserves draft and stream, fenced follow-ups stop at explicit discard", () => {
  openBtw(id);
  askBtw(id, "Q");
  const ask = send.mock.calls[0][0];
  event({ kind: "started" });
  event({ kind: "status", status: "Reading" });
  patchBtw(id, { draft: "next" });
  minimizeBtw(id);
  event({ kind: "delta", text: "a" });
  event({ kind: "delta", text: "b" });
  event(completed, { request_id: "old" });
  event(completed, { conversation_id: "foreign" });
  event(completed, { session_id: "other" });
  assert.equal(getBtw(id).activeRequest.streamingText, "ab");
  assert.equal(getBtw(id).activeRequest.status, "Reading");
  assert.equal(getBtw(id).minimized, true);
  assert.equal(send.mock.calls.length, 1);
  event(completed);
  openBtw(id);
  assert.equal(getBtw(id).draft, "next");
  askBtw(id, "next");
  const next = send.mock.calls[1][0];
  assert.deepEqual(next.history, [{ question: "Q", answer: "A" }]);
  assert.equal(next.conversation_id, ask.conversation_id);
  assert.notEqual(next.request_id, ask.request_id);
  event(completed, { request_id: ask.request_id });
  assert.equal(getBtw(id).activeRequest.question, "next");
  event({ kind: "error", message: "failed" });
  assert.deepEqual(getBtw(id).failed, { question: "next", message: "failed" });
  assert.equal(getBtw(id).activeRequest, null);
  discardBtw(id);
  assert.deepEqual(send.mock.calls.at(-1)[0], {
    type: "btw_discard",
    session_id: id,
    conversation_id: ask.conversation_id,
  });
  event(completed, { request_id: next.request_id, conversation_id: ask.conversation_id });
  assert.equal(getBtw(id), undefined);
  openBtw(id);
  assert.notEqual(getBtw(id).conversationId, ask.conversation_id);
  reconcileBtw([]);
  assert.equal(getBtw(id), undefined);
});

test("a failed question stays with its reason and only a tap sends it again, once", () => {
  openBtw(id);
  askBtw(id, "Q");
  const first = send.mock.calls[0][0];
  patchBtw(id, { draft: "typing" });
  event({ kind: "error", message: "Sign in again." });
  assert.deepEqual(getBtw(id).failed, { question: "Q", message: "Sign in again." });
  assert.equal(getBtw(id).draft, "typing");
  minimizeBtw(id);
  openBtw(id);
  assert.equal(send.mock.calls.length, 1);
  retryBtw(id);
  retryBtw(id);
  assert.equal(send.mock.calls.length, 2);
  const again = send.mock.calls[1][0];
  assert.equal(again.question, "Q");
  assert.notEqual(again.request_id, first.request_id);
  assert.equal(getBtw(id).failed, null);
  assert.equal(getBtw(id).activeRequest.question, "Q");
  assert.equal(getBtw(id).draft, "typing");
  event(completed);
  retryBtw(id);
  assert.equal(send.mock.calls.length, 2);
});

test("an unsent question is kept as failed, and Retry stops with the capability", () => {
  send.mockReturnValue(false);
  openBtw(id);
  askBtw(id, "Q");
  assert.equal(getBtw(id).failed.question, "Q");
  assert.equal(getBtw(id).activeRequest, null);
  send.mockReturnValue(true);
  session.btw = undefined;
  retryBtw(id);
  assert.equal(send.mock.calls.length, 1);
  assert.equal(getBtw(id).failed.question, "Q");
});

test("popup Escape unwinds Insert then Normal, Mod+. can only stop BTW", () => {
  const stack = new LayerStore(() => undefined);
  stack.push({ id: "panel", kind: "popup", label: "BTW" });
  openBtw(id);
  askBtw(id, "Q");
  assert.equal(stack.top()?.kind, "popup");
  assert.equal(btwKey({ key: "Escape" }, true), "normal");
  assert.equal(btwKey({ key: "Escape" }, false), "minimize");
  assert.equal(btwKey({ key: "j" }, true), null);
  assert.equal(btwKey({ key: "d", ctrlKey: true }, false), 0.5);
  assert.equal(btwKey({ key: "Enter", metaKey: true }, true), "send");
  for (const insert of [true, false])
    assert.equal(btwKey({ key: ".", ctrlKey: true }, insert), "stop");
  session.btw.cancel = false;
  cancelBtw(id);
  session.btw.cancel = true;
  cancelBtw(id);
  assert.deepEqual(
    send.mock.calls.map(([msg]) => msg.type),
    ["btw_ask", "btw_cancel"],
  );
  event({ kind: "cancelled" });
  assert.equal(getBtw(id).activeRequest, null);
  minimizeBtw(id);
  stack.remove("panel");
  assert.equal(stack.top(), undefined);
  assert.equal(getBtw(id).minimized, true);
});

test("promotion validates both receipt IDs, posts only completed exchanges and selects once", async () => {
  openBtw(id);
  askBtw(id, "Q");
  event(completed);
  const pick = [];
  const body = { exchanges: [{ question: "Q", answer: "A" }] };
  await assert.rejects(
    promoteBtwSession(id, body, async () =>
      Response.json({ session_id: "missing" }, { status: 201 }),
    ),
  );
  await promoteBtw(id, async () => {
    throw new Error("offline");
  });
  assert.equal(getBtw(id).error, "offline");
  await promoteBtw(
    id,
    async (source, data) => {
      assert.equal(source, id);
      assert.deepEqual(data, body);
      return promoteBtwSession("a/b", data, async (url, init) => {
        assert.equal(url, "/api/sessions/a%2Fb/btw/promote");
        assert.equal(init.method, "POST");
        assert.deepEqual(JSON.parse(init.body), body);
        return Response.json({ session_id: "fork", draft_id: "draft" }, { status: 201 });
      });
    },
    (target) => pick.push(target),
  );
  assert.deepEqual(pick, ["fork"]);
  assert.equal(getBtw(id), undefined);
});

// Mount the real submission hooks without rendering CM6 or browser chrome.
for (const surface of ["desktop", "mobile"])
  test(surface + " submit consumes /btw before queue delivery", () => {
    const doc = Object.assign(new EventTarget(), {
      querySelector: () => null,
      querySelectorAll: () => [],
    });
    const host = Object.assign(new EventTarget(), {
      nodeType: 1,
      tagName: "DIV",
      ownerDocument: doc,
    });
    const saved = ["document", "window", "IS_REACT_ACT_ENVIRONMENT"].map((key) => [
      key,
      Object.getOwnPropertyDescriptor(globalThis, key),
    ]);
    Object.assign(globalThis, {
      document: doc,
      window: Object.assign(new EventTarget(), { document: doc, HTMLIFrameElement: class {} }),
      IS_REACT_ACT_ENVIRONMENT: true,
    });
    let draft, desktop, value;
    const ref = {
      current: {
        clear: () => {
          value = "";
        },
        getValue: () => value,
      },
    };
    function Probe() {
      draft = useComposerDraftController(id, ref);
      desktop = usePromptSendController(id, ref, draft, null, null);
      return null;
    }
    const root = createRoot(host);
    const presented = rt.presentedState;
    // The composer sends only for a session that a list has.
    rt.presentedState = rt.state;
    try {
      act(() => root.render(createElement(Probe)));
      for (const text of ["/btw", "/btw Q"]) {
        value = text;
        act(() => draft.setText(text));
        act(() => {
          assert.ok(surface === "desktop" ? desktop.send({ mode: "send" }) : draft.submit());
        });
        assert.equal(value, "");
        assert.equal(getDraft(id).text, "");
        assert.equal(getBtw(id).open, true);
      }
      assert.deepEqual(
        send.mock.calls.map(([msg]) => [msg.type, msg.question]),
        [["btw_ask", "Q"]],
      );
    } finally {
      act(() => root.unmount());
      rt.presentedState = presented;
      for (const [key, desc] of saved)
        if (desc) Object.defineProperty(globalThis, key, desc);
        else delete globalThis[key];
    }
  });

for (const mobile of [false, true]) {
  test(
    (mobile ? "phone" : "desktop") + " panel loses support without retrying or losing the draft",
    async () => {
      const { BtwBody, BtwInput } = await import("./BtwContent");
      const { BrowserProductTheme } = await import("../browserProductTheme");
      const saved = rt.presentedState;
      const { renderToStaticMarkup } = await import("react-dom/server");
      const render = () => {
        rt.presentedState = rt.state;
        const props = { id, mobile, state: getBtw(id) };
        return renderToStaticMarkup(
          createElement(
            BrowserProductTheme,
            null,
            createElement(BtwBody, { ...props, scroll: { current: null } }),
            createElement(BtwInput, props),
          ),
        );
      };
      try {
        openBtw(id);
        askBtw(id, "Why?");
        event({ kind: "error", message: "Side question failed" });
        patchBtw(id, { draft: "kept" });
        assert.match(render(), /Retry/);
        session.btw = undefined;
        const html = render();
        assert.match(html, /Side questions do not work in this session\./);
        assert.doesNotMatch(html, /Retry|Side question failed|role="alert"/);
        assert.match(html, /Why\?/);
        assert.match(html, /<textarea[^>]*disabled[^>]*>kept/);
        assert.equal(send.mock.calls.length, 1);
      } finally {
        rt.presentedState = saved;
      }
    },
  );
}

test("a session refusal cannot be retried even before the capability update arrives", () => {
  openBtw(id);
  askBtw(id, "Q");
  event({ kind: "error", message: "Side questions do not work in this session." });
  retryBtw(id);
  assert.equal(send.mock.calls.length, 1);
});

for (const mobile of [false, true]) {
  test(
    (mobile ? "phone" : "desktop") +
      " explains a blocked side question and hides an absent feature",
    async () => {
      const { DesktopBtwButton } = await import("./DesktopBtwPanel");
      const { MobileBtwButton } = await import("./MobileBtwSheet");
      const { BrowserProductTheme } = await import("../browserProductTheme");
      const { renderToStaticMarkup } = await import("react-dom/server");
      const saved = rt.presentedState;
      try {
        rt.presentedState = rt.state;
        const render = () =>
          renderToStaticMarkup(
            createElement(
              BrowserProductTheme,
              null,
              mobile
                ? createElement(MobileBtwButton, { id, beforeOpen: assert.fail })
                : createElement(DesktopBtwButton, { id }),
            ),
          );
        session.btw = undefined;
        assert.doesNotMatch(render(), /<button/);
        session.btw = { ...caps, supported: false };
        const blocked = render();
        assert.match(blocked, /<button[^>]*disabled/);
        assert.match(blocked, /Side questions don’t work with a remote workspace\./);
        openBtw(id);
        assert.equal(getBtw(id), undefined);
        session.btw = caps;
        assert.match(render(), /<button/);
        assert.doesNotMatch(render(), /remote workspace/);
      } finally {
        rt.presentedState = saved;
      }
    },
  );
}
