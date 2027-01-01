namespace Preferences;
alias Id = Token<"abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789", "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-", 128>;
alias Count = Int<0, 9007199254740991>;
alias Flag = Bool;
alias Providers = List<Id, 2>;
model CallDefaults {
  codex_preset?: Id;
  antigravity_preset?: Id;
  enabled: Flag;
  targets: Providers;
  preferred: Id;
  concurrent: Count;
  per_turn: Count;
}
model AgentPolicy { memory_tools?: Flag; memory_recall?: Flag; provider: Id; revision: Count; settings?: CallDefaults; }
alias Policies = List<AgentPolicy, 2>;
model AgentCatalog { policies: Policies; open: Count; enabled: Flag; }
model Contract { state: AgentCatalog; command: AgentPolicy; }
model SessionRules { codex_preset?: Id; antigravity_preset?: Id; memory_tools?: Flag; memory_recall?: Flag; enabled?: Flag; self_calls?: Flag; targets?: Providers; preferred?: Id; per_turn?: Count; }
model SessionPolicy { session: Id; provider: Id; base: Count; revision: Count; rules?: SessionRules; }
model ToolRead { session: Id; change?: SessionPolicy; }

alias Slug = Token<"abcdefghijklmnopqrstuvwxyz0123456789_-", "abcdefghijklmnopqrstuvwxyz0123456789_-", 36>;
alias Slugs = List<Slug, 12>;
alias Percent = Int<0, 100>;
alias Parallel = Int<1, 12>;
alias RoundLimit = Int<1, 3>;
model Candidate { provider: Id; family: Id; effort: EffortName; }
alias Candidates = List<Candidate, 6>;
model Tiers { routine: Candidates; high: Candidates; design: Candidates; analysis: Candidates; }
model Conserve { routine: Candidates; }
model Rounds { high_max: RoundLimit; }
model Review {
  tiers: Tiers;
  quota_conserve_threshold_percent: Percent;
  quota_conserve_tiers: Conserve;
  avoid_same_family: Flag;
  explicit_only: Candidates;
  availability_fallback_order: Providers;
  rounds: Rounds;
  default_skip_categories: Slugs;
  default_high_risk_areas: Slugs;
}
model Executors { simple: Candidates; standard: Candidates; complex: Candidates; }
alias Budget = Int<1, 9007199254740991>;
model CodexDefaults {
  memory_recall?: Flag;
  web_search?: Id;
  fast_mode?: Flag;
  service_tier?: Id;
  goal_token_budget?: Budget;
}
model Delegation {
  codex?: CodexDefaults;
  executors: Executors;
  explicit_only: Candidates;
  keep_in_planner: Slugs;
  quota_min_remaining_percent: Percent;
  default_max_parallel: Parallel;
  availability_fallback: Id;
  post_delivery_review: Id;
}
model Configs { review: Review; delegation: Delegation; }
model SkillPatch { review?: Review; delegation?: Delegation; }
model SkillWrite { dataset: Id; operation: Id; expected_revision: Count; changes: SkillPatch; }
model Skill { id: Id; description: Description; config_group: Id; digest: Digest; skill_md: Markdown; }
alias Directory = List<Skill, 8>;
model SkillRead { dataset: Id; revision: Count; configs: Configs; defaults: Configs; skills: Directory; }
alias Description = Text<256>;
alias Digest = Text<80>;
alias Markdown = Text<4096>;
alias EffortName = Text<16>;

model Reader { enabled: Flag; default_mode: Id; }
model ReaderWrite { dataset: Id; operation: Id; expected_revision: Count; values: Reader; }
model ReaderView { dataset: Id; revision: Count; values: Reader; destination: Id; }
model ReaderUsage {
  destination: Id;
  model_name: Id;
  stopped?: Id;
  day_micros: Count;
  day_limit_micros: Count;
  month_micros: Count;
  month_limit_micros: Count;
}

alias Place = Text<4096>;
alias Original = Text<1048576>;
alias Indexes = List<Count, 1000>;
model ReaderFocus { reader: Id; seq: Count; visible: Indexes; nearby: Indexes; }
model ReaderAgain { units: Indexes; }
model ReaderDocument {
  library: Place;
  path: Place;
  lineage: Id;
  revision: Count;
  source: Original;
  frontmatter?: Flag;
  mode: Id;
  focus: ReaderFocus;
}

alias Source = NonBlankText<65536>;
alias SourceBlocks = List<BlockInput, 512>;
alias BlockSessions = List<Id, 16>;
model BlockInput { id: Id; block_hash: Id; en_markdown: Source; sessions?: BlockSessions; }
model Documents { retry?: Id; target_lang: Id; blocks: SourceBlocks; }
model BlockReader { enabled: Flag; default_mode: Id; target_lang: Id; reasoning_effort: Id; model_name: Id; }
model BlockReaderWrite { dataset: Id; operation: Id; expected_revision: Count; values: BlockReader; }
model BlockReaderView {
    account_id: Id;
    account_label: Description;
    account_available: Flag;
    dataset: Id;
    revision: Count;
    values: BlockReader;
    route_hash: Id;
    daily_tokens_used: Count;
    daily_token_budget: Count;
    total_rows: Count;
    total_bytes: Count;
    deleted_rows?: Count;
}
model BlockResult { id: Id; block_hash: Id; status: Id; translated_md?: Source; unverified_reason?: Description; failure_code?: Id; }
alias BlockResults = List<BlockResult, 512>;
model DocumentReply { provider_model: Description; degraded_reason?: Id; degraded_message?: Description; results: BlockResults; }
