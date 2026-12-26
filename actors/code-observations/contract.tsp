namespace CodeObservations;
alias Time = Int<0,9007199254740991>;
alias Flag = Bool;
alias Scalar = Int<0,4294967295>;
alias Path = Text<4096>;
alias Status = Text<128>;
alias Body = Text<1048576>;
alias Language = Nullable<Body>;
alias SummaryTag = "summary";
alias HoverTag = "hover";
alias UnavailableTag = "unavailable";
model Counts { error: Time; warning: Time; information: Time; hint: Time; }
alias OptionalCounts = Nullable<Counts>;
model File { path: Path; state: Status; sourceState?: Status; counts?: Counts; }
alias Files = List<File,4096>;
model Summary { tag: SummaryTag; files: Files; }
alias Coverage = "agent_observed_files";
enum Level { unobserved, partial, stale, document_current, last_observed }
model Rollup { coverage: Coverage; state: Level; tracked: Time; observed: Time; counts: OptionalCounts; files: Files; }
model Summarized { tag: SummaryTag; value: Rollup; }
model Block { text: Body; language: Language; markdown: Flag; }
alias Blocks = List<Block,4096>;
model Version { replicaId: Scalar; timestamp: Scalar; }
alias Versions = List<Version,64>;
model Content { sha256: Status; utf8Bytes: Scalar; }
model Snapshot { instance: Status; buffer: Status; bufferEpoch: Status; version: Versions; content: Content; }
model Hover { tag: HoverTag; path: Path; bufferSnapshot: Snapshot; contents: Blocks; }
alias Complete = "complete";
alias Precision = "language_server";
alias Short = Text<2000>;
alias LanguageName = Text<64>;
alias MaybeLanguage = Nullable<LanguageName>;
model Excerpt { text: Short; language: MaybeLanguage; markdown: Flag; }
alias Excerpts = List<Excerpt,8>;
model Report { path: Path; state: Complete; precision: Precision; bufferSnapshot: Snapshot; contents: Excerpts; truncated: Flag; }
model Available { tag: HoverTag; value: Report; }
model Missing { path: Path; state: UnavailableTag; }
model Unavailable { tag: UnavailableTag; value: Missing; }
union Fact { Summary, Hover }
union Answer { Summarized, Available, Unavailable }
alias Facts = List<Fact,1>;
model Command { nowMs: Time; facts: Facts; }
model Contract { command: Command; }
