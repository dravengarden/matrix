// The Controller resolves marks, generations and large transcript objects.
// Build only temporary tables on the read-only report connection.
import type { Database } from "bun:sqlite";
import { Command } from "./lib/command.ts";

export async function auditInput(
  binary: string,
  home: string,
  database: string,
  command: string,
  args: string[] = [],
) {
  const result = await new Command(binary, {
    args: [
      "model-audit",
      command,
      "--database-url",
      `sqlite://${database}`,
      "--home",
      home,
      ...args,
    ],
    signal: AbortSignal.timeout(120_000),
    stderr: "inherit",
  }).output();
  if (!result.success) throw new Error(`Controller could not read ${command}`);
  return JSON.parse(new TextDecoder().decode(result.stdout));
}

export function useReportEvents(db: Database, answer: unknown): number {
  if (
    !answer ||
    typeof answer !== "object" ||
    !("schema" in answer) ||
    answer.schema !== 1 ||
    !("sessions" in answer) ||
    !Array.isArray(answer.sessions)
  ) {
    throw new Error("invalid moved-events reply");
  }
  db.exec(`CREATE TEMP TABLE report_sessions(id TEXT PRIMARY KEY) WITHOUT ROWID;
    CREATE TEMP TABLE report_events(session_id TEXT, seq INTEGER, ts_ms INTEGER,
      payload TEXT, PRIMARY KEY(session_id,seq)) WITHOUT ROWID;`);
  const session = db.query("INSERT INTO report_sessions VALUES (?)");
  const event = db.query("INSERT INTO report_events VALUES (?,?,?,?)");
  for (const { id, rows } of answer.sessions) {
    if (typeof id !== "string" || !Array.isArray(rows)) throw new Error("invalid report session");
    session.run(id);
    for (const [seq, at, payload] of rows) {
      if (
        !Number.isSafeInteger(seq) ||
        !Number.isSafeInteger(at) ||
        !["update", "turn_end"].includes(payload?.kind)
      )
        throw new Error("invalid report event");
      event.run(id, seq, at, JSON.stringify(payload));
    }
  }
  // A move could have started after the command took its snapshot.
  const missing = db
    .query(`SELECT 1 FROM settings
    WHERE key GLOB 'transcript_ledger:session:*'
      AND substr(key,length('transcript_ledger:session:')+1) NOT IN (SELECT id FROM report_sessions)
    LIMIT 1`)
    .get();
  if (missing) throw new Error("transcript_unavailable: incomplete moved-events reply");
  if (answer.sessions.length) {
    db.exec(`CREATE TEMP VIEW events AS
      SELECT session_id,seq,ts_ms,payload FROM main.events
      WHERE session_id NOT IN (SELECT id FROM report_sessions)
      UNION ALL SELECT session_id,seq,ts_ms,payload FROM report_events`);
  }
  return answer.sessions.length;
}
