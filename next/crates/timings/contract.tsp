namespace Timings;
alias Id = Token<"abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789", "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-", 128>;
alias Trace = Token<"0123456789abcdef", "0123456789abcdef", 32>;
alias Span = Token<"0123456789abcdef", "0123456789abcdef", 16>;
// A template without digits, so that no address with an ID fits.
alias Route = Token<"abcdefghijklmnopqrstuvwxyz", "abcdefghijklmnopqrstuvwxyz/-_", 48>;
alias Word = Token<"abcdefghijklmnopqrstuvwxyz", "abcdefghijklmnopqrstuvwxyz_", 32>;
alias Build = Token<"abcdefghijklmnopqrstuvwxyz0123456789", "abcdefghijklmnopqrstuvwxyz0123456789.-", 64>;
alias Time = Int<0, 9007199254740991>;
alias Ms = Int<0, 86400000>;
alias Bytes = Int<0, 1073741824>;
alias Count = Int<0, 1000000>;
alias Status = Int<100, 599>;
enum Engine { blink, webkit, gecko, other }
enum Platform { ios, macos, web }
model Stage { name: Word; ms: Ms; }
alias Stages = List<Stage, 16>;
alias AskedTag = "asked";
model Asked {
  tag: AskedTag; n: Count; at: Time; trace: Trace; span: Span; route: Route; kind?: Word;
  session?: Id; operation?: Id; attempt?: Count; waited?: Ms; stalled?: Ms; connecting?: Ms;
  first?: Ms; ms: Ms; bytes?: Bytes; status?: Status; outcome: Word; reason?: Word;
  // By way of a place near the person, or straight. Absent where there is no place.
  way?: Word;
}
alias ActionTag = "action";
enum ActionName { app_open, line_open, session_switch }
model Action {
  tag: ActionTag; n: Count; at: Time; trace: Trace; name: ActionName; session?: Id; ms: Ms;
  outcome: Word; reason?: Word; source?: Word; stages: Stages;
}
alias ChangeTag = "change";
enum ChangeName { line_closed, hidden, shown, online, offline }
model Change { tag: ChangeTag; n: Count; at: Time; trace: Trace; name: ChangeName; reason?: Word; ms?: Ms; }
union Event { Asked, Action, Change }
alias Events = List<Event, 64>;
model Batch { page: Span; sent: Time; build: Build; engine: Engine; platform: Platform; dropped: Count; events: Events; }
model Contract { command: Batch; }
