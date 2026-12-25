import type { Alarm, Delivery, Priority, Receiver } from "./alarm";
import { isFields, parseJson } from "./values";

/** Accepts everything and only writes it to the log. For trials: nobody is told. */
export const logReceiver: Receiver = {
  deliver(alarm) {
    console.log(JSON.stringify({ event: "alarm_not_sent", alarm }));
    return Promise.resolve("accepted");
  },
};

const PRIORITY = {
  P1: { tier: "L3", severity: "critical" },
  P2: { tier: "L3", severity: "error" },
  P3: { tier: "L2", severity: "warning" },
} as const satisfies Record<Priority, object>;

const TEXTS = {
  no_report: {
    title: "Home is silent",
    body: "The control plane gets no report from this Home.",
  },
  never_reported: {
    title: "Home has never reported",
    body: "This Home is in the settings but has never reported. Check its unit and its key.",
  },
  failing: {
    title: "Matrix is not healthy",
    body: "The Home reports, but the health check of Matrix fails.",
  },
  unreachable: {
    title: "Matrix does not answer",
    body: "The Home reports, but Matrix does not answer its health check.",
  },
} as const satisfies Record<Alarm["reason"], { title: string; body: string }>;

/** The only place that knows the event format of Hermes (POST /api/events). */
export function hermesEvent(alarm: Alarm) {
  const resolved = alarm.state === "resolved";
  const { title, body } = TEXTS[alarm.reason];
  const labels: Record<string, string> = {
    incident: alarm.incident,
    priority: alarm.priority,
    state: alarm.state,
    kind: alarm.kind,
    reason: alarm.reason,
  };
  for (const [name, count] of Object.entries(alarm.counts)) labels[name] = String(count);
  return {
    version: 1,
    id: alarm.id,
    // Hermes only counts, and does not show, a second event of an episode within 30
    // minutes. So each change of state of each incident is an episode of its own.
    episode_key: `matrix/${alarm.incident}/${alarm.state}`,
    source: "matrix-control-plane",
    machine: alarm.home,
    kind: "incident",
    // The end keeps the tier, because Hermes sends only L3 to the phone. Anything below
    // "critical" arrives there without a sound.
    ...PRIORITY[alarm.priority],
    ...(resolved ? { severity: "info" } : {}),
    // Never held back for an opinion of a model.
    triage_policy: "human_direct",
    title: `${resolved ? "Ended: " : ""}${title}: ${alarm.home}`,
    body: resolved ? `Began at ${alarm.opened_at}.` : body,
    labels,
    created_at: alarm.at,
  };
}

/** Sends, reads the whole answer, and gives up after some seconds. */
export type Send = (request: Request) => Promise<{ status: number; text: string }>;

export function hermesReceiver(url: string, token: string, send: Send): Receiver {
  return {
    async deliver(alarm): Promise<Delivery> {
      try {
        const response = await send(
          new Request(url, {
            method: "POST",
            redirect: "manual",
            headers: { authorization: `Bearer ${token}`, "content-type": "application/json" },
            body: JSON.stringify(hermesEvent(alarm)),
          }),
        );
        const answer = parseJson(response.text);
        if (response.status === 202 && isFields(answer) && answer["accepted"] === true) {
          return "accepted";
        }
        const busy = response.status === 429 || response.status >= 500;
        return busy ? "retry" : "refused";
      } catch {
        return "retry";
      }
    },
  };
}
