import { Typography } from "@mui/material";
import type { ReactNode } from "react";
import type { ConfigOption, SessionMeta } from "../protocol";
import { HeldSection } from "./HeldSection";
import { ServiceGate } from "./ServiceGate";
import { heldReason, type ServiceFunction } from "./serviceFunctions";
import { useSessionMeta } from "./sessionOffers";

const optionFunction = (option: ConfigOption): ServiceFunction =>
  option.id === "mode" ? "composer.mode" : "composer.model";

export const heldOption = (
  session: string,
  row: SessionMeta | undefined,
  option: ConfigOption,
): string | undefined => heldReason(optionFunction(option), session, row);

/** Without a single option there is nothing to wait for: say so instead. */
export function HeldOptions({
  session,
  options,
}: {
  session: SessionMeta | undefined;
  options: readonly ConfigOption[];
}): React.JSX.Element | null {
  const reason = session && heldReason("composer.model", session.id, session);
  return options.length === 0 && reason ? (
    <HeldSection
      title={<Typography variant="body2">Access, model and effort</Typography>}
      reason={reason}
    />
  ) : null;
}

/** One agent option of a session: the access mode is offered on its own, the
 * model and its effort together. A chosen mode counts from the next prompt. */
export function OptionGate({
  session,
  option,
  children,
}: {
  session: string;
  option: ConfigOption;
  children: ReactNode;
}): React.JSX.Element {
  const row = useSessionMeta(session);
  return (
    <ServiceGate
      block
      fn={optionFunction(option)}
      session={session}
      offers={row}
    >
      {children}
    </ServiceGate>
  );
}

/** The options as the pickers show them: while an earlier access mode still
 * runs, the option says so where it explains itself. */
export function optionsWithNotice(
  options: readonly ConfigOption[],
  now: string | undefined,
): ConfigOption[] {
  return options.map((option) =>
    option.id === "mode" && now
      ? {
          ...option,
          description: `From the next prompt. Until then ${
            option.options.find((row) => row.value === now)?.name ?? now
          }.`,
        }
      : option,
  );
}
