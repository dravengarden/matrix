import { useSyncExternalStore } from "react";
import { joinedSession } from "./joinedSession";
import { readDualStorage, removeDualStorage, writeDualStorage } from "./storageCompat";

// A decline can remove the field before the follow-up enters the outbox.
// This copy belongs to that exact request, and is never a send instruction.
export function courseKey(session: string, request: string): string | undefined {
  return joinedSession(session) ? "matrix:course:" + JSON.stringify([session, request]) : undefined;
}

export function courseText(key: string | undefined): string {
  return key ? readDualStorage(key, key) ?? "" : "";
}

const listeners = new Set<() => void>();
function subscribe(listener: () => void) {
  listeners.add(listener);
  window.addEventListener("storage", listener);
  return () => {
    listeners.delete(listener);
    window.removeEventListener("storage", listener);
  };
}

export function useCourseText(key: string | undefined): string {
  return useSyncExternalStore(subscribe, () => courseText(key), () => "");
}

export function keepCourse(key: string | undefined, text: string): boolean {
  if (!key) return true;
  if (text) writeDualStorage(key, text);
  else removeDualStorage(key);
  for (const listener of listeners) listener();
  return courseText(key) === text;
}
