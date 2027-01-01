// A service that stops ends the watch and the stream of the open conversation.
// WebKit sometimes tells the page of one of them only, and the page then waits
// half a minute for the other. A watch that says nothing within a second after
// the stream ended is opened anew. Not again and again: a conversation that by
// itself cannot be followed must not take the line down each time.
const SECOND = 1000;
const REST = 60_000;

export class Alone {
  #said = 0;
  #last = -Infinity;
  /** The watch said something. */
  said(): void {
    this.#said++;
  }
  /** The stream ended by itself. `renew` runs if the watch is silent as well. */
  ended(end: AbortSignal, renew: () => void): void {
    const said = this.#said;
    if (performance.now() < this.#last + REST) return;
    setTimeout(() => {
      if (end.aborted || this.#said !== said) return;
      this.#last = performance.now();
      renew();
    }, SECOND);
  }
}
