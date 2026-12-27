namespace Actor;

alias Id = Token<"abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789", "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:/-", 256>;
alias Number = Int<0, 9007199254740991>;
alias Data = Text<1048576>;
alias MessageTag = "message";
alias WorkerEventTag = "worker_event";
alias EffectResultTag = "effect_result";
alias TimerTag = "timer";
model Message { tag: MessageTag; payload: Data; }
model WorkerEvent { tag: WorkerEventTag; payload: Data; }
model EffectResult { tag: EffectResultTag; attempt_id: Id; outcome: Outcome; }
model Timer { tag: TimerTag; timer_id: Id; payload: Data; }
union Input { Message, WorkerEvent, EffectResult, Timer }
model ActorInput { now_ms: Number; input_id: Id; state: Data; input: Input; }

alias WrittenTag = "written";
alias NotWrittenTag = "not_written";
alias UnknownTag = "unknown";
model Written { tag: WrittenTag; }
model NotWritten { tag: NotWrittenTag; proof: Id; }
model Unknown { tag: UnknownTag; }
union Outcome { Written, NotWritten, Unknown }

model Attempt { attempt_id: Id; session: Id; epoch: Number; }
alias StartWorkerTag = "start_worker";
alias WritePromptTag = "write_prompt";
alias StopTag = "stop";
alias AnswerPermissionTag = "answer_permission";
alias NotifyTag = "notify";
model StartWorker { tag: StartWorkerTag; attempt: Attempt; }
model WritePrompt { tag: WritePromptTag; attempt: Attempt; content: Data; }
model Stop { tag: StopTag; attempt: Attempt; }
model AnswerPermission { tag: AnswerPermissionTag; attempt: Attempt; answer_id: Id; request_id: Id; option_id: Id; }
model Notify { tag: NotifyTag; attempt: Attempt; content: Data; }
union Effect { StartWorker, WritePrompt, Stop, AnswerPermission, Notify }

model Outgoing { actor: Id; input_id: Id; input: Input; }
model Schedule { due_ms: Number; timer: Timer; }
alias Log = List<Data, 128>;
alias Messages = List<Outgoing, 128>;
alias Timers = List<Schedule, 128>;
alias Effects = List<Effect, 128>;
model Proposal { state: Data; log: Log; messages: Messages; timers: Timers; effects: Effects; }
model Turn { actor: Id; input_id: Id; source_pos: Number; expected_rev: Number; proposal: Proposal; }
enum Commit { committed, already_applied, stale }
alias Events = List<WorkerEvent, 128>;
model Page { cursor: Data; events: Events; }
model Contract { state: Data; command: ActorInput; effects: Effects; }
