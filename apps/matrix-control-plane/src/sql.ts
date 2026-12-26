import { isOneOf } from "./values";

/** The part of the SQLite interface of a Durable Object that is used here. */
export interface Sql {
  exec(query: string, ...values: (string | number | null)[]): { toArray(): object[] };
}

/** A row that does not have the expected types means a bug, never a default. */
export class Row {
  readonly #values: ReadonlyMap<string, unknown>;

  constructor(row: object) {
    this.#values = new Map(Object.entries(row));
  }

  text(column: string): string {
    const value = this.#values.get(column);
    if (typeof value !== "string") throw new Error(`column ${column} is not a text`);
    return value;
  }

  int(column: string): number {
    const value = this.#values.get(column);
    if (typeof value !== "number") throw new Error(`column ${column} is not a number`);
    return value;
  }

  intOrNull(column: string): number | null {
    return this.#values.get(column) === null ? null : this.int(column);
  }
}

export function word<T extends string>(row: Row, column: string, words: readonly T[]): T {
  const value = row.text(column);
  if (!isOneOf(value, words)) throw new Error(`column ${column} has an unknown word`);
  return value;
}

export function rows(sql: Sql, query: string, ...values: (string | number | null)[]): Row[] {
  return sql
    .exec(query, ...values)
    .toArray()
    .map((row) => new Row(row));
}
