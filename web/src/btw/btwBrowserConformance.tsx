import { flushSync } from "react-dom";
import { createRoot } from "react-dom/client";
import { BrowserProductTheme } from "../browserProductTheme";
import { DesktopWorkspaceProvider } from "../desktop/DesktopWorkspaceController";
import { DesktopCommandProvider } from "../desktop/commands/DesktopCommandProvider";
import { getTopDesktopFocusLayer } from "../desktop/desktopLayerFocusStore";
import type { Inbound, SessionMeta } from "../protocol";
import { rt } from "../store/state";
import { SurfaceScope } from "../surface/SurfaceProfile";
import { classifySurface } from "../surface/profile";
import { DesktopBtwButton, DesktopBtwPanel } from "./DesktopBtwPanel";
import { MobileBtwButton, MobileBtwSheet } from "./MobileBtwSheet";
import { forgetBtw, getBtw, patchBtw } from "./btwStore";

function check(value: unknown, message: string): asserts value {
  if (!value) throw new Error("BTW: " + message);
}

export async function runBtwBrowserConformance() {
  const id = "btw-fixture";
  const saved = rt.state;
  const { socket, socketReady } = rt;
  const frames: Inbound[] = [];
  rt.socketReady = true;
  rt.socket = {
    readyState: WebSocket.OPEN,
    send: (message: string) => frames.push(JSON.parse(message)),
  } as unknown as WebSocket;
  const presented = rt.presentedState;
  const session = {
    id,
    btw: {
      supported: true,
      multi_turn: true,
      cancel: true,
      streaming: true,
      promote_native: false,
    },
  } as SessionMeta;
  const host = document.createElement("div");
  document.body.append(host);
  const root = createRoot(host);
  const pause = () => new Promise((resolve) => setTimeout(resolve, 80));
  const profile = (desktop: boolean) =>
    classifySurface({
      finePointer: desktop,
      hover: desktop,
      tabletWidth: desktop,
      touchCapable: !desktop,
      desktopHost: desktop,
    });
  const press = (key: string, code: string, ctrlKey = false) =>
    flushSync(() => {
      document.activeElement?.dispatchEvent(
        new KeyboardEvent("keydown", { key, code, ctrlKey, bubbles: true, cancelable: true }),
      );
    });
  try {
    rt.presentedState = rt.state = { ...saved, sessionsById: new Map([[id, session]]) };
    flushSync(() =>
      root.render(
        <SurfaceScope profile={profile(true)}>
          <BrowserProductTheme>
            <DesktopWorkspaceProvider>
              <DesktopCommandProvider>
                <div style={{ position: "relative", height: 500 }}>
                  <DesktopBtwButton id={id} />
                  <DesktopBtwPanel id={id} />
                  <input aria-label="Main prompt" defaultValue="keep" />
                </div>
              </DesktopCommandProvider>
            </DesktopWorkspaceProvider>
          </BrowserProductTheme>
        </SurfaceScope>,
      ),
    );
    const click = (selector: string) =>
      flushSync(() => {
        const button = host.querySelector<HTMLButtonElement>(selector);
        check(button, "missing " + selector);
        button.click();
      });
    click("button");
    await pause();
    check(
      document.activeElement?.matches('textarea[aria-label="Side question"]'),
      "direct Insert focus",
    );
    check(getTopDesktopFocusLayer()?.kind === "popup", "registered popup");
    flushSync(() => patchBtw(id, { draft: "side" }));
    press("Enter", "Enter", true);
    press(".", "Period", true);
    check(
      frames.map((frame) => frame.type).join() === "btw_ask,btw_cancel",
      "only BTW receives Send and Stop",
    );
    flushSync(() =>
      patchBtw(id, { activeRequest: null, exchanges: [{ question: "side", answer: "answer" }] }),
    );
    check(
      host.querySelector<HTMLElement>("[data-btw-body]")!.clientHeight > 0,
      "answer is visible",
    );
    press("Escape", "Escape");
    check(document.activeElement?.matches('[role="dialog"]'), "Normal focus");
    press("Escape", "Escape");
    check(
      getBtw(id)?.minimized && !getTopDesktopFocusLayer(),
      "minimized popup released focus layer",
    );
    click("[data-btw-panel] button");
    const main = host.querySelector("input")!;
    flushSync(() => main.focus());
    check(main.value === "keep" && getBtw(id)?.minimized, "main draft and focus");
    flushSync(() =>
      root.render(
        <SurfaceScope profile={profile(false)}>
          <BrowserProductTheme>
            <MobileBtwButton id={id} beforeOpen={() => {}} />
            <MobileBtwSheet id={id} />
          </BrowserProductTheme>
        </SurfaceScope>,
      ),
    );
    click('button[aria-label="Ask a side question"]');
    await pause();
    const sheet = document.querySelector<HTMLElement>(
      '[role="dialog"][aria-label="Side question"]',
    );
    check(sheet, "mobile sheet");
    await new Promise((resolve) => setTimeout(resolve, 400));
    check(sheet.offsetHeight < innerHeight * 0.9, "conversation stays visible above the sheet");
    check(
      sheet.querySelector<HTMLElement>("[data-btw-body]")!.clientHeight > 0,
      "sheet answer is visible",
    );
    const failed = { question: "failed question", message: "Sign in again." };
    flushSync(() => patchBtw(id, { draft: "kept", failed }));
    check(sheet.textContent?.includes(failed.question), "failed question stays visible");
    const retry = [...sheet.querySelectorAll("button")].find((b) => b.textContent === "Retry");
    check(retry, "Retry beside the failed question");
    flushSync(() => retry.click());
    flushSync(() => retry.click());
    check(
      frames.filter((frame) => frame.type === "btw_ask").length === 2,
      "Retry sends the question once",
    );
    flushSync(() => patchBtw(id, { activeRequest: null }));
    const close = sheet.querySelector<HTMLButtonElement>('button[aria-label="Close"]');
    check(close, "close button");
    const target = close.getBoundingClientRect();
    check(
      target.width >= 44 &&
        target.height >= 44 &&
        close.contains(
          document.elementFromPoint(target.x + target.width / 2, target.y + target.height / 2),
        ),
      "close button is a visible 44px target",
    );
    flushSync(() => close.click());
    await new Promise((resolve) => setTimeout(resolve, 400));
    check(getBtw(id)?.minimized && getBtw(id)?.draft === "kept", "close preserves the question");
    check(frames.length === 3, "closing never discards");
  } finally {
    root.unmount();
    host.remove();
    forgetBtw(id);
    rt.socket = socket;
    rt.socketReady = socketReady;
    rt.state = saved;
    rt.presentedState = presented;
  }
}
