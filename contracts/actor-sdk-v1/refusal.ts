/** A rejected change. Discard the draft and record the reason on the original state. */
export class Refusal {
  readonly code: string;

  constructor(code: string) {
    this.code = code;
  }
}
