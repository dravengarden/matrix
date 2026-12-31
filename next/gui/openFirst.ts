// Only disposable reads use this queue. Writes, the watch and its notices
// must keep going even while the user changes conversations repeatedly.
export class OpenFirst {
  #current: { session: string; end: AbortController; done: Promise<void> } | undefined;
  #background = new AbortController();

  get busy(): boolean { return this.#current !== undefined; }

  cancel(): void { this.#current?.end.abort(); }

  select(session: string): void {
    if (this.#current !== undefined && this.#current.session !== session) this.#current.end.abort();
  }

  async open<T>(session: string, read: (signal: AbortSignal) => Promise<T>): Promise<T> {
    this.select(session);
    const { promise, resolve } = Promise.withResolvers<void>();
    const previous = this.#current;
    const same = previous?.session === session && !previous.end.signal.aborted ? previous : undefined;
    const mine = { session, end: same?.end ?? new AbortController(), done: promise };
    this.#current = mine;
    this.#background.abort();
    this.#background = new AbortController();
    try {
      return await read(mine.end.signal);
    } finally {
      if (mine === this.#current) this.#current = undefined;
      resolve();
    }
  }

  async idle(): Promise<void> {
    while (this.#current !== undefined) await this.#current.done;
  }

  // Retry exactly the interrupted list page, keeping its cursor and version.
  async background<T>(read: (signal: AbortSignal) => Promise<T>): Promise<T> {
    for (;;) {
      while (this.#current !== undefined) await this.#current.done;
      const signal = this.#background.signal;
      try {
        return await read(signal);
      } catch (error) {
        if (!signal.aborted) throw error;
      }
    }
  }
}
