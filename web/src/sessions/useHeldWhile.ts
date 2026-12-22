import { useRef } from "react";

/** The value from just before `held` became true, for as long as it is. */
export function useHeldWhile<T>(held: boolean, value: T): T {
  const kept = useRef(value);
  if (!held) kept.current = value;
  return kept.current;
}
