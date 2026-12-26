import type { Alarm, Delivery, OwnCause, Priority, Receiver } from "./alarm";
import type { HomeAlarmReason } from "./home-alarm";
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

interface Text {
  readonly title: string;
  readonly body: string;
}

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
  no_list: {
    title: "Matrix alarms are not readable",
    body: "The Home reports, but not what Matrix has stopped. New alarms of Matrix may be missing.",
  },
  broken_list: {
    title: "Matrix alarms are not readable",
    body: "Some alarms of Matrix have an unknown form and are missing here.",
  },
} as const satisfies Record<OwnCause["reason"], Text>;

const BY_HAND = "Nothing says when this is over: close this episode yourself.";

/** What went over its limit, or happened. */
const HOME_TEXTS = {
  lane: "One actor used up what it may do by itself.",
  new_actors: "Messages made too many new actors.",
  home: "The automatic work of the whole Home used up its limit.",
  prompts: "A session or an account used up its automatic prompts.",
  attempts: `Something was tried too often. ${BY_HAND}`,
  failed_turns: `An actor fails on the same input again and again. ${BY_HAND}`,
  starts: "Matrix was started too often.",
  slow: "Actors are too slow.",
  writer_stuck: "No work is stored, so nothing goes on.",
  holds_unavailable: "Matrix does not know which rows of the account holds are the right ones.",
  machines_unavailable: "Matrix does not know which rows of the Machines are the right ones.",
  other: "Matrix gives a reason that this program does not know.",
} as const satisfies Record<HomeAlarmReason, string>;

const WORK_TEXTS = {
  waits: {
    title: "Automatic work waits",
    body:
      "It waits until you release it on the host of this Home. " +
      "Your own prompts still go through.",
  },
  slowed: { title: "Automatic work is slowed", body: "It goes on slowly by itself." },
  counted: { title: "Automatic work is over its limit", body: "Nothing was stopped." },
  unknown: { title: "Alarm of Matrix", body: "" },
} as const;

function textOf(alarm: Alarm): Text {
  switch (alarm.kind) {
    case "home_silent":
    case "matrix_not_answering":
    case "alarms_unreadable":
      return TEXTS[alarm.reason];
    case "writer_stuck":
      return { title: "Matrix cannot store anything", body: HOME_TEXTS.writer_stuck };
    case "domain_unavailable":
      return {
        title: "Matrix needs your choice",
        body:
          `${HOME_TEXTS[alarm.reason]} What needs them waits. Look with ` +
          "`matrix operator home-domains` on the host of this Home, and choose there.",
      };
    case "unknown":
      return { title: WORK_TEXTS.unknown.title, body: "This program does not know its kind." };
    case "work_held": {
      const { reason, work } = alarm;
      const { title, body } = WORK_TEXTS[work];
      // Without a hold there is nothing to release.
      const alone = reason === "attempts" || reason === "failed_turns";
      return { title, body: alone ? HOME_TEXTS[reason] : `${HOME_TEXTS[reason]} ${body}`.trim() };
    }
  }
}

/** The only place that knows the event format of Hermes (POST /api/events). */
export function hermesEvent(alarm: Alarm) {
  const resolved = alarm.state === "resolved";
  const { title, body } = textOf(alarm);
  const labels: Record<string, string> = {
    incident: alarm.incident,
    priority: alarm.priority,
    state: alarm.state,
    kind: alarm.kind,
    reason: alarm.reason,
  };
  if (alarm.target.type !== "home") labels["target"] = `${alarm.target.type} ${alarm.target.alias}`;
  if ("work" in alarm) labels["work"] = alarm.work;
  for (const [name, count] of Object.entries(alarm.counts)) labels[name] = String(count);
  return {
    version: 1,
    id: alarm.id,
    // One episode for the whole incident. The label `state: "resolved"` closes it.
    episode_key: `matrix/${alarm.incident}`,
    source: "matrix-control-plane",
    machine: alarm.home,
    kind: "incident",
    ...(resolved ? { tier: "L2", severity: "info" } : PRIORITY[alarm.priority]),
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
