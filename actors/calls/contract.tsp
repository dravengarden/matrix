namespace Calls;
alias Num = Int<0, 9007199254740991>;
alias Flag = Bool;
alias Label = Text<256>;
alias Body = Text<8192>;
alias Names = List<Label, 4096>;
alias Facts = List<Fact, 4096>;
model Command { nowMs: Num; facts: Facts; }
model Contract { command: Command; }
union Fact { Rank, Routing, Rounds, Outcome, Display, ReviewLine, Tasks, Preferences }
union Answer { Ranked, Routes, Counts, Result, Displayed, Line, Rows, Ordered }

alias RankTag = "rank";
model Binding { family?: Label; effort: Label; }
model Candidate {
 provider: Label; preset: Label; family?: Label; effort: Label;
 own: Flag; target: Num; priority?: Num; preference?: Num;
}
alias Pool = List<Candidate, 4096>;
model Rank { tag: RankTag; delegation: Flag; pool: Pool; previous?: Binding; }
alias Positions = List<Num, 4096>;
alias Position = Nullable<Num>;
model Ranked { tag: RankTag; order: Positions; binding: Position; escalate_to: Position; }

alias RoutingTag = "routing";
model Preset { preset: Label; family: Label; effort: Label; cost?: Body; }
alias Presets = List<Preset, 4096>;
model Tier { pool: Presets; choice?: Label; priority?: Num; }
model Routing {
 tag: RoutingTag; families: Names; standard: Flag; conserve: Flag; evidence?: Label;
 routine: Tier; high: Tier; design: Tier; design_high: Tier;
 analysis: Tier; context_ask: Tier;
}
model Entry { preset: Label; cost: Body; priority?: Num; }
alias Pick = Nullable<Entry>;
alias Alternatives = List<Entry, 4096>;
enum Mode { normal, conserve }
model Routes {
 tag: RoutingTag; evidence?: Label; quota_mode: Mode;
 routine: Pick; high: Pick; design: Pick; design_high: Pick;
 automatic: Pick; context_ask: Pick; cheaper: Alternatives;
}

alias RoundTag = "rounds";
enum Purpose { review, design_review }
model Review {
 purpose: Purpose; child: Label; task?: Label; origin?: Label; high: Flag;
 completed: Flag; reused: Flag; complete?: Flag; verdict?: Label; severities?: Names;
}
alias Reviews = List<Review, 4096>;
model Rounds {
 tag: RoundTag; purpose: Purpose; task?: Label; child?: Label; high: Flag;
 child_total: Num; high_max: Num; reviews: Reviews;
}
model Budgets { routine_per_task: Num; routine_per_turn: Num; high_per_task: Num; total_per_turn: Num; }
alias Hint = Nullable<Body>;
model Counts {
 tag: RoundTag; child_total: Num; child_in_turn: Num; task_in_turn: Num;
 routine_in_turn: Num; total_in_turn: Num; last_structured_clean: Flag;
 logged: Num; budgets: Budgets; hint: Hint;
}

alias OutcomeTag = "outcome";
enum State { queued, starting, running, waiting_input, stopping, completed, failed, cancelled }
model Outcome {
 tag: OutcomeTag; stop: Label; stopping: Flag; cancel_requested: Flag;
 refusal?: Label; truncated: Flag; image_error?: Label; invalid: Flag; incomplete: Flag;
}
model Fault { code: Label; detail?: Label; }
alias ErrorValue = Nullable<Fault>;
model Result { tag: OutcomeTag; state: State; error: ErrorValue; }
alias DisplayTag = "display";
model Display {
 tag: DisplayTag; call_id: Label; title?: Label; state: State; error?: Fault;
 review: Flag; findings: Num;
}
enum Next { wait, result }
model Displayed { tag: DisplayTag; next: Next; hint: Hint; notice: Hint; }
alias LineTag = "review_line";
model ReviewLine { tag: LineTag; code?: Label; `unknown`: Flag; request_id?: Label; used?: Num; limit?: Num; }
model Line { tag: LineTag; text: Body; }

alias TaskTag = "tasks";
enum Source { managed_call, target_bg_command, tier_b_durable, native_acp, direct_native_observed, tier_a_subagent, remote_claude_keeper }
enum Status { queued, starting, running, waiting_input, stopping, done, failed, stopped, expired, interrupted }
enum Entity { command, subagent, call, terminal, tool }
model Task {
 id: Label; source: Source; entity: Entity; state: Label; updated: Num;
 title?: Body; provider?: Label; detail?: Body; cancel_state?: Label;
 live: Flag; unavailable: Flag; exited: Flag; delivery?: Label; reason?: Label;
}
alias Items = List<Task, 4096>;
model Tasks { tag: TaskTag; items: Items; }
enum Freshness { live, stale, unreported }
enum Delivery { `unknown`, delivered, undeliverable }
model Row {
 id: Label; kind: Entity; status: Status; title: Body; outcome_detail: Hint;
 reporting_freshness: Freshness; result_delivery: Delivery; needs_user_action: Flag;
}
alias Cards = List<Row, 4096>;
model Rows { tag: TaskTag; rows: Cards; }

alias PreferencesTag = "preferences";
enum RequestKind { review, design_review, analysis, delegation }
enum Strategy { routine, high, design, conserve, analysis, simple, standard, complex }
model Preferences {
 tag: PreferencesTag; purpose: RequestKind; high: Flag; conserve: Flag; complexity?: Label;
 families: Names; standard: Flag; pool: Presets;
}
model Ordered { tag: PreferencesTag; strategy: Strategy; order: Positions; }
