import { strictJson } from "../../contract/strict-json.ts";
import * as S from "./contract.generated.ts";

interface View {
  readonly items: readonly {
    readonly id: string;
    readonly text: string;
    readonly location: S.T_PromptState;
    readonly reason: string;
    readonly reply?: S.T_ReplyRef;
  }[];
  readonly start: S.T_StartView;
  readonly answers: readonly {
    readonly decision: S.T_Decision;
    readonly status: S.T_Status;
  }[];
  readonly notices: readonly {
    readonly notice: S.T_Notice;
    readonly status: S.T_Status;
  }[];
  readonly waitingForPerson: readonly (S.T_Decision & {
    readonly question: S.T_Question & { readonly text: string | undefined };
  })[];
  readonly unconfirmed: readonly S.T_Notice[];
  readonly packAvailable: boolean;
}

// Native history is authoritative even when the actor cannot be loaded.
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
  const items = native.items.map(
    ({ id, text, status: location, reason, reply }) => ({
      id,
      text,
      location,
      reason,
      ...(reply === undefined ? {} : { reply }),
    }),
  );
  const state = readState(data);
  const s = state?.session === native.session ? state : undefined;
  const waitingForPerson =
    s === undefined ||
    s.restored ||
    s.cursor.stopped ||
    s.cursor.missing_until !== 0
      ? []
      : s.decisions
          .filter((d) => d.answer_id === undefined)
          .map((d) => {
            const q = d.question;
            const match = native.questions?.filter(
              (n) =>
                n.source.session === native.session &&
                n.source.epoch === q.source.epoch &&
                n.source.sequence === q.source.sequence &&
                n.source.attempt_id === q.source.attempt_id &&
                n.request === q.request,
            );
            const text = match?.length === 1 ? match[0]?.text : undefined;
            return { ...d, question: { ...q, text } };
          });
  const answers = [...(native.answers ?? []), ...(s?.decisions ?? [])].flatMap(
    (decision) =>
      decision.answer_id === undefined
        ? []
        : [{ decision, status: status(decision.answer_id) }],
  );
  const notices = native.notices.map((notice) => ({
    notice,
    status: status(notice.id),
  }));
  const unconfirmed = notices.flatMap((n) =>
    n.status === "written" || n.status === "not_written" ? [] : [n.notice],
  );
  return {
    items,
    start: native.start,
    answers,
    notices,
    waitingForPerson,
    unconfirmed,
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
