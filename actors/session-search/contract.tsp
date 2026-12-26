namespace SessionSearch;
alias Time = Int<0, 9007199254740991>;
alias Signed = Int<-9007199254740991, 9007199254740991>;
alias NumberArg = Nullable<Signed>;
alias Position = Nullable<Time>;
alias Label = Text<65536>;
alias TextArg = Nullable<Label>;
alias Flag = Bool;
alias SearchTag = "search";
alias ListTag = "list";
alias ErrorTag = "error";

model ListArgs {
  status?: TextArg; limit?: NumberArg; after?: TextArg; query?: TextArg;
  provider?: TextArg; machine?: TextArg; workspace?: TextArg;
}
model Execution { machine: Label; workspace: Label; cwd: Label; }
alias MaybeExecution = Nullable<Execution>;
model Context { used: Time; size: Time; stale_after_compaction?: Flag; }
alias MaybeContext = Nullable<Context>;
model Session {
  id: Label; title: Label; provider: Label; provider_account_id: TextArg;
  provider_version: Label; status: Label; machine: Label; workspace: TextArg;
  cwd: Label; execution: MaybeExecution; paused: Flag; queued: Time; drafts: Time;
  events: Time; background_tasks: Time; context: MaybeContext;
}
model Row { workspaceId: TextArg; workspaceName: TextArg; view: Session; }
alias Rows = List<Row, 4096>;
model Listing { tag: ListTag; args: ListArgs; rows: Rows; }
alias Sessions = List<Session, 200>;
model Listed { sessions: Sessions; next: TextArg; }
model ListAnswer { tag: ListTag; value: Listed; }

enum Source { durable, memory }
model SearchArgs { query?: TextArg; before?: NumberArg; limit?: NumberArg; chars?: NumberArg; }
alias Parts = List<Label, 128>;
alias Body = Text<1048576>;
model Leaf { parts: Parts; text: Body; }
alias Leaves = List<Leaf, 4096>;
model Entry { seq: Time; revision: Label; strings: Leaves; }
alias Entries = List<Entry, 4096>;
model Search { tag: SearchTag; args: SearchArgs; events: Entries; start: Flag; source: Source; }
model Hit { seq: Time; path: Body; text: Label; offset: Time; revision: Label; }
alias Hits = List<Hit, 64>;
model Found { matches: Hits; scanned: Time; next_before: Position; reached_start: Flag; source: Source; }
model SearchAnswer { tag: SearchTag; value: Found; }
model Problem { tag: ErrorTag; error: Label; }
union Answer { SearchAnswer, ListAnswer, Problem }
union Fact { Search, Listing }
alias Facts = List<Fact, 1>;
model Command { nowMs: Time; facts: Facts; }
model Contract { command: Command; }
