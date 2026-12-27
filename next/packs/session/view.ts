import { strictJson } from "../../contract/strict-json.ts";
import * as S from "./contract.generated.ts";

interface Item {
  readonly id: string;
  readonly text: string;
  readonly location: "waiting" | "kept" | "unknown" | "delivered";
  readonly reason: string;
  readonly link?: string;
}
interface View {
  readonly items: readonly Item[];
  readonly start:
    | {
        readonly id: string;
        readonly status: S.T_Status;
        readonly reason: string;
      }
    | undefined;
  readonly answers: readonly {
    readonly decision: S.T_Decision;
    readonly status: S.T_Status;
  }[];
  readonly notices: readonly {
    readonly notice: S.T_Notice;
    readonly status: S.T_Status;
  }[];
  readonly waitingForPerson: readonly S.T_Decision[];
  readonly unconfirmed: readonly S.T_Notice[];
  readonly originalSession: string | undefined;
  readonly packAvailable: boolean;
}

// Native history remains readable with no Pack state. A missing receipt for
// a referenced attempt is unresolved, never proof of non-delivery.
export function view(data: string, raw: unknown): View | S.Refusal {
  const native = S.decodeHistory(raw);
  if (native instanceof S.Refusal) return native;
  const attempts = new Map(
    native.attempts.map((a) => [a.attempt_id, a.status]),
  );
  if (
    attempts.size !== native.attempts.length ||
    new Set(native.items.map((i) => i.id)).size !== native.items.length
  )
    return new S.Refusal("history", "Repeated identity.");
  const status = (id: S.T_Key): S.T_Status => attempts.get(id) ?? "unknown";
  const link = "/sessions/" + encodeURIComponent(native.original_session);
  const items = native.items.map((item): Item => {
    const row = { id: item.id, text: item.text };
    const result =
      item.attempt_id === undefined ? "pending" : status(item.attempt_id);
    switch (result) {
      case "pending":
        return {
          ...row,
          location: "waiting",
          reason: "Waiting for a turn or a delivery result.",
        };
      case "written":
        return { ...row, location: "delivered", reason: "Delivered." };
      case "not_written":
        return {
          ...row,
          location: "kept",
          reason: "Not written. Text kept for a person.",
        };
      case "held_as_draft":
      case "unknown":
        return {
          ...row,
          location: "unknown",
          reason: "Delivery unknown. Check the original session.",
          link,
        };
    }
  });
  const id = native.start_id;
  const start =
    id === undefined
      ? undefined
      : { id, status: status(id), reason: startReason(status(id)) };
  const state = readState(data);
  const s = state?.session === native.session ? state : undefined;
  const waitingForPerson =
    s === undefined || s.restored
      ? []
      : s.decisions.filter((d) => !d.closed && d.answer_id === undefined);
  const unresolved = (key: S.T_Key) =>
    status(key) === "unknown" || status(key) === "held_as_draft";
  const answers =
    s?.decisions.flatMap((decision) =>
      decision.answer_id === undefined
        ? []
        : [{ decision, status: status(decision.answer_id) }],
    ) ?? [];
  const notices =
    s?.notices.map((notice) => ({ notice, status: status(notice.id) })) ?? [];
  const unconfirmed =
    s?.notices.filter((n) => status(n.id) === "pending" || unresolved(n.id)) ??
    [];
  const check =
    items.some((i) => i.link !== undefined) ||
    (id !== undefined && unresolved(id)) ||
    s?.restored === true ||
    unconfirmed.some((n) => unresolved(n.id)) ||
    s?.decisions.some(
      (d) => d.answer_id !== undefined && unresolved(d.answer_id),
    ) === true;
  return {
    items,
    answers,
    notices,
    start,
    waitingForPerson,
    unconfirmed,
    originalSession: check ? link : undefined,
    packAvailable: s !== undefined,
  };
}
function readState(data: string): S.T_State | undefined {
  try {
    const state = S.decodeState(strictJson(data, 1048576, 24));
    return state instanceof S.Refusal ? undefined : state;
  } catch {
    return undefined;
  }
}
function startReason(status: S.T_Status): string {
  switch (status) {
    case "pending":
      return "Starting worker.";
    case "written":
      return "Start confirmed.";
    case "not_written":
      return "Start refused.";
    case "unknown":
    case "held_as_draft":
      return "Start unknown. Check the original session.";
  }
}
