namespace AttentionDisplay;
alias Time = Int<0, 9007199254740991>;
alias Label = Text<1048576>;
alias Title = Text<120>;
alias Summary = Text<240>;
alias Flag = Bool;
alias MaybeFlag = Nullable<Flag>;
alias Facts = List<Fact, 1>;
model Command { nowMs: Time; facts: Facts; }
model Contract { command: Command; }
alias DescribeTag = "describe";
alias CountsTag = "counts";
union Fact { Describe, Counts }
union Answer { Described, Totals }

model Field { name: Label; value?: Label; }
model RawOption { optionId?: Label; name?: Label; kind?: Label; }
alias Options = List<RawOption, 4096>;
model Describe { tag: DescribeTag; question: Flag; title?: Label; first?: Field; options: Options; }
model Choice { id: Label; label: Label; kind: Label; }
alias Choices = List<Choice, 4096>;
model Metadata { title: Title; summary: Summary; options: Choices; }
model Described { tag: DescribeTag; input: Metadata; }

model Request { id: Label; question: MaybeFlag; }
alias Requests = List<Request, 4096>;
model Counts { tag: CountsTag; requests: Requests; }
model Stats { approvals: Time; questions: Time; other: Time; }
model Totals { tag: CountsTag; summary: Stats; }
