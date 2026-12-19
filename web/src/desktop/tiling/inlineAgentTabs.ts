import type { StageAgent } from "./agentsModel";

function rank(row: StageAgent): number {
  if (row.section === "needs") return 0;
  if (row.section !== "running") return 3;
  return row.task?.unified?.source === "direct_native_observed" && row.task.unified.kind === "tool"
    ? 2
    : 1;
}

const INLINE_AGENT_MIN_WIDTH = 124;
const INLINE_AGENT_MAX_WIDTH = 220;

function inlineAgentAvailableWidth({
  stripWidth,
  otherTabCount,
  otherTabFloor,
  fold,
}: {
  stripWidth: number;
  otherTabCount: number;
  otherTabFloor: number;
  fold: "none" | "secondary" | "all";
}): number {
  if (!Number.isFinite(stripWidth) || stripWidth <= 0) return 0;
  // Reserve generous room for explicit open work tabs first (up to 240px per
  // tab, capped against the strip share) so inline agent chips never squeeze an
  // open document/work tab into premature truncation.
  const otherTabsBudget =
    otherTabCount <= 0
      ? 0
      : Math.min(otherTabCount * 240, Math.max(otherTabFloor, Math.floor(stripWidth * 0.56)));
  const trailingBudget = fold === "all" ? 96 : fold === "secondary" ? 132 : 168;
  const fixedBudget = 100 /* badge + Main label, glyph and keycap */ + 104 /* Agents trigger */ + trailingBudget;
  return stripWidth - fixedBudget - otherTabsBudget;
}

/**
 * Compute how many unpinned Agents rows can expand inline in DesktopWorkTabStrip.
 * Explicit open work tabs (`otherTabCount`) reserve space first, so expanded
 * agent tabs carry lower priority and fold back into the Agents trigger first
 * whenever space runs low or additional work tabs open.
 */
export function computeInlineAgentLimit({
  stripWidth,
  otherTabCount,
  otherTabFloor,
  fold,
}: {
  stripWidth: number;
  otherTabCount: number;
  otherTabFloor: number;
  fold: "none" | "secondary" | "all";
}): number {
  const available = inlineAgentAvailableWidth({ stripWidth, otherTabCount, otherTabFloor, fold });
  if (available < 116) return 0;
  return Math.min(8, Math.floor(available / 122));
}

/**
 * Compute the adaptive per-tab visual cap (in design px) for inline agent tabs:
 * expand up to 220px when space is ample so agent names read clearly, and
 * compress smoothly down to 124px as more inline agents share the strip.
 */
export function computeInlineAgentMaxWidth({
  stripWidth,
  otherTabCount,
  otherTabFloor,
  fold,
  inlineCount,
}: {
  stripWidth: number;
  otherTabCount: number;
  otherTabFloor: number;
  fold: "none" | "secondary" | "all";
  inlineCount: number;
}): number {
  if (inlineCount <= 0 || !Number.isFinite(stripWidth) || stripWidth <= 0) {
    return INLINE_AGENT_MAX_WIDTH;
  }
  const available = inlineAgentAvailableWidth({ stripWidth, otherTabCount, otherTabFloor, fold });
  const gaps = Math.max(0, inlineCount - 1) * 4;
  const perTab = Math.floor((available - gaps) / inlineCount);
  return Math.max(INLINE_AGENT_MIN_WIDTH, Math.min(INLINE_AGENT_MAX_WIDTH, perTab));
}

/**
 * Select the highest-priority unpinned agents to expand inline in the work tab
 * strip (working or live waits first, then finished history — completed and
 * failed equally in recency order; selected agent first within its rank),
 * returning both the inline tabs and the count remaining inside the Agents
 * dropdown.
 */
export function selectInlineAgentRows({
  rows,
  pinnedKeys,
  activeKey,
  maxInline,
}: {
  rows: readonly StageAgent[];
  pinnedKeys: ReadonlySet<string>;
  activeKey: string | null;
  maxInline: number;
}): { inline: StageAgent[]; foldedCount: number } {
  const unpinned = rows.filter((row) => !pinnedKeys.has(row.key));
  const limit = Math.max(0, maxInline);
  if (limit === 0 || unpinned.length === 0) {
    return { inline: [], foldedCount: unpinned.length };
  }
  const prioritized = [...unpinned].sort((a, b) => {
    const priority = rank(a) - rank(b);
    if (priority !== 0) return priority;
    const aActive = a.key === activeKey ? 0 : 1;
    const bActive = b.key === activeKey ? 0 : 1;
    if (aActive !== bActive) return aActive - bActive;
    return 0;
  });
  const inline = prioritized.slice(0, limit);
  return { inline, foldedCount: Math.max(0, unpinned.length - inline.length) };
}

export function summarizeFoldedAgents(
  rows: readonly StageAgent[],
  inline: readonly StageAgent[],
  pinnedKeys: ReadonlySet<string>,
) {
  const inlineKeys = new Set(inline.map((row) => row.key));
  const counts = { running: 0, needs: 0, failed: 0, done: 0 };
  for (const row of rows) {
    if (!inlineKeys.has(row.key) && !pinnedKeys.has(row.key)) counts[row.section]++;
  }
  const live = counts.running + counts.needs;
  const history = counts.done + counts.failed;
  const detail = [
    [counts.running, "running"],
    [counts.needs, "needs you"],
    [counts.failed, "failed"],
    [counts.done, "completed"],
  ]
    .filter(([count]) => count !== 0)
    .map(([count, label]) => `${count} ${label}`)
    .join(" · ");
  return {
    live,
    detail,
    text: live ? String(live) : history ? String(history) : undefined,
  };
}
