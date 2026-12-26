import type { RankedCandidate } from "./strategy.ts";
import type { ArbiterSlotInput } from "./top-arbiter.ts";
export const NOW = 1_798_000_000_000;
export const MIN = 60_000;
export const HOUR: number = 60 * MIN;
export const NEXT_DAY: number = NOW + 8 * HOUR;

export const CAND_CODEX_T2: RankedCandidate = {
  agentId: "agent-secret-codex-prod",
  agentRevision: 4,
  providerId: "codex",
  custodyFamily: "openai",
  accountId: "acct-real-openai-email@example.com",
  tier: "T2",
  scarcity: "scarce_weekly",
  minRemainingPct: 35,
  earliestResetInMs: 4 * 24 * HOUR,
};

export const CAND_CLAUDE_T3: RankedCandidate = {
  agentId: "agent-secret-claude-fixture",
  agentRevision: 7,
  providerId: "claude-code",
  custodyFamily: "anthropic",
  accountId: "acct-real-claude-fixture-99",
  tier: "T3",
  scarcity: "on_pace",
  minRemainingPct: 68,
  earliestResetInMs: 3 * HOUR,
};

export function twoSlotInputs(): ArbiterSlotInput[] {
  return [
    {
      sessionId: "sess-real-alpha-123",
      outageId: "outage:owner:antigravity:acct-ag-1:gemini:r1",
      sourceCauseEpoch: "until:1798100000000",
      sourceResetAtMs: NOW + 3 * 24 * HOUR,
      rustDifficultyFloor: "routine",
      effectiveDifficulty: "routine",
      urgency: "interactive",
      waitZone: "grey_cold",
      contextBucket: "small",
      switchesSoFar: 0,
      admissibleCandidates: [CAND_CODEX_T2],
    },
    {
      sessionId: "sess-real-beta-456",
      outageId: "outage:owner:antigravity:acct-ag-1:gemini:r1",
      sourceCauseEpoch: "until:1798100000000",
      sourceResetAtMs: NOW + 3 * 24 * HOUR,
      rustDifficultyFloor: "hard",
      effectiveDifficulty: "hard",
      urgency: "interactive",
      waitZone: "switch_long",
      contextBucket: "large_cold",
      switchesSoFar: 1,
      admissibleCandidates: [CAND_CLAUDE_T3],
    },
  ];
}

export function wrapOpenAi(content: string): string {
  return JSON.stringify({
    choices: [{ finish_reason: "stop", message: { role: "assistant", content } }],
  });
}
