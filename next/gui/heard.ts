/** A part of a list, of a conversation or of the offers has come just now. The
 *  page's loading screen reads it (web/src/lineWait.ts) and so tells a slow
 *  line from a start that is stuck. Small answers alone, as of the sign-in, do
 *  not count: with them a stuck start would look alive for ever. */
export function heard(): void {
  Reflect.set(globalThis, "matrixHeardAt", Date.now());
}
