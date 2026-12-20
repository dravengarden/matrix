/** The one Cardea review that the owner is being asked to decide. */
export interface CardeaReview {
  readonly url: string;
  readonly cancel: () => void;
}

const listeners = new Set<() => void>();
let current: CardeaReview | null = null;

export const currentCardeaReview = (): CardeaReview | null => current;

export function subscribeCardeaReview(listener: () => void): () => void {
  listeners.add(listener);
  return () => {
    listeners.delete(listener);
  };
}

function show(next: CardeaReview | null): void {
  current = next;
  listeners.forEach((listener) => listener());
}

/** Show a review while `work` waits for its decision. Closing it aborts. */
export async function withCardeaReview<T>(
  url: string,
  work: (cancelled: AbortSignal) => Promise<T>,
): Promise<T> {
  if (current) throw new Error("Finish the open Cardea approval first.");
  const controller = new AbortController();
  const hide = (): void => {
    if (current === review) show(null);
  };
  const review: CardeaReview = {
    url,
    cancel: () => {
      controller.abort();
      hide();
    },
  };
  show(review);
  try {
    return await work(controller.signal);
  } finally {
    hide();
  }
}
