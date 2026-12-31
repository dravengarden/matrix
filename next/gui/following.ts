/** Reads what the notices of a watch name. The watch itself never waits for an
 *  answer. While one session is read, any number of its notices ask for one
 *  more read, and other sessions are read beside it. */
export class Following {
  readonly #waiting = new Set<string>();
  readonly #reading = new Map<string, number>();
  readonly #read: (key: string) => Promise<void>;
  readonly #failed: () => void;
  readonly #first: (key: string) => boolean;
  #ended = false;

  constructor(read: (key: string) => Promise<void>, failed: () => void, first: (key: string) => boolean = () => false) {
    this.#read = read;
    this.#failed = failed;
    this.#first = first;
  }

  /** Since when the oldest open answer is awaited. */
  get since(): number | undefined {
    return this.#reading.size === 0 ? undefined : Math.min(...this.#reading.values());
  }

  take(key: string): void {
    this.#waiting.add(key);
    this.#next();
  }

  end(): void {
    this.#ended = true;
    this.#waiting.clear();
  }

  #next(): void {
    while (!this.#ended && this.#reading.size < 4) {
      const free = [...this.#waiting].filter((key) => !this.#reading.has(key));
      const key = free.find(this.#first) ?? free[0];
      if (key === undefined) return;
      // From here on a notice is about something this read may not contain.
      this.#waiting.delete(key);
      this.#reading.set(key, Date.now());
      this.#read(key).then(
        () => {
          this.#reading.delete(key);
          this.#next();
        },
        () => {
          this.#reading.delete(key);
          if (this.#ended) return;
          this.end();
          this.#failed();
        },
      );
    }
  }
}
