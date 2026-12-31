import type { prepare } from "./uploads.ts";
import type { Service } from "./service.ts";

type Part = Awaited<ReturnType<typeof prepare>>[number];
interface FileRow {
  name: string;
  bytes: number;
  state: "queued" | "waiting" | "confirmed";
  retry?: () => void;
}

// A PUT has one receipt. Bytes written to the socket are not proof that
// Matrix has them. Keep snapshots stable until a particular file changes.
export class UploadProgress {
  files: readonly FileRow[];
  readonly #active = new Set<AbortController>();
  closed: boolean = false;

  readonly #changed: () => void;
  constructor(parts: Part[], changed: () => void) {
    this.#changed = changed;
    this.files = parts.map(({ displayName, part, bytes }) => ({
      name: displayName ?? part.name, bytes: bytes.length, state: "queued",
    }));
  }

  close(): void {
    this.closed = true;
    for (const attempt of this.#active) attempt.abort();
  }

  async transfer(service: Service, session: string, part: Part, index: number): Promise<boolean> {
    const update = (state: FileRow["state"], retry?: () => void): void => {
      if (this.closed) return;
      this.files = this.files.map((row, i) => i === index
        ? { name: row.name, bytes: row.bytes, state, ...(retry === undefined ? {} : { retry }) }
        : row);
      this.#changed();
    };
    while (!this.closed) {
      const attempt = new AbortController();
      this.#active.add(attempt);
      update("waiting");
      // Absence of a receipt is not proof of a failed transfer. Let the
      // person replace this PUT without restarting the prompt or its peers.
      const timer = setTimeout(() => update("waiting", () => {
        if (!this.#active.has(attempt) || attempt.signal.aborted) return;
        update("waiting");
        attempt.abort();
      }), 8000);
      try {
        const ok = await service.upload(session, part, undefined, attempt.signal);
        if (this.closed) return false;
        if (ok) {
          update("confirmed");
          return true;
        }
        if (!attempt.signal.aborted) return false;
      } finally {
        clearTimeout(timer);
        this.#active.delete(attempt);
      }
    }
    return false;
  }
}
