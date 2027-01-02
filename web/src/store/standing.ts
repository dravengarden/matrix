/** What the service has of a session, and how far this page was given it. */
export interface Standing {
  readonly last: number;
  readonly given: number;
  readonly changed: number;
}

/** Undefined while the service has not named the session on this line. */
export const standing = (session: string): Standing | undefined =>
  (globalThis as { matrixStanding?: (session: string) => Standing | undefined }).matrixStanding?.(session);
