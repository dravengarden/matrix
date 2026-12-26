namespace ActivityPreview;
alias Time = Int<0, 9007199254740991>;
alias Body = Text<1048576>;
alias Line = Text<320>;
alias Flag = Bool;
alias Facts = List<Fact, 1>;
model Command { nowMs: Time; facts: Facts; }
model Contract { command: Command; }
alias PreviewTag = "preview";
alias SummaryTag = "summary";
union Fact { Preview, Summary }
union Answer { Shown, Completed }
alias MessageTag = "message";
alias ToolTag = "tool";
alias UserTag = "user";
alias EndTag = "end";
alias BoundaryTag = "boundary";
alias OtherTag = "other";
alias IgnoredTag = "ignored";
model Message { tag: MessageTag; id?: Body; text?: Body; is_text: Flag; }
model Tool { tag: ToolTag; update: Flag; id?: Body; title?: Body; after: Flag; }
model User { tag: UserTag; cmid?: Body; steering: Flag; }
model End { tag: EndTag; reason: Body; }
model Boundary { tag: BoundaryTag; clear: Flag; }
model Other { tag: OtherTag; after: Flag; }
model Ignored { tag: IgnoredTag; }
union Event { Message, Tool, User, End, Boundary, Other, Ignored }
alias Events = List<Event, 4096>;
model Preview { tag: PreviewTag; events: Events; }
model Shown { tag: PreviewTag; text: Line; }
alias Index = Int<0, 4095>;
model Summary { tag: SummaryTag; events: Events; echo: Index; after_answer: Flag; }
model Turn { stop_reason: Body; final_text: Body; tool_calls: Time; }
alias MaybeTurn = Nullable<Turn>;
model Completed { tag: SummaryTag; turn: MaybeTurn; }
