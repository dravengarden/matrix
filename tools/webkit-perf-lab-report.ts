/** One trusted interaction, in ms after its input event. */
export interface InteractionSample {
  readonly commits: readonly {
    readonly at: number;
    /** Committed before the first frame, so the user waits for it. */
    readonly beforeFrame: boolean;
    /** Only in the attribution pass: components whose own update started it. */
    readonly starts?: readonly string[] | undefined;
  }[];
  readonly frames: readonly number[];
}

export interface InteractionSummary {
  readonly firstCommit: number | null;
  readonly lastSyncCommit: number | null;
  readonly frame1: number | null;
  readonly frame2: number | null;
  readonly commits: number | null;
  readonly syncCommits: number | null;
}

function median(values: readonly (number | undefined)[]): number | null {
  const sorted = values.filter((value) => value !== undefined).sort((a, b) => a - b);
  const middle = sorted[sorted.length >> 1];
  return middle === undefined ? null : Math.round(middle * 10) / 10;
}

export function summarizeInteractions(samples: readonly InteractionSample[]): InteractionSummary {
  const sync = samples.map((sample) => sample.commits.filter((commit) => commit.beforeFrame));
  return {
    firstCommit: median(samples.map((sample) => sample.commits[0]?.at)),
    lastSyncCommit: median(sync.map((commits) => commits.at(-1)?.at)),
    frame1: median(samples.map((sample) => sample.frames[0])),
    frame2: median(samples.map((sample) => sample.frames[1])),
    commits: median(samples.map((sample) => sample.commits.length)),
    syncCommits: median(sync.map((commits) => commits.length)),
  };
}
