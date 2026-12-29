namespace Session;

alias Key = Token<"abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789", "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:/-", 256>;
alias Body = Text<8192>;
alias Count = Int<0, 9007199254740991>;
alias Flag = Bool;
alias Keys = List<Key, 128>;
alias Options = List<Key, 16>;
alias Digest = Token<"0123456789abcdef", "0123456789abcdef", 64>;

// Inputs are bound by the service to an authenticated caller and one actor.
enum Sender { person, agent }
model Submission { id: Key; text: Body; by: Sender; notify?: Key; }
model Provider { id: Key; digest: Digest; enabled: Flag; idle_restart?: Flag; }
model Admission { held: Flag; spaced: Flag; brake: Flag; }
alias CreateTag = "create";
model Create { tag: CreateTag; session: Key; provider: Provider; admission: Admission; first?: Submission; }
alias SubmitTag = "submit";
model RestartGate { provider: Provider; admission: Admission; }
enum QueueAction { send_all, drop }
model QueueChoice { action: QueueAction; prompts: Keys; }
alias WakeTag = "idle_wake";
model IdleWake { tag: WakeTag; epoch: Count; head: Key; start?: RestartGate; }
model Submit { tag: SubmitTag; front?: Flag; defer?: Count; prompt: Submission; start?: RestartGate; after_stop?: QueueChoice; }
alias StartTag = "start";
model Start { tag: StartTag; admission: Admission; provider: Provider; }
alias StopTag = "stop";
alias WithdrawTag = "withdraw";
model Withdraw { tag: WithdrawTag; by: Sender; prompt: Key; }
alias ReplaceTag = "replace";
model Replace { tag: ReplaceTag; by: Sender; prompt: Key; text: Body; }
alias ReorderTag = "reorder";
model Reorder { tag: ReorderTag; by: Sender; expected: Keys; prompts: Keys; }
alias SendNowTag = "send_now";
model SendNow { tag: SendNowTag; by: Sender; prompt: Key; }
alias ClearTag = "clear";
model Clear { tag: ClearTag; by: Sender; expected: Keys; }
model Stop { tag: StopTag; prompt: Key; turn_only?: Flag; }
alias ResumeTag = "resume";
model Resume { tag: ResumeTag; by: Sender; }
alias AnswerTag = "approve";
model Approve { tag: AnswerTag; by: Sender; epoch: Count; sequence: Count; request: Key; option: Key; }
alias RestartTag = "restart";
model Restart { tag: RestartTag; restored: Flag; }
union Command { Create, Submit, IdleWake, Start, Withdraw, Replace, Reorder, SendNow, Clear, Stop, Resume, Approve, Restart }

// Native transcript assigns a dense per-session sequence across epochs.
// Only an Exit may omit attempt_id. No Machine sequence crosses this port.
model Source { session: Key; epoch: Count; sequence: Count; attempt_id?: Key; }
alias EchoTag = "echo";
model Echo { tag: EchoTag; source: Source; }
alias FinishedTag = "finished";
model ReplyRef { prompt: Key; reply_id: Key; }
model Finished { tag: FinishedTag; source: Source; reply?: ReplyRef; }
alias QuestionTag = "question";
model Question { tag: QuestionTag; source: Source; request: Key; options: Options; }
alias ExitTag = "exit";
model Exit { tag: ExitTag; source: Source; normal_idle?: Flag; }
union Worker { Echo, Finished, Question, Exit }

model PromptRef { prompt: Key; text_id: Key; }
model Prompt { id: Key; notify?: Key; attempt_id?: Key; }
model Decision { question: Question; answer_id?: Key; option?: Key; retry_after?: Key; }
model Notice { id: Key; target: Key; prompt: Key; reply?: ReplyRef; }

// Read only. Supplied by the native service, never serialized into actor state.
enum Status { pending, written, not_written, `unknown`, held_as_draft }
model Receipt { attempt_id: Key; status: Status; }
enum PromptState { waiting, being_sent, running, answered, ended_without_reply, not_sent, `unknown` }
enum StartState { held, waiting, starting, ready, refused, `unknown` }
model Accepted { id: Key; text: Body; status: PromptState; reason: Body; attempt_id?: Key; reply?: ReplyRef; }
model StartView { status: StartState; reason: Body; id?: Key; }
alias Receipts = List<Receipt, 512>;
alias Items = List<Accepted, 128>;
// Only the read view joins native text to a question by authenticated Source.
alias QuestionText = Text<1048576>;
model NativeQuestion { source: Source; request: Key; text: QuestionText; }
alias Questions = List<NativeQuestion, 128>;
model History { questions?: Questions; answers?: Decisions; session: Key; start: StartView; items: Items; attempts: Receipts; notices: Notices; }

alias Prompts = List<Prompt, 128>;
alias Decisions = List<Decision, 128>;
alias Notices = List<Notice, 128>;

// Generated session-core port. No text crosses it.
enum Phase { cold, starting, ready, writing, running, uncertain }
model Cursor {
  phase: Phase; queue: Keys; stopped: Flag; epoch: Count; through: Count; missing_until: Count;
  attempt_id?: Key; current?: Key; stop_id?: Key; starts: Count;
}
enum Operation { submit, start, stop, resume, written, not_written, uncertain, echo, finished, question, exit, restart, timeout }
model Step { operation: Operation; attempt_id: Key; item?: Key; source?: Source; }
model CoreCall { state: Cursor; step: Step; next: Key; admission?: Admission; }
enum Action { start_worker, write_prompt, stop }
enum Code { accepted, duplicate, held, spacing, brake, stopped, busy, limit, stale, gap, uncertain }
model CoreReply { state: Cursor; code: Code; action?: Action; }
model State {
  session: Key; provider: Provider; cursor: Cursor; prompts: Prompts; decisions: Decisions;
  reason: Body; restored: Flag; normal_idle?: Flag; paused_by_stop?: Flag;
}
model Contract { state: State; command: Command; }

model StartPayload { session: Key; epoch: Count; attempt_id: Key; provider: Provider; }
model WritePayload { session: Key; epoch: Count; attempt_id: Key; prompt: PromptRef; }
model StopPayload { session: Key; epoch: Count; attempt_id: Key; running: Key; }
model NotifyPayload { session: Key; target: Key; prompt: Key; reply?: ReplyRef; }
