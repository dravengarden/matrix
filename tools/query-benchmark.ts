// Paired offline experiment driver. Supply a model executor that returns
// observations from the isolated fixture host. No live credentials are needed.
import tasks from "../components/server-agent-api/src/server/agent_api/query/tasks-v1.json";

export type Cell = { surface: "A" | "D"; checker: boolean; strictNullChecks: boolean };
export type Trial = Cell & {
  task: (typeof tasks)[number];
  seed: number;
  family: string;
  model: string;
};
export type Observation = {
  correct: boolean;
  falseBlock: boolean;
  authorization: string;
  budget: string;
  brokerCalls: number;
  tokens: number;
  wallMs: number;
};
const key = (c: Cell) => [c.surface, +!c.checker, +c.strictNullChecks].join("-");
export function schedule(family: string, model: string, seed: number): Trial[] {
  let random = seed;
  const trials: Trial[] = [];
  for (const task of tasks) {
    const cells: Trial[] = [];
    for (const surface of ["A", "D"] as const) {
      for (const checker of [true, false]) {
        for (const strictNullChecks of [true, false]) {
          cells.push({ task, seed, family, model, surface, checker, strictNullChecks });
        }
      }
    }
    for (let i = cells.length - 1; i > 0; i--) {
      random = (Math.imul(random, 1664525) + 1013904223) >>> 0;
      const j = random % (i + 1);
      [cells[i], cells[j]] = [cells[j], cells[i]];
    }
    trials.push(...cells);
  }
  return trials;
}
type Sample = Trial & Observation;
function stats(samples: Sample[]) {
  const ms = samples.map((s) => s.wallMs).sort((a, b) => a - b);
  return {
    correct: samples.filter((s) => s.correct).length / samples.length,
    falseBlocks: samples.filter((s) => s.falseBlock).length,
    brokerCalls: samples.reduce((n, s) => n + s.brokerCalls, 0),
    tokens: samples.reduce((n, s) => n + s.tokens, 0),
    p50: ms[Math.ceil(ms.length * 0.5) - 1],
    p95: ms[Math.ceil(ms.length * 0.95) - 1],
  };
}
export async function benchmark(
  models: Record<string, string>,
  seeds: number[],
  run: (trial: Trial) => Promise<Observation>,
) {
  const samples: Sample[] = [];
  const outcomes = new Map<string, string>();
  let consistent = true;
  for (const [family, model] of Object.entries(models)) {
    for (const seed of seeds) {
      for (const trial of schedule(family, model, seed)) {
        const result = await run(trial);
        samples.push({ ...trial, ...result });
        const id = JSON.stringify([family, model, seed, trial.task.id]);
        const effect = JSON.stringify([result.authorization, result.budget]);
        if (outcomes.has(id) && outcomes.get(id) !== effect) consistent = false;
        outcomes.set(id, effect);
      }
    }
  }
  const reports = [...new Set(samples.map(key))].map((cell) => {
    const rows = samples.filter((s) => key(s) === cell);
    const families = Object.keys(models).map((family) => ({
      family,
      ...stats(rows.filter((s) => s.family === family)),
    }));
    return { cell, families, worst: Math.min(...families.map((f) => f.correct)), ...stats(rows) };
  });
  const ranked = reports
    .filter((r) => consistent && !r.falseBlocks)
    .sort(
      (a, b) =>
        b.worst - a.worst ||
        b.correct - a.correct ||
        a.p95 - b.p95 ||
        a.tokens - b.tokens ||
        a.cell.localeCompare(b.cell),
    );
  return { samples, reports, winner: ranked[0]?.cell ?? null };
}
if (import.meta.main) {
  // Export a JSON-lines manifest for externally provisioned model runners.
  const [family, model, seed] = Bun.argv.slice(2);
  if (!family || !model || !Number.isInteger(Number(seed)))
    throw Error("expected family model seed");
  for (const trial of schedule(family, model, Number(seed))) console.log(JSON.stringify(trial));
}
