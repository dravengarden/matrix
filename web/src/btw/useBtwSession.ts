import { joinedSession } from "../joinedSession";
import { useLiveSide } from "./liveSide";
import { copyText } from "../clipboard";
import { forkAvailability } from "../sessionFork";
import { notify, useStoreSelector } from "../store/state";

export function useBtwCaps(id: string) {
  const live = useLiveSide(id);
  const current = useStoreSelector((s) => s.sessionsById.get(id)?.btw);
  return joinedSession(id) ? live : current;
}

export function useBtwFork(id: string) {
  return useStoreSelector((s) => {
    const session = s.sessionsById.get(id);
    return (
      !joinedSession(id) &&
      session &&
      session.status !== "starting" &&
      forkAvailability(session, s.machines)
    );
  });
}

export function copyAnswer(answer: string) {
  void copyText(answer)
    .then((ok) => notify(ok ? "Copied" : "Could not copy answer", ok ? "info" : "warning"))
    .catch(() => notify("Could not copy answer", "warning"));
}
