namespace Actor;

alias Id = Token<"abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789", "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:/-", 256>;
alias Number = Int<0, 9007199254740991>;
// In compact JSON each scalar costs at most six bytes. Leave 16 KiB for
// field names, tags, identifiers and safe integers in the next ActorInput.
alias State = Text<106496>;
alias Payload = Text<65536>;
alias LogText = Text<8192>;
alias Data = Text<1048576>;
alias MessageTag = "message";
alias WorkerEventTag = "worker_event";
alias EffectResultTag = "effect_result";
alias TimerTag = "timer";
model Message { tag: MessageTag; payload: Payload; }
model WorkerEvent { tag: WorkerEventTag; payload: Payload; }
model EffectResult { tag: EffectResultTag; attempt_id: Id; outcome: Outcome; }
model Timer { tag: TimerTag; timer_id: Id; payload: Payload; }
union Input { Message, WorkerEvent, EffectResult, Timer }
model ActorInput { now_ms: Number; input_id: Id; state: State; input: Input; }

alias WrittenTag = "written";
alias NotWrittenTag = "not_written";
alias UnknownTag = "unknown";
model Written { tag: WrittenTag; }
model NotWritten { tag: NotWrittenTag; proof: Id; }
model Unknown { tag: UnknownTag; }
union Outcome { Written, NotWritten, Unknown }

// Only native storage assigns an account-wide number when committing an attempt.
// A Pack references an existing attempt without assigning a number.
alias AttemptNumber = Int<1, 9007199254740991>;
model Attempt { attempt_id: Id; session: Id; epoch: Number; number: AttemptNumber; }
model AttemptRef { attempt_id: Id; session: Id; epoch: Number; }
alias AnswerPermissionTag = "answer_permission";
model AnswerIntent { tag: AnswerPermissionTag; attempt: AttemptRef; answer_id: Id; request_id: Id; option_id: Id; }
// Only native code adds the content a person typed into a form. A Pack never sees it.
alias AnswerText = Text<8192>;
model AnswerPermission { tag: AnswerPermissionTag; attempt: Attempt; answer_id: Id; request_id: Id; option_id: Id; answer?: AnswerText; }

enum EffectClass { repeatable, lookup, never_repeat }
model Effect { effect_id: Id; kind: Id; class: EffectClass; payload: Payload; }

alias Actors = List<Id, 128>;
alias Rights = List<Id, 128>;
model Manifest {
  id: Id;
  version: Id;
  actors: Actors;
  contract_version: Id;
  requested_rights: Rights;
  settings_schema: Data;
  machine_program?: Id;
}

model Outgoing { actor: Id; input_id: Id; input: Message; }
model Schedule { due_ms: Number; timer: Timer; }
alias Log = List<LogText, 128>;
alias Messages = List<Outgoing, 128>;
alias Timers = List<Schedule, 128>;
alias Effects = List<Effect, 128>;
// Only references cross into Pack state. Native storage retains the full
// original even for not_sent and resolves the complete reply by ID.
model PromptRef { prompt: Id; text_id: Id; }
model ReplyRef { prompt: Id; reply_id: Id; }
// Set aside for a person. Never enqueue or retry a held prompt automatically.
// The other states retain their original string encoding.
alias HeldTag = "held";
model Held { tag: HeldTag; reason: Reason; }
union PromptState { PlainPromptState, Held }
enum PlainPromptState { waiting, being_sent, running, answered, ended_without_reply, not_sent, `unknown` }
enum StartState { held, waiting, starting, ready, refused, `unknown` }

alias ResumeTag = "resume";
model Resume { tag: ResumeTag; operation: Id; session: Id; }
alias AcceptedTag = "accepted";
alias NotAcceptedTag = "not_accepted";
alias Reason = NonBlankText<512>;
model Accepted { tag: AcceptedTag; }
model NotAccepted { tag: NotAcceptedTag; reason: Reason; }
union CommandAnswer { Accepted, NotAccepted }

// Events can omit answer. A command requires an explicit answer before
// admission. A not_accepted command never creates a waiting item.
model Proposal { answer?: CommandAnswer; state: State; log: Log; messages: Messages; timers: Timers; effects: Effects; }
model Turn { actor: Id; input_id: Id; source_pos: Number; expected_rev: Number; proposal: Proposal; }
enum Commit { committed, already_applied, stale }
alias Events = List<WorkerEvent, 128>;
model Page { cursor: Data; events: Events; }
model Contract { state: State; command: ActorInput; effects: Effects; }
