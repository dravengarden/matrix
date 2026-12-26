namespace CatalogQuery;
alias Num = Int<0, 9007199254740991>;
alias Time = Int<0, 9007199254740991>;
alias Take = Int<1, 32>;
alias Label = Text<8192>;
alias Flag = Bool;
alias Facts = List<Fact, 1>;
model Command { nowMs: Time; facts: Facts; }
model Contract { command: Command; }

enum Field { ref, kind, name, summary, state, rev }
alias Fields = List<Field, 6>;
alias Values = List<Label, 16>;
model Filter { field: Field; values?: Values; not?: Label; prefix?: Label; gte?: Label; lte?: Label; }
alias Filters = List<Filter, 6>;
model Link { rel: Label; filters: Filters; }
alias Links = List<Label, 4096>;
model Card { ref: Label; kind: Label; name: Label; summary: Label; state: Label; rev: Label; links: Links; }
alias Cards = List<Card, 4096>;
model Evidence { ref: Label; external_unavailability?: Flag; policy_narrowing?: Flag; runtime_override?: Flag; pending_activation?: Flag; }
alias Reasons = List<Evidence, 4096>;
model Snapshot { cards: Cards; tombstones: Links; evidence: Reasons; }
enum Pair { accepted_live, live_accepted, other }
model Diff { pair: Pair; right: Snapshot; }
model Fact {
  kind: Label; filters: Filters; link?: Link; select?: Fields;
  left: Snapshot; diff?: Diff; start: Num; take: Take;
}

model Projection { ref?: Label; rev: Label; kind?: Label; name?: Label; summary?: Label; state?: Label; }
alias Projections = List<Projection, 32>;
alias Side = Nullable<Projection>;
enum Change { changed, added, removed }
enum Cause { external_unavailability, policy_narrowing, runtime_override, pending_activation, definition_drift }
model Delta { ref: Label; change: Change; left: Side; right: Side; cause?: Cause; }
alias Deltas = List<Delta, 32>;
model Count { state: Label; count: Num; }
alias Counts = List<Count, 5>;
alias FindTag = "find";
alias DiffTag = "diff";
alias ErrorTag = "query_too_expensive";
model Found { tag: FindTag; refine?: Counts; total: Num; next?: Num; take: Take; items: Projections; }
model Changed { tag: DiffTag; total: Num; next?: Num; take: Take; items: Deltas; }
model Expensive { tag: ErrorTag; }
union Answer { Found, Changed, Expensive }
