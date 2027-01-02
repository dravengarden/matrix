namespace Timings;
alias Id = Token<"abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789", "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-", 128>;
alias Trace = Token<"0123456789abcdef", "0123456789abcdef", 32>;
alias Span = Token<"0123456789abcdef", "0123456789abcdef", 16>;
// A template without digits, so that no address with an ID fits.
alias Route = Token<"abcdefghijklmnopqrstuvwxyz", "abcdefghijklmnopqrstuvwxyz/-_", 48>;
alias Word = Token<"abcdefghijklmnopqrstuvwxyz", "abcdefghijklmnopqrstuvwxyz_", 32>;
// The name of a fault in the page's own catalogue. It is no error text.
alias Code = Token<"abcdefghijklmnopqrstuvwxyz", "abcdefghijklmnopqrstuvwxyz0123456789_.", 64>;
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
  first?: Ms; ms: Ms; bytes?: Bytes; status?: Status; outcome: Word; reason?: Word; purpose?: Word;
  // By way of a place near the person, or straight. Absent where there is no place.
  way?: Word;
}
alias ActionTag = "action";
enum ActionName { app_open, line_open, session_switch, scrollback }
model Action {
  tag: ActionTag; n: Count; at: Time; trace: Trace; name: ActionName; session?: Id; ms: Ms;
  outcome: Word; reason?: Word; source?: Word; stages: Stages;
}
alias ChangeTag = "change";
enum ChangeName { line_closed, hidden, shown, online, offline }
model Change { tag: ChangeTag; n: Count; at: Time; trace: Trace; name: ChangeName; reason?: Word; ms?: Ms; }
alias FaultTag = "fault";
model Fault { tag: FaultTag; n: Count; at: Time; trace: Trace; code: Code; level: Word; count: Count; }
alias SmoothTag = "smooth";
// How the page moved while `during`: `ms` watched, `tasks` that blocked it, the
// longest pause, frames that came late, and the slowest answer to a press.
model Smooth {
  tag: SmoothTag; n: Count; at: Time; trace: Trace; during: Word; ms: Ms;
  tasks?: Count; blocked?: Ms; worst: Ms; frames?: Count; late?: Count; input?: Ms;
}
union Event { Asked, Action, Change, Fault, Smooth }
alias Events = List<Event, 64>;
// `sent` is when the page expects its report at the service, by its own clock.
model Batch { page: Span; sent: Time; build: Build; engine: Engine; platform: Platform; dropped: Count; events: Events; }
model Contract { command: Batch; }
