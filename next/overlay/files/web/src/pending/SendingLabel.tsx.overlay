import { useSyncExternalStore } from "react";

type Uploads = {
  matrixUploadProgress?: (
    session: string,
    operation: string,
  ) => { done: number; total: number } | undefined;
};

function subscribe(update: () => void) {
  window.addEventListener("matrix-upload-progress", update);
  return () => window.removeEventListener("matrix-upload-progress", update);
}

/** A transfer can wait for a receipt after every byte has left the phone. */
export function SendingLabel({
  session,
  operation,
}: {
  session: string;
  operation: string | undefined;
}) {
  return useSyncExternalStore(
    subscribe,
    () => {
      const progress =
        operation && (globalThis as Uploads).matrixUploadProgress?.(session, operation);
      if (!progress) return "Sending…";
      return progress.total === 1
        ? "Uploading attachment…"
        : `Uploading attachments… · ${progress.done} of ${progress.total} confirmed`;
    },
    () => "Sending…",
  );
}
