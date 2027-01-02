// What needs a sign-in from the last five minutes answers 428. The page then
// leads to a new one and back to the place of the change. Nothing is sent again.
/** Where the change is made. `of` is its session or its Machine. */
export interface FreshSignIn {
  readonly place: "agents" | "defaults" | "extensions" | "skills" | "tools" | "translation";
  readonly of?: string;
}

declare global {
  /** Drawn by the page (web/FreshSignIn.tsx). Absent until then. */
  var matrixFreshSignIn: ((where: FreshSignIn) => void) | undefined;
}

export const freshSignIn = (where: FreshSignIn): void => globalThis.matrixFreshSignIn?.(where);
