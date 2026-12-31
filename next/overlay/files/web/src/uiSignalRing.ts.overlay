import type { UiTelemetryRecord } from "./uiTelemetry";

class Ring<T> {
  private readonly slots: (T | undefined)[];
  private head = 0;
  length = 0;
  constructor(capacity: number) {
    this.slots = Array.from({ length: capacity });
  }
  push(value: T): void {
    this.slots[(this.head + this.length) % this.slots.length] = value;
    this.length++;
  }
  shift(): T | undefined {
    if (!this.length) return undefined;
    const index = this.head,
      value = this.slots[index];
    this.slots[index] = undefined;
    this.head = (index + 1) % this.slots.length;
    this.length--;
    return value;
  }
  clear(): void {
    while (this.length) this.shift();
  }
}
export class SignalRing {
  private low: Ring<UiTelemetryRecord>;
  private high: Ring<UiTelemetryRecord>;
  constructor(private readonly capacity: number) {
    this.low = new Ring(capacity);
    this.high = new Ring(capacity);
  }
  get length(): number {
    return this.low.length + this.high.length;
  }
  push(record: UiTelemetryRecord): boolean {
    let dropped = false;
    const low = record.level === "debug" || record.level === "info";
    if (this.length >= this.capacity) {
      if (this.low.length) this.low.shift();
      else if (low)
        return true; // never displace an important record for a new breadcrumb
      else this.high.shift();
      dropped = true;
    }
    (low ? this.low : this.high).push(record);
    return dropped;
  }
  clear(): void {
    this.low.clear();
    this.high.clear();
  }
  drain(): UiTelemetryRecord[] {
    const rows: UiTelemetryRecord[] = [];
    while (this.low.length) rows.push(this.low.shift()!);
    while (this.high.length) rows.push(this.high.shift()!);
    return rows.sort((a, b) => a.ts_ms - b.ts_ms);
  }
}
