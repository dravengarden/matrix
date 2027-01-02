// A page that starts again by itself, over and over, is worse than the fault it
// wants to leave. So it may do that twice within a minute. After that it stays
// as it is, and only a press starts it again. The count is kept by an inline
// script in `index.html`, because the page can also fail before its modules run.
// The end of a sign-in does not ask: what it removes must not stay on the screen.

export const STARTS_HELD = "matrix-starts-held";

function ask(onlyAsk: boolean): boolean {
  const guard: unknown = Reflect.get(globalThis, "matrixStartAgain");
  return typeof guard !== "function" || Reflect.apply(guard, undefined, [onlyAsk]) !== false;
}

/** Whether the page could start again now. Counts nothing and holds nothing. */
export const mayStartAgain = (): boolean => ask(true);

/** To be called right before the page starts again by itself. `false`: it stays. */
export const startAgain = (): boolean => ask(false);

export const startsHeld = (): boolean => Reflect.get(globalThis, "matrixStartsHeld") === true;
