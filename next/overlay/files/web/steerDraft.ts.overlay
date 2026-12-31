// Carry evidence only for display. Neither an operation ID nor its origin,
// retry rights or native delivery state changes when a draft is restored.
import { newServiceOnly } from "./src/auth/probeLater";
import { fromWire as decode } from "./src/queueWire";
import { recoveryDraftLabel as original } from "./src/wrapUpDelivery";
export { isRecoveryDraftId } from "./src/wrapUpDelivery";

export const fromWire: typeof decode = (list) => {
  const rows = decode(list);
  if (newServiceOnly()) list.forEach((wire, i) => {
    if ("refusedSteer" in wire && typeof wire.refusedSteer === "string" &&
        wire.id === "recovery-" + wire.refusedSteer && wire.id === wire.cmid && rows[i])
      Object.assign(rows[i], { refusedSteer: wire.refusedSteer });
  });
  return rows;
};

export function recoveryDraftLabel(row: Parameters<typeof original>[0]): string {
  if (newServiceOnly() && "refusedSteer" in row && typeof row.refusedSteer === "string" &&
      row.id === "recovery-" + row.refusedSteer && row.cmid === row.id)
    return "The original Steer was not delivered.";
  return original(row);
}
