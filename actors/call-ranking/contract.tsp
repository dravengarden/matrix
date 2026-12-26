namespace Ranking;
alias Time = Int<0, 9007199254740991>;
alias Position = Int<0, 127>;
alias Code = Int<0, 65535>;
alias Flag = Bool;
alias Efforts = List<Code, 16>;
model Item { family: Code; variant: Code; effort: Code; sameFamily: Flag; }
alias Items = List<Item, 128>;
model Row { family: Code; variant?: Code; efforts: Efforts; }
alias Rows = List<Row, 64>;
alias ModelsTag = "models";
alias ReviewersTag = "reviewers";
model Models {
  tag: ModelsTag;
  nowMs: Time;
  items: Items;
  preferred: Rows;
  fallback: Rows;
  context: Rows;
  contextFirst: Flag;
  avoidSame: Flag;
}
model Reviewers {
  tag: ReviewersTag;
  nowMs: Time;
  items: Items;
  preferred: Rows;
  fallback: Rows;
}
union Command { Models, Reviewers }
alias Choice = Nullable<Position>;
model State { choice: Choice; }
model Contract { state: State; command: Command; }
