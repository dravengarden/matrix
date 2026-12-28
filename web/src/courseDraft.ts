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

// Local outbox persistence is not a service receipt. Link the authoring ID
// to the exact queue mutation (direct submissions mint a second ID). Losing
// this in-memory link on reload conservatively keeps the person's copy.
interface Course {
  session: string;
  key: string;
  text: string;
}
const awaiting = new Map<string, Course>();

export function trackCourse(session: string, key: string, text: string, capture: string) {
  // Eviction can only retain a copy on the device.
  const oldest = awaiting.keys().next().value;
  if (awaiting.size >= 64 && oldest !== undefined) awaiting.delete(oldest);
  awaiting.set(capture, { session, key, text });
}

export function bindCourse(session: string, capture: string | undefined, operation: string) {
  if (!capture || capture === operation) return;
  const course = awaiting.get(capture);
  if (course?.session !== session) return;
  awaiting.delete(capture);
  awaiting.set(operation, course);
}

export function confirmCourses(session: string, confirmed: readonly string[]) {
  for (const operation of confirmed) {
    const course = awaiting.get(operation);
    if (course?.session !== session) continue;
    awaiting.delete(operation);
    if (courseText(course.key).trim() === course.text) keepCourse(course.key, "");
  }
}
