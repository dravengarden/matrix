export interface Candidate {
  provider: string;
  family: string;
  effort: string;
}
export interface ReviewConfig {
  tiers: Record<"routine" | "high" | "design" | "analysis", Candidate[]>;
  quota_conserve_threshold_percent: number;
  quota_conserve_tiers: { routine: Candidate[] };
  avoid_same_family: boolean;
  explicit_only: Candidate[];
  availability_fallback_order: string[];
  rounds: { high_max: number };
  default_skip_categories: string[];
  default_high_risk_areas: string[];
}
export interface DelegationConfig {
  executors: Record<"simple" | "standard" | "complex", Candidate[]>;
  explicit_only: Candidate[];
  keep_in_planner: string[];
  quota_min_remaining_percent: number;
  default_max_parallel: number;
  availability_fallback: string;
  post_delivery_review: string;
}
export interface SkillConfigs {
  review: ReviewConfig;
  delegation: DelegationConfig;
}
export type Purpose = "review" | "analysis" | "delegation";
export interface SkillChoices {
  providers: string[];
  efforts: string[];
  families: Record<Purpose, Record<string, string[]>>;
  availability_fallback: string[];
  post_delivery_review: string[];
}
export interface SkillDirectory {
  bound_agent_ids?: { review: string[]; delegation: string[] };
  affected_agents?: { review: string[]; delegation: string[] };
  dataset: string;
  revision: number;
  migrated: Record<keyof SkillConfigs, boolean>;
  routing_source: { review: string };
  skills: {
    id: string;
    description: string;
    slash_command: string;
    config_group: keyof SkillConfigs;
    uri: string;
    digest: string;
    skill_md: string;
  }[];
  configs: SkillConfigs;
  defaults: SkillConfigs;
  choices: SkillChoices;
}
export interface SkillWrite {
  scope: "skills";
  operation: string;
  dataset: string;
  expected_revision: number;
  changes: Partial<SkillConfigs>;
}
export function skillWrite(
  data: Pick<SkillDirectory, "dataset" | "revision">,
  changes: Partial<SkillConfigs>,
): SkillWrite {
  return {
    scope: "skills",
    operation: crypto.randomUUID(),
    dataset: data.dataset,
    expected_revision: data.revision,
    changes,
  };
}
