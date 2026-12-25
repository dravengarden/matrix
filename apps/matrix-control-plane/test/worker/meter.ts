/** What test/worker/metered.ts tells. */
export interface Meter {
  /** Another one after each time that the object was put away. */
  readonly instance: string;
  readonly read: number;
  /** With one row for each setAlarm(), as it is billed. */
  readonly written: number;
  /** Alarms that no receiver has accepted. */
  readonly owed: number;
}
