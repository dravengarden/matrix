// The compact editor consumes every edit. Its surrounding controls only
// depend on empty/whitespace/sendable transitions and attachment placement.
export function draftTextState(value: string): "empty" | "blank" | "content" {
  return value === "" ? "empty" : value.trim() ? "content" : "blank";
}

export function createDraftText(initial: string) {
  let text = initial;
  const listeners = new Set<(value: string) => void>();
  return {
    read: () => text,
    subscribe(listener: (value: string) => void) {
      listeners.add(listener);
      return () => { listeners.delete(listener); };
    },
    publish(value: string) {
      text = value;
      for (const listener of listeners) listener(value);
    },
  };
}
