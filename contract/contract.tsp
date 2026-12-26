namespace Example;

alias Label = Text<4>;
alias Id = Token<"ab", "ab01", 6>;
alias Seq = Int<0, 12>;
alias Total = Int64;
alias Enabled = Bool;
alias Note = Nullable<Label>;
alias Labels = List<Note, 3>;
alias Counts = Map<Seq, 2>;
alias StartTag = "start";
alias EndTag = "end";
enum Color { red, blue }
model Start { tag: StartTag; id: Id; }
model End { tag: EndTag; }
union Command { Start, End }
model State {
  seq: Seq;
  total: Total;
  enabled: Enabled;
  color: Color;
  note?: Note;
  labels: Labels;
  counts: Counts;
}
model Contract { state: State; command: Command; }
