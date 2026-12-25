import type { Alarm, AlarmKind, Delivery, Priority, Receiver } from "./alarm";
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

const TITLES = {
  home_silent: { opened: "Home is silent", resolved: "Home reports again" },
  matrix_not_answering: { opened: "Matrix does not answer", resolved: "Matrix answers again" },
} as const satisfies Record<AlarmKind, Record<Alarm["state"], string>>;

const REASONS = {
  no_report: "The control plane gets no report from this Home.",
  failing: "The Home reports, but the health check of Matrix fails.",
  unreachable: "The Home reports, but Matrix does not answer its health check.",
} as const satisfies Record<Alarm["reason"], string>;

/** The only place that knows the event format of Hermes (POST /api/events). */
export function hermesEvent(alarm: Alarm) {
  const resolved = alarm.state === "resolved";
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
    ...(resolved ? { tier: "L2", severity: "info" } : PRIORITY[alarm.priority]),
    // Never held back for an opinion of a model.
    triage_policy: "human_direct",
    title: `${TITLES[alarm.kind][alarm.state]}: ${alarm.home}`,
    body: resolved ? `Ended. Began at ${alarm.opened_at}.` : REASONS[alarm.reason],
    labels,
    created_at: alarm.at,
  };
}

export function hermesReceiver(
  url: string,
  token: string,
  send: (request: Request) => Promise<Response>,
): Receiver {
  return {
    async deliver(alarm): Promise<Delivery> {
      try {
        const response = await send(
          new Request(url, {
            method: "POST",
            redirect: "manual",
            signal: AbortSignal.timeout(15_000),
            headers: { authorization: `Bearer ${token}`, "content-type": "application/json" },
            body: JSON.stringify(hermesEvent(alarm)),
          }),
        );
        const answer = parseJson(await response.text());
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
