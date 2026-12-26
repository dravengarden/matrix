namespace View;
alias Time = Int<0, 9007199254740991>;
alias Facts = List<Fact, 4096>;
model Command { nowMs: Time; facts: Facts; }

// Each Pack defines its own closed Fact and Answer.
alias Label = Text<200>;
model Fact { label: Label; }
model Answer { labels: ListOfLabels; }
alias ListOfLabels = List<Label, 4096>;

model Contract { command: Command; }
