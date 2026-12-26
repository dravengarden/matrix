namespace ResultViews;
alias Count = Int<0, 9007199254740991>;
alias Signed = Int<-9007199254740991, 9007199254740991>;
alias NumberArg = Nullable<Signed>;
alias Flag = Bool;
alias Switch = Nullable<Flag>;
alias Name = Text<65536>;
alias Body = Text<1048576>;
alias Position = Nullable<Count>;
alias TextTag = "text";
alias StructuredTag = "structured";
alias FieldTag = "field";
alias ResultTag = "result";
alias ErrorTag = "error";
model Options { chars?: NumberArg; offset?: NumberArg; compact?: Switch; invalidCompact?: Flag; }
model Pair { key: Name; json: Body; }
alias Pairs = List<Pair,4096>;
model Field { tag: FieldTag; key: Name; json: Body; }
model TextField { tag: TextTag; value: Body; }
model Structured { tag: StructuredTag; fields: Pairs; }
union Part { TextField, Structured, Field }
alias Parts = List<Part,4096>;
model Fact { args: Options; parts: Parts; }
alias Facts = List<Fact,1>;
model Command { nowMs: Count; facts: Facts; }
model Contract { command: Command; }
model Range { offset: Count; next: Position; total: Count; }
model Window { tag: ResultTag; fields: Pairs; range?: Range; }
model Problem { tag: ErrorTag; error: Name; }
union Answer { Window, Problem }
