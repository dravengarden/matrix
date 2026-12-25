/** One streamed reply is one bubble with its text once, also when a subagent
 *  row arrived right after its first chunk and the transcript was read again
 *  after a reconnect. Rendered by the real Transcript on both surfaces. */
import { flushSync } from "react-dom";
import { createRoot } from "react-dom/client";
import { CssBaseline } from "@mui/material";
import { BrowserProductTheme } from "../browserProductTheme";
import type { Envelope } from "../protocol";
import { applyEnvelope, mergeSnapshot } from "../storeTimeline";
import { beginStreamEpoch } from "../streamFold";
import { SUBAGENT_UPDATE } from "../subagents";
import { classifySurface } from "../surface/profile";
import { SurfaceContext } from "../surface/SurfaceProfile";
import { Transcript } from "../Transcript";

const REST = "面 first sentence. Last sentence。";
const surfaces = {
  Desktop: { finePointer: true, hover: true, tabletWidth: true, touchCapable: false, desktopHost: true },
  Mobile: { finePointer: false, hover: false, tabletWidth: false, touchCapable: true, desktopHost: false },
};

function occurrences(text: string, part: string): number {
  return text.split(part).length - 1;
}

async function painted(root: HTMLElement, count: number, label: string): Promise<void> {
  let seen = 0;
  for (let attempt = 0; attempt < 100; attempt += 1) {
    await new Promise((resolve) => setTimeout(resolve, 25));
    seen = occurrences(root.textContent ?? "", "Last sentence");
    if (seen === count) break;
  }
  if (seen !== count) throw new Error(`${label}: the reply is painted ${seen} times, expected ${count}`);
}

export async function runStreamedMessageBrowserConformance(): Promise<string[]> {
  const passed: string[] = [];
  for (const [name, capabilities] of Object.entries(surfaces)) {
    const sessionId = `streamed-${name}`;
    const update = (seq: number, fields: Record<string, unknown>): Envelope =>
      ({ session_id: sessionId, seq, kind: "update", update: fields }) as Envelope;
    const chunk = (seq: number, text: string, messageId = "m"): Envelope =>
      update(seq, { sessionUpdate: "agent_message_chunk", messageId, content: { type: "text", text } });
    const child = update(12, {
      sessionUpdate: SUBAGENT_UPDATE, sessionId: "child", revision: 1, title: "Explore", state: "running", observedSeq: 12,
    });
    const prompt = update(10, { sessionUpdate: "user_message_chunk", content: { type: "text", text: "Question" } });
    const container = document.createElement("div");
    container.style.cssText = `position:fixed;inset:0 auto auto 0;height:640px;width:${name === "Mobile" ? 390 : 1100}px;display:flex`;
    document.body.append(container);
    const root = createRoot(container);
    let timelines = new Map<string, Envelope[]>();
    const render = (): void =>
      flushSync(() =>
        root.render(
          <SurfaceContext.Provider value={classifySurface(capabilities)}>
            <BrowserProductTheme>
              <CssBaseline />
              <Transcript
                sessionId={sessionId}
                timeline={timelines.get(sessionId) ?? []}
                status="running"
                provider="codex"
                cwd="/synthetic"
                loading={false}
                connected
              />
            </BrowserProductTheme>
          </SurfaceContext.Provider>,
        )
      );
    try {
      for (const event of [prompt, chunk(11, "界"), child, chunk(13, REST)]) timelines = applyEnvelope(timelines, event);
      render();
      await painted(container, 1, `${name} live`);
      beginStreamEpoch();
      timelines = mergeSnapshot(timelines, sessionId, [prompt, chunk(11, `界${REST}`), child], 13);
      render();
      await painted(container, 1, `${name} after the read`);
      if (!container.textContent?.includes(`界${REST}`)) throw new Error(`${name}: the reply is not whole`);
      passed.push(`${name}: a reply split by a subagent row stays one bubble with its text once`);
      timelines = applyEnvelope(timelines, update(14, { sessionUpdate: "tool_call", toolCallId: "t", title: "Read", status: "completed" }));
      timelines = applyEnvelope(timelines, chunk(15, `界${REST}`, "n"));
      render();
      await painted(container, 2, `${name} equal messages`);
      passed.push(`${name}: another message with the same text stays`);
    } finally {
      flushSync(() => root.unmount());
      container.remove();
    }
  }
  return passed;
}
