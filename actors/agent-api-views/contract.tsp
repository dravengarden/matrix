namespace AgentViews;
alias Nat = Int<0, 9007199254740991>;
alias Flag = Bool;
alias Key = Text<320>;
alias Body = Text<65536>;
alias Names = List<Key, 64>;
model Field { name: Key; `type`: Key; activation?: Key; }
alias Fields = List<Field, 256>;
model Link { name: Key; take: Nat; select?: Names; }
alias Links = List<Link, 16>;
model Kind { name: Key; facts: Fields; facets: Names; links: Links; sections: Fields; }
alias Catalog = List<Kind, 64>;
model Predicate { field: Key; values?: Names; prefix?: Key; not?: Key; gte?: Key; lte?: Key; }
alias Filters = List<Predicate, 8>;
model Query {
 from?: Key; refs?: Names; bulk?: Flag; diff?: Names; kind?: Key; describe?: Key;
 source?: Key; select?: Names; facet?: Key; pointer?: Key; take?: Nat; since?: Nat;
 page?: Flag; explain?: Flag; expand?: Links; filters?: Filters; relation?: Key; related?: Filters;
}
alias PlanTag = "plan";
model Plan { tag: PlanTag; nowMs: Nat; catalog: Catalog; query: Query; rows?: Rows; offset?: Nat; }
model Cost { kinds: Names; bytes: Nat; nodes: Nat; rows: Nat; cards: Nat; expanded: Nat; heavy: Nat; page: Flag; }
model Proposal { mode: Key; kind: Key; take: Nat; sources: Names; cost: Cost; direct?: Names; }
model Row { ref: Key; rev: Key; kind?: Key; name?: Key; summary?: Key; state?: Key; links?: Names; }
alias Rows = List<Row, 4096>;
model Count { name: Key; count: Nat; }
alias Counts = List<Count, 64>;
model Page { total: Nat; take: Nat; next?: Nat; rows: Rows; states: Counts; }
model Entry { status?: Key; content?: Body; }
alias Entries = List<Entry, 256>;
model Tool { id: Key; title?: Body; status?: Key; kind?: Key; }
model Event { seq: Nat; kind: Key; text?: Body; tool?: Tool; entries?: Entries; block?: Key; detail?: Body; }
alias Events = List<Event, 2000>;
alias EventsTag = "events";
model Transcript { tag: EventsTag; nowMs: Nat; window: Events; reachedStart: Flag; after?: Nat; limit?: Nat; chars?: Nat; kinds?: Names; }
model Item { seq: Nat; to: Nat; kind: Key; text?: Body; tool?: Tool; truncated?: Flag; }
alias Items = List<Item, 100>;
model Cursor { after?: Nat; before?: Nat; }
alias Next = Nullable<Cursor>;
model TranscriptPage { items: Items; reached_start: Flag; more: Flag; next: Next; }
alias Operations = List<Key, 512>;
alias HelpTag = "help";
model Help { tag: HelpTag; nowMs: Nat; reads: Operations; actions: Operations; }
model Topic { topic: Key; reads: Nat; actions: Nat; }
alias Topics = List<Topic, 128>;
alias ProblemTag = "problem";
model Problem { tag: ProblemTag; nowMs: Nat; code: Key; `op`?: Key; detail?: Body; echo?: Body; topics?: Names; }
model Diagnostic { code: Key; message: Body; }
union Command { Plan, Transcript, Help, Problem }
model State {
 error?: Body; text?: Body; proposal?: Proposal; page?: Page; transcript?: TranscriptPage;
 index?: Topics; problem?: Diagnostic;
}
model Contract { state: State; command: Command; }
