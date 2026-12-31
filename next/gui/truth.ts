// JSON fields and regex matches may mix absent, false and empty values.
export function isTruthy<T>(value: T): value is Exclude<T, false | 0 | "" | null | undefined> {
  return Boolean(value);
}

export function nonEmpty<T>(value: T): T | undefined {
  return isTruthy(value) ? value : undefined;
}
