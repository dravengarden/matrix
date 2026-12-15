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
      document.activeElement?.matches('textarea[aria-label="BTW question"]'),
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
    click('button[aria-label="Ask BTW"]');
    await pause();
    const sheet = document.querySelector<HTMLElement>("[data-detent-sheet]:has([data-btw-header])");
    check(
      sheet && Math.abs(sheet.offsetHeight - innerHeight * 0.58) < 4,
      "raised sheet height " + sheet?.offsetHeight,
    );
    check(
      sheet.querySelector<HTMLElement>("[data-btw-body]")!.clientHeight > 0,
      "sheet answer is visible",
    );
    flushSync(() => sheet.querySelector<HTMLButtonElement>("[data-btw-header] button")?.click());
    check(Math.abs(sheet.offsetHeight - innerHeight * 0.88) < 4, "expanded sheet height");
    flushSync(() => patchBtw(id, { draft: "kept" }));
    flushSync(() => sheet.querySelector<HTMLButtonElement>('[aria-label="Minimize BTW"]')?.click());
    check(getBtw(id)?.minimized && getBtw(id)?.draft === "kept", "dismiss preserves question");
    check(frames.length === 2, "minimize never discards");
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
