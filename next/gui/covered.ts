// The service counts its notices. The greeting of the watch names the place
// from which the page misses none of them, and a list or the folders name the
// place at which the service began to read them. What was begun behind the
// greeting needs no second reading. An older service names nothing, and then
// nothing counts as covered.
const at = (reply: Response): number => Number(reply.headers.get("matrix-began") ?? NaN);

export class Covered {
  #greeted = NaN;
  #folders = NaN;
  readonly #pages = new Map<number, number>();

  greeting(order: number | undefined): void {
    this.#greeted = order ?? NaN;
  }
  page(position: number, reply: Response): void {
    this.#pages.set(position, at(reply));
  }
  folders(reply: Response): void {
    this.#folders = at(reply);
  }
  /** Whether these pages of the list, and the folders if asked, are complete. */
  all(pages: readonly number[], folders: boolean): boolean {
    return pages.every(page => (this.#pages.get(page) ?? NaN) > this.#greeted) &&
      (!folders || this.#folders > this.#greeted);
  }
}
