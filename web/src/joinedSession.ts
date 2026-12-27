/** Ownership follows the session ID even if its provider changes. */
export function joinedSession(id: string | undefined): boolean {
  return id?.startsWith("n-") ?? false;
}

export function unavailableLabel(reason: string | undefined): string | undefined {
  return reason?.endsWith("cannot be reached") ? reason : undefined;
}
