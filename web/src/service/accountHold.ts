import type { ServiceRow } from "./serviceRow";

/** The provider wants a decision of the account holder. These never offer a
 * release here. The workers of the account are ended for the same reasons. */
const DECISION = new Set([
  "verification_required",
  "suspended",
  "policy_violation",
  "end_account_workers",
]);
const CHECK_FIRST = "Check the account in the provider's own program before you release it.";
const PLACE = "Release it in Settings, Accounts & sign-in";

export const barsRelease = (reasons: readonly string[]): boolean =>
  reasons.some((reason) => DECISION.has(reason));

/** Only a person goes on here. With a decision open at the provider this is
 * so for a living worker too, and nothing on the page asks to continue. */
export const heldBack = (row: ServiceRow | undefined): boolean =>
  row?.next_again !== undefined || barsRelease(row?.next_holds ?? []);

const barred = (provider: string): string =>
  `Do not release this account here. ${provider === "antigravity" ? "Google" : "The provider"} asks for a decision by the account holder; check it in the provider's own program first.`;

/** What a session on a held account says. */
export function heldSessionText(reasons: readonly string[], provider: string): string {
  if (barsRelease(reasons)) return barred(provider);
  if (reasons.includes("unknown_refusal"))
    return `The account is on hold. ${CHECK_FIRST} ${PLACE}, then press Resume here.`;
  return `The account is on hold. ${PLACE}. Then press Resume here.`;
}

/** What the account itself says before anybody releases it. */
export function heldAccountText(reasons: readonly string[], provider: string): string {
  if (barsRelease(reasons)) return barred(provider);
  return reasons.includes("unknown_refusal")
    ? CHECK_FIRST
    : "Look at the account with the provider first.";
}

/** A waiting message must not name a next step that the hold forbids. */
export const waitingText = (reason: string, holds: readonly string[] | undefined): string =>
  holds && barsRelease(holds) ? "The account is on hold. Nothing is sent." : reason;
