import { type Dispatch, type SetStateAction, useCallback, useRef, useState } from "react";

/** `useState` whose setter drops a value equal to the last one set.
 *
 * React drops an equal set only on an idle component. In the effects of a
 * commit that updated the component it schedules one more synchronous render
 * first, so an effect that "resets" state to what it already is costs a render
 * of the whole subtree's owner before the first frame. For plain flags and
 * values: an updater sees the last value set, not a pending transition's base.
 */
export function useSettledState<T>(initial: T | (() => T)): [T, Dispatch<SetStateAction<T>>] {
  const [value, setValue] = useState(initial);
  const latest = useRef(value);
  const set = useCallback((next: SetStateAction<T>): void => {
    const resolved =
      typeof next === "function" ? (next as (previous: T) => T)(latest.current) : next;
    if (Object.is(resolved, latest.current)) return;
    latest.current = resolved;
    setValue(() => resolved);
  }, []);
  return [value, set];
}
