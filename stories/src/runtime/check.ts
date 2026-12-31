/** Fails a play function, or lets `waitFor` try again. */
export function check(condition: unknown, what: string): asserts condition {
  if (!condition) throw new Error(what);
}
